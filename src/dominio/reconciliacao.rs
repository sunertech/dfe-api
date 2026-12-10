//! Reconciliação (plano §7.4): descobre na SEFAZ o que aconteceu com as notas enviadas sem
//! resposta e resolve as que foram substituídas em contingência.

use chrono::Duration;
use dfe::comunicacao::retorno::{Protocolo, RetornoConsulta, montar_nfe_proc};
use dfe::entidade::DetalheEvento;
use dfe::operacao::Contexto;
use serde::Serialize;

use super::contexto::{self, NOTA};
use super::emissao::{self, Envio};
use super::eventos::{self, VERSAO_APLICATIVO};
use super::{alertas, inutilizacao, nfse, notificacoes};
use crate::db::repositorio::alertas::{self as tabela_alertas, Severidade};
use crate::db::repositorio::eventos::SituacaoEvento;
use crate::db::repositorio::inutilizacoes::{self, SituacaoInutilizacao};
use crate::db::repositorio::notas::{self, Dono, Mudanca, Nota, Situacao, TipoEmissao, TipoXml};
use crate::db::repositorio::tarefas::{self, Desfecho, NovaTarefa, TipoTarefa};
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;

/// Espera antes da primeira consulta: dá tempo de a SEFAZ terminar.
const ESPERA_CONSULTA: i64 = 10;

/// Espera entre a SEFAZ dizer que a nota não existe e inutilizar o número: ela ainda pode
/// estar processando o envio. Antes de inutilizar, a nota é consultada de novo.
const ESPERA_INUTILIZACAO: i64 = 300;

/// A consulta insiste até descobrir (o intervalo cresce até uma hora).
const TENTATIVAS_DA_CONSULTA: i64 = 100_000;

/// Alerta de nota sem resposta.
pub const ALERTA_INCERTA: &str = "nota_incerta";

/// Cria as tarefas que faltam: consultar as incertas, cancelar por substituição as que já
/// têm substituta autorizada e inutilizar o número das descartadas.
pub async fn agendar(estado: &AppState) -> Result<(), ErroApi> {
    for nota in notas::por_situacao(&estado.pool, &[Situacao::Incerta]).await? {
        if tarefas::da_nota_por_fazer(&estado.pool, nota.id).await? {
            continue;
        }
        let tipo = if nota.recibo.is_some() {
            TipoTarefa::ConsultarRecibo
        } else {
            TipoTarefa::Reconciliar
        };
        let apos = estado.agora() + Duration::seconds(ESPERA_CONSULTA);
        let tarefa = NovaTarefa {
            max_tentativas: TENTATIVAS_DA_CONSULTA,
            ..NovaTarefa::da_nota(tipo, nota.id, apos)
        };
        criar(estado, &tarefa).await?;
    }
    // Só uma vez: se a SEFAZ recusar a substituição, alguém precisa decidir.
    let substituidas: Vec<i64> = sqlx::query_scalar(
        "SELECT n.id FROM notas n JOIN notas s ON s.id = n.substituta_id
         WHERE n.situacao = 'autorizada' AND s.situacao = 'autorizada'
           AND NOT EXISTS (SELECT 1 FROM tarefas t
                           WHERE t.nota_id = n.id AND t.tipo = 'substituir')",
    )
    .fetch_all(&estado.pool)
    .await?;
    for id in substituidas {
        let tarefa = NovaTarefa::da_nota(TipoTarefa::Substituir, id, estado.agora());
        criar(estado, &tarefa).await?;
    }
    if estado.configuracoes().inutilizacao_automatica {
        let descartadas: Vec<i64> = sqlx::query_scalar(
            "SELECT n.id FROM notas n
             WHERE n.situacao = 'descartada' AND n.modelo IN ('nfe', 'nfce')
               AND NOT EXISTS (SELECT 1 FROM inutilizacoes i
                               WHERE i.emitente_id = n.emitente_id AND i.modelo = n.modelo
                                 AND i.ambiente = n.ambiente AND i.serie = n.serie
                                 AND n.numero BETWEEN i.numero_inicial AND i.numero_final)",
        )
        .fetch_all(&estado.pool)
        .await?;
        for id in descartadas {
            let nota = notas::nota(&estado.pool, id).await?;
            let justificativa = "Numero de nota descartada antes da autorizacao";
            inutilizacao::agendar(estado, &nota, justificativa, Duration::zero()).await?;
        }
    }
    Ok(())
}

