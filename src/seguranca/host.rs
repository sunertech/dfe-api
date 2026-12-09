//! Validação do header `Host` contra `DFE_HOSTS_PERMITIDOS` (proteção contra DNS-rebinding:
//! uma página web maliciosa que resolve o próprio domínio para 127.0.0.1).

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::erro::ErroApi;
use crate::estado::AppState;

/// Tira a porta de um `Host` (`localhost:8750` → `localhost`, `[::1]:8750` → `[::1]`).
pub fn sem_porta(host: &str) -> &str {
    if host.starts_with('[') {
        return match host.find(']') {
            Some(fim) => &host[..=fim],
            None => host,
        };
    }
    match host.rsplit_once(':') {
        Some((nome, porta)) if !porta.is_empty() && porta.bytes().all(|b| b.is_ascii_digit()) => {
            nome
        }
        _ => host,
    }
}

/// `true` quando o host (com ou sem porta) está na lista (já em minúsculas).
pub fn host_permitido(host: &str, permitidos: &[String]) -> bool {
    let nome = sem_porta(host.trim()).to_ascii_lowercase();
    permitidos.contains(&nome)
}

/// Middleware: recusa com `403` quando o `Host` (ou a autoridade da URI, no HTTP/2) não é
/// permitido ou quando vem mais de um `Host`.
pub async fn validar_host(State(estado): State<AppState>, req: Request, next: Next) -> Response {
    let mut valores = req.headers().get_all(header::HOST).iter();
    let host = match (valores.next(), valores.next()) {
        (Some(unico), None) => unico.to_str().ok().map(str::to_string),
        (None, _) => req.uri().authority().map(|a| a.host().to_string()),
        (Some(_), Some(_)) => None,
    };
    match host {
        Some(h) if host_permitido(&h, &estado.config.hosts_permitidos) => next.run(req).await,
        outro => {
            tracing::warn!(host = ?outro, "requisição recusada: Host não permitido");
            ErroApi::HostNaoPermitido.into_response()
        }
    }
}
