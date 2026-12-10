//! F4.b: emissão de NFC-e, com a SEFAZ simulada.

mod comum;

use std::time::Duration;

use axum::http::StatusCode;
use chrono::{TimeZone, Utc};
use comum::api::{Api, campos};
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use comum::{chamar, get, tipo};
use dfe::danfe::CupomFormatado;
use dfe_api::rotas::EMISSOES_SIMULTANEAS;
use http_body_util::BodyExt;
use serde_json::{Value, json};

/// Venda padrão da loja já com `finalizar` e os campos a mais.
fn venda(l: &Loja, extras: Value) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    for (campo, valor) in extras.as_object().unwrap() {
        v[campo] = valor.clone();
    }
    v
}

/// Textos das linhas da primeira via.
fn textos(cupom: &Value) -> Vec<String> {
    let cupom: CupomFormatado = serde_json::from_value(cupom.clone()).expect("contrato da Lib");
    serde_json::to_value(&cupom.vias[0].linhas)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["texto"].as_str().map(str::to_string))
        .collect()
}

/// Próximo número da série da loja.
async fn proximo(l: &Loja) -> i64 {
    sqlx::query_scalar("SELECT proximo_numero FROM series WHERE id = ?")
        .bind(l.serie)
        .fetch_one(&l.api.estado.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn venda_autorizada_com_cupom_em_linhas() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let pedido = venda(
        &l,
        json!({ "consumidor": { "documento": "529.982.247-25" } }),
    );
    let (status, r) = l.api.post("/v1/vendas", pedido).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let (v, nota) = (&r["venda"], &r["nota"]);
    assert_eq!(
        (&v["estado"], &v["total"], &v["troco"]),
        (&json!("finalizada"), &json!("25"), &json!("5"))
    );
    assert_eq!(nota["situacao"], "autorizada");
    assert_eq!(nota["cstat"], 100);
    assert_eq!(nota["modelo"], "nfce");
    assert_eq!((&nota["serie"], &nota["numero"]), (&json!(1), &json!(1)));
    assert_eq!(nota["protocolo"], "141260000000001");
    assert_eq!(nota["data_autorizacao"], "2026-12-09T10:00:01-03:00");
    assert_eq!(nota["destinatario_documento"], "52998224725");
    assert_eq!(nota["valor_total"], "25");
    let chave = nota["chave"].as_str().unwrap();
    assert_eq!(chave.len(), 44);
    assert!(chave.starts_with("412612061572500001166500100000000"));
    assert!(nota["qrcode"].as_str().unwrap().contains(chave));

    let cupom = &r["cupom"];
    assert_eq!(cupom["colunas"], 48);
    assert_eq!(cupom["colunas_condensado"], 64);
    let linhas = textos(cupom);
    // Em homologação a descrição do primeiro item é trocada.
    assert!(linhas.iter().any(|t| t.contains("SEM VALOR FISCAL")));
    assert!(linhas.iter().any(|t| t.contains("25,00")));
    assert!(
        cupom["vias"][0]["linhas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["tipo"] == "qrcode" && x["conteudo"] == nota["qrcode"])
    );

    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert!(enviado.contains("<CSOSN>102</CSOSN>"), "{enviado}");
    assert!(enviado.contains("<vTroco>5.00</vTroco>"));
    assert!(enviado.contains("<indSinc>1</indSinc>"));
    assert_eq!(tag(&enviado, "dhEmi"), "2026-12-09T10:00:00-03:00");

    // A nota aparece nas consultas.
    let (_, detalhe) = l.api.get(&format!("/v1/vendas/{}", v["id"])).await;
    assert_eq!(detalhe["notas"][0]["chave"], *chave);
    let id = nota["id"].as_i64().unwrap();
    assert_eq!(l.api.get(&format!("/v1/notas/{id}")).await.1, *nota);
    let (_, por_chave) = l.api.get(&format!("/v1/notas/chave/{chave}")).await;
    assert_eq!(por_chave["id"], id);
    let (_, h) = l.api.get(&format!("/v1/notas/{id}/historico")).await;
    let passos: Vec<&str> = h
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["para"].as_str().unwrap())
        .collect();
    assert_eq!(passos, ["criada", "assinada", "transmitindo", "autorizada"]);
}

#[tokio::test]
async fn xml_cupom_e_comprovante() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let (_, r) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    let id = r["nota"]["id"].as_i64().unwrap();

    let baixar = async |uri: String| {
        let resposta = chamar(&l.api.rotas, get(&uri)).await;
        assert_eq!(resposta.status(), StatusCode::OK, "{uri}");
        let tipo = tipo(&resposta);
        let corpo = resposta.into_body().collect().await.unwrap().to_bytes();
        (tipo, corpo.to_vec())
    };
    let (t, xml) = baixar(format!("/v1/notas/{id}/xml")).await;
    assert_eq!(t, "application/xml");
    let xml = String::from_utf8(xml).unwrap();
    assert!(xml.contains("<nfeProc") && xml.contains("<nProt>141260000000001</nProt>"));
    let (_, assinado) = baixar(format!("/v1/notas/{id}/xml?tipo=assinado")).await;
    let assinado = String::from_utf8(assinado).unwrap();
    assert!(assinado.contains("<Signature") && !assinado.contains("<protNFe"));
    let (status, _) = l.api.get(&format!("/v1/notas/{id}/xml?tipo=retorno")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for uri in [
        format!("/v1/notas/{id}/cupom?formato=pdf"),
        format!("/v1/vendas/{}/comprovante?formato=pdf", r["venda"]["id"]),
    ] {
        let (t, pdf) = baixar(uri).await;
        assert_eq!(t, "application/pdf");
        assert!(pdf.starts_with(b"%PDF"));
    }
    let (_, estreito) = l.api.get(&format!("/v1/notas/{id}/cupom?colunas=32")).await;
    assert_eq!(estreito["colunas"], 32);
    assert_eq!(estreito["colunas_condensado"], Value::Null);
    assert!(textos(&estreito).iter().all(|t| t.chars().count() <= 32));
    let (_, dados) = l
        .api
        .get(&format!("/v1/notas/{id}/cupom?formato=dados"))
        .await;
    assert_eq!(dados["vias"], json!(["consumidor"]), "{dados}");
    assert_eq!(dados["totais"]["troco"], "5.00");
    let (status, e) = l.api.get(&format!("/v1/notas/{id}/cupom?colunas=5")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["colunas"]);

    let (_, c) = l
        .api
        .get(&format!("/v1/vendas/{}/comprovante", r["venda"]["id"]))
        .await;
    let linhas = textos(&c);
    assert!(linhas.iter().any(|t| t == "NÃO É DOCUMENTO FISCAL"));
    assert!(
        linhas
            .iter()
            .any(|t| t.starts_with("Troco") && t.ends_with("5,00"))
    );
}

#[tokio::test]
async fn formato_do_cupom_na_resposta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let emitir = async |extras: Value| {
        let (status, r) = l.api.post("/v1/vendas", venda(&l, extras)).await;
        assert_eq!(status, StatusCode::CREATED, "{r}");
        r
    };
    let r = emitir(json!({ "cupom": "nenhum" })).await;
    assert!(r.get("cupom").is_none());
    let r = emitir(json!({ "cupom": "dados" })).await;
    assert_eq!(r["cupom"]["vias"], json!(["consumidor"]));
    let r = emitir(json!({ "colunas": 40, "colunas_condensado": 56 })).await;
    assert_eq!(
        (&r["cupom"]["colunas"], &r["cupom"]["colunas_condensado"]),
        (&json!(40), &json!(56))
    );
    let (_, c) = l
        .api
        .patch(
            "/v1/configuracoes",
            json!({ "cupom_formato_resposta": "nenhum" }),
        )
        .await;
    assert_eq!(c["cupom_formato_resposta"], "nenhum");
    let r = emitir(json!({})).await;
    assert!(r.get("cupom").is_none());
    assert_eq!(r["nota"]["numero"], 4);
}

