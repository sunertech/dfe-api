//! Rotas CRUD padrão dos cadastros (`docs/endpoints.md` §6).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::Value;

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao};
use crate::db::repositorio::cadastro::{self, Cadastro, Filtro, Registro, Remocao};
use crate::erro::ErroApi;
use crate::estado::AppState;

/// `GET|POST {caminho}` e `GET|PATCH|DELETE {caminho}/{id}`.
pub fn crud<C: Cadastro>(caminho: &str) -> Router<AppState> {
    Router::new()
        .route(caminho, get(listar::<C>).post(criar::<C>))
        .route(
            &format!("{caminho}/{{id}}"),
            get(detalhar::<C>).patch(alterar::<C>).delete(remover::<C>),
        )
}

/// Lista paginada (`?busca=&arquivados=`).
pub async fn listar<C: Cadastro>(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<Filtro>,
) -> Result<Json<Lista<Registro<C>>>, ErroApi> {
    cadastro::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

/// Cria.
pub async fn criar<C: Cadastro>(
    State(estado): State<AppState>,
    Corpo(json): Corpo<Value>,
) -> Result<(StatusCode, Json<Registro<C>>), ErroApi> {
    let registro = cadastro::criar(&estado, json).await?;
    Ok((StatusCode::CREATED, Json(registro)))
}

/// Detalha.
pub async fn detalhar<C: Cadastro>(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Registro<C>>, ErroApi> {
    cadastro::buscar(&estado.pool, id).await.map(Json)
}

/// Altera (*merge patch*).
pub async fn alterar<C: Cadastro>(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(json): Corpo<Value>,
) -> Result<Json<Registro<C>>, ErroApi> {
    cadastro::alterar(&estado, id, json).await.map(Json)
}

/// Remove, arquiva ou desativa.
pub async fn remover<C: Cadastro>(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Remocao>, ErroApi> {
    cadastro::remover::<C>(&estado, id).await.map(Json)
}
