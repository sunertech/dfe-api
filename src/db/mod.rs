//! Banco SQLite (plano §3, `docs/banco.md` §1): abertura com os PRAGMAs do plano e migrações
//! embutidas no binário.

pub mod compressao;
pub mod escala;
pub mod inicial;
pub mod referencia;
pub mod repositorio;
pub mod tipos;

use std::path::Path;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{
    SqliteAutoVacuum, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous,
};

/// Migrações de `migrations/`, embutidas no binário.
pub static MIGRACOES: Migrator = sqlx::migrate!();

/// Espera máxima por um lock de escrita (`busy_timeout`).
pub const ESPERA_LOCK: Duration = Duration::from_secs(5);

/// Conexões do pool (o WAL permite leituras em paralelo; as escritas são serializadas).
pub const CONEXOES: u32 = 8;

/// Erro ao abrir ou migrar o banco.
#[derive(Debug, thiserror::Error)]
pub enum ErroBanco {
    /// O arquivo não existe.
    #[error("banco não encontrado: {0}")]
    Inexistente(String),
    /// O arquivo já existe (ao criar um novo).
    #[error("o arquivo já existe: {0}")]
    JaExiste(String),
    /// Erro do SQLite.
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    /// Erro nas migrações.
    #[error(transparent)]
    Migracao(#[from] sqlx::migrate::MigrateError),
    /// Erro de E/S.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Opções de conexão com os PRAGMAs do plano: WAL, `synchronous=FULL` (A10), chaves
/// estrangeiras, `busy_timeout` e `auto_vacuum=INCREMENTAL` (só tem efeito em banco novo).
pub fn opcoes(caminho: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(caminho)
        .auto_vacuum(SqliteAutoVacuum::Incremental)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .foreign_keys(true)
        .busy_timeout(ESPERA_LOCK)
}

/// Abre um banco existente.
pub async fn abrir(caminho: &Path) -> Result<SqlitePool, ErroBanco> {
    if !caminho.is_file() {
        return Err(ErroBanco::Inexistente(caminho.display().to_string()));
    }
    conectar(opcoes(caminho)).await
}

/// Cria um banco vazio (sem tabelas) em `caminho`, que não pode existir.
pub async fn criar(caminho: &Path) -> Result<SqlitePool, ErroBanco> {
    if caminho.exists() {
        return Err(ErroBanco::JaExiste(caminho.display().to_string()));
    }
    if let Some(pasta) = caminho.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(pasta)?;
    }
    conectar(opcoes(caminho).create_if_missing(true)).await
}

/// Abre um pool com as opções dadas.
pub async fn conectar(opcoes: SqliteConnectOptions) -> Result<SqlitePool, ErroBanco> {
    Ok(SqlitePoolOptions::new()
        .max_connections(CONEXOES)
        .connect_with(opcoes)
        .await?)
}

/// Aplica as migrações pendentes.
pub async fn migrar(pool: &SqlitePool) -> Result<(), ErroBanco> {
    MIGRACOES.run(pool).await?;
    Ok(())
}

/// Última migração aplicada (`None` em banco sem migrações).
pub async fn versao(pool: &SqlitePool) -> Result<Option<i64>, ErroBanco> {
    let existe: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await?;
    if existe.is_none() {
        return Ok(None);
    }
    Ok(
        sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(pool)
            .await?,
    )
}

/// Data e hora atual em UTC no formato do banco (`2026-12-09T13:15:00Z`).
pub fn agora() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
