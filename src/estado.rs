//! Estado compartilhado pelas rotas e pelos workers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

use crate::config::Config;

/// Estado da aplicação, compartilhado (`Arc`) entre as requisições.
pub type AppState = Arc<Estado>;

/// Estado da aplicação.
#[derive(Debug)]
pub struct Estado {
    /// Configuração de infraestrutura.
    pub config: Config,
    /// Banco.
    pub pool: SqlitePool,
    /// Momento em que o servidor subiu.
    pub iniciado_em: DateTime<Utc>,
    inicio: Instant,
}

impl Estado {
    /// Cria o estado.
    pub fn new(config: Config, pool: SqlitePool) -> AppState {
        Arc::new(Self {
            config,
            pool,
            iniciado_em: Utc::now(),
            inicio: Instant::now(),
        })
    }

    /// Tempo desde a subida.
    pub fn uptime(&self) -> Duration {
        self.inicio.elapsed()
    }
}
