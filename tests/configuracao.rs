//! F0: leitura e validação da configuração (`.env`), plano §4.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use dfe_api::config::{Config, ErroConfig};
use dfe_api::seguranca::{cripto, token};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const CHAVE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

fn base() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\dfe")
    } else {
        PathBuf::from("/opt/dfe")
    }
}

fn config(pares: &[(&str, &str)]) -> Result<Config, ErroConfig> {
    let mut vars: HashMap<String, String> = [("DFE_TOKEN", TOKEN), ("DFE_CHAVE_MESTRA", CHAVE)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    for (k, v) in pares {
        vars.insert((*k).to_string(), (*v).to_string());
    }
    Config::de_fonte(&base(), |nome| vars.get(nome).cloned())
}

#[test]
fn padroes_do_plano() {
    let c = config(&[]).unwrap();
    assert_eq!(c.host, "127.0.0.1".parse::<IpAddr>().unwrap());
    assert!(c.host_loopback());
    assert_eq!(c.porta, 8750);
    assert_eq!(c.storage, base().join("storage"));
    assert_eq!(c.banco, base().join("storage").join("db").join("banco.db"));
    assert_eq!(c.banco_inicial, base().join("banco-inicial.db"));
    assert_eq!(c.backups, base().join("storage").join("backups"));
    assert_eq!(c.logs, base().join("storage").join("logs"));
    assert_eq!(c.log_nivel, "info");
    assert_eq!(c.hosts_permitidos, ["localhost", "127.0.0.1", "[::1]"]);
    assert!(c.cors_origens.is_empty());
    assert_eq!(c.limite_corpo_kb, 1024);
    assert_eq!(c.cache_mb, 16);
    assert_eq!(
        c.chave_mestra,
        core::array::from_fn::<u8, 32, _>(|i| i as u8)
    );
}

#[test]
fn sem_token_nao_sobe() {
    let vars: HashMap<&str, &str> = [("DFE_CHAVE_MESTRA", CHAVE)].into();
    let erro = Config::de_fonte(&base(), |n| vars.get(n).map(|v| v.to_string())).unwrap_err();
    assert_eq!(erro, ErroConfig::Ausente("DFE_TOKEN"));
    // Valor só com espaços conta como ausente.
    assert_eq!(
        config(&[("DFE_TOKEN", "   ")]).unwrap_err(),
        ErroConfig::Ausente("DFE_TOKEN")
    );
}

#[test]
fn token_curto_ou_com_espaco_e_recusado() {
    let curto = config(&[("DFE_TOKEN", "abc")]).unwrap_err();
    assert!(matches!(
        curto,
        ErroConfig::Invalida {
            variavel: "DFE_TOKEN",
            ..
        }
    ));
    let espaco = config(&[("DFE_TOKEN", "0123456789abcdef 0123456789abcdef")]).unwrap_err();
    assert!(matches!(
        espaco,
        ErroConfig::Invalida {
            variavel: "DFE_TOKEN",
            ..
        }
    ));
}

#[test]
fn erro_de_token_nao_mostra_o_valor() {
    let segredo = "segredo-curto";
    let erro = config(&[("DFE_TOKEN", segredo)]).unwrap_err();
    assert!(!erro.to_string().contains(segredo));
    assert!(!format!("{:?}", config(&[]).unwrap()).contains(TOKEN));
}

#[test]
fn chave_mestra_precisa_de_32_bytes_em_base64() {
    let vars: HashMap<&str, &str> = [("DFE_TOKEN", TOKEN)].into();
    let erro = Config::de_fonte(&base(), |n| vars.get(n).map(|v| v.to_string())).unwrap_err();
    assert_eq!(erro, ErroConfig::Ausente("DFE_CHAVE_MESTRA"));
    for invalida in [
        "não é base64",
        "AAECAwQ=",
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gIQ==",
    ] {
        let erro = config(&[("DFE_CHAVE_MESTRA", invalida)]).unwrap_err();
        assert!(
            matches!(
                erro,
                ErroConfig::Invalida {
                    variavel: "DFE_CHAVE_MESTRA",
                    ..
                }
            ),
            "{invalida}"
        );
    }
}

#[test]
fn caminhos_relativos_partem_da_base_e_absolutos_ficam() {
    let absoluto = if cfg!(windows) {
        r"D:\dados\fiscal.db"
    } else {
        "/dados/fiscal.db"
    };
    let c = config(&[
        ("DFE_STORAGE", "dados"),
        ("DFE_BANCO", absoluto),
        ("DFE_BANCO_INICIAL", "pacotes/inicial.db"),
    ])
    .unwrap();
    assert_eq!(c.storage, base().join("dados"));
    assert_eq!(c.banco, Path::new(absoluto));
    assert_eq!(c.banco_inicial, base().join("pacotes").join("inicial.db"));
    // Backups e logs acompanham o DFE_STORAGE quando não informados.
    assert_eq!(c.backups, base().join("dados").join("backups"));
    assert_eq!(c.logs, base().join("dados").join("logs"));
}

#[test]
fn host_porta_e_listas() {
    let c = config(&[
        ("DFE_HOST", "0.0.0.0"),
        ("DFE_PORTA", "9000"),
        ("DFE_HOSTS_PERMITIDOS", " Caixa1 , 192.168.0.10 ,, "),
        (
            "DFE_CORS_ORIGENS",
            "http://localhost:3000/, https://pdv.local",
        ),
        ("DFE_LOG_NIVEL", "DEBUG"),
    ])
    .unwrap();
    assert!(!c.host_loopback());
    assert_eq!(c.porta, 9000);
    assert_eq!(c.hosts_permitidos, ["caixa1", "192.168.0.10"]);
    assert_eq!(
        c.cors_origens,
        ["http://localhost:3000", "https://pdv.local"]
    );
    assert_eq!(c.log_nivel, "debug");
}

#[test]
fn valores_invalidos_sao_recusados() {
    let casos = [
        ("DFE_HOST", "localhost", "DFE_HOST"),
        ("DFE_PORTA", "0", "DFE_PORTA"),
        ("DFE_PORTA", "70000", "DFE_PORTA"),
        ("DFE_LOG_NIVEL", "verbose", "DFE_LOG_NIVEL"),
        ("DFE_CORS_ORIGENS", "pdv.local", "DFE_CORS_ORIGENS"),
        ("DFE_LIMITE_CORPO_KB", "0", "DFE_LIMITE_CORPO_KB"),
        ("DFE_CACHE_MB", "-1", "DFE_CACHE_MB"),
    ];
    for (variavel, valor, esperado) in casos {
        match config(&[(variavel, valor)]) {
            Err(ErroConfig::Invalida { variavel, .. }) => assert_eq!(variavel, esperado),
            outro => panic!("{variavel}={valor}: {outro:?}"),
        }
    }
}

#[test]
fn segredos_gerados_passam_na_validacao() {
    let token = token::gerar_token();
    let chave = cripto::gerar_chave();
    assert_eq!(token.len(), 43);
    assert_ne!(token, token::gerar_token());
    let c = config(&[("DFE_TOKEN", &token), ("DFE_CHAVE_MESTRA", &chave)]).unwrap();
    assert_eq!(c.token, token);
}
