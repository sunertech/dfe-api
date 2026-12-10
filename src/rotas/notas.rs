//! Consulta às notas e documentos auxiliares (`docs/endpoints.md` §9).

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::extrair::{Consulta, Id, Lista, Paginacao};
use crate::db::repositorio::eventos::{self, EventoFiscal};
use crate::db::repositorio::notas::{self, Dono, FiltroNotas, Historico, Nota, Situacao, TipoXml};
use crate::db::repositorio::vendas;
use crate::db::tipos::Modelo;
use crate::dominio::configuracoes::FormatoCupom;
use crate::dominio::{contingencia, documentos, reconciliacao, reemissao};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;
use crate::worker::sincronizador;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/notas", get(listar))
        .route("/v1/notas/{id}", get(detalhar))
        .route("/v1/notas/chave/{chave}", get(por_chave))
        .route("/v1/notas/{id}/xml", get(xml))
        .route("/v1/notas/{id}/cupom", get(cupom))
        .route("/v1/notas/{id}/danfe", get(danfe))
        .route("/v1/notas/{id}/historico", get(historico))
        .route("/v1/notas/{id}/payload", get(payload))
        .route("/v1/notas/{id}/descartar", post(descartar))
        .route("/v1/notas/{id}/transmitir", post(transmitir))
        .route("/v1/notas/{id}/consultar", post(consultar))
        .route("/v1/notas/{id}/eventos", get(eventos_da_nota))
        .route("/v1/notas/pendentes", get(pendentes))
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
async fn payload(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Value>, ErroApi> {
    notas::payload(&estado.pool, id).await.map(Json)
}

async fn descartar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Nota>, ErroApi> {
    reemissao::descartar(&estado, id).await.map(Json)
}

/// Transmite agora uma nota `assinada` ou em `contingencia`.
async fn transmitir(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<(StatusCode, Json<Nota>), ErroApi> {
    let nota = notas::nota(&estado.pool, id).await?;
    let pendentes = [Situacao::Criada, Situacao::Assinada, Situacao::Contingencia];
    reemissao::exigir(&nota, &pendentes)?;
    // Numa tarefa própria: quem pediu pode desistir de esperar.
    let e = estado.clone();
    tokio::spawn(async move { sincronizador::transmitir(&e, id).await })
        .await
        .map_err(|e| ErroApi::Interno(e.to_string()))??
        .ok_or_else(|| ErroApi::Ocupado(format!("a nota {id} está sendo processada")))?;
    responder(&estado, id).await
}

/// Consulta a nota na SEFAZ e acerta a situação local.
async fn consultar(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<reconciliacao::Consulta>, ErroApi> {
    let e = estado.clone();
    tokio::spawn(async move { reconciliacao::consultar(&e, id).await })
        .await
        .map_err(|e| ErroApi::Interno(e.to_string()))?
        .map(Json)
}

async fn eventos_da_nota(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<EventoFiscal>>, ErroApi> {
    notas::nota(&estado.pool, id).await?;
    eventos::da_nota(&estado.pool, id).await.map(Json)
}

/// Situação da nota depois de falar com a SEFAZ: `200` resolvida, `202` ainda pendente,
/// `422` recusada.
pub async fn responder(estado: &AppState, id: i64) -> Result<(StatusCode, Json<Nota>), ErroApi> {
    let nota = notas::nota(&estado.pool, id).await?;
    match nota.situacao {
        Situacao::Rejeitada | Situacao::Denegada => Err(ErroApi::Rejeicao {
            nota_id: Some(id),
            cstat: nota.cstat,
            motivo: nota.motivo.unwrap_or_default(),
        }),
        s if s.pendente() => Ok((StatusCode::ACCEPTED, Json(nota))),
        _ => Ok((StatusCode::OK, Json(nota))),
    }
}

/// Nota em contingência com o prazo de transmissão.
#[derive(Serialize)]
struct EmContingencia {
    #[serde(flatten)]
    nota: Nota,
    prazo_ate: Instante,
    segundos_restantes: i64,
}

/// O que ainda precisa ser resolvido.
#[derive(Serialize)]
struct Pendentes {
    contingencia: Vec<EmContingencia>,
    incertas: Vec<Nota>,
    em_andamento: Vec<Nota>,
    rejeitadas: Vec<Nota>,
}

async fn pendentes(State(estado): State<AppState>) -> Result<Json<Pendentes>, ErroApi> {
    let de = async |situacoes: &[Situacao]| notas::por_situacao(&estado.pool, situacoes).await;
    let contingencia = de(&[Situacao::Contingencia])
        .await?
        .into_iter()
        .map(|nota| {
            let prazo_ate = contingencia::prazo(&estado, &nota);
            EmContingencia {
                segundos_restantes: (prazo_ate.0 - estado.agora()).num_seconds(),
                prazo_ate,
                nota,
            }
        })
        .collect();
    Ok(Json(Pendentes {
        contingencia,
        incertas: de(&[Situacao::Incerta]).await?,
        em_andamento: de(&[Situacao::Criada, Situacao::Assinada, Situacao::Transmitindo]).await?,
        rejeitadas: de(&[Situacao::Rejeitada]).await?,
    }))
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
    let nfse = nota.modelo == Modelo::Nfse;
    let tipo = match filtro.tipo.unwrap_or(TipoDeXml::Autorizado) {
        TipoDeXml::Autorizado if nfse => TipoXml::Nfse,
        TipoDeXml::Autorizado => TipoXml::Autorizado,
        TipoDeXml::Assinado if nfse => TipoXml::Dps,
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

async fn danfe(State(estado): State<AppState>, Id(id): Id) -> Result<Response, ErroApi> {
    let nota = notas::nota(&estado.pool, id).await?;
    let pdf = documentos::danfe(&estado, &nota).await?;
    let nome = format!("danfe-{}-{}.pdf", nota.serie, nota.numero);
    Ok(arquivo("application/pdf", &nome, pdf))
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
