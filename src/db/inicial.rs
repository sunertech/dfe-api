//! Banco inicial (plano §7.10): gerado com as tabelas de referência já importadas, copiado na
//! primeira execução e reaproveitado como pacote de atualização da referência.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection, SqlitePool};

use super::referencia::{self, Arquivo, ErroImportacao, Opcoes, Resumo, Tabela};
use super::{ErroBanco, MIGRACOES, abrir, agora, conectar, migrar, opcoes, versao};

/// Chave em `configuracoes` com os dados do banco inicial que originou o banco.
pub const CHAVE_BANCO_INICIAL: &str = "banco_inicial";

/// Nome do manifesto em `dados/`.
pub const MANIFESTO: &str = "tabelas.csv";

/// Falha com o banco inicial.
#[derive(Debug, thiserror::Error)]
pub enum ErroInicial {
    /// Nem o banco nem o banco inicial existem.
    #[error(
        "banco não encontrado ({banco}) e banco inicial ausente ({inicial}); gere-o com `dfe-api preparar-banco`"
    )]
    SemBanco {
        /// `DFE_BANCO`.
        banco: String,
        /// `DFE_BANCO_INICIAL`.
        inicial: String,
    },
    /// Arquivo de saída já existe.
    #[error("{0} já existe (use --substituir)")]
    JaExiste(String),
    /// Migrações ou colunas que este binário não conhece.
    #[error("{0}")]
    Incompativel(String),
    /// Arquivo SQLite danificado.
    #[error("{0} está danificado: {1}")]
    Danificado(String, String),
    /// Manifesto `tabelas.csv` inválido.
    #[error("manifesto {0}")]
    Manifesto(String),
    /// Importação recusada durante a preparação.
    #[error("{tabela}: {erro}")]
    Importacao {
        /// Tabela.
        tabela: &'static str,
        /// Erro.
        erro: ErroImportacao,
    },
    /// Registro em uso que o pacote removeria.
    #[error("{0}")]
    EmUso(String),
    /// Banco.
    #[error(transparent)]
    Banco(#[from] ErroBanco),
    /// SQLite.
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    /// E/S.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Resultado de `preparar-banco`.
#[derive(Debug, Clone, Serialize)]
pub struct Preparo {
    /// Tabelas importadas.
    pub tabelas: Vec<Resumo>,
    /// Última migração.
    pub migracao: i64,
    /// Tamanho final do arquivo, em bytes.
    pub bytes: u64,
}

/// Tabela trocada por um pacote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Atualizacao {
    /// Tabela.
    pub tabela: &'static str,
    /// Versão antes do pacote.
    pub versao_anterior: Option<String>,
    /// Versão do pacote.
    pub versao: String,
    /// Registros depois da troca.
    pub registros: i64,
}

/// Linha do manifesto `dados/tabelas.csv`.
#[derive(Debug, Clone)]
struct ItemManifesto {
    arquivo: String,
    versao: Option<String>,
    fonte: Option<String>,
}

/// Gera o banco inicial em `saida` a partir de `dados/` (manifesto `tabelas.csv`). O arquivo
/// fica num único arquivo (journal `DELETE`), com `auto_vacuum=INCREMENTAL`, `ANALYZE` e
/// `VACUUM`. Grava num temporário e só renomeia no fim.
pub async fn preparar(
    dados: &Path,
    saida: &Path,
    substituir: bool,
) -> Result<Preparo, ErroInicial> {
    if saida.exists() && !substituir {
        return Err(ErroInicial::JaExiste(saida.display().to_string()));
    }
    let manifesto = ler_manifesto(&dados.join(MANIFESTO))?;
    let temporario = com_sufixo(saida, ".preparando");
    remover_se_existir(&temporario)?;
    if let Some(pasta) = saida.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(pasta)?;
    }

    let resultado = preparar_em(dados, &temporario, &manifesto).await;
    let (tabelas, migracao) = match resultado {
        Ok(r) => r,
        Err(e) => {
            let _ = remover_se_existir(&temporario);
            return Err(e);
        }
    };
    if substituir {
        remover_se_existir(saida)?;
    }
    std::fs::rename(&temporario, saida)?;
    let bytes = std::fs::metadata(saida)?.len();
    Ok(Preparo {
        tabelas,
        migracao,
        bytes,
    })
}

