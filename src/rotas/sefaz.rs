//! SEFAZ e contingência (`docs/endpoints.md` §3).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao};
use crate::db::repositorio::contingencias::{self, Contingencia, FiltroContingencias};
use crate::db::repositorio::emitentes;
use crate::db::repositorio::sefaz_status::{self, StatusSefaz};
use crate::db::tipos::Modelo;
use crate::dominio::contingencia::{self, EntradaManual};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::worker::monitor_sefaz;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/sefaz/status", get(status))
        .route("/v1/sefaz/status/consultar", post(consultar_status))
        .route("/v1/sincronizar", post(sincronizar))
        .route("/v1/contingencias", get(listar).post(abrir))
        .route("/v1/contingencias/{id}/encerrar", post(encerrar))
}

async fn status(State(estado): State<AppState>) -> Result<Json<Vec<StatusSefaz>>, ErroApi> {
    sefaz_status::todos(&estado.pool).await.map(Json)
}

/// Intervalo mínimo entre consultas pedidas pelo usuário.
const INTERVALO_MINIMO_S: i64 = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PedidoStatus {
    #[serde(default)]
    emitente_id: Option<i64>,
    modelo: Modelo,
}

async fn consultar_status(
    State(estado): State<AppState>,
    Corpo(pedido): Corpo<PedidoStatus>,
) -> Result<Json<StatusSefaz>, ErroApi> {
    let emitente = emitentes::do_pedido(&estado.pool, pedido.emitente_id).await?;
    let espera_s =
        monitor_sefaz::espera(&estado, &emitente, pedido.modelo, INTERVALO_MINIMO_S).await?;
    if espera_s > 0 {
        return Err(ErroApi::CedoDemais { espera_s });
    }
    monitor_sefaz::consultar(&estado, &emitente, pedido.modelo)
        .await
        .map(Json)
}

/// Chama os workers agora, sem esperar por eles.
async fn sincronizar(State(estado): State<AppState>) -> StatusCode {
    estado.sinais.sincronizador.notify_one();
    estado.sinais.reconciliador.notify_one();
    estado.sinais.fila.notify_one();
    StatusCode::ACCEPTED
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
