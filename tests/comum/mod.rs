//! Utilitários dos testes de integração: configuração de teste e chamadas ao roteador em
//! memória (sem abrir porta).

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, Response, header};
use dfe_api::config::Config;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

pub const TOKEN: &str = "token-de-teste-0123456789abcdef-XYZ";
pub const CHAVE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
pub const HOST: &str = "127.0.0.1:8750";

/// Configuração de teste com base em `dir` (storage, banco e logs dentro dele).
pub fn config(dir: &Path, extras: &[(&str, &str)]) -> Config {
    let mut vars: HashMap<String, String> = [("DFE_TOKEN", TOKEN), ("DFE_CHAVE_MESTRA", CHAVE)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    for (k, v) in extras {
        vars.insert((*k).to_string(), (*v).to_string());
    }
    Config::de_fonte(dir, |nome| vars.get(nome).cloned()).expect("configuração de teste")
}

/// Banco migrado (vazio) em `dir/banco.db`.
pub async fn banco_vazio(dir: &Path) -> sqlx::SqlitePool {
    let pool = dfe_api::db::criar(&dir.join("banco.db")).await.unwrap();
    dfe_api::db::migrar(&pool).await.unwrap();
    pool
}

/// Roteador com configuração de teste e banco vazio em `dir`.
pub async fn app(dir: &Path, extras: &[(&str, &str)]) -> Router {
    let pool = banco_vazio(dir).await;
    dfe_api::rotas::router(dfe_api::estado::Estado::new(config(dir, extras), pool))
}

/// Pedido com `Host` permitido; `token` = `None` não manda `Authorization`.
pub fn pedido(metodo: Method, uri: &str, token: Option<&str>) -> axum::http::request::Builder {
    let mut b = Request::builder()
        .method(metodo)
        .uri(uri)
        .header(header::HOST, HOST);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    b
}

/// Troca o `Host` do pedido (o builder acrescentaria um segundo).
pub fn com_host(mut req: Request<Body>, host: &str) -> Request<Body> {
    req.headers_mut()
        .insert(header::HOST, host.parse().expect("host válido"));
    req
}

/// `GET` autenticado.
pub fn get(uri: &str) -> Request<Body> {
    pedido(Method::GET, uri, Some(TOKEN))
        .body(Body::empty())
        .unwrap()
}

/// Executa o pedido no roteador.
pub async fn chamar(app: &Router, req: Request<Body>) -> Response<Body> {
    app.clone().oneshot(req).await.unwrap()
}

/// Corpo da resposta como JSON.
pub async fn json(resposta: Response<Body>) -> Value {
    let bytes = resposta.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        panic!(
            "corpo não é JSON ({e}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })
}

/// `Content-Type` da resposta.
pub fn tipo(resposta: &Response<Body>) -> String {
    resposta
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string()
}
