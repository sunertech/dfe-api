//! Eventos fiscais: envia, grava o resultado e muda a situação da nota.

use dfe::comum::{ChaveAcesso, DataHora, Documento};
use dfe::comunicacao::retorno::{ProtocoloEvento, RetornoConsulta, RetornoEvento};
use dfe::entidade::{DetalheEvento, Evento};
use dfe::operacao::Contexto;

use super::contexto::{self, NOTA};
use super::montagem;
use super::notificacoes;
use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::eventos::{self, EventoFiscal, Resultado, SituacaoEvento};
use crate::db::repositorio::notas::{self, Dono, Mudanca, Nota, Situacao, TipoXml};
use crate::db::repositorio::validacao::Erros;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;

/// Nome da aplicação nos eventos (`verAplic`, até 20 caracteres).
pub const VERSAO_APLICATIVO: &str = concat!("DFe-API ", env!("CARGO_PKG_VERSION"));

/// Duplicidade de evento: já foi registrado numa tentativa cuja resposta se perdeu.
const DUPLICIDADE: u16 = 573;

/// Chave de acesso da nota.
pub fn chave(nota: &Nota) -> Result<ChaveAcesso, ErroApi> {
    let texto = nota
        .chave
        .as_deref()
        .ok_or_else(|| ErroApi::Conflito(format!("a nota {} ainda não tem chave", nota.id)))?;
    ChaveAcesso::analisar(texto).map_err(|e| ErroApi::Interno(e.to_string()))
}

/// Protocolo de autorização da nota.
pub fn protocolo(nota: &Nota) -> Result<String, ErroApi> {
    nota.protocolo
        .clone()
        .ok_or_else(|| ErroApi::Conflito(format!("a nota {} não tem protocolo", nota.id)))
}

/// Envia um evento da nota. Registrado, o cancelamento muda a situação dela. `Err` quando
/// não deu para enviar ou não houve resposta; a recusa da SEFAZ vem no evento.
pub async fn enviar(
    estado: &AppState,
    nota: &Nota,
    detalhe: DetalheEvento,
    sequencia: u8,
) -> Result<EventoFiscal, ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let emitente: Registro<Emitente> = buscar(&estado.pool, nota.emitente_id).await?;
    let da_lib = montagem::emitente(estado, &emitente.dados).await?;
    let data = DataHora::new(montagem::agora_do_emitente(estado, &da_lib).await?);
    let chave = chave(nota)?;
    let tipo = detalhe.tipo();
    let evento = Evento {
        orgao: chave.codigo_uf(),
        chave,
        autor: Documento::analisar(&emitente.dados.documento)
            .map_err(|e| ErroApi::Interno(e.to_string()))?,
        data,
        sequencia,
        detalhe,
    };
    evento.validar()?;
    let dados = serde_json::to_value(&evento.detalhe)?;
    let quando = Instante(data.valor().to_utc());
    let id = eventos::preparar(&estado.pool, nota.id, tipo, sequencia, &dados, quando)
        .await?
        .ok_or_else(|| {
            ErroApi::Conflito(format!(
                "a nota {} já tem o evento {tipo} registrado",
                nota.id
            ))
        })?;
    let retorno = NOTA.scope(nota.id, ctx.evento(&evento)).await;
    match retorno {
        Ok(RetornoEvento::Registrado {
            protocolo,
            xml_processado,
        }) => registrar(estado, nota, id, tipo, &protocolo, &xml_processado).await?,
        Ok(RetornoEvento::Rejeitado { cstat, motivo }) => {
            let anterior = if cstat == DUPLICIDADE {
                ja_registrado(&ctx, nota, &evento).await?
            } else {
                None
            };
            match anterior {
                Some((protocolo, xml)) => {
                    registrar(estado, nota, id, tipo, &protocolo, &xml).await?;
                }
                None => {
                    let r = Resultado {
                        situacao: SituacaoEvento::Rejeitado,
                        cstat: Some(cstat),
                        motivo: &motivo,
                        protocolo: None,
                        registro: None,
                    };
                    let mut conexao = estado.pool.acquire().await?;
                    eventos::concluir(&mut conexao, id, &r).await?;
                }
            }
        }
        Err(erro) => {
            let motivo = erro.to_string();
            // Sem resposta, o evento pode ter sido registrado: a próxima tentativa descobre.
            let situacao = if matches!(erro, dfe::Erro::Comunicacao(_)) {
                SituacaoEvento::Pendente
            } else {
                SituacaoEvento::Erro
            };
            let r = Resultado {
                situacao,
                cstat: None,
                motivo: &motivo,
                protocolo: None,
                registro: None,
            };
            let mut conexao = estado.pool.acquire().await?;
            eventos::concluir(&mut conexao, id, &r).await?;
            return Err(erro.into());
        }
    }
    eventos::evento(&estado.pool, id).await
}

