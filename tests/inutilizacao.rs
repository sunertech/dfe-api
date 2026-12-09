//! F7.a: inutilização de numeração e lacunas.

mod comum;

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico, tag};
use comum::{chamar, get};
use dfe_api::worker::fila;
use http_body_util::BodyExt;
use serde_json::{Value, json};

const URI: &str = "/v1/inutilizacoes";

fn faixa(inicial: i64, ultimo: i64) -> Value {
    json!({ "modelo": "nfce", "serie": 1, "numero_inicial": inicial, "numero_final": ultimo,
            "justificativa": "Numeracao pulada por engano" })
}

async fn vender(l: &Loja) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post("/v1/vendas", v).await.1
}

#[tokio::test]
async fn inutiliza_uma_faixa() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l).await;
    let uri = format!("/v1/series/{}", l.serie);
    l.api.patch(&uri, json!({ "proximo_numero": 10 })).await;
    let lacunas = format!("{uri}/lacunas");
    assert_eq!(
        l.api.get(&lacunas).await.1,
        json!([{ "numero_inicial": 2, "numero_final": 9, "situacao": "sem_nota", "nota_id": null }])
    );
    let (status, i) = l.api.post(URI, faixa(2, 9)).await;
    assert_eq!(status, StatusCode::CREATED, "{i}");
    assert_eq!(i["situacao"], "homologada");
    assert_eq!(i["protocolo"], "141260000000002");
    let pedido = l.api.sefaz.ultimo(Servico::Inutilizacao);
    for (nome, valor) in [
        ("ano", "26"),
        ("mod", "65"),
        ("serie", "1"),
        ("nNFIni", "2"),
        ("nNFFin", "9"),
        ("xJust", "Numeracao pulada por engano"),
    ] {
        assert_eq!(tag(&pedido, nome), valor, "{nome}");
    }
    assert_eq!(l.api.get(&lacunas).await.1, json!([]));
    let id = &i["id"];
    assert_eq!(l.api.get(&format!("{URI}/{id}")).await.1, i);
    assert_eq!(
        l.api.get(&format!("{URI}?situacao=homologada")).await.1["total"],
        1
    );
    let resposta = chamar(&l.api.rotas, get(&format!("{URI}/{id}/xml"))).await;
    let xml = resposta.into_body().collect().await.unwrap().to_bytes();
    let xml = String::from_utf8_lossy(&xml);
    assert!(
        xml.contains("<inutNFe") && xml.contains("<retInutNFe"),
        "{xml}"
    );
}

#[tokio::test]
async fn faixa_que_inclui_os_proximos_numeros() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let (status, _) = l.api.post(URI, faixa(1, 5)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(vender(&l).await["nota"]["numero"], 6);
}

#[tokio::test]
async fn pedidos_recusados() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    vender(&l).await;
    let com = |campo: &str, valor: Value| {
        let mut f = faixa(5, 9);
        f[campo] = valor;
        f
    };
    for (corpo, campo) in [
        (com("justificativa", json!("curta")), "justificativa"),
        (com("numero_inicial", json!(0)), "numero_inicial"),
        (com("numero_final", json!(4)), "numero_final"),
        (com("numero_final", json!(20_000)), "numero_final"),
        (com("serie", json!(9)), "serie"),
        (com("modelo", json!("nfse")), "modelo"),
    ] {
        let (status, e) = l.api.post(URI, corpo).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}");
        assert_eq!(campos(&e), [campo]);
    }
    let (status, e) = l.api.post(URI, faixa(1, 5)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    assert_eq!(l.api.sefaz.quantos(Servico::Inutilizacao), 0);
    // A SEFAZ recusa.
    l.api.sefaz.proxima(
        Servico::Inutilizacao,
        Resposta::Rejeita(241, "Numero usado"),
    );
    let (status, e) = l.api.post(URI, faixa(5, 9)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(e["cstat"], 241);
    assert!(e.get("nota_id").is_none());
    // Pode tentar de novo.
    let (status, i) = l.api.post(URI, faixa(5, 9)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(i["id"], 1);
}

#[tokio::test]
async fn sem_resposta_a_fila_tenta_de_novo() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api
        .sefaz
        .proxima(Servico::Inutilizacao, Resposta::Timeout);
    let (status, i) = l.api.post(URI, faixa(1, 3)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{i}");
    assert_eq!(i["situacao"], "pendente");
    fila::ciclo(&l.api.estado).await.unwrap();
    let (_, i) = l.api.get(&format!("{URI}/{}", i["id"])).await;
    assert_eq!(i["situacao"], "homologada");
}

#[tokio::test]
async fn nota_rejeitada_na_faixa_fica_inutilizada() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    vender(&l).await;
    let uri = format!("/v1/series/{}/lacunas", l.serie);
    let (_, lacunas) = l.api.get(&uri).await;
    assert_eq!(lacunas[0]["situacao"], "rejeitada");
    assert_eq!(lacunas[0]["nota_id"], 1);
    let (status, _) = l.api.post(URI, faixa(1, 1)).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, n) = l.api.get("/v1/notas/1").await;
    assert_eq!(n["situacao"], "inutilizada");
    assert_eq!(l.api.get(&uri).await.1, json!([]));
}
