//! F1: rotas das tabelas de referência (`docs/endpoints.md` §7) e banco em `/v1/sistema`.

mod comum;

use std::path::{Path, PathBuf};

use axum::Router;
use axum::http::StatusCode;
use comum::*;
use dfe_api::db::inicial;
use dfe_api::estado::Estado;
use dfe_api::rotas;
use serde_json::Value;

fn recurso(nome: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/recursos/dados")
            .join(nome),
    )
    .unwrap()
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recursos/dados")
}

/// App sobre um banco copiado do banco inicial dos fixtures.
async fn app_com_banco_inicial(dir: &Path) -> Router {
    let modelo = dir.join("banco-inicial.db");
    inicial::preparar(&fixtures(), &modelo, false)
        .await
        .unwrap();
    let config = config(dir, &[("DFE_BANCO_INICIAL", "banco-inicial.db")]);
    let pool = inicial::garantir(&config.banco, &config.banco_inicial)
        .await
        .unwrap();
    rotas::router(Estado::new(config, pool))
}

fn tabela<'a>(lista: &'a Value, nome: &str) -> &'a Value {
    lista
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["tabela"] == nome)
        .unwrap()
}

#[tokio::test]
async fn tabelas_lista_todas_mesmo_sem_importacao() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let r = chamar(&app, get("/v1/tabelas")).await;
    assert_eq!(r.status(), StatusCode::OK);
    let lista = json(r).await;
    assert_eq!(lista.as_array().unwrap().len(), 10);
    let ncms = tabela(&lista, "ncms");
    assert_eq!(ncms["versao"], Value::Null);
    assert_eq!(ncms["registros"], 0);
}

#[tokio::test]
async fn banco_da_primeira_execucao_lista_as_versoes_do_banco_inicial() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_com_banco_inicial(dir.path()).await;
    let lista = json(chamar(&app, get("/v1/tabelas")).await).await;
    assert_eq!(tabela(&lista, "ibpt")["versao"], "26.2.D");
    assert_eq!(tabela(&lista, "ufs")["registros"], 4);
    assert_eq!(tabela(&lista, "ufs")["fonte"], "fixture de teste");

    let sistema = json(chamar(&app, get("/v1/sistema")).await).await;
    assert_eq!(sistema["banco"]["versao_migracao"], 6);
    assert_eq!(
        sistema["banco"]["banco_inicial"]["versao_api"],
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::test]
async fn sistema_sem_banco_inicial() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let sistema = json(chamar(&app, get("/v1/sistema")).await).await;
    assert_eq!(sistema["banco"]["versao_migracao"], 6);
    assert_eq!(sistema["banco"]["banco_inicial"], Value::Null);
}

#[tokio::test]
async fn importar_por_multipart() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let ufs = recurso("ufs.csv");
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/ufs/importar",
            &[
                ("arquivo", Some("ufs.csv"), &ufs),
                ("versao", None, b"2026-12-09"),
                ("fonte", None, b"IBGE"),
            ],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let resumo = json(r).await;
    assert_eq!(resumo["tabela"], "ufs");
    assert_eq!(resumo["versao"], "2026-12-09");
    assert_eq!(resumo["registros"], 4);

    let lista = json(chamar(&app, get("/v1/tabelas")).await).await;
    assert_eq!(tabela(&lista, "ufs")["fonte"], "IBGE");
}

#[tokio::test]
async fn importar_ibpt_com_varios_arquivos() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let sp = recurso("ibpt/TabelaIBPTaxSP26.2.D.csv");
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/ibpt/importar",
            &[
                ("arquivo", Some("TabelaIBPTaxSP26.2.D.csv"), &sp),
                ("arquivo", Some("TabelaIBPTaxPR26.2.D.csv"), &sp),
            ],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let resumo = json(r).await;
    assert_eq!(resumo["importados"], 14);
    assert_eq!(resumo["versao"], "26.2.D");
}

#[tokio::test]
async fn arquivo_maior_que_o_limite_geral_passa_na_importacao() {
    // ncm.json real tem ~3 MB; o limite geral (DFE_LIMITE_CORPO_KB) é 1 MB.
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let ncm = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("dados/ncm.json")).unwrap();
    assert!(ncm.len() > 1024 * 1024);
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/ncms/importar",
            &[("arquivo", Some("ncm.json"), &ncm)],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await["registros"], 10516);
}

