//! Inutilização de numeração (plano §7.7).

use chrono::{Datelike, Duration};
use dfe::comum::{CodigoIbge, Documento};
use dfe::comunicacao::retorno::RetornoInutilizacao;
use dfe::entidade::Inutilizacao as Pedido;
use serde::Deserialize;

use super::contexto;
use super::montagem;
use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::emitentes::{self, Emitente, MAIOR_NUMERO};
use crate::db::repositorio::inutilizacoes::{
    self, Faixa, Inutilizacao, Resultado, SituacaoInutilizacao,
};
use crate::db::repositorio::notas::{self, Dono, Mudanca, Nota, Situacao, TipoXml};
use crate::db::repositorio::tarefas::{self, NovaTarefa, TipoTarefa};
use crate::db::repositorio::validacao::Erros;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;

/// Situações de uma nota cujo número pode ser inutilizado: a SEFAZ não a tem.
pub const INUTILIZAVEIS: [Situacao; 5] = [
    Situacao::Criada,
    Situacao::Assinada,
    Situacao::Rejeitada,
    Situacao::Descartada,
    Situacao::Incerta,
];

/// Agenda a inutilização do número de uma nota.
pub async fn agendar(
    estado: &AppState,
    nota: &Nota,
    justificativa: &str,
    espera: Duration,
) -> Result<(), ErroApi> {
    let faixa = Faixa {
        emitente_id: nota.emitente_id,
        modelo: nota.modelo,
        ambiente: nota.ambiente,
        serie: nota.serie,
        inicial: nota.numero,
        ultimo: nota.numero,
        justificativa: justificativa.into(),
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let inutilizacao = inutilizacoes::preparar(&mut tx, &faixa).await?;
    let tarefa = NovaTarefa {
        inutilizacao_id: Some(inutilizacao.id),
        ..NovaTarefa::da_nota(TipoTarefa::Inutilizar, nota.id, estado.agora() + espera)
    };
    tarefas::criar(&mut tx, &tarefa).await?;
    tx.commit().await?;
    estado.sinais.fila.notify_one();
    Ok(())
}

/// Pedido de inutilização de uma faixa.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PedidoDeFaixa {
    /// Emitente (padrão: o único ativo).
    #[serde(default)]
    pub emitente_id: Option<i64>,
    /// Modelo.
    pub modelo: Modelo,
    /// Série.
    pub serie: i64,
    /// Primeiro número.
    pub numero_inicial: i64,
    /// Último número.
    pub numero_final: i64,
    /// Justificativa.
    pub justificativa: String,
}

/// Maior faixa de um pedido.
const FAIXA_MAXIMA: i64 = 10_000;

/// Inutiliza uma faixa. Sem resposta da SEFAZ, fica pendente e a fila tenta de novo.
pub async fn pedir(estado: &AppState, mut pedido: PedidoDeFaixa) -> Result<Inutilizacao, ErroApi> {
    let emitente = emitentes::do_pedido(&estado.pool, pedido.emitente_id).await?;
    let (inicial, ultimo) = (pedido.numero_inicial, pedido.numero_final);
    let mut e = Erros::new();
    e.justificativa("justificativa", &mut pedido.justificativa, 255);
    e.exigir(
        pedido.modelo != Modelo::Nfse,
        "modelo",
        "a NFS-e não tem inutilização",
    );
    e.exigir(
        (1..=MAIOR_NUMERO).contains(&inicial),
        "numero_inicial",
        "entre 1 e 999.999.999",
    );
    e.exigir(
        (inicial..=MAIOR_NUMERO).contains(&ultimo),
        "numero_final",
        "entre numero_inicial e 999.999.999",
    );
    e.exigir(
        ultimo - inicial < FAIXA_MAXIMA,
        "numero_final",
        "até 10.000 números por pedido",
    );
    e.concluir()?;
    let faixa = Faixa {
        emitente_id: emitente.id,
        modelo: pedido.modelo,
        ambiente: emitente.dados.ambiente,
        serie: pedido.serie,
        inicial,
        ultimo,
        justificativa: pedido.justificativa,
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let proximo: i64 = sqlx::query_scalar(
        "SELECT proximo_numero FROM series WHERE emitente_id = ? AND modelo = ? AND ambiente = ?
             AND serie = ?",
    )
    .bind(faixa.emitente_id)
    .bind(faixa.modelo)
    .bind(faixa.ambiente)
    .bind(faixa.serie)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ErroApi::campo("serie", "o emitente não tem esta série"))?;
    let usada: Option<(i64, Situacao)> = sqlx::query_as(
        "SELECT numero, situacao FROM notas WHERE emitente_id = ? AND modelo = ?
             AND ambiente = ? AND serie = ? AND numero BETWEEN ? AND ?
             AND situacao NOT IN ('rejeitada', 'descartada') LIMIT 1",
    )
    .bind(faixa.emitente_id)
    .bind(faixa.modelo)
    .bind(faixa.ambiente)
    .bind(faixa.serie)
    .bind(inicial)
    .bind(ultimo)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((numero, situacao)) = usada {
        return Err(ErroApi::Conflito(format!(
            "a nota de número {numero} está {situacao}"
        )));
    }
    if (inicial..=ultimo).contains(&proximo) {
        // Ninguém emite com um número da faixa enquanto ela é inutilizada.
        sqlx::query(
            "UPDATE series SET proximo_numero = ? WHERE emitente_id = ? AND modelo = ?
                 AND ambiente = ? AND serie = ?",
        )
        .bind(ultimo + 1)
        .bind(faixa.emitente_id)
        .bind(faixa.modelo)
        .bind(faixa.ambiente)
        .bind(faixa.serie)
        .execute(&mut *tx)
        .await?;
    }
    let inutilizacao = inutilizacoes::preparar(&mut tx, &faixa).await?;
    tx.commit().await?;
    match enviar(estado, inutilizacao.id).await {
        Err(ErroApi::Indisponivel(motivo)) => {
            tracing::info!(inutilizacao = inutilizacao.id, %motivo, "inutilização adiada");
            let tarefa = NovaTarefa {
                nota_id: None,
                inutilizacao_id: Some(inutilizacao.id),
                ..NovaTarefa::da_nota(TipoTarefa::Inutilizar, 0, estado.agora())
            };
            let mut conexao = estado.pool.acquire().await?;
            tarefas::criar(&mut conexao, &tarefa).await?;
            Ok(inutilizacao)
        }
        enviada => enviada,
    }
}

