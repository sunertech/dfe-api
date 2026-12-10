//! F1: banco inicial (plano §7.10): geração, cópia na primeira execução e pacote de atualização.

use std::path::{Path, PathBuf};

use dfe_api::db::inicial::{self, CHAVE_BANCO_INICIAL, ErroInicial};
use dfe_api::db::{self, MIGRACOES};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recursos/dados")
}

/// Copia os fixtures para `destino` (para alterar sem mexer nos originais).
fn copiar_fixtures(destino: &Path) {
    fn copiar(de: &Path, para: &Path) {
        std::fs::create_dir_all(para).unwrap();
        for e in std::fs::read_dir(de).unwrap() {
            let e = e.unwrap();
            if e.path().is_dir() {
                copiar(&e.path(), &para.join(e.file_name()));
            } else {
                std::fs::copy(e.path(), para.join(e.file_name())).unwrap();
            }
        }
    }
    copiar(&fixtures(), destino);
}

/// Troca a versão de uma tabela no manifesto copiado.
fn trocar_versao(dados: &Path, tabela: &str, versao: &str) {
    let caminho = dados.join("tabelas.csv");
    let texto = std::fs::read_to_string(&caminho).unwrap();
    let novo: Vec<String> = texto
        .lines()
        .map(|l| {
            let mut c: Vec<&str> = l.split(',').collect();
            if c[0] == tabela {
                c[2] = versao;
            }
            c.join(",")
        })
        .collect();
    std::fs::write(&caminho, novo.join("\n") + "\n").unwrap();
}

async fn somente_leitura(caminho: &Path) -> SqlitePool {
    db::conectar(
        SqliteConnectOptions::new()
            .filename(caminho)
            .read_only(true),
    )
    .await
    .unwrap()
}

async fn contar(pool: &SqlitePool, tabela: &'static str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM {tabela}"
    )))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn versao_de(pool: &SqlitePool, tabela: &str) -> Option<String> {
    sqlx::query_scalar("SELECT versao FROM tabelas_versoes WHERE tabela = ?")
        .bind(tabela)
        .fetch_optional(pool)
        .await
        .unwrap()
}

async fn preparar_fixtures(dir: &Path) -> PathBuf {
    let saida = dir.join("banco-inicial.db");
    inicial::preparar(&fixtures(), &saida, false).await.unwrap();
    saida
}

