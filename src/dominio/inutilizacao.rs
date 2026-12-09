//! Inutilização de numeração (plano §7.7).

use chrono::{Datelike, Duration};
use dfe::comum::{CodigoIbge, Documento};
use dfe::comunicacao::retorno::RetornoInutilizacao;
use dfe::entidade::Inutilizacao as Pedido;

use super::contexto;
use super::montagem;
use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::inutilizacoes::{
    self, Faixa, Inutilizacao, Resultado, SituacaoInutilizacao,
};
use crate::db::repositorio::notas::{self, Dono, Mudanca, Nota, Situacao, TipoXml};
use crate::db::repositorio::tarefas::{self, NovaTarefa, TipoTarefa};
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
