//! CLI do `dfe-api` (plano §3).

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use dfe_api::seguranca::{cripto, token};

/// Servidor fiscal local (NFC-e, NF-e, NFS-e).
#[derive(Parser)]
#[command(name = "dfe-api", version)]
struct Cli {
    #[command(subcommand)]
    comando: Comando,
}

#[derive(Subcommand)]
enum Comando {
    /// Gera um token de acesso para o DFE_TOKEN.
    GerarToken,
    /// Gera a chave mestra (32 bytes em base64) para a DFE_CHAVE_MESTRA.
    GerarChave,
}

fn main() -> ExitCode {
    match Cli::parse().comando {
        Comando::GerarToken => println!("{}", token::gerar_token()),
        Comando::GerarChave => println!("{}", cripto::gerar_chave()),
    }
    ExitCode::SUCCESS
}