async fn preparar_em(
    dados: &Path,
    caminho: &Path,
    manifesto: &HashMap<Tabela, ItemManifesto>,
) -> Result<(Vec<Resumo>, i64), ErroInicial> {
    let pool = conectar(
        opcoes(caminho)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Delete)
            .synchronous(SqliteSynchronous::Off),
    )
    .await?;
    let resultado = async {
        migrar(&pool).await?;
        let mut tabelas = Vec::new();
        for tabela in Tabela::TODAS {
            let Some(item) = manifesto.get(&tabela) else {
                continue;
            };
            let arquivos = ler_arquivos(&dados.join(&item.arquivo))?;
            let opcoes = Opcoes {
                versao: item.versao.clone(),
                fonte: item.fonte.clone(),
                uf: None,
            };
            let resumo = referencia::importar(&pool, tabela, &arquivos, &opcoes)
                .await
                .map_err(|erro| ErroInicial::Importacao {
                    tabela: tabela.nome(),
                    erro,
                })?;
            tabelas.push(resumo);
        }
        let migracao = versao(&pool).await?.unwrap_or(0);
        let info = serde_json::json!({
            "gerado_em": agora(),
            "versao_api": env!("CARGO_PKG_VERSION"),
            "migracao": migracao,
        });
        sqlx::query(
            "INSERT INTO configuracoes (chave, valor, atualizado_em) VALUES (?, ?, ?)
             ON CONFLICT (chave) DO UPDATE SET valor = excluded.valor, atualizado_em = excluded.atualizado_em",
        )
        .bind(CHAVE_BANCO_INICIAL)
        .bind(info.to_string())
        .bind(agora())
        .execute(&pool)
        .await?;
        sqlx::query("ANALYZE").execute(&pool).await?;
        sqlx::query("VACUUM").execute(&pool).await?;
        Ok::<_, ErroInicial>((tabelas, migracao))
    }
    .await;
    pool.close().await;
    resultado
}

/// Abre o `banco`; se ele não existir, copia o `inicial` antes (cópia atômica). Em ambos os
/// casos aplica as migrações pendentes. Nunca sobrescreve um banco existente.
pub async fn garantir(banco: &Path, inicial: &Path) -> Result<SqlitePool, ErroInicial> {
    if !banco.exists() {
        if !inicial.is_file() {
            return Err(sem_banco(banco, inicial));
        }
        conferir_inicial(inicial).await?;
        copiar_atomico(inicial, banco)?;
        tracing::info!(
            banco = %banco.display(),
            inicial = %inicial.display(),
            "banco criado a partir do banco inicial"
        );
    }
    let pool = abrir(banco).await?;
    if let Err(erro) = conferir_existente(&pool, banco).await {
        pool.close().await;
        return Err(erro);
    }
    migrar(&pool).await?;
    Ok(pool)
}

/// Confere, sem mudar nada, se [`garantir`] vai dar certo.
pub async fn conferir(banco: &Path, inicial: &Path) -> Result<(), ErroInicial> {
    if banco.exists() {
        let pool = abrir(banco).await?;
        let resultado = conferir_existente(&pool, banco).await;
        pool.close().await;
        return resultado;
    }
    if !inicial.is_file() {
        return Err(sem_banco(banco, inicial));
    }
    conferir_inicial(inicial).await
}

fn sem_banco(banco: &Path, inicial: &Path) -> ErroInicial {
    ErroInicial::SemBanco {
        banco: banco.display().to_string(),
        inicial: inicial.display().to_string(),
    }
}

/// Diz o que fazer com um arquivo incompatível.
fn com_conselho(erro: ErroInicial, conselho: &str) -> ErroInicial {
    match erro {
        ErroInicial::Incompativel(m) => ErroInicial::Incompativel(format!("{m}. {conselho}")),
        outro => outro,
    }
}

async fn conferir_inicial(inicial: &Path) -> Result<(), ErroInicial> {
    verificar(inicial).await.map_err(|e| {
        com_conselho(
            e,
            "Use o banco inicial que veio com este executável ou gere outro com \
             `dfe-api preparar-banco`",
        )
    })
}

async fn conferir_existente(pool: &SqlitePool, banco: &Path) -> Result<(), ErroInicial> {
    if versao(pool).await?.is_none() {
        return Ok(());
    }
    let aplicadas = sqlx::query_as(APLICADAS).fetch_all(pool).await?;
    conferir_migracoes(&banco.display().to_string(), aplicadas).map_err(|e| {
        com_conselho(
            e,
            "Para manter os dados, use a versão do dfe-api que o criou; para começar com um \
             banco novo, renomeie esse arquivo e inicie o dfe-api de novo",
        )
    })
}

