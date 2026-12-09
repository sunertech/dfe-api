//! Inutilizações (`docs/endpoints.md` §10).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::Value;

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao, de_json};
use super::idempotencia;
use super::notas::arquivo;
use crate::db::repositorio::emitentes;
use crate::db::repositorio::inutilizacoes::{
    self, FiltroInutilizacoes, Inutilizacao, Lacuna, SituacaoInutilizacao,
};
use crate::db::repositorio::notas::{self, Dono, TipoXml};
use crate::dominio::inutilizacao;
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/inutilizacoes", get(listar).post(inutilizar))
        .route("/v1/inutilizacoes/{id}", get(detalhar))
        .route("/v1/inutilizacoes/{id}/xml", get(xml))
        .route("/v1/series/{id}/lacunas", get(lacunas))
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroInutilizacoes>,
) -> Result<Json<Lista<Inutilizacao>>, ErroApi> {
    inutilizacoes::listar(&estado.pool, pagina, &filtro)
        .await
        .map(Json)
}

/// `201` homologada, `202` sem resposta da SEFAZ (a fila tenta de novo), `422` recusada.
async fn inutilizar(
    State(estado): State<AppState>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let (e, pedido) = (estado.clone(), corpo.clone());
    let rota = "POST /v1/inutilizacoes".into();
    idempotencia::executar(&estado, &cabecalhos, rota, &corpo, move |_| async move {
        let i = inutilizacao::pedir(&e, de_json(pedido)?).await?;
        match i.situacao {
            SituacaoInutilizacao::Homologada => Ok((StatusCode::CREATED, serde_json::to_value(i)?)),
            SituacaoInutilizacao::Pendente => Ok((StatusCode::ACCEPTED, serde_json::to_value(i)?)),
            _ => Err(ErroApi::Rejeicao {
                nota_id: None,
                cstat: i.cstat,
                motivo: i.motivo.unwrap_or_default(),
            }),
        }
    })
    .await
}

async fn detalhar(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Inutilizacao>, ErroApi> {
    inutilizacoes::inutilizacao(&estado.pool, id)
        .await
        .map(Json)
}

async fn xml(State(estado): State<AppState>, Id(id): Id) -> Result<Response, ErroApi> {
    let i = inutilizacoes::inutilizacao(&estado.pool, id).await?;
    let tipo = TipoXml::InutilizacaoProcessada;
    let xml = notas::ler_xml(&estado.pool, Dono::Inutilizacao(id), tipo)
        .await?
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("a inutilização {id} não tem XML")))?;
    let nome = format!(
        "{}-{}-{}-{}-procInutNFe.xml",
        i.modelo, i.serie, i.numero_inicial, i.numero_final
    );
    Ok(arquivo("application/xml", &nome, xml.into_bytes()))
}

/// Números que a série pulou ou cuja nota não foi autorizada.
async fn lacunas(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Vec<Lacuna>>, ErroApi> {
    let serie = emitentes::serie(&estado.pool, id).await?;
    inutilizacoes::lacunas(&estado.pool, &serie).await.map(Json)
}
