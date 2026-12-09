//! Estado compartilhado pelas rotas e pelos workers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

use crate::config::Config;
use crate::provedor::ProvedorSqlite;

/// Estado da aplicação, compartilhado (`Arc`) entre as requisições.
pub type AppState = Arc<Estado>;

/// Estado da aplicação.
#[derive(Debug)]
pub struct Estado {
    /// Configuração de infraestrutura.
    pub config: Config,
    /// Banco.
    pub pool: SqlitePool,
    /// Dados tabelados pedidos pela Lib, com cache.
    pub provedor: Arc<ProvedorSqlite>,
    /// Momento em que o servidor subiu.
    pub iniciado_em: DateTime<Utc>,
    inicio: Instant,
}

impl Estado {
    /// Cria o estado.
    pub fn new(config: Config, pool: SqlitePool) -> AppState {
        let provedor = Arc::new(ProvedorSqlite::new(pool.clone(), config.cache_mb));
        Arc::new(Self {
            config,
            pool,
            provedor,
            iniciado_em: Utc::now(),
            inicio: Instant::now(),
        })
    }

    /// Recarrega os dados de referência: limpa o cache do Provedor e o pré-aquece em segundo
    /// plano. Chamar depois do commit de uma importação ou atualização.
    pub fn referencia_mudou(&self) {
        self.provedor.limpar_cache();
        self.preaquecer();
    }

    /// Pré-aquece o cache do Provedor em segundo plano.
    pub fn preaquecer(&self) {
        let provedor = self.provedor.clone();
        tokio::spawn(async move { provedor.preaquecer().await });
    }

    /// Tempo desde a subida.
    pub fn uptime(&self) -> Duration {
        self.inicio.elapsed()
    }
}