#[tokio::test]
async fn conteudo_invalido_da_400_com_as_linhas() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let ruim = b"codigo,descricao\n9999,x\n5102,\n";
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/cfops/importar",
            &[("arquivo", Some("cfops.csv"), ruim)],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(tipo(&r), "application/problem+json");
    let corpo = json(r).await;
    let erros = corpo["erros"].as_array().unwrap();
    assert_eq!(erros.len(), 2);
    assert_eq!(erros[0]["campo"], "cfops.csv:2");
    assert_eq!(erros[1]["campo"], "cfops.csv:3");

    let vazio = chamar(&app, post_multipart("/v1/tabelas/cfops/importar", &[])).await;
    assert_eq!(vazio.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn tabela_desconhecida_da_404_e_sem_token_da_401() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/produtos/importar",
            &[("arquivo", Some("x.csv"), b"a")],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let mut sem_token = post_multipart("/v1/tabelas/ufs/importar", &[]);
    sem_token
        .headers_mut()
        .remove(axum::http::header::AUTHORIZATION);
    assert_eq!(
        chamar(&app, sem_token).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn importar_que_removeria_codigo_em_uso_da_409() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_com_banco_inicial(dir.path()).await;
    // Emitente em São Paulo, direto no banco.
    let pool = dfe_api::db::abrir(&dir.path().join("storage/db/banco.db"))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO emitentes (documento, razao_social, ie, regime, logradouro, numero, bairro,
                                municipio_codigo, cep, criado_em, atualizado_em)
         VALUES ('12345678000195', 'Restaurante', '123', 'simples', 'Rua A', '1', 'Centro',
                 3550308, '01000000', '2026-12-09T00:00:00Z', '2026-12-09T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/municipios/importar",
            &[(
                "arquivo",
                Some("m.csv"),
                b"codigo,uf_codigo,nome\n3554003,35,Tatui\n",
            )],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn atualizar_por_pacote() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), &[]).await;
    let pacote_caminho = dir.path().join("pacote.db");
    inicial::preparar(&fixtures(), &pacote_caminho, false)
        .await
        .unwrap();
    let pacote = std::fs::read(&pacote_caminho).unwrap();

    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/atualizar",
            &[("arquivo", Some("pacote.db"), &pacote)],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let atualizadas = json(r).await;
    assert_eq!(atualizadas.as_array().unwrap().len(), 10);
    assert_eq!(atualizadas[0]["tabela"], "ufs");
    assert_eq!(atualizadas[0]["versao_anterior"], Value::Null);
    // O temporário do upload foi apagado.
    let tmp = dir.path().join("storage/tmp");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);

    // Mesmo pacote de novo: nada a fazer.
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/atualizar",
            &[("arquivo", Some("pacote.db"), &pacote)],
        ),
    )
    .await;
    assert_eq!(json(r).await, serde_json::json!([]));

    // Lixo no lugar do pacote.
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/atualizar",
            &[("arquivo", Some("x.db"), b"nao e sqlite")],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(r).await["erros"][0]["campo"], "arquivo");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

#[tokio::test]
async fn importar_limpa_o_cache_do_provedor() {
    let dir = tempfile::tempdir().unwrap();
    let pool = banco_vazio(dir.path()).await;
    let estado = Estado::new(config(dir.path(), &[]), pool);
    let app = rotas::router(estado.clone());
    use dfe::comum::Uf;
    use dfe::provedor::Localidades;
    assert!(estado.provedor.uf(Uf::SP).await.is_err(), "tabela vazia");
    let r = chamar(&app, get("/v1/sistema")).await;
    let cache = &json(r).await["cache"];
    assert_eq!(cache["entradas"], 1, "a ausência também fica no cache");
    assert_eq!(cache["limite_bytes"], 16 * 1024 * 1024);
    let ufs = recurso("ufs.csv");
    let r = chamar(
        &app,
        post_multipart(
            "/v1/tabelas/ufs/importar",
            &[("arquivo", Some("ufs.csv"), &ufs)],
        ),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(estado.provedor.uf(Uf::SP).await.unwrap().codigo, 35);
}
