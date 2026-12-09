//! F5.c: notas sem resposta, substituição, inutilização e a fila de tarefas.

mod comum;

use axum::http::StatusCode;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use dfe_api::dominio::reconciliacao;
use dfe_api::worker::{fila, sincronizador};
use serde_json::{Value, json};

async fn vender(l: &Loja) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post("/v1/vendas", v).await.1
}

async fn nota(l: &Loja, id: i64) -> Value {
    l.api.get(&format!("/v1/notas/{id}")).await.1
}

async fn situacao(l: &Loja, id: i64) -> String {
    nota(l, id).await["situacao"].as_str().unwrap().to_string()
}

/// Um ciclo do reconciliador e da fila, com o relógio adiantado.
async fn passar(l: &Loja, segundos: i64) -> usize {
    reconciliacao::agendar(&l.api.estado).await.unwrap();
    l.api.avancar(segundos);
    fila::ciclo(&l.api.estado).await.unwrap()
}

async fn encerrar_contingencia(l: &Loja) {
    let (_, c) = l.api.get("/v1/contingencias?abertas=true").await;
    let uri = format!("/v1/contingencias/{}/encerrar", c["dados"][0]["id"]);
    assert_eq!(l.api.post(&uri, json!({})).await.0, StatusCode::OK);
}

/// Alertas abertos.
async fn alertas(l: &Loja) -> Vec<String> {
    sqlx::query_scalar("SELECT tipo FROM alertas WHERE resolvido_em IS NULL ORDER BY id")
        .fetch_all(&l.api.estado.pool)
        .await
        .unwrap()
}

/// Uma nota `incerta` (1) e a substituta em contingência (2).
async fn sem_resposta(l: &Loja, resposta: Resposta) {
    l.api.sefaz.proxima(Servico::Autorizacao, resposta);
    assert_eq!(vender(l).await["nota"]["id"], 2);
    assert_eq!(situacao(l, 1).await, "incerta");
}

#[tokio::test]
async fn autorizada_e_substituida_vira_110112() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::TimeoutProcessada).await;
    assert_eq!(passar(&l, 0).await, 0, "dá tempo à SEFAZ");
    assert_eq!(passar(&l, 10).await, 1);
    let original = nota(&l, 1).await;
    assert_eq!(original["situacao"], "autorizada");
    assert_eq!(original["protocolo"], "141260000000001");
    // Espera a substituta.
    assert_eq!(passar(&l, 60).await, 0);
    encerrar_contingencia(&l).await;
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    let substituta = nota(&l, 2).await;
    assert_eq!(substituta["situacao"], "autorizada");
    assert_eq!(passar(&l, 0).await, 1);
    assert_eq!(situacao(&l, 1).await, "substituida");
    let (_, e) = l.api.get("/v1/notas/1/eventos").await;
    assert_eq!(e[0]["tipo"], "110112");
    assert_eq!(e[0]["situacao"], "registrado");
    assert_eq!(e[0]["protocolo"], "141260000000003");
    let pedido = l.api.sefaz.ultimo(Servico::Evento);
    assert_eq!(tag(&pedido, "chNFeRef"), substituta["chave"]);
    assert_eq!(tag(&pedido, "chNFe"), original["chave"]);
    assert_eq!(passar(&l, 60).await, 0);
    assert_eq!(alertas(&l).await, [""; 0]);
}

#[tokio::test]
async fn inexistente_e_substituida_tem_o_numero_inutilizado() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::Timeout).await;
    passar(&l, 10).await;
    // A SEFAZ diz que não existe, mas pode estar atrasada.
    assert_eq!(situacao(&l, 1).await, "incerta");
    assert_eq!(passar(&l, 60).await, 0);
    assert_eq!(l.api.sefaz.quantos(Servico::Inutilizacao), 0);
    passar(&l, 300).await;
    assert_eq!(situacao(&l, 1).await, "inutilizada");
    assert_eq!(l.api.sefaz.quantos(Servico::Consulta), 2);
    let pedido = l.api.sefaz.ultimo(Servico::Inutilizacao);
    assert_eq!(
        (tag(&pedido, "nNFIni"), tag(&pedido, "nNFFin")),
        ("1".into(), "1".into())
    );
    let (xml,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM xmls WHERE tipo = 'inutilizacao_processada'")
            .fetch_one(&l.api.estado.pool)
            .await
            .unwrap();
    assert_eq!(xml, 1);
}

