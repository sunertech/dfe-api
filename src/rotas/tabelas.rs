//! Tabelas de referência (`docs/endpoints.md` §7): versões, importação de uma tabela e
//! atualização por pacote (banco inicial mais novo).

use std::path::PathBuf;

use axum::Json;
use axum::extract::{Multipart, Path, State};
use serde::Serialize;

use crate::db::inicial::{self, Atualizacao, ErroInicial};
use crate::db::referencia::{self, Arquivo, ErroImportacao, Opcoes, Resumo, Tabela};
use crate::erro::{ErroApi, ErroCampo};
use crate::estado::AppState;

/// Limite do corpo de `POST /v1/tabelas/{tabela}/importar` (o IBPT de várias UFs passa de
/// 50 MB).
pub const LIMITE_IMPORTACAO: usize = 128 * 1024 * 1024;

/// Limite do corpo de `POST /v1/tabelas/atualizar` (o banco inicial tem ~65 MB).
pub const LIMITE_PACOTE: usize = 512 * 1024 * 1024;

/// Uma tabela em `GET /v1/tabelas`.
#[derive(Debug, Serialize)]
pub struct SituacaoTabela {
    /// Tabela.
    pub tabela: &'static str,
    /// Versão (`null` = nunca importada).
    pub versao: Option<String>,
    /// Fonte.
    pub fonte: Option<String>,
    /// Registros.
    pub registros: i64,
    /// Data da importação (UTC).
    pub importado_em: Option<String>,
}

/// `GET /v1/tabelas`: todas as tabelas de referência, importadas ou não.
pub async fn listar(State(estado): State<AppState>) -> Result<Json<Vec<SituacaoTabela>>, ErroApi> {
    let versoes = referencia::versoes(&estado.pool)
        .await
        .map_err(|e| ErroApi::Interno(e.to_string()))?;
    Ok(Json(
        Tabela::TODAS
            .into_iter()
            .map(|t| {
                let v = versoes.iter().find(|v| v.tabela == t.nome());
                SituacaoTabela {
                    tabela: t.nome(),
                    versao: v.map(|v| v.versao.clone()),
                    fonte: v.and_then(|v| v.fonte.clone()),
                    registros: v.map_or(0, |v| v.registros),
                    importado_em: v.map(|v| v.importado_em.clone()),
                }
            })
            .collect(),
    ))
}

/// `POST /v1/tabelas/{tabela}/importar`: `multipart` com um ou mais `arquivo` e, opcionais,
/// `versao`, `fonte` e `uf` (IBPT).
pub async fn importar(
    State(estado): State<AppState>,
    Path(tabela): Path<String>,
    mut multipart: Multipart,
) -> Result<Json<Resumo>, ErroApi> {
    let tabela = Tabela::de_nome(&tabela)
        .ok_or_else(|| ErroApi::NaoEncontrado(format!("tabela desconhecida: {tabela}")))?;
    let mut arquivos = Vec::new();
    let mut opcoes = Opcoes::default();
    while let Some(campo) = multipart.next_field().await.map_err(erro_multipart)? {
        let nome = campo.name().unwrap_or_default().to_string();
        match nome.as_str() {
            "arquivo" => {
                let arquivo = campo.file_name().unwrap_or("arquivo").to_string();
                let conteudo = campo.bytes().await.map_err(erro_multipart)?;
                arquivos.push(Arquivo {
                    nome: arquivo,
                    conteudo: conteudo.to_vec(),
                });
            }
            "versao" => opcoes.versao = Some(campo.text().await.map_err(erro_multipart)?),
            "fonte" => opcoes.fonte = Some(campo.text().await.map_err(erro_multipart)?),
            "uf" => opcoes.uf = Some(campo.text().await.map_err(erro_multipart)?),
            _ => {}
        }
    }
    let resumo = referencia::importar(&estado.pool, tabela, &arquivos, &opcoes)
        .await
        .map_err(|e| match e {
            ErroImportacao::TabelaDesconhecida(t) => {
                ErroApi::NaoEncontrado(format!("tabela desconhecida: {t}"))
            }
            ErroImportacao::Conteudo(problemas) => ErroApi::validacao(
                problemas
                    .into_iter()
                    .map(|p| ErroCampo::new(p.local, p.mensagem))
                    .collect(),
            ),
            ErroImportacao::EmUso(m) => ErroApi::Conflito(m),
            ErroImportacao::Banco(e) => ErroApi::Interno(e.to_string()),
        })?;
    estado.referencia_mudou();
    tracing::info!(
        tabela = resumo.tabela,
        versao = %resumo.versao,
        registros = resumo.registros,
        "tabela de referência importada"
    );
    Ok(Json(resumo))
}

/// `POST /v1/tabelas/atualizar`: `multipart` com o `arquivo` do pacote (`.db`).
pub async fn atualizar(
    State(estado): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<Vec<Atualizacao>>, ErroApi> {
    let mut pacote = None;
    while let Some(campo) = multipart.next_field().await.map_err(erro_multipart)? {
        if campo.name() == Some("arquivo") {
            pacote = Some(campo.bytes().await.map_err(erro_multipart)?);
        }
    }
    let pacote = pacote.ok_or_else(|| {
        ErroApi::validacao(vec![ErroCampo::new("arquivo", "envie o pacote (.db)")])
    })?;

    let temporario = Temporario::novo(&estado.config.storage.join("tmp"), "pacote", "db")
        .map_err(|e| ErroApi::Interno(e.to_string()))?;
    std::fs::write(&temporario.0, &pacote).map_err(|e| ErroApi::Interno(e.to_string()))?;
    let atualizadas = inicial::atualizar_referencia(&estado.pool, &temporario.0)
        .await
        .map_err(|e| match e {
            ErroInicial::Incompativel(m) => ErroApi::validacao(vec![ErroCampo::new("arquivo", m)]),
            ErroInicial::Danificado(_, m) => ErroApi::validacao(vec![ErroCampo::new(
                "arquivo",
                format!("pacote danificado: {m}"),
            )]),
            ErroInicial::Sqlx(e) if e.as_database_error().is_some() => {
                ErroApi::validacao(vec![ErroCampo::new(
                    "arquivo",
                    format!("pacote inválido: {e}"),
                )])
            }
            ErroInicial::EmUso(m) => ErroApi::Conflito(m),
            outro => ErroApi::Interno(outro.to_string()),
        })?;
    if !atualizadas.is_empty() {
        estado.referencia_mudou();
    }
    for a in &atualizadas {
        tracing::info!(
            tabela = a.tabela,
            versao = %a.versao,
            "tabela de referência atualizada por pacote"
        );
    }
    Ok(Json(atualizadas))
}

fn erro_multipart(e: axum::extract::multipart::MultipartError) -> ErroApi {
    ErroApi::validacao(vec![ErroCampo::new("multipart", e.body_text())])
}

/// Arquivo temporário apagado ao sair de escopo.
struct Temporario(PathBuf);

impl Temporario {
    fn novo(pasta: &std::path::Path, prefixo: &str, extensao: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(pasta)?;
        let mut sufixo = [0u8; 8];
        rand::fill(&mut sufixo);
        let sufixo: String = sufixo.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self(pasta.join(format!("{prefixo}-{sufixo}.{extensao}"))))
    }
}

impl Drop for Temporario {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
