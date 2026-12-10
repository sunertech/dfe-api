//! Workers (plano §8): o que roda em segundo plano enquanto o servidor está no ar.
//!
//! Cada worker tem um `ciclo`, que os testes chamam direto, e um laço que o repete no
//! intervalo configurado (ou antes, quando alguém avisa).

pub mod fila;
pub mod manutencao;
pub mod monitor_sefaz;
pub mod sincronizador;

use std::future::Future;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinSet;

use crate::db::repositorio::notas::{self, Mudanca, Situacao, TipoEmissao};
use crate::db::repositorio::tarefas;
use crate::dominio::configuracoes::Configuracoes;
use crate::dominio::reconciliacao;
use crate::erro::ErroApi;
use crate::estado::{AppState, Sinais};

/// Workers em execução.
#[derive(Debug)]
pub struct Workers(JoinSet<()>);

/// Inicia os workers.
pub fn iniciar(estado: &AppState) -> Workers {
    let segundos = Duration::from_secs;
    let mut lacos = JoinSet::new();
    lacos.spawn(laco(
        estado.clone(),
        "sincronizador",
        move |c| segundos(c.intervalo_sincronizacao_s),
        |s| &s.sincronizador,
        |e| async move { sincronizador::ciclo(&e).await.map(drop) },
    ));
    lacos.spawn(laco(
        estado.clone(),
        "reconciliador",
        move |c| segundos(c.intervalo_reconciliacao_s),
        |s| &s.reconciliador,
        |e| async move { reconciliacao::agendar(&e).await },
    ));
    lacos.spawn(laco(
        estado.clone(),
        "fila",
        move |_| segundos(1),
        |s| &s.fila,
        |e| async move { fila::ciclo(&e).await.map(drop) },
    ));
    lacos.spawn(laco(
        estado.clone(),
        "monitor_sefaz",
        move |c| segundos(c.intervalo_monitor_contingencia_s),
        |s| &s.monitor,
        |e| async move { monitor_sefaz::ciclo(&e).await },
    ));
    lacos.spawn(laco(
        estado.clone(),
        "manutencao",
        move |_| segundos(60),
        |s| &s.manutencao,
        |e| async move { manutencao::ciclo(&e).await },
    ));
    Workers(lacos)
}

impl Workers {
    /// Espera cada um terminar o que está fazendo, depois de [`parar`].
    ///
    /// [`parar`]: crate::estado::Estado::parar
    pub async fn terminar(mut self) {
        while self.0.join_next().await.is_some() {}
    }
}

/// Repete o ciclo até o servidor parar.
async fn laco<F, Fut>(
    estado: AppState,
    nome: &'static str,
    intervalo: impl Fn(&Configuracoes) -> Duration,
    sinal: impl Fn(&Sinais) -> &Notify,
    ciclo: F,
) where
    F: Fn(AppState) -> Fut,
    Fut: Future<Output = Result<(), ErroApi>>,
{
    let mut parada = estado.parada();
    while !*parada.borrow_and_update() {
        if let Err(erro) = ciclo(estado.clone()).await {
            tracing::error!(worker = nome, %erro, "ciclo interrompido");
        }
        let espera = intervalo(&estado.configuracoes());
        tokio::select! {
            _ = parada.changed() => {}
            () = sinal(&estado.sinais).notified() => {}
            () = tokio::time::sleep(espera) => {}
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
