//! F3.b: clientes, produtos, unidades, formas de pagamento, perfis tributários, serviços,
//! caixas e a simulação de tributos.

mod comum;

use axum::http::StatusCode;
use comum::api::*;
use serde_json::{Value, json};

fn cliente() -> Value {
    json!({ "tipo": "fisica", "documento": "529.982.247-25", "nome": "João da Silva" })
}

fn endereco() -> Value {
    json!({
        "logradouro": "Rua A", "numero": "1", "bairro": "Centro",
        "municipio": "Paranavaí", "cep": "87701-000"
    })
}

async fn unidade(api: &Api) -> i64 {
    api.criar("/v1/unidades", json!({ "sigla": "un" })).await
}

fn perfil() -> Value {
    json!({
        "nome": "Revenda Simples", "cfop_interno": 5102, "cfop_interestadual": 6102,
        "icms_codigo": "102", "pis_cst": "49", "cofins_cst": "49"
    })
}

async fn produto(api: &Api) -> Value {
    let unidade = unidade(api).await;
    let perfil = api.criar("/v1/perfis-tributarios", perfil()).await;
    json!({
        "codigo": "10", "gtin": "7891234567895", "descricao": "Refrigerante Lata 350ml",
        "unidade_id": unidade, "preco": "12.50", "ncm": "2202.10.00",
        "perfil_tributario_id": perfil
    })
}

// ───────────────────────────── clientes ─────────────────────────────

#[tokio::test]
async fn cliente_por_documento_e_busca_sem_acento() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.criar("/v1/clientes", cliente()).await;
    for doc in ["52998224725", "529.982.247-25"] {
        let (status, c) = api.get(&format!("/v1/clientes/documento/{doc}")).await;
        assert_eq!(status, StatusCode::OK, "{doc}");
        assert_eq!(c["id"], id);
        assert_eq!(c["documento"], "52998224725");
    }
    for (busca, total) in [
        ("joao%20SILVA", 1),
        ("JO%C3%83O", 1),
        ("maria", 0),
        ("%25", 0),
    ] {
        let (_, l) = api.get(&format!("/v1/clientes?busca={busca}")).await;
        assert_eq!(l["total"], total, "{busca}");
    }
    let (status, _) = api.post("/v1/clientes", cliente()).await;
    assert_eq!(status, StatusCode::CONFLICT, "documento repetido");
}

#[tokio::test]
async fn cliente_invalido() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    for (corpo, apontado) in [
        (
            json!({ "tipo": "fisica", "nome": "X", "documento": "11222333000181" }),
            "documento",
        ),
        (json!({ "tipo": "juridica", "nome": "X" }), "documento"),
        (
            json!({ "tipo": "juridica", "nome": "X", "documento": "11222333000181",
                    "indicador_ie": "contribuinte" }),
            "ie",
        ),
        (json!({ "tipo": "alien", "nome": "X" }), "tipo"),
        (json!({ "tipo": "fisica" }), "corpo"),
        (json!([]), "corpo"),
    ] {
        let (status, r) = api.post("/v1/clientes", corpo.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{corpo}");
        assert_eq!(campos(&r), [apontado], "{r}");
    }
}

