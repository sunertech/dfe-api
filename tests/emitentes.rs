//! F3.a: emitentes, CSC, certificados, séries e autorizados a baixar o XML.

mod comum;

use axum::http::StatusCode;
use comum::api::*;
use comum::post_multipart;
use serde_json::{Value, json};

fn com(mut base: Value, campo: &str, valor: Value) -> Value {
    base[campo] = valor;
    base
}

// ───────────────────────────── emitente ─────────────────────────────

#[tokio::test]
async fn cria_normaliza_e_detalha() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let (status, e) = api.post("/v1/emitentes", emitente()).await;
    assert_eq!(status, StatusCode::CREATED, "{e}");
    assert_eq!(e["documento"], CNPJ);
    assert_eq!(e["cep"], "87701000");
    assert_eq!(e["telefone"], "4433220000");
    assert_eq!(e["ambiente"], "homologacao", "o padrão não é produção");
    assert_eq!(e["municipio"], "Paranavaí");
    assert_eq!(e["uf"], "PR");
    assert_eq!(
        e["csc_configurado"],
        json!({ "producao": false, "homologacao": false })
    );
    let (status, d) = api.get(&format!("/v1/emitentes/{}", e["id"])).await;
    assert_eq!((status, &d), (StatusCode::OK, &e));
    let (_, lista) = api.get("/v1/emitentes?busca=grill").await;
    assert_eq!(lista["total"], 1);
    let (_, lista) = api.get("/v1/emitentes?busca=padaria").await;
    assert_eq!(lista["total"], 0);
    let (status, _) = api.get("/v1/emitentes/99").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = api.get("/v1/emitentes/abc").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn aponta_todos_os_campos_invalidos_de_uma_vez() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let mut ruim = emitente();
    ruim["documento"] = "06157250000117".into();
    ruim["cep"] = "123".into();
    ruim["razao_social"] = "   ".into();
    ruim["ie"] = "123".into();
    let (status, corpo) = api.post("/v1/emitentes", ruim).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut c = campos(&corpo);
    c.sort_unstable();
    assert_eq!(c, ["cep", "documento", "ie", "razao_social"]);
    for (campo, valor, apontado) in [
        ("municipio", json!("Paranavaí do Norte"), "municipio"),
        ("municipio", json!(" "), "municipio"),
        ("municipio", json!(4118402), "municipio"),
        ("municipio", Value::Null, "municipio"),
        ("municipio", json!("São Paulo"), "municipio"),
        ("uf", json!("SP"), "municipio"),
        ("uf", json!("XX"), "uf"),
        ("municipio_codigo", json!(4118402), "municipio_codigo"),
        ("regime", json!("lucro"), "regime"),
        ("qrcode_versao", json!(1), "qrcode_versao"),
        ("senha", json!("x"), "senha"),
    ] {
        let (status, corpo) = api
            .post("/v1/emitentes", com(emitente(), campo, valor))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{campo}");
        assert_eq!(campos(&corpo), [apontado], "{corpo}");
    }
}

