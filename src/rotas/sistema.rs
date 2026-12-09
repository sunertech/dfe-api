//! `/v1/saude` (pública) e `/v1/sistema`.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::FromRow;

use super::extrair::Corpo;
use crate::db;
use crate::db::inicial::CHAVE_BANCO_INICIAL;
use crate::db::repositorio::contingencias::{self, Contingencia};
use crate::db::tipos::Ambiente;
use crate::dominio::configuracoes;
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::provedor::Estatisticas;
use crate::tempo::Instante;

/// `GET /v1/saude`: só liveness, sem dados (decisão A5).
pub async fn saude() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

/// Resposta de `GET /v1/sistema`.
#[derive(Debug, Serialize)]
pub struct Sistema {
    /// Versão do binário.
    pub versao: &'static str,
    /// Subida do servidor (UTC).
    pub iniciado_em: String,
    /// Segundos desde a subida.
    pub uptime_s: u64,
    /// `true` quando escuta só na interface local.
    pub host_loopback: bool,
    /// Banco.
    pub banco: Banco,
    /// Cache do Provedor.
    pub cache: Estatisticas,
    /// Emitentes ativos.
    pub emitentes: Vec<EmitenteResumo>,
    /// Contingências abertas.
    pub contingencias_abertas: Vec<Contingencia>,
    /// Alertas por resolver.
    pub alertas_abertos: i64,
    /// Notas que ainda dependem da SEFAZ.
    pub notas_pendentes: i64,
}

/// Emitente em `GET /v1/sistema`.
#[derive(Debug, Serialize, FromRow)]
pub struct EmitenteResumo {
    /// Id.
    pub id: i64,
    /// Razão social.
    pub razao_social: String,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Validade do certificado ativo (`null` sem certificado).
    pub certificado_valido_ate: Option<Instante>,
}

/// Situação do banco em `GET /v1/sistema`.
#[derive(Debug, Serialize)]
pub struct Banco {
    /// Última migração aplicada.
    pub versao_migracao: Option<i64>,
    /// Banco inicial de origem (`gerado_em`, `versao_api`, `migracao`); `null` se o banco não
    /// veio de um.
    pub banco_inicial: Option<Value>,
}

/// `GET /v1/sistema`.
pub async fn sistema(State(estado): State<AppState>) -> Result<Json<Sistema>, ErroApi> {
    let interno = |e: &dyn std::fmt::Display| ErroApi::Interno(e.to_string());
    let versao_migracao = db::versao(&estado.pool).await.map_err(|e| interno(&e))?;
    let banco_inicial: Option<String> =
        sqlx::query_scalar("SELECT valor FROM configuracoes WHERE chave = ?")
            .bind(CHAVE_BANCO_INICIAL)
            .fetch_optional(&estado.pool)
            .await
            .map_err(|e| interno(&e))?;
    let emitentes = sqlx::query_as(
        "SELECT e.id, e.razao_social, e.ambiente, c.valido_ate AS certificado_valido_ate
         FROM emitentes e LEFT JOIN certificados c ON c.emitente_id = e.id AND c.ativo = 1
         WHERE e.ativo = 1 ORDER BY e.id",
    )
    .fetch_all(&estado.pool)
    .await?;
    let alertas_abertos =
        sqlx::query_scalar("SELECT COUNT(*) FROM alertas WHERE resolvido_em IS NULL")
            .fetch_one(&estado.pool)
            .await?;
    let notas_pendentes = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notas WHERE situacao IN
             ('criada', 'assinada', 'transmitindo', 'contingencia', 'incerta')",
    )
    .fetch_one(&estado.pool)
    .await?;
    Ok(Json(Sistema {
        versao: env!("CARGO_PKG_VERSION"),
        iniciado_em: estado
            .iniciado_em
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        uptime_s: estado.uptime().as_secs(),
        host_loopback: estado.config.host_loopback(),
        banco: Banco {
            versao_migracao,
            banco_inicial: banco_inicial.and_then(|v| serde_json::from_str(&v).ok()),
        },
        cache: estado.provedor.estatisticas().await,
        emitentes,
        contingencias_abertas: contingencias::abertas(&estado.pool).await?,
        alertas_abertos,
        notas_pendentes,
    }))
}

/// Configurações com a situação do segredo (nunca o valor).
async fn configuracoes_json(estado: &AppState) -> Result<Json<Value>, ErroApi> {
    let mut corpo = serde_json::to_value(&*estado.configuracoes())?;
    corpo["responsavel_tecnico_csrt_configurado"] =
        configuracoes::csrt_configurado(&estado.pool).await?.into();
    Ok(Json(corpo))
}

/// `GET /v1/configuracoes`.
pub async fn configuracoes(State(estado): State<AppState>) -> Result<Json<Value>, ErroApi> {
    configuracoes_json(&estado).await
}

/// `PATCH /v1/configuracoes`: *merge patch*; `null` volta ao padrão.
pub async fn alterar_configuracoes(
    State(estado): State<AppState>,
    Corpo(mut alteracoes): Corpo<Value>,
) -> Result<Json<Value>, ErroApi> {
    if let Some(objeto) = alteracoes.as_object_mut() {
        objeto.remove("responsavel_tecnico_csrt_configurado");
    }
    estado.alterar_configuracoes(alteracoes).await?;
    configuracoes_json(&estado).await
}
