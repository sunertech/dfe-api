//! F5.b: transmissão das pendentes, monitor da SEFAZ e retomada.

mod comum;

use std::time::Duration;

use axum::http::StatusCode;
use comum::api::Api;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico};
use dfe_api::worker::{self, monitor_sefaz, sincronizador};
use serde_json::{Value, json};

async fn vender(l: &Loja) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post("/v1/vendas", v).await.1
}

async fn situacao(api: &Api, id: &Value) -> String {
    let (_, n) = api.get(&format!("/v1/notas/{id}")).await;
    n["situacao"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn ciclo_completo_da_contingencia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let estado = &l.api.estado;
    l.api.sefaz.tudo(&Resposta::Conexao);
    let mut notas = Vec::new();
    for _ in 0..3 {
        notas.push(vender(&l).await["nota"]["id"].clone());
    }
    // Com a contingência aberta o sincronizador não insiste.
    assert_eq!(sincronizador::ciclo(estado).await.unwrap(), 0);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 1);
    monitor_sefaz::ciclo(estado).await.unwrap();
    let (_, s) = l.api.get("/v1/sefaz/status").await;
    assert_eq!(s[0]["orgao"], "PR");
    assert_eq!(s[0]["operando"], false);
    assert_eq!(s[0]["motivo"], "conexão: conexão recusada");

    // A SEFAZ volta: duas respostas boas, com o intervalo entre elas.
    l.api.sefaz.tudo(&Resposta::Normal);
    monitor_sefaz::ciclo(estado).await.unwrap();
    assert_eq!(l.api.sefaz.quantos(Servico::Status), 1, "cedo demais");
    for esperado in [1, 2] {
        assert_eq!(
            l.api.get("/v1/contingencias?abertas=true").await.1["total"],
            1
        );
        l.api.avancar(60);
        monitor_sefaz::ciclo(estado).await.unwrap();
        let (_, s) = l.api.get("/v1/sefaz/status").await;
        assert_eq!(s[0]["sucessos_seguidos"], esperado);
    }
    assert_eq!(
        l.api.get("/v1/contingencias?abertas=true").await.1["total"],
        0
    );
    let (_, p) = l.api.get("/v1/notas/pendentes").await;
    assert_eq!(p["contingencia"].as_array().unwrap().len(), 3);
    assert_eq!(
        p["contingencia"][0]["prazo_ate"],
        "2026-12-10T10:00:00-03:00"
    );
    assert_eq!(p["contingencia"][0]["segundos_restantes"], 86_400 - 120);

    assert_eq!(sincronizador::ciclo(estado).await.unwrap(), 3);
    for id in &notas {
        assert_eq!(situacao(&l.api, id).await, "autorizada");
    }
    let (_, n) = l.api.get(&format!("/v1/notas/{}", notas[0])).await;
    assert_eq!(n["tipo_emissao"], "offline");
    assert!(l.api.sefaz.autorizou(n["chave"].as_str().unwrap()));
    let (_, p) = l.api.get("/v1/notas/pendentes").await;
    assert_eq!(p["contingencia"], json!([]));
    // Fora de contingência, o intervalo normal.
    l.api.avancar(60);
    let antes = l.api.sefaz.quantos(Servico::Status);
    monitor_sefaz::ciclo(estado).await.unwrap();
    assert_eq!(l.api.sefaz.quantos(Servico::Status), antes);
    l.api.avancar(240);
    monitor_sefaz::ciclo(estado).await.unwrap();
    assert_eq!(l.api.sefaz.quantos(Servico::Status), antes + 1);
}

#[tokio::test]
async fn contingencia_manual_nao_sai_sozinha() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let pedido = json!({ "modelo": "nfce", "motivo": "Internet da loja caiu" });
    l.api.criar("/v1/contingencias", pedido).await;
    for _ in 0..4 {
        monitor_sefaz::ciclo(&l.api.estado).await.unwrap();
        l.api.avancar(60);
    }
    assert_eq!(l.api.sefaz.quantos(Servico::Status), 4);
    assert_eq!(
        l.api.get("/v1/contingencias?abertas=true").await.1["total"],
        1
    );
}