#[tokio::test]
async fn atrasada_na_sefaz_nao_e_inutilizada() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::Timeout).await;
    passar(&l, 10).await;
    l.api.sefaz.processar_atrasada();
    passar(&l, 300).await;
    assert_eq!(situacao(&l, 1).await, "autorizada");
    assert_eq!(l.api.sefaz.quantos(Servico::Inutilizacao), 0);
    let i: String = sqlx::query_scalar("SELECT situacao FROM inutilizacoes")
        .fetch_one(&l.api.estado.pool)
        .await
        .unwrap();
    assert_eq!(i, "erro");
}

#[tokio::test]
async fn incerta_sem_substituta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let desligada = json!({ "contingencia_automatica": false });
    l.api.patch("/v1/configuracoes", desligada).await;
    for resposta in [Resposta::TimeoutProcessada, Resposta::Timeout] {
        l.api.sefaz.proxima(Servico::Autorizacao, resposta);
        assert_eq!(vender(&l).await["nota"]["situacao"], "incerta");
    }
    passar(&l, 10).await;
    // A primeira já estava autorizada; a segunda não existia e foi reenviada.
    assert_eq!(situacao(&l, 1).await, "autorizada");
    assert_eq!(situacao(&l, 2).await, "autorizada");
    assert_eq!(l.api.sefaz.quantos(Servico::Autorizacao), 3);
    let (_, h) = l.api.get("/v1/notas/2/historico").await;
    assert!(h.to_string().contains("não consta na SEFAZ"));
}

#[tokio::test]
async fn contingencia_reenviada_em_duplicidade() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    assert_eq!(vender(&l).await["nota"]["situacao"], "contingencia");
    encerrar_contingencia(&l).await;
    // Autorizada, mas a resposta se perde; no reenvio a SEFAZ diz 204.
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::TimeoutProcessada);
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(situacao(&l, 1).await, "contingencia");
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(situacao(&l, 1).await, "incerta");
    assert_eq!(nota(&l, 1).await["cstat"], 204);
    passar(&l, 10).await;
    let n = nota(&l, 1).await;
    assert_eq!(n["situacao"], "autorizada");
    assert_eq!(n["protocolo"], "141260000000001");
}

#[tokio::test]
async fn numero_de_outra_nota_na_sefaz() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Rejeita(539, "Duplicidade de NF-e com diferenca na Chave de Acesso"),
    );
    let e = vender(&l).await;
    assert_eq!(e["cstat"], 539, "{e}");
    assert_eq!(situacao(&l, 1).await, "rejeitada");
    assert_eq!(alertas(&l).await, ["numero_duplicado"]);
}

#[tokio::test]
async fn substituicao_recusada_pede_decisao() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::TimeoutProcessada).await;
    passar(&l, 10).await;
    encerrar_contingencia(&l).await;
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    l.api.sefaz.proxima(
        Servico::Evento,
        Resposta::Rejeita(501, "Prazo de cancelamento"),
    );
    passar(&l, 0).await;
    assert_eq!(situacao(&l, 1).await, "autorizada");
    assert_eq!(
        alertas(&l).await,
        ["substituicao_recusada", "tarefa_falhou"]
    );
    assert_eq!(passar(&l, 3600).await, 0, "não insiste sozinha");
    let (_, t) = l.api.get("/v1/tarefas?tipo=substituir").await;
    let t = &t["dados"][0];
    assert_eq!(t["estado"], "falhou");
    assert_eq!(t["ultimo_erro"], "Prazo de cancelamento");
    let uri = format!("/v1/tarefas/{}/reexecutar", t["id"]);
    let (status, t) = l.api.post(&uri, json!({})).await;
    assert_eq!((status, &t["estado"]), (StatusCode::OK, &json!("pendente")));
    passar(&l, 0).await;
    assert_eq!(situacao(&l, 1).await, "substituida");
    let (status, _) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn evento_registrado_sem_resposta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::TimeoutProcessada).await;
    passar(&l, 10).await;
    encerrar_contingencia(&l).await;
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    l.api
        .sefaz
        .proxima(Servico::Evento, Resposta::TimeoutProcessada);
    passar(&l, 0).await;
    assert_eq!(situacao(&l, 1).await, "autorizada");
    let (_, t) = l.api.get("/v1/tarefas?estado=pendente").await;
    assert_eq!(t["dados"][0]["tentativas"], 1);
    assert_eq!(t["dados"][0]["executar_apos"], "2026-12-09T10:00:40-03:00");
    assert_eq!(passar(&l, 29).await, 0);
    assert_eq!(passar(&l, 1).await, 1);
    // 573: já registrado; o protocolo vem da consulta.
    assert_eq!(situacao(&l, 1).await, "substituida");
    let (_, e) = l.api.get("/v1/notas/1/eventos").await;
    assert_eq!(e[0]["situacao"], "registrado");
    assert_eq!(e[0]["protocolo"], "141260000000003");
}

