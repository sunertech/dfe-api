//! Backup do banco: cópia íntegra (`VACUUM INTO`), feita com o servidor no ar. Os segredos
//! saem cifrados como estão no banco; sem a `DFE_CHAVE_MESTRA` não se leem.

use std::io;
use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;
use serde::Serialize;

use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::{self, Instante};

const PREFIXO: &str = "banco-";
const SUFIXO: &str = ".db";
/// Data e hora (no fuso configurado) no nome.
const FORMATO: &str = "%Y%m%d-%H%M%S";

/// Backup guardado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Backup {
    /// Nome do arquivo.
    pub nome: String,
    /// Tamanho.
    pub bytes: u64,
    /// Quando foi feito.
    pub criado_em: Instante,
}

/// Quando o backup foi feito, pelo nome; `None` se o nome não é de um backup.
fn data_do_nome(nome: &str) -> Option<Instante> {
    let miolo = nome.strip_prefix(PREFIXO)?.strip_suffix(SUFIXO)?;
    let data = NaiveDateTime::parse_from_str(miolo, FORMATO).ok()?;
    // O nome tem de ser exatamente o que geramos (nada de caminhos).
    if data.format(FORMATO).to_string() != miolo {
        return None;
    }
    let local = data.and_local_timezone(tempo::fuso()).single()?;
    Some(Instante(local.to_utc()))
}

/// Faz um backup agora.
pub async fn fazer(estado: &AppState) -> Result<Backup, ErroApi> {
    let _trava = estado
        .travas
        .tentar(Trava::Backup)
        .ok_or_else(|| ErroApi::Ocupado("já há um backup em andamento".into()))?;
    let interno = |e: io::Error| ErroApi::Interno(format!("backup: {e}"));
    let pasta = &estado.config.backups;
    std::fs::create_dir_all(pasta).map_err(interno)?;
    let agora = estado.agora().with_timezone(&tempo::fuso());
    let nome = format!("{PREFIXO}{}{SUFIXO}", agora.format(FORMATO));
    let destino = pasta.join(&nome);
    if destino.exists() {
        return Err(ErroApi::Ocupado("já há um backup deste instante".into()));
    }
    // Só ganha o nome definitivo quando está inteiro.
    let parcial = pasta.join(format!("{nome}.parcial"));
    let _ = std::fs::remove_file(&parcial);
    let copiado = sqlx::query("VACUUM INTO ?")
        .bind(parcial.to_string_lossy().into_owned())
        .execute(&estado.pool)
        .await;
    if let Err(erro) = copiado {
        let _ = std::fs::remove_file(&parcial);
        return Err(erro.into());
    }
    let bytes = concluir(&parcial, &destino).map_err(interno)?;
    tracing::info!(%nome, bytes, "backup feito");
    Ok(Backup {
        nome,
        bytes,
        criado_em: Instante(agora.to_utc()),
    })
}

/// Força a gravação em disco e dá o nome definitivo.
fn concluir(parcial: &Path, destino: &Path) -> io::Result<u64> {
    let arquivo = std::fs::OpenOptions::new().write(true).open(parcial)?;
    arquivo.sync_all()?;
    let bytes = arquivo.metadata()?.len();
    drop(arquivo);
    std::fs::rename(parcial, destino)?;
    Ok(bytes)
}

/// Backups guardados, do mais novo para o mais antigo.
pub fn listar(estado: &AppState) -> Result<Vec<Backup>, ErroApi> {
    let interno = |e: io::Error| ErroApi::Interno(format!("backup: {e}"));
    let pasta = match std::fs::read_dir(&estado.config.backups) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(interno(e)),
    };
    let mut backups = Vec::new();
    for arquivo in pasta {
        let arquivo = arquivo.map_err(interno)?;
        let nome = arquivo.file_name().to_string_lossy().into_owned();
        if let Some(criado_em) = data_do_nome(&nome) {
            backups.push(Backup {
                nome,
                bytes: arquivo.metadata().map_err(interno)?.len(),
                criado_em,
            });
        }
    }
    backups.sort_by(|a, b| b.nome.cmp(&a.nome));
    Ok(backups)
}

/// Caminho de um backup. `404` se o nome não é de um backup guardado.
pub fn caminho(estado: &AppState, nome: &str) -> Result<PathBuf, ErroApi> {
    let caminho = estado.config.backups.join(nome);
    if data_do_nome(nome).is_none() || !caminho.is_file() {
        return Err(ErroApi::NaoEncontrado(format!("não há o backup {nome}")));
    }
    Ok(caminho)
}

/// Apaga os backups que passam da quantidade configurada.
pub fn apagar_antigos(estado: &AppState) -> Result<(), ErroApi> {
    let manter = usize::try_from(estado.configuracoes().backup.manter).unwrap_or(usize::MAX);
    for antigo in listar(estado)?.into_iter().skip(manter) {
        let caminho = estado.config.backups.join(&antigo.nome);
        match std::fs::remove_file(caminho) {
            Ok(()) => tracing::info!(nome = %antigo.nome, "backup antigo apagado"),
            Err(erro) => tracing::warn!(nome = %antigo.nome, %erro, "backup antigo não apagado"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::data_do_nome;

    #[test]
    fn so_aceita_nome_de_backup() {
        assert!(data_do_nome("banco-20261209-030000.db").is_some());
        for nome in [
            "banco.db",
            "banco-20261309-030000.db",
            "banco-20261209-030000.db.parcial",
            "../banco-20261209-030000.db",
            "banco-../../20261209-030000.db",
            "banco-+2026129-030000.db",
        ] {
            assert!(data_do_nome(nome).is_none(), "{nome}");
        }
    }
}
