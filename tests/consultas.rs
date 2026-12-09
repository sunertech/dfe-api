//! F2.b: consultas às tabelas de referência (`docs/endpoints.md` §7).

mod comum;

use axum::Router;
use axum::http::StatusCode;
use comum::referencia::banco_referencia;
use comum::*;
use dfe_api::estado::Estado;
use dfe_api::rotas;
use serde_json::Value;

async fn app(dir: &std::path::Path) -> Router {
    let pool = banco_referencia(dir).await;
    rotas::router(Estado::new(config(dir, &[]), pool))
}

async fn consultar(app: &Router, uri: &str) -> (StatusCode, Value) {
    let r = chamar(app, get(uri)).await;
    (r.status(), json(r).await)
}

/// Dados de uma lista que precisa dar `200`.
async fn lista(app: &Router, uri: &str) -> Value {
    let (status, corpo) = consultar(app, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {corpo}");
    corpo
}

#[tokio::test]
async fn paginacao_com_total_e_limites() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let l = lista(&app, "/v1/ufs?por_pagina=10&pagina=3").await;
    assert_eq!((&l["pagina"], &l["por_pagina"]), (&3.into(), &10.into()));
    assert_eq!(l["total"], 27);
    assert_eq!(l["dados"].as_array().unwrap().len(), 7);
    let l = lista(&app, "/v1/ufs").await;
    assert_eq!(l["dados"][0]["sigla"], "AC");
    for (uri, campo) in [
        ("/v1/ufs?pagina=0", "pagina"),
        ("/v1/ufs?por_pagina=501", "por_pagina"),
        ("/v1/ufs?pagina=x", "query"),
    ] {
        let (status, corpo) = consultar(&app, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(corpo["erros"][0]["campo"], campo, "{uri}");
    }
}

#[tokio::test]
async fn municipios_por_uf_e_nome_sem_acento() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let l = lista(&app, "/v1/municipios?uf=sp&busca=SAO%20CARLOS").await;
    assert_eq!(l["total"], 1);
    assert_eq!(l["dados"][0]["codigo"], 3548906);
    assert_eq!(l["dados"][0]["nome"], "São Carlos");
    assert_eq!(l["dados"][0]["uf"], "SP");
    let l = lista(&app, "/v1/municipios?por_pagina=1").await;
    assert_eq!(l["total"], 5571);
    // O curinga do LIKE é texto comum.
    assert_eq!(lista(&app, "/v1/municipios?busca=%25").await["total"], 0);
}

#[tokio::test]
async fn paises_cfops_e_servicos_por_texto() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let l = lista(&app, "/v1/paises?busca=brasil").await;
    assert_eq!(l["dados"][0]["codigo"], 1058);
    let l = lista(&app, "/v1/cfops?busca=5102").await;
    assert_eq!(l["total"], 1);
    let l = lista(&app, "/v1/cfops?busca=devolucao%20venda").await;
    assert!(l["total"].as_i64().unwrap() > 1);
    let l = lista(&app, "/v1/servicos-nacionais?busca=programacao").await;
    assert!(l["total"].as_i64().unwrap() >= 1);
    assert_eq!(l["dados"][0]["codigo"], "010201");
}

#[tokio::test]
async fn ncms_por_codigo_descricao_e_vigencia() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let l = lista(&app, "/v1/ncms?busca=0101.21").await;
    assert_eq!(l["total"], 1);
    assert_eq!(l["dados"][0]["codigo"], "01012100");
    let l = lista(&app, "/v1/ncms?busca=raca%20cavalos").await;
    assert_eq!(l["total"], 1, "palavras em qualquer ordem, sem acento");
    let l = lista(&app, "/v1/ncms?busca=0101&data=2020-01-01").await;
    assert_eq!(l["total"], 0, "antes da vigência");
    let (status, n) = consultar(&app, "/v1/ncms/0101.21.00").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        n["descricao_completa"]
            .as_str()
            .unwrap()
            .starts_with("Animais vivos")
    );
    let (status, _) = consultar(&app, "/v1/ncms/99999999").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, corpo) = consultar(&app, "/v1/ncms?data=09/12/2026").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(corpo["erros"][0]["campo"], "data");
}

#[tokio::test]
async fn ibpt_com_decimais_em_texto() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let (status, i) = consultar(&app, "/v1/ibpt/2202.10.00?uf=sp").await;
    assert_eq!(status, StatusCode::OK, "{i}");
    assert_eq!(i["nacional"], "13.87");
    assert_eq!(i["estadual"], "18");
    let (status, _) = consultar(&app, "/v1/ibpt/22021000?uf=PR").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = consultar(&app, "/v1/ibpt/22021000").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "uf é obrigatória");
}

#[tokio::test]
async fn cclass_trib_por_cst_documento_e_texto() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let todas = lista(&app, "/v1/cclass-trib?por_pagina=1").await;
    assert_eq!(todas["total"], 142);
    let nfce = lista(&app, "/v1/cclass-trib?documento=nfce&por_pagina=500").await;
    assert!(nfce["total"].as_i64().unwrap() < 142);
    for c in nfce["dados"].as_array().unwrap() {
        let docs = c["documentos"].as_array().unwrap();
        assert!(docs.contains(&"nfce".into()), "{c}");
    }
    let l = lista(&app, "/v1/cclass-trib?cst=000&busca=integralmente").await;
    assert_eq!(l["dados"][0]["codigo"], "000001");
    assert_eq!(l["dados"][0]["reducao_ibs"], "0");
    assert_eq!(
        l["dados"][0]["indicadores"]["monofasia"],
        Value::Bool(false)
    );
}

#[tokio::test]
async fn aliquotas_do_municipio_na_data() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let (status, a) = consultar(
        &app,
        "/v1/aliquotas-ibscbs?municipio=3509502&data=2026-12-09",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{a}");
    assert_eq!(a["cbs"], "0.9");
    assert_eq!(a["ibs_uf"], "0.1");
    assert_eq!(a["ibs_mun"], "0");
    let (status, _) = consultar(
        &app,
        "/v1/aliquotas-ibscbs?municipio=3509502&data=2020-01-01",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = consultar(&app, "/v1/aliquotas-ibscbs?municipio=35").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn webservices_filtrados() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let l = lista(
        &app,
        "/v1/webservices?orgao=SVRS&modelo=nfce&ambiente=homologacao&por_pagina=500",
    )
    .await;
    assert!(l["total"].as_i64().unwrap() >= 5, "{l}");
    for w in l["dados"].as_array().unwrap() {
        assert_eq!(w["orgao"], "SVRS");
        assert_eq!(w["modelo"], "nfce");
    }
}
