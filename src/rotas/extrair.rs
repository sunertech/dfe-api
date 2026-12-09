//! Extratores das rotas: corpo JSON, query, id do caminho e paginação, sempre com erro em
//! `application/problem+json`.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::erro::{ErroApi, ErroCampo};

/// Máximo de registros por página.
pub const POR_PAGINA_MAXIMO: u32 = 500;

/// Corpo JSON. Corpo malformado ou campo inválido → `400` com o caminho do campo.
#[derive(Debug, Clone)]
pub struct Corpo<T>(pub T);

impl<S, T> FromRequest<S> for Corpo<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ErroApi;

    async fn from_request(req: Request, estado: &S) -> Result<Self, Self::Rejection> {
        let Json(valor) = Json::<serde_json::Value>::from_request(req, estado)
            .await
            .map_err(|e| match e {
                JsonRejection::MissingJsonContentType(_) => {
                    ErroApi::campo("corpo", "envie Content-Type: application/json")
                }
                outro if outro.status() == StatusCode::PAYLOAD_TOO_LARGE => ErroApi::CorpoGrande,
                outro => ErroApi::campo("corpo", outro.body_text()),
            })?;
        de_json(valor).map(Self)
    }
}

/// Converte um JSON, apontando o campo do erro.
pub fn de_json<T: DeserializeOwned>(valor: serde_json::Value) -> Result<T, ErroApi> {
    serde_path_to_error::deserialize(valor).map_err(|e| {
        let caminho = e.path().to_string();
        let campo = if caminho == "." {
            "corpo".into()
        } else {
            caminho
        };
        ErroApi::validacao(vec![ErroCampo::new(campo, e.into_inner().to_string())])
    })
}

/// Parâmetros da query. Parâmetro inválido → `400`.
#[derive(Debug, Clone)]
pub struct Consulta<T>(pub T);

impl<S, T> FromRequestParts<S> for Consulta<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ErroApi;

    async fn from_request_parts(partes: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Query::<T>::try_from_uri(&partes.uri)
            .map(|Query(v)| Self(v))
            .map_err(|e| ErroApi::campo("query", e.body_text()))
    }
}

/// Id numérico no caminho. Texto que não é número → `404`.
#[derive(Debug, Clone, Copy)]
pub struct Id(pub i64);

impl<S: Send + Sync> FromRequestParts<S> for Id {
    type Rejection = ErroApi;

    async fn from_request_parts(partes: &mut Parts, estado: &S) -> Result<Self, Self::Rejection> {
        Path::<i64>::from_request_parts(partes, estado)
            .await
            .map(|Path(id)| Self(id))
            .map_err(|_| ErroApi::NaoEncontrado("registro inexistente".into()))
    }
}

/// Página pedida (`?pagina=1&por_pagina=50`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paginacao {
    /// Página, a partir de 1.
    pub pagina: u32,
    /// Registros por página (1 a 500).
    pub por_pagina: u32,
}

impl Paginacao {
    /// Deslocamento (`OFFSET`).
    pub fn deslocamento(self) -> i64 {
        i64::from(self.pagina - 1) * i64::from(self.por_pagina)
    }

    /// Página já filtrada em memória.
    pub fn fatiar<T>(self, todos: Vec<T>) -> Lista<T> {
        let total = todos.len() as i64;
        let dados = todos
            .into_iter()
            .skip(self.deslocamento() as usize)
            .take(self.por_pagina as usize)
            .collect();
        self.lista(dados, total)
    }

    /// Resposta com os dados da página.
    pub fn lista<T>(self, dados: Vec<T>, total: i64) -> Lista<T> {
        Lista {
            dados,
            pagina: self.pagina,
            por_pagina: self.por_pagina,
            total,
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Paginacao {
    type Rejection = ErroApi;

    async fn from_request_parts(partes: &mut Parts, estado: &S) -> Result<Self, Self::Rejection> {
        #[derive(Deserialize)]
        struct Parametros {
            pagina: Option<u32>,
            por_pagina: Option<u32>,
        }
        let Consulta(p) = Consulta::<Parametros>::from_request_parts(partes, estado).await?;
        let (pagina, por_pagina) = (p.pagina.unwrap_or(1), p.por_pagina.unwrap_or(50));
        if pagina == 0 {
            return Err(ErroApi::campo("pagina", "a partir de 1"));
        }
        if !(1..=POR_PAGINA_MAXIMO).contains(&por_pagina) {
            return Err(ErroApi::campo(
                "por_pagina",
                format!("entre 1 e {POR_PAGINA_MAXIMO}"),
            ));
        }
        Ok(Self { pagina, por_pagina })
    }
}

/// Resposta paginada.
#[derive(Debug, Clone, Serialize)]
pub struct Lista<T> {
    /// Registros da página.
    pub dados: Vec<T>,
    /// Página.
    pub pagina: u32,
    /// Registros por página.
    pub por_pagina: u32,
    /// Total de registros.
    pub total: i64,
}

/// Erro de um corpo `multipart` malformado ou grande demais.
pub(super) fn erro_multipart(e: axum::extract::multipart::MultipartError) -> ErroApi {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return ErroApi::CorpoGrande;
    }
    ErroApi::campo("multipart", e.body_text())
}
