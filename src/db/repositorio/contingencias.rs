//! Contingências: períodos em que as notas são emitidas sem o autorizador da UF.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};

use super::cadastro::{inexistente, paginar};
use crate::db::tipos::{Modelo, enum_texto};
use crate::erro::ErroApi;
use crate::rotas::extrair::{Lista, Paginacao};
use crate::tempo::Instante;

enum_texto! {
    /// Tipo da contingência.
    TipoContingencia {
        /// Off-line (NFC-e).
        Offline = "offline",
        /// SVC-AN (NF-e).
        SvcAn = "svc_an",
        /// SVC-RS (NF-e).
        SvcRs = "svc_rs",
    }
}

/// Contingência.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Contingencia {
    /// Id.
    pub id: i64,
    /// Emitente.
    pub emitente_id: i64,
    /// Modelo.
    pub modelo: Modelo,
    /// Tipo.
    pub tipo: TipoContingencia,
    /// Justificativa (`xJust`).
    pub motivo: String,
    /// Aberta pela própria API?
    pub automatica: bool,
    /// Início (`dhCont`).
    pub inicio: Instante,
    /// Fim.
    pub fim: Option<Instante>,
}

/// Contingência a abrir.
#[derive(Debug, Clone)]
pub struct NovaContingencia {
    /// Emitente.
    pub emitente_id: i64,
    /// Modelo.
    pub modelo: Modelo,
    /// Tipo.
    pub tipo: TipoContingencia,
    /// Justificativa.
    pub motivo: String,
    /// Aberta pela própria API?
    pub automatica: bool,
    /// Início.
    pub inicio: Instante,
}

/// Contingência pelo id.
pub async fn contingencia(pool: &SqlitePool, id: i64) -> Result<Contingencia, ErroApi> {
    sqlx::query_as("SELECT * FROM contingencias WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("contingência", id))
}

/// Contingência aberta do emitente no modelo.
pub async fn aberta(
    pool: &SqlitePool,
    emitente_id: i64,
    modelo: Modelo,
) -> Result<Option<Contingencia>, ErroApi> {
    Ok(sqlx::query_as(
        "SELECT * FROM contingencias WHERE emitente_id = ? AND modelo = ? AND fim IS NULL",
    )
    .bind(emitente_id)
    .bind(modelo)
    .fetch_optional(pool)
    .await?)
}

/// Contingências abertas.
pub async fn abertas(pool: &SqlitePool) -> Result<Vec<Contingencia>, ErroApi> {
    Ok(
        sqlx::query_as("SELECT * FROM contingencias WHERE fim IS NULL ORDER BY id")
            .fetch_all(pool)
            .await?,
    )
}

/// Abre a contingência; `None` se o emitente já tem uma aberta no modelo.
pub async fn inserir(
    pool: &SqlitePool,
    nova: &NovaContingencia,
) -> Result<Option<Contingencia>, ErroApi> {
    Ok(sqlx::query_as(
        "INSERT INTO contingencias (emitente_id, modelo, tipo, motivo, automatica, inicio)
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING RETURNING *",
    )
    .bind(nova.emitente_id)
    .bind(nova.modelo)
    .bind(nova.tipo)
    .bind(&nova.motivo)
    .bind(nova.automatica)
    .bind(nova.inicio)
    .fetch_optional(pool)
    .await?)
}

/// Encerra; `None` se já estava encerrada.
pub async fn encerrar(
    pool: &SqlitePool,
    id: i64,
    fim: Instante,
) -> Result<Option<Contingencia>, ErroApi> {
    Ok(
        sqlx::query_as("UPDATE contingencias SET fim = ? WHERE id = ? AND fim IS NULL RETURNING *")
            .bind(fim)
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// Filtro da lista.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroContingencias {
    /// Só as abertas (`true`) ou só as encerradas (`false`).
    pub abertas: Option<bool>,
    /// Emitente.
    pub emitente_id: Option<i64>,
}

/// Contingências, da mais nova para a mais antiga.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroContingencias,
) -> Result<Lista<Contingencia>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM contingencias WHERE 1 = 1");
        match f.abertas {
            Some(true) => q.push(" AND fim IS NULL"),
            Some(false) => q.push(" AND fim IS NOT NULL"),
            None => q,
        };
        if let Some(id) = f.emitente_id {
            q.push(" AND emitente_id = ").push_bind(id);
        }
    };
    paginar(pool, pagina, "*", "id DESC", montar).await
}
