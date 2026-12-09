//! Inutilizações de numeração.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use super::cadastro::{inexistente, paginar};
use super::emitentes::Serie;
use super::vendas::filtrar_periodo;
use crate::db::tipos::{Ambiente, Modelo, enum_texto};
use crate::erro::ErroApi;
use crate::rotas::extrair::{Lista, Paginacao};
use crate::tempo::Instante;

enum_texto! {
    /// Situação da inutilização.
    SituacaoInutilizacao {
        /// Por enviar ou sem resposta.
        Pendente = "pendente",
        /// Homologada.
        Homologada = "homologada",
        /// Recusada.
        Rejeitada = "rejeitada",
        /// Desistiu-se dela (a nota existia).
        Erro = "erro",
    }
}

/// Inutilização.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Inutilizacao {
    /// Id.
    pub id: i64,
    /// Emitente.
    pub emitente_id: i64,
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Série.
    pub serie: i64,
    /// Primeiro número.
    pub numero_inicial: i64,
    /// Último número.
    pub numero_final: i64,
    /// Justificativa.
    pub justificativa: String,
    /// Situação.
    pub situacao: SituacaoInutilizacao,
    /// `cStat`.
    pub cstat: Option<i64>,
    /// Motivo.
    pub motivo: Option<String>,
    /// Protocolo.
    pub protocolo: Option<String>,
    /// Homologação.
    pub data_registro: Option<Instante>,
    /// Criação.
    pub criado_em: Instante,
}

/// Faixa a inutilizar.
#[derive(Debug, Clone)]
pub struct Faixa {
    /// Emitente.
    pub emitente_id: i64,
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Série.
    pub serie: i64,
    /// Primeiro número.
    pub inicial: i64,
    /// Último número.
    pub ultimo: i64,
    /// Justificativa.
    pub justificativa: String,
}

/// Grava a faixa por inutilizar. A mesma faixa, recusada antes, é reaproveitada.
pub async fn preparar(conexao: &mut SqliteConnection, f: &Faixa) -> Result<Inutilizacao, ErroApi> {
    let existente: Option<Inutilizacao> = sqlx::query_as(
        "UPDATE inutilizacoes SET situacao = 'pendente', justificativa = ?, cstat = NULL,
             motivo = NULL
         WHERE emitente_id = ? AND modelo = ? AND ambiente = ? AND serie = ?
           AND numero_inicial = ? AND numero_final = ? AND situacao <> 'homologada'
         RETURNING *",
    )
    .bind(&f.justificativa)
    .bind(f.emitente_id)
    .bind(f.modelo)
    .bind(f.ambiente)
    .bind(f.serie)
    .bind(f.inicial)
    .bind(f.ultimo)
    .fetch_optional(&mut *conexao)
    .await?;
    if let Some(i) = existente {
        return Ok(i);
    }
    Ok(sqlx::query_as(
        "INSERT INTO inutilizacoes (emitente_id, modelo, ambiente, serie, numero_inicial,
             numero_final, justificativa, criado_em)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(f.emitente_id)
    .bind(f.modelo)
    .bind(f.ambiente)
    .bind(f.serie)
    .bind(f.inicial)
    .bind(f.ultimo)
    .bind(&f.justificativa)
    .bind(Instante::agora())
    .fetch_one(conexao)
    .await?)
}

/// Resultado do envio.
#[derive(Debug, Clone)]
pub struct Resultado<'a> {
    /// Situação.
    pub situacao: SituacaoInutilizacao,
    /// `cStat`.
    pub cstat: Option<u16>,
    /// Motivo.
    pub motivo: &'a str,
    /// Protocolo.
    pub protocolo: Option<&'a str>,
    /// Homologação.
    pub registro: Option<Instante>,
}

/// Grava o resultado do envio.
pub async fn concluir(
    conexao: &mut SqliteConnection,
    id: i64,
    r: &Resultado<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE inutilizacoes SET situacao = ?, cstat = ?, motivo = ?, protocolo = ?,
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

/// Inutilização pelo id.
pub async fn inutilizacao(pool: &SqlitePool, id: i64) -> Result<Inutilizacao, ErroApi> {
    sqlx::query_as("SELECT * FROM inutilizacoes WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("inutilização", id))
}

/// Números que faltam numa série.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow)]
pub struct Lacuna {
    /// Primeiro número.
    pub numero_inicial: i64,
    /// Último número.
    pub numero_final: i64,
    /// `sem_nota` (número pulado) ou a situação da nota (`rejeitada`, `descartada`).
    pub situacao: String,
    /// Nota.
    pub nota_id: Option<i64>,
}

/// Números que a série pulou, ou cuja nota não foi autorizada, e que não foram inutilizados.
pub async fn lacunas(pool: &SqlitePool, s: &Serie) -> Result<Vec<Lacuna>, ErroApi> {
    Ok(sqlx::query_as(
        "WITH da_serie AS (
             SELECT id, numero, situacao FROM notas
             WHERE emitente_id = ?1 AND modelo = ?2 AND ambiente = ?3 AND serie = ?4),
         feitas AS (
             SELECT numero_inicial, numero_final FROM inutilizacoes
             WHERE emitente_id = ?1 AND modelo = ?2 AND ambiente = ?3 AND serie = ?4
               AND situacao IN ('pendente', 'homologada')),
         ocupados (inicial, ultimo) AS (
             SELECT numero, numero FROM da_serie
             UNION ALL SELECT numero_inicial, numero_final FROM feitas
             UNION ALL SELECT ?5, ?5),
         anteriores AS (
             SELECT inicial, MAX(ultimo) OVER (ORDER BY inicial, ultimo
                 ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) AS ate
             FROM ocupados)
         SELECT ate + 1 AS numero_inicial, inicial - 1 AS numero_final,
             'sem_nota' AS situacao, NULL AS nota_id
         FROM anteriores WHERE inicial > ate + 1 AND inicial <= ?5
         UNION ALL
         SELECT numero, numero, situacao, id FROM da_serie
         WHERE situacao IN ('rejeitada', 'descartada')
           AND NOT EXISTS (SELECT 1 FROM feitas
                           WHERE da_serie.numero BETWEEN numero_inicial AND numero_final)
         ORDER BY 1",
    )
    .bind(s.emitente_id)
    .bind(s.modelo)
    .bind(s.ambiente)
    .bind(s.serie)
    .bind(s.proximo_numero)
    .fetch_all(pool)
    .await?)
}

/// Filtro da lista.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroInutilizacoes {
    /// Situação.
    pub situacao: Option<SituacaoInutilizacao>,
    /// Do dia.
    pub de: Option<NaiveDate>,
    /// Até o dia (inclusive).
    pub ate: Option<NaiveDate>,
}

/// Inutilizações, da mais nova para a mais antiga.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroInutilizacoes,
) -> Result<Lista<Inutilizacao>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM inutilizacoes WHERE 1 = 1");
        if let Some(s) = f.situacao {
            q.push(" AND situacao = ").push_bind(s);
        }
        filtrar_periodo(q, "criado_em", f.de, f.ate);
    };
    paginar(pool, pagina, "*", "id DESC", montar).await
}
