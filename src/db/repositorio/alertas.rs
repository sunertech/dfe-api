//! Alertas: o que precisa da atenção de alguém.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};

use super::cadastro::{inexistente, paginar};
use crate::db::tipos::enum_texto;
use crate::erro::ErroApi;
use crate::rotas::extrair::{Lista, Paginacao};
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

/// Filtro da lista.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroAlertas {
    /// Os resolvidos (`true`) ou os abertos (`false`, o padrão).
    #[serde(default)]
    pub resolvidos: bool,
    /// Gravidade.
    pub severidade: Option<Severidade>,
    /// Tipo.
    pub tipo: Option<String>,
}

/// Alertas, do mais novo para o mais antigo.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroAlertas,
) -> Result<Lista<Alerta>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM alertas WHERE resolvido_em ");
        q.push(if f.resolvidos {
            "IS NOT NULL"
        } else {
            "IS NULL"
        });
        if let Some(s) = f.severidade {
            q.push(" AND severidade = ").push_bind(s);
        }
        if let Some(t) = &f.tipo {
            q.push(" AND tipo = ").push_bind(t.clone());
        }
    };
    paginar(pool, pagina, COLUNAS, "id DESC", montar).await
}

/// Resolve um alerta (o já resolvido fica como está).
pub async fn resolver(pool: &SqlitePool, id: i64) -> Result<Alerta, ErroApi> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE alertas SET resolvido_em = coalesce(resolvido_em, ?) WHERE id = ?
         RETURNING {COLUNAS}"
    )))
    .bind(Instante::agora())
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| inexistente("alerta", id))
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
