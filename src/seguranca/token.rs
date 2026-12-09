//! Token de acesso (`Authorization: Bearer <DFE_TOKEN>`), comparado em tempo constante.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use subtle::ConstantTimeEq;

use crate::erro::ErroApi;
use crate::estado::AppState;

/// Gera um token novo: 32 bytes aleatórios em base64url (43 caracteres), para o `DFE_TOKEN`.
pub fn gerar_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `true` quando o header `Authorization` traz `Bearer <esperado>`.
pub fn token_valido(cabecalhos: &HeaderMap, esperado: &str) -> bool {
    let Some(valor) = cabecalhos
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some((esquema, token)) = valor.trim().split_once(' ') else {
        return false;
    };
    esquema.eq_ignore_ascii_case("bearer")
        && bool::from(token.trim().as_bytes().ct_eq(esperado.as_bytes()))
}

/// Middleware: recusa com `401` genérico quando o token não confere. O token nunca vai para
/// o log.
pub async fn exigir_token(State(estado): State<AppState>, req: Request, next: Next) -> Response {
    if token_valido(req.headers(), &estado.config.token) {
        next.run(req).await
    } else {
        ErroApi::NaoAutorizado.into_response()
    }
}
