//! CLI do `dfe-api` (plano §3).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use dfe_api::config::Config;
use dfe_api::db::inicial::{self, ErroInicial, ler_arquivos};
use dfe_api::db::referencia::{self, ErroImportacao, Opcoes, Tabela};
use dfe_api::seguranca::{cripto, token};
#[cfg(windows)]
use dfe_api::servico;
use dfe_api::{db, logs, servidor};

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
    /// Confere se um banco serve para este executável (código de saída 2 = foi criado por outra
    /// versão).
    ConferirBanco {
        /// Arquivo .db.
        arquivo: PathBuf,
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
    /// Instala o dfe-api como serviço do Windows (pede um terminal de administrador).
    #[cfg(windows)]
    InstalarServico {
        /// Só instala, sem iniciar agora.
        #[arg(long)]
        nao_iniciar: bool,
    },
    /// Para e remove o serviço do Windows, sem apagar os dados.
    #[cfg(windows)]
    DesinstalarServico,
    /// Usado pelo Windows para iniciar o serviço.
    #[cfg(windows)]
    #[command(name = servico::COMANDO, hide = true)]
    Servico,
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
        Comando::ConferirBanco { arquivo } => return conferir_banco(&arquivo),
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
        #[cfg(windows)]
        Comando::InstalarServico { nao_iniciar } => instalar_servico(!nao_iniciar),
        #[cfg(windows)]
        Comando::DesinstalarServico => desinstalar_servico(),
        #[cfg(windows)]
        Comando::Servico => servico::executar().map_err(Into::into),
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
    runtime()?.block_on(servidor::servir(config, || (), sinal_de_parada()))
}

#[cfg(windows)]
fn instalar_servico(iniciar: bool) -> Result<(), Box<dyn std::error::Error>> {
    let avisos = servico::instalar(iniciar)?;
    let andamento = if iniciar {
        "instalado e no ar"
    } else {
        "instalado"
    };
    println!(
        "serviço {}: {andamento}, na conta {}",
        servico::NOME,
        servico::CONTA
    );
    for aviso in avisos {
        println!("atenção: {aviso}");
    }
    Ok(())
}

#[cfg(windows)]
fn desinstalar_servico() -> Result<(), Box<dyn std::error::Error>> {
    servico::desinstalar()?;
    println!(
        "serviço {} removido (o .env e os dados continuam no lugar)",
        servico::NOME
    );
    Ok(())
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

fn conferir_banco(arquivo: &Path) -> ExitCode {
    let resultado = runtime().map(|r| r.block_on(inicial::verificar(arquivo)));
    match resultado {
        Ok(Ok(())) => {
            println!("{}: serve para este executável", arquivo.display());
            ExitCode::SUCCESS
        }
        Ok(Err(erro)) => {
            eprintln!("erro: {erro}");
            match erro {
                ErroInicial::Incompativel(_) => ExitCode::from(2),
                _ => ExitCode::FAILURE,
            }
        }
        Err(erro) => {
            eprintln!("erro: {erro}");
            ExitCode::FAILURE
        }
    }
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
