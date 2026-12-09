//! Cadastros (`docs/endpoints.md` §5 e §6): clientes e endereços, produtos, unidades, formas
//! de pagamento, perfis tributários, serviços e caixas.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cadastros::crud;
use super::extrair::{Corpo, Id};
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::{self, Registro};
use crate::db::repositorio::caixas::{Caixa, FormaPagamento};
use crate::db::repositorio::clientes::{self, Cliente, Endereco, EnderecoGravado};
use crate::db::repositorio::emitentes;
use crate::db::repositorio::perfis::Perfil;
use crate::db::repositorio::produtos::{self, Produto, Servico, Unidade};
use crate::dominio::simulacao::{self, Simulacao};
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .merge(crud::<Cliente>("/v1/clientes"))
        .route(
            "/v1/clientes/documento/{documento}",
            get(cliente_por_documento),
        )
        .route(
            "/v1/clientes/{id}/enderecos",
            get(enderecos).post(criar_endereco),
        )
        .route(
            "/v1/clientes/{id}/enderecos/{endereco_id}",
            patch(alterar_endereco).delete(remover_endereco),
        )
        .merge(crud::<Produto>("/v1/produtos"))
        .route("/v1/produtos/codigo/{codigo}", get(produto_por_codigo))
        .merge(crud::<Unidade>("/v1/unidades"))
        .merge(crud::<FormaPagamento>("/v1/formas-pagamento"))
        .merge(crud::<Perfil>("/v1/perfis-tributarios"))
        .route("/v1/perfis-tributarios/{id}/simular", post(simular))
        .merge(crud::<Servico>("/v1/servicos"))
        .merge(crud::<Caixa>("/v1/caixas"))
}

// ───────────────────────────── clientes ─────────────────────────────

async fn cliente_por_documento(
    State(estado): State<AppState>,
    Path(documento): Path<String>,
) -> Result<Json<Registro<Cliente>>, ErroApi> {
    clientes::por_documento(&estado.pool, &documento)
        .await?
        .map(Json)
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("cliente {documento} não existe")))
}

async fn enderecos(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<EnderecoGravado>>, ErroApi> {
    cadastro::buscar::<Cliente>(&estado.pool, id).await?;
    clientes::enderecos(&estado.pool, id).await.map(Json)
}

async fn criar_endereco(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(dados): Corpo<Endereco>,
) -> Result<(StatusCode, Json<EnderecoGravado>), ErroApi> {
    cadastro::buscar::<Cliente>(&estado.pool, id).await?;
    let endereco = clientes::criar_endereco(&estado, id, dados).await?;
    Ok((StatusCode::CREATED, Json(endereco)))
}

async fn alterar_endereco(
    State(estado): State<AppState>,
    Path((cliente, id)): Path<(i64, i64)>,
    Corpo(json): Corpo<Value>,
) -> Result<Json<EnderecoGravado>, ErroApi> {
    clientes::alterar_endereco(&estado, cliente, id, json)
        .await
        .map(Json)
}

async fn remover_endereco(
    State(estado): State<AppState>,
    Path((cliente, id)): Path<(i64, i64)>,
) -> Result<StatusCode, ErroApi> {
    clientes::remover_endereco(&estado.pool, cliente, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ───────────────────────────── produtos ─────────────────────────────

async fn produto_por_codigo(
    State(estado): State<AppState>,
    Path(codigo): Path<String>,
) -> Result<Json<Registro<Produto>>, ErroApi> {
    produtos::por_codigo(&estado.pool, &codigo)
        .await?
        .map(Json)
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("produto {codigo} não existe")))
}

// ───────────────────────────── simulação ─────────────────────────────

/// Pedido de simulação.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PedidoSimulacao {
    /// Emitente (padrão: o único ativo).
    emitente_id: Option<i64>,
    /// Valor unitário.
    valor: Escala4,
    /// Quantidade.
    #[serde(default = "um")]
    quantidade: Escala4,
    /// UF do destinatário (padrão: a do emitente).
    uf_destino: Option<String>,
    /// Data da operação (padrão: hoje).
    data: Option<NaiveDate>,
    /// NCM, para os tributos aproximados.
    ncm: Option<String>,
    /// Origem da mercadoria.
    #[serde(default)]
    origem: u8,
}

fn um() -> Escala4 {
    Escala4::de_bruto(10_000)
}

/// Resultado da simulação.
#[derive(Debug, Serialize)]
struct RespostaSimulacao {
    perfil_tributario_id: i64,
    #[serde(flatten)]
    simulacao: Simulacao,
}

async fn simular(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(p): Corpo<PedidoSimulacao>,
) -> Result<Json<RespostaSimulacao>, ErroApi> {
    let perfil: Registro<Perfil> = cadastro::buscar(&estado.pool, id).await?;
    let emitente = emitentes::do_pedido(&estado.pool, p.emitente_id).await?;
    let simulacao = simulacao::simular(
        &estado,
        &emitente,
        &perfil.dados,
        simulacao::Pedido {
            valor: p.valor,
            quantidade: p.quantidade,
            uf_destino: p.uf_destino,
            data: p.data,
            ncm: p.ncm,
            origem: p.origem,
        },
    )
    .await?;
    Ok(Json(RespostaSimulacao {
        perfil_tributario_id: id,
        simulacao,
    }))
}
