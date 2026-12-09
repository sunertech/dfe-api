//! Vendas (`docs/endpoints.md` §8).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao};
use crate::db::repositorio::validacao::Erros;
use crate::db::repositorio::vendas::{
    self, AlteracaoItem, AlteracaoVenda, EstadoVenda, FiltroVendas, ItemVenda, NovaVenda, NovoItem,
    NovoPagamento, PagamentoVenda, Venda, VendaCompleta,
};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/vendas", get(listar).post(criar))
        .route("/v1/vendas/{id}", get(detalhar).patch(alterar))
        .route("/v1/vendas/{id}/itens", post(acrescentar_item))
        .route(
            "/v1/vendas/{id}/itens/{item_id}",
            patch(alterar_item).delete(cancelar_item),
        )
        .route("/v1/vendas/{id}/pagamentos", post(acrescentar_pagamento))
        .route(
            "/v1/vendas/{id}/pagamentos/{pagamento_id}",
            delete(estornar_pagamento),
        )
        .route("/v1/vendas/{id}/cancelar", post(cancelar))
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroVendas>,
) -> Result<Json<Lista<Venda>>, ErroApi> {
    vendas::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

/// Venda com itens e pagamentos, como as rotas respondem.
async fn responder(estado: &AppState, id: i64) -> Result<Json<VendaCompleta>, ErroApi> {
    vendas::completa(&estado.pool, id).await.map(Json)
}

async fn criar(
    State(estado): State<AppState>,
    Corpo(nova): Corpo<NovaVenda>,
) -> Result<(StatusCode, Json<VendaCompleta>), ErroApi> {
    let id = vendas::criar(&estado, nova).await?;
    Ok((StatusCode::CREATED, responder(&estado, id).await?))
}

async fn detalhar(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<VendaCompleta>, ErroApi> {
    responder(&estado, id).await
}

async fn alterar(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(alteracao): Corpo<AlteracaoVenda>,
) -> Result<Json<VendaCompleta>, ErroApi> {
    vendas::alterar(&estado, id, alteracao).await?;
    responder(&estado, id).await
}

async fn acrescentar_item(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(item): Corpo<NovoItem>,
) -> Result<(StatusCode, Json<ItemVenda>), ErroApi> {
    let item = vendas::acrescentar_item(&estado, id, item).await?;
    Ok((StatusCode::CREATED, Json(item)))
}

async fn alterar_item(
    State(estado): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
    Corpo(alteracao): Corpo<AlteracaoItem>,
) -> Result<Json<ItemVenda>, ErroApi> {
    vendas::alterar_item(&estado, id, item, alteracao)
        .await
        .map(Json)
}

async fn cancelar_item(
    State(estado): State<AppState>,
    Path((id, item)): Path<(i64, i64)>,
) -> Result<StatusCode, ErroApi> {
    vendas::cancelar_item(&estado, id, item).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn acrescentar_pagamento(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(pagamento): Corpo<NovoPagamento>,
) -> Result<(StatusCode, Json<PagamentoVenda>), ErroApi> {
    let pagamento = vendas::acrescentar_pagamento(&estado, id, pagamento).await?;
    Ok((StatusCode::CREATED, Json(pagamento)))
}

async fn estornar_pagamento(
    State(estado): State<AppState>,
    Path((id, pagamento)): Path<(i64, i64)>,
) -> Result<StatusCode, ErroApi> {
    vendas::estornar_pagamento(&estado, id, pagamento).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancelamento {
    motivo: String,
}

#[derive(Serialize)]
struct VendaCancelada {
    venda: VendaCompleta,
}

async fn cancelar(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(mut pedido): Corpo<Cancelamento>,
) -> Result<Json<VendaCancelada>, ErroApi> {
    let mut e = Erros::new();
    e.texto("motivo", &mut pedido.motivo, 255);
    e.concluir()?;
    if vendas::venda(&estado.pool, id).await?.estado == EstadoVenda::Cancelada {
        return Err(ErroApi::Conflito(format!("a venda {id} já está cancelada")));
    }
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    vendas::cancelar(&mut tx, id, &pedido.motivo, Instante(estado.agora())).await?;
    tx.commit().await?;
    let venda = vendas::completa(&estado.pool, id).await?;
    Ok(Json(VendaCancelada { venda }))
}
