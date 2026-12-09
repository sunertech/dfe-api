//! Erros da API em `application/problem+json` (RFC 9457), ver `docs/endpoints.md` §15.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Value, json};

/// `Content-Type` dos erros.
pub const TIPO_PROBLEMA: &str = "application/problem+json";

/// Prefixo do campo `type` dos problemas.
pub const TIPO_BASE: &str = "https://dfe-api.local/erros/";

/// Problema apontado num campo do pedido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErroCampo {
    /// Caminho do campo (`itens[1].produto_codigo`, `arquivo:linha 12`…).
    pub campo: String,
    /// O que está errado.
    pub mensagem: String,
}

impl ErroCampo {
    /// Novo erro de campo.
    pub fn new(campo: impl Into<String>, mensagem: impl Into<String>) -> Self {
        Self {
            campo: campo.into(),
            mensagem: mensagem.into(),
        }
    }
}

/// Erro devolvido pelas rotas.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroApi {
    /// `400`: pedido inválido.
    #[error("{detalhe}")]
    Validacao {
        /// Resumo.
        detalhe: String,
        /// Campos com problema.
        erros: Vec<ErroCampo>,
    },
    /// `401`: token ausente ou inválido.
    #[error("token ausente ou inválido")]
    NaoAutorizado,
    /// `403`: `Host` fora de `DFE_HOSTS_PERMITIDOS`.
    #[error("host não permitido")]
    HostNaoPermitido,
    /// `404`.
    #[error("{0}")]
    NaoEncontrado(String),
    /// `409`.
    #[error("{0}")]
    Conflito(String),
    /// `409` com `Retry-After`: em andamento por outro caminho.
    #[error("{0}")]
    Ocupado(String),
    /// `422`: a SEFAZ recusou a nota, o evento ou a inutilização.
    #[error("{motivo}")]
    Rejeicao {
        /// Nota (ausente na inutilização).
        nota_id: Option<i64>,
        /// `cStat`.
        cstat: Option<i64>,
        /// `xMotivo`.
        motivo: String,
    },
    /// `422`: o XML da nota não passou no XSD (ou na assinatura).
    #[error("o XML da nota não passou na validação")]
    Xsd {
        /// Nota.
        nota_id: i64,
        /// Erros.
        erros: Vec<String>,
    },
    /// `413`: corpo maior que o limite.
    #[error("corpo maior que o limite da rota")]
    CorpoGrande,
    /// `429`: cedo demais para consultar a SEFAZ de novo.
    #[error("consultado há pouco: espere {espera_s} s (a SEFAZ bloqueia o consumo indevido)")]
    CedoDemais {
        /// Segundos a esperar.
        espera_s: i64,
    },
    /// `503`.
    #[error("{0}")]
    Indisponivel(String),
    /// `500`: o detalhe vai só para o log.
    #[error("{0}")]
    Interno(String),
}

impl ErroApi {
    /// Erro de validação com uma lista de campos.
    pub fn validacao(erros: Vec<ErroCampo>) -> Self {
        let detalhe = match erros.len() {
            1 => "1 campo com problema".to_string(),
            n => format!("{n} campos com problema"),
        };
        Self::Validacao { detalhe, erros }
    }

    /// Erro de validação de um campo só.
    pub fn campo(campo: impl Into<String>, mensagem: impl Into<String>) -> Self {
        Self::validacao(vec![ErroCampo::new(campo, mensagem)])
    }

    /// Acrescenta um prefixo ao caminho dos campos.
    pub fn com_prefixo(mut self, prefixo: &str) -> Self {
        if let Self::Validacao { erros, .. } = &mut self {
            for erro in erros {
                erro.campo.insert_str(0, prefixo);
            }
        }
        self
    }

