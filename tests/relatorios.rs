//! F7.b: exportação para o contador e relatórios.

mod comum;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico};
use comum::{chamar, get};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use zip::ZipArchive;

async fn vender(l: &Loja, extras: Value) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    for (campo, valor) in extras.as_object().unwrap() {
        v[campo] = valor.clone();
    }
    let (status, r) = l.api.post("/v1/vendas", v).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    r
}

/// Dia 9: R$ 25,00 (dinheiro), R$ 29,95 (PIX e crédito) e uma cancelada. Dia 10: R$ 12,50
/// avulsa. Dia 11: R$ 25,00 em contingência e um número inutilizado.
async fn movimento(l: &Loja) {
    vender(l, json!({})).await;
    vender(
        l,
        json!({
            "itens": [{ "produto_id": l.por_quilo, "quantidade": "0.5" }],
            "pagamentos": [{ "forma_pagamento_id": l.pix, "valor": "20" },
                           { "forma_pagamento_id": l.credito, "valor": "9.95" }]
        }),
    )
    .await;
    vender(l, json!({})).await;
    let j = json!({ "justificativa": "Cliente desistiu da compra" });
    let (status, _) = l.api.post("/v1/notas/3/cancelar", j).await;
    assert_eq!(status, StatusCode::OK);
    l.api.avancar(86_400);
    let avulsa = json!({
        "itens": [{ "produto_id": l.produto }],
        "pagamentos": [{ "codigo_sefaz": "01", "valor": "20" }]
    });
    let (status, r) = l.api.post("/v1/nfce", avulsa).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    l.api.avancar(86_400);
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    vender(l, json!({})).await;
    let (status, i) = l
        .api
        .post(
            "/v1/inutilizacoes",
            json!({ "modelo": "nfce", "serie": 1, "numero_inicial": 6, "numero_final": 7,
                    "justificativa": "Numeracao pulada por engano" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{i}");
}

const PERIODO: &str = "de=2026-12-09&ate=2026-12-31";

/// Arquivos do ZIP.
async fn exportar(l: &Loja, filtro: &str) -> BTreeMap<String, String> {
    let resposta = chamar(&l.api.rotas, get(&format!("/v1/exportacoes/xml?{filtro}"))).await;
    assert_eq!(resposta.status(), StatusCode::OK);
    assert_eq!(comum::tipo(&resposta), "application/zip");
    let tamanho: usize = resposta.headers()["content-length"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let corpo = resposta.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(corpo.len(), tamanho);
    let mut zip = ZipArchive::new(Cursor::new(corpo)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut arquivo = zip.by_index(i).unwrap();
            let mut texto = String::new();
            arquivo.read_to_string(&mut texto).unwrap();
            (arquivo.name().to_string(), texto)
        })
        .collect()
}

#[tokio::test]
async fn zip_para_o_contador() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    movimento(&l).await;
    let arquivos = exportar(&l, PERIODO).await;
    let quantos = |trecho: &str| arquivos.keys().filter(|n| n.contains(trecho)).count();
    assert_eq!(quantos("06157250000116/nfce/"), 4, "{:?}", arquivos.keys());
    assert_eq!(quantos("06157250000116/eventos/"), 1);
    assert_eq!(quantos("06157250000116/inutilizacoes/"), 1);
    let (_, n) = l.api.get("/v1/notas/1").await;
    let nome = format!(
        "06157250000116/nfce/{}-procNFe.xml",
        n["chave"].as_str().unwrap()
    );
    assert!(arquivos[&nome].contains("<nfeProc"));
    let leia = &arquivos["leia-me.txt"];
    assert!(leia.contains("Período: 09/12/2026 a 31/12/2026"), "{leia}");
    assert!(leia.contains("nfce 1/5: contingencia"), "{leia}");

    // Filtros.
    assert_eq!(
        exportar(&l, "de=2026-12-10&ate=2026-12-10").await.len(),
        2,
        "a avulsa e o leia-me"
    );
    assert_eq!(
        exportar(&l, &format!("{PERIODO}&modelo=nfe")).await.len(),
        1
    );
    assert_eq!(
        exportar(&l, &format!("{PERIODO}&emitente_id=99"))
            .await
            .len(),
        1
    );
    for (filtro, campo) in [
        ("de=2026-12-10&ate=2026-12-09", "ate"),
        ("de=2026-12-10", "query"),
    ] {
        let uri = format!("/v1/exportacoes/xml?{filtro}");
        let (status, e) = l.api.get(&uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(campos(&e), [campo]);
    }
    // Não sobra arquivo temporário.
    let pasta = l.api.estado.config.storage.join("exportacoes");
    assert_eq!(std::fs::read_dir(pasta).unwrap().count(), 0);
}

#[tokio::test]
async fn xml_danificado_fica_de_fora_com_alerta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l, json!({})).await;
    vender(&l, json!({})).await;
    sqlx::query("UPDATE xmls SET sha256 = 'x' WHERE nota_id = 1 AND tipo = 'autorizado'")
        .execute(&l.api.estado.pool)
        .await
        .unwrap();
    let arquivos = exportar(&l, PERIODO).await;
    assert_eq!(arquivos.len(), 2);
    assert!(arquivos["leia-me.txt"].contains("sha256 diferente"));
    let (_, a) = l.api.get("/v1/alertas?tipo=xml_danificado").await;
    assert_eq!(a["total"], 1);
}

#[tokio::test]
async fn faturamento_por_agrupamento() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    movimento(&l).await;
    let consultar = async |agrupar: &str| {
        let uri = format!("/v1/relatorios/faturamento?{PERIODO}&agrupar={agrupar}");
        let (status, r) = l.api.get(&uri).await;
        assert_eq!(status, StatusCode::OK, "{r}");
        assert_eq!(r["total"], "92.45", "{agrupar}");
        r["grupos"].clone()
    };
    /// (grupo, notas, valor)
    fn resumo(grupos: &Value) -> Vec<(String, i64, String)> {
        grupos
            .as_array()
            .unwrap()
            .iter()
            .map(|g| {
                (
                    g["grupo"].as_str().unwrap_or("-").to_string(),
                    g["notas"].as_i64().unwrap(),
                    g["valor"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }
    let t = |g: &str, n: i64, v: &str| (g.to_string(), n, v.to_string());
    assert_eq!(
        resumo(&consultar("dia").await),
        [
            t("2026-12-09", 2, "54.95"),
            t("2026-12-10", 1, "12.5"),
            t("2026-12-11", 1, "25")
        ]
    );
    assert_eq!(resumo(&consultar("mes").await), [t("2026-12", 4, "92.45")]);
    let formas = consultar("forma_pagamento").await;
    // Sem o troco.
    assert_eq!(
        resumo(&formas),
        [t("01", 3, "62.5"), t("03", 1, "9.95"), t("17", 1, "20")]
    );
    assert_eq!(formas[0]["descricao"], "Dinheiro");
    let produtos = consultar("produto").await;
    assert_eq!(resumo(&produtos), [t("10", 3, "62.5"), t("20", 1, "29.95")]);
    assert_eq!(produtos[0]["quantidade"], "5");
    assert_eq!(produtos[0]["descricao"], "Refrigerante Lata 350ml");
    let caixas = consultar("caixa").await;
    assert_eq!(resumo(&caixas), [t("-", 1, "12.5"), t("1", 3, "79.95")]);
    assert_eq!(caixas[1]["descricao"], "Caixa 1");
    let (status, _) = l
        .api
        .get(&format!("/v1/relatorios/faturamento?{PERIODO}&agrupar=ano"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn resumo_e_tributos() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    movimento(&l).await;
    let (_, r) = l.api.get(&format!("/v1/relatorios/resumo?{PERIODO}")).await;
    let notas: Vec<(&str, i64, &str)> = r["notas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            (
                n["situacao"].as_str().unwrap(),
                n["quantidade"].as_i64().unwrap(),
                n["valor"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        notas,
        [
            ("autorizada", 3, "67.45"),
            ("cancelada", 1, "25"),
            ("contingencia", 1, "25")
        ]
    );
    assert_eq!(r["contingencias"].as_array().unwrap().len(), 1);

    for (agrupar, grupo) in [
        ("cfop", json!("5102")),
        ("icms", json!("102")),
        ("pis_cofins", json!("49/49")),
    ] {
        let uri = format!("/v1/relatorios/tributos?{PERIODO}&agrupar={agrupar}");
        let (status, t) = l.api.get(&uri).await;
        assert_eq!(status, StatusCode::OK, "{t}");
        assert_eq!(t[0]["grupo"], grupo, "{t}");
        assert_eq!(t[0]["itens"], 4);
        assert_eq!(t[0]["valor"], "92.45");
        assert!(t[0]["cbs"].is_string() && t[0]["is"].is_string());
    }
    let uri = format!("/v1/relatorios/tributos?{PERIODO}&agrupar=cclass_trib");
    assert_eq!(l.api.get(&uri).await.0, StatusCode::OK);
}
