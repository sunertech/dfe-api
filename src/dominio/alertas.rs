//! Abre alertas e registra no log.

use crate::db::repositorio::alertas::{self, NovoAlerta, Severidade};
use crate::estado::Estado;

/// Abre um alerta. Uma falha aqui não interrompe quem chamou: vai para o log.
pub async fn abrir(
    estado: &Estado,
    tipo: &'static str,
    severidade: Severidade,
    nota_id: Option<i64>,
    mensagem: impl Into<String>,
) {
    let novo = NovoAlerta {
        tipo,
        severidade,
        mensagem: mensagem.into(),
        nota_id,
    };
    match alertas::abrir(&estado.pool, &novo).await {
        Ok(Some(a)) => {
            tracing::warn!(alerta = a.id, tipo, %severidade, nota = nota_id, "{}", a.mensagem);
            estado.notificacoes.publicar("alerta.criado", &a);
        }
        Ok(None) => {}
        Err(erro) => tracing::error!(%erro, tipo, "alerta não gravado"),
    }
}
