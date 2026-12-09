//! Loja de teste: emitente com certificado, CSC, série, caixa, produtos e formas de pagamento.

use std::path::Path;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::api::Api;

pub struct Loja {
    pub api: Api,
    pub emitente: i64,
    pub serie: i64,
    pub caixa: i64,
    /// Refrigerante, R$ 12,50 a unidade (código 10, GTIN 7891234567895).
    pub produto: i64,
    /// Produto vendido por quilo, R$ 59,90 (código 20).
    pub por_quilo: i64,
    pub dinheiro: i64,
    pub credito: i64,
    pub pix: i64,
}

impl Loja {
    /// Loja sem SEFAZ: serve para o que não transmite.
    pub async fn nova(dir: &Path) -> Self {
        Self::com(Api::nova(dir).await).await
    }

    /// Loja sobre uma API já criada.
    pub async fn com(api: Api) -> Self {
        let emitente = api.emitente().await;
        api.enviar_certificado(emitente).await;
        let (status, _) = api
            .put(
                &format!("/v1/emitentes/{emitente}/csc"),
                json!({ "ambiente": "homologacao", "id": "000001",
                        "csc": "GPB0JBWLUR6HWFTVEAS6RJ69GPCROFPBBB8G" }),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let serie = api
            .criar(
                &format!("/v1/emitentes/{emitente}/series"),
                json!({ "modelo": "nfce", "serie": 1 }),
            )
            .await;
        let caixa = api
            .criar(
                "/v1/caixas",
                json!({ "emitente_id": emitente, "descricao": "Caixa 1",
                        "serie_nfce_id": serie, "cupom_colunas_condensado": 64 }),
            )
            .await;
        let un = api.criar("/v1/unidades", json!({ "sigla": "UN" })).await;
        let kg = api
            .criar(
                "/v1/unidades",
                json!({ "sigla": "KG", "casas_decimais": 3 }),
            )
            .await;
        let perfil = api
            .criar(
                "/v1/perfis-tributarios",
                json!({ "nome": "Revenda", "cfop_interno": 5102, "cfop_interestadual": 6102,
                        "icms_codigo": "102", "pis_cst": "49", "cofins_cst": "49" }),
            )
            .await;
        let produto = api
            .criar(
                "/v1/produtos",
                json!({ "codigo": "10", "gtin": "7891234567895",
                        "descricao": "Refrigerante Lata 350ml", "unidade_id": un,
                        "preco": "12.50", "ncm": "22021000", "perfil_tributario_id": perfil }),
            )
            .await;
        let por_quilo = api
            .criar(
                "/v1/produtos",
                json!({ "codigo": "20", "descricao": "Refeição por Quilo", "unidade_id": kg,
                        "preco": "59.90", "ncm": "22021000", "perfil_tributario_id": perfil }),
            )
            .await;
        let mut formas = Vec::new();
        for (descricao, codigo) in [("Dinheiro", "01"), ("Crédito", "03"), ("PIX", "17")] {
            let corpo = json!({ "descricao": descricao, "codigo_sefaz": codigo });
            formas.push(api.criar("/v1/formas-pagamento", corpo).await);
        }
        Self {
            api,
            emitente,
            serie,
            caixa,
            produto,
            por_quilo,
            dinheiro: formas[0],
            credito: formas[1],
            pix: formas[2],
        }
    }

    /// Venda de 2 refrigerantes (R$ 25,00) paga com R$ 30,00 em dinheiro.
    pub fn venda(&self) -> Value {
        json!({
            "caixa_id": self.caixa,
            "itens": [{ "produto_id": self.produto, "quantidade": "2" }],
            "pagamentos": [{ "forma_pagamento_id": self.dinheiro, "valor": "30" }]
        })
    }
}
