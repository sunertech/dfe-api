//! Configuração de infraestrutura lida do `.env` e das variáveis de ambiente (plano §4).
//!
//! O `.env` é procurado no **diretório do executável** (o serviço não depende do diretório
//! atual) e os caminhos relativos são resolvidos a partir dele. Uma variável já definida no
//! ambiente do processo tem precedência sobre o `.env`. Alterações exigem reiniciar o serviço.
//!
//! Parâmetros de negócio (timeouts SEFAZ, contingência…) não ficam aqui: ficam na tabela
//! `configuracoes` do banco.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Tamanho mínimo do `DFE_TOKEN`, em caracteres.
pub const TAMANHO_MINIMO_TOKEN: usize = 32;

/// Níveis aceitos em `DFE_LOG_NIVEL`.
pub const NIVEIS_LOG: [&str; 5] = ["trace", "debug", "info", "warn", "error"];

/// Erro de configuração: o servidor não sobe.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroConfig {
    /// Variável obrigatória ausente ou vazia.
    #[error("{0} é obrigatória (veja o .env.example)")]
    Ausente(&'static str),
    /// Valor inválido.
    #[error("{variavel} inválida: {motivo}")]
    Invalida {
        /// Nome da variável.
        variavel: &'static str,
        /// O que está errado (nunca contém o valor de um segredo).
        motivo: String,
    },
    /// Falha ao ler o `.env`.
    #[error("não foi possível ler {arquivo}: {motivo}")]
    Arquivo {
        /// Caminho do arquivo.
        arquivo: String,
        /// Motivo.
        motivo: String,
    },
}

/// Configuração validada.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// Diretório base (do executável), usado para resolver caminhos relativos.
    pub base: PathBuf,
    /// `DFE_HOST`: interface de escuta.
    pub host: IpAddr,
    /// `DFE_PORTA`.
    pub porta: u16,
    /// `DFE_TOKEN`: token de acesso (nunca vai para log).
    pub token: String,
    /// `DFE_CHAVE_MESTRA`: 32 bytes para cifrar segredos em repouso.
    pub chave_mestra: [u8; 32],
    /// `DFE_STORAGE`: raiz de armazenamento.
    pub storage: PathBuf,
    /// `DFE_BANCO`: arquivo SQLite.
    pub banco: PathBuf,
    /// `DFE_BANCO_INICIAL`: banco inicial copiado quando `banco` não existe.
    pub banco_inicial: PathBuf,
    /// `DFE_BACKUPS`.
    pub backups: PathBuf,
    /// `DFE_LOGS`.
    pub logs: PathBuf,
    /// `DFE_LOG_NIVEL`.
    pub log_nivel: String,
    /// `DFE_HOSTS_PERMITIDOS`: valores aceitos no header `Host` (minúsculos, sem porta).
    pub hosts_permitidos: Vec<String>,
    /// `DFE_CORS_ORIGENS`: origens permitidas (vazio = CORS desligado).
    pub cors_origens: Vec<String>,
    /// `DFE_LIMITE_CORPO_KB`.
    pub limite_corpo_kb: usize,
    /// `DFE_CACHE_MB`: limite do cache do `Provedor`.
    pub cache_mb: usize,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("base", &self.base)
            .field("host", &self.host)
            .field("porta", &self.porta)
            .field("token", &"<oculto>")
            .field("chave_mestra", &"<oculta>")
            .field("storage", &self.storage)
            .field("banco", &self.banco)
            .field("banco_inicial", &self.banco_inicial)
            .field("backups", &self.backups)
            .field("logs", &self.logs)
            .field("log_nivel", &self.log_nivel)
            .field("hosts_permitidos", &self.hosts_permitidos)
            .field("cors_origens", &self.cors_origens)
            .field("limite_corpo_kb", &self.limite_corpo_kb)
            .field("cache_mb", &self.cache_mb)
            .finish()
    }
}

impl Config {
    /// Lê o `.env` do diretório do executável (se existir) e as variáveis de ambiente.
    pub fn carregar() -> Result<Self, ErroConfig> {
        let base = diretorio_do_executavel()?;
        let arquivo = base.join(".env");
        let do_arquivo = if arquivo.exists() {
            ler_env(&arquivo)?
        } else {
            HashMap::new()
        };
        Self::de_fonte(&base, |nome| {
            std::env::var(nome)
                .ok()
                .or_else(|| do_arquivo.get(nome).cloned())
        })
    }

