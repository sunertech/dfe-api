//! F8: NF-e (modelo 55).

mod comum;

use std::path::Path;

use axum::http::StatusCode;
use comum::api::{campos, ie};
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use comum::{chamar, get};
use dfe::comum::Uf;
use dfe_api::dominio::reconciliacao;
use dfe_api::worker::{fila, monitor_sefaz};
use http_body_util::BodyExt;
use serde_json::{Value, json};

/// Loja com série de NF-e e um cliente (CNPJ não contribuinte, na cidade do emitente).
async fn loja(dir: &Path) -> (Loja, i64) {
    let l = Loja::nova(dir).await;
    let serie = json!({ "modelo": "nfe", "serie": 1 });
    l.api
        .criar(&format!("/v1/emitentes/{}/series", l.emitente), serie)
        .await;
    let cliente = l
        .api
        .criar(
            "/v1/clientes",
            json!({ "tipo": "juridica", "documento": "58.716.523/0001-19",
                    "nome": "Cliente Empresa LTDA" }),
        )
        .await;
    l.api
        .criar(
            &format!("/v1/clientes/{cliente}/enderecos"),
            json!({ "logradouro": "Rua B", "numero": "10", "bairro": "Centro",
                    "municipio_codigo": 4118402, "cep": "87701-000" }),
        )
        .await;
    (l, cliente)
}

/// NF-e de 2 refrigerantes (R$ 25,00) para o cliente.
fn pedido(l: &Loja, cliente: i64) -> Value {
    json!({
        "cliente_id": cliente,
        "itens": [{ "produto_id": l.produto, "quantidade": "2" }],
        "pagamentos": [{ "forma_pagamento_id": l.pix, "valor": "25" }]
    })
}

fn com(mut pedido: Value, extras: Value) -> Value {
    for (campo, valor) in extras.as_object().unwrap() {
        if valor.is_null() {
            pedido.as_object_mut().unwrap().remove(campo);
        } else {
            pedido[campo] = valor.clone();
        }
    }
    pedido
}

