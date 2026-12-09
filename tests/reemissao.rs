//! F4.c: corrigir, reemitir e descartar nota rejeitada.

mod comum;

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use serde_json::{Value, json};

/// Emite uma nota que a SEFAZ rejeita e devolve o id.
async fn rejeitada(l: &Loja, resposta: Resposta) -> i64 {
    l.api.sefaz.proxima(Servico::Autorizacao, resposta);
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    let (status, e) = l.api.post("/v1/vendas", v).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    e["nota_id"].as_i64().unwrap()
}

async fn nota(l: &Loja, id: i64) -> Value {
    l.api.get(&format!("/v1/notas/{id}")).await.1
}

const REJEICAO: Resposta = Resposta::Rejeita(806, "Rejeicao: CEST");

#[tokio::test]
async fn reemite_com_o_mesmo_numero() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = rejeitada(&l, REJEICAO).await;
    let antes = nota(&l, id).await;
    let uri = format!("/v1/notas/{id}/reemitir");
    let (status, r) = l
        .api
        .post(
            &uri,
            json!({ "correcoes": { "informacoes": { "contribuinte": "Corrigida" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["id"], id);
    assert_eq!(r["nota"]["situacao"], "autorizada");
    assert_eq!(r["nota"]["numero"], antes["numero"]);
    assert_eq!(r["venda"]["estado"], "finalizada");
    assert!(r["cupom"]["vias"].is_array());
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert!(enviado.contains("<infCpl>Corrigida"), "{enviado}");
    let (status, e) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    // A próxima venda usa o número seguinte.
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    let (_, r) = l.api.post("/v1/vendas", v).await;
    assert_eq!(r["nota"]["numero"], 2);
}

#[tokio::test]
async fn cadastro_so_entra_se_pedir_para_remontar() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = rejeitada(&l, REJEICAO).await;
    let (status, _) = l
        .api
        .patch(
            &format!("/v1/produtos/{}", l.produto),
            json!({ "cest": "0301100" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let uri = format!("/v1/notas/{id}/reemitir");

    // O snapshot não muda com o cadastro.
    l.api.sefaz.proxima(Servico::Autorizacao, REJEICAO);
    let (status, e) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert_eq!(e["nota_id"], id);
    assert!(!l.api.sefaz.ultimo(Servico::Autorizacao).contains("<CEST>"));

    let (status, r) = l.api.post(&uri, json!({ "remontar": true })).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let enviado = l.api.sefaz.ultimo(Servico::Autorizacao);
    assert_eq!(tag(&enviado, "CEST"), "0301100");
    let (_, h) = l.api.get(&format!("/v1/notas/{id}/historico")).await;
    let rejeicoes = h.as_array().unwrap().iter();
    assert_eq!(rejeicoes.filter(|x| x["para"] == "rejeitada").count(), 2);
}

#[tokio::test]
async fn correcao_invalida_nao_muda_a_nota() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = rejeitada(&l, REJEICAO).await;
    let antes = nota(&l, id).await;
    let uri = format!("/v1/notas/{id}/reemitir");
    for (correcoes, campo) in [
        (json!({ "numero": 7 }), "correcoes.numero"),
        (json!([]), "correcoes"),
        (json!({ "presenca": "xis" }), "correcoes.presenca"),
        (json!({ "pagamentos": [] }), "pagamentos"),
    ] {
        let (status, e) = l.api.post(&uri, json!({ "correcoes": correcoes })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}: {e}");
        assert!(campos(&e)[0].starts_with(campo), "{campo}: {e}");
    }
    assert_eq!(nota(&l, id).await, antes);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);
    // A entidade que se corrige.
    let (status, p) = l.api.get(&format!("/v1/notas/{id}/payload")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p["numero"], 1);
    assert_eq!(p["itens"][0]["produto"]["codigo"], "10");
}

#[tokio::test]
async fn descartada_libera_a_venda_para_outra_nota() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = rejeitada(&l, REJEICAO).await;
    let venda = nota(&l, id).await["venda_id"].clone();
    let uri = format!("/v1/notas/{id}/descartar");
    let (status, n) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{n}");
    assert_eq!(n["situacao"], "descartada");
    assert_eq!(l.api.post(&uri, json!({})).await.0, StatusCode::CONFLICT);
    let (status, r) = l
        .api
        .post(&format!("/v1/vendas/{venda}/finalizar"), json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["numero"], 2);
    // Autorizada não se descarta.
    let uri = format!("/v1/notas/{}/descartar", r["nota"]["id"]);
    assert_eq!(l.api.post(&uri, json!({})).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn emitente_em_outro_ambiente() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = rejeitada(&l, REJEICAO).await;
    let (status, r) = l
        .api
        .patch(
            &format!("/v1/emitentes/{}", l.emitente),
            json!({ "ambiente": "producao" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let (status, e) = l
        .api
        .post(&format!("/v1/notas/{id}/reemitir"), json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
}

/// Dado que escapa das regras e só o XSD barra: a nota fica rejeitada, sem `cStat`.
#[tokio::test]
async fn falha_no_xsd_rejeita_localmente() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = rejeitada(&l, REJEICAO).await;
    let uri = format!("/v1/notas/{id}/reemitir");
    let (status, e) = l
        .api
        .post(
            &uri,
            json!({ "correcoes": { "natureza": "x".repeat(100) } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert!(e["type"].as_str().unwrap().ends_with("/validacao-xsd"));
    assert!(!e["erros"].as_array().unwrap().is_empty());
    let n = nota(&l, id).await;
    assert_eq!(n["situacao"], "rejeitada");
    assert_eq!(n["cstat"], Value::Null);
    assert!(n["motivo"].as_str().is_some());
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);
    let (status, r) = l
        .api
        .post(&uri, json!({ "correcoes": { "natureza": "VENDA" } }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
}
