//! Consulta às notas e documentos auxiliares (`docs/endpoints.md` §9).

use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;

use super::extrair::{Consulta, Id, Lista, Paginacao};
use crate::db::repositorio::notas::{self, Dono, FiltroNotas, Historico, Nota, TipoXml};
use crate::db::repositorio::vendas;
use crate::dominio::configuracoes::FormatoCupom;
use crate::dominio::{documentos, reemissao};
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/notas", get(listar))
        .route("/v1/notas/{id}", get(detalhar))
        .route("/v1/notas/chave/{chave}", get(por_chave))
        .route("/v1/notas/{id}/xml", get(xml))
        .route("/v1/notas/{id}/cupom", get(cupom))
        .route("/v1/notas/{id}/historico", get(historico))
        .route("/v1/notas/{id}/payload", get(payload))
        .route("/v1/notas/{id}/descartar", post(descartar))
        .route("/v1/vendas/{id}/comprovante", get(comprovante))
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<FiltroNotas>,
) -> Result<Json<Lista<Nota>>, ErroApi> {
    notas::listar(&estado.pool, pagina, &filtro).await.map(Json)
}

async fn detalhar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Nota>, ErroApi> {
    notas::nota(&estado.pool, id).await.map(Json)
}

/// *Snapshot* da nota: é sobre ele que se aplicam as `correcoes` da reemissão.
async fn payload(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<dfe::entidade::Nota>, ErroApi> {
    notas::payload(&estado.pool, id).await.map(Json)
}

async fn descartar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Nota>, ErroApi> {
    reemissao::descartar(&estado, id).await.map(Json)
}

async fn por_chave(
    State(estado): State<AppState>,
    Path(chave): Path<String>,
) -> Result<Json<Nota>, ErroApi> {
    notas::por_chave(&estado.pool, &chave.replace(' ', ""))
        .await?
        .map(Json)
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("nenhuma nota com a chave {chave}")))
}

async fn historico(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<Historico>>, ErroApi> {
    notas::nota(&estado.pool, id).await?;
    notas::historico(&estado.pool, id).await.map(Json)
}

/// Arquivo com o tipo e o nome dados.
pub fn arquivo(tipo: &'static str, nome: &str, conteudo: Vec<u8>) -> Response {
    let mut resposta = conteudo.into_response();
    let cabecalhos = resposta.headers_mut();
    cabecalhos.insert(header::CONTENT_TYPE, HeaderValue::from_static(tipo));
    if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"{nome}\"")) {
        cabecalhos.insert(header::CONTENT_DISPOSITION, v);
    }
    resposta
}

#[derive(Deserialize)]
struct FiltroXml {
    tipo: Option<TipoDeXml>,
}

/// XMLs que a rota entrega.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum TipoDeXml {
    Autorizado,
    Assinado,
    Retorno,
}

async fn xml(
    State(estado): State<AppState>,
    Id(id): Id,
    Consulta(filtro): Consulta<FiltroXml>,
) -> Result<Response, ErroApi> {
    let nota = notas::nota(&estado.pool, id).await?;
    let tipo = match filtro.tipo.unwrap_or(TipoDeXml::Autorizado) {
        TipoDeXml::Autorizado => TipoXml::Autorizado,
        TipoDeXml::Assinado => TipoXml::Assinado,
        TipoDeXml::Retorno => TipoXml::Retorno,
    };
    let xml = notas::ler_xml(&estado.pool, Dono::Nota(id), tipo)
        .await?
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("a nota {id} não tem XML {tipo}")))?;
    let nome = format!(
        "{}-{tipo}.xml",
        nota.chave.unwrap_or_else(|| id.to_string())
    );
    Ok(arquivo("application/xml", &nome, xml.into_bytes()))
}

/// Forma do cupom ou do comprovante na query.
#[derive(Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Formato {
    #[default]
    Linhas,
    Dados,
    Pdf,
}

#[derive(Deserialize)]
struct FiltroCupom {
    #[serde(default)]
    formato: Formato,
    colunas: Option<i64>,
    colunas_condensado: Option<i64>,
}

async fn cupom(
    State(estado): State<AppState>,
    Id(id): Id,
    Consulta(f): Consulta<FiltroCupom>,
) -> Result<Response, ErroApi> {
    let nota = notas::nota(&estado.pool, id).await?;
    let largura =
        documentos::largura(&estado, nota.caixa_id, f.colunas, f.colunas_condensado).await?;
    let formato = match f.formato {
        Formato::Linhas => FormatoCupom::Linhas,
        Formato::Dados => FormatoCupom::Dados,
        Formato::Pdf => {
            let pdf = documentos::cupom_em_pdf(&estado, &nota, largura).await?;
            let nome = format!("cupom-{}-{}.pdf", nota.serie, nota.numero);
            return Ok(arquivo("application/pdf", &nome, pdf));
        }
    };
    let cupom: Option<Value> = documentos::cupom(&estado, &nota, formato, largura).await?;
    Ok(Json(cupom).into_response())
}

async fn comprovante(
    State(estado): State<AppState>,
    Id(id): Id,
    Consulta(f): Consulta<FiltroCupom>,
) -> Result<Response, ErroApi> {
    let venda = vendas::completa(&estado.pool, id).await?;
    let largura = documentos::largura(
        &estado,
        Some(venda.venda.caixa_id),
        f.colunas,
        f.colunas_condensado,
    )
    .await?;
    let comprovante = documentos::comprovante(&estado, &venda, largura).await?;
    Ok(match f.formato {
        Formato::Linhas => Json(comprovante).into_response(),
        Formato::Pdf => arquivo(
            "application/pdf",
            &format!("comprovante-{id}.pdf"),
            documentos::comprovante_em_pdf(&comprovante)?,
        ),
        Formato::Dados => {
            return Err(ErroApi::campo("formato", "use linhas ou pdf"));
        }
    })
}