async fn proximo(l: &Loja) -> i64 {
    sqlx::query_scalar("SELECT proximo_numero FROM series WHERE modelo = 'nfe'")
        .fetch_one(&l.api.estado.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn venda_a_empresa() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let p = com(
        pedido(&l, cliente),
        json!({
            "natureza": "VENDA DE MERCADORIA",
            "frete": "10",
            "pagamentos": [{ "codigo_sefaz": "15", "valor": "35" }],
            "transporte": { "modalidade": "remetente",
                            "volumes": [{ "quantidade": 1, "especie": "CAIXA" }] },
            "cobranca": { "duplicatas": [{ "numero": "001", "vencimento": "2027-01-09",
                                           "valor": "35.00" }] },
            "informacoes": "Pedido 123"
        }),
    );
    let (status, r) = l.api.post_chave("/v1/nfe", "n1", p.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let nota = &r["nota"];
    assert_eq!(nota["modelo"], "nfe");
    assert_eq!(nota["situacao"], "autorizada");
    assert_eq!(nota["destinatario_nome"], "Cliente Empresa LTDA");
    assert_eq!(nota["valor_total"], "35");
    assert!(r.get("cupom").is_none());
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    for trecho in [
        "<mod>55</mod>",
        "<natOp>VENDA DE MERCADORIA</natOp>",
        "<tpNF>1</tpNF><idDest>1</idDest>",
        "<finNFe>1</finNFe><indFinal>1</indFinal><indPres>1</indPres>",
        "<dest><CNPJ>58716523000119</CNPJ>",
        "<indIEDest>9</indIEDest>",
        "<CFOP>5102</CFOP>",
        "<vFrete>10.00</vFrete>",
        "<modFrete>0</modFrete>",
        "<dVenc>2027-01-09</dVenc>",
        "<tPag>15</tPag>",
        "<infCpl>Pedido 123</infCpl>",
    ] {
        assert!(enviado.contains(trecho), "{trecho}: {enviado}");
    }
    assert_eq!(l.api.post_chave("/v1/nfe", "n1", p).await.1, r);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);

    let id = &nota["id"];
    let resposta = chamar(&l.api.rotas, get(&format!("/v1/notas/{id}/danfe"))).await;
    assert_eq!(resposta.status(), StatusCode::OK);
    let pdf = resposta.into_body().collect().await.unwrap().to_bytes();
    assert!(pdf.starts_with(b"%PDF"));
    let (status, _) = l.api.get(&format!("/v1/notas/{id}/cupom")).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn devolucao() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let (_, venda) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    let chave = venda["nota"]["chave"].clone();
    let outras = json!({ "situacao": "outras", "cst": 99 });
    let devolucao = com(
        pedido(&l, cliente),
        json!({
            "finalidade": "devolucao",
            "operacao": "entrada",
            "referencias": [chave],
            "pagamentos": null,
            "itens": [{
                "codigo": "10", "descricao": "Refrigerante Lata 350ml", "ncm": "22021000",
                "unidade": "UN", "cfop": 1202, "quantidade": "2", "preco_unitario": "12.50",
                "tributacao": {
                    "icms": { "situacao": "simples", "situacao_simples": "generico" },
                    "pis": outras, "cofins": outras
                }
            }]
        }),
    );
    let (status, r) = l.api.post("/v1/nfe", devolucao.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["numero"], 2);
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    for trecho in [
        "<natOp>DEVOLUCAO</natOp>",
        "<tpNF>0</tpNF>",
        "<finNFe>4</finNFe>",
        "<indPres>0</indPres>",
        "<CFOP>1202</CFOP>",
        "<CSOSN>900</CSOSN>",
        "<tPag>90</tPag><vPag>0.00</vPag>",
    ] {
        assert!(enviado.contains(trecho), "{trecho}: {enviado}");
    }
    assert_eq!(tag(&enviado, "refNFe"), chave);
    // Devolução não é faturamento.
    let uri = "/v1/relatorios/faturamento?de=2026-12-01&ate=2026-12-31";
    assert_eq!(l.api.get(uri).await.1["total"], "25");

    for (extras, campo) in [
        (json!({ "referencias": [] }), "referencias"),
        (json!({ "referencias": ["123"] }), "referencias[0]"),
        (json!({ "finalidade": "troca" }), "finalidade"),
    ] {
        let p = com(devolucao.clone(), extras);
        let (status, e) = l.api.post("/v1/nfe", p).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(campos(&e).contains(&campo), "{campo}: {e}");
    }
}

#[tokio::test]
async fn venda_interestadual_a_contribuinte() {
    let dir = tempfile::tempdir().unwrap();
    let (l, _) = loja(dir.path()).await;
    let destinatario = json!({
        "documento": "58716523000119", "nome": "Empresa Paulista", "indicador_ie": "contribuinte",
        "ie": ie(Uf::SP),
        "endereco": { "logradouro": "Rua C", "numero": "1", "bairro": "Centro",
                      "municipio_codigo": 3550308, "cep": "01001000" }
    });
    let p = com(
        pedido(&l, 0),
        json!({ "cliente_id": null, "destinatario": destinatario }),
    );
    let (status, r) = l.api.post("/v1/nfe", p.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    for trecho in [
        "<idDest>2</idDest>",
        "<indFinal>0</indFinal>",
        "<indIEDest>1</indIEDest>",
        "<CFOP>6102</CFOP>",
        "<UF>SP</UF>",
    ] {
        assert!(enviado.contains(trecho), "{trecho}: {enviado}");
    }
    // Problemas no destinatário.
    for (campo, valor, esperado) in [
        ("ie", json!("123456789012"), "destinatario.ie"),
        ("documento", json!("123"), "destinatario.documento"),
        ("nome", json!(""), "destinatario.nome"),
    ] {
        let mut ruim = p.clone();
        ruim["destinatario"][campo] = valor;
        let (status, e) = l.api.post("/v1/nfe", ruim).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}");
        assert_eq!(campos(&e), [esperado]);
    }
    let mut ruim = p.clone();
    ruim["destinatario"]["endereco"]["municipio_codigo"] = json!(1);
    let (_, e) = l.api.post("/v1/nfe", ruim).await;
    assert_eq!(campos(&e), ["destinatario.endereco.municipio_codigo"]);
    assert_eq!(proximo(&l).await, 2);
}

#[tokio::test]
async fn pedido_sem_destinatario_ou_serie() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let sem_endereco = l
        .api
        .criar(
            "/v1/clientes",
            json!({ "tipo": "fisica", "nome": "Fulano" }),
        )
        .await;
    for (extras, campo) in [
        (json!({ "cliente_id": null }), "destinatario"),
        (json!({ "cliente_id": 99 }), "cliente_id"),
        (json!({ "cliente_id": sem_endereco }), "cliente_id"),
        (json!({ "endereco_id": 99 }), "endereco_id"),
        (json!({ "itens": [] }), "itens"),
        (json!({ "serie": 7 }), "serie"),
        (json!({ "xis": 1 }), "xis"),
    ] {
        let p = com(pedido(&l, cliente), extras);
        let (status, e) = l.api.post("/v1/nfe", p).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}: {e}");
        assert_eq!(campos(&e), [campo]);
    }
    assert_eq!(proximo(&l).await, 1);
    // Sem série de NF-e.
    let uri = format!("/v1/emitentes/{}/series", l.emitente);
    let (_, series) = l.api.get(&uri).await;
    let serie = series
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["modelo"] == "nfe")
        .unwrap();
    l.api
        .patch(
            &format!("/v1/series/{}", serie["id"]),
            json!({ "ativo": false }),
        )
        .await;
    let (status, _) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn nfe_de_uma_venda() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let venda = |extras: Value| {
        let mut v = l.venda();
        v["finalizar"] = json!(true);
        v["emitir"] = json!("nfe");
        com(v, extras)
    };
    // Do cliente da venda.
    let (status, r) = l
        .api
        .post("/v1/vendas", venda(json!({ "cliente_id": cliente })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["modelo"], "nfe");
    assert_eq!(r["nota"]["destinatario_documento"], "58716523000119");
    assert_eq!(r["venda"]["estado"], "finalizada");
    assert!(r.get("cupom").is_none());
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert!(enviado.contains("<vTroco>5.00</vTroco>"));

    // De quem veio no pedido.
    let destinatario = json!({
        "documento": "529.982.247-25", "nome": "Fulano de Tal",
        "endereco": { "logradouro": "Rua D", "numero": "5", "bairro": "Centro",
                      "municipio_codigo": 4118402 }
    });
    let aberta = l.api.criar("/v1/vendas", l.venda()).await;
    let uri = format!("/v1/vendas/{aberta}/finalizar");
    let (status, e) = l.api.post(&uri, json!({ "emitir": "nfe" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["destinatario"]);
    let (status, e) = l
        .api
        .post(&uri, json!({ "emitir": "nfe", "destinario": {} }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{e}");
    let mut ruim = destinatario.clone();
    ruim.as_object_mut().unwrap().remove("endereco");
    let (_, e) = l
        .api
        .post(&uri, json!({ "emitir": "nfe", "destinatario": ruim }))
        .await;
    assert_eq!(campos(&e), ["destinatario.corpo"]);
    let (status, r) = l
        .api
        .post(
            &uri,
            json!({ "emitir": "nfe", "destinatario": destinatario }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["destinatario_nome"], "Fulano de Tal");
    assert_eq!(r["nota"]["numero"], 2);
}

#[tokio::test]
async fn carta_de_correcao() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let (_, r) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    let uri = format!("/v1/notas/{}/carta-correcao", r["nota"]["id"]);
    let (status, e) = l.api.post(&uri, json!({ "texto": "curto" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["texto"]);
    let texto = json!({ "texto": "Corrige o endereço de entrega do destinatário" });
    l.api
        .sefaz
        .proxima(Servico::Evento, Resposta::Rejeita(594, "Prazo"));
    let (status, e) = l.api.post(&uri, texto.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    for sequencia in [1, 2] {
        let (status, c) = l.api.post(&uri, texto.clone()).await;
        assert_eq!(status, StatusCode::OK, "{c}");
        assert_eq!(c["evento"]["tipo"], "110110");
        assert_eq!(c["evento"]["sequencia"], sequencia);
    }
    let pedido = l.api.sefaz.ultimo(Servico::Evento);
    assert_eq!(
        tag(&pedido, "xCorrecao"),
        "Corrige o endereço de entrega do destinatário"
    );
    // A nota continua autorizada.
    let (_, n) = l.api.get("/v1/notas/1").await;
    assert_eq!(n["situacao"], "autorizada");
    let (_, e) = l.api.get("/v1/notas/1/eventos").await;
    assert_eq!(e.as_array().unwrap().len(), 2);

    let mut v = l.venda();
    v["finalizar"] = json!(true);
    let (_, r) = l.api.post("/v1/vendas", v).await;
    let uri = format!("/v1/notas/{}/carta-correcao", r["nota"]["id"]);
    let (status, _) = l.api.post(&uri, texto).await;
    assert_eq!(status, StatusCode::CONFLICT, "NFC-e não tem CC-e");
}

#[tokio::test]
async fn cancela_dentro_de_um_dia() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    let j = json!({ "justificativa": "Pedido cancelado pelo cliente" });
    l.api.avancar(23 * 3600);
    let (status, r) = l.api.post("/v1/notas/1/cancelar", j.clone()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    l.api.avancar(2 * 3600);
    let (status, _) = l.api.post("/v1/notas/2/cancelar", j).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn sem_resposta_espera_a_consulta() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::TimeoutProcessada);
    let (status, r) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{r}");
    assert_eq!(r["nota"]["situacao"], "incerta");
    // Sem contingência nem número novo.
    assert_eq!(l.api.get("/v1/contingencias").await.1["total"], 0);
    assert_eq!(proximo(&l).await, 2);
    reconciliacao::agendar(&l.api.estado).await.unwrap();
    l.api.avancar(10);
    fila::ciclo(&l.api.estado).await.unwrap();
    let (_, n) = l.api.get("/v1/notas/1").await;
    assert_eq!(n["situacao"], "autorizada");
}

#[tokio::test]
async fn lote_com_recibo() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Recibo);
    let (status, r) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{r}");
    assert_eq!(r["nota"]["recibo"], "410000000000001");
    reconciliacao::agendar(&l.api.estado).await.unwrap();
    let (_, t) = l.api.get("/v1/tarefas").await;
    assert_eq!(t["dados"][0]["tipo"], "consultar_recibo");
    l.api.avancar(10);
    // Sem resposta, tenta de novo depois.
    l.api.sefaz.proxima(Servico::Recibo, Resposta::Conexao);
    fila::ciclo(&l.api.estado).await.unwrap();
    let (_, n) = l.api.get("/v1/notas/1").await;
    assert_eq!(n["situacao"], "incerta");
    l.api.avancar(30);
    fila::ciclo(&l.api.estado).await.unwrap();
    let (_, n) = l.api.get("/v1/notas/1").await;
    assert_eq!(n["situacao"], "autorizada", "{n}");
    assert_eq!(n["protocolo"], "141260000000001");
}

#[tokio::test]
async fn contingencia_svc_manual() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let c = json!({ "modelo": "nfe", "motivo": "SEFAZ-PR fora de operacao" });
    let contingencia = l.api.criar("/v1/contingencias", c).await;
    let (status, r) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let n = &r["nota"];
    // Autorizada na hora, pelo SVC-RS.
    assert_eq!(n["situacao"], "autorizada");
    assert_eq!(n["tipo_emissao"], "svc_rs");
    assert_eq!(n["contingencia_id"], contingencia);
    assert_eq!(&n["chave"].as_str().unwrap()[34..35], "7");
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert_eq!(tag(&enviado, "xJust"), "SEFAZ-PR fora de operacao");
    let url = l
        .api
        .sefaz
        .requisicoes
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .1
        .url
        .clone();
    assert!(url.contains("svrs.rs.gov.br"), "{url}");
    // A NFC-e não é afetada.
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    let (_, r) = l.api.post("/v1/vendas", v).await;
    assert_eq!(r["nota"]["tipo_emissao"], "normal");
}

#[tokio::test]
async fn svc_automatico_quando_a_sefaz_para() {
    let dir = tempfile::tempdir().unwrap();
    let (l, cliente) = loja(dir.path()).await;
    let abertas = async || {
        let (_, c) = l.api.get("/v1/contingencias?abertas=true").await;
        c["dados"].clone()
    };
    // Falha de conexão pode ser da loja: não basta.
    l.api.sefaz.sempre(Servico::Status, Resposta::Conexao);
    monitor_sefaz::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(abertas().await, json!([]));
    l.api.avancar(300);
    l.api.sefaz.sempre(
        Servico::Status,
        Resposta::Rejeita(109, "Servico Paralisado sem Previsao"),
    );
    monitor_sefaz::ciclo(&l.api.estado).await.unwrap();
    let a = abertas().await;
    assert_eq!(a.as_array().unwrap().len(), 1);
    assert_eq!(
        (&a[0]["modelo"], &a[0]["tipo"]),
        (&json!("nfe"), &json!("svc_rs"))
    );
    let (_, r) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    assert_eq!(r["nota"]["tipo_emissao"], "svc_rs");
    // Voltou.
    l.api.sefaz.sempre(Servico::Status, Resposta::Normal);
    for _ in 0..2 {
        l.api.avancar(60);
        monitor_sefaz::ciclo(&l.api.estado).await.unwrap();
    }
    assert_eq!(abertas().await, json!([]));
    let (_, r) = l.api.post("/v1/nfe", pedido(&l, cliente)).await;
    assert_eq!(r["nota"]["tipo_emissao"], "normal");
}
