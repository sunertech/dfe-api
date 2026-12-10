//! Serviço do Windows (F10): instalação, remoção e execução.
//!
//! O serviço inicia com a máquina, reinicia sozinho quando falha e roda na conta virtual
//! `NT SERVICE\dfe-api`, que não tem senha nem privilégios de administrador.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::config::Config;
use crate::db::inicial;
use crate::{logs, servidor};

/// Nome do serviço.
pub const NOME: &str = "dfe-api";
/// Conta em que o serviço roda (criada pelo Windows junto com ele).
pub const CONTA: &str = r"NT SERVICE\dfe-api";
/// Subcomando com que o Windows inicia o serviço.
pub const COMANDO: &str = "servico";

/// Quanto o serviço pode levar para subir (a 1ª vez copia o banco inicial) ou parar.
const ESPERA: Duration = Duration::from_secs(60);
/// Espera antes de reiniciar depois da 1ª, da 2ª e das demais falhas seguidas.
const REINICIO_S: [u64; 3] = [5, 30, 60];
/// Tempo sem falhas que zera a contagem.
const SEM_FALHAS: Duration = Duration::from_secs(24 * 60 * 60);

const ACESSO_NEGADO: i32 = 5;
const SERVICO_INEXISTENTE: i32 = 1060;
const FORA_DO_SERVICO: i32 = 1063;

/// Erro na instalação ou na execução do serviço.
#[derive(Debug, thiserror::Error)]
pub enum ErroServico {
    /// O comando precisa de privilégios de administrador.
    #[error("abra o terminal como administrador e repita o comando")]
    SemPermissao,
    /// `dfe-api servico` fora do gerenciador de serviços.
    #[error("este comando é só para o Windows: use instalar-servico, ou servir para o terminal")]
    ForaDoServico,
    /// O serviço não está instalado.
    #[error("o serviço {NOME} não está instalado")]
    NaoInstalado,
    /// Falha do gerenciador de serviços.
    #[error("gerenciador de serviços: {0}")]
    Windows(io::Error),
    /// Outro problema, já descrito.
    #[error("{0}")]
    Outro(String),
}

impl From<windows_service::Error> for ErroServico {
    fn from(erro: windows_service::Error) -> Self {
        match erro {
            windows_service::Error::Winapi(e) => match e.raw_os_error() {
                Some(ACESSO_NEGADO) => Self::SemPermissao,
                Some(SERVICO_INEXISTENTE) => Self::NaoInstalado,
                Some(FORA_DO_SERVICO) => Self::ForaDoServico,
                _ => Self::Windows(e),
            },
            outro => Self::Outro(outro.to_string()),
        }
    }
}

fn outro(contexto: impl Display, erro: impl Display) -> ErroServico {
    ErroServico::Outro(format!("{contexto}: {erro}"))
}

// ───────────────────────────── execução ─────────────────────────────

define_windows_service!(entrada, principal);

/// Atende o gerenciador de serviços até ele mandar parar.
pub fn executar() -> Result<(), ErroServico> {
    Ok(service_dispatcher::start(NOME, entrada)?)
}

fn principal(_argumentos: Vec<OsString>) {
    // Sem o gerenciador de serviços não há a quem responder.
    if let Err(erro) = atender() {
        tracing::error!(%erro, "o serviço perdeu o contato com o Windows");
    }
}

