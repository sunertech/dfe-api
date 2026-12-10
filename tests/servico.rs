//! F10: serviço do Windows. A instalação em si precisa de administrador e mexe na máquina, então
//! fica de fora: aqui vão o que ela registra, os acessos aos arquivos e a execução.
#![cfg(windows)]

mod comum;

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use dfe_api::servico::{self, ErroServico};
use tempfile::TempDir;
use windows_service::service::{ServiceActionType, ServiceFailureResetPeriod, ServiceStartType};

/// Conta de teste (Serviço Local): a do dfe-api só existe depois da instalação.
const CONTA: &str = "*S-1-5-19";

/// Pasta de instalação com `.env` e um banco.
fn instalacao() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".env"), "DFE_TOKEN=segredo").unwrap();
    let banco = dir.path().join("storage/db");
    fs::create_dir_all(&banco).unwrap();
    fs::write(banco.join("banco.db"), "dados").unwrap();
    dir
}

fn icacls<I: AsRef<OsStr>>(alvo: &Path, argumentos: &[I]) {
    let saida = Command::new("icacls").arg(alvo).args(argumentos).output();
    let saida = saida.unwrap();
    assert!(saida.status.success(), "{saida:?}");
}

/// Acessos em SDDL, que não depende do idioma do Windows.
fn acessos(alvo: &Path) -> String {
    let dir = tempfile::tempdir().unwrap();
    let arquivo = dir.path().join("acessos.txt");
    icacls(alvo, &[OsStr::new("/save"), arquivo.as_os_str()]);
    let bytes = fs::read(arquivo).unwrap();
    let (texto, _, _) = encoding_rs::UTF_16LE.decode(&bytes);
    texto.lines().nth(1).unwrap().to_string()
}

/// Os acessos, um a um, e se a herança foi cortada.
fn lista(sddl: &str) -> (bool, Vec<&str>) {
    let (cabeca, resto) = sddl.split_once('(').unwrap();
    let mut itens: Vec<&str> = resto.trim_end_matches(')').split(")(").collect();
    itens.sort_unstable();
    (cabeca.contains('P'), itens)
}

#[test]
fn acesso_so_do_servico_e_dos_administradores() {
    let dir = instalacao();
    let config = comum::config(dir.path(), &[]);
    let env = dir.path().join(".env");
    // Um acesso dado à parte não sobrevive.
    icacls(&env, &["/grant", "*S-1-1-0:F"]);
    icacls(&config.banco, &["/grant", "*S-1-1-0:F"]);

    // Repetir não muda nada.
    for _ in 0..2 {
        let resultado = servico::proteger(&config, CONTA);
        let (do_env, do_storage) = (acessos(&env), acessos(&config.storage));
        // Sem isto, o teste não consegue olhar dentro da pasta nem apagá-la.
        icacls(&config.storage, &["/reset"]);
        icacls(&config.storage, &["/reset", "/T"]);
        icacls(&env, &["/reset"]);
        assert_eq!(resultado.unwrap(), Vec::<String>::new());
        let esperado = vec!["A;;FA;;;BA", "A;;FA;;;SY", "A;;FR;;;LS"];
        assert_eq!(lista(&do_env), (true, esperado));
        let esperado = vec!["A;OICI;0x1301bf;;;LS", "A;OICI;FA;;;BA", "A;OICI;FA;;;SY"];
        assert_eq!(lista(&do_storage), (true, esperado));
        assert!(!acessos(&config.banco).contains(";WD)"));
    }
}

#[test]
fn arquivos_do_storage_herdam_o_acesso() {
    let dir = instalacao();
    let config = comum::config(dir.path(), &[]);
    servico::proteger(&config, CONTA).unwrap();
    // Quem roda o teste é dono dos arquivos: ainda pode devolver o acesso a si.
    let lido = fs::read(&config.banco);
    icacls(&config.storage, &["/reset"]);
    icacls(&config.storage, &["/reset", "/T"]);
    icacls(&dir.path().join(".env"), &["/reset"]);
    // Um terminal de administrador continua lendo.
    if let Err(erro) = lido {
        assert_eq!(erro.kind(), std::io::ErrorKind::PermissionDenied);
    }
    assert_eq!(fs::read_to_string(&config.banco).unwrap(), "dados");
}

