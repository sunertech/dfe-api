//! Exportação dos XMLs para o contador: um ZIP com as notas, os eventos e as inutilizações do
//! período. Cada XML é conferido com o `sha256` gravado.

use std::fs::File;
use std::io::{self, Seek, Write};

use chrono::NaiveDate;
use serde::Deserialize;
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};
use tokio::sync::mpsc;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::alertas;
use crate::db::compressao;
use crate::db::repositorio::alertas::Severidade;
use crate::db::repositorio::vendas::filtrar_periodo;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::texto::sha256;

/// O que exportar.
#[derive(Debug, Clone, Deserialize)]
pub struct FiltroExportacao {
    /// Do dia.
    pub de: NaiveDate,
    /// Até o dia (inclusive).
    pub ate: NaiveDate,
    /// Modelo.
    pub modelo: Option<Modelo>,
    /// Emitente.
    pub emitente_id: Option<i64>,
}

impl FiltroExportacao {
    /// `400` se o período está invertido.
    pub fn validar(&self) -> Result<(), ErroApi> {
        if self.de > self.ate {
            return Err(ErroApi::campo("ate", "anterior a \"de\""));
        }
        Ok(())
    }

    fn condicoes(&self, q: &mut QueryBuilder<Sqlite>, modelo: &'static str, data: &'static str) {
        if let Some(m) = self.modelo {
            q.push(" AND ").push(modelo).push(" = ").push_bind(m);
        }
        if let Some(e) = self.emitente_id {
            q.push(" AND e.id = ").push_bind(e);
        }
        filtrar_periodo(q, data, Some(self.de), Some(self.ate));
    }
}

/// XML a exportar.
#[derive(Debug, FromRow)]
struct Entrada {
    id: i64,
    caminho: String,
}

/// Nota do período que não entra por não ter XML autorizado.
#[derive(Debug, FromRow)]
struct Pendente {
    modelo: Modelo,
    serie: i64,
    numero: i64,
    situacao: String,
}

/// Gera o ZIP num arquivo temporário, apagado quando ele é fechado.
pub async fn gerar(estado: &AppState, filtro: &FiltroExportacao) -> Result<File, ErroApi> {
    filtro.validar()?;
    let interno = |e: io::Error| ErroApi::Interno(format!("exportação: {e}"));
    let pasta = estado.config.storage.join("exportacoes");
    std::fs::create_dir_all(&pasta).map_err(interno)?;
    let arquivo = tempfile::tempfile_in(&pasta).map_err(interno)?;

    let notas = entradas_de_notas(&estado.pool, filtro).await?;
    let eventos = entradas_de_eventos(&estado.pool, filtro).await?;
    let inutilizacoes = entradas_de_inutilizacoes(&estado.pool, filtro).await?;
    let mut relatorio = format!(
        "Exportação de XMLs\r\nPeríodo: {} a {}\r\n\r\nNotas: {}\r\nEventos: {}\r\n\
         Inutilizações: {}\r\n",
        filtro.de.format("%d/%m/%Y"),
        filtro.ate.format("%d/%m/%Y"),
        notas.len(),
        eventos.len(),
        inutilizacoes.len()
    );
    let pendentes = pendentes(&estado.pool, filtro).await?;
    if !pendentes.is_empty() {
        relatorio.push_str("\r\nNotas do período ainda sem autorização:\r\n");
        for p in pendentes {
            relatorio.push_str(&format!(
                "  {} {}/{}: {}\r\n",
                p.modelo, p.serie, p.numero, p.situacao
            ));
        }
    }

    // O ZIP é escrito numa thread própria; o canal segura a leitura do banco.
    let (envio, mut recebimento) = mpsc::channel::<(String, Vec<u8>)>(32);
    let escrita = tokio::task::spawn_blocking(move || {
        let mut zip = ZipWriter::new(io::BufWriter::new(arquivo));
        while let Some((caminho, conteudo)) = recebimento.blocking_recv() {
            zip.start_file(caminho, SimpleFileOptions::default())?;
            zip.write_all(&conteudo)?;
        }
        let mut arquivo = zip.finish()?.into_inner().map_err(|e| e.into_error())?;
        arquivo.rewind()?;
        Ok::<_, io::Error>(arquivo)
    });
    let mut corrompidos = Vec::new();
    for entrada in notas.iter().chain(&eventos).chain(&inutilizacoes) {
        match ler(&estado.pool, entrada.id).await? {
            Ok(xml) => {
                if envio.send((entrada.caminho.clone(), xml)).await.is_err() {
                    break; // A escrita falhou: o erro vem dela.
                }
            }
            Err(motivo) => corrompidos.push(format!("{}: {motivo}", entrada.caminho)),
        }
    }
    if !corrompidos.is_empty() {
        let lista = corrompidos.join("\r\n  ");
        relatorio.push_str(&format!("\r\nXMLs danificados no banco:\r\n  {lista}\r\n"));
        let mensagem = format!("XMLs danificados no banco: {}", corrompidos.join("; "));
        let critico = Severidade::Critico;
        alertas::abrir(estado, "xml_danificado", critico, None, mensagem).await;
    }
    let _ = envio.send(("leia-me.txt".into(), relatorio.into())).await;
    drop(envio);
    escrita
        .await
        .map_err(|e| ErroApi::Interno(e.to_string()))?
        .map_err(interno)
}

