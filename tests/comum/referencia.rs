//! Banco de referência dos testes: um modelo por processo, gerado pelo mesmo `preparar-banco`
//! com os dados reais de `dados/` (menos o NCM e o IBPT, que vêm dos fixtures reduzidos), e
//! copiado para cada teste.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use dfe_api::db::inicial;
use sqlx::SqlitePool;

fn raiz() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Caminho do modelo (gerado na primeira chamada do processo).
fn modelo() -> &'static Path {
    static MODELO: OnceLock<PathBuf> = OnceLock::new();
    MODELO.get_or_init(|| {
        // Runtime próprio: quem chama pode estar dentro do runtime do teste.
        std::thread::spawn(|| {
            // Uma pasta por binário de teste, refeita a cada execução.
            let pasta = Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(concat!("modelo-", env!("CARGO_CRATE_NAME")));
            std::fs::create_dir_all(&pasta).unwrap();
            let reais = raiz().join("dados");
            let fixtures = raiz().join("tests/recursos/dados");
            let mut manifesto = csv::Writer::from_path(pasta.join(inicial::MANIFESTO)).unwrap();
            manifesto
                .write_record(["tabela", "arquivo", "versao", "fonte"])
                .unwrap();
            for (tabela, arquivo) in [
                ("ufs", reais.join("ufs.csv")),
                ("municipios", reais.join("municipios.csv")),
                ("paises", reais.join("paises.csv")),
                ("cfops", reais.join("cfops.csv")),
                ("ncms", fixtures.join("ncm.json")),
                ("webservices", reais.join("webservices.csv")),
                ("ibpt", fixtures.join("ibpt")),
                ("cclass_trib", reais.join("cclass_trib.csv")),
                ("aliquotas_ibscbs", reais.join("aliquotas_ibscbs.csv")),
                ("servicos_nacionais", reais.join("servicos_nacionais.csv")),
            ] {
                manifesto
                    .write_record([tabela, arquivo.to_str().unwrap(), "teste", "teste"])
                    .unwrap();
            }
            manifesto.flush().unwrap();
            let saida = pasta.join("modelo.db");
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(inicial::preparar(&pasta, &saida, true))
                .unwrap();
            saida
        })
        .join()
        .unwrap()
    })
}

/// Banco com as tabelas de referência em `dir/banco.db`.
pub async fn banco_referencia(dir: &Path) -> SqlitePool {
    dfe_api::db::inicial::garantir(&dir.join("banco.db"), modelo())
        .await
        .unwrap()
}