#[tokio::test]
async fn preparar_gera_arquivo_unico_com_todas_as_tabelas() {
    let dir = tempfile::tempdir().unwrap();
    let saida = dir.path().join("saida").join("banco-inicial.db");
    let preparo = inicial::preparar(&fixtures(), &saida, false).await.unwrap();
    assert_eq!(preparo.tabelas.len(), 10);
    assert_eq!(preparo.migracao, 6);
    assert_eq!(preparo.bytes, std::fs::metadata(&saida).unwrap().len());

    // Um arquivo só: sem -wal, -shm nem temporário.
    let nomes: Vec<String> = std::fs::read_dir(saida.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into())
        .collect();
    assert_eq!(nomes, ["banco-inicial.db"]);

    let pool = somente_leitura(&saida).await;
    let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(journal, "delete");
    let auto_vacuum: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(auto_vacuum, 2);
    assert_eq!(contar(&pool, "tabelas_versoes").await, 10);
    assert_eq!(versao_de(&pool, "ufs").await.as_deref(), Some("teste-1"));
    assert_eq!(versao_de(&pool, "ibpt").await.as_deref(), Some("26.2.D"));
    assert_eq!(
        versao_de(&pool, "ncms").await.as_deref(),
        Some("Resolução Gecex nº 926/2026")
    );
    let fonte: Option<String> =
        sqlx::query_scalar("SELECT fonte FROM tabelas_versoes WHERE tabela = 'ibpt'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(fonte.as_deref(), Some("IBPT/empresometro.com.br"));
    let info: String = sqlx::query_scalar("SELECT valor FROM configuracoes WHERE chave = ?")
        .bind(CHAVE_BANCO_INICIAL)
        .fetch_one(&pool)
        .await
        .unwrap();
    let info: serde_json::Value = serde_json::from_str(&info).unwrap();
    assert_eq!(info["versao_api"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["migracao"], 6);
    // Só referência: nenhum emitente, venda ou nota.
    assert_eq!(contar(&pool, "emitentes").await, 0);
    assert_eq!(contar(&pool, "notas").await, 0);
}

#[tokio::test]
async fn preparar_nao_sobrescreve_sem_pedir() {
    let dir = tempfile::tempdir().unwrap();
    let saida = preparar_fixtures(dir.path()).await;
    let erro = inicial::preparar(&fixtures(), &saida, false)
        .await
        .unwrap_err();
    assert!(matches!(erro, ErroInicial::JaExiste(_)), "{erro:?}");
    inicial::preparar(&fixtures(), &saida, true).await.unwrap();
}

#[tokio::test]
async fn preparar_com_erro_nao_deixa_arquivo() {
    let dir = tempfile::tempdir().unwrap();
    let dados = dir.path().join("dados");
    copiar_fixtures(&dados);
    std::fs::write(
        dados.join("ufs.csv"),
        "codigo,sigla,nome,fuso_horario,autorizador_nfe,autorizador_nfce,svc\n35,SP,São Paulo,America/Sao_Paulo,SP,SP,SVC-XX\n",
    )
    .unwrap();
    let saida = dir.path().join("banco-inicial.db");
    let erro = inicial::preparar(&dados, &saida, false).await.unwrap_err();
    assert!(
        matches!(erro, ErroInicial::Importacao { tabela: "ufs", .. }),
        "{erro:?}"
    );
    assert!(!saida.exists());
    assert!(!dir.path().join("banco-inicial.db.preparando").exists());

    std::fs::write(
        dados.join("tabelas.csv"),
        "tabela,arquivo\nprodutos,x.csv\n",
    )
    .unwrap();
    let erro = inicial::preparar(&dados, &saida, false).await.unwrap_err();
    assert!(matches!(erro, ErroInicial::Manifesto(_)), "{erro:?}");
}

#[tokio::test]
async fn primeira_execucao_copia_o_banco_inicial() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let antes = std::fs::read(&modelo).unwrap();
    let banco = dir.path().join("storage").join("db").join("banco.db");

    let pool = inicial::garantir(&banco, &modelo).await.unwrap();
    assert!(banco.is_file());
    assert_eq!(contar(&pool, "ufs").await, 4);
    assert_eq!(contar(&pool, "municipios").await, 7);
    assert_eq!(db::versao(&pool).await.unwrap(), Some(6));
    let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(journal, "wal");
    pool.close().await;
    // O banco inicial não muda e o temporário da cópia não fica para trás.
    assert_eq!(std::fs::read(&modelo).unwrap(), antes);
    assert!(!dir.path().join("storage/db/banco.db.copiando").exists());
}

#[tokio::test]
async fn banco_existente_nunca_e_sobrescrito() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let banco = dir.path().join("banco.db");
    let pool = inicial::garantir(&banco, &modelo).await.unwrap();
    sqlx::query("DELETE FROM municipios WHERE codigo = 1200401")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let pool = inicial::garantir(&banco, &modelo).await.unwrap();
    assert_eq!(contar(&pool, "municipios").await, 6);
}

#[tokio::test]
async fn sem_banco_e_sem_banco_inicial_nao_sobe() {
    let dir = tempfile::tempdir().unwrap();
    let erro = inicial::garantir(&dir.path().join("banco.db"), &dir.path().join("inicial.db"))
        .await
        .unwrap_err();
    assert!(matches!(erro, ErroInicial::SemBanco { .. }), "{erro:?}");
    assert!(erro.to_string().contains("preparar-banco"));
}

#[tokio::test]
async fn banco_inicial_mais_novo_ou_diferente_e_recusado() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let pool = db::abrir(&modelo).await.unwrap();
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (999, 'do futuro', 1, x'00', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let banco = dir.path().join("banco.db");
    let erro = inicial::garantir(&banco, &modelo).await.unwrap_err();
    assert!(matches!(erro, ErroInicial::Incompativel(_)), "{erro:?}");
    assert!(erro.to_string().contains("999"));
    assert!(!banco.exists());

    let pool = db::abrir(&modelo).await.unwrap();
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 999")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE _sqlx_migrations SET checksum = x'0102' WHERE version = 3")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let erro = inicial::garantir(&banco, &modelo).await.unwrap_err();
    let erro = erro.to_string();
    assert!(
        erro.contains("outra versão da migração 3 (cadastros)"),
        "{erro}"
    );
    assert!(erro.contains("preparar-banco"), "{erro}");
}

