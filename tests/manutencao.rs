//! F7.c: backups e manutenção diária.

mod comum;

use axum::http::StatusCode;
use comum::loja::Loja;
use comum::{chamar, get};
use dfe_api::worker::{fila, manutencao};
use http_body_util::BodyExt;
use serde_json::{Value, json};

async fn backups(l: &Loja) -> Vec<String> {
    let (_, lista) = l.api.get("/v1/backups").await;
    lista
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["nome"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn backup_a_pedido() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    assert_eq!(l.api.get("/v1/backups").await.1, json!([]));
    let (status, b) = l.api.post("/v1/backups", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    assert_eq!(b["nome"], "banco-20261209-100000.db");
    assert_eq!(b["criado_em"], "2026-12-09T10:00:00-03:00");
    assert_eq!(l.api.get("/v1/backups").await.1, json!([b]));

    let resposta = chamar(&l.api.rotas, get("/v1/backups/banco-20261209-100000.db")).await;
    assert_eq!(resposta.status(), StatusCode::OK);
    let corpo = resposta.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(corpo.len() as u64, b["bytes"].as_u64().unwrap());
    // Abre como um banco íntegro, com os dados.
    let copia = dir.path().join("copia.db");
    std::fs::write(&copia, &corpo).unwrap();
    let pool = dfe_api::db::abrir(&copia).await.unwrap();
    let nome: String = sqlx::query_scalar("SELECT razao_social FROM emitentes")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(nome, "Restaurante de Teste LTDA");
    let integro: String = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(integro, "ok");
    pool.close().await;

    for nome in [
        "banco.db",
        "banco-20261209-100001.db",
        "..%2Fbanco.db",
        "..%5Cbanco.db",
        "banco-20261209-100000.db%00",
    ] {
        let (status, _) = l.api.get(&format!("/v1/backups/{nome}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{nome}");
    }
}

#[tokio::test]
async fn so_guarda_os_ultimos() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    l.api
        .patch("/v1/configuracoes", json!({ "backup": { "manter": 2 } }))
        .await;
    for _ in 0..4 {
        l.api.avancar(60);
        let (status, _) = l.api.post("/v1/backups", json!({})).await;
        assert_eq!(status, StatusCode::CREATED);
    }
    assert_eq!(
        backups(&l).await,
        ["banco-20261209-100400.db", "banco-20261209-100300.db"]
    );
}

#[tokio::test]
async fn manutencao_uma_vez_por_dia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let estado = &l.api.estado;
    let passar = async |segundos: i64| {
        l.api.avancar(segundos);
        manutencao::ciclo(estado).await.unwrap();
        manutencao::ciclo(estado).await.unwrap();
        fila::ciclo(estado).await.unwrap()
    };
    // Às 10:00: a das 03:00 não foi feita (o computador estava desligado).
    assert_eq!(passar(0).await, 1);
    assert_eq!(backups(&l).await.len(), 1);
    assert_eq!(passar(60).await, 0);
    // 02:59 e 03:00 do dia seguinte.
    assert_eq!(passar(16 * 3600 + 58 * 60).await, 0);
    assert_eq!(passar(60).await, 1);
    assert_eq!(backups(&l).await.len(), 2);
    assert_eq!(passar(3600).await, 0);
    let (_, t) = l.api.get("/v1/tarefas?tipo=backup").await;
    assert_eq!(t["total"], 2);
    assert_eq!(t["dados"][0]["estado"], "concluida");
}

#[tokio::test]
async fn falha_no_backup_vira_alerta() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    // A pasta de backups é um arquivo.
    let pasta = &l.api.estado.config.backups;
    std::fs::create_dir_all(pasta.parent().unwrap()).unwrap();
    std::fs::write(pasta, "").unwrap();
    let feito = manutencao::diaria(&l.api.estado).await;
    assert!(feito.is_err());
    let (status, _) = l.api.post("/v1/backups", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn limpeza_nao_toca_nas_notas() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    l.api.post_chave("/v1/vendas", "nova", v).await;
    let pool = &l.api.estado.pool;
    let velho = "2020-01-01T00:00:00Z";
    for sql in [
        "INSERT INTO comunicacoes (orgao, modelo, ambiente, servico, url, inicio)
         VALUES ('PR', 'nfce', 'homologacao', 'x', 'x', ?1)",
        "INSERT INTO idempotencias VALUES ('velha', 'x', 'x', 200, '{}', ?1)",
        "INSERT INTO tarefas (id, tipo, estado, executar_apos, criado_em, atualizado_em)
         VALUES (90, 'transmitir', 'concluida', ?1, ?1, ?1)",
        "INSERT INTO tarefas (id, tipo, estado, depende_de, executar_apos, criado_em,
             atualizado_em) VALUES (91, 'cancelar', 'pendente', 90, ?1, ?1, ?1)",
        "INSERT INTO tarefas (id, tipo, estado, executar_apos, criado_em, atualizado_em)
         VALUES (92, 'transmitir', 'falhou', ?1, ?1, ?1)",
        "INSERT INTO alertas (tipo, severidade, mensagem, criado_em, resolvido_em)
         VALUES ('x', 'info', 'resolvido', ?1, ?1)",
        "INSERT INTO alertas (tipo, severidade, mensagem, criado_em)
         VALUES ('y', 'info', 'aberto', ?1)",
        "UPDATE xmls SET criado_em = ?1",
        "UPDATE notas SET criado_em = ?1, atualizado_em = ?1",
    ] {
        sqlx::query(sql).bind(velho).execute(pool).await.unwrap();
    }
    manutencao::diaria(&l.api.estado).await.unwrap();
    let ver = async |sql: &'static str| -> Vec<String> {
        sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
    };
    assert_eq!(
        ver("SELECT inicio FROM comunicacoes WHERE inicio < '2021'").await,
        [""; 0]
    );
    assert_eq!(ver("SELECT chave FROM idempotencias").await, ["nova"]);
    assert_eq!(
        ver("SELECT CAST(id AS TEXT) FROM tarefas ORDER BY id").await,
        ["90", "91"]
    );
    assert_eq!(ver("SELECT mensagem FROM alertas").await, ["aberto"]);
    assert_eq!(ver("SELECT tipo FROM xmls").await.len(), 2);
}

