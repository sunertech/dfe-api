//! `/v1/saude` (pública) e `/v1/sistema`.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use serde_json::{Value, json};

use crate::estado::AppState;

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
}

/// `GET /v1/sistema`.
pub async fn sistema(State(estado): State<AppState>) -> Json<Sistema> {
    Json(Sistema {
        versao: env!("CARGO_PKG_VERSION"),
        iniciado_em: estado
            .iniciado_em
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        uptime_s: estado.uptime().as_secs(),
        host_loopback: estado.config.host_loopback(),
    })
}
