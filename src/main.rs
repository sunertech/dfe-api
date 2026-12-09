//! CLI do `dfe-api` (plano §3).

use std::net::SocketAddr;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use dfe_api::config::Config;
use dfe_api::db::referencia::{self, Arquivo, ErroImportacao, Opcoes, Tabela};
use dfe_api::estado::Estado;
use dfe_api::seguranca::{cripto, token};
use dfe_api::{db, logs, rotas};

/// Servidor fiscal local (NFC-e, NF-e, NFS-e).
#[derive(Parser)]
#[command(name = "dfe-api", version)]
struct Cli {
    #[command(subcommand)]
    comando: Comando,
}

#[derive(Subcommand)]
enum Comando {
    /// Sobe o servidor HTTP (lê o .env do diretório do executável).
    Servir,
    /// Aplica as migrações pendentes ao DFE_BANCO e sai.
    Migrar,
    /// Importa uma tabela de referência para o DFE_BANCO (transacional).
    Importar {
        /// ufs, municipios, paises, cfops, ncms, webservices, ibpt, cclass_trib,
        /// aliquotas_ibscbs ou servicos_nacionais.
        tabela: String,
        /// Arquivos (no IBPT, um CSV oficial por UF).
        #[arg(required = true)]
        arquivos: Vec<std::path::PathBuf>,
        /// Versão gravada em tabelas_versoes (padrão: a do arquivo ou o SHA-256 do conteúdo).
        #[arg(long)]
        versao: Option<String>,
        /// Fonte gravada em tabelas_versoes.
        #[arg(long)]
        fonte: Option<String>,
        /// UF do IBPT quando o nome do arquivo não traz.
        #[arg(long)]
        uf: Option<String>,
    },
    /// Gera um token de acesso para o DFE_TOKEN.
    GerarToken,
    /// Gera a chave mestra (32 bytes em base64) para a DFE_CHAVE_MESTRA.
    GerarChave,
}

fn main() -> ExitCode {
    let resultado = match Cli::parse().comando {
        Comando::Servir => servir(),
        Comando::Migrar => migrar(),
        Comando::Importar {
            tabela,
            arquivos,
            versao,
            fonte,
            uf,
        } => importar(&tabela, &arquivos, Opcoes { versao, fonte, uf }),
        Comando::GerarToken => {
            println!("{}", token::gerar_token());
            Ok(())
        }
        Comando::GerarChave => {
            println!("{}", cripto::gerar_chave());
            Ok(())
        }
    };
    match resultado {
        Ok(()) => ExitCode::SUCCESS,
        Err(erro) => {
            eprintln!("erro: {erro}");
            ExitCode::FAILURE
        }
    }
}

fn servir() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::carregar()?;
    let _guarda = logs::iniciar(&config)?;
    runtime()?.block_on(async move {
        let endereco = SocketAddr::new(config.host, config.porta);
        if !config.host_loopback() {
            tracing::warn!(
                %endereco,
                "DFE_HOST não é loopback: a API fica acessível pela rede"
            );
        }
        let app = rotas::router(Estado::new(config));
        let ouvinte = tokio::net::TcpListener::bind(endereco).await?;
        tracing::info!(%endereco, versao = env!("CARGO_PKG_VERSION"), "dfe-api no ar");
        axum::serve(ouvinte, app)
            .with_graceful_shutdown(sinal_de_parada())
            .await?;
        tracing::info!("dfe-api encerrado");
        Ok(())
    })
}

fn migrar() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::carregar()?;
    runtime()?.block_on(async {
        let pool = db::abrir(&config.banco).await?;
        let antes = db::versao(&pool).await?;
        db::migrar(&pool).await?;
        let depois = db::versao(&pool).await?;
        println!(
            "{}: migração {} → {}",
            config.banco.display(),
            antes.map_or("nenhuma".into(), |v| v.to_string()),
            depois.map_or("nenhuma".into(), |v| v.to_string())
        );
        pool.close().await;
        Ok(())
    })
}

fn importar(
    tabela: &str,
    caminhos: &[std::path::PathBuf],
    opcoes: Opcoes,
) -> Result<(), Box<dyn std::error::Error>> {
    let tabela =
        Tabela::de_nome(tabela).ok_or_else(|| ErroImportacao::TabelaDesconhecida(tabela.into()))?;
    let arquivos = ler_arquivos(caminhos)?;
    let config = Config::carregar()?;
    runtime()?.block_on(async {
        let pool = db::abrir(&config.banco).await?;
        let resultado = referencia::importar(&pool, tabela, &arquivos, &opcoes).await;
        pool.close().await;
        match resultado {
            Ok(r) => {
                println!(
                    "{}: {} linhas importadas, {} na tabela (versão {}, fonte {})",
                    r.tabela, r.importados, r.registros, r.versao, r.fonte
                );
                Ok(())
            }
            Err(ErroImportacao::Conteudo(problemas)) => {
                for p in &problemas {
                    eprintln!("{}: {}", p.local, p.mensagem);
                }
                Err(format!("importação recusada ({} problema(s))", problemas.len()).into())
            }
            Err(e) => Err(e.into()),
        }
    })
}

/// Lê os arquivos; uma pasta vira todos os arquivos dela, em ordem.
fn ler_arquivos(caminhos: &[std::path::PathBuf]) -> std::io::Result<Vec<Arquivo>> {
    let mut arquivos = Vec::new();
    for caminho in caminhos {
        let mut lista = if caminho.is_dir() {
            std::fs::read_dir(caminho)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file())
                .collect()
        } else {
            vec![caminho.clone()]
        };
        lista.sort();
        for p in lista {
            arquivos.push(Arquivo {
                nome: p
                    .file_name()
                    .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into()),
                conteudo: std::fs::read(&p)?,
            });
        }
    }
    Ok(arquivos)
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
}

async fn sinal_de_parada() {
    if let Err(erro) = tokio::signal::ctrl_c().await {
        tracing::error!(%erro, "falha ao aguardar o sinal de parada");
    }
}
