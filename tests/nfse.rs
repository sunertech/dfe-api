//! F9: NFS-e Padrão Nacional, com a Sefin simulada.

mod comum;

use std::path::Path;

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag, ultima_dps};
use comum::{chamar, get};
use dfe_api::dominio::reconciliacao;
use dfe_api::worker::{fila, sincronizador};
use http_body_util::BodyExt;
use serde_json::{Value, json};

/// Loja com série de NFS-e e um serviço de R$ 150,00.
async fn loja(dir: &Path) -> (Loja, i64) {
    let l = Loja::nova(dir).await;
    let serie = json!({ "modelo": "nfse", "serie": 1 });
    l.api
        .criar(&format!("/v1/emitentes/{}/series", l.emitente), serie)
        .await;
    let servico = l
        .api
        .criar(
            "/v1/servicos",
            json!({ "codigo": "BUFE", "descricao": "Organização de festa e recepção",
                    "codigo_tributacao_nacional": "171101", "preco": "150",
                    "iss_aliquota": "3" }),
        )
        .await;
    (l, servico)
}

fn pedido(servico: i64) -> Value {
    json!({
        "servico_id": servico,
        "tomador": {
            "documento": "529.982.247-25", "nome": "Fulano de Tal",
            "endereco": { "logradouro": "Rua D", "numero": "5", "bairro": "Centro",
                          "municipio_codigo": 4118402, "cep": "87701-000" }
        }
    })
}

async fn emitir(l: &Loja, corpo: Value) -> (StatusCode, Value) {
    l.api.post("/v1/nfse", corpo).await
}

async fn nota(l: &Loja, id: i64) -> Value {
    l.api.get(&format!("/v1/notas/{id}")).await.1
}

async fn passar(l: &Loja, segundos: i64) {
    reconciliacao::agendar(&l.api.estado).await.unwrap();
    l.api.avancar(segundos);
    fila::ciclo(&l.api.estado).await.unwrap();
}

