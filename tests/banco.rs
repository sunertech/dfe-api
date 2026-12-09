//! F1: migrações, PRAGMAs, restrições, `Escala4` e compressão gzip (`docs/banco.md` §1).

use std::str::FromStr;

use dfe_api::db::compressao::{comprimir, comprimir_xml, descomprimir, descomprimir_xml};
use dfe_api::db::escala::{ErroEscala, Escala4};
use dfe_api::db::{self, ErroBanco, MIGRACOES};
use rust_decimal::Decimal;
use sqlx::SqlitePool;

const TABELAS: [&str; 41] = [
    "ufs",
    "municipios",
    "paises",
    "cfops",
    "ncms",
    "webservices",
    "ibpt",
    "cclass_trib",
    "aliquotas_ibscbs",
    "servicos_nacionais",
    "tabelas_versoes",
    "emitentes",
    "certificados",
    "series",
    "caixas",
    "autorizados_xml",
    "clientes",
    "enderecos",
    "unidades",
    "perfis_tributarios",
    "produtos",
    "formas_pagamento",
    "servicos",
    "vendas",
    "venda_itens",
    "venda_pagamentos",
    "contingencias",
    "notas",
    "nota_itens",
    "notas_historico",
    "eventos_fiscais",
    "inutilizacoes",
    "xmls",
    "configuracoes",
    "idempotencias",
    "tarefas",
    "comunicacoes",
    "sefaz_status",
    "alertas",
    "_sqlx_migrations",
    "sqlite_sequence",
];

async fn banco_migrado() -> (tempfile::TempDir, SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::criar(&dir.path().join("db").join("banco.db"))
        .await
        .unwrap();
    db::migrar(&pool).await.unwrap();
    (dir, pool)
}

async fn pragma(pool: &SqlitePool, nome: &'static str) -> String {
    let sql = sqlx::AssertSqlSafe(format!("PRAGMA {nome}"));
    let valor: sqlx::sqlite::SqliteRow = sqlx::query(sql).fetch_one(pool).await.unwrap();
    use sqlx::{Row, ValueRef};
    let bruto = valor.try_get_raw(0).unwrap();
    if bruto.is_null() {
        return String::new();
    }
    valor
        .try_get::<String, _>(0)
        .or_else(|_| valor.try_get::<i64, _>(0).map(|v| v.to_string()))
        .unwrap()
}

#[tokio::test]
async fn migracoes_criam_todas_as_tabelas_do_banco_md() {
    let (_dir, pool) = banco_migrado().await;
    let mut tabelas: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&pool)
            .await
            .unwrap();
    tabelas.retain(|t| t != "sqlite_sequence");
    let mut esperadas: Vec<String> = TABELAS
        .iter()
        .filter(|t| **t != "sqlite_sequence")
        .map(|t| t.to_string())
        .collect();
    esperadas.sort();
    assert_eq!(tabelas, esperadas);
    assert_eq!(db::versao(&pool).await.unwrap(), Some(6));
    assert_eq!(MIGRACOES.iter().count(), 6);
}

#[tokio::test]
async fn migrar_de_novo_nao_faz_nada() {
    let (_dir, pool) = banco_migrado().await;
    db::migrar(&pool).await.unwrap();
    let aplicadas: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(aplicadas, 6);
}

#[tokio::test]
async fn pragmas_do_plano() {
    let (_dir, pool) = banco_migrado().await;
    assert_eq!(pragma(&pool, "journal_mode").await, "wal");
    assert_eq!(pragma(&pool, "synchronous").await, "2"); // FULL
    assert_eq!(pragma(&pool, "foreign_keys").await, "1");
    assert_eq!(pragma(&pool, "busy_timeout").await, "5000");
    assert_eq!(pragma(&pool, "auto_vacuum").await, "2"); // INCREMENTAL
}

#[tokio::test]
async fn abrir_exige_arquivo_existente_e_criar_exige_que_nao_exista() {
    let dir = tempfile::tempdir().unwrap();
    let caminho = dir.path().join("nao-existe.db");
    assert!(matches!(
        db::abrir(&caminho).await,
        Err(ErroBanco::Inexistente(_))
    ));
    assert!(!caminho.exists(), "abrir não pode criar o arquivo");
    let pool = db::criar(&caminho).await.unwrap();
    pool.close().await;
    assert!(matches!(
        db::criar(&caminho).await,
        Err(ErroBanco::JaExiste(_))
    ));
    assert!(db::abrir(&caminho).await.is_ok());
}

#[tokio::test]
async fn banco_sem_migracoes_nao_tem_versao() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::criar(&dir.path().join("vazio.db")).await.unwrap();
    assert_eq!(db::versao(&pool).await.unwrap(), None);
}

