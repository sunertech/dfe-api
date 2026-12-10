//! Emitentes, CSC, certificados, séries e autorizados a baixar o XML (`docs/endpoints.md` §4).

use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::extrair::{Consulta, Corpo, Id, Lista, Paginacao};
use crate::db::repositorio::cadastro::{self, Filtro, Registro};
use crate::db::repositorio::emitentes::{
    self, AlteracaoSerie, AutorizadoXml, CertificadoGuardado, Emitente, NovaSerie, Serie,
};
use crate::db::repositorio::validacao::{Erros, so_digitos};
use crate::db::tipos::Ambiente;
use crate::erro::ErroApi;
use crate::estado::{AppState, Estado};

/// Limite do upload do `.pfx`.
const LIMITE_PFX: usize = 1024 * 1024;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/emitentes", get(listar).post(criar))
        .route("/v1/emitentes/{id}", get(detalhar).patch(alterar))
        .route("/v1/emitentes/{id}/csc", put(gravar_csc))
        .route(
            "/v1/emitentes/{id}/certificados",
            get(certificados)
                .post(enviar_certificado)
                .layer(DefaultBodyLimit::max(LIMITE_PFX)),
        )
        .route("/v1/certificados/{id}/ativar", post(ativar_certificado))
        .route("/v1/certificados/{id}", delete(remover_certificado))
        .route("/v1/emitentes/{id}/series", get(series).post(criar_serie))
        .route("/v1/series/{id}", patch(alterar_serie))
        .route(
            "/v1/emitentes/{id}/autorizados-xml",
            get(autorizados_xml).put(trocar_autorizados_xml),
        )
}

/// Emitente com o município e a situação do CSC (nunca o código).
async fn completo(estado: &Estado, registro: Registro<Emitente>) -> Result<Value, ErroApi> {
    let municipio = registro.dados.municipio(estado).await.ok();
    let csc = emitentes::csc_configurado(&estado.pool, registro.id).await?;
    let mut corpo = serde_json::to_value(&registro)?;
    corpo["csc_configurado"] = serde_json::to_value(csc)?;
    corpo["municipio"] = json!(municipio.as_ref().map(|m| &m.nome));
    corpo["uf"] = json!(municipio.as_ref().map(|m| m.uf.sigla()));
    corpo["municipio_codigo"] = json!(registro.dados.municipio_codigo);
    Ok(corpo)
}

async fn listar(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(filtro): Consulta<Filtro>,
) -> Result<Json<Lista<Value>>, ErroApi> {
    let lista = cadastro::listar(&estado.pool, pagina, &filtro).await?;
    let mut dados = Vec::with_capacity(lista.dados.len());
    for registro in lista.dados {
        dados.push(completo(&estado, registro).await?);
    }
    Ok(Json(pagina.lista(dados, lista.total)))
}

async fn criar(
    State(estado): State<AppState>,
    Corpo(json): Corpo<Value>,
) -> Result<(StatusCode, Json<Value>), ErroApi> {
    let registro = cadastro::criar(&estado, json).await?;
    Ok((
        StatusCode::CREATED,
        Json(completo(&estado, registro).await?),
    ))
}