#[tokio::test]
async fn alertas_preventivos() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let pool = &l.api.estado.pool;
    let abertos = async || -> Vec<(String, String)> {
        l.api.avancar(1);
        manutencao::diaria(&l.api.estado).await.unwrap();
        let (_, a) = l.api.get("/v1/alertas").await;
        let mut lista: Vec<(String, String)> = a["dados"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                let texto = |c: &str| a[c].as_str().unwrap().to_string();
                (texto("tipo"), texto("severidade"))
            })
            .collect();
        lista.sort();
        lista
    };
    let t = |tipo: &str, s: &str| (tipo.to_string(), s.to_string());
    assert_eq!(abertos().await, []);

    let validade = async |data: &str| {
        sqlx::query("UPDATE certificados SET valido_ate = ?")
            .bind(data)
            .execute(pool)
            .await
            .unwrap();
    };
    validade("2027-01-01T00:00:00Z").await;
    let mut v = l.venda();
    v["finalizar"] = json!(true);
    let (status, r): (_, Value) = l.api.post("/v1/vendas", v).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let uri = format!("/v1/series/{}", l.serie);
    l.api.patch(&uri, json!({ "proximo_numero": 10 })).await;
    sqlx::query("UPDATE produtos SET ncm = '99999999' WHERE id = ?")
        .bind(l.produto)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        abertos().await,
        [
            t("certificado_vencendo", "aviso"),
            t("lacuna_numeracao", "aviso"),
            t("ncm_invalido", "critico")
        ]
    );
    let (_, a) = l.api.get("/v1/alertas?tipo=lacuna_numeracao").await;
    let mensagem = a["dados"][0]["mensagem"].as_str().unwrap();
    assert!(mensagem.contains("nfce série 1: 2 a 9"), "{mensagem}");
    let (_, a) = l.api.get("/v1/alertas?tipo=ncm_invalido").await;
    let mensagem = a["dados"][0]["mensagem"].as_str().unwrap();
    assert!(mensagem.contains("10 (99999999)"), "{mensagem}");
    // Mais perto do vencimento, o mesmo alerta fica crítico.
    validade("2026-12-12T00:00:00Z").await;
    assert_eq!(abertos().await[0], t("certificado_vencendo", "critico"));

    // Resolvidos, somem sozinhos.
    validade("2030-01-01T00:00:00Z").await;
    sqlx::query("UPDATE produtos SET ncm = '22021000'")
        .execute(pool)
        .await
        .unwrap();
    let faixa = json!({ "modelo": "nfce", "serie": 1, "numero_inicial": 2, "numero_final": 9,
                        "justificativa": "Numeracao pulada por engano" });
    assert_eq!(
        l.api.post("/v1/inutilizacoes", faixa).await.0,
        StatusCode::CREATED
    );
    assert_eq!(abertos().await, []);
}