#[tokio::test]
async fn recusa_da_sefaz_vira_422() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Rejeita(806, "Rejeicao: Operacao com ICMS-ST"),
    );
    let (status, e) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert!(e["type"].as_str().unwrap().ends_with("/rejeicao-sefaz"));
    assert_eq!((&e["cstat"], &e["status"]), (&json!(806), &json!(422)));
    let (_, nota) = l.api.get(&format!("/v1/notas/{}", e["nota_id"])).await;
    assert_eq!(nota["situacao"], "rejeitada");
    assert_eq!(nota["motivo"], "Rejeicao: Operacao com ICMS-ST");
    // A venda continua finalizada, com a nota para corrigir.
    let (_, v) = l.api.get(&format!("/v1/vendas/{}", nota["venda_id"])).await;
    assert_eq!(v["estado"], "finalizada");
    let (status, _) = l
        .api
        .post(&format!("/v1/vendas/{}/finalizar", v["id"]), json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(302, "Uso Denegado"));
    let (status, e) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, nota) = l.api.get(&format!("/v1/notas/{}", e["nota_id"])).await;
    assert_eq!(nota["situacao"], "denegada");
}

#[tokio::test]
async fn erro_antes_da_nota_nao_consome_numero() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let casos = [
        (
            json!({ "pagamentos": [{ "forma_pagamento_id": l.dinheiro, "valor": "10" }] }),
            "pagamentos",
        ),
        (json!({ "itens": [] }), "itens"),
        (json!({ "colunas": 3 }), "colunas"),
        (
            json!({ "itens": [{ "produto_id": l.produto, "quantidade": "1000" }],
                 "pagamentos": [{ "forma_pagamento_id": l.pix, "valor": "12500" }] }),
            "consumidor.documento",
        ),
        (
            json!({ "itens": [{ "produto_id": 999 }] }),
            "itens[0].produto_id",
        ),
        (json!({ "emitir": "nota" }), "emitir"),
    ];
    for (extras, campo) in casos {
        let (status, e) = l.api.post("/v1/vendas", venda(&l, extras.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{extras}: {e}");
        assert_eq!(campos(&e), [campo], "{extras}");
    }
    // NCM extinto depois do cadastro.
    sqlx::query("UPDATE produtos SET ncm = '99999999' WHERE id = ?")
        .bind(l.produto)
        .execute(&l.api.estado.pool)
        .await
        .unwrap();
    let (status, e) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["itens[0].produto.ncm"]);

    assert_eq!(proximo(&l).await, 1);
    assert_eq!(l.api.get("/v1/vendas").await.1["total"], 0);
    assert_eq!(l.api.get("/v1/notas").await.1["total"], 0);
    assert!(l.api.sefaz.requisicoes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sem_certificado_responde_503() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sqlx::query("UPDATE certificados SET ativo = 0")
        .execute(&l.api.estado.pool)
        .await
        .unwrap();
    let (status, e) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{e}");
    assert_eq!(proximo(&l).await, 1);
}

#[tokio::test]
async fn repetir_com_a_mesma_chave_nao_emite_de_novo() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let pedido = venda(&l, json!({}));
    let (status, a) = l
        .api
        .post_chave("/v1/vendas", "pedido-1", pedido.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, b) = l
        .api
        .post_chave("/v1/vendas", "pedido-1", pedido.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(a, b);
    let (status, _) = l
        .api
        .post_chave(
            "/v1/vendas",
            "pedido-1",
            venda(&l, json!({ "observacao": "x" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = l
        .api
        .post_chave("/v1/nfce", "pedido-1", pedido.clone())
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);

    // Um pedido inválido solta a chave para o pedido corrigido.
    let invalido = venda(&l, json!({ "itens": [] }));
    let (status, _) = l.api.post_chave("/v1/vendas", "pedido-2", invalido).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = l
        .api
        .post_chave("/v1/vendas", "pedido-2", pedido.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED);

    // A rejeição fica gravada: a nota existe.
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    let (status, a) = l
        .api
        .post_chave("/v1/vendas", "pedido-3", pedido.clone())
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        l.api
            .post_chave("/v1/vendas", "pedido-3", pedido.clone())
            .await,
        (status, a)
    );
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 3);

    // O processo caiu entre emitir e responder: a nota da chave é devolvida.
    sqlx::query("DELETE FROM idempotencias")
        .execute(&l.api.estado.pool)
        .await
        .unwrap();
    let (status, c) = l.api.post_chave("/v1/vendas", "pedido-1", pedido).await;
    assert_eq!(status, StatusCode::CREATED, "{c}");
    assert_eq!(c["nota"]["numero"], 1);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn pedido_em_andamento_responde_409() {
    let dir = tempfile::tempdir().unwrap();
    let l = std::sync::Arc::new(Loja::nova(dir.path()).await);
    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Demora(Duration::from_millis(800)),
    );
    let pedido = venda(&l, json!({}));
    let (l2, p2) = (l.clone(), pedido.clone());
    let primeiro = tokio::spawn(async move { l2.api.post_chave("/v1/vendas", "a", p2).await });
    while l.api.sefaz.quantos(Servico::Autorizacao) == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut req = comum::api::com_json(axum::http::Method::POST, "/v1/vendas", &pedido);
    req.headers_mut()
        .insert("idempotency-key", "a".parse().unwrap());
    let resposta = chamar(&l.api.rotas, req).await;
    assert_eq!(resposta.status(), StatusCode::CONFLICT);
    assert!(resposta.headers().contains_key("retry-after"));
    let (status, _) = primeiro.await.unwrap();
    assert_eq!(status, StatusCode::CREATED);
}

/// O PDV desiste de esperar: a emissão termina assim mesmo, e repetir devolve a nota.
#[tokio::test(flavor = "multi_thread")]
async fn desistencia_do_pdv_nao_interrompe_a_emissao() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Demora(Duration::from_millis(500)),
    );
    let pedido = venda(&l, json!({}));
    let espera = l.api.post_chave("/v1/vendas", "a", pedido.clone());
    assert!(
        tokio::time::timeout(Duration::from_millis(250), espera)
            .await
            .is_err()
    );
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_, notas) = l.api.get("/v1/notas?situacao=autorizada").await;
        if notas["total"] == 1 {
            break;
        }
    }
    let (_, notas) = l.api.get("/v1/notas").await;
    assert_eq!(notas["dados"][0]["situacao"], "autorizada", "{notas}");
}

