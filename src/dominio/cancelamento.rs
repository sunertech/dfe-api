//! Cancelamento de notas e vendas (plano §7.6).

use chrono::Duration;
use dfe::comum::ChaveAcesso;
use dfe::entidade::DetalheEvento;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::eventos::{self, VERSAO_APLICATIVO};
use super::{nfse, reemissao};
use crate::db::repositorio::eventos::{EventoFiscal, SituacaoEvento};
use crate::db::repositorio::notas::{self, Nota, Situacao};
use crate::db::repositorio::tarefas::{self, NovaTarefa, Tarefa, TipoTarefa};
use crate::db::repositorio::validacao::Erros;
use crate::db::repositorio::vendas::{self, EstadoVenda, VendaCompleta};
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;

/// Tentativas de transmitir a nota que espera para ser cancelada.
const TENTATIVAS_DA_TRANSMISSAO: i64 = 1_000;

/// Pedido de cancelamento.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PedidoCancelamento {
    /// Justificativa.
    pub justificativa: String,
    /// NFS-e: 1 erro na emissão, 2 serviço não prestado, 9 outros (padrão).
    #[serde(default)]
    pub codigo: Option<u8>,
}

/// Resultado do cancelamento.
#[derive(Debug, Serialize)]
pub struct Cancelamento {
    /// Nota.
    pub nota: Nota,
    /// Evento registrado.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evento: Option<EventoFiscal>,
    /// Tarefas agendadas, quando a nota ainda precisa ser transmitida.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tarefas: Vec<Tarefa>,
}

/// Cancela a nota: agora, se já autorizada; depois de transmitida, se ainda não.
pub async fn cancelar(
    estado: &AppState,
    id: i64,
    mut pedido: PedidoCancelamento,
) -> Result<Cancelamento, ErroApi> {
    let mut e = Erros::new();
    e.justificativa("justificativa", &mut pedido.justificativa, 255);
    let nota = notas::nota(&estado.pool, id).await?;
    e.exigir(
        pedido
            .codigo
            .is_none_or(|c| nota.modelo == Modelo::Nfse && nfse::MOTIVOS.contains(&c)),
        "codigo",
        "só na NFS-e: 1, 2 ou 9",
    );
    e.concluir()?;
    cancelar_nota(estado, &nota, &pedido.justificativa, pedido.codigo).await
}

/// Código do motivo na NFS-e, quando o pedido não diz: outros.
const OUTROS: u8 = 9;

async fn cancelar_nota(
    estado: &AppState,
    nota: &Nota,
    justificativa: &str,
    codigo: Option<u8>,
) -> Result<Cancelamento, ErroApi> {
    let id = nota.id;
    if let Some(outra) = nota.substituta_id {
        return Err(ErroApi::Conflito(format!(
            "a nota {id} foi substituída pela {outra}: cancele a {outra}"
        )));
    }
    let (evento, tarefas) = match nota.situacao {
        Situacao::Autorizada => (
            Some(cancelar_autorizada(estado, id, justificativa, codigo).await?),
            Vec::new(),
        ),
        s if s.pendente() => (None, agendar(estado, id, justificativa, codigo).await?),
        s => {
            return Err(ErroApi::Conflito(format!("a nota {id} está {s}")));
        }
    };
    Ok(Cancelamento {
        nota: notas::nota(&estado.pool, id).await?,
        evento,
        tarefas,
    })
}

/// Envia o evento 110111 de uma nota autorizada.
pub async fn cancelar_autorizada(
    estado: &AppState,
    id: i64,
    justificativa: &str,
    codigo: Option<u8>,
) -> Result<EventoFiscal, ErroApi> {
    let _trava = travar(estado, id)?;
    let nota = notas::nota(&estado.pool, id).await?;
    reemissao::exigir(&nota, &[Situacao::Autorizada])?;
    if nota.modelo == Modelo::Nfse {
        let codigo = codigo.unwrap_or(OUTROS);
        return registrado(nfse::cancelar(estado, &nota, codigo, justificativa).await?);
    }
    conferir_prazo(estado, &nota)?;
    let detalhe = DetalheEvento::Cancelamento {
        protocolo: eventos::protocolo(&nota)?,
        justificativa: justificativa.into(),
    };
    registrado(eventos::enviar(estado, &nota, detalhe, 1).await?)
}

