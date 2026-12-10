//! Rotas `/v1` e middlewares (plano §5, endpoints §1).
//!
//! Ordem, de fora para dentro: trace → CORS → `Host` → limite de corpo → timeout → token →
//! rota. Só `GET /v1/saude` dispensa o token; rota desconhecida sem token dá `401` (não revela
//! quais rotas existem).

pub mod backups;
pub mod cadastros;
pub mod comercial;
pub mod emissao;
pub mod emitentes;
pub mod eventos;
pub mod extrair;
pub mod idempotencia;
pub mod inutilizacoes;
pub mod notas;
pub mod notificacoes;
pub mod referencia;
pub mod relatorios;
pub mod sefaz;
pub mod sistema;
pub mod tabelas;
pub mod tarefas;
pub mod vendas;

use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::from_fn_with_state;
use axum::routing::{get, post};
use tower::limit::GlobalConcurrencyLimitLayer;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::seguranca::{host, token};

/// Tempo máximo de uma requisição: folga sobre o `timeout_nfe_ms` (60 s por padrão), para o PDV
/// receber a resposta da emissão em vez de um `408`.
pub const TIMEOUT_REQUISICAO: Duration = Duration::from_secs(120);

/// Emissões ao mesmo tempo, somando todas as rotas; as demais esperam a vez.
pub const EMISSOES_SIMULTANEAS: usize = 16;

/// Monta o roteador com todos os middlewares.
pub fn router(estado: AppState) -> Router {
    let limite = GlobalConcurrencyLimitLayer::new(EMISSOES_SIMULTANEAS);
    let publicas = Router::new().route("/v1/saude", get(sistema::saude));
    let protegidas = Router::new()
        .route("/v1/sistema", get(sistema::sistema))
        .route(
            "/v1/configuracoes",
            get(sistema::configuracoes).patch(sistema::alterar_configuracoes),
        )
        .route("/v1/tabelas", get(tabelas::listar))
        .route(
            "/v1/tabelas/atualizar",
            post(tabelas::atualizar).layer(DefaultBodyLimit::max(tabelas::LIMITE_PACOTE)),
        )
        .route(
            "/v1/tabelas/{tabela}/importar",
            post(tabelas::importar).layer(DefaultBodyLimit::max(tabelas::LIMITE_IMPORTACAO)),
        )
        .merge(referencia::rotas())
        .merge(emitentes::rotas())
        .merge(comercial::rotas())
        .merge(vendas::rotas())
        .merge(emissao::rotas().layer(limite))
        .merge(notas::rotas())
        .merge(notificacoes::rotas())
        .merge(sefaz::rotas())
        .merge(relatorios::rotas())
        .merge(backups::rotas())
        .merge(eventos::rotas())
        .merge(inutilizacoes::rotas())
        .merge(tarefas::rotas())
        .fallback(nao_encontrado)
        .layer(from_fn_with_state(estado.clone(), token::exigir_token));

    let mut app = publicas
        .merge(protegidas)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            TIMEOUT_REQUISICAO,
        ))
        .layer(DefaultBodyLimit::max(estado.config.limite_corpo_kb * 1024))
        .layer(from_fn_with_state(estado.clone(), host::validar_host));
    if let Some(cors) = cors(&estado.config.cors_origens) {
        app = app.layer(cors);
    }
    app.layer(TraceLayer::new_for_http()).with_state(estado)
}

/// CORS só com as origens listadas; `None` quando desligado.
fn cors(origens: &[String]) -> Option<CorsLayer> {
    let origens: Vec<HeaderValue> = origens
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    if origens.is_empty() {
        return None;
    }
    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origens))
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ])
            .allow_headers([
                header::AUTHORIZATION,
                header::CONTENT_TYPE,
                HeaderName::from_static("idempotency-key"),
            ])
            .max_age(Duration::from_secs(600)),
    )
}

async fn nao_encontrado() -> ErroApi {
    ErroApi::NaoEncontrado("rota inexistente".into())
}