    /// Monta a configuração a partir de uma função de leitura (útil em testes).
    pub fn de_fonte(base: &Path, ler: impl Fn(&str) -> Option<String>) -> Result<Self, ErroConfig> {
        let ler = |nome: &str| {
            ler(nome)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let host = match ler("DFE_HOST") {
            Some(v) => v.parse::<IpAddr>().map_err(|_| ErroConfig::Invalida {
                variavel: "DFE_HOST",
                motivo: format!("'{v}' não é um endereço IP"),
            })?,
            None => IpAddr::from([127, 0, 0, 1]),
        };
        let porta =
            match ler("DFE_PORTA") {
                Some(v) => v.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| {
                    ErroConfig::Invalida {
                        variavel: "DFE_PORTA",
                        motivo: format!("'{v}' não é uma porta entre 1 e 65535"),
                    }
                })?,
                None => 8750,
            };

        let token = ler("DFE_TOKEN").ok_or(ErroConfig::Ausente("DFE_TOKEN"))?;
        validar_token(&token)?;

        let chave = ler("DFE_CHAVE_MESTRA").ok_or(ErroConfig::Ausente("DFE_CHAVE_MESTRA"))?;
        let chave_mestra = decodificar_chave(&chave)?;

        let storage = resolver(
            base,
            &ler("DFE_STORAGE").unwrap_or_else(|| "storage".into()),
        );
        let caminho = |variavel: &str, padrao: PathBuf| match ler(variavel) {
            Some(v) => resolver(base, &v),
            None => padrao,
        };
        let banco = caminho("DFE_BANCO", storage.join("db").join("banco.db"));
        let banco_inicial = caminho("DFE_BANCO_INICIAL", base.join("banco-inicial.db"));
        let backups = caminho("DFE_BACKUPS", storage.join("backups"));
        let logs = caminho("DFE_LOGS", storage.join("logs"));

        let log_nivel = ler("DFE_LOG_NIVEL")
            .unwrap_or_else(|| "info".into())
            .to_ascii_lowercase();
        if !NIVEIS_LOG.contains(&log_nivel.as_str()) {
            return Err(ErroConfig::Invalida {
                variavel: "DFE_LOG_NIVEL",
                motivo: format!("use um de {}", NIVEIS_LOG.join(", ")),
            });
        }

        let hosts_permitidos = match ler("DFE_HOSTS_PERMITIDOS") {
            Some(v) => lista(&v).map(|h| h.to_ascii_lowercase()).collect(),
            None => vec!["localhost".into(), "127.0.0.1".into(), "[::1]".into()],
        };
        if hosts_permitidos.is_empty() {
            return Err(ErroConfig::Invalida {
                variavel: "DFE_HOSTS_PERMITIDOS",
                motivo: "informe ao menos um host".into(),
            });
        }

        let cors_origens: Vec<String> = ler("DFE_CORS_ORIGENS")
            .map(|v| {
                lista(&v)
                    .map(|o| o.trim_end_matches('/').to_string())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(o) = cors_origens
            .iter()
            .find(|o| !(o.starts_with("http://") || o.starts_with("https://")))
        {
            return Err(ErroConfig::Invalida {
                variavel: "DFE_CORS_ORIGENS",
                motivo: format!("'{o}' deve começar com http:// ou https://"),
            });
        }

        let limite_corpo_kb = inteiro_positivo(&ler, "DFE_LIMITE_CORPO_KB", 1024)?;
        let cache_mb = inteiro_positivo(&ler, "DFE_CACHE_MB", 16)?;

        Ok(Self {
            base: base.to_path_buf(),
            host,
            porta,
            token,
            chave_mestra,
            storage,
            banco,
            banco_inicial,
            backups,
            logs,
            log_nivel,
            hosts_permitidos,
            cors_origens,
            limite_corpo_kb,
            cache_mb,
        })
    }

    /// `true` quando o servidor escuta só na interface local.
    pub fn host_loopback(&self) -> bool {
        self.host.is_loopback()
    }
}

/// Diretório onde está o executável.
pub fn diretorio_do_executavel() -> Result<PathBuf, ErroConfig> {
    let exe = std::env::current_exe().map_err(|e| ErroConfig::Arquivo {
        arquivo: "executável".into(),
        motivo: e.to_string(),
    })?;
    Ok(exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(".")))
}

fn ler_env(arquivo: &Path) -> Result<HashMap<String, String>, ErroConfig> {
    let erro = |motivo: String| ErroConfig::Arquivo {
        arquivo: arquivo.display().to_string(),
        motivo,
    };
    let mut valores = HashMap::new();
    for item in dotenvy::from_path_iter(arquivo).map_err(|e| erro(e.to_string()))? {
        let (chave, valor) = item.map_err(|e| erro(e.to_string()))?;
        valores.insert(chave, valor);
    }
    Ok(valores)
}

fn validar_token(token: &str) -> Result<(), ErroConfig> {
    if token.chars().count() < TAMANHO_MINIMO_TOKEN {
        return Err(ErroConfig::Invalida {
            variavel: "DFE_TOKEN",
            motivo: format!(
                "precisa de pelo menos {TAMANHO_MINIMO_TOKEN} caracteres (use `dfe-api gerar-token`)"
            ),
        });
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ErroConfig::Invalida {
            variavel: "DFE_TOKEN",
            motivo: "use só caracteres ASCII visíveis, sem espaços".into(),
        });
    }
    Ok(())
}

fn decodificar_chave(valor: &str) -> Result<[u8; 32], ErroConfig> {
    let invalida = || ErroConfig::Invalida {
        variavel: "DFE_CHAVE_MESTRA",
        motivo: "precisa ser 32 bytes em base64 (use `dfe-api gerar-chave`)".into(),
    };
    let bytes = STANDARD.decode(valor).map_err(|_| invalida())?;
    bytes.try_into().map_err(|_| invalida())
}

fn resolver(base: &Path, valor: &str) -> PathBuf {
    let caminho = PathBuf::from(valor);
    if caminho.is_absolute() {
        caminho
    } else {
        base.join(caminho)
    }
}

fn lista(valor: &str) -> impl Iterator<Item = &str> {
    valor.split(',').map(str::trim).filter(|v| !v.is_empty())
}

fn inteiro_positivo(
    ler: &impl Fn(&str) -> Option<String>,
    variavel: &'static str,
    padrao: usize,
) -> Result<usize, ErroConfig> {
    match ler(variavel) {
        Some(v) => v
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| ErroConfig::Invalida {
                variavel,
                motivo: format!("'{v}' não é um inteiro positivo"),
            }),
        None => Ok(padrao),
    }
}