/// Alertas abertos (tipo, gravidade).
async fn alertas(l: &Loja) -> Vec<(String, String)> {
    sqlx::query_as("SELECT tipo, severidade FROM alertas WHERE resolvido_em IS NULL ORDER BY id")
        .fetch_all(&l.api.estado.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn falha_no_envio_mantem_a_contingencia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    let a = vender(&l).await["nota"]["id"].clone();
    let b = vender(&l).await["nota"]["id"].clone();
    let (_, c) = l.api.get("/v1/contingencias").await;
    let uri = format!("/v1/contingencias/{}/encerrar", c["dados"][0]["id"]);
    l.api.post(&uri, json!({})).await;

    // Sem resposta: para na primeira e tenta de novo no próximo ciclo.
    l.api.sefaz.sempre(Servico::Autorizacao, Resposta::Timeout);
    assert_eq!(sincronizador::ciclo(&l.api.estado).await.unwrap(), 0);
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 2);
    assert_eq!(situacao(&l.api, &a).await, "contingencia");
    // Um envio falho não abre outra contingência.
    assert_eq!(
        l.api.get("/v1/contingencias?abertas=true").await.1["total"],
        0
    );

    // Prazo: aviso na metade, crítico em 80%, e some quando não há mais nota pendente.
    l.api.avancar(12 * 3600);
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    let um = |tipo: &str, severidade: &str| vec![(tipo.to_string(), severidade.to_string())];
    assert_eq!(alertas(&l).await, um("prazo_contingencia", "aviso"));
    l.api.avancar(8 * 3600);
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(alertas(&l).await, um("prazo_contingencia", "critico"));

    // A primeira é recusada: alerta, porque o consumidor já levou o cupom.
    l.api.sefaz.sempre(Servico::Autorizacao, Resposta::Normal);
    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Rejeita(806, "Rejeicao: CEST"),
    );
    assert_eq!(sincronizador::ciclo(&l.api.estado).await.unwrap(), 2);
    assert_eq!(situacao(&l.api, &a).await, "rejeitada");
    assert_eq!(situacao(&l.api, &b).await, "autorizada");
    assert_eq!(alertas(&l).await, um("rejeicao_contingencia", "critico"));

    // Corrigida, mantém a chave do cupom.
    let (_, antes) = l.api.get(&format!("/v1/notas/{a}")).await;
    let (status, r) = l
        .api
        .post(&format!("/v1/notas/{a}/reemitir"), json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["nota"]["chave"], antes["chave"]);
    assert_eq!(r["nota"]["situacao"], "autorizada");
    assert!(r["nota"]["contingencia_id"].is_i64());
}

#[tokio::test]
async fn transmitir_a_pedido() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    let id = vender(&l).await["nota"]["id"].clone();
    let uri = format!("/v1/notas/{id}/transmitir");
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Timeout);
    let (status, n) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{n}");
    assert_eq!(n["situacao"], "contingencia");
    let (status, n) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{n}");
    assert_eq!(n["situacao"], "autorizada");
    assert_eq!(l.api.post(&uri, json!({})).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn status_a_pedido_respeita_o_intervalo() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let uri = "/v1/sefaz/status/consultar";
    let (status, s) = l.api.post(uri, json!({ "modelo": "nfce" })).await;
    assert_eq!(status, StatusCode::OK, "{s}");
    assert_eq!((&s["cstat"], &s["tempo_medio_s"]), (&json!(107), &json!(1)));
    let (status, e) = l.api.post(uri, json!({ "modelo": "nfce" })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{e}");
    l.api.avancar(31);
    l.api.sefaz.proxima(
        Servico::Status,
        Resposta::Rejeita(108, "Servico Paralisado"),
    );
    let (status, s) = l.api.post(uri, json!({ "modelo": "nfce" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&s["operando"], &s["sucessos_seguidos"]),
        (&json!(false), &json!(0))
    );
    let (status, _) = l.api.post(uri, json!({ "modelo": "nfse" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// O processo cai em cada ponto da emissão; ao subir de novo, nada se perde.
#[tokio::test]
async fn retomada_depois_de_uma_queda() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let pool = l.api.estado.pool.clone();
    let mut ids = Vec::new();
    // `assinada` de verdade: a conexão falhou e não há contingência.
    let desligada = json!({ "contingencia_automatica": false });
    l.api.patch("/v1/configuracoes", desligada).await;
    for _ in 0..3 {
        l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
        ids.push(vender(&l).await["nota"]["id"].clone());
    }
    for (id, situacao) in [(&ids[1], "criada"), (&ids[2], "transmitindo")] {
        sqlx::query("UPDATE notas SET situacao = ? WHERE id = ?")
            .bind(situacao)
            .bind(id.as_i64())
            .execute(&pool)
            .await
            .unwrap();
    }
    // Sobe de novo, minutos depois.
    let api = Api::sobre(
        dir.path(),
        pool,
        comum::api::agora() + chrono::Duration::minutes(10),
        l.api.sefaz.clone(),
    );
    api.estado.carregar_configuracoes().await.unwrap();
    worker::retomar(&api.estado).await.unwrap();
    assert_eq!(situacao(&api, &ids[2]).await, "incerta");
    sincronizador::ciclo(&api.estado).await.unwrap();
    for id in &ids[..2] {
        assert_eq!(situacao(&api, id).await, "autorizada");
    }
    // A que não tinha sido assinada sai com a hora certa.
    let (_, n) = api.get(&format!("/v1/notas/{}", ids[1])).await;
    assert_eq!(n["data_emissao"], "2026-12-09T10:10:00-03:00");
    assert_eq!(n["numero"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_rodam_e_param() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let desligada = json!({ "contingencia_automatica": false });
    l.api.patch("/v1/configuracoes", desligada).await;
    let workers = worker::iniciar(&l.api.estado);
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    let id = vender(&l).await["nota"]["id"].clone();
    for _ in 0..100 {
        let (status, _) = l.api.post("/v1/sincronizar", json!({})).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        if situacao(&l.api, &id).await == "autorizada" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(situacao(&l.api, &id).await, "autorizada");
    assert!(l.api.sefaz.quantos(Servico::Status) >= 1);
    l.api.estado.parar();
    tokio::time::timeout(Duration::from_secs(5), workers.terminar())
        .await
        .expect("os workers param");
}
