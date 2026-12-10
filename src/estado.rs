//! Estado compartilhado pelas rotas e pelos workers.

use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
use tokio::sync::{Notify, watch};

use crate::config::Config;
use crate::dominio::configuracoes::{self, Configuracoes};
use crate::dominio::contexto::{Contextos, Transporte, transporte_https};
use crate::dominio::notificacoes::Notificacoes;
use crate::erro::ErroApi;
use crate::provedor::ProvedorSqlite;
use crate::seguranca::cripto::Cofre;
pub use crate::travas::Trava;
use crate::travas::Travas;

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
    /// Contextos da DFe-Lib por emitente.
    pub contextos: Contextos,
    /// Monta o transporte até a SEFAZ.
    pub transporte: Transporte,
    /// Notas e vendas em processamento.
    pub travas: Travas,
    /// Chamam os workers antes da hora.
    pub sinais: Sinais,
    /// Notificações em tempo real.
    pub notificacoes: Notificacoes,
    parada: watch::Sender<bool>,
    configuracoes: RwLock<Arc<Configuracoes>>,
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

/// Chamam os workers antes da hora.
#[derive(Debug, Default)]
pub struct Sinais {
    /// Há nota a transmitir.
    pub sincronizador: Notify,
    /// Há tarefa na fila.
    pub fila: Notify,
    /// Há nota a reconciliar.
    pub reconciliador: Notify,
    /// Vale ver se está na hora da manutenção.
    pub manutencao: Notify,
    /// Vale consultar a SEFAZ.
    pub monitor: Notify,
}

/// O que os testes trocam.
#[derive(Clone)]
pub struct Dependencias {
    /// Relógio.
    pub relogio: Relogio,
    /// Transporte até a SEFAZ.
    pub transporte: Transporte,
}

impl Default for Dependencias {
    fn default() -> Self {
        Self {
            relogio: Arc::new(Utc::now),
            transporte: transporte_https(),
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
            contextos: Contextos::default(),
            transporte: dependencias.transporte,
            travas: Travas::default(),
            sinais: Sinais::default(),
            notificacoes: Notificacoes::default(),
            parada: watch::Sender::new(false),
            configuracoes: RwLock::default(),
            relogio: dependencias.relogio,
            iniciado_em: Utc::now(),
            inicio: Instant::now(),
        })
    }

    /// Agora, pelo relógio da aplicação.
    pub fn agora(&self) -> DateTime<Utc> {
        (self.relogio)()
    }

    /// Relógio da aplicação.
    pub fn relogio(&self) -> Relogio {
        self.relogio.clone()
    }

    /// Configurações de negócio em vigor.
    pub fn configuracoes(&self) -> Arc<Configuracoes> {
        self.configuracoes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Lê as configurações do banco (na subida).
    pub async fn carregar_configuracoes(&self) -> Result<(), sqlx::Error> {
        let lidas = configuracoes::carregar(&self.pool).await?;
        self.aplicar_configuracoes(lidas);
        Ok(())
    }

    /// Altera as configurações (*merge patch*) e passa a usá-las.
    pub async fn alterar_configuracoes(
        &self,
        alteracoes: serde_json::Value,
    ) -> Result<Arc<Configuracoes>, ErroApi> {
        let atuais = self.configuracoes();
        let novas = configuracoes::alterar(&self.pool, &atuais, alteracoes, &self.cofre).await?;
        self.aplicar_configuracoes(novas);
        Ok(self.configuracoes())
    }

    fn aplicar_configuracoes(&self, novas: Configuracoes) {
        if let Some(fuso) = crate::tempo::fuso_do_texto(&novas.fuso_horario) {
            crate::tempo::definir_fuso(fuso);
        }
        *self
            .configuracoes
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(novas);
        // Os tempos limite e o responsável técnico ficam no contexto.
        self.contextos.limpar();
    }

    /// Os dados do emitente mudaram (cadastro, certificado, CSC): o que foi montado com eles
    /// precisa ser refeito.
    pub fn emitente_mudou(&self, _emitente_id: i64) {
        self.contextos.limpar();
        self.preaquecer();
    }

    /// Recarrega os dados de referência: limpa o cache do Provedor e o pré-aquece em segundo
    /// plano. Chamar depois do commit de uma importação ou atualização.
    pub fn referencia_mudou(self: &Arc<Self>) {
        self.provedor.limpar_cache();
        self.preaquecer();
        // O NCM de algum produto pode ter deixado de valer.
        let estado = self.clone();
        tokio::spawn(async move {
            if let Err(erro) = crate::worker::manutencao::conferir_ncms(&estado).await {
                tracing::warn!(%erro, "NCM dos produtos não conferido");
            }
        });
    }

    /// Pré-aquece o cache do Provedor em segundo plano.
    pub fn preaquecer(&self) {
        let provedor = self.provedor.clone();
        tokio::spawn(async move { provedor.preaquecer().await });
    }

    /// Manda parar os workers e as conexões que ficam abertas.
    pub fn parar(&self) {
        self.parada.send_replace(true);
    }

    /// Avisa quando o servidor está parando.
    pub fn parada(&self) -> watch::Receiver<bool> {
        self.parada.subscribe()
    }

    /// Tempo desde a subida.
    pub fn uptime(&self) -> Duration {
        self.inicio.elapsed()
    }
}
