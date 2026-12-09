//! Notificações em tempo real: o que acontece no servidor, para quem está ouvindo em
//! `GET /v1/notificacoes`. Quem não está ouvindo na hora perde: ao conectar, o PDV consulta
//! `/v1/notas/pendentes` e `/v1/alertas`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::db::repositorio::notas;
use crate::estado::Estado;

/// Quantas esperam por um ouvinte lento antes de ele começar a perder.
const CAPACIDADE: usize = 256;

/// Notificação.
#[derive(Debug, Clone)]
pub struct Notificacao {
    /// Sequência desde a subida do servidor.
    pub id: u64,
    /// Tipo (`nota.autorizada`, `contingencia.aberta`…).
    pub tipo: String,
    /// Dados.
    pub dados: Arc<Value>,
}

/// Canal das notificações.
#[derive(Debug)]
pub struct Notificacoes {
    canal: broadcast::Sender<Notificacao>,
    ultimo: AtomicU64,
}

impl Default for Notificacoes {
    fn default() -> Self {
        Self {
            canal: broadcast::channel(CAPACIDADE).0,
            ultimo: AtomicU64::new(0),
        }
    }
}

impl Notificacoes {
    /// Passa a ouvir.
    pub fn ouvir(&self) -> broadcast::Receiver<Notificacao> {
        self.canal.subscribe()
    }

    /// Há alguém ouvindo?
    pub fn ha_ouvintes(&self) -> bool {
        self.canal.receiver_count() > 0
    }

    /// Publica para quem estiver ouvindo.
    pub fn publicar(&self, tipo: impl Into<String>, dados: &impl Serialize) {
        if !self.ha_ouvintes() {
            return;
        }
        let Ok(dados) = serde_json::to_value(dados) else {
            return;
        };
        let _ = self.canal.send(Notificacao {
            id: self.ultimo.fetch_add(1, Ordering::Relaxed) + 1,
            tipo: tipo.into(),
            dados: Arc::new(dados),
        });
    }
}

/// Publica a situação da nota (`nota.autorizada`, `nota.contingencia`…). Uma falha aqui não
/// interrompe quem chamou.
pub async fn nota(estado: &Estado, id: i64) {
    if !estado.notificacoes.ha_ouvintes() {
        return;
    }
    match notas::nota(&estado.pool, id).await {
        Ok(n) => estado
            .notificacoes
            .publicar(format!("nota.{}", n.situacao), &n),
        Err(erro) => tracing::warn!(nota = id, %erro, "notificação não enviada"),
    }
}
