//! Logs: console + arquivo com rotação diária em `DFE_LOGS` (plano §2). Sem token, senha, CSC
//! nem XML completo no log (plano §5).

use std::io;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt;
use tracing_subscriber::prelude::*;

use crate::config::Config;

/// Arquivos de log diários mantidos.
pub const DIAS_DE_LOG: usize = 90;

/// Liga os logs. Guarde a [`WorkerGuard`] até o fim do processo: ao ser descartada, ela
/// grava o que falta no arquivo.
pub fn iniciar(config: &Config) -> io::Result<WorkerGuard> {
    std::fs::create_dir_all(&config.logs)?;
    let arquivo = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("dfe-api")
        .filename_suffix("log")
        .max_log_files(DIAS_DE_LOG)
        .build(&config.logs)
        .map_err(io::Error::other)?;
    let (escritor, guarda) = tracing_appender::non_blocking(arquivo);
    tracing_subscriber::registry()
        .with(EnvFilter::new(&config.log_nivel))
        .with(fmt::layer())
        .with(fmt::layer().with_ansi(false).with_writer(escritor))
        .try_init()
        .map_err(io::Error::other)?;
    Ok(guarda)
}
