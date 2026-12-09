//! SEFAZ e contingência (`docs/endpoints.md` §3).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao};
use crate::db::repositorio::contingencias::{self, Contingencia, FiltroContingencias};
use crate::dominio::contingencia::{self, EntradaManual};
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/contingencias", get(listar).post(abrir))
        .route("/v1/contingencias/{id}/encerrar", post(encerrar))
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroContingencias>,
) -> Result<Json<Lista<Contingencia>>, ErroApi> {
    contingencias::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

async fn abrir(
    State(estado): State<AppState>,
    Corpo(pedido): Corpo<EntradaManual>,
) -> Result<(StatusCode, Json<Contingencia>), ErroApi> {
    let c = contingencia::abrir_manual(&estado, pedido).await?;
    Ok((StatusCode::CREATED, Json(c)))
}

async fn encerrar(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Contingencia>, ErroApi> {
    contingencia::encerrar(&estado, id).await.map(Json)
}