#[tokio::test]
async fn consulta_insiste_com_intervalo_crescente() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::Timeout).await;
    l.api.sefaz.sempre(
        Servico::Consulta,
        Resposta::Rejeita(656, "Consumo Indevido"),
    );
    let mut esperas = Vec::new();
    passar(&l, 10).await;
    for _ in 0..5 {
        let (_, t) = l.api.get("/v1/tarefas?estado=pendente").await;
        let apos = t["dados"][0]["executar_apos"].as_str().unwrap();
        let apos = chrono::DateTime::parse_from_rfc3339(apos).unwrap();
        let espera = (apos.to_utc() - l.api.estado.agora()).num_seconds();
        esperas.push(espera);
        assert_eq!(passar(&l, espera).await, 1);
    }
    assert_eq!(esperas, [30, 60, 120, 240, 480]);
    assert_eq!(alertas(&l).await, ["nota_incerta"]);
    l.api.sefaz.sempre(Servico::Consulta, Resposta::Normal);
    l.api.sefaz.processar_atrasada();
    assert_eq!(passar(&l, 3600).await, 1);
    assert_eq!(situacao(&l, 1).await, "autorizada");
    assert_eq!(alertas(&l).await, [""; 0]);
}

#[tokio::test]
async fn consultar_a_pedido() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let n = vender(&l).await["nota"].clone();
    let (status, r) = l.api.post("/v1/notas/1/consultar", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["sefaz"]["situacao"], "autorizada");
    assert_eq!(r["nota"], n);
    // Cancelada por outro sistema.
    l.api.sefaz.cancelar_por_fora(n["chave"].as_str().unwrap());
    let (_, r) = l.api.post("/v1/notas/1/consultar", json!({})).await;
    assert_eq!(r["sefaz"]["situacao"], "cancelada");
    assert_eq!(r["nota"]["situacao"], "cancelada");
    // Sem comunicação.
    l.api.sefaz.proxima(Servico::Consulta, Resposta::Conexao);
    let (status, _) = l.api.post("/v1/notas/1/consultar", json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _) = l.api.post("/v1/notas/99/consultar", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Incerta: descobre na hora, sem esperar a fila.
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::TimeoutProcessada);
    vender(&l).await;
    let (_, r) = l.api.post("/v1/notas/2/consultar", json!({})).await;
    assert_eq!(r["nota"]["situacao"], "autorizada");
    assert_eq!(r["nota"]["substituta_id"], 3);
}

#[tokio::test]
async fn descartada_tem_o_numero_inutilizado() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    vender(&l).await;
    let desligada = json!({ "inutilizacao_automatica": false });
    l.api.patch("/v1/configuracoes", desligada).await;
    l.api.post("/v1/notas/1/descartar", json!({})).await;
    assert_eq!(passar(&l, 0).await, 0);
    let ligada = json!({ "inutilizacao_automatica": null });
    l.api.patch("/v1/configuracoes", ligada).await;
    assert_eq!(passar(&l, 0).await, 1);
    assert_eq!(situacao(&l, 1).await, "inutilizada");
}

#[tokio::test]
async fn inutilizacao_repetida_ou_recusada() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    for (cstat, esperada) in [(563, "inutilizada"), (241, "descartada")] {
        l.api
            .sefaz
            .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
        let id = vender(&l).await["nota_id"].as_i64().unwrap();
        l.api
            .post(&format!("/v1/notas/{id}/descartar"), json!({}))
            .await;
        l.api
            .sefaz
            .proxima(Servico::Inutilizacao, Resposta::Rejeita(cstat, "Recusada"));
        passar(&l, 0).await;
        assert_eq!(situacao(&l, id).await, esperada, "{cstat}");
    }
    let recusada: Vec<String> = alertas(&l).await;
    assert_eq!(recusada, ["inutilizacao_recusada", "tarefa_falhou"]);
}

#[tokio::test]
async fn tarefas_pelas_rotas() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    sem_resposta(&l, Resposta::Timeout).await;
    passar(&l, 0).await;
    let (_, t) = l.api.get("/v1/tarefas?nota_id=1").await;
    assert_eq!(t["total"], 1);
    let id = t["dados"][0]["id"].as_i64().unwrap();
    assert_eq!(t["dados"][0]["tipo"], "reconciliar");
    let uri = format!("/v1/tarefas/{id}");
    let (status, t) = l.api.post(&format!("{uri}/cancelar"), json!({})).await;
    assert_eq!(
        (status, &t["estado"]),
        (StatusCode::OK, &json!("cancelada"))
    );
    let (status, _) = l.api.post(&format!("{uri}/cancelar"), json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(l.api.get(&uri).await.1["estado"], "cancelada");
    let (status, _) = l.api.get("/v1/tarefas/99").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