#[tokio::test]
async fn referencia_externa_repetida() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let pedido = venda(&l, json!({ "referencia_externa": "COMANDA-1" }));
    let (_, a) = l.api.post("/v1/vendas", pedido.clone()).await;
    let (status, b) = l.api.post("/v1/vendas", pedido).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(a["nota"]["id"], b["nota"]["id"]);
    let mut aberta = l.venda();
    aberta["referencia_externa"] = json!("COMANDA-1");
    let (status, _) = l.api.post("/v1/vendas", aberta).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);
}

#[tokio::test]
async fn finalizar_comanda_aberta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = l.api.criar("/v1/vendas", l.venda()).await;
    let uri = format!("/v1/vendas/{id}/finalizar");
    let (status, e) = l.api.post(&uri, json!({ "emitir": "nfe" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["destinatario"]);
    let (status, r) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["situacao"], "autorizada");
    let (status, e) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");

    // Sem nota: a venda fecha e pode ser documentada depois.
    let id = l.api.criar("/v1/vendas", l.venda()).await;
    let uri = format!("/v1/vendas/{id}/finalizar");
    let (status, r) = l.api.post(&uri, json!({ "emitir": "nenhum" })).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["venda"]["estado"], "finalizada");
    assert!(r.get("nota").is_none());
    let (status, r) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["numero"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn numeracao_concorrente_sem_buracos_nem_repeticao() {
    const N: i64 = 16;
    let dir = tempfile::tempdir().unwrap();
    let l = std::sync::Arc::new(Loja::nova(dir.path()).await);
    let mut tarefas = tokio::task::JoinSet::new();
    for _ in 0..N {
        let l = l.clone();
        tarefas.spawn(async move { l.api.post("/v1/vendas", venda(&l, json!({}))).await });
    }
    let mut numeros = Vec::new();
    while let Some(r) = tarefas.join_next().await {
        let (status, r) = r.unwrap();
        assert_eq!(status, StatusCode::CREATED, "{r}");
        numeros.push(r["nota"]["numero"].as_i64().unwrap());
    }
    numeros.sort_unstable();
    assert_eq!(numeros, (1..=N).collect::<Vec<_>>());
    assert_eq!(proximo(&l).await, N + 1);
}

#[tokio::test]
async fn nfce_avulsa() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let (_, perfis) = l.api.get("/v1/perfis-tributarios").await;
    let perfil = perfis["dados"][0]["id"].clone();
    let (status, r) = l
        .api
        .post(
            "/v1/nfce",
            json!({
                "caixa_id": l.caixa,
                "itens": [
                    { "produto_codigo": "10", "quantidade": "1" },
                    { "codigo": "X1", "descricao": "Suco natural", "ncm": "2202.10.00",
                      "unidade": "UN", "perfil_tributario_id": perfil,
                      "quantidade": "2", "preco_unitario": "8.50", "desconto": "1" },
                    { "codigo": "X2", "descricao": "Agua", "ncm": "22021000", "unidade": "UN",
                      "cfop": 5102, "preco_unitario": "3",
                      "tributacao": {
                          "icms": { "situacao": "simples",
                                    "situacao_simples": "isento", "csosn": "tributada" },
                          "pis": { "situacao": "outras", "cst": 49 },
                          "cofins": { "situacao": "outras", "cst": 49 } } }
                ],
                "pagamentos": [{ "codigo_sefaz": "01", "valor": "31.50" }],
                "informacoes": "Mesa 7"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert!(r.get("venda").is_none());
    assert_eq!(r["nota"]["venda_id"], Value::Null);
    assert_eq!(r["nota"]["valor_total"], "31.5");
    assert!(r["cupom"]["vias"].is_array());
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert!(enviado.contains("<infCpl>Mesa 7"), "{enviado}");
    assert!(enviado.contains("<cProd>X1</cProd>"));

    let (status, e) = l
        .api
        .post(
            "/v1/nfce",
            json!({ "itens": [{ "codigo": "X", "ncm": "123", "quantidade": "0" }],
                    "pagamentos": [{ "valor": "1" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for campo in [
        "itens[0].descricao",
        "itens[0].ncm",
        "itens[0].quantidade",
        "itens[0].unidade",
        "itens[0].preco_unitario",
        "itens[0].perfil_tributario_id",
        "pagamentos[0].forma_pagamento_id",
    ] {
        assert!(campos(&e).contains(&campo), "{campo}: {e}");
    }
    let (status, e) = l
        .api
        .post("/v1/nfce", json!({ "itens": [], "xis": 1 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["xis"]);
}

#[tokio::test]
async fn comunicacoes_ficam_registradas() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let (_, r) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    let mut linha = None;
    for _ in 0..50 {
        linha = sqlx::query_as::<_, (i64, String, String, i64, i64)>(
            "SELECT nota_id, orgao, servico, http_status, cstat FROM comunicacoes",
        )
        .fetch_optional(&l.api.estado.pool)
        .await
        .unwrap();
        if linha.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (nota, orgao, servico, http, cstat) = linha.expect("comunicação registrada");
    assert_eq!(nota, r["nota"]["id"].as_i64().unwrap());
    assert_eq!(orgao, "PR");
    assert!(servico.contains("autorizacao"), "{servico}");
    assert_eq!((http, cstat), (200, 100));
}

/// Com a contingência automática desligada, uma falha de comunicação deixa a nota pendente.
#[tokio::test]
async fn falha_de_comunicacao_deixa_a_nota_pendente() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let desligada = json!({ "contingencia_automatica": false });
    l.api.patch("/v1/configuracoes", desligada).await;
    for (resposta, situacao) in [
        (Resposta::Conexao, "assinada"),
        (Resposta::Timeout, "incerta"),
        (Resposta::Http(503), "incerta"),
        (Resposta::Lixo, "incerta"),
    ] {
        l.api.sefaz.proxima(Servico::Autorizacao, resposta.clone());
        let (status, r) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{resposta:?}: {r}");
        assert_eq!(r["nota"]["situacao"], situacao, "{resposta:?}");
        assert!(r.get("cupom").is_none());
    }
}

/// Em 2027 o IBS/CBS substitui o PIS/COFINS: a nota do Simples continua válida no XSD.
#[tokio::test]
async fn emissao_em_2027() {
    let dir = tempfile::tempdir().unwrap();
    let quando = Utc.with_ymd_and_hms(2027, 1, 15, 13, 0, 0).unwrap();
    let l = Loja::com(Api::em(dir.path(), quando).await).await;
    let (status, r) = l.api.post("/v1/vendas", venda(&l, json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert!(!enviado.contains("<PIS>"), "{enviado}");
}

#[tokio::test(flavor = "multi_thread")]
async fn emissoes_alem_do_limite_esperam_a_vez() {
    let dir = tempfile::tempdir().unwrap();
    let l = std::sync::Arc::new(Loja::nova(dir.path()).await);
    let demora = Duration::from_secs(1);
    l.api
        .sefaz
        .sempre(Servico::Autorizacao, Resposta::Demora(demora));
    let mut tarefas = tokio::task::JoinSet::new();
    for _ in 0..=EMISSOES_SIMULTANEAS {
        let l = l.clone();
        tarefas.spawn(async move { l.api.post("/v1/vendas", venda(&l, json!({}))).await });
    }
    let (status, r) = tarefas.join_next().await.unwrap().unwrap();
    assert_eq!(status, StatusCode::CREATED, "{r}");
    // Enquanto isso, consultar não espera.
    assert_eq!(l.api.get("/v1/vendas").await.0, StatusCode::OK);
    // A última ainda não tinha chegado à SEFAZ quando a primeira terminou.
    let inicio = std::time::Instant::now();
    while tarefas.join_next().await.is_some() {}
    assert!(inicio.elapsed() > demora / 2, "{:?}", inicio.elapsed());
    assert_eq!(
        l.api.sefaz.quantos(Servico::Autorizacao),
        EMISSOES_SIMULTANEAS + 1
    );
}