async fn criar(estado: &AppState, tarefa: &NovaTarefa) -> Result<(), ErroApi> {
    let mut conexao = estado.pool.acquire().await?;
    tarefas::criar(&mut conexao, tarefa).await?;
    estado.sinais.fila.notify_one();
    Ok(())
}

fn ocupada() -> Desfecho {
    Desfecho::Adiar("a nota está sendo processada".into())
}

/// Descobre o que aconteceu com uma nota `incerta`.
pub async fn reconciliar(estado: &AppState, id: i64) -> Result<Desfecho, ErroApi> {
    let Some(_trava) = estado.travas.tentar(Trava::Nota(id)) else {
        return Ok(ocupada());
    };
    let nota = notas::nota(&estado.pool, id).await?;
    if nota.situacao != Situacao::Incerta {
        return Ok(Desfecho::Concluida);
    }
    if nota.modelo == Modelo::Nfse {
        return nfse::reconciliar(estado, &nota).await;
    }
    let ctx = contexto::da_nota(estado, &nota).await?;
    if let Some(recibo) = &nota.recibo {
        return consultar_recibo(estado, &ctx, &nota, recibo).await;
    }
    let chave = eventos::chave(&nota)?;
    let retorno = match NOTA.scope(id, ctx.consultar_situacao(&chave)).await {
        Ok(r) => r,
        Err(dfe::Erro::Comunicacao(erro)) => return Ok(Desfecho::Adiar(erro.to_string())),
        Err(outro) => return Err(outro.into()),
    };
    match retorno {
        RetornoConsulta::Inexistente { .. } => inexistente(estado, &ctx, &nota).await,
        RetornoConsulta::Outro { cstat, motivo } => {
            Ok(Desfecho::Adiar(format!("{cstat}: {motivo}")))
        }
        achada => {
            aplicar(estado, &nota, &achada).await?;
            Ok(Desfecho::Concluida)
        }
    }
}

async fn consultar_recibo(
    estado: &AppState,
    ctx: &Contexto,
    nota: &Nota,
    recibo: &str,
) -> Result<Desfecho, ErroApi> {
    let xml = emissao::xml_assinado(estado, ctx, nota).await?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let m = Mudanca::para(Situacao::Transmitindo).detalhe("consulta do recibo");
    notas::transicionar(&mut tx, nota.id, &[Situacao::Incerta], &m).await?;
    tx.commit().await?;
    let retorno = NOTA
        .scope(nota.id, ctx.consultar_recibo(recibo, &xml))
        .await;
    emissao::concluir_envio(estado, nota.id, xml.chave(), retorno).await?;
    let nota = notas::nota(&estado.pool, nota.id).await?;
    Ok(match nota.situacao {
        Situacao::Incerta => Desfecho::Adiar("lote em processamento".into()),
        // Não dava para consultar, mas o lote está lá.
        Situacao::Assinada => {
            let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
            let m = Mudanca::para(Situacao::Incerta);
            notas::transicionar(&mut tx, nota.id, &[Situacao::Assinada], &m).await?;
            tx.commit().await?;
            Desfecho::Adiar("SEFAZ sem resposta".into())
        }
        _ => Desfecho::Concluida,
    })
}

