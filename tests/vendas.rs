//! F4.a: vendas, itens e pagamentos.

mod comum;

use axum::http::StatusCode;
use comum::api::campos;
use comum::loja::Loja;
use serde_json::{Value, json};

#[tokio::test]
async fn venda_soma_itens_pagamentos_e_troco() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let (status, v) = l
        .api
        .post(
            "/v1/vendas",
            json!({
                "caixa_id": l.caixa,
                "referencia_externa": "COMANDA-1",
                "consumidor": { "documento": "529.982.247-25" },
                "desconto": "1.00",
                "acrescimo": "2.50",
                "itens": [
                    { "produto_codigo": "7891234567895", "quantidade": "2" },
                    { "produto_codigo": "20", "quantidade": "0.345", "desconto": "0.16" }
                ],
                "pagamentos": [
                    { "forma_pagamento_id": l.dinheiro, "valor": "40" },
                    { "forma_pagamento_id": l.credito, "valor": "10",
                      "cartao": { "bandeira": "visa", "autorizacao": "123456",
                                  "credenciadora_cnpj": "01.027.058/0001-91" } }
                ]
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    assert_eq!(v["estado"], "aberta");
    assert_eq!(v["consumidor_documento"], "52998224725");
    // 2 × 12,50 + (0,345 × 59,90 = 20,6655 → 20,67) − 0,16
    assert_eq!(v["itens"][1]["total"], "20.51");
    assert_eq!(v["itens"][1]["descricao"], "Refeição por Quilo");
    assert_eq!(v["subtotal"], "45.51");
    assert_eq!(v["total"], "47.01");
    assert_eq!(v["pago"], "50");
    assert_eq!(v["troco"], "2.99");
    assert_eq!(v["pagamentos"][1]["bandeira"], "01");
    let uri = format!("/v1/vendas/{}", v["id"]);
    let (_, detalhe) = l.api.get(&uri).await;
    assert_eq!(detalhe["notas"], json!([]));
    assert_eq!(detalhe["itens"], v["itens"]);
}

#[tokio::test]
async fn comanda_incremental() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = l
        .api
        .criar("/v1/vendas", json!({ "caixa_id": l.caixa }))
        .await;
    let uri = format!("/v1/vendas/{id}");
    let (status, a) = l
        .api
        .post(
            &format!("{uri}/itens"),
            json!({ "produto_id": l.produto, "observacao": "sem gelo" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    assert_eq!(
        (&a["sequencia"], &a["quantidade"]),
        (&json!(1), &json!("1"))
    );
    let (_, b) = l
        .api
        .post(
            &format!("{uri}/itens"),
            json!({ "produto_id": l.produto, "preco_unitario": "10" }),
        )
        .await;
    assert_eq!(b["sequencia"], 2);
    let (status, a) = l
        .api
        .patch(
            &format!("{uri}/itens/{}", a["id"]),
            json!({ "quantidade": "3", "desconto": "2.50" }),
        )
        .await;
    assert_eq!((status, &a["total"]), (StatusCode::OK, &json!("35")));
    assert_eq!(a["observacao"], "sem gelo");
    let (status, _) = l.api.delete(&format!("{uri}/itens/{}", b["id"])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, v) = l.api.get(&uri).await;
    assert_eq!(v["total"], "35", "o item cancelado não soma");
    assert_eq!(v["itens"][1]["cancelado"], true);
    let (status, _) = l
        .api
        .patch(
            &format!("{uri}/itens/{}", b["id"]),
            json!({ "quantidade": "1" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // Pagamento e estorno.
    let (status, p) = l
        .api
        .post(
            &format!("{uri}/pagamentos"),
            json!({ "forma_pagamento_id": l.pix, "valor": "35" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{p}");
    let (status, _) = l.api.delete(&format!("{uri}/pagamentos/{}", p["id"])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, v) = l.api.get(&uri).await;
    assert_eq!(
        (&v["pago"], &v["pagamentos"][0]["estado"]),
        (&json!("0"), &json!("cancelado"))
    );
    // Dados da venda.
    let (_, v) = l
        .api
        .patch(
            &uri,
            json!({ "consumidor": { "documento": "52998224725", "nome": "João" }, "desconto": "5" }),
        )
        .await;
    assert_eq!(
        (&v["total"], &v["consumidor_nome"]),
        (&json!("30"), &json!("João"))
    );
    let (_, v) = l.api.patch(&uri, json!({ "consumidor": null })).await;
    assert_eq!(v["consumidor_documento"], Value::Null);
    assert_eq!(v["total"], "30", "o resto não muda");
}

#[tokio::test]
async fn pedido_invalido_aponta_o_campo_e_nao_grava() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let (status, r) = l
        .api
        .post(
            "/v1/vendas",
            json!({
                "caixa_id": 99,
                "consumidor": { "documento": "1" },
                "itens": [
                    { "produto_codigo": "naoexiste" },
                    { "produto_id": l.produto, "quantidade": "1.5" },
                    { "produto_id": l.produto, "desconto": "99" },
                    { "produto_id": l.produto, "quantidade": "0" },
                    {}
                ],
                "pagamentos": [
                    { "forma_pagamento_id": 99, "valor": "1" },
                    { "forma_pagamento_id": l.credito, "valor": "0", "cartao": { "bandeira": "x" } }
                ]
            }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        campos(&r),
        [
            "caixa_id",
            "consumidor.documento",
            "itens[0].produto_codigo",
            "itens[1].quantidade",
            "itens[2].desconto",
            "itens[3].quantidade",
            "itens[4].produto_id",
            "pagamentos[0].forma_pagamento_id",
            "pagamentos[1].valor",
            "pagamentos[1].cartao.bandeira",
        ]
    );
    let (_, lista) = l.api.get("/v1/vendas").await;
    assert_eq!(lista["total"], 0);
}

#[tokio::test]
async fn filtra_por_estado_caixa_e_dia() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = l.api.criar("/v1/vendas", l.venda()).await;
    // 23:30 de 08/12 em Brasília já é dia 9 em UTC.
    sqlx::query("UPDATE vendas SET criado_em = '2026-12-09T02:30:00Z' WHERE id = ?")
        .bind(id)
        .execute(&l.api.estado.pool)
        .await
        .unwrap();
    for (filtro, total) in [
        ("estado=aberta", 1),
        ("estado=finalizada", 0),
        ("caixa_id=99", 0),
        ("de=2026-12-08&ate=2026-12-08", 1),
        ("de=2026-12-09", 0),
        ("ate=2026-12-07", 0),
    ] {
        let (status, lista) = l.api.get(&format!("/v1/vendas?{filtro}")).await;
        assert_eq!(status, StatusCode::OK, "{filtro}: {lista}");
        assert_eq!(lista["total"], total, "{filtro}");
    }
    let (status, _) = l.api.get("/v1/vendas?estado=fechada").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn venda_cancelada_nao_muda_mais() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let id = l.api.criar("/v1/vendas", l.venda()).await;
    let uri = format!("/v1/vendas/{id}");
    let motivo = json!({ "motivo": "Cliente desistiu" });
    let (status, r) = l.api.post(&format!("{uri}/cancelar"), motivo.clone()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["venda"]["estado"], "cancelada");
    assert_eq!(r["venda"]["motivo_cancelamento"], "Cliente desistiu");
    let (status, _) = l.api.post(&format!("{uri}/cancelar"), motivo).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = l
        .api
        .post(&format!("{uri}/itens"), json!({ "produto_id": l.produto }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = l.api.patch(&uri, json!({ "desconto": "1" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn referencia_externa_nao_se_repete() {
    let dir = tempfile::tempdir().unwrap();
    let l = Loja::nova(dir.path()).await;
    let mut v = l.venda();
    v["referencia_externa"] = "COMANDA-7".into();
    l.api.criar("/v1/vendas", v.clone()).await;
    let (status, _) = l.api.post("/v1/vendas", v).await;
    assert_eq!(status, StatusCode::CONFLICT);
}
