//! F6: notificações em tempo real e alertas.

mod comum;

use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use comum::loja::Loja;
use comum::sefaz::{Resposta, Servico};
use comum::{chamar, get, tipo};
use dfe_api::dominio::reconciliacao;
use dfe_api::worker::{fila, sincronizador};
use http_body_util::BodyExt;
use serde_json::{Value, json};

/// Ouvinte de `GET /v1/notificacoes`.
struct Ouvinte {
    corpo: Body,
    texto: String,
}

impl Ouvinte {
    async fn novo(l: &Loja) -> Self {
        let resposta = chamar(&l.api.rotas, get("/v1/notificacoes")).await;
        assert_eq!(resposta.status(), StatusCode::OK);
        assert_eq!(tipo(&resposta), "text/event-stream");
        Self {
            corpo: resposta.into_body(),
            texto: String::new(),
        }
    }

    /// Próxima notificação (tipo e dados); `None` se a conexão acabou.
    async fn proxima(&mut self) -> Option<(String, Value)> {
        loop {
            if let Some(fim) = self.texto.find("\n\n") {
                let bloco: String = self.texto.drain(..fim + 2).collect();
                let campo = |nome: &str| {
                    bloco
                        .lines()
                        .find_map(|l| l.strip_prefix(nome))
                        .map(|v| v.trim().to_string())
                };
                if let (Some(tipo), Some(dados)) = (campo("event:"), campo("data:")) {
                    return Some((tipo, serde_json::from_str(&dados).unwrap()));
                }
                continue;
            }
            let espera = tokio::time::timeout(Duration::from_secs(5), self.corpo.frame());
            let quadro = espera.await.expect("notificação em até 5 s")?.unwrap();
            let bytes = quadro.into_data().unwrap();
            self.texto.push_str(std::str::from_utf8(&bytes).unwrap());
        }
    }

    /// As próximas `n`, só o tipo.
    async fn tipos(&mut self, n: usize) -> Vec<String> {
        let mut tipos = Vec::new();
        for _ in 0..n {
            tipos.push(self.proxima().await.expect("conexão aberta").0);
        }
        tipos
    }
}

async fn vender(l: &Loja) -> Value {
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post("/v1/vendas", v).await.1
}

#[tokio::test]
async fn autorizacao_de_nota_que_estava_em_contingencia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let mut o = Ouvinte::novo(&l).await;
    let mut outro = Ouvinte::novo(&l).await;

    l.api.sefaz.proxima(Servico::Autorizacao, Resposta::Conexao);
    let r = vender(&l).await;
    let tipos = o.tipos(3).await;
    // A primeira tentativa volta a `assinada`; depois entra em contingência.
    assert_eq!(
        tipos,
        ["nota.assinada", "contingencia.aberta", "nota.contingencia"]
    );
    let (_, c) = l.api.get("/v1/contingencias?abertas=true").await;
    let uri = format!("/v1/contingencias/{}/encerrar", c["dados"][0]["id"]);
    l.api.post(&uri, json!({})).await;
    sincronizador::ciclo(&l.api.estado).await.unwrap();
    let (tipo, dados) = o.proxima().await.unwrap();
    assert_eq!(tipo, "contingencia.encerrada");
    assert!(dados["fim"].is_string());
    let (tipo, dados) = o.proxima().await.unwrap();
    assert_eq!(tipo, "nota.autorizada");
    assert_eq!(dados["id"], r["nota"]["id"]);
    assert_eq!(dados["situacao"], "autorizada");
    assert!(dados["protocolo"].is_string());

    // O servidor parando encerra a conexão de quem ouve.
    assert_eq!(outro.tipos(5).await.last().unwrap(), "nota.autorizada");
    l.api.estado.parar();
    assert!(o.proxima().await.is_none());
    assert!(outro.proxima().await.is_none());
}

#[tokio::test]
async fn rejeicao_substituicao_e_alerta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let mut o = Ouvinte::novo(&l).await;
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::Rejeita(806, "Rejeicao"));
    vender(&l).await;
    assert_eq!(o.tipos(1).await, ["nota.rejeitada"]);
    l.api
        .sefaz
        .proxima(Servico::Autorizacao, Resposta::TimeoutProcessada);
    vender(&l).await;
    assert_eq!(
        o.tipos(3).await,
        ["nota.incerta", "contingencia.aberta", "nota.contingencia"]
    );
    reconciliacao::agendar(&l.api.estado).await.unwrap();
    l.api.avancar(10);
    fila::ciclo(&l.api.estado).await.unwrap();
    assert_eq!(o.tipos(1).await, ["nota.autorizada"]);

    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Rejeita(539, "Duplicidade com outra chave"),
    );
    let (status, _) = l.api.post("/v1/notas/3/transmitir", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(o.tipos(2).await, ["nota.rejeitada", "alerta.criado"]);
}

#[tokio::test]
async fn ouvir_exige_o_token() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let req = comum::pedido(axum::http::Method::GET, "/v1/notificacoes", None)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        chamar(&l.api.rotas, req).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn alertas_pelas_rotas() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api.sefaz.proxima(
        Servico::Autorizacao,
        Resposta::Rejeita(539, "Duplicidade com outra chave"),
    );
    vender(&l).await;
    let (_, s) = l.api.get("/v1/sistema").await;
    assert_eq!(s["alertas_abertos"], 1);
    assert_eq!(s["notas_pendentes"], 0);
    assert_eq!(s["contingencias_abertas"], json!([]));
    assert_eq!(s["emitentes"][0]["ambiente"], "homologacao");
    assert!(s["emitentes"][0]["certificado_valido_ate"].is_string());

    let (_, a) = l.api.get("/v1/alertas").await;
    assert_eq!(a["total"], 1);
    assert_eq!(a["dados"][0]["tipo"], "numero_duplicado");
    assert_eq!(a["dados"][0]["severidade"], "critico");
    assert_eq!(a["dados"][0]["nota_id"], 1);
    assert_eq!(
        l.api.get("/v1/alertas?severidade=aviso").await.1["total"],
        0
    );
    let uri = format!("/v1/alertas/{}/resolver", a["dados"][0]["id"]);
    let (status, r) = l.api.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(r["resolvido_em"].is_string());
    assert_eq!(l.api.post(&uri, json!({})).await.1, r);
    assert_eq!(l.api.get("/v1/alertas").await.1["total"], 0);
    assert_eq!(l.api.get("/v1/alertas?resolvidos=true").await.1["total"], 1);
    let (status, _) = l.api.post("/v1/alertas/99/resolver", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
