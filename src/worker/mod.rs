//! Workers (plano §8): o que roda em segundo plano enquanto o servidor está no ar.
//!
//! Cada worker tem um `ciclo`, que os testes chamam direto, e um laço que o repete no
//! intervalo configurado (ou antes, quando alguém avisa).

pub mod fila;
pub mod monitor_sefaz;
pub mod sincronizador;

use std::future::Future;
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;

use crate::db::repositorio::notas::{self, Mudanca, Situacao, TipoEmissao};
use crate::db::repositorio::tarefas;
use crate::dominio::configuracoes::Configuracoes;
use crate::dominio::reconciliacao;
use crate::erro::ErroApi;
use crate::estado::AppState;

/// Workers em execução.
#[derive(Debug)]
pub struct Workers {
    parar: watch::Sender<bool>,
    lacos: JoinSet<()>,
}

/// Inicia os workers.
pub fn iniciar(estado: &AppState) -> Workers {
    let (parar, parada) = watch::channel(false);
    let mut lacos = JoinSet::new();
    let e = estado.clone();
    lacos.spawn(laco(
        estado.clone(),
        parada.clone(),
        "sincronizador",
        |c| Duration::from_secs(c.intervalo_sincronizacao_s),
        |e| &e.sinais.sincronizador,
        move || {
            let e = e.clone();
            async move { sincronizador::ciclo(&e).await.map(|_| ()) }
        },
    ));
    let e = estado.clone();
    lacos.spawn(laco(
        estado.clone(),
        parada.clone(),
        "reconciliador",
        |c| Duration::from_secs(c.intervalo_reconciliacao_s),
        |e| &e.sinais.reconciliador,
        move || {
            let e = e.clone();
            async move { reconciliacao::agendar(&e).await }
        },
    ));
    let e = estado.clone();
    lacos.spawn(laco(
        estado.clone(),
        parada.clone(),
        "fila",
        |_| Duration::from_secs(1),
        |e| &e.sinais.fila,
        move || {
            let e = e.clone();
            async move { fila::ciclo(&e).await.map(|_| ()) }
        },
    ));
    let e = estado.clone();
    lacos.spawn(laco(
        estado.clone(),
        parada,
        "monitor_sefaz",
        |c| Duration::from_secs(c.intervalo_monitor_contingencia_s),
        |e| &e.sinais.monitor,
        move || {
            let e = e.clone();
            async move { monitor_sefaz::ciclo(&e).await }
        },
    ));
    Workers { parar, lacos }
}

impl Workers {
    /// Para os workers, esperando cada um terminar o que está fazendo.
    pub async fn parar(mut self) {
        let _ = self.parar.send(true);
        while self.lacos.join_next().await.is_some() {}
    }
}

/// Repete o ciclo até a parada.
async fn laco<F, Fut>(
    estado: AppState,
    mut parada: watch::Receiver<bool>,
    nome: &'static str,
    intervalo: fn(&Configuracoes) -> Duration,
    sinal: fn(&AppState) -> &Notify,
    ciclo: F,
) where
    F: Fn() -> Fut + Send,
    Fut: Future<Output = Result<(), ErroApi>> + Send,
{
    loop {
        if let Err(erro) = ciclo().await {
            tracing::error!(worker = nome, %erro, "ciclo interrompido");
        }
        let espera = intervalo(&estado.configuracoes());
        tokio::select! {
            _ = parada.changed() => break,
            () = sinal(&estado).notified() => {}
            () = tokio::time::sleep(espera) => {}
        }
        if *parada.borrow() {
            break;
        }
    }
}

/// Retoma o que o processo anterior deixou pela metade (na subida, antes dos workers).
pub async fn retomar(estado: &AppState) -> Result<(), ErroApi> {
    tarefas::liberar_interrompidas(&estado.pool).await?;
    for nota in notas::por_situacao(&estado.pool, &[Situacao::Transmitindo]).await? {
        // Não se sabe se a SEFAZ recebeu.
        let para = if nota.tipo_emissao == TipoEmissao::Offline {
            Situacao::Contingencia
        } else {
            Situacao::Incerta
        };
        let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
        let m = Mudanca::para(para).detalhe("o processo parou durante o envio");
        notas::transicionar(&mut tx, nota.id, &[Situacao::Transmitindo], &m).await?;
        tx.commit().await?;
    }
    Ok(())
}