/// Migrações aplicadas num banco.
const APLICADAS: &str = "SELECT version, checksum FROM _sqlx_migrations WHERE success = 1";

/// Todas as migrações aplicadas existem neste binário, com o mesmo conteúdo?
fn conferir_migracoes(nome: &str, aplicadas: Vec<(i64, Vec<u8>)>) -> Result<(), ErroInicial> {
    for (versao, checksum) in aplicadas {
        match MIGRACOES.iter().find(|m| m.version == versao) {
            None => {
                return Err(ErroInicial::Incompativel(format!(
                    "{nome} é de uma versão mais nova do dfe-api: tem a migração {versao}, que \
                     este executável não conhece"
                )));
            }
            Some(m) if m.checksum.as_ref() != checksum.as_slice() => {
                return Err(ErroInicial::Incompativel(format!(
                    "{nome} foi criado com outra versão da migração {versao} ({})",
                    m.description
                )));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Confere se um banco inicial ou pacote serve para este binário: arquivo íntegro
/// (`quick_check`) e todas as migrações dele existem aqui com o mesmo checksum.
pub async fn verificar(caminho: &Path) -> Result<(), ErroInicial> {
    let nome = caminho.display().to_string();
    let mut conexao = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(caminho)
            .read_only(true),
    )
    .await?;
    let resultado = async {
        let checagem: String = sqlx::query_scalar("PRAGMA quick_check")
            .fetch_one(&mut conexao)
            .await
            .map_err(|e| ErroInicial::Danificado(nome.clone(), e.to_string()))?;
        if checagem != "ok" {
            return Err(ErroInicial::Danificado(nome.clone(), checagem));
        }
        let aplicadas = sqlx::query_as(APLICADAS)
            .fetch_all(&mut conexao)
            .await
            .map_err(|_| ErroInicial::Incompativel(format!("{nome} não é um banco da DFe-API")))?;
        conferir_migracoes(&nome, aplicadas)
    }
    .await;
    conexao.close().await?;
    resultado
}

/// Troca, numa única transação, as tabelas de referência cuja versão no pacote difere da do
/// banco. Um código em uso que o pacote removeria desfaz tudo.
pub async fn atualizar_referencia(
    pool: &SqlitePool,
    pacote: &Path,
) -> Result<Vec<Atualizacao>, ErroInicial> {
    verificar(pacote).await?;
    let mut conexao = pool.acquire().await?;
    sqlx::query("ATTACH DATABASE ? AS pacote")
        .bind(pacote.to_string_lossy().to_string())
        .execute(&mut *conexao)
        .await?;
    let resultado = trocar_tabelas(&mut conexao).await;
    let desanexar = sqlx::query("DETACH DATABASE pacote")
        .execute(&mut *conexao)
        .await;
    let atualizadas = resultado?;
    desanexar?;
    Ok(atualizadas)
}

async fn trocar_tabelas(
    conexao: &mut sqlx::SqliteConnection,
) -> Result<Vec<Atualizacao>, ErroInicial> {
    let do_pacote: Vec<(String, String, Option<String>, i64)> =
        sqlx::query_as("SELECT tabela, versao, fonte, registros FROM pacote.tabelas_versoes")
            .fetch_all(&mut *conexao)
            .await?;
    let atuais: HashMap<String, String> =
        sqlx::query_as::<_, (String, String)>("SELECT tabela, versao FROM main.tabelas_versoes")
            .fetch_all(&mut *conexao)
            .await?
            .into_iter()
            .collect();

    let mut trocar = Vec::new();
    for tabela in Tabela::TODAS {
        let Some((_, versao, fonte, registros)) =
            do_pacote.iter().find(|(t, ..)| t == tabela.nome())
        else {
            continue;
        };
        let anterior = atuais.get(tabela.nome()).cloned();
        if anterior.as_deref() == Some(versao.as_str()) {
            continue;
        }
        let colunas = colunas(conexao, "main", tabela).await?;
        if colunas != self::colunas(conexao, "pacote", tabela).await? {
            return Err(ErroInicial::Incompativel(format!(
                "as colunas de {} no pacote diferem das deste banco",
                tabela.nome()
            )));
        }
        trocar.push((
            tabela,
            anterior,
            versao.clone(),
            fonte.clone(),
            *registros,
            colunas,
        ));
    }
    if trocar.is_empty() {
        return Ok(Vec::new());
    }

    let mut tx = conexao.begin().await?;
    sqlx::query("PRAGMA defer_foreign_keys = ON")
        .execute(&mut *tx)
        .await?;
    let mut atualizadas = Vec::new();
    for (tabela, anterior, versao, fonte, registros, colunas) in trocar {
        let nome = tabela.nome();
        let lista = colunas.join(", ");
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM main.{nome}")))
            .execute(&mut *tx)
            .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO main.{nome} ({lista}) SELECT {lista} FROM pacote.{nome}"
        )))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO main.tabelas_versoes (tabela, versao, fonte, registros, importado_em)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (tabela) DO UPDATE SET versao = excluded.versao, fonte = excluded.fonte,
                 registros = excluded.registros, importado_em = excluded.importado_em",
        )
        .bind(nome)
        .bind(&versao)
        .bind(&fonte)
        .bind(registros)
        .bind(agora())
        .execute(&mut *tx)
        .await?;
        atualizadas.push(Atualizacao {
            tabela: nome,
            versao_anterior: anterior,
            versao,
            registros,
        });
    }
    tx.commit().await.map_err(|e| {
        if e.to_string().contains("FOREIGN KEY") {
            ErroInicial::EmUso(
                "o pacote removeria registros em uso (ex.: município de um emitente); nada foi alterado"
                    .into(),
            )
        } else {
            ErroInicial::Sqlx(e)
        }
    })?;
    Ok(atualizadas)
}