fn atender() -> windows_service::Result<()> {
    let parar = Arc::new(Notify::new());
    let aviso = parar.clone();
    let windows = service_control_handler::register(NOME, move |controle| match controle {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            aviso.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    windows.set_service_status(situacao(ServiceState::StartPending, 0))?;
    let resultado = rodar(
        move || drop(windows.set_service_status(situacao(ServiceState::Running, 0))),
        async move {
            parar.notified().await;
            drop(windows.set_service_status(situacao(ServiceState::StopPending, 0)));
        },
    );
    // Com código diferente de zero, o Windows reinicia o serviço.
    let codigo = u32::from(resultado.is_err());
    windows.set_service_status(situacao(ServiceState::Stopped, codigo))
}

/// O servidor, com o log no arquivo.
fn rodar(
    pronto: impl FnOnce(),
    parada: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Box<dyn Error>> {
    let config = Config::carregar()?;
    let _guarda = logs::iniciar(&config)?;
    let resultado = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(servidor::servir(config, pronto, parada));
    if let Err(erro) = &resultado {
        tracing::error!(%erro, "dfe-api encerrado por erro");
    }
    resultado
}

/// Situação informada ao Windows.
fn situacao(estado: ServiceState, codigo: u32) -> ServiceStatus {
    let transitorio = matches!(
        estado,
        ServiceState::StartPending | ServiceState::StopPending
    );
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: estado,
        controls_accepted: if estado == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: match codigo {
            0 => ServiceExitCode::NO_ERROR,
            c => ServiceExitCode::ServiceSpecific(c),
        },
        checkpoint: 0,
        wait_hint: if transitorio { ESPERA } else { Duration::ZERO },
        process_id: None,
    }
}

// ──────────────────────────── instalação ────────────────────────────

/// Instala (ou atualiza) o serviço, restringe o acesso ao `.env` e ao `storage/` e o inicia.
/// Devolve os avisos para quem instalou.
pub fn instalar(iniciar: bool) -> Result<Vec<String>, ErroServico> {
    let config = Config::carregar().map_err(|e| ErroServico::Outro(e.to_string()))?;
    let exe = std::env::current_exe().map_err(|e| outro("executável", e))?;
    // Tudo o que pode dar errado sem ter mudado nada vem antes.
    conferir(&config)?;
    conferir_banco(&config)?;
    let gerente = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let info = descricao(&exe);
    let servico = match abrir(&gerente) {
        Ok(servico) => {
            parar(&servico)?;
            servico.change_config(&info)?;
            servico
        }
        Err(ErroServico::NaoInstalado) => gerente.create_service(&info, acessos())?,
        Err(erro) => return Err(erro),
    };
    servico.set_description("Emissão de NFC-e, NF-e e NFS-e para o PDV.")?;
    servico.update_failure_actions(ao_falhar())?;
    // Também quando o serviço para avisando o erro, e não só quando o processo cai.
    servico.set_failure_actions_on_non_crash_failures(true)?;

    let mut avisos = proteger(&config, CONTA)?;
    for arquivo in [&exe, &config.banco_inicial] {
        if arquivo.exists() {
            icacls(arquivo, &["/grant", &format!("{CONTA}:RX")])?;
        }
    }
    let programas = std::env::var_os("ProgramFiles").map(PathBuf::from);
    if !programas.is_some_and(|p| exe.starts_with(p)) {
        avisos.push(format!(
            "o executável está fora de Arquivos de Programas: confira se só administradores \
             podem alterar {}",
            config.base.display()
        ));
    }
    if iniciar {
        servico.start::<&OsStr>(&[])?;
        if esperar(&servico, ServiceState::Running)? != ServiceState::Running {
            return Err(ErroServico::Outro(format!(
                "o serviço foi instalado, mas não subiu: veja o log em {} ou rode `dfe-api servir` \
                 num terminal de administrador",
                config.logs.display()
            )));
        }
    }
    Ok(avisos)
}

/// Para e remove o serviço. O `.env` e os dados ficam onde estão.
pub fn desinstalar() -> Result<(), ErroServico> {
    let gerente = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let servico = abrir(&gerente)?;
    parar(&servico)?;
    Ok(servico.delete()?)
}

fn acessos() -> ServiceAccess {
    ServiceAccess::QUERY_STATUS
        | ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::DELETE
}

fn abrir(gerente: &ServiceManager) -> Result<Service, ErroServico> {
    Ok(gerente.open_service(NOME, acessos())?)
}

/// O serviço como fica registrado no Windows.
pub fn descricao(exe: &Path) -> ServiceInfo {
    ServiceInfo {
        name: NOME.into(),
        display_name: "DFe-API".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.into(),
        launch_arguments: vec![COMANDO.into()],
        dependencies: vec![],
        account_name: Some(CONTA.into()),
        account_password: None,
    }
}

/// O que o Windows faz quando o serviço falha: reinicia sempre.
pub fn ao_falhar() -> ServiceFailureActions {
    let reiniciar = |s| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(s),
    };
    ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(SEM_FALHAS),
        reboot_msg: None,
        command: None,
        // A última ação vale para as falhas seguintes.
        actions: Some(REINICIO_S.map(reiniciar).to_vec()),
    }
}

fn parar(servico: &Service) -> Result<(), ErroServico> {
    if servico.query_status()?.current_state == ServiceState::Stopped {
        return Ok(());
    }
    servico.stop()?;
    if esperar(servico, ServiceState::Stopped)? != ServiceState::Stopped {
        return Err(ErroServico::Outro(format!(
            "o serviço {NOME} não parou: tente de novo daqui a pouco"
        )));
    }
    Ok(())
}