/// Máximo de cartas de correção de uma nota.
const MAXIMO_DE_CARTAS: i64 = 20;

/// Envia uma carta de correção da NF-e. A última vale no lugar das anteriores.
pub async fn carta_correcao(
    estado: &AppState,
    id: i64,
    mut texto: String,
) -> Result<EventoFiscal, ErroApi> {
    let mut e = Erros::new();
    e.justificativa("texto", &mut texto, 1_000);
    e.concluir()?;
    let _trava = estado
        .travas
        .tentar(Trava::Nota(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a nota {id} está sendo processada")))?;
    let nota = notas::nota(&estado.pool, id).await?;
    if nota.modelo != Modelo::Nfe {
        return Err(ErroApi::Conflito(
            "a carta de correção só existe na NF-e".into(),
        ));
    }
    if nota.situacao != Situacao::Autorizada {
        return Err(ErroApi::Conflito(format!(
            "a nota {id} está {}",
            nota.situacao
        )));
    }
    let detalhe = DetalheEvento::CartaCorrecao { correcao: texto };
    let registradas: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM eventos_fiscais WHERE nota_id = ? AND tipo = ?
             AND situacao = 'registrado'",
    )
    .bind(id)
    .bind(detalhe.tipo().to_string())
    .fetch_one(&estado.pool)
    .await?;
    if registradas >= MAXIMO_DE_CARTAS {
        return Err(ErroApi::Conflito(format!(
            "a nota {id} já tem {MAXIMO_DE_CARTAS} cartas de correção, o máximo"
        )));
    }
    let sequencia = u8::try_from(registradas + 1).map_err(|e| ErroApi::Interno(e.to_string()))?;
    enviar(estado, &nota, detalhe, sequencia).await
}

/// Procura na SEFAZ o evento que ela diz já ter.
async fn ja_registrado(
    ctx: &Contexto,
    nota: &Nota,
    evento: &Evento,
) -> Result<Option<(ProtocoloEvento, String)>, ErroApi> {
    let consulta = NOTA.scope(nota.id, ctx.consultar_situacao(&evento.chave));
    let eventos = match consulta.await? {
        RetornoConsulta::Autorizada { eventos, .. }
        | RetornoConsulta::Cancelada { eventos, .. } => eventos,
        _ => return Ok(None),
    };
    Ok(eventos
        .into_iter()
        .find(|e| {
            e.protocolo.tipo == Some(evento.detalhe.tipo())
                && e.protocolo.sequencia == Some(evento.sequencia)
        })
        .map(|e| (e.protocolo, e.xml)))
}

/// Grava o evento registrado e o efeito dele na nota.
async fn registrar(
    estado: &AppState,
    nota: &Nota,
    id: i64,
    tipo: u32,
    protocolo: &ProtocoloEvento,
    xml: &str,
) -> Result<(), ErroApi> {
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let r = Resultado {
        situacao: SituacaoEvento::Registrado,
        cstat: Some(protocolo.status),
        motivo: &protocolo.motivo,
        protocolo: protocolo.numero.as_deref(),
        registro: protocolo.registro.map(|d| Instante(d.valor().to_utc())),
    };
    eventos::concluir(&mut tx, id, &r).await?;
    notas::gravar_xml(&mut tx, Dono::Evento(id), TipoXml::EventoProcessado, xml).await?;
    let para = match tipo {
        110_111 => Some(Situacao::Cancelada),
        110_112 => Some(Situacao::Substituida),
        _ => None,
    };
    if let Some(para) = para {
        let m = Mudanca::sefaz(para, protocolo.status, &protocolo.motivo);
        notas::transicionar(&mut tx, nota.id, &[Situacao::Autorizada], &m).await?;
    }
    tx.commit().await?;
    if para.is_some() {
        notificacoes::nota(estado, nota.id).await;
    }
    Ok(())
}
