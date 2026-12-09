//! Estado compartilhado pelas rotas e pelos workers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::config::Config;

/// Estado da aplicação, compartilhado (`Arc`) entre as requisições.
pub type AppState = Arc<Estado>;

/// Estado da aplicação.
#[derive(Debug)]
pub struct Estado {
    /// Configuração de infraestrutura.
    pub config: Config,
    /// Momento em que o servidor subiu.
    pub iniciado_em: DateTime<Utc>,
    inicio: Instant,
}

impl Estado {
    /// Cria o estado.
    pub fn new(config: Config) -> AppState {
        Arc::new(Self {
            config,
            iniciado_em: Utc::now(),
            inicio: Instant::now(),
        })
    }

    /// Tempo desde a subida.
    pub fn uptime(&self) -> Duration {
        self.inicio.elapsed()
    }
}
