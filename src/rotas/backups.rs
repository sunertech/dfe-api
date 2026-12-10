//! Backups (`docs/endpoints.md` §2).

use std::fs::File;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};

use super::relatorios::baixar;
use crate::dominio::backup::{self, Backup};
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/backups", get(listar).post(fazer))
        .route("/v1/backups/{nome}", get(baixar_backup))
}

async fn listar(State(estado): State<AppState>) -> Result<Json<Vec<Backup>>, ErroApi> {
    backup::listar(&estado).map(Json)
}

async fn fazer(State(estado): State<AppState>) -> Result<(StatusCode, Json<Backup>), ErroApi> {
    let feito = backup::fazer(&estado).await?;
    backup::apagar_antigos(&estado)?;
    Ok((StatusCode::CREATED, Json(feito)))
}

async fn baixar_backup(
    State(estado): State<AppState>,
    Path(nome): Path<String>,
) -> Result<Response, ErroApi> {
    let caminho = backup::caminho(&estado, &nome)?;
    let arquivo = File::open(caminho).map_err(|e| ErroApi::Interno(e.to_string()))?;
    Ok(baixar(arquivo, "application/vnd.sqlite3", &nome))
}