async fn detalhar(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Value>, ErroApi> {
    let registro = cadastro::buscar(&estado.pool, id).await?;
    completo(&estado, registro).await.map(Json)
}

async fn alterar(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(json): Corpo<Value>,
) -> Result<Json<Value>, ErroApi> {
    let registro = cadastro::alterar(&estado, id, json).await?;
    completo(&estado, registro).await.map(Json)
}

async fn emitente(estado: &Estado, id: i64) -> Result<Registro<Emitente>, ErroApi> {
    cadastro::buscar(&estado.pool, id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Csc {
    ambiente: Ambiente,
    id: String,
    csc: String,
}

async fn gravar_csc(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(mut pedido): Corpo<Csc>,
) -> Result<StatusCode, ErroApi> {
    emitente(&estado, id).await?;
    let mut e = Erros::new();
    pedido.id = so_digitos(&pedido.id);
    e.exigir(
        (1..=6).contains(&pedido.id.len()),
        "id",
        "identificador do CSC: de 1 a 6 dígitos",
    );
    e.texto("csc", &mut pedido.csc, 100);
    e.concluir()?;
    emitentes::gravar_csc(&estado, id, pedido.ambiente, &pedido.id, &pedido.csc).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn certificados(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<CertificadoGuardado>>, ErroApi> {
    emitente(&estado, id).await?;
    emitentes::certificados(&estado.pool, id).await.map(Json)
}

#[derive(Deserialize)]
struct OpcoesEnvio {
    #[serde(default = "sim")]
    ativar: bool,
}

fn sim() -> bool {
    true
}

async fn enviar_certificado(
    State(estado): State<AppState>,
    Id(id): Id,
    Consulta(opcoes): Consulta<OpcoesEnvio>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<CertificadoGuardado>), ErroApi> {
    let emitente = emitente(&estado, id).await?;
    let (mut pfx, mut senha) = (None, None);
    while let Some(campo) = multipart
        .next_field()
        .await
        .map_err(super::extrair::erro_multipart)?
    {
        match campo.name() {
            Some("arquivo") => {
                pfx = Some(
                    campo
                        .bytes()
                        .await
                        .map_err(super::extrair::erro_multipart)?,
                );
            }
            Some("senha") => {
                senha = Some(campo.text().await.map_err(super::extrair::erro_multipart)?);
            }
            _ => {}
        }
    }
    let mut e = Erros::new();
    e.exigir(pfx.is_some(), "arquivo", "envie o .pfx");
    e.exigir(senha.is_some(), "senha", "obrigatória");
    e.concluir()?;
    let guardado = emitentes::guardar_certificado(
        &estado,
        &emitente,
        &pfx.unwrap_or_default(),
        &senha.unwrap_or_default(),
        opcoes.ativar,
    )
    .await?;
    tracing::info!(emitente = id, titular = %guardado.titular, "certificado enviado");
    Ok((StatusCode::CREATED, Json(guardado)))
}

async fn ativar_certificado(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<CertificadoGuardado>, ErroApi> {
    emitentes::ativar_certificado(&estado, id).await.map(Json)
}

async fn remover_certificado(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<StatusCode, ErroApi> {
    emitentes::remover_certificado(&estado, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn series(State(estado): State<AppState>, Id(id): Id) -> Result<Json<Vec<Serie>>, ErroApi> {
    emitente(&estado, id).await?;
    emitentes::series(&estado.pool, id).await.map(Json)
}

async fn criar_serie(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(nova): Corpo<NovaSerie>,
) -> Result<(StatusCode, Json<Serie>), ErroApi> {
    let emitente = emitente(&estado, id).await?;
    let serie = emitentes::criar_serie(&estado.pool, &emitente, &nova).await?;
    Ok((StatusCode::CREATED, Json(serie)))
}

async fn alterar_serie(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(alteracao): Corpo<AlteracaoSerie>,
) -> Result<Json<Serie>, ErroApi> {
    emitentes::alterar_serie(&estado.pool, id, &alteracao)
        .await
        .map(Json)
}

async fn autorizados_xml(
    State(estado): State<AppState>,
    Id(id): Id,
) -> Result<Json<Vec<AutorizadoXml>>, ErroApi> {
    emitente(&estado, id).await?;
    emitentes::autorizados_xml(&estado.pool, id).await.map(Json)
}

async fn trocar_autorizados_xml(
    State(estado): State<AppState>,
    Id(id): Id,
    Corpo(lista): Corpo<Vec<AutorizadoXml>>,
) -> Result<Json<Vec<AutorizadoXml>>, ErroApi> {
    emitente(&estado, id).await?;
    emitentes::trocar_autorizados_xml(&estado.pool, id, lista)
        .await
        .map(Json)
}
