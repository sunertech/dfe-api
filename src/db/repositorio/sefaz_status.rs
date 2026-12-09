//! Último status conhecido do serviço de cada SEFAZ.

use serde::Serialize;
use sqlx::{FromRow, SqlitePool};

use crate::db::tipos::{Ambiente, Modelo};
use crate::erro::ErroApi;
use crate::tempo::Instante;

/// Status do serviço.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct StatusSefaz {
    /// UF.
    pub orgao: String,
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Em operação?
    pub operando: bool,
    /// `cStat` (ausente quando nem respondeu).
    pub cstat: Option<i64>,
    /// `xMotivo` ou o erro de comunicação.
    pub motivo: Option<String>,
    /// Tempo médio de resposta.
    pub tempo_medio_s: Option<i64>,
    /// Respostas boas seguidas.
    pub sucessos_seguidos: i64,
    /// Quando foi consultado.
    pub verificado_em: Instante,
}

/// Status de todos os órgãos.
pub async fn todos(pool: &SqlitePool) -> Result<Vec<StatusSefaz>, ErroApi> {
    Ok(
        sqlx::query_as("SELECT * FROM sefaz_status ORDER BY orgao, modelo, ambiente")
            .fetch_all(pool)
            .await?,
    )
}

/// Status de um órgão.
pub async fn buscar(
    pool: &SqlitePool,
    orgao: &str,
    modelo: Modelo,
    ambiente: Ambiente,
) -> Result<Option<StatusSefaz>, ErroApi> {
    Ok(
        sqlx::query_as(
            "SELECT * FROM sefaz_status WHERE orgao = ? AND modelo = ? AND ambiente = ?",
        )
        .bind(orgao)
        .bind(modelo)
        .bind(ambiente)
        .fetch_optional(pool)
        .await?,
    )
}

/// Grava o resultado de uma consulta, contando as respostas boas seguidas.
pub async fn gravar(pool: &SqlitePool, s: &StatusSefaz) -> Result<StatusSefaz, ErroApi> {
    Ok(sqlx::query_as(
        "INSERT INTO sefaz_status (orgao, modelo, ambiente, operando, cstat, motivo,
             tempo_medio_s, sucessos_seguidos, verificado_em)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?4, ?8)
         ON CONFLICT (orgao, modelo, ambiente) DO UPDATE SET
             operando = excluded.operando, cstat = excluded.cstat, motivo = excluded.motivo,
             tempo_medio_s = excluded.tempo_medio_s, verificado_em = excluded.verificado_em,
             sucessos_seguidos = CASE WHEN excluded.operando THEN sucessos_seguidos + 1 ELSE 0 END
         RETURNING *",
    )
    .bind(&s.orgao)
    .bind(s.modelo)
    .bind(s.ambiente)
    .bind(s.operando)
    .bind(s.cstat)
    .bind(&s.motivo)
    .bind(s.tempo_medio_s)
    .bind(s.verificado_em)
    .fetch_one(pool)
    .await?)
}
