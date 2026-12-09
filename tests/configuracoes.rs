//! F3.c: configurações de negócio (`/v1/configuracoes`).

mod comum;

use axum::http::StatusCode;
use comum::api::*;
use comum::referencia::banco_referencia;
use dfe_api::dominio::configuracoes::{self, Configuracoes};
use serde_json::{Value, json};

#[tokio::test]
async fn padroes_e_merge_patch() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let (status, c) = api.get("/v1/configuracoes").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(c["timeout_nfce_ms"], 5000);
    assert_eq!(c["contingencia_automatica"], true);
    assert_eq!(c["limite_identificacao_nfce"], "10000");
    assert_eq!(c["responsavel_tecnico_csrt_configurado"], false);
    let (status, c) = api
        .patch(
            "/v1/configuracoes",
            json!({ "timeout_nfce_ms": 8000, "cupom": { "mensagem_contribuinte": "Volte sempre" } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{c}");
    assert_eq!(c["timeout_nfce_ms"], 8000);
    assert_eq!(c["cupom"]["mensagem_contribuinte"], "Volte sempre");
    assert_eq!(c["cupom"]["detalhar_itens"], true, "o resto do grupo fica");
    assert_eq!(api.estado.configuracoes().timeout_nfce_ms, 8000, "na hora");
    // Só o que mudou vai para o banco, e sobrevive a reiniciar.
    let chaves: Vec<String> = sqlx::query_scalar(
        "SELECT chave FROM configuracoes WHERE chave <> 'banco_inicial' ORDER BY 1",
    )
    .fetch_all(&api.estado.pool)
    .await
    .unwrap();
    assert_eq!(chaves, ["cupom", "timeout_nfce_ms"]);
    let lidas = configuracoes::carregar(&api.estado.pool).await.unwrap();
    assert_eq!(lidas, *api.estado.configuracoes());
    // null volta ao padrão.
    let (_, c) = api
        .patch(
            "/v1/configuracoes",
            json!({ "timeout_nfce_ms": null, "cupom": null }),
        )
        .await;
    assert_eq!(c["timeout_nfce_ms"], 5000);
    let lidas = configuracoes::carregar(&api.estado.pool).await.unwrap();
    assert_eq!(lidas, Configuracoes::default());
}

#[tokio::test]
async fn valores_invalidos_nao_gravam_nada() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    for (corpo, apontado) in [
        (json!({ "timeout_nfce_ms": 10 }), "timeout_nfce_ms"),
        (json!({ "timeout_nfce_ms": "x" }), "timeout_nfce_ms"),
        (json!({ "fuso_horario": "Europe/Lisbon" }), "fuso_horario"),
        (
            json!({ "backup": { "horario": "25:00" } }),
            "backup.horario",
        ),
        (
            json!({ "cupom_formato_resposta": "escpos" }),
            "cupom_formato_resposta",
        ),
        (json!({ "intervalo_monitor_s": 1 }), "intervalo_monitor_s"),
        (
            json!({ "responsavel_tecnico": { "cnpj": "1", "contato": "X", "email": "x@x",
                                             "telefone": "4433220000" } }),
            "responsavel_tecnico.cnpj",
        ),
    ] {
        let (status, r) = api.patch("/v1/configuracoes", corpo.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{corpo}");
        assert_eq!(campos(&r), [apontado], "{r}");
    }
    let (status, _) = api
        .patch("/v1/configuracoes", json!({ "inexistente": 1 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(*api.estado.configuracoes(), Configuracoes::default());
}

#[tokio::test]
async fn csrt_e_segredo() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let segredo = "G8063VRTNDMO886SFNK5LDUDEI24XJ22YIPO";
    let (status, c) = api
        .patch(
            "/v1/configuracoes",
            json!({ "responsavel_tecnico_csrt": segredo,
                    "responsavel_tecnico": { "cnpj": "06.157.250/0001-16", "contato": "Fulano",
                        "email": "a@b.com", "telefone": "(44) 3322-0000", "csrt_id": "01" } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{c}");
    assert_eq!(c["responsavel_tecnico_csrt_configurado"], true);
    assert!(!c.to_string().contains(segredo));
    assert_eq!(c["responsavel_tecnico"]["telefone"], "4433220000");
    let valor: String = sqlx::query_scalar(
        "SELECT valor FROM configuracoes WHERE chave = 'responsavel_tecnico_csrt' AND segredo = 1",
    )
    .fetch_one(&api.estado.pool)
    .await
    .unwrap();
    assert!(!valor.contains(segredo));
    let lido = configuracoes::csrt(&api.estado.pool, &api.estado.cofre)
        .await
        .unwrap();
    assert_eq!(lido.as_deref(), Some(segredo));
    // O GET devolvido inteiro pode voltar num PATCH.
    let (status, _) = api.patch("/v1/configuracoes", c).await;
    assert_eq!(status, StatusCode::OK);
    let (_, c) = api
        .patch(
            "/v1/configuracoes",
            json!({ "responsavel_tecnico_csrt": null }),
        )
        .await;
    assert_eq!(c["responsavel_tecnico_csrt_configurado"], false);
}

#[tokio::test]
async fn chave_estranha_no_banco_nao_impede_a_subida() {
    let dir = tempfile::tempdir().unwrap();
    let pool = banco_referencia(dir.path()).await;
    sqlx::query(
        "INSERT INTO configuracoes (chave, valor, atualizado_em)
         VALUES ('de_outra_versao', '1', 'x'), ('timeout_nfce_ms', '\"x\"', 'x'),
                ('timeout_nfe_ms', '9000', 'x')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let c = configuracoes::carregar(&pool).await.unwrap();
    assert_eq!(c.timeout_nfce_ms, 5000);
    assert_eq!(c.timeout_nfe_ms, 9000);
    let _: Value = serde_json::to_value(&c).unwrap();
}