    /// Status HTTP.
    pub fn status(&self) -> StatusCode {
        match self {
            Self::Validacao { .. } => StatusCode::BAD_REQUEST,
            Self::NaoAutorizado => StatusCode::UNAUTHORIZED,
            Self::HostNaoPermitido => StatusCode::FORBIDDEN,
            Self::NaoEncontrado(_) => StatusCode::NOT_FOUND,
            Self::Conflito(_) => StatusCode::CONFLICT,
            Self::Ocupado(_) => StatusCode::CONFLICT,
            Self::Rejeicao { .. } | Self::Xsd { .. } => StatusCode::UNPROCESSABLE_ENTITY,
            Self::CorpoGrande => StatusCode::PAYLOAD_TOO_LARGE,
            Self::CedoDemais { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Indisponivel(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Interno(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn tipo_e_titulo(&self) -> (&'static str, &'static str) {
        match self {
            Self::Validacao { .. } => ("validacao", "Dados inválidos"),
            Self::NaoAutorizado => ("nao-autorizado", "Não autorizado"),
            Self::HostNaoPermitido => ("host-nao-permitido", "Host não permitido"),
            Self::NaoEncontrado(_) => ("nao-encontrado", "Não encontrado"),
            Self::Conflito(_) => ("conflito", "Conflito"),
            Self::Ocupado(_) => ("em-andamento", "Em andamento"),
            Self::Rejeicao { .. } => ("rejeicao-sefaz", "Rejeição da SEFAZ"),
            Self::Xsd { .. } => ("validacao-xsd", "XML inválido"),
            Self::CorpoGrande => ("corpo-grande", "Corpo grande demais"),
            Self::CedoDemais { .. } => ("cedo-demais", "Cedo demais"),
            Self::Indisponivel(_) => ("indisponivel", "Serviço indisponível"),
            Self::Interno(_) => ("interno", "Erro interno"),
        }
    }
}

impl From<sqlx::Error> for ErroApi {
    /// Violação de unicidade ou de chave estrangeira → `409`; o resto → `500`.
    fn from(e: sqlx::Error) -> Self {
        if let sqlx::Error::Database(d) = &e {
            if d.is_unique_violation() {
                // "UNIQUE constraint failed: clientes.documento"
                let mensagem = d.message();
                let campo = mensagem.rsplit('.').next().unwrap_or(mensagem);
                return Self::Conflito(format!("já existe um registro com o mesmo {campo}"));
            }
            if d.is_foreign_key_violation() {
                return Self::Conflito("referência a um registro inexistente ou em uso".into());
            }
        }
        Self::Interno(e.to_string())
    }
}

/// Erro da DFe-Lib antes de a nota existir (verificação, cálculo, montagem).
impl From<dfe::Erro> for ErroApi {
    fn from(e: dfe::Erro) -> Self {
        use dfe::provedor::ErroProvedor;
        match e {
            dfe::Erro::Validacao(violacoes) => Self::validacao(
                violacoes
                    .into_iter()
                    .map(|v| ErroCampo::new(v.campo, v.mensagem))
                    .collect(),
            ),
            dfe::Erro::Valor(v) => Self::campo("nota", v.to_string()),
            dfe::Erro::Provedor(ErroProvedor::NaoEncontrado(m)) => {
                Self::campo("nota", format!("não encontrado nas tabelas: {m}"))
            }
            dfe::Erro::Provedor(e) => Self::Indisponivel(e.to_string()),
            dfe::Erro::Certificado(m) => Self::Indisponivel(format!("certificado: {m}")),
            dfe::Erro::Comunicacao(e) => Self::Indisponivel(format!("SEFAZ indisponível: {e}")),
            outro => Self::Interno(outro.to_string()),
        }
    }
}

impl From<crate::seguranca::cripto::ErroCripto> for ErroApi {
    fn from(e: crate::seguranca::cripto::ErroCripto) -> Self {
        Self::Indisponivel(e.to_string())
    }
}

/// JSON guardado pela própria API que não lê de volta (o corpo do pedido passa por
/// `rotas::extrair`).
impl From<serde_json::Error> for ErroApi {
    fn from(e: serde_json::Error) -> Self {
        Self::Interno(e.to_string())
    }
}

impl ErroApi {
    /// Corpo `application/problem+json`.
    pub fn problema(&self) -> Value {
        let (tipo, titulo) = self.tipo_e_titulo();
        let mut corpo = json!({
            "type": format!("{TIPO_BASE}{tipo}"),
            "title": titulo,
            "status": self.status().as_u16(),
        });
        match self {
            Self::NaoAutorizado | Self::HostNaoPermitido => {}
            // O detalhe de um erro interno vai só para o log.
            Self::Interno(_) => corpo["detail"] = "Erro interno; veja o log do servidor".into(),
            outro => corpo["detail"] = outro.to_string().into(),
        }
        match self {
            Self::Validacao { erros, .. } => corpo["erros"] = json!(erros),
            Self::Rejeicao {
                nota_id,
                cstat,
                motivo,
            } => {
                if let Some(id) = nota_id {
                    corpo["nota_id"] = (*id).into();
                }
                corpo["cstat"] = json!(cstat);
                corpo["motivo"] = motivo.as_str().into();
            }
            Self::Xsd { nota_id, erros } => {
                corpo["nota_id"] = (*nota_id).into();
                corpo["erros"] = json!(erros);
            }
            _ => {}
        }
        corpo
    }
}

impl IntoResponse for ErroApi {
    fn into_response(self) -> Response {
        if let Self::Interno(detalhe) = &self {
            tracing::error!(erro = %detalhe, "erro interno");
        }
        let mut resposta = (self.status(), Json(self.problema())).into_response();
        let cabecalhos = resposta.headers_mut();
        cabecalhos.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(TIPO_PROBLEMA),
        );
        match self {
            Self::NaoAutorizado => {
                cabecalhos.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            }
            Self::Ocupado(_) => {
                cabecalhos.insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
            }
            Self::CedoDemais { espera_s } => {
                cabecalhos.insert(header::RETRY_AFTER, HeaderValue::from(espera_s));
            }
            _ => {}
        }
        resposta
    }
}
