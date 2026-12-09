//! Estado compartilhado pelas rotas e pelos workers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

use crate::config::Config;
use crate::provedor::ProvedorSqlite;
use crate::seguranca::cripto::Cofre;

/// Relógio (trocado nos testes).
pub type Relogio = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// Estado da aplicação, compartilhado (`Arc`) entre as requisições.
pub type AppState = Arc<Estado>;

/// Estado da aplicação.
pub struct Estado {
    /// Configuração de infraestrutura.
    pub config: Config,
    /// Banco.
    pub pool: SqlitePool,
    /// Dados tabelados pedidos pela Lib, com cache.
    pub provedor: Arc<ProvedorSqlite>,
    /// Cifra dos segredos em repouso.
    pub cofre: Cofre,
    relogio: Relogio,
    /// Momento em que o servidor subiu.
    pub iniciado_em: DateTime<Utc>,
    inicio: Instant,
}

impl std::fmt::Debug for Estado {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Estado")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// O que os testes trocam.
#[derive(Clone)]
pub struct Dependencias {
    /// Relógio.
    pub relogio: Relogio,
}

impl Default for Dependencias {
    fn default() -> Self {
        Self {
            relogio: Arc::new(Utc::now),
        }
    }
}

impl std::fmt::Debug for Dependencias {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dependencias")
    }
}

impl Estado {
    /// Cria o estado.
    pub fn new(config: Config, pool: SqlitePool) -> AppState {
        Self::com(config, pool, Dependencias::default())
    }

    /// Cria o estado com as dependências dadas.
    pub fn com(config: Config, pool: SqlitePool, dependencias: Dependencias) -> AppState {
        let provedor = Arc::new(ProvedorSqlite::new(pool.clone(), config.cache_mb));
        let cofre = Cofre::new(&config.chave_mestra);
        Arc::new(Self {
            config,
            pool,
            provedor,
            cofre,
            relogio: dependencias.relogio,
            iniciado_em: Utc::now(),
            inicio: Instant::now(),
        })
    }

    /// Agora, pelo relógio da aplicação.
    pub fn agora(&self) -> DateTime<Utc> {
        (self.relogio)()
    }

    /// Os dados do emitente mudaram (cadastro, certificado, CSC): o que foi montado com eles
    /// precisa ser refeito.
    pub fn emitente_mudou(&self, _emitente_id: i64) {
        self.preaquecer();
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
