//! Fila de tarefas (`docs/endpoints.md` §12).

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};

use super::extrair::{Consulta, Id, Lista, Paginacao};
use crate::db::repositorio::tarefas::{self, FiltroTarefas, Tarefa};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/tarefas", get(listar))
        .route("/v1/tarefas/{id}", get(detalhar))
        .route("/v1/tarefas/{id}/reexecutar", post(reexecutar))
        .route("/v1/tarefas/{id}/cancelar", post(cancelar))
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroTarefas>,
) -> Result<Json<Lista<Tarefa>>, ErroApi> {
    tarefas::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

async fn detalhar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Tarefa>, ErroApi> {
    tarefas::tarefa(&estado.pool, id).await.map(Json)
}

async fn reexecutar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Tarefa>, ErroApi> {
    let t = tarefas::reexecutar(&estado.pool, id, Instante(estado.agora())).await?;
    estado.sinais.fila.notify_one();
    Ok(Json(t))
}

async fn cancelar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Tarefa>, ErroApi> {
    tarefas::cancelar(&estado.pool, id).await.map(Json)
}