#[tokio::test]
async fn um_endereco_principal_por_cliente() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.criar("/v1/clientes", cliente()).await;
    let uri = format!("/v1/clientes/{id}/enderecos");
    let (status, a) = api.post(&uri, endereco()).await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    assert_eq!(a["principal"], true, "o primeiro é o principal");
    assert_eq!(a["cep"], "87701000");
    assert_eq!(a["pais_codigo"], 1058);
    let mut outro = endereco();
    outro["principal"] = true.into();
    outro["numero"] = "2".into();
    let (_, b) = api.post(&uri, outro).await;
    let (_, lista) = api.get(&uri).await;
    assert_eq!(lista[0]["id"], b["id"]);
    assert_eq!(lista[1]["principal"], false);
    // Removido o principal, o que sobra assume.
    let (status, _) = api.delete(&format!("{uri}/{}", b["id"])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, lista) = api.get(&uri).await;
    assert_eq!(lista[0]["principal"], true);
    // PATCH e erros.
    let (status, a) = api
        .patch(&format!("{uri}/{}", a["id"]), json!({ "numero": "9" }))
        .await;
    assert_eq!((status, &a["numero"]), (StatusCode::OK, &json!("9")));
    let mut ruim = endereco();
    ruim["municipio"] = "Campinas".into();
    let (status, r) = api.post(&uri, ruim).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&r), ["municipio"]);
    let (status, _) = api.post("/v1/clientes/99/enderecos", endereco()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn municipio_do_endereco_pelo_nome() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.criar("/v1/clientes", cliente()).await;
    let uri = format!("/v1/clientes/{id}/enderecos");
    let em = |municipio: &str, trocas: Value| {
        let mut e = endereco();
        e["municipio"] = municipio.into();
        for (campo, valor) in trocas.as_object().unwrap() {
            e[campo] = valor.clone();
        }
        e
    };
    // Sem CEP, o nome que só existe numa UF basta; o repetido precisa da UF.
    for (municipio, trocas, codigo) in [
        ("paranavai", json!({}), 4118402),
        ("Paranavaí", json!({ "cep": null }), 4118402),
        ("Toledo", json!({ "cep": null, "uf": "MG" }), 3169109),
        ("Toledo", json!({ "cep": "85900-000" }), 4127700),
        (
            "santa barbara doeste",
            json!({ "cep": "13450-000" }),
            3545803,
        ),
        ("Embu Guaçu", json!({ "cep": null }), 3515103),
    ] {
        let (status, e) = api.post(&uri, em(municipio, trocas)).await;
        assert_eq!(status, StatusCode::CREATED, "{municipio}: {e}");
        assert_eq!(e["municipio_codigo"], codigo, "{e}");
    }
    let (_, r) = api.post(&uri, em("Toledo", json!({ "cep": null }))).await;
    assert_eq!(campos(&r), ["uf"]);
    assert_eq!(
        r["erros"][0]["mensagem"],
        "Toledo existe em MG, PR: informe qual"
    );
    let (_, r) = api.post(&uri, em("Nenhures", json!({ "cep": null }))).await;
    assert_eq!(campos(&r), ["municipio"]);
    // O nome sai na lista, e o registro inteiro pode voltar no PATCH.
    let (_, lista) = api.get(&uri).await;
    let mut inteiro = lista[0].clone();
    assert_eq!(inteiro["municipio"], "Paranavaí");
    assert_eq!(inteiro["uf"], "PR");
    inteiro["numero"] = "77".into();
    let (status, e) = api
        .patch(&format!("{uri}/{}", inteiro["id"]), inteiro.clone())
        .await;
    assert_eq!((status, &e), (StatusCode::OK, &inteiro));
    let (status, e) = api
        .patch(
            &format!("{uri}/{}", inteiro["id"]),
            json!({ "municipio": "Curitiba", "cep": "80010-000" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{e}");
    assert_eq!(e["municipio_codigo"], 4106902);
}

#[tokio::test]
async fn cliente_sem_uso_e_removido_e_com_nota_e_arquivado() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let emitente = api.emitente().await;
    let caixa = api
        .criar(
            "/v1/caixas",
            json!({ "emitente_id": emitente, "descricao": "Caixa 1" }),
        )
        .await;
    let a = api.criar("/v1/clientes", cliente()).await;
    let mut outro = cliente();
    outro["documento"] = Value::Null;
    let b = api.criar("/v1/clientes", outro).await;
    sqlx::query(
        "INSERT INTO vendas (caixa_id, cliente_id, criado_em) VALUES (?, ?, '2026-12-09T13:00:00Z')",
    )
    .bind(caixa)
    .bind(a)
    .execute(&api.estado.pool)
    .await
    .unwrap();
    let (status, r) = api.delete(&format!("/v1/clientes/{a}")).await;
    assert_eq!(
        (status, &r["situacao"]),
        (StatusCode::OK, &json!("arquivado"))
    );
    let (_, r) = api.delete(&format!("/v1/clientes/{b}")).await;
    assert_eq!(r["situacao"], "removido");
    let (status, _) = api.delete(&format!("/v1/clientes/{b}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, l) = api.get("/v1/clientes").await;
    assert_eq!(l["total"], 0);
    let (_, l) = api.get("/v1/clientes?arquivados=true").await;
    assert_eq!(l["total"], 1);
    // Alterar um arquivado o traz de volta.
    api.patch(&format!("/v1/clientes/{a}"), json!({ "nome": "João" }))
        .await;
    let (_, l) = api.get("/v1/clientes").await;
    assert_eq!(l["total"], 1);
}

// ───────────────────────────── produtos ─────────────────────────────

#[tokio::test]
async fn produto_pelo_codigo_interno_ou_gtin() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let p = produto(&api).await;
    let (status, criado) = api.post("/v1/produtos", p).await;
    assert_eq!(status, StatusCode::CREATED, "{criado}");
    assert_eq!(criado["preco"], "12.5");
    assert_eq!(criado["ncm"], "22021000");
    for codigo in ["10", "7891234567895"] {
        let (status, r) = api.get(&format!("/v1/produtos/codigo/{codigo}")).await;
        assert_eq!(status, StatusCode::OK, "{codigo}");
        assert_eq!(r["id"], criado["id"]);
    }
    let (status, _) = api.get("/v1/produtos/codigo/11").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, l) = api.get("/v1/produtos?busca=lata%20refri").await;
    assert_eq!(l["total"], 1);
    // A unidade em uso não sai.
    let (status, _) = api.delete("/v1/unidades/1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    // Nem o perfil, que é arquivado.
    let (_, r) = api.delete("/v1/perfis-tributarios/1").await;
    assert_eq!(r["situacao"], "arquivado");
}

#[tokio::test]
async fn produto_com_ncm_inexistente_ou_extinto_e_recusado() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    sqlx::query(
        "INSERT INTO ncms (codigo, descricao, descricao_completa, descricao_busca,
                           vigencia_inicio, vigencia_fim)
         VALUES ('11111111', 'x', 'x', 'x', '2022-01-01', '2026-06-30')",
    )
    .execute(&api.estado.pool)
    .await
    .unwrap();
    let base = produto(&api).await;
    for (campo, valor, trecho) in [
        ("ncm", json!("99999999"), "não existe"),
        ("ncm", json!("11111111"), "não está vigente"),
        ("ncm", json!("00"), "8 dígitos"),
        ("ncm", json!("123"), "dígitos"),
        ("gtin", json!("7891234567894"), "verificador"),
        ("cest", json!("12"), "dígitos"),
        ("preco", json!("-1"), "negativo"),
        ("preco", json!(12.5), "string"),
        ("preco", json!("1.23456"), "casas"),
        ("origem", json!(9), "entre"),
        ("unidade_id", json!(99), "não existe"),
        ("perfil_tributario_id", json!(99), "não existe"),
    ] {
        let mut p = base.clone();
        p[campo] = valor;
        let (status, r) = api.post("/v1/produtos", p).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}: {r}");
        assert_eq!(campos(&r), [campo], "{r}");
        let m = r["erros"][0]["mensagem"].as_str().unwrap();
        assert!(m.contains(trecho), "{campo}: {m}");
    }
}