async fn entradas_de_notas(
    pool: &SqlitePool,
    f: &FiltroExportacao,
) -> Result<Vec<Entrada>, ErroApi> {
    let mut q = QueryBuilder::new(
        "SELECT MAX(x.id) AS id, e.documento || '/' || n.modelo || '/' || n.chave
             || CASE n.modelo WHEN 'nfse' THEN '-nfse.xml' ELSE '-procNFe.xml' END AS caminho
         FROM xmls x JOIN notas n ON n.id = x.nota_id JOIN emitentes e ON e.id = n.emitente_id
         WHERE x.tipo IN ('autorizado', 'nfse')",
    );
    f.condicoes(&mut q, "n.modelo", "n.data_emissao");
    q.push(" GROUP BY n.id ORDER BY n.id");
    Ok(q.build_query_as().fetch_all(pool).await?)
}

async fn entradas_de_eventos(
    pool: &SqlitePool,
    f: &FiltroExportacao,
) -> Result<Vec<Entrada>, ErroApi> {
    let mut q = QueryBuilder::new(
        "SELECT MAX(x.id) AS id, e.documento || '/eventos/' || n.chave || '-' || v.tipo || '-'
             || v.sequencia || '-procEvento.xml' AS caminho
         FROM xmls x JOIN eventos_fiscais v ON v.id = x.evento_id
         JOIN notas n ON n.id = v.nota_id JOIN emitentes e ON e.id = n.emitente_id
         WHERE x.tipo = 'evento_processado'",
    );
    f.condicoes(&mut q, "n.modelo", "v.data_evento");
    q.push(" GROUP BY v.id ORDER BY v.id");
    Ok(q.build_query_as().fetch_all(pool).await?)
}

async fn entradas_de_inutilizacoes(
    pool: &SqlitePool,
    f: &FiltroExportacao,
) -> Result<Vec<Entrada>, ErroApi> {
    let mut q = QueryBuilder::new(
        "SELECT MAX(x.id) AS id, e.documento || '/inutilizacoes/' || i.modelo || '-' || i.serie
             || '-' || i.numero_inicial || '-' || i.numero_final || '-procInutNFe.xml' AS caminho
         FROM xmls x JOIN inutilizacoes i ON i.id = x.inutilizacao_id
         JOIN emitentes e ON e.id = i.emitente_id
         WHERE x.tipo = 'inutilizacao_processada'",
    );
    f.condicoes(&mut q, "i.modelo", "i.data_registro");
    q.push(" GROUP BY i.id ORDER BY i.id");
    Ok(q.build_query_as().fetch_all(pool).await?)
}

async fn pendentes(pool: &SqlitePool, f: &FiltroExportacao) -> Result<Vec<Pendente>, ErroApi> {
    let mut q = QueryBuilder::new(
        "SELECT n.modelo, n.serie, n.numero, n.situacao
         FROM notas n JOIN emitentes e ON e.id = n.emitente_id
         WHERE n.situacao IN
             ('criada', 'assinada', 'transmitindo', 'contingencia', 'incerta', 'rejeitada')",
    );
    f.condicoes(&mut q, "n.modelo", "n.data_emissao");
    q.push(" ORDER BY n.id");
    Ok(q.build_query_as().fetch_all(pool).await?)
}

/// XML descomprimido e conferido; `Err` com o motivo, se está danificado.
async fn ler(pool: &SqlitePool, id: i64) -> Result<Result<Vec<u8>, String>, sqlx::Error> {
    let (conteudo, tamanho, gravado): (Vec<u8>, i64, String) =
        sqlx::query_as("SELECT conteudo, tamanho, sha256 FROM xmls WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
    let tamanho = usize::try_from(tamanho).unwrap_or(0);
    Ok(match compressao::descomprimir(&conteudo, tamanho) {
        Ok(xml) if sha256(&xml) == gravado => Ok(xml),
        Ok(_) => Err("sha256 diferente do gravado".into()),
        Err(e) => Err(e.to_string()),
    })
}
