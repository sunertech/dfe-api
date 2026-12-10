//! Cancelamentos e eventos fiscais (`docs/endpoints.md` §9 e §11).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::Value;

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao, de_json};
use super::idempotencia::{self, Resultado};
use super::notas::arquivo;
use crate::db::repositorio::eventos::{self, EventoFiscal, FiltroEventos};
use crate::db::repositorio::notas::{self, Dono, TipoXml};
use crate::dominio::cancelamento::{self, Cancelamento};
use crate::dominio::eventos as dominio;
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/notas/{id}/cancelar", post(cancelar))
        .route(
            "/v1/notas/{id}/cancelar-substituicao",
            post(cancelar_por_substituicao),
        )
        .route("/v1/notas/{id}/carta-correcao", post(carta_correcao))
        .route("/v1/vendas/{id}/cancelar", post(cancelar_venda))
        .route("/v1/eventos", get(listar))
        .route("/v1/eventos/{id}", get(detalhar))
        .route("/v1/eventos/{id}/xml", get(xml))
}

/// `200` com o evento registrado; `202` com as tarefas agendadas.
fn responder(c: &Cancelamento) -> Resultado {
    let status = if c.tarefas.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((status, serde_json::to_value(c)?))
}

async fn cancelar(
    State(estado): State<AppState>,
    Path(id): Path<i64>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let (e, pedido) = (estado.clone(), corpo.clone());
    let rota = format!("POST /v1/notas/{id}/cancelar");
    idempotencia::executar(&estado, &cabecalhos, rota, &corpo, move |_| async move {
        responder(&cancelamento::cancelar(&e, id, de_json(pedido)?).await?)
    })
    .await
}

async fn cancelar_por_substituicao(
    State(estado): State<AppState>,
    Path(id): Path<i64>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let (e, pedido) = (estado.clone(), corpo.clone());
    let rota = format!("POST /v1/notas/{id}/cancelar-substituicao");
    idempotencia::executar(&estado, &cabecalhos, rota, &corpo, move |_| async move {
        let pedido = de_json(pedido)?;
        responder(&cancelamento::cancelar_por_substituicao(&e, id, pedido).await?)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CartaCorrecao {
    texto: String,
}

async fn carta_correcao(
    State(estado): State<AppState>,
    Path(id): Path<i64>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let (e, pedido) = (estado.clone(), corpo.clone());
    let rota = format!("POST /v1/notas/{id}/carta-correcao");
    idempotencia::executar(&estado, &cabecalhos, rota, &corpo, move |_| async move {
        let pedido: CartaCorrecao = de_json(pedido)?;
        let evento = dominio::carta_correcao(&e, id, pedido.texto).await?;
        let evento = cancelamento::registrado(evento)?;
        Ok((StatusCode::OK, serde_json::json!({ "evento": evento })))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelamentoDeVenda {
    motivo: String,
}

async fn cancelar_venda(
    State(estado): State<AppState>,
    Path(id): Path<i64>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let (e, pedido) = (estado.clone(), corpo.clone());
    let rota = format!("POST /v1/vendas/{id}/cancelar");
    idempotencia::executar(&estado, &cabecalhos, rota, &corpo, move |_| async move {
        let pedido: CancelamentoDeVenda = de_json(pedido)?;
        let v = cancelamento::cancelar_venda(&e, id, pedido.motivo).await?;
        let status = match &v.nota {
            Some(c) if !c.tarefas.is_empty() => StatusCode::ACCEPTED,
            _ => StatusCode::OK,
        };
        Ok((status, serde_json::to_value(v)?))
    })
    .await
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroEventos>,
) -> Result<Json<Lista<EventoFiscal>>, ErroApi> {
    eventos::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

async fn detalhar(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<EventoFiscal>, ErroApi> {
    eventos::evento(&estado.pool, id).await.map(Json)
}

async fn xml(State(estado): State<AppState>, Id(id): Id) -> Result<Response, ErroApi> {
    let evento = eventos::evento(&estado.pool, id).await?;
    let nota = notas::nota(&estado.pool, evento.nota_id).await?;
    let xml = notas::ler_xml(&estado.pool, Dono::Evento(id), TipoXml::EventoProcessado)
        .await?
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("o evento {id} não foi registrado")))?;
    let nome = format!(
        "{}-{}-{}-procEventoNFe.xml",
        nota.chave.unwrap_or_default(),
        evento.tipo,
        evento.sequencia
    );
    Ok(arquivo("application/xml", &nome, xml.into_bytes()))
}