#[tokio::test]
async fn emite_e_devolve_a_nota() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    let mut p = pedido(servico);
    p["desconto_incondicionado"] = json!("10");
    p["informacoes"] = json!("Festa de fim de ano");
    let (status, r) = l.api.post_chave("/v1/nfse", "s1", p.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let n = &r["nota"];
    assert_eq!(n["modelo"], "nfse");
    assert_eq!(n["situacao"], "autorizada");
    assert_eq!((&n["serie"], &n["numero"]), (&json!(1), &json!(1)));
    assert_eq!(n["chave"].as_str().unwrap().len(), 50);
    assert_eq!(n["motivo"], "NFS-e nº 1");
    assert_eq!(n["protocolo"], "501");
    assert_eq!(n["valor_total"], "140");
    assert_eq!(n["destinatario_documento"], "52998224725");
    assert_eq!(n["data_autorizacao"], "2026-12-09T10:00:05-03:00");
    assert!(r.get("cupom").is_none());

    let dps = ultima_dps(&l.api.sefaz);
    for trecho in [
        "<serie>1</serie><nDPS>1</nDPS><dCompet>2026-12-09</dCompet>",
        "<cLocEmi>4118402</cLocEmi>",
        "<prest><CNPJ>06157250000116</CNPJ>",
        "<opSimpNac>3</opSimpNac><regApTribSN>1</regApTribSN><regEspTrib>0</regEspTrib>",
        "<toma><CPF>52998224725</CPF>",
        "<cTribNac>171101</cTribNac>",
        "<xDescServ>Organização de festa e recepção</xDescServ>",
        "<vServ>150.00</vServ>",
        "<vDescIncond>10.00</vDescIncond>",
        "<tpRetISSQN>1</tpRetISSQN><pAliq>3.00</pAliq>",
        "<xInfComp>Festa de fim de ano</xInfComp>",
    ] {
        assert!(dps.contains(trecho), "{trecho}: {dps}");
    }
    // Idempotência.
    assert_eq!(l.api.post_chave("/v1/nfse", "s1", p).await.1, r);
    assert_eq!(l.api.sefaz.quantos(Servico::NfseEmissao), 1);

    // XMLs, exportação e faturamento.
    let baixar = async |uri: &str| {
        let resposta = chamar(&l.api.rotas, get(uri)).await;
        assert_eq!(resposta.status(), StatusCode::OK, "{uri}");
        let corpo = resposta.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8_lossy(&corpo).into_owned()
    };
    assert!(baixar("/v1/notas/1/xml").await.contains("<NFSe"));
    let dps_gravada = baixar("/v1/notas/1/xml?tipo=assinado").await;
    assert!(dps_gravada.contains("<DPS") && !dps_gravada.contains("<NFSe"));
    assert_eq!(dps_gravada, dps);
    let uri = "/v1/relatorios/faturamento?de=2026-12-09&ate=2026-12-09&agrupar=produto";
    let (_, f) = l.api.get(uri).await;
    assert_eq!(f["grupos"][0]["grupo"], "BUFE");
    assert_eq!(f["total"], "140");
    let (status, _) = l.api.get("/v1/notas/1/danfe").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn tomador_cadastrado_ou_nenhum() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    let cliente = l
        .api
        .criar(
            "/v1/clientes",
            json!({ "tipo": "juridica", "documento": "58.716.523/0001-19",
                    "nome": "Cliente Empresa LTDA" }),
        )
        .await;
    let (status, r) = emitir(
        &l,
        json!({ "servico_id": servico, "cliente_id": cliente, "valor": "99.90",
                "iss_retido": true, "descricao": "Jantar de confraternização" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let dps = ultima_dps(&l.api.sefaz);
    for trecho in [
        "<toma><CNPJ>58716523000119</CNPJ><xNome>Cliente Empresa LTDA</xNome></toma>",
        "<vServ>99.90</vServ>",
        "<tpRetISSQN>2</tpRetISSQN>",
        "<xDescServ>Jantar de confraternização</xDescServ>",
    ] {
        assert!(dps.contains(trecho), "{trecho}: {dps}");
    }
    let (status, r) = emitir(&l, json!({ "servico_id": servico })).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert!(!ultima_dps(&l.api.sefaz).contains("<toma>"));
    assert_eq!(r["nota"]["numero"], 2);
}

#[tokio::test]
async fn pedido_invalido_nao_consome_numero() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    let com = |campo: &str, valor: Value| {
        let mut p = pedido(servico);
        p[campo] = valor;
        p
    };
    let mut sem_cep = pedido(servico);
    sem_cep["tomador"]["endereco"]
        .as_object_mut()
        .unwrap()
        .remove("cep");
    let mut documento = pedido(servico);
    documento["tomador"]["documento"] = json!("123");
    for (corpo, campo) in [
        (com("servico_id", json!(99)), "servico_id"),
        (com("valor", json!("0")), "valor"),
        (com("municipio_prestacao", json!(41)), "municipio_prestacao"),
        (com("cliente_id", json!(1)), "tomador"),
        (com("serie", json!(5)), "serie"),
        (com("xis", json!(5)), "xis"),
        (documento, "tomador.documento"),
        (sem_cep, "tomador.endereco.cep"),
        // Passa pelas regras, mas não pelo XSD.
        (com("tributacao_iss", json!(8)), "dps"),
    ] {
        let (status, e) = emitir(&l, corpo).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}: {e}");
        assert_eq!(campos(&e), [campo]);
    }
    assert_eq!(l.api.get("/v1/notas").await.1["total"], 0);
    let (_, r) = emitir(&l, pedido(servico)).await;
    assert_eq!(r["nota"]["numero"], 1);
}

#[tokio::test]
async fn recusada_e_corrigida() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    l.api.sefaz.proxima(
        Servico::NfseEmissao,
        Resposta::Rejeita(312, "Serviço não administrado pelo município"),
    );
    let (status, e) = emitir(&l, pedido(servico)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert_eq!(
        e["motivo"],
        "E0312: Serviço não administrado pelo município"
    );
    assert_eq!(e["nota_id"], 1);
    assert_eq!(nota(&l, 1).await["situacao"], "rejeitada");
    let (_, payload) = l.api.get("/v1/notas/1/payload").await;
    assert_eq!(
        payload["servico"]["codigo"]["tributacao_nacional"],
        "171101"
    );

    let uri = "/v1/notas/1/reemitir";
    let ruim = json!({ "correcoes": { "valores": { "servico": "x" } } });
    let (status, e) = l.api.post(uri, ruim).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["correcoes.valores.servico"]);
    let correcoes = json!({ "numero": 77, "valores": { "servico": "200.00" },
                            "servico": { "codigo": { "tributacao_nacional": "171102" } } });
    let (status, r) = l.api.post(uri, json!({ "correcoes": correcoes })).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["id"], 1);
    assert_eq!(r["nota"]["numero"], 1);
    assert_eq!(r["nota"]["valor_total"], "200");
    let dps = ultima_dps(&l.api.sefaz);
    assert!(dps.contains("<nDPS>1</nDPS>") && dps.contains("<cTribNac>171102</cTribNac>"));
}