// ───────────────────────────── perfis ─────────────────────────────

#[tokio::test]
async fn perfil_confere_codigos_e_aliquotas_exigidas() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let com = |trocas: Value| {
        let mut p = perfil();
        for (c, v) in trocas.as_object().unwrap() {
            p[c] = v.clone();
        }
        p
    };
    for (trocas, apontados) in [
        (json!({ "cfop_interno": 6102 }), vec!["cfop_interno"]),
        (json!({ "cfop_interno": 5999 }), vec!["cfop_interno"]),
        (json!({ "icms_codigo": "99" }), vec!["icms_codigo"]),
        (json!({ "icms_codigo": "00" }), vec!["icms_aliquota"]),
        (
            json!({ "icms_codigo": "20", "icms_aliquota": "18" }),
            vec!["icms_reducao_base"],
        ),
        (
            json!({ "icms_codigo": "10", "icms_aliquota": "18", "icms_st_mva": "40" }),
            vec!["icms_st_aliquota"],
        ),
        (json!({ "pis_cst": "01" }), vec!["pis_aliquota"]),
        (json!({ "pis_cst": "10" }), vec!["pis_cst"]),
        (json!({ "ipi_cst": "50" }), vec!["ipi_aliquota"]),
        (json!({ "ibscbs_cst": "000" }), vec!["ibscbs_cclass_trib"]),
        (
            json!({ "ibscbs_cst": "000", "ibscbs_cclass_trib": "999999" }),
            vec!["ibscbs_cclass_trib"],
        ),
        (
            json!({ "ibscbs_cst": "200", "ibscbs_cclass_trib": "000001" }),
            vec!["ibscbs_cst"],
        ),
        (json!({ "icms_aliquota": "-1" }), vec!["icms_aliquota"]),
        (
            json!({ "ibscbs_aliquotas": { "x": "1" } }),
            vec!["ibscbs_aliquotas.x"],
        ),
    ] {
        let (status, r) = api
            .post("/v1/perfis-tributarios", com(trocas.clone()))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{trocas}");
        assert_eq!(campos(&r), apontados, "{trocas}: {r}");
    }
    let completo = com(json!({
        "nome": "Regime normal", "icms_codigo": "00", "icms_aliquota": "18",
        "pis_cst": "01", "pis_aliquota": "1.65", "cofins_cst": "01", "cofins_aliquota": "7.6",
        "ibscbs_cst": "000", "ibscbs_cclass_trib": "000001",
        "ibscbs_aliquotas": { "cbs": "0.8" }
    }));
    let (status, p) = api.post("/v1/perfis-tributarios", completo).await;
    assert_eq!(status, StatusCode::CREATED, "{p}");
    assert_eq!(p["ibscbs_aliquotas"], json!({ "cbs": "0.8" }));
    let (status, p) = api
        .patch(
            &format!("/v1/perfis-tributarios/{}", p["id"]),
            json!({ "ibscbs_aliquotas": null }),
        )
        .await;
    assert_eq!(
        (status, &p["ibscbs_aliquotas"]),
        (StatusCode::OK, &Value::Null)
    );
}