#[tokio::test]
async fn banco_de_outra_versao_nao_sobe_e_fica_como_estava() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let banco = dir.path().join("banco.db");
    // Sem banco, confere o banco inicial; sem nenhum dos dois, recusa.
    inicial::conferir(&banco, &modelo).await.unwrap();
    assert!(!banco.exists());
    let erro = inicial::conferir(&banco, &dir.path().join("outro.db")).await;
    assert!(
        matches!(erro, Err(ErroInicial::SemBanco { .. })),
        "{erro:?}"
    );

    inicial::garantir(&banco, &modelo)
        .await
        .unwrap()
        .close()
        .await;
    inicial::conferir(&banco, &modelo).await.unwrap();
    for (mudanca, esperado) in [
        (
            "UPDATE _sqlx_migrations SET checksum = x'01' WHERE version = 1",
            "outra versão da migração 1 (referencia)",
        ),
        (
            "UPDATE _sqlx_migrations SET version = 999 WHERE version = 1",
            "versão mais nova do dfe-api",
        ),
    ] {
        let pool = db::abrir(&banco).await.unwrap();
        sqlx::query(mudanca).execute(&pool).await.unwrap();
        pool.close().await;
        let antes = std::fs::read(&banco).unwrap();
        for erro in [
            inicial::conferir(&banco, &modelo).await.unwrap_err(),
            inicial::garantir(&banco, &modelo).await.unwrap_err(),
        ] {
            assert!(matches!(erro, ErroInicial::Incompativel(_)), "{erro:?}");
            let erro = erro.to_string();
            assert!(erro.contains(esperado), "{erro}");
            assert!(
                erro.contains("banco.db") && erro.contains("renomeie"),
                "{erro}"
            );
        }
        // Abrir o banco só atualiza os contadores do cabeçalho (100 bytes).
        let depois = std::fs::read(&banco).unwrap();
        assert!(depois[100..] == antes[100..], "o banco mudou");
    }
}

#[tokio::test]
async fn comando_conferir_banco() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let conferir = |arquivo: &Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_dfe-api"))
            .arg("conferir-banco")
            .arg(arquivo)
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(conferir(&modelo), Some(0));
    assert_eq!(conferir(&dir.path().join("ausente.db")), Some(1));
    let danificado = dir.path().join("danificado.db");
    std::fs::write(&danificado, "isto não é um banco").unwrap();
    assert_eq!(conferir(&danificado), Some(1));
    let pool = db::abrir(&modelo).await.unwrap();
    sqlx::query("UPDATE _sqlx_migrations SET checksum = x'01' WHERE version = 1")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert_eq!(conferir(&modelo), Some(2));
}

#[tokio::test]
async fn migracoes_mais_novas_sao_aplicadas_por_cima_da_copia() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = dir.path().join("antigo.db");
    let pool = db::criar(&modelo).await.unwrap();
    MIGRACOES.run_to(5, &pool).await.unwrap();
    pool.close().await;

    let pool = inicial::garantir(&dir.path().join("banco.db"), &modelo)
        .await
        .unwrap();
    assert_eq!(db::versao(&pool).await.unwrap(), Some(6));
    assert_eq!(contar(&pool, "alertas").await, 0); // tabela da migração 6
}