fn travar(estado: &AppState, id: i64) -> Result<crate::travas::Guarda, ErroApi> {
    estado
        .travas
        .tentar(Trava::Nota(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a nota {id} está sendo processada")))
}

/// Evento registrado; a recusa da SEFAZ vira `422`.
pub fn registrado(evento: EventoFiscal) -> Result<EventoFiscal, ErroApi> {
    if evento.situacao == SituacaoEvento::Registrado {
        return Ok(evento);
    }
    Err(ErroApi::Rejeicao {
        nota_id: Some(evento.nota_id),
        cstat: evento.cstat,
        motivo: evento.motivo.unwrap_or_default(),
    })
}

/// O prazo da UF é conferido antes de enviar (configurável).
fn conferir_prazo(estado: &AppState, nota: &Nota) -> Result<(), ErroApi> {
    let config = estado.configuracoes();
    let prazo = match nota.modelo {
        Modelo::Nfce => Duration::minutes(i64::from(config.prazo_cancelamento_nfce_min)),
        Modelo::Nfe => Duration::hours(i64::from(config.prazo_cancelamento_nfe_h)),
        Modelo::Nfse => return Ok(()),
    };
    let autorizada = nota.data_autorizacao.unwrap_or(nota.data_emissao);
    let limite = Instante(autorizada.0 + prazo);
    if estado.agora() > limite.0 {
        return Err(ErroApi::Conflito(format!(
            "o prazo de cancelamento da nota {} terminou em {}",
            nota.id,
            limite.local().format("%d/%m/%Y %H:%M")
        )));
    }
    Ok(())
}

/// Agenda transmitir → cancelar.
async fn agendar(
    estado: &AppState,
    id: i64,
    justificativa: &str,
    codigo: Option<u8>,
) -> Result<Vec<Tarefa>, ErroApi> {
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let ja: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM tarefas WHERE nota_id = ? AND tipo = 'cancelar'
             AND estado IN ('pendente', 'executando'))",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if ja {
        return Err(ErroApi::Conflito(format!(
            "o cancelamento da nota {id} já está agendado"
        )));
    }
    let transmitir = NovaTarefa {
        max_tentativas: TENTATIVAS_DA_TRANSMISSAO,
        ..NovaTarefa::da_nota(TipoTarefa::Transmitir, id, estado.agora())
    };
    let transmitir = tarefas::criar(&mut tx, &transmitir).await?;
    let cancelar = NovaTarefa {
        depende_de: Some(transmitir),
        parametros: Some(json!({ "justificativa": justificativa, "codigo": codigo })),
        ..NovaTarefa::da_nota(TipoTarefa::Cancelar, id, estado.agora())
    };
    let cancelar = tarefas::criar(&mut tx, &cancelar).await?;
    tx.commit().await?;
    estado.sinais.fila.notify_one();
    Ok(vec![
        tarefas::tarefa(&estado.pool, transmitir).await?,
        tarefas::tarefa(&estado.pool, cancelar).await?,
    ])
}

// ───────────────────────────── substituição ─────────────────────────────

/// Pedido de cancelamento por substituição.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PedidoSubstituicao {
    /// Chave da nota que substitui esta.
    pub chave_substituta: String,
    /// Justificativa.
    pub justificativa: String,
}