#[tokio::test]
async fn sem_resposta_da_sefin() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    for resposta in [
        Resposta::TimeoutProcessada,
        Resposta::Timeout,
        Resposta::Http(503),
    ] {
        l.api.sefaz.proxima(Servico::NfseEmissao, resposta);
        let (status, r) = emitir(&l, pedido(servico)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{r}");
        assert_eq!(r["nota"]["situacao"], "incerta");
    }
    // Não chegou: o sincronizador envia de novo.
    l.api.sefaz.proxima(Servico::NfseEmissao, Resposta::Conexao);
    let (_, r) = emitir(&l, pedido(servico)).await;
    assert_eq!(r["nota"]["situacao"], "assinada");
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(nota(&l, 4).await["situacao"], "autorizada");
    passar(&l, 10).await;
    for id in 1..=3 {
        assert_eq!(nota(&l, id).await["situacao"], "autorizada", "{id}");
    }
    // A primeira não foi enviada de novo.
    assert_eq!(l.api.sefaz.quantos(Servico::NfseEmissao), 7);
    // Não há contingência na NFS-e.
    assert_eq!(l.api.get("/v1/contingencias").await.1["total"], 0);
}

#[tokio::test]
async fn consulta_a_pedido_e_dps_repetida() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    l.api.sefaz.proxima(Servico::NfseEmissao, Resposta::Timeout);
    emitir(&l, pedido(servico)).await;
    let (status, r) = l.api.post("/v1/notas/1/consultar", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["sefaz"]["situacao"], "inexistente");
    assert_eq!(r["nota"]["situacao"], "incerta");
    // Processada depois; o reenvio é recusado com E0014 e a consulta resolve.
    l.api
        .sefaz
        .proxima(Servico::NfseEmissao, Resposta::TimeoutProcessada);
    passar(&l, 10).await;
    assert_eq!(nota(&l, 1).await["situacao"], "incerta");
    let (_, r) = l.api.post("/v1/notas/1/consultar", json!({})).await;
    assert_eq!(r["sefaz"]["situacao"], "autorizada");
    assert_eq!(r["nota"]["situacao"], "autorizada");
}

#[tokio::test]
async fn cancelamento() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    emitir(&l, pedido(servico)).await;
    let uri = "/v1/notas/1/cancelar";
    let justificativa = "Evento cancelado pelo cliente";
    let (status, e) = l
        .api
        .post(uri, json!({ "justificativa": justificativa, "codigo": 5 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["codigo"]);
    l.api
        .sefaz
        .proxima(Servico::NfseEvento, Resposta::Rejeita(830, "Fora do prazo"));
    let pedido = json!({ "justificativa": justificativa, "codigo": 2 });
    let (status, e) = l.api.post(uri, pedido.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert_eq!(e["motivo"], "E0830: Fora do prazo");
    let (status, r) = l.api.post(uri, pedido).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["nota"]["situacao"], "cancelada");
    assert_eq!(r["evento"]["tipo"], "101101");
    assert_eq!(r["evento"]["protocolo"], "900");
    let resposta = chamar(&l.api.rotas, get("/v1/eventos/1/xml")).await;
    assert_eq!(resposta.status(), StatusCode::OK);
}

#[tokio::test]
async fn substituicao() {
    let dir = tempfile::tempdir().unwrap();
    let (l, servico) = loja(dir.path()).await;
    let (_, primeira) = emitir(&l, pedido(servico)).await;
    let mut p = pedido(servico);
    p["substituicao"] = json!({ "chave": primeira["nota"]["chave"], "motivo": "99",
                                "descricao": "Valor do serviço errado" });
    let (status, r) = emitir(&l, p).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let antiga = nota(&l, 1).await;
    assert_eq!(antiga["situacao"], "substituida");
    assert_eq!(antiga["substituta_id"], r["nota"]["id"]);
    assert_eq!(
        tag(&ultima_dps(&l.api.sefaz), "chSubstda"),
        primeira["nota"]["chave"]
    );
}
