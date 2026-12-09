//! Alertas: o que precisa da atenção de alguém.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use crate::db::tipos::enum_texto;
use crate::erro::ErroApi;
use crate::tempo::Instante;

enum_texto! {
    /// Gravidade do alerta.
    Severidade {
        /// Informação.
        Info = "info",
        /// Aviso.
        Aviso = "aviso",
        /// Crítico.
        Critico = "critico",
    }
}

/// Alerta.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Alerta {
    /// Id.
    pub id: i64,
    /// Tipo (`rejeicao_contingencia`, `falha_xsd`…).
    pub tipo: String,
    /// Gravidade.
    pub severidade: Severidade,
    /// Mensagem.
    pub mensagem: String,
    /// Nota.
    pub nota_id: Option<i64>,
    /// Criação.
    pub criado_em: Instante,
    /// Resolução.
    pub resolvido_em: Option<Instante>,
}

const COLUNAS: &str = "id, tipo, severidade, mensagem, nota_id, criado_em, resolvido_em";

/// Alerta a abrir.
#[derive(Debug, Clone)]
pub struct NovoAlerta {
    /// Tipo.
    pub tipo: &'static str,
    /// Gravidade.
    pub severidade: Severidade,
    /// Mensagem.
    pub mensagem: String,
    /// Nota.
    pub nota_id: Option<i64>,
}

/// Abre o alerta. Se já há um aberto do mesmo tipo para a mesma nota, só atualiza a mensagem
/// e a gravidade; devolve o alerta quando ele é novo ou ficou mais grave.
pub async fn abrir(pool: &SqlitePool, novo: &NovoAlerta) -> Result<Option<Alerta>, ErroApi> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let aberto: Option<(i64, Severidade)> = sqlx::query_as(
        "SELECT id, severidade FROM alertas
         WHERE tipo = ? AND nota_id IS ? AND resolvido_em IS NULL LIMIT 1",
    )
    .bind(novo.tipo)
    .bind(novo.nota_id)
    .fetch_optional(&mut *tx)
    .await?;
    let alerta: Alerta =
        match aberto {
            Some((id, _)) => sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "UPDATE alertas SET severidade = ?, mensagem = ? WHERE id = ? RETURNING {COLUNAS}"
            )))
            .bind(novo.severidade)
            .bind(&novo.mensagem)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?,
            None => {
                sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "INSERT INTO alertas (tipo, severidade, mensagem, nota_id, criado_em)
                 VALUES (?, ?, ?, ?, ?) RETURNING {COLUNAS}"
                )))
                .bind(novo.tipo)
                .bind(novo.severidade)
                .bind(&novo.mensagem)
                .bind(novo.nota_id)
                .bind(Instante::agora())
                .fetch_one(&mut *tx)
                .await?
            }
        };
    tx.commit().await?;
    let igual = aberto.is_some_and(|(_, s)| s == novo.severidade);
    Ok((!igual).then_some(alerta))
}

/// Resolve os alertas abertos do tipo (de uma nota ou os gerais).
pub async fn resolver_tipo(
    pool: &SqlitePool,
    tipo: &str,
    nota_id: Option<i64>,
) -> Result<(), ErroApi> {
    sqlx::query(
        "UPDATE alertas SET resolvido_em = ?
         WHERE tipo = ? AND nota_id IS ? AND resolvido_em IS NULL",
    )
    .bind(Instante::agora())
    .bind(tipo)
    .bind(nota_id)
    .execute(pool)
    .await?;
    Ok(())
}