/// Envia a inutilização e grava o resultado. `Err` sem resposta da SEFAZ; a recusa vem no
/// registro.
pub async fn enviar(estado: &AppState, id: i64) -> Result<Inutilizacao, ErroApi> {
    let i = inutilizacoes::inutilizacao(&estado.pool, id).await?;
    if i.situacao == SituacaoInutilizacao::Homologada {
        return Ok(i);
    }
    let emitente: Registro<Emitente> = buscar(&estado.pool, i.emitente_id).await?;
    if emitente.dados.ambiente != i.ambiente {
        return Err(ErroApi::Conflito(format!(
            "a inutilização {id} é de {}, e o emitente está em outro ambiente",
            i.ambiente
        )));
    }
    let interno = |e: &dyn std::fmt::Display| ErroApi::Interno(e.to_string());
    let da_lib = montagem::emitente(estado, &emitente.dados).await?;
    let municipio = u32::try_from(emitente.dados.municipio_codigo).map_err(|e| interno(&e))?;
    let ano = montagem::agora_do_emitente(estado, &da_lib).await?.year();
    let pedido = Pedido {
        codigo_uf: CodigoIbge::new(municipio)
            .map_err(|e| interno(&e))?
            .codigo_uf(),
        ano: u16::try_from(ano).map_err(|e| interno(&e))?,
        emitente: Documento::analisar(&emitente.dados.documento).map_err(|e| interno(&e))?,
        modelo: i
            .modelo
            .da_lib()
            .ok_or_else(|| ErroApi::campo("modelo", "a NFS-e não tem inutilização"))?,
        serie: u16::try_from(i.serie).map_err(|e| interno(&e))?,
        inicio: u32::try_from(i.numero_inicial).map_err(|e| interno(&e))?,
        fim: u32::try_from(i.numero_final).map_err(|e| interno(&e))?,
        justificativa: i.justificativa.clone(),
    };
    let ctx = contexto::obter(estado, i.emitente_id).await?;
    let retorno = ctx.inutilizar(&pedido).await?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    match retorno {
        RetornoInutilizacao::Homologada {
            protocolo,
            xml_processado,
        } => {
            let r = Resultado {
                situacao: SituacaoInutilizacao::Homologada,
                cstat: Some(protocolo.status),
                motivo: &protocolo.motivo,
                protocolo: protocolo.numero.as_deref(),
                registro: protocolo.recebimento.map(|d| Instante(d.valor().to_utc())),
            };
            inutilizacoes::concluir(&mut tx, id, &r).await?;
            let tipo = TipoXml::InutilizacaoProcessada;
            notas::gravar_xml(&mut tx, Dono::Inutilizacao(id), tipo, &xml_processado).await?;
            marcar(&mut tx, &i, protocolo.status, &protocolo.motivo).await?;
        }
        RetornoInutilizacao::Rejeitada { cstat, motivo } => {
            let feita = ja_inutilizada(cstat, &i);
            let r = Resultado {
                situacao: if feita {
                    SituacaoInutilizacao::Homologada
                } else {
                    SituacaoInutilizacao::Rejeitada
                },
                cstat: Some(cstat),
                motivo: &motivo,
                protocolo: None,
                registro: None,
            };
            inutilizacoes::concluir(&mut tx, id, &r).await?;
            if feita {
                marcar(&mut tx, &i, cstat, &motivo).await?;
            }
        }
    }
    tx.commit().await?;
    inutilizacoes::inutilizacao(&estado.pool, id).await
}

/// A recusa diz que a faixa já está inutilizada (a resposta da primeira vez se perdeu)?
/// 563: a mesma faixa; 206 e 256: algum número dela, o que só basta quando ela é de um só.
fn ja_inutilizada(cstat: u16, i: &Inutilizacao) -> bool {
    cstat == 563 || (matches!(cstat, 206 | 256) && i.numero_inicial == i.numero_final)
}

/// Passa as notas da faixa para `inutilizada`.
async fn marcar(
    conexao: &mut sqlx::SqliteConnection,
    i: &Inutilizacao,
    cstat: u16,
    motivo: &str,
) -> Result<(), ErroApi> {
    let notas: Vec<(i64, Situacao)> = sqlx::query_as(
        "SELECT id, situacao FROM notas WHERE emitente_id = ? AND modelo = ? AND ambiente = ?
             AND serie = ? AND numero BETWEEN ? AND ?",
    )
    .bind(i.emitente_id)
    .bind(i.modelo)
    .bind(i.ambiente)
    .bind(i.serie)
    .bind(i.numero_inicial)
    .bind(i.numero_final)
    .fetch_all(&mut *conexao)
    .await?;
    for (id, situacao) in notas {
        if INUTILIZAVEIS.contains(&situacao) {
            let m = Mudanca::sefaz(Situacao::Inutilizada, cstat, motivo);
            notas::transicionar(conexao, id, &[situacao], &m).await?;
        }
    }
    Ok(())
}