#[tokio::test]
async fn municipio_pelo_nome_com_a_uf_do_cep() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    api.criar(
        "/v1/emitentes",
        com(emitente(), "municipio", json!("  PARANAVAI ")),
    )
    .await;
    let (_, lista) = api.get("/v1/emitentes").await;
    let e = &lista["dados"][0];
    assert_eq!(e["municipio"], "Paranavaí");
    assert_eq!(e["uf"], "PR");
    assert_eq!(e["municipio_codigo"], 4118402);
    let uri = format!("/v1/emitentes/{}", e["id"]);
    // Toledo existe no PR e em MG: o CEP decide.
    let (status, e) = api
        .patch(&uri, json!({ "municipio": "toledo", "cep": "85900-000" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{e}");
    assert_eq!(e["municipio_codigo"], 4127700);
    // Sem o município, ele não muda, mesmo com outro CEP.
    let (status, e) = api.patch(&uri, json!({ "cep": "87701-000" })).await;
    assert_eq!(
        (status, &e["municipio"]),
        (StatusCode::OK, &json!("Toledo"))
    );
    // O município não existe na UF do CEP.
    let (status, e) = api.patch(&uri, json!({ "municipio": "Campinas" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        e["erros"][0]["mensagem"],
        "Campinas não existe em PR (UF do CEP 87701000)"
    );
    // A UF do pedido vale mais que a do CEP.
    let (status, e) = api
        .patch(
            &uri,
            json!({ "municipio": "Campinas", "uf": "sp", "ie": ie(dfe::comum::Uf::SP) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{e}");
    assert_eq!(
        (&e["municipio"], &e["uf"]),
        (&json!("Campinas"), &json!("SP"))
    );
    let (status, e) = api.patch(&uri, json!({ "uf": "PR" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&e), ["municipio"], "a UF sozinha não diz nada");
}

#[tokio::test]
async fn documento_repetido_e_conflito() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    api.emitente().await;
    let (status, corpo) = api.post("/v1/emitentes", emitente()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{corpo}");
}

#[tokio::test]
async fn patch_altera_so_o_enviado_e_null_limpa() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let uri = format!("/v1/emitentes/{id}");
    let (status, e) = api
        .patch(
            &uri,
            json!({ "fantasia": null, "ambiente": "producao", "numero": "200" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{e}");
    assert_eq!(e["fantasia"], Value::Null);
    assert_eq!(e["ambiente"], "producao");
    assert_eq!(e["numero"], "200");
    assert_eq!(e["bairro"], "Centro");
    // Campo obrigatório não pode ser limpo.
    let (status, corpo) = api.patch(&uri, json!({ "bairro": null })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{corpo}");
}

#[tokio::test]
async fn documento_nao_muda_depois_da_primeira_nota() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let uri = format!("/v1/emitentes/{id}");
    let outro = json!({ "documento": "58716523000119" });
    let (status, _) = api.patch(&uri, outro.clone()).await;
    assert_eq!(status, StatusCode::OK);
    sqlx::query(
        "INSERT INTO notas (emitente_id, modelo, ambiente, serie, numero, situacao, data_emissao,
             valor_total, payload, criado_em, atualizado_em)
         VALUES (?, 'nfce', 'homologacao', 1, 1, 'autorizada', 'x', 0, '{}', 'x', 'x')",
    )
    .bind(id)
    .execute(&api.estado.pool)
    .await
    .unwrap();
    let (status, _) = api.patch(&uri, json!({ "documento": CNPJ })).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

// ───────────────────────────── CSC ─────────────────────────────

#[tokio::test]
async fn csc_e_somente_escrita_e_fica_cifrado() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let codigo = "GPB0JBWLUR6HWFTVEAS6RJ69GPCROFPBBB8G";
    let uri = format!("/v1/emitentes/{id}/csc");
    let (status, _) = api
        .put(
            &uri,
            json!({ "ambiente": "homologacao", "id": "000001", "csc": codigo }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, e) = api.get(&format!("/v1/emitentes/{id}")).await;
    assert_eq!(e["csc_configurado"]["homologacao"], true);
    assert_eq!(e["csc_configurado"]["producao"], false);
    assert!(!e.to_string().contains(codigo));
    let blob: Vec<u8> = sqlx::query_scalar("SELECT csc_homologacao FROM emitentes")
        .fetch_one(&api.estado.pool)
        .await
        .unwrap();
    assert!(!blob.windows(8).any(|j| j == &codigo.as_bytes()[..8]));
    // Trocar outro dado do emitente não apaga o CSC.
    api.patch(&format!("/v1/emitentes/{id}"), json!({ "numero": "1" }))
        .await;
    let (_, e) = api.get(&format!("/v1/emitentes/{id}")).await;
    assert_eq!(e["csc_configurado"]["homologacao"], true);
    let (status, corpo) = api
        .put(&uri, json!({ "ambiente": "producao", "id": "", "csc": "" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&corpo), ["id", "csc"]);
}

// ───────────────────────────── certificados ─────────────────────────────

#[tokio::test]
async fn certificado_valido_e_cifrado_e_ativado() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    api.enviar_certificado(id).await;
    let (status, lista) = api.get(&format!("/v1/emitentes/{id}/certificados")).await;
    assert_eq!(status, StatusCode::OK);
    let c = &lista[0];
    assert_eq!(c["documento"], CNPJ);
    assert_eq!(c["ativo"], true);
    assert!(c["valido_ate"].as_str().unwrap().starts_with("2034-06-0"));
    assert!(c.get("conteudo").is_none() && c.get("senha").is_none());
    let (conteudo, senha): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT conteudo, senha FROM certificados")
            .fetch_one(&api.estado.pool)
            .await
            .unwrap();
    assert_ne!(conteudo, pfx());
    assert!(!senha.windows(5).any(|j| j == b"minha"));
    // O mesmo arquivo de novo.
    let (status, _) = api
        .pedir(post_multipart(
            &format!("/v1/emitentes/{id}/certificados"),
            &[
                ("arquivo", Some("c.pfx"), &pfx()),
                ("senha", None, SENHA.as_bytes()),
            ],
        ))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn certificado_com_senha_errada_ou_de_outro_titular_e_recusado() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let ler = |n: &str| std::fs::read(recurso_da_lib(&format!("certificados/{n}"))).unwrap();
    for (arquivo, senha, trecho) in [
        (pfx(), "errada", "senha"),
        (
            ler("sped_novo_cert_cpf_90483926086_minhasenha.pfx"),
            SENHA,
            "não do emitente",
        ),
        (b"nada".to_vec(), SENHA, "PFX"),
    ] {
        let (status, corpo) = api
            .pedir(post_multipart(
                &format!("/v1/emitentes/{id}/certificados"),
                &[
                    ("arquivo", Some("c.pfx"), &arquivo),
                    ("senha", None, senha.as_bytes()),
                ],
            ))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(campos(&corpo), ["arquivo"]);
        let m = corpo["erros"][0]["mensagem"].as_str().unwrap();
        assert!(m.contains(trecho), "{m}");
    }
    let (status, corpo) = api
        .pedir(post_multipart(
            &format!("/v1/emitentes/{id}/certificados"),
            &[("outro", None, b"x")],
        ))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&corpo), ["arquivo", "senha"]);
}

#[tokio::test]
async fn certificado_fora_da_validade_e_recusado() {
    let dir = tempfile::tempdir().unwrap();
    let em_2035 = chrono::DateTime::parse_from_rfc3339("2035-01-01T00:00:00Z").unwrap();
    let api = Api::em(dir.path(), em_2035.to_utc()).await;
    let id = api.emitente().await;
    let (status, corpo) = api
        .pedir(post_multipart(
            &format!("/v1/emitentes/{id}/certificados"),
            &[
                ("arquivo", Some("c.pfx"), &pfx()),
                ("senha", None, SENHA.as_bytes()),
            ],
        ))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let m = corpo["erros"][0]["mensagem"].as_str().unwrap();
    assert!(m.contains("fora da validade"), "{m}");
}

#[tokio::test]
async fn ativar_e_remover_certificados() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    api.enviar_certificado(id).await;
    // Um segundo certificado, inativo (o mesmo arquivo com outra impressão digital).
    let (primeiro, segundo): (i64, i64) = (1, 2);
    sqlx::query(
        "INSERT INTO certificados (emitente_id, conteudo, senha, titular, documento, emissor,
             numero_serie, impressao_digital, valido_de, valido_ate, ativo, criado_em)
         SELECT emitente_id, conteudo, senha, titular, documento, emissor, numero_serie, 'outra',
                valido_de, valido_ate, 0, criado_em FROM certificados",
    )
    .execute(&api.estado.pool)
    .await
    .unwrap();
    let (status, _) = api.delete(&format!("/v1/certificados/{primeiro}")).await;
    assert_eq!(status, StatusCode::CONFLICT, "ativo");
    let (status, _) = api
        .post(&format!("/v1/certificados/{segundo}/ativar"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = api.delete(&format!("/v1/certificados/{primeiro}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = api.delete(&format!("/v1/certificados/{primeiro}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ───────────────────────────── séries ─────────────────────────────

#[tokio::test]
async fn series_por_modelo_e_ambiente() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let uri = format!("/v1/emitentes/{id}/series");
    let (status, s) = api
        .post(&uri, json!({ "modelo": "nfce", "serie": 1 }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{s}");
    assert_eq!(s["ambiente"], "homologacao", "o do emitente");
    assert_eq!(s["proximo_numero"], 1);
    let (status, _) = api
        .post(&uri, json!({ "modelo": "nfce", "serie": 1 }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let producao = json!({ "modelo": "nfce", "serie": 1, "ambiente": "producao" });
    assert_eq!(api.post(&uri, producao).await.0, StatusCode::CREATED);
    for ruim in [
        json!({ "modelo": "nfce", "serie": 1000 }),
        json!({ "modelo": "nfce", "serie": 2, "proximo_numero": 0 }),
        json!({ "modelo": "cte", "serie": 2 }),
    ] {
        assert_eq!(api.post(&uri, ruim).await.0, StatusCode::BAD_REQUEST);
    }
    let (_, lista) = api.get(&uri).await;
    assert_eq!(lista.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn proximo_numero_nunca_volta_para_um_usado() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let serie = api
        .criar(
            &format!("/v1/emitentes/{id}/series"),
            json!({ "modelo": "nfce", "serie": 1 }),
        )
        .await;
    sqlx::raw_sql(
        "INSERT INTO notas (emitente_id, modelo, ambiente, serie, numero, situacao, data_emissao,
             valor_total, payload, criado_em, atualizado_em)
         VALUES (1, 'nfce', 'homologacao', 1, 41, 'autorizada', 'x', 0, '{}', 'x', 'x');
         INSERT INTO inutilizacoes (emitente_id, modelo, ambiente, serie, numero_inicial,
             numero_final, justificativa, situacao, criado_em)
         VALUES (1, 'nfce', 'homologacao', 1, 42, 50, 'justificativa qualquer', 'homologada', 'x');",
    )
    .execute(&api.estado.pool)
    .await
    .unwrap();
    let uri = format!("/v1/series/{serie}");
    for usado in [1, 41, 50] {
        let (status, _) = api.patch(&uri, json!({ "proximo_numero": usado })).await;
        assert_eq!(status, StatusCode::CONFLICT, "{usado}");
    }
    let (status, s) = api
        .patch(&uri, json!({ "proximo_numero": 51, "ativo": false }))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(s["proximo_numero"], 51);
    assert_eq!(s["ativo"], false);
}

// ───────────────────────────── autXML ─────────────────────────────

#[tokio::test]
async fn autorizados_a_baixar_o_xml() {
    let dir = tempfile::tempdir().unwrap();
    let api = Api::nova(dir.path()).await;
    let id = api.emitente().await;
    let uri = format!("/v1/emitentes/{id}/autorizados-xml");
    let (status, lista) = api
        .put(
            &uri,
            json!([{ "documento": "58.716.523/0001-19", "descricao": "Contador" }]),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{lista}");
    assert_eq!(lista[0]["documento"], "58716523000119");
    let (status, corpo) = api.put(&uri, json!([{ "documento": "123" }])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(campos(&corpo), ["[0].documento"]);
    let (_, lista) = api.get(&uri).await;
    assert_eq!(lista.as_array().unwrap().len(), 1, "a lista ruim não grava");
    let (_, lista) = api.put(&uri, json!([])).await;
    assert_eq!(lista, json!([]));
}