/// A nota não existe na SEFAZ.
async fn inexistente(estado: &AppState, ctx: &Contexto, nota: &Nota) -> Result<Desfecho, ErroApi> {
    if nota.substituta_id.is_some() {
        let justificativa = "Numero nao utilizado: envio sem resposta da SEFAZ";
        let espera = Duration::seconds(ESPERA_INUTILIZACAO);
        inutilizacao::agendar(estado, nota, justificativa, espera).await?;
        return Ok(Desfecho::Concluida);
    }
    let para = if nota.tipo_emissao == TipoEmissao::Offline {
        Situacao::Contingencia
    } else {
        Situacao::Assinada
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let m = Mudanca::para(para).detalhe("não consta na SEFAZ");
    notas::transicionar(&mut tx, nota.id, &[Situacao::Incerta], &m).await?;
    tx.commit().await?;
    // O mesmo XML, com a mesma chave: reenviar não tem risco.
    let xml = emissao::xml_assinado(estado, ctx, nota).await?;
    Ok(
        match emissao::transmitir(estado, ctx, nota.id, &xml).await? {
            Envio::Respondido(_) => Desfecho::Concluida,
            Envio::Falha(erro) => match notas::nota(&estado.pool, nota.id).await?.situacao {
                Situacao::Incerta => Desfecho::Adiar(erro.to_string()),
                _ => Desfecho::Concluida,
            },
        },
    )
}

/// Grava o que a SEFAZ disse de uma nota que ela tem. Devolve se a situação mudou.
async fn aplicar(
    estado: &AppState,
    nota: &Nota,
    retorno: &RetornoConsulta,
) -> Result<bool, ErroApi> {
    let (protocolo, cancelada) = match retorno {
        RetornoConsulta::Autorizada { protocolo, .. } => (Some(protocolo), false),
        RetornoConsulta::Cancelada { protocolo, .. } => (protocolo.as_ref(), true),
        RetornoConsulta::Denegada { protocolo } => (protocolo.as_ref(), false),
        RetornoConsulta::Inexistente { .. } | RetornoConsulta::Outro { .. } => return Ok(false),
    };
    let ja_valia = matches!(
        nota.situacao,
        Situacao::Autorizada | Situacao::Denegada | Situacao::Cancelada | Situacao::Substituida
    );
    let autorizacao = match protocolo {
        Some(p) if !ja_valia => Some((p, juntar(estado, nota, p).await?)),
        _ => None,
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut mudou = false;
    if let Some((protocolo, proc)) = &autorizacao {
        emissao::gravar_autorizacao(&mut tx, nota.id, &[nota.situacao], protocolo, proc).await?;
        mudou = true;
    }
    let vigente = !matches!(nota.situacao, Situacao::Cancelada | Situacao::Substituida);
    if cancelada && vigente {
        let m = Mudanca::motivo(Situacao::Cancelada, "cancelada na SEFAZ");
        let de = [Situacao::Autorizada, nota.situacao];
        notas::transicionar(&mut tx, nota.id, &de, &m).await?;
        mudou = true;
    }
    tx.commit().await?;
    tabela_alertas::resolver_tipo(&estado.pool, ALERTA_INCERTA, Some(nota.id)).await?;
    if mudou {
        notificacoes::nota(estado, nota.id).await;
        tarefas::antecipar(&estado.pool, nota.id, Instante(estado.agora())).await?;
        estado.sinais.fila.notify_one();
        estado.sinais.reconciliador.notify_one();
    }
    Ok(mudou)
}

/// `nfeProc` com o XML assinado que guardamos e o protocolo da consulta.
async fn juntar(estado: &AppState, nota: &Nota, protocolo: &Protocolo) -> Result<String, ErroApi> {
    let xml = notas::ler_xml(&estado.pool, Dono::Nota(nota.id), TipoXml::Assinado)
        .await?
        .ok_or_else(|| ErroApi::Conflito(format!("a nota {} não tem XML", nota.id)))?;
    match montar_nfe_proc(&xml, protocolo) {
        Ok(proc) => Ok(proc),
        Err(erro) => {
            let mensagem = format!(
                "A SEFAZ autorizou a nota {}/{} com outro conteúdo: {erro}",
                nota.serie, nota.numero
            );
            let critico = Severidade::Critico;
            alertas::abrir(
                estado,
                "protocolo_divergente",
                critico,
                Some(nota.id),
                mensagem,
            )
            .await;
            Err(ErroApi::Conflito(erro.to_string()))
        }
    }
}

/// Resposta de uma consulta pedida pelo usuário.
#[derive(Debug, Serialize)]
pub struct Consulta {
    /// Nota, depois da consulta.
    pub nota: Nota,
    /// O que a SEFAZ disse.
    pub sefaz: NaSefaz,
}

/// Situação da nota na SEFAZ.
#[derive(Debug, Serialize)]
pub struct NaSefaz {
    /// `autorizada`, `cancelada`, `denegada`, `inexistente` ou `outra`.
    pub situacao: &'static str,
    /// `cStat`.
    pub cstat: Option<u16>,
    /// Motivo.
    pub motivo: Option<String>,
}

/// Consulta a nota na SEFAZ e acerta a situação local.
pub async fn consultar(estado: &AppState, id: i64) -> Result<Consulta, ErroApi> {
    let _trava = estado
        .travas
        .tentar(Trava::Nota(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a nota {id} está sendo processada")))?;
    let nota = notas::nota(&estado.pool, id).await?;
    if nota.modelo == Modelo::Nfse {
        return nfse::consultar(estado, &nota).await;
    }
    let ctx = contexto::da_nota(estado, &nota).await?;
    let chave = eventos::chave(&nota)?;
    let retorno = NOTA.scope(id, ctx.consultar_situacao(&chave)).await?;
    aplicar(estado, &nota, &retorno).await?;
    let do_protocolo = |situacao, p: Option<&Protocolo>| NaSefaz {
        situacao,
        cstat: p.map(|p| p.status),
        motivo: p.map(|p| p.motivo.clone()),
    };
    let sefaz = match &retorno {
        RetornoConsulta::Autorizada { protocolo, .. } => {
            do_protocolo("autorizada", Some(protocolo))
        }
        RetornoConsulta::Cancelada { protocolo, .. } => {
            do_protocolo("cancelada", protocolo.as_ref())
        }
        RetornoConsulta::Denegada { protocolo } => do_protocolo("denegada", protocolo.as_ref()),
        RetornoConsulta::Inexistente { motivo } => NaSefaz {
            situacao: "inexistente",
            cstat: Some(217),
            motivo: Some(motivo.clone()),
        },
        RetornoConsulta::Outro { cstat, motivo } => NaSefaz {
            situacao: "outra",
            cstat: Some(*cstat),
            motivo: Some(motivo.clone()),
        },
    };
    Ok(Consulta {
        nota: notas::nota(&estado.pool, id).await?,
        sefaz,
    })
}

/// Cancela por substituição (110112) a nota que acabou autorizada, depois de outra ter sido
/// emitida no lugar dela.
pub async fn substituir(estado: &AppState, id: i64) -> Result<Desfecho, ErroApi> {
    let Some(_trava) = estado.travas.tentar(Trava::Nota(id)) else {
        return Ok(ocupada());
    };
    let nota = notas::nota(&estado.pool, id).await?;
    if nota.situacao == Situacao::Substituida {
        return Ok(Desfecho::Concluida);
    }
    if nota.situacao != Situacao::Autorizada {
        return Ok(Desfecho::Falhou(format!("a nota está {}", nota.situacao)));
    }
    let Some(substituta) = nota.substituta_id else {
        return Ok(Desfecho::Falhou("a nota não tem substituta".into()));
    };
    let substituta = notas::nota(&estado.pool, substituta).await?;
    if substituta.situacao != Situacao::Autorizada {
        return Ok(Desfecho::Adiar("a substituta não está autorizada".into()));
    }
    let detalhe = DetalheEvento::CancelamentoSubstituicao {
        orgao_autor: eventos::chave(&nota)?.codigo_uf(),
        versao_aplicativo: VERSAO_APLICATIVO.into(),
        protocolo: eventos::protocolo(&nota)?,
        justificativa: "Emitida outra nota em contingencia por falta de resposta da SEFAZ".into(),
        chave_substituta: eventos::chave(&substituta)?,
    };
    let evento = eventos::enviar(estado, &nota, detalhe, 1).await?;
    if evento.situacao == SituacaoEvento::Registrado {
        return Ok(Desfecho::Concluida);
    }
    let motivo = evento.motivo.unwrap_or_default();
    let mensagem = format!(
        "A nota {}/{} foi substituída pela {}/{}, mas a SEFAZ recusou o cancelamento dela: {motivo}",
        nota.serie, nota.numero, substituta.serie, substituta.numero
    );
    let critico = Severidade::Critico;
    alertas::abrir(estado, "substituicao_recusada", critico, Some(id), mensagem).await;
    Ok(Desfecho::Falhou(motivo))
}

/// Inutiliza o número de uma nota que a SEFAZ não tem, depois de conferir de novo.
pub async fn inutilizar(
    estado: &AppState,
    inutilizacao_id: i64,
    nota_id: Option<i64>,
) -> Result<Desfecho, ErroApi> {
    let _trava = match nota_id {
        Some(id) => match estado.travas.tentar(Trava::Nota(id)) {
            Some(t) => Some(t),
            None => return Ok(ocupada()),
        },
        None => None,
    };
    if let Some(id) = nota_id {
        let nota = notas::nota(&estado.pool, id).await?;
        if nota.situacao == Situacao::Incerta {
            let ctx = contexto::da_nota(estado, &nota).await?;
            let chave = eventos::chave(&nota)?;
            let consulta = NOTA.scope(id, ctx.consultar_situacao(&chave)).await;
            match consulta {
                Ok(RetornoConsulta::Inexistente { .. }) => {}
                Ok(RetornoConsulta::Outro { cstat, motivo }) => {
                    return Ok(Desfecho::Adiar(format!("{cstat}: {motivo}")));
                }
                Ok(achada) => {
                    aplicar(estado, &nota, &achada).await?;
                }
                Err(dfe::Erro::Comunicacao(erro)) => {
                    return Ok(Desfecho::Adiar(erro.to_string()));
                }
                Err(outro) => return Err(outro.into()),
            }
        }
        let nota = notas::nota(&estado.pool, id).await?;
        if !inutilizacao::INUTILIZAVEIS.contains(&nota.situacao) {
            let motivo = format!("a nota está {}", nota.situacao);
            let r = inutilizacoes::Resultado {
                situacao: SituacaoInutilizacao::Erro,
                cstat: None,
                motivo: &motivo,
                protocolo: None,
                registro: None,
            };
            let mut conexao = estado.pool.acquire().await?;
            inutilizacoes::concluir(&mut conexao, inutilizacao_id, &r).await?;
            return Ok(Desfecho::Concluida);
        }
    }
    let feita = inutilizacao::enviar(estado, inutilizacao_id).await?;
    if feita.situacao == SituacaoInutilizacao::Homologada {
        return Ok(Desfecho::Concluida);
    }
    let motivo = feita.motivo.unwrap_or_default();
    let mensagem = format!(
        "A SEFAZ recusou a inutilização do número {} (série {}): {motivo}",
        feita.numero_inicial, feita.serie
    );
    let critico = Severidade::Critico;
    alertas::abrir(estado, "inutilizacao_recusada", critico, nota_id, mensagem).await;
    Ok(Desfecho::Falhou(motivo))
}