/// Cancela a NFC-e por substituição (110112) a pedido.
pub async fn cancelar_por_substituicao(
    estado: &AppState,
    id: i64,
    mut pedido: PedidoSubstituicao,
) -> Result<Cancelamento, ErroApi> {
    let mut e = Erros::new();
    e.justificativa("justificativa", &mut pedido.justificativa, 255);
    let chave = e.conferir(
        "chave_substituta",
        ChaveAcesso::analisar(&pedido.chave_substituta),
    );
    e.concluir()?;
    let Some(chave) = chave else {
        return Err(ErroApi::campo("chave_substituta", "obrigatória"));
    };
    let _trava = travar(estado, id)?;
    let nota = notas::nota(&estado.pool, id).await?;
    if nota.modelo != Modelo::Nfce {
        return Err(ErroApi::Conflito(
            "o cancelamento por substituição só existe na NFC-e".into(),
        ));
    }
    reemissao::exigir(&nota, &[Situacao::Autorizada])?;
    if let Some(substituta) = notas::por_chave(&estado.pool, chave.como_str()).await? {
        reemissao::exigir(&substituta, &[Situacao::Autorizada])?;
        if substituta.id == id {
            return Err(ErroApi::campo("chave_substituta", "é a da própria nota"));
        }
    }
    let detalhe = DetalheEvento::CancelamentoSubstituicao {
        orgao_autor: eventos::chave(&nota)?.codigo_uf(),
        versao_aplicativo: VERSAO_APLICATIVO.into(),
        protocolo: eventos::protocolo(&nota)?,
        justificativa: pedido.justificativa,
        chave_substituta: chave,
    };
    let evento = registrado(eventos::enviar(estado, &nota, detalhe, 1).await?)?;
    Ok(Cancelamento {
        nota: notas::nota(&estado.pool, id).await?,
        evento: Some(evento),
        tarefas: Vec::new(),
    })
}

// ───────────────────────────── venda ─────────────────────────────

/// Resultado do cancelamento de uma venda.
#[derive(Debug, Serialize)]
pub struct VendaCancelada {
    /// Venda.
    pub venda: VendaCompleta,
    /// O que aconteceu com a nota dela.
    #[serde(flatten)]
    pub nota: Option<Cancelamento>,
}

/// Cancela a venda e a nota dela.
pub async fn cancelar_venda(
    estado: &AppState,
    id: i64,
    mut motivo: String,
) -> Result<VendaCancelada, ErroApi> {
    let _trava = estado
        .travas
        .tentar(Trava::Venda(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a venda {id} está sendo processada")))?;
    if vendas::venda(&estado.pool, id).await?.estado == EstadoVenda::Cancelada {
        return Err(ErroApi::Conflito(format!("a venda {id} já está cancelada")));
    }
    let nota = vigente(estado, id).await?;
    let mut e = Erros::new();
    if nota
        .as_ref()
        .is_some_and(|n| n.situacao != Situacao::Rejeitada)
    {
        // Vai no evento da nota.
        e.justificativa("motivo", &mut motivo, 255);
    } else {
        e.texto("motivo", &mut motivo, 255);
    }
    e.concluir()?;
    // Se a SEFAZ recusar o cancelamento da nota, a venda fica como está.
    let nota = match nota {
        Some(n) if n.situacao == Situacao::Rejeitada => Some(Cancelamento {
            nota: reemissao::descartar(estado, n.id).await?,
            evento: None,
            tarefas: Vec::new(),
        }),
        Some(n) => Some(cancelar_nota(estado, &n, &motivo, None).await?),
        None => None,
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    vendas::cancelar(&mut tx, id, &motivo, Instante(estado.agora())).await?;
    tx.commit().await?;
    Ok(VendaCancelada {
        venda: vendas::completa(&estado.pool, id).await?,
        nota,
    })
}

/// Nota que vale na venda (não a que foi substituída por outra).
async fn vigente(estado: &AppState, venda_id: i64) -> Result<Option<Nota>, ErroApi> {
    Ok(notas::da_venda(&estado.pool, venda_id)
        .await?
        .into_iter()
        .rfind(|n| !n.situacao.sem_efeito() && n.substituta_id.is_none()))
}
