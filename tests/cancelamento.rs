//! F7.a: cancelamento de notas e vendas, e eventos.

mod comum;

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use comum::{chamar, get};
use dfe_api::worker::{fila, sincronizador};
use http_body_util::BodyExt;
use serde_json::{Value, json};

async fn vender(l: &Loja) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post("/v1/vendas", v).await.1
}

async fn situacao(l: &Loja, id: i64) -> String {
    let (_, n) = l.api.get(&format!("/v1/notas/{id}")).await;
    n["situacao"].as_str().unwrap().to_string()
}

fn justificativa() -> Value {
    json!({ "justificativa": "Cliente desistiu da compra" })
}

#[tokio::test]
async fn cancela_a_nota_autorizada() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let nota = vender(&l).await["nota"].clone();
    let uri = "/v1/notas/1/cancelar";
    for (corpo, campo) in [
        (json!({ "justificativa": "curta" }), "justificativa"),
        (json!({ "justificativa": "" }), "justificativa"),
        (
            json!({ "justificativa": "duas linhas\nno mesmo texto" }),
            "justificativa",
        ),
        (json!({ "motivo": "x" }), "motivo"),
    ] {
        let (status, e) = l.api.post(uri, corpo).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(campos(&e), [campo]);
    }
    let (status, r) = l.api.post_chave(uri, "c1", justificativa()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["nota"]["situacao"], "cancelada");
    assert_eq!(r["evento"]["tipo"], "110111");
    assert_eq!(r["evento"]["situacao"], "registrado");
    assert_eq!(r["evento"]["protocolo"], "141260000000002");
    let pedido = l.api.sefaz.ultimo(Servico::Evento);
    assert_eq!(tag(&pedido, "nProt"), nota["protocolo"]);
    assert_eq!(tag(&pedido, "xJust"), "Cliente desistiu da compra");
    assert_eq!(tag(&pedido, "dhEvento"), "2026-12-09T10:00:00-03:00");
    // Repetir com a mesma chave devolve a mesma resposta.
    assert_eq!(l.api.post_chave(uri, "c1", justificativa()).await.1, r);
    let (status, _) = l.api.post(uri, justificativa()).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (_, lista) = l.api.get("/v1/eventos?tipo=110111").await;
    assert_eq!(lista["total"], 1);
    assert_eq!(l.api.get("/v1/eventos?tipo=110110").await.1["total"], 0);
    let id = &r["evento"]["id"];
    assert_eq!(
        l.api.get(&format!("/v1/eventos/{id}")).await.1["dados"]["justificativa"],
        "Cliente desistiu da compra"
    );
    let resposta = chamar(&l.api.rotas, get(&format!("/v1/eventos/{id}/xml"))).await;
    let xml = resposta.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&xml).contains("<procEventoNFe"));
    // A venda pode ter outra nota.
    let uri = format!("/v1/vendas/{}/finalizar", nota["venda_id"]);
    let (status, r) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["numero"], 2);
}

#[tokio::test]
async fn fora_do_prazo_nem_envia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l).await;
    l.api.avancar(30 * 60 + 5);
    let (status, e) = l.api.post("/v1/notas/1/cancelar", justificativa()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        e["detail"].as_str().unwrap().contains("09/12/2026 10:30"),
        "{e}"
    );
    assert_eq!(l.api.sefaz.quantos(Servico::Evento), 0);
    let maior = json!({ "prazo_cancelamento_nfce_min": 60 });
    l.api.patch("/v1/configuracoes", maior).await;
    let (status, _) = l.api.post("/v1/notas/1/cancelar", justificativa()).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn cancelamento_recusado_ou_sem_resposta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l).await;
    let uri = "/v1/notas/1/cancelar";
    l.api
        .sefaz
        .proxima(Servico::Evento, Resposta::Rejeita(501, "Fora do prazo"));
    let (status, e) = l.api.post(uri, justificativa()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!((&e["cstat"], &e["nota_id"]), (&json!(501), &json!(1)));
    assert_eq!(situacao(&l, 1).await, "autorizada");
    // A resposta se perde; a segunda tentativa descobre que já foi (573).
    l.api
        .sefaz
        .proxima(Servico::Evento, Resposta::TimeoutProcessada);
    let (status, _) = l.api.post(uri, justificativa()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, e) = l.api.get("/v1/notas/1/eventos").await;
    assert_eq!(e[0]["situacao"], "pendente");
    let (status, r) = l.api.post(uri, justificativa()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["nota"]["situacao"], "cancelada");
}