async fn colunas(
    conexao: &mut sqlx::SqliteConnection,
    esquema: &'static str,
    tabela: Tabela,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT name FROM pragma_table_info('{}', '{esquema}') ORDER BY cid",
        tabela.nome()
    )))
    .fetch_all(conexao)
    .await
}

fn ler_manifesto(caminho: &Path) -> Result<HashMap<Tabela, ItemManifesto>, ErroInicial> {
    let erro = |m: String| ErroInicial::Manifesto(format!("{}: {m}", caminho.display()));
    let texto = std::fs::read(caminho).map_err(|e| erro(e.to_string()))?;
    let texto = crate::texto::decodificar(&texto);
    let mut leitor = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(texto.as_bytes());
    let mut itens = HashMap::new();
    for registro in leitor.records() {
        let r = registro.map_err(|e| erro(e.to_string()))?;
        let campo = |i: usize| r.get(i).map(str::to_string).filter(|v| !v.is_empty());
        let nome = campo(0).ok_or_else(|| erro("linha sem tabela".into()))?;
        let tabela =
            Tabela::de_nome(&nome).ok_or_else(|| erro(format!("tabela desconhecida: {nome}")))?;
        let arquivo = campo(1).ok_or_else(|| erro(format!("{nome} sem arquivo")))?;
        let item = ItemManifesto {
            arquivo,
            versao: campo(2),
            fonte: campo(3),
        };
        if itens.insert(tabela, item).is_some() {
            return Err(erro(format!("{nome} aparece duas vezes")));
        }
    }
    Ok(itens)
}

/// Lê um arquivo ou todos os arquivos de uma pasta (em ordem).
pub fn ler_arquivos(caminho: &Path) -> std::io::Result<Vec<Arquivo>> {
    let mut lista: Vec<PathBuf> = if caminho.is_dir() {
        std::fs::read_dir(caminho)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect()
    } else {
        vec![caminho.to_path_buf()]
    };
    lista.sort();
    lista
        .into_iter()
        .map(|p| {
            Ok(Arquivo {
                nome: p
                    .file_name()
                    .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into()),
                conteudo: std::fs::read(&p)?,
            })
        })
        .collect()
}

/// Copia para um temporário ao lado do destino, força a gravação em disco e renomeia.
fn copiar_atomico(origem: &Path, destino: &Path) -> std::io::Result<()> {
    if let Some(pasta) = destino.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(pasta)?;
    }
    let temporario = com_sufixo(destino, ".copiando");
    remover_se_existir(&temporario)?;
    std::fs::copy(origem, &temporario)?;
    // No Windows, gravar em disco (FlushFileBuffers) exige o arquivo aberto para escrita.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&temporario)?
        .sync_all()?;
    std::fs::rename(&temporario, destino)
}

fn com_sufixo(caminho: &Path, sufixo: &str) -> PathBuf {
    let mut nome = caminho.as_os_str().to_owned();
    nome.push(sufixo);
    PathBuf::from(nome)
}

fn remover_se_existir(caminho: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(caminho) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
