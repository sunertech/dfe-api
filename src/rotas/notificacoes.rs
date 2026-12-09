//! Notificações (SSE) e alertas (`docs/endpoints.md` §2).

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::Sse;
use axum::response::sse::{Event, KeepAlive};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{Stream, unfold};
use tokio::sync::broadcast::error::RecvError;

use super::extrair::{Consulta, Id, Lista, Paginacao};
use crate::db::repositorio::alertas::{self, Alerta, FiltroAlertas};
use crate::dominio::notificacoes::Notificacao;
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Intervalo do sinal de vida, que também descobre a conexão que caiu.
const SINAL_DE_VIDA: Duration = Duration::from_secs(15);

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/notificacoes", get(ouvir))
        .route("/v1/alertas", get(listar))
        .route("/v1/alertas/{id}/resolver", post(resolver))
}

/// `GET /v1/notificacoes`: fica aberta até o cliente ou o servidor sair.
async fn ouvir(
    State(estado): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let canal = estado.notificacoes.ouvir();
    let parada = estado.parada();
    let eventos = unfold((canal, parada), |(mut canal, mut parada)| async move {
        let evento = tokio::select! {
            biased;
            _ = parada.wait_for(|parou| *parou) => return None,
            recebida = canal.recv() => match recebida {
                Ok(n) => evento(&n),
                Err(RecvError::Lagged(n)) => Event::default()
                    .event("perdidas")
                    .data(format!("{{\"quantidade\":{n}}}")),
                Err(RecvError::Closed) => return None,
            },
        };
        Some((Ok(evento), (canal, parada)))
    });
    Sse::new(eventos).keep_alive(KeepAlive::new().interval(SINAL_DE_VIDA))
}

fn evento(n: &Notificacao) -> Event {
    Event::default()
        .id(n.id.to_string())
        .event(&n.tipo)
        .data(n.dados.to_string())
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroAlertas>,
) -> Result<Json<Lista<Alerta>>, ErroApi> {
    alertas::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

async fn resolver(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Alerta>, ErroApi> {
    alertas::resolver(&estado.pool, id).await.map(Json)
}
