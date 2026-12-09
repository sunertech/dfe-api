//! CLI do `dfe-api` (plano §3).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use dfe_api::config::Config;
use dfe_api::db::inicial::{self, ler_arquivos};
use dfe_api::db::referencia::{self, ErroImportacao, Opcoes, Tabela};
use dfe_api::estado::Estado;
use dfe_api::seguranca::{cripto, token};
use dfe_api::{db, logs, rotas, worker};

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
    /// Gera o banco inicial a partir de dados/ (não precisa do .env).
    PrepararBanco {
        /// Pasta com o manifesto tabelas.csv e os arquivos.
        #[arg(long, default_value = "dados")]
        dados: PathBuf,
        /// Arquivo gerado.
        #[arg(long, default_value = "banco-inicial.db")]
        saida: PathBuf,
        /// Substitui a saída se ela existir.
        #[arg(long)]
        substituir: bool,
    },
    /// Atualiza as tabelas de referência do DFE_BANCO a partir de um banco inicial mais novo.
    AtualizarReferencia {
        /// Pacote (.db gerado por preparar-banco).
        pacote: PathBuf,
    },
    /// Importa uma tabela de referência para o DFE_BANCO (transacional).
    Importar {
        /// ufs, municipios, paises, cfops, ncms, webservices, ibpt, cclass_trib,
        /// aliquotas_ibscbs ou servicos_nacionais.
        tabela: String,
        /// Arquivos (no IBPT, um CSV oficial por UF).
        #[arg(required = true)]
        arquivos: Vec<PathBuf>,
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
        Comando::PrepararBanco {
            dados,
            saida,
            substituir,
        } => preparar_banco(&dados, &saida, substituir),
        Comando::AtualizarReferencia { pacote } => atualizar_referencia(&pacote),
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
        let pool = inicial::garantir(&config.banco, &config.banco_inicial).await?;
        let estado = Estado::new(config, pool.clone());
        estado.carregar_configuracoes().await?;
        rotas::idempotencia::limpar_interrompidas(&pool).await?;
        worker::retomar(&estado).await?;
        estado.preaquecer();
        let app = rotas::router(estado.clone());
        let ouvinte = tokio::net::TcpListener::bind(endereco).await?;
        tracing::info!(%endereco, versao = env!("CARGO_PKG_VERSION"), "dfe-api no ar");
        let workers = worker::iniciar(&estado);
        let e = estado.clone();
        axum::serve(ouvinte, app)
            .with_graceful_shutdown(async move {
                sinal_de_parada().await;
                e.parar();
            })
            .await?;
        // Também no caso de o servidor cair sozinho.
        estado.parar();
        workers.terminar().await;
        pool.close().await;
        tracing::info!("dfe-api encerrado");
        Ok(())
    })
}

fn migrar() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::carregar()?;
    runtime()?.block_on(async {
        let pool = inicial::garantir(&config.banco, &config.banco_inicial).await?;
        let versao = db::versao(&pool).await?;
        println!(
            "{}: migração {}",
            config.banco.display(),
            versao.map_or("nenhuma".into(), |v| v.to_string())
        );
        pool.close().await;
        Ok(())
    })
}

fn importar(
    tabela: &str,
    caminhos: &[PathBuf],
    opcoes: Opcoes,
) -> Result<(), Box<dyn std::error::Error>> {
    let tabela =
        Tabela::de_nome(tabela).ok_or_else(|| ErroImportacao::TabelaDesconhecida(tabela.into()))?;
    let mut arquivos = Vec::new();
    for caminho in caminhos {
        arquivos.extend(ler_arquivos(caminho)?);
    }
    let config = Config::carregar()?;
    runtime()?.block_on(async {
        let pool = inicial::garantir(&config.banco, &config.banco_inicial).await?;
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

fn preparar_banco(
    dados: &Path,
    saida: &Path,
    substituir: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    runtime()?.block_on(async {
        let inicio = std::time::Instant::now();
        let preparo = inicial::preparar(dados, saida, substituir).await?;
        for t in &preparo.tabelas {
            println!(
                "{:<20} {:>8} registros  versão {}  ({})",
                t.tabela, t.registros, t.versao, t.fonte
            );
        }
        println!(
            "{}: migração {}, {:.1} MB em {:.1} s",
            saida.display(),
            preparo.migracao,
            preparo.bytes as f64 / 1_048_576.0,
            inicio.elapsed().as_secs_f64()
        );
        Ok(())
    })
}

fn atualizar_referencia(pacote: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::carregar()?;
    runtime()?.block_on(async {
        let pool = inicial::garantir(&config.banco, &config.banco_inicial).await?;
        let resultado = inicial::atualizar_referencia(&pool, pacote).await;
        pool.close().await;
        let atualizadas = resultado?;
        if atualizadas.is_empty() {
            println!("nenhuma tabela com versão diferente no pacote");
        }
        for a in atualizadas {
            println!(
                "{}: {} → {} ({} registros)",
                a.tabela,
                a.versao_anterior.as_deref().unwrap_or("ausente"),
                a.versao,
                a.registros
            );
        }
        Ok(())
    })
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