#[test]
fn pasta_fora_do_storage_so_ganha_acesso() {
    let dir = instalacao();
    let backups = tempfile::tempdir().unwrap();
    let caminho = backups.path().join("copias");
    let config = comum::config(dir.path(), &[("DFE_BACKUPS", caminho.to_str().unwrap())]);
    let resultado = servico::proteger(&config, CONTA);
    icacls(&config.storage, &["/reset"]);
    icacls(&config.storage, &["/reset", "/T"]);
    icacls(&dir.path().join(".env"), &["/reset"]);
    let avisos = resultado.unwrap();
    assert_eq!(avisos.len(), 1);
    assert!(avisos[0].contains("copias"), "{avisos:?}");
    let sddl = acessos(&caminho);
    let (cortada, itens) = lista(&sddl);
    assert!(!cortada);
    assert!(itens.contains(&"A;OICI;0x1301bf;;;LS"), "{sddl}");
    assert!(itens.len() > 1);
}

#[test]
fn recusa_pasta_de_outros_programas() {
    let dir = instalacao();
    let antes = acessos(dir.path());
    let acima = dir.path().parent().unwrap().to_str().unwrap().to_string();
    let windows = std::env::var("SystemRoot").unwrap();
    for storage in [".", "..", acima.as_str(), windows.as_str(), r"C:\"] {
        let config = comum::config(dir.path(), &[("DFE_STORAGE", storage)]);
        for resultado in [
            servico::conferir(&config),
            servico::proteger(&config, CONTA).map(drop),
        ] {
            let erro = resultado.unwrap_err().to_string();
            assert!(erro.contains("DFE_STORAGE"), "{storage}: {erro}");
        }
    }
    assert_eq!(acessos(dir.path()), antes);

    fs::remove_file(dir.path().join(".env")).unwrap();
    let erro = servico::conferir(&comum::config(dir.path(), &[])).unwrap_err();
    assert!(erro.to_string().contains(".env"), "{erro}");
}

#[test]
fn recusa_banco_que_nao_serve() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = comum::config(dir.path(), &[]);
    let erro = servico::conferir_banco(&config).unwrap_err().to_string();
    assert!(erro.contains("preparar-banco"), "{erro}");

    runtime.block_on(async {
        let pool = dfe_api::db::criar(&config.banco).await.unwrap();
        dfe_api::db::migrar(&pool).await.unwrap();
        pool.close().await;
    });
    servico::conferir_banco(&config).unwrap();

    runtime.block_on(async {
        let pool = dfe_api::db::abrir(&config.banco).await.unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET checksum = x'01' WHERE version = 1")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    });
    let erro = servico::conferir_banco(&config).unwrap_err().to_string();
    assert!(erro.contains("outra versão da migração 1"), "{erro}");
}

#[test]
fn inicia_com_a_maquina_e_reinicia_ao_falhar() {
    let info = servico::descricao(Path::new(r"C:\Program Files\dfe-api\dfe-api.exe"));
    assert_eq!(info.start_type, ServiceStartType::AutoStart);
    assert_eq!(info.launch_arguments, ["servico"]);
    // Conta virtual: sem senha e sem privilégio de administrador.
    assert_eq!(info.account_name.unwrap(), r"NT SERVICE\dfe-api");
    assert_eq!(info.account_password, None);

    let falha = servico::ao_falhar();
    let acoes = falha.actions.unwrap();
    let esperas: Vec<Duration> = acoes.iter().map(|a| a.delay).collect();
    assert_eq!(esperas, [5, 30, 60].map(Duration::from_secs));
    assert!(
        acoes
            .iter()
            .all(|a| a.action_type == ServiceActionType::Restart)
    );
    assert_eq!(
        falha.reset_period,
        ServiceFailureResetPeriod::After(Duration::from_secs(86_400))
    );
}

#[test]
fn erros_do_windows_explicados() {
    let erro = |codigo| {
        let io = std::io::Error::from_raw_os_error(codigo);
        ErroServico::from(windows_service::Error::Winapi(io)).to_string()
    };
    assert!(erro(5).contains("administrador"), "{}", erro(5));
    assert!(erro(1060).contains("não está instalado"));
    assert!(erro(1072).contains("1072"));
}

#[test]
fn servico_so_roda_pelo_windows() {
    assert!(matches!(
        servico::executar(),
        Err(ErroServico::ForaDoServico)
    ));
    let saida = Command::new(env!("CARGO_BIN_EXE_dfe-api"))
        .arg("servico")
        .output()
        .unwrap();
    assert!(!saida.status.success());
    let erro = String::from_utf8_lossy(&saida.stderr);
    assert!(erro.contains("só para o Windows"), "{erro}");
}