#[tokio::test]
async fn simula_os_tributos_do_perfil() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let mut e = emitente();
    e["regime"] = "normal".into();
    api.criar("/v1/emitentes", e).await;
    let id = api
        .criar(
            "/v1/perfis-tributarios",
            json!({
                "nome": "Normal", "cfop_interno": 5102, "icms_codigo": "00",
                "icms_aliquota": "18", "pis_cst": "01", "pis_aliquota": "1.65",
                "cofins_cst": "01", "cofins_aliquota": "7.6",
                "ibscbs_cst": "000", "ibscbs_cclass_trib": "000001"
            }),
        )
        .await;
    let uri = format!("/v1/perfis-tributarios/{id}/simular");
    let (status, s) = api
        .post(&uri, json!({ "valor": "50.00", "quantidade": "2" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{s}");
    assert_eq!(s["cfop"], 5102);
    assert_eq!(s["icms_codigo"], "00");
    assert_eq!(s["totais"]["produtos"], "100.00");
    assert_eq!(s["item"]["icms"]["valor"], "18.00");
    assert_eq!(s["totais"]["pis"], "1.65");
    let ibs_cbs = &s["totais"]["ibs_cbs"];
    assert!(!ibs_cbs.is_null(), "{s}");
    // Sem CFOP interestadual no perfil.
    let (status, r) = api
        .post(&uri, json!({ "valor": "50", "uf_destino": "SP" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&r), ["uf_destino"]);
    // Perfil do Simples num emitente do regime normal.
    let simples = api.criar("/v1/perfis-tributarios", perfil()).await;
    let (status, r) = api
        .post(
            &format!("/v1/perfis-tributarios/{simples}/simular"),
            json!({ "valor": "50" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&r), ["icms_codigo"]);
}

// ───────────────────────────── demais ─────────────────────────────

#[tokio::test]
async fn formas_de_pagamento_com_codigo_e_bandeira() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let (status, f) = api
        .post(
            "/v1/formas-pagamento",
            json!({ "descricao": "Crédito Visa", "codigo_sefaz": "03", "bandeira": "Visa",
                    "integrado": true, "credenciadora_cnpj": "01.027.058/0001-91" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!(f["bandeira"], "01");
    assert_eq!(f["credenciadora_cnpj"], "01027058000191");
    let (status, r) = api
        .post(
            "/v1/formas-pagamento",
            json!({ "descricao": "X", "codigo_sefaz": "77", "bandeira": "nenhuma" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&r), ["codigo_sefaz", "bandeira"]);
    let (_, r) = api.delete("/v1/formas-pagamento/1").await;
    assert_eq!(r["situacao"], "removido");
}

#[tokio::test]
async fn caixa_confere_series_e_largura_do_cupom() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let e = api.emitente().await;
    let nfce = api
        .criar(
            &format!("/v1/emitentes/{e}/series"),
            json!({ "modelo": "nfce", "serie": 1 }),
        )
        .await;
    let (status, c) = api
        .post(
            "/v1/caixas",
            json!({ "emitente_id": e, "descricao": "Caixa 1", "serie_nfce_id": nfce,
                    "cupom_colunas_condensado": 64 }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{c}");
    assert_eq!(c["cupom_colunas"], 48);
    for (trocas, apontado) in [
        (json!({ "serie_nfe_id": nfce }), "serie_nfe_id"),
        (json!({ "serie_nfce_id": 99 }), "serie_nfce_id"),
        (json!({ "cupom_colunas": 20 }), "cupom_colunas"),
        (
            json!({ "cupom_colunas_condensado": 48 }),
            "cupom_colunas_condensado",
        ),
        (
            json!({ "emitente_id": 99, "serie_nfce_id": null }),
            "emitente_id",
        ),
    ] {
        let (status, r) = api
            .patch(&format!("/v1/caixas/{}", c["id"]), trocas.clone())
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{trocas}");
        assert_eq!(campos(&r), [apontado], "{r}");
    }
}

#[tokio::test]
async fn caixa_sem_emitente_usa_o_unico_ativo() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let caixa = json!({ "descricao": "Caixa 1" });
    let (status, _) = api.post("/v1/caixas", caixa.clone()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "sem emitente");
    let e = api.emitente().await;
    let (status, c) = api.post("/v1/caixas", caixa.clone()).await;
    assert_eq!(
        (status, &c["emitente_id"]),
        (StatusCode::CREATED, &json!(e))
    );
    let nulo = json!({ "descricao": "Caixa 2", "emitente_id": null });
    let (status, c) = api.post("/v1/caixas", nulo).await;
    assert_eq!(
        (status, &c["emitente_id"]),
        (StatusCode::CREATED, &json!(e))
    );
    // Com dois emitentes, é preciso dizer qual.
    let mut outro = emitente();
    outro["documento"] = "58.716.523/0001-19".into();
    let outro = api.criar("/v1/emitentes", outro).await;
    let (status, r) = api.post("/v1/caixas", caixa).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&r), ["emitente_id"]);
    // E quem já tem emitente fica com ele.
    let (status, c) = api
        .patch(
            &format!("/v1/caixas/{}", c["id"]),
            json!({ "descricao": "Caixa 3" }),
        )
        .await;
    assert_eq!((status, &c["emitente_id"]), (StatusCode::OK, &json!(e)));
    assert_ne!(e, outro);
}

#[tokio::test]
async fn servico_da_lista_nacional() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let base = json!({
        "codigo": "1", "descricao": "Programação", "codigo_tributacao_nacional": "01.02.01",
        "preco": "100", "iss_aliquota": "2"
    });
    let (status, s) = api.post("/v1/servicos", base.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{s}");
    assert_eq!(s["codigo_tributacao_nacional"], "010201");
    for (campo, valor) in [
        ("codigo_tributacao_nacional", json!("999999")),
        ("iss_aliquota", json!("6")),
        ("nbs", json!("1")),
    ] {
        let mut ruim = base.clone();
        ruim[campo] = valor;
        let (status, r) = api.post("/v1/servicos", ruim).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(campos(&r), [campo], "{r}");
    }
}