/// Espera o estado pedido (ou a parada, ou o fim da paciência) e devolve o estado atual.
fn esperar(servico: &Service, desejado: ServiceState) -> Result<ServiceState, ErroServico> {
    let limite = Instant::now() + ESPERA;
    loop {
        let atual = servico.query_status()?.current_state;
        if atual == desejado || atual == ServiceState::Stopped || Instant::now() > limite {
            return Ok(atual);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

// ────────────────────────────── acessos ──────────────────────────────

const SISTEMA: &str = "*S-1-5-18";
const ADMINISTRADORES: &str = "*S-1-5-32-544";

/// Confere se dá para restringir o acesso sem prejudicar o resto da máquina.
pub fn conferir(config: &Config) -> Result<(), ErroServico> {
    let env = config.base.join(".env");
    if !env.is_file() {
        return Err(ErroServico::Outro(format!(
            "crie o {} (veja o .env.example): o serviço não enxerga as variáveis do terminal",
            env.display()
        )));
    }
    let criar = |pasta: &Path| std::fs::create_dir_all(pasta);
    let real = criar(&config.storage)
        .and_then(|()| config.storage.canonicalize())
        .map_err(|e| outro(config.storage.display(), e))?;
    // O acesso à pasta fica só com o serviço e os administradores: não pode ser uma pasta de
    // que outros programas dependem, nem conter uma.
    let usadas = ["SystemRoot", "ProgramFiles", "ProgramData", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain([config.base.clone()])
        .filter_map(|p| p.canonicalize().ok());
    let mut usadas = usadas.filter(|usada| usada.starts_with(&real));
    if real.parent().is_none() || usadas.next().is_some() {
        return Err(ErroServico::Outro(format!(
            "DFE_STORAGE precisa ser uma pasta só do dfe-api, não {}",
            config.storage.display()
        )));
    }
    Ok(())
}

/// Confere se o serviço vai conseguir abrir o banco, ou criá-lo do banco inicial.
pub fn conferir_banco(config: &Config) -> Result<(), ErroServico> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ErroServico::Outro(e.to_string()))?
        .block_on(inicial::conferir(&config.banco, &config.banco_inicial))
        .map_err(|e| ErroServico::Outro(e.to_string()))
}

/// Deixa o `.env` e o `storage/` só para o serviço (`conta`), o sistema e os administradores.
/// Devolve os avisos.
pub fn proteger(config: &Config, conta: &str) -> Result<Vec<String>, ErroServico> {
    conferir(config)?;
    restringir(&config.base.join(".env"), conta, "", "R")?;
    restringir(&config.storage, conta, "(OI)(CI)", "M")?;

    let mut avisos = Vec::new();
    let pasta_do_banco = config.banco.parent().unwrap_or(&config.base);
    for pasta in [pasta_do_banco, &config.backups, &config.logs] {
        if pasta.starts_with(&config.storage) {
            continue;
        }
        // Pode ser de outros programas: só acrescenta o acesso do serviço.
        std::fs::create_dir_all(pasta).map_err(|e| outro(pasta.display(), e))?;
        icacls(pasta, &["/grant", &format!("{conta}:(OI)(CI)M")])?;
        avisos.push(format!(
            "{} fica fora do storage: o acesso de outras pessoas não foi restringido",
            pasta.display()
        ));
    }
    Ok(avisos)
}

/// Troca os acessos de um arquivo ou pasta, sem herdar os da pasta de cima.
fn restringir(alvo: &Path, conta: &str, heranca: &str, permissao: &str) -> Result<(), ErroServico> {
    // Antes, tira os acessos dados um a um, que a troca não alcança.
    if alvo.is_dir() {
        icacls(alvo, &["/reset", "/T"])?;
    } else {
        // Num arquivo, o /T alcançaria os de mesmo nome nas subpastas.
        icacls(alvo, &["/reset"])?;
    }
    icacls(
        alvo,
        &[
            "/inheritance:r",
            "/grant:r",
            &format!("{SISTEMA}:{heranca}F"),
            &format!("{ADMINISTRADORES}:{heranca}F"),
            &format!("{conta}:{heranca}{permissao}"),
        ],
    )
}

fn icacls(alvo: &Path, argumentos: &[&str]) -> Result<(), ErroServico> {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let saida = Command::new(Path::new(&windows).join(r"System32\icacls.exe"))
        .arg(alvo)
        .args(argumentos)
        .arg("/Q")
        .output()
        .map_err(|e| outro("icacls", e))?;
    if saida.status.success() {
        return Ok(());
    }
    let erro = String::from_utf8_lossy(&saida.stderr);
    Err(outro(
        format!("acesso a {}", alvo.display()),
        erro.trim().lines().next().unwrap_or("o icacls falhou"),
    ))
}
