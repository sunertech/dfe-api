//! F5.a: emissão em contingência.

mod comum;

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use serde_json::{Value, json};

async fn vender(l: &Loja) -> (StatusCode, Value) {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post("/v1/vendas", v).await
}

async fn nota(l: &Loja, id: &Value) -> Value {
    l.api.get(&format!("/v1/notas/{id}")).await.1
}

async fn xml(l: &Loja, id: &Value) -> String {
    use http_body_util::BodyExt;
    let uri = format!("/v1/notas/{id}/xml?tipo=assinado");
    let r = comum::chamar(&l.api.rotas, comum::get(&uri)).await;
    String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

#[tokio::test]
async fn nao_chegou_usa_o_mesmo_numero() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.sempre(Servico::Autorizacao, Resposta::Conexao);
    let (status, r) = vender(&l).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let n = &r["nota"];
    assert_eq!(n["situacao"], "contingencia");
    assert_eq!(n["tipo_emissao"], "offline");
    assert_eq!(n["numero"], 1);
    assert_eq!(r["venda"]["estado"], "finalizada");
    // O tpEmis entra na chave.
    let chave = n["chave"].as_str().unwrap();
    assert_eq!(&chave[34..35], "9");
    let c = &r["contingencia"];
    assert_eq!(c["motivo"], "Falha de comunicação com a SEFAZ: sem conexão");
    assert_eq!(c["desde"], "2026-12-09T10:00:00-03:00");
    assert_eq!(c["prazo_ate"], "2026-12-10T10:00:00-03:00");

    let x = xml(&l, &n["id"]).await;
    assert_eq!(tag(&x, "tpEmis"), "9");
    assert_eq!(tag(&x, "dhCont"), "2026-12-09T10:00:00-03:00");
    assert_eq!(
        tag(&x, "xJust"),
        "Falha de comunicação com a SEFAZ: sem conexão"
    );
    // Duas vias, com o aviso de contingência.
    let vias = r["cupom"]["vias"].as_array().unwrap();
    assert_eq!(vias.len(), 2);
    assert!(r["cupom"].to_string().contains("CONTINGÊNCIA"));

    // Com a contingência aberta, a próxima nem tenta a SEFAZ.
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);
    let (status, r) = vender(&l).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["situacao"], "contingencia");
    assert_eq!(r["nota"]["numero"], 2);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);
    let (_, c) = l.api.get("/v1/contingencias?abertas=true").await;
    assert_eq!(c["total"], 1);
    assert_eq!(c["dados"][0]["automatica"], true);
    let (_, h) = l.api.get(&format!("/v1/notas/{}/historico", n["id"])).await;
    let passos: Vec<&str> = h
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["para"].as_str().unwrap())
        .collect();
    assert_eq!(
        passos,
        [
            "criada",
            "assinada",
            "transmitindo",
            "assinada",
            "contingencia"
        ]
    );
}

#[tokio::test]
async fn sem_resposta_usa_outro_numero() {
    for resposta in [
        Resposta::Timeout,
        Resposta::TimeoutProcessada,
        Resposta::Http(503),
        Resposta::Lixo,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let l = Loja::nova(dir.path()).await;
        l.api.sefaz.proxima(Servico::Autorizacao, resposta.clone());
        let mut v = l.venda();
        v["finalizar"] = json!(true);
        let (status, r) = l.api.post_chave("/v1/vendas", "a", v.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{resposta:?}: {r}");
        let n = &r["nota"];
        assert_eq!(n["situacao"], "contingencia");
        assert_eq!(n["numero"], 2, "{resposta:?}");
        assert!(r["cupom"]["vias"].is_array());
        let (_, original) = l.api.get("/v1/notas?numero=1").await;
        let original = &original["dados"][0];
        assert_eq!(original["situacao"], "incerta");
        assert_eq!(original["substituta_id"], n["id"]);
        assert_eq!(original["venda_id"], n["venda_id"]);
        // Repetir o pedido devolve a que vale, mesmo sem a resposta guardada.
        sqlx::query("DELETE FROM idempotencias")
            .execute(&l.api.estado.pool)
            .await
            .unwrap();
        let (_, de_novo) = l.api.post_chave("/v1/vendas", "a", v).await;
        assert_eq!(de_novo["nota"]["id"], n["id"]);
    }
}

#[tokio::test]
async fn rejeicao_nao_abre_contingencia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    assert_eq!(vender(&l).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(l.api.get("/v1/contingencias").await.1["total"], 0);
}

#[tokio::test]
async fn entrada_e_saida_manuais() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let abrir = async |corpo: Value| l.api.post("/v1/contingencias", corpo).await;
    for (corpo, campo) in [
        (json!({ "modelo": "nfce", "motivo": "curto" }), "motivo"),
        (
            json!({ "modelo": "nfce", "motivo": "duas linhas não\npodem no XML" }),
            "motivo",
        ),
        (
            json!({ "modelo": "nfce", "tipo": "svc_rs", "motivo": "Internet da loja caiu" }),
            "tipo",
        ),
        (
            json!({ "modelo": "nfe", "tipo": "offline", "motivo": "Internet da loja caiu" }),
            "tipo",
        ),
        (
            json!({ "modelo": "nfse", "motivo": "Internet da loja caiu" }),
            "tipo",
        ),
    ] {
        let (status, e) = abrir(corpo.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{corpo}");
        assert_eq!(campos(&e), [campo], "{corpo}");
    }
    let pedido = json!({ "modelo": "nfce", "motivo": "Internet da loja caiu" });
    let (status, c) = abrir(pedido.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{c}");
    assert_eq!(
        (&c["tipo"], &c["automatica"]),
        (&json!("offline"), &json!(false))
    );
    assert_eq!(abrir(pedido).await.0, StatusCode::CONFLICT);
    // NF-e: o SVC da UF (PR → SVC-RS).
    let (_, svc) = abrir(json!({ "modelo": "nfe", "motivo": "SEFAZ-PR fora do ar" })).await;
    assert_eq!(svc["tipo"], "svc_rs");

    l.api.avancar(60);
    let (_, r) = vender(&l).await;
    assert_eq!(r["nota"]["situacao"], "contingencia");
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 0);
    let x = xml(&l, &r["nota"]["id"]).await;
    assert_eq!(tag(&x, "xJust"), "Internet da loja caiu");
    assert_eq!(tag(&x, "dhCont"), "2026-12-09T10:00:00-03:00");
    assert_eq!(tag(&x, "dhEmi"), "2026-12-09T10:01:00-03:00");

    let uri = format!("/v1/contingencias/{}/encerrar", c["id"]);
    let (status, fim) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fim["fim"], "2026-12-09T10:01:00-03:00");
    assert_eq!(l.api.post(&uri, json!({})).await.0, StatusCode::CONFLICT);
    let (_, r) = vender(&l).await;
    assert_eq!(r["nota"]["situacao"], "autorizada");
    let (_, lista) = l.api.get("/v1/contingencias?abertas=false").await;
    assert_eq!(lista["total"], 1);
}

#[tokio::test]
async fn reemissao_com_a_sefaz_fora_sai_em_contingencia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    let (_, e) = vender(&l).await;
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    let uri = format!("/v1/notas/{}/reemitir", e["nota_id"]);
    let (status, r) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["id"], e["nota_id"]);
    assert_eq!(r["nota"]["situacao"], "contingencia");
    assert_eq!(nota(&l, &e["nota_id"]).await["numero"], 1);
}