async fn uf_sp(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO ufs (codigo, sigla, nome, fuso_horario, autorizador_nfe, autorizador_nfce, svc)
         VALUES (35, 'SP', 'São Paulo', 'America/Sao_Paulo', 'SP', 'SP', 'SVC-AN')",
    )
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn chaves_estrangeiras_e_checks_valem() {
    let (_dir, pool) = banco_migrado().await;
    uf_sp(&pool).await;
    // Município de UF inexistente.
    let fk = sqlx::query(
        "INSERT INTO municipios (codigo, uf_codigo, nome, nome_busca) VALUES (4106902, 41, 'Curitiba', 'curitiba')",
    )
    .execute(&pool)
    .await;
    assert!(fk.unwrap_err().to_string().contains("FOREIGN KEY"));
    // SVC fora da lista.
    let svc = sqlx::query(
        "INSERT INTO ufs (codigo, sigla, nome, fuso_horario, autorizador_nfe, autorizador_nfce, svc)
         VALUES (41, 'PR', 'Paraná', 'America/Sao_Paulo', 'PR', 'PR', 'SVC-XX')",
    )
    .execute(&pool)
    .await;
    assert!(svc.unwrap_err().to_string().contains("CHECK"));
    // NCM precisa de 8 posições.
    let ncm = sqlx::query(
        "INSERT INTO ncms (codigo, descricao, descricao_completa, descricao_busca, vigencia_inicio)
         VALUES ('0101210', 'x', 'x', 'x', '2022-04-01')",
    )
    .execute(&pool)
    .await;
    assert!(ncm.unwrap_err().to_string().contains("CHECK"));
    // JSON inválido.
    let json = sqlx::query(
        "INSERT INTO cclass_trib (cst, codigo, descricao, descricao_completa, tipo_aliquota, indicadores, documentos, vigencia_inicio)
         VALUES ('000', '000001', 'x', 'x', 'padrao', '{nao e json', '[]', '2026-01-01')",
    )
    .execute(&pool)
    .await;
    assert!(json.unwrap_err().to_string().contains("CHECK"));
    // Tipo de alíquota fora da lista.
    let tipo = sqlx::query(
        "INSERT INTO cclass_trib (cst, codigo, descricao, descricao_completa, tipo_aliquota, indicadores, documentos, vigencia_inicio)
         VALUES ('000', '000001', 'x', 'x', 'Padrão', '{}', '[]', '2026-01-01')",
    )
    .execute(&pool)
    .await;
    assert!(tipo.unwrap_err().to_string().contains("CHECK"));
    // Serviço de webservice fora do enum da Lib.
    let servico = sqlx::query(
        "INSERT INTO webservices (orgao, modelo, ambiente, servico, versao, url)
         VALUES ('SP', 'nfce', 'producao', 'url_qrcode', '4.00', 'https://x')",
    )
    .execute(&pool)
    .await;
    assert!(servico.unwrap_err().to_string().contains("CHECK"));
}

#[tokio::test]
async fn escala4_ida_e_volta_no_banco() {
    let (_dir, pool) = banco_migrado().await;
    let cbs: Escala4 = "0.9".parse().unwrap();
    sqlx::query(
        "INSERT INTO aliquotas_ibscbs (tributo, aliquota, vigencia_inicio) VALUES ('cbs', ?, '2026-01-01')",
    )
    .bind(cbs)
    .execute(&pool)
    .await
    .unwrap();
    let bruto: i64 = sqlx::query_scalar("SELECT aliquota FROM aliquotas_ibscbs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(bruto, 9000);
    let lido: Escala4 = sqlx::query_scalar("SELECT aliquota FROM aliquotas_ibscbs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(lido, cbs);
}

#[test]
fn escala4_conversoes() {
    let d = |s: &str| Decimal::from_str(s).unwrap();
    assert_eq!(Escala4::de_decimal(d("12.50")).unwrap().bruto(), 125_000);
    assert_eq!(Escala4::de_decimal(d("0.9")).unwrap().bruto(), 9_000);
    assert_eq!(Escala4::de_decimal(d("-1.2345")).unwrap().bruto(), -12_345);
    // Zeros à direita não contam como casas.
    assert_eq!(Escala4::de_decimal(d("1.230000")).unwrap().bruto(), 12_300);
    assert!(matches!(
        Escala4::de_decimal(d("0.00001")),
        Err(ErroEscala::CasasDemais(_))
    ));
    assert!(matches!(
        Escala4::de_decimal(d("922337203685478")),
        Err(ErroEscala::ForaDoLimite(_))
    ));
    assert!(matches!(
        "12,50".parse::<Escala4>(),
        Err(ErroEscala::Invalido(_))
    ));
    let v: Escala4 = "18.00".parse().unwrap();
    assert_eq!(v.to_string(), "18");
    assert_eq!(Escala4::de_bruto(125_000).to_string(), "12.5");
    assert_eq!(Decimal::from(v), d("18.0000"));
    // JSON como string.
    assert_eq!(serde_json::to_string(&v).unwrap(), "\"18\"");
    let lido: Escala4 = serde_json::from_str("\"0.1\"").unwrap();
    assert_eq!(lido.bruto(), 1_000);
}

#[test]
fn gzip_ida_e_volta() {
    let xml =
        "<NFe xmlns=\"http://www.portalfiscal.inf.br/nfe\"><infNFe>Ação</infNFe></NFe>".repeat(50);
    let blob = comprimir_xml(&xml).unwrap();
    assert!(blob.len() < xml.len() / 5);
    assert_eq!(&blob[..2], &[0x1f, 0x8b], "cabeçalho gzip");
    assert_eq!(descomprimir_xml(&blob, xml.len()).unwrap(), xml);
}

#[test]
fn gzip_recusa_tamanho_errado_e_blob_corrompido() {
    let dados = b"0123456789".repeat(100);
    let blob = comprimir(&dados).unwrap();
    // Maior que o gravado: para em tamanho + 1 bytes e acusa.
    assert!(descomprimir(&blob, 10).is_err());
    // Menor que o gravado.
    assert!(descomprimir(&blob, dados.len() + 1).is_err());
    // CRC errado (último bloco do gzip: CRC32 + tamanho).
    let mut corrompido = blob.clone();
    let n = corrompido.len();
    corrompido[n - 8] ^= 0xff;
    assert!(descomprimir(&corrompido, dados.len()).is_err());
    // Lixo.
    assert!(descomprimir(b"nao e gzip", 10).is_err());
}
