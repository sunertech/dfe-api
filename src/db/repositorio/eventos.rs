//! Eventos fiscais das notas.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use super::cadastro::{inexistente, paginar};
use super::vendas::filtrar_periodo;
use crate::db::tipos::enum_texto;
use crate::erro::ErroApi;
use crate::rotas::extrair::{Lista, Paginacao};
use crate::tempo::Instante;

enum_texto! {
    /// Situação do evento.
    SituacaoEvento {
        /// Sem resposta da SEFAZ.
        Pendente = "pendente",
        /// Registrado.
        Registrado = "registrado",
        /// Recusado.
        Rejeitado = "rejeitado",
        /// Não chegou a ser enviado.
        Erro = "erro",
    }
}

/// Evento fiscal.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct EventoFiscal {
    /// Id.
    pub id: i64,
    /// Nota.
    pub nota_id: i64,
    /// `tpEvento`.
    pub tipo: String,
    /// `nSeqEvento`.
    pub sequencia: i64,
    /// Detalhe (justificativa, correção, chave substituta…).
    pub dados: Json<Value>,
    /// Situação.
    pub situacao: SituacaoEvento,
    /// `cStat`.
    pub cstat: Option<i64>,
    /// Motivo.
    pub motivo: Option<String>,
    /// Protocolo.
    pub protocolo: Option<String>,
    /// `dhEvento`.
    pub data_evento: Instante,
    /// `dhRegEvento`.
    pub data_registro: Option<Instante>,
    /// Criação.
    pub criado_em: Instante,
}

/// Grava o evento por enviar. Um do mesmo tipo e sequência que não foi registrado é
/// reaproveitado; `None` se já foi.
pub async fn preparar(
    pool: &SqlitePool,
    nota_id: i64,
    tipo: u32,
    sequencia: u8,
    dados: &Value,
    data: Instante,
) -> Result<Option<i64>, ErroApi> {
    Ok(sqlx::query_scalar(
        "INSERT INTO eventos_fiscais (nota_id, tipo, sequencia, dados, situacao, data_evento,
             criado_em)
         VALUES (?, ?, ?, ?, 'pendente', ?, ?)
         ON CONFLICT (nota_id, tipo, sequencia) DO UPDATE SET
             dados = excluded.dados, data_evento = excluded.data_evento,
             situacao = 'pendente', cstat = NULL, motivo = NULL
         WHERE situacao <> 'registrado'
         RETURNING id",
    )
    .bind(nota_id)
    .bind(tipo.to_string())
    .bind(i64::from(sequencia))
    .bind(Json(dados))
    .bind(data)
    .bind(Instante::agora())
    .fetch_optional(pool)
    .await?)
}

/// Resultado do envio.
#[derive(Debug, Clone)]
pub struct Resultado<'a> {
    /// Situação.
    pub situacao: SituacaoEvento,
    /// `cStat`.
    pub cstat: Option<u16>,
    /// Motivo.
    pub motivo: &'a str,
    /// Protocolo.
    pub protocolo: Option<&'a str>,
    /// Registro.
    pub registro: Option<Instante>,
}

/// Grava o resultado do envio.
pub async fn concluir(
    conexao: &mut SqliteConnection,
    id: i64,
    r: &Resultado<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE eventos_fiscais SET situacao = ?, cstat = ?, motivo = ?, protocolo = ?,
             data_registro = ? WHERE id = ?",
    )
    .bind(r.situacao)
    .bind(r.cstat.map(i64::from))
    .bind(r.motivo)
    .bind(r.protocolo)
    .bind(r.registro)
    .bind(id)
    .execute(conexao)
    .await?;
    Ok(())
}

/// Evento pelo id.
pub async fn evento(pool: &SqlitePool, id: i64) -> Result<EventoFiscal, ErroApi> {
    sqlx::query_as("SELECT * FROM eventos_fiscais WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("evento", id))
}

/// Eventos da nota.
pub async fn da_nota(pool: &SqlitePool, nota_id: i64) -> Result<Vec<EventoFiscal>, ErroApi> {
    Ok(
        sqlx::query_as("SELECT * FROM eventos_fiscais WHERE nota_id = ? ORDER BY id")
            .bind(nota_id)
            .fetch_all(pool)
            .await?,
    )
}

/// Filtro da lista.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroEventos {
    /// `tpEvento`.
    pub tipo: Option<String>,
    /// Situação.
    pub situacao: Option<SituacaoEvento>,
    /// Do dia.
    pub de: Option<NaiveDate>,
    /// Até o dia (inclusive).
    pub ate: Option<NaiveDate>,
}

/// Eventos, do mais novo para o mais antigo.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroEventos,
) -> Result<Lista<EventoFiscal>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM eventos_fiscais WHERE 1 = 1");
        if let Some(t) = &f.tipo {
            q.push(" AND tipo = ").push_bind(t.clone());
        }
        if let Some(s) = f.situacao {
            q.push(" AND situacao = ").push_bind(s);
        }
        filtrar_periodo(q, "data_evento", f.de, f.ate);
    };
    paginar(pool, pagina, "*", "id DESC", montar).await
}
