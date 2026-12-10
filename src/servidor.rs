//! O servidor no ar: banco, rotas e workers, do começo ao fim. É o que executam o comando
//! `servir` e o serviço do Windows.

use std::error::Error;
use std::future::Future;
use std::net::SocketAddr;

use crate::config::Config;
use crate::db::inicial;
use crate::estado::Estado;
use crate::{rotas, worker};

/// Sobe o servidor, chama `pronto` quando ele passa a responder e o encerra quando `parada`
/// termina. Só volta depois que os workers concluem o que estavam fazendo.
pub async fn servir(
    config: Config,
    pronto: impl FnOnce(),
    parada: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Box<dyn Error>> {
    let endereco = SocketAddr::new(config.host, config.porta);
    if !config.host_loopback() {
        tracing::warn!(
            %endereco,
            "DFE_HOST não é loopback: a API fica acessível pela rede"
        );
    }
    let pool = inicial::garantir(&config.banco, &config.banco_inicial).await?;
    let estado = Estado::new(config, pool.clone());
    estado.carregar_configuracoes().await?;
    rotas::idempotencia::limpar_interrompidas(&pool).await?;
    worker::retomar(&estado).await?;
    estado.preaquecer();
    let app = rotas::router(estado.clone());
    let ouvinte = tokio::net::TcpListener::bind(endereco)
        .await
        .map_err(|e| format!("não foi possível escutar em {endereco}: {e}"))?;
    tracing::info!(%endereco, versao = env!("CARGO_PKG_VERSION"), "dfe-api no ar");
    let workers = worker::iniciar(&estado);
    pronto();
    let e = estado.clone();
    let resultado = axum::serve(ouvinte, app)
        .with_graceful_shutdown(async move {
            parada.await;
            e.parar();
        })
        .await;
    // Também no caso de o servidor cair sozinho.
    estado.parar();
    workers.terminar().await;
    pool.close().await;
    tracing::info!("dfe-api encerrado");
    Ok(resultado?)
}
