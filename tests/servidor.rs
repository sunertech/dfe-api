//! F10: o servidor de verdade, com porta aberta, da subida à parada.

mod comum;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use dfe_api::config::Config;
use dfe_api::servidor;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;

/// Configuração com uma porta livre e um banco inicial vazio.
async fn preparar(dir: &Path) -> Config {
    let livre = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let porta = livre.local_addr().unwrap().port().to_string();
    let inicial = dir.join("banco-inicial.db");
    let pool = dfe_api::db::criar(&inicial).await.unwrap();
    dfe_api::db::migrar(&pool).await.unwrap();
    pool.close().await;
    comum::config(dir, &[("DFE_PORTA", &porta)])
}

async fn pedir(config: &Config, pedido: &str) -> String {
    let endereco = SocketAddr::new(config.host, config.porta);
    let mut conexao = TcpStream::connect(endereco).await.unwrap();
    conexao.write_all(pedido.as_bytes()).await.unwrap();
    let mut resposta = String::new();
    conexao.read_to_string(&mut resposta).await.unwrap();
    resposta
}

#[tokio::test(flavor = "multi_thread")]
async fn sobe_responde_e_para() {
    let dir = tempfile::tempdir().unwrap();
    let config = preparar(dir.path()).await;
    let (subiu, esperar) = oneshot::channel();
    let (parar, parada) = oneshot::channel::<()>();
    let c = config.clone();
    // `servir` não é `Send` por causa do erro: roda numa thread própria.
    let (fim, resultado) = mpsc::channel();
    let servidor = std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let r = runtime.block_on(servidor::servir(
            c,
            move || subiu.send(()).unwrap(),
            async move { parada.await.unwrap() },
        ));
        fim.send(r.map_err(|e| e.to_string())).unwrap();
    });
    timeout(Duration::from_secs(30), esperar)
        .await
        .unwrap()
        .unwrap();

    let host = format!(
        "Host: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        config.porta
    );
    let r = pedir(&config, &format!("GET /v1/saude HTTP/1.1\r\n{host}")).await;
    assert!(
        r.starts_with("HTTP/1.1 200") && r.contains(r#"{"status":"ok"}"#),
        "{r}"
    );
    let r = pedir(&config, &format!("GET /v1/sistema HTTP/1.1\r\n{host}")).await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");

    // Porta em uso: o segundo não sobe, e diz por quê.
    let erro = servidor::servir(config.clone(), || unreachable!(), std::future::pending())
        .await
        .unwrap_err()
        .to_string();
    assert!(erro.contains(&config.porta.to_string()), "{erro}");

    parar.send(()).unwrap();
    let fim = tokio::task::spawn_blocking(move || resultado.recv_timeout(Duration::from_secs(30)));
    assert_eq!(fim.await.unwrap().unwrap(), Ok(()));
    servidor.join().unwrap();
    let endereco = SocketAddr::new(config.host, config.porta);
    assert!(TcpStream::connect(endereco).await.is_err());
    // O banco foi fechado: sem o arquivo de WAL pendente.
    assert!(config.banco.exists());
    assert!(!config.banco.with_extension("db-wal").exists());
}
