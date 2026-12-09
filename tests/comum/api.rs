//! API de teste: banco de referência, relógio fixo e chamadas JSON.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use chrono::{DateTime, Duration, TimeZone, Utc};
use dfe_api::estado::{AppState, Dependencias, Estado};
use serde_json::{Value, json};

use super::referencia::banco_referencia;
use super::sefaz::Sefaz;
use super::{TOKEN, chamar, config, pedido, post_multipart};

/// Agora dos testes: 09/12/2026 10:00 em Brasília (as tabelas de referência valem nesta data).
pub fn agora() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 13, 0, 0).unwrap()
}

/// CNPJ do certificado de teste.
pub const CNPJ: &str = "06157250000116";
/// Senha do certificado de teste.
pub const SENHA: &str = "minhasenha";

/// API com banco de referência.
pub struct Api {
    pub estado: AppState,
    pub rotas: Router,
    pub sefaz: Arc<Sefaz>,
    avanco: Arc<AtomicI64>,
}

impl Api {
    /// API sem emitente.
    pub async fn nova(dir: &Path) -> Self {
        Self::em(dir, agora()).await
    }

    /// API com o relógio parado num instante.
    pub async fn em(dir: &Path, instante: DateTime<Utc>) -> Self {
        let pool = banco_referencia(dir).await;
        Self::sobre(dir, pool, instante, Sefaz::nova())
    }

    /// API sobre um banco e uma SEFAZ que já existem (reiniciar o servidor, por exemplo).
    pub fn sobre(
        dir: &Path,
        pool: sqlx::SqlitePool,
        instante: DateTime<Utc>,
        sefaz: Arc<Sefaz>,
    ) -> Self {
        let http = sefaz.clone();
        let avanco = Arc::new(AtomicI64::new(0));
        let segundos = avanco.clone();
        let estado = Estado::com(
            config(dir, &[]),
            pool,
            Dependencias {
                relogio: Arc::new(move || {
                    instante + Duration::seconds(segundos.load(Ordering::SeqCst))
                }),
                transporte: Arc::new(move |_| Ok(http.clone())),
            },
        );
        Self {
            rotas: dfe_api::rotas::router(estado.clone()),
            estado,
            sefaz,
            avanco,
        }
    }

    /// Adianta o relógio.
    pub fn avancar(&self, segundos: i64) {
        self.avanco.fetch_add(segundos, Ordering::SeqCst);
    }

    /// Faz o pedido e devolve o status e o corpo (`null` se vazio).
    pub async fn pedir(&self, req: Request<Body>) -> (StatusCode, Value) {
        use http_body_util::BodyExt;
        let resposta = chamar(&self.rotas, req).await;
        let status = resposta.status();
        let bytes = resposta.into_body().collect().await.unwrap().to_bytes();
        let corpo = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                panic!(
                    "corpo não é JSON ({e}): {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        (status, corpo)
    }

    pub async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.pedir(super::get(uri)).await
    }

    pub async fn post(&self, uri: &str, corpo: Value) -> (StatusCode, Value) {
        self.pedir(com_json(Method::POST, uri, &corpo)).await
    }

    /// `POST` com `Idempotency-Key`.
    pub async fn post_chave(&self, uri: &str, chave: &str, corpo: Value) -> (StatusCode, Value) {
        let mut req = com_json(Method::POST, uri, &corpo);
        req.headers_mut()
            .insert("idempotency-key", chave.parse().unwrap());
        self.pedir(req).await
    }

    pub async fn patch(&self, uri: &str, corpo: Value) -> (StatusCode, Value) {
        self.pedir(com_json(Method::PATCH, uri, &corpo)).await
    }

    pub async fn put(&self, uri: &str, corpo: Value) -> (StatusCode, Value) {
        self.pedir(com_json(Method::PUT, uri, &corpo)).await
    }

    pub async fn delete(&self, uri: &str) -> (StatusCode, Value) {
        let req = pedido(Method::DELETE, uri, Some(TOKEN))
            .body(Body::empty())
            .unwrap();
        self.pedir(req).await
    }

    /// Cria e devolve o id, exigindo `201`.
    pub async fn criar(&self, uri: &str, corpo: Value) -> i64 {
        let (status, r) = self.post(uri, corpo).await;
        assert_eq!(status, StatusCode::CREATED, "{uri}: {r}");
        r["id"].as_i64().unwrap()
    }

    /// Emitente de teste (Simples, Paranavaí/PR, homologação), sem certificado.
    pub async fn emitente(&self) -> i64 {
        self.criar("/v1/emitentes", emitente()).await
    }

    /// Envia o certificado de teste ao emitente.
    pub async fn enviar_certificado(&self, emitente: i64) {
        let (status, r) = self
            .pedir(post_multipart(
                &format!("/v1/emitentes/{emitente}/certificados"),
                &[
                    ("arquivo", Some("c.pfx"), &pfx()),
                    ("senha", None, SENHA.as_bytes()),
                ],
            ))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{r}");
    }
}

/// Pedido autenticado com corpo JSON.
pub fn com_json(metodo: Method, uri: &str, corpo: &Value) -> Request<Body> {
    pedido(metodo, uri, Some(TOKEN))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(corpo.to_string()))
        .unwrap()
}

/// Campos apontados num `400`.
pub fn campos(corpo: &Value) -> Vec<&str> {
    corpo["erros"]
        .as_array()
        .unwrap_or_else(|| panic!("sem erros: {corpo}"))
        .iter()
        .map(|e| e["campo"].as_str().unwrap())
        .collect()
}

/// Inscrição estadual válida na UF.
pub fn ie(uf: dfe::comum::Uf) -> String {
    (0..100_000)
        .flat_map(|n| {
            [
                format!("90{n:07}"),
                format!("90{n:08}"),
                format!("11{n:010}"),
            ]
        })
        .find(|ie| dfe::comum::ie_valida(ie, uf).is_ok())
        .unwrap()
}

/// JSON do emitente de teste.
pub fn emitente() -> Value {
    json!({
        "documento": "06.157.250/0001-16",
        "razao_social": "Restaurante de Teste LTDA",
        "fantasia": "Teste Grill",
        "ie": ie(dfe::comum::Uf::PR),
        "regime": "simples",
        "logradouro": "Rua das Flores",
        "numero": "100",
        "bairro": "Centro",
        "municipio_codigo": 4118402,
        "cep": "87.701-000",
        "telefone": "(44) 3322-0000"
    })
}

/// Recurso de teste da DFe-Lib.
pub fn recurso_da_lib(relativo: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../DFe-Lib/tests/recursos")
        .join(relativo)
}

/// Certificado de teste (CNPJ 06.157.250/0001-16, válido até 2034).
pub fn pfx() -> Vec<u8> {
    std::fs::read(recurso_da_lib(
        "certificados/sped_novo_cert_cnpj_06157250000116_senha_minhasenha.pfx",
    ))
    .unwrap()
}