async fn emitente_em_sao_paulo(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO emitentes (documento, razao_social, ie, regime, logradouro, numero, bairro,
                                municipio_codigo, cep, criado_em, atualizado_em)
         VALUES ('12345678000195', 'Restaurante', '123', 'simples', 'Rua A', '1', 'Centro',
                 3550308, '01000000', '2026-12-09T00:00:00Z', '2026-12-09T00:00:00Z')",
    )
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn pacote_troca_so_as_tabelas_com_versao_diferente() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let pool = inicial::garantir(&dir.path().join("banco.db"), &modelo)
        .await
        .unwrap();
    emitente_em_sao_paulo(&pool).await;
    let ibpt_antes: String =
        sqlx::query_scalar("SELECT importado_em FROM tabelas_versoes WHERE tabela = 'ibpt'")
            .fetch_one(&pool)
            .await
            .unwrap();

    // Pacote com UFs e municípios novos (versão teste-2); o resto igual.
    let dados = dir.path().join("dados2");
    copiar_fixtures(&dados);
    let ufs = std::fs::read_to_string(dados.join("ufs.csv")).unwrap();
    std::fs::write(
        dados.join("ufs.csv"),
        ufs + "31,MG,Minas Gerais,America/Sao_Paulo,MG,MG,SVC-AN\n",
    )
    .unwrap();
    let municipios = std::fs::read_to_string(dados.join("municipios.csv")).unwrap();
    std::fs::write(
        dados.join("municipios.csv"),
        municipios + "3106200,31,Belo Horizonte\n",
    )
    .unwrap();
    trocar_versao(&dados, "ufs", "teste-2");
    trocar_versao(&dados, "municipios", "teste-2");
    let pacote = dir.path().join("pacote.db");
    inicial::preparar(&dados, &pacote, false).await.unwrap();

    let atualizadas = inicial::atualizar_referencia(&pool, &pacote).await.unwrap();
    let nomes: Vec<&str> = atualizadas.iter().map(|a| a.tabela).collect();
    assert_eq!(nomes, ["ufs", "municipios"]);
    assert_eq!(atualizadas[0].versao_anterior.as_deref(), Some("teste-1"));
    assert_eq!(atualizadas[0].versao, "teste-2");
    assert_eq!(atualizadas[1].registros, 8);
    assert_eq!(contar(&pool, "ufs").await, 5);
    assert_eq!(
        versao_de(&pool, "municipios").await.as_deref(),
        Some("teste-2")
    );
    // IBPT tinha a mesma versão: não foi tocado.
    let ibpt_depois: String =
        sqlx::query_scalar("SELECT importado_em FROM tabelas_versoes WHERE tabela = 'ibpt'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ibpt_antes, ibpt_depois);

    // De novo: nada a fazer.
    assert!(
        inicial::atualizar_referencia(&pool, &pacote)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn pacote_que_remove_codigo_em_uso_nao_altera_nada() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let pool = inicial::garantir(&dir.path().join("banco.db"), &modelo)
        .await
        .unwrap();
    emitente_em_sao_paulo(&pool).await;

    let dados = dir.path().join("dados2");
    copiar_fixtures(&dados);
    std::fs::write(
        dados.join("municipios.csv"),
        "codigo,uf_codigo,nome\n3554003,35,Tatuí\n",
    )
    .unwrap();
    trocar_versao(&dados, "municipios", "teste-2");
    trocar_versao(&dados, "paises", "teste-2");
    let pacote = dir.path().join("pacote.db");
    inicial::preparar(&dados, &pacote, false).await.unwrap();

    let erro = inicial::atualizar_referencia(&pool, &pacote)
        .await
        .unwrap_err();
    assert!(matches!(erro, ErroInicial::EmUso(_)), "{erro:?}");
    assert_eq!(contar(&pool, "municipios").await, 7);
    assert_eq!(
        versao_de(&pool, "municipios").await.as_deref(),
        Some("teste-1")
    );
    assert_eq!(versao_de(&pool, "paises").await.as_deref(), Some("teste-1"));
    // O pacote foi desanexado e o pool segue utilizável.
    let anexados: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_database_list")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(!anexados.contains(&"pacote".to_string()), "{anexados:?}");
    sqlx::query("INSERT INTO unidades (sigla) VALUES ('KG')")
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn pacote_de_outra_versao_do_binario_e_recusado() {
    let dir = tempfile::tempdir().unwrap();
    let modelo = preparar_fixtures(dir.path()).await;
    let pool = inicial::garantir(&dir.path().join("banco.db"), &modelo)
        .await
        .unwrap();
    let pacote = dir.path().join("pacote.db");
    std::fs::copy(&modelo, &pacote).unwrap();
    let p = db::abrir(&pacote).await.unwrap();
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (7, 'futura', 1, x'00', 0)",
    )
    .execute(&p)
    .await
    .unwrap();
    p.close().await;
    let erro = inicial::atualizar_referencia(&pool, &pacote)
        .await
        .unwrap_err();
    assert!(matches!(erro, ErroInicial::Incompativel(_)), "{erro:?}");

    std::fs::write(&pacote, b"isto nao e sqlite").unwrap();
    assert!(inicial::atualizar_referencia(&pool, &pacote).await.is_err());
}