#[tokio::test]
async fn nota_em_contingencia_e_transmitida_e_cancelada() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.sempre(Servico::Autorizacao, Resposta::Conexao);
    vender(&l).await;
    let uri = "/v1/notas/1/cancelar";
    let (status, r) = l.api.post(uri, justificativa()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{r}");
    assert_eq!(r["nota"]["situacao"], "contingencia");
    let tipos: Vec<&str> = r["tarefas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["tipo"].as_str().unwrap())
        .collect();
    assert_eq!(tipos, ["transmitir", "cancelar"]);
    let (status, _) = l.api.post(uri, justificativa()).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let estado = &l.api.estado;
    assert_eq!(fila::ciclo(estado).await.unwrap(), 1);
    assert_eq!(situacao(&l, 1).await, "contingencia");
    // A SEFAZ volta e o sincronizador transmite antes da próxima tentativa da fila: o
    // cancelamento vai em seguida, dentro do prazo.
    l.api.sefaz.sempre(Servico::Autorizacao, Resposta::Normal);
    let (_, c) = l.api.get("/v1/contingencias").await;
    let encerrar = format!("/v1/contingencias/{}/encerrar", c["dados"][0]["id"]);
    l.api.post(&encerrar, json!({})).await;
    sincronizador::ciclo(estado).await.unwrap();
    assert_eq!(situacao(&l, 1).await, "autorizada");
    assert_eq!(fila::ciclo(estado).await.unwrap(), 2);
    assert_eq!(situacao(&l, 1).await, "cancelada");
}

#[tokio::test]
async fn cancelamento_agendado_que_nao_da_certo() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    // Recusada na transmissão: não há o que cancelar.
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    vender(&l).await;
    l.api.post("/v1/notas/1/cancelar", justificativa()).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    fila::ciclo(&l.api.estado).await.unwrap();
    let (_, t) = l.api.get("/v1/tarefas?nota_id=1").await;
    let estados: Vec<&str> = t["dados"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["estado"].as_str().unwrap())
        .collect();
    assert_eq!(estados, ["cancelada", "falhou"]);
    // Autorizada, mas a SEFAZ não aceita o cancelamento.
    vender(&l).await;
    l.api.post("/v1/notas/2/cancelar", justificativa()).await;
    l.api
        .sefaz
        .proxima(Servico::Evento, Resposta::Rejeita(501, "Fora do prazo"));
    fila::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(situacao(&l, 2).await, "autorizada");
    let (_, a) = l.api.get("/v1/alertas?tipo=cancelamento_recusado").await;
    assert_eq!(a["total"], 1);
}

#[tokio::test]
async fn venda_cancelada_cancela_a_nota() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l).await;
    let uri = "/v1/vendas/1/cancelar";
    let (status, e) = l.api.post(uri, json!({ "motivo": "Erro" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["motivo"]);
    // Se a SEFAZ recusa, a venda continua.
    let motivo = json!({ "motivo": "Cliente desistiu da compra" });
    l.api
        .sefaz
        .proxima(Servico::Evento, Resposta::Rejeita(501, "Fora do prazo"));
    let (status, _) = l.api.post(uri, motivo.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(l.api.get("/v1/vendas/1").await.1["estado"], "finalizada");
    let (status, r) = l.api.post(uri, motivo.clone()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["venda"]["estado"], "cancelada");
    assert_eq!(r["nota"]["situacao"], "cancelada");
    assert_eq!(r["evento"]["tipo"], "110111");

    // Nota recusada: é descartada com a venda.
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    vender(&l).await;
    let (status, r) = l
        .api
        .post("/v1/vendas/2/cancelar", json!({ "motivo": "Erro" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["nota"]["situacao"], "descartada");

    // Em contingência, com a original sem resposta: cancela a substituta.
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Timeout);
    vender(&l).await;
    let (status, r) = l.api.post("/v1/vendas/3/cancelar", motivo).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{r}");
    assert_eq!(r["venda"]["estado"], "cancelada");
    assert_eq!(r["nota"]["id"], 4);
    assert_eq!(r["tarefas"].as_array().unwrap().len(), 2);
    let (status, e) = l.api.post("/v1/notas/3/cancelar", justificativa()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
}

#[tokio::test]
async fn cancelamento_por_substituicao_a_pedido() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l).await;
    let outra = vender(&l).await["nota"]["chave"].clone();
    let uri = "/v1/notas/1/cancelar-substituicao";
    let pedido = |chave: &Value| json!({ "chave_substituta": chave, "justificativa": "Emitida em duplicidade no caixa" });
    let (_, propria) = l.api.get("/v1/notas/1").await;
    for (chave, status) in [
        (&json!("123"), StatusCode::BAD_REQUEST),
        (&propria["chave"], StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(l.api.post(uri, pedido(chave)).await.0, status, "{chave}");
    }
    let (status, r) = l.api.post(uri, pedido(&outra)).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["nota"]["situacao"], "substituida");
    assert_eq!(tag(&l.api.sefaz.ultimo(Servico::Evento), "chNFeRef"), outra);
}
