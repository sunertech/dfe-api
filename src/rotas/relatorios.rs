//! Exportação e relatórios (`docs/endpoints.md` §13).

use std::fs::File;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::stream::unfold;
use serde::Deserialize;
use tokio::io::AsyncReadExt;

use super::extrair::Consulta;
use crate::dominio::exportacao::{self, FiltroExportacao};
use crate::dominio::relatorios::{
    self, AgruparFaturamento, AgruparTributos, Faturamento, GrupoTributos, Periodo, Resumo,
};
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/exportacoes/xml", get(exportar))
        .route("/v1/relatorios/resumo", get(resumo))
        .route("/v1/relatorios/faturamento", get(faturamento))
        .route("/v1/relatorios/tributos", get(tributos))
}

/// Pedaço lido de cada vez.
const PEDACO: usize = 64 * 1024;

/// Arquivo para baixar, lido aos poucos.
pub fn baixar(arquivo: File, tipo: &'static str, nome: &str) -> Response {
    let tamanho = arquivo.metadata().map(|m| m.len()).ok();
    let leitura = unfold(tokio::fs::File::from_std(arquivo), |mut a| async move {
        let mut pedaco = vec![0; PEDACO];
        match a.read(&mut pedaco).await {
            Ok(0) => None,
            Ok(n) => {
                pedaco.truncate(n);
                Some((Ok(pedaco), a))
            }
            Err(e) => Some((Err(e), a)),
        }
    });
    let mut resposta = Body::from_stream(leitura).into_response();
    let cabecalhos = resposta.headers_mut();
    cabecalhos.insert(header::CONTENT_TYPE, HeaderValue::from_static(tipo));
    if let Some(t) = tamanho {
        cabecalhos.insert(header::CONTENT_LENGTH, HeaderValue::from(t));
    }
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{nome}\"")) {
        cabecalhos.insert(header::CONTENT_DISPOSITION, v);
    }
    resposta
}

async fn exportar(
    State(estado): State<AppState>,
    Consulta(filtro): Consulta<FiltroExportacao>,
) -> Result<Response, ErroApi> {
    let zip = exportacao::gerar(&estado, &filtro).await?;
    let nome = format!("xmls-{}-a-{}.zip", filtro.de, filtro.ate);
    Ok(baixar(zip, "application/zip", &nome))
}

async fn resumo(
    State(estado): State<AppState>,
    Consulta(periodo): Consulta<Periodo>,
) -> Result<Json<Resumo>, ErroApi> {
    relatorios::resumo(&estado.pool, &periodo).await.map(Json)
}

#[derive(Deserialize)]
struct PorFaturamento {
    agrupar: Option<AgruparFaturamento>,
}

async fn faturamento(
    State(estado): State<AppState>,
    Consulta(periodo): Consulta<Periodo>,
    Consulta(p): Consulta<PorFaturamento>,
) -> Result<Json<Faturamento>, ErroApi> {
    let agrupar = p.agrupar.unwrap_or(AgruparFaturamento::Dia);
    relatorios::faturamento(&estado.pool, &periodo, agrupar)
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct PorTributos {
    agrupar: Option<AgruparTributos>,
}

async fn tributos(
    State(estado): State<AppState>,
    Consulta(periodo): Consulta<Periodo>,
    Consulta(p): Consulta<PorTributos>,
) -> Result<Json<Vec<GrupoTributos>>, ErroApi> {
    let agrupar = p.agrupar.unwrap_or(AgruparTributos::Cfop);
    relatorios::tributos(&estado.pool, &periodo, agrupar)
        .await
        .map(Json)
}
