//! Compressão dos XMLs e corpos de comunicação: **gzip nível 6** (decisão A17, `docs/storage.md`).
//!
//! Formato gzip (RFC 1952), não zlib nem DEFLATE puro: o blob salvo em arquivo abre com
//! `gunzip`, e o CRC32 do próprio gzip confere a integridade na leitura.

use std::io::{self, Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

/// Comprime em gzip nível 6.
pub fn comprimir(dados: &[u8]) -> io::Result<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(dados)?;
    gz.finish()
}

/// Descomprime um blob cujo conteúdo original tem `tamanho` bytes. Um blob corrompido, com CRC
/// errado ou maior que o gravado falha sem alocar além de `tamanho + 1` bytes.
pub fn descomprimir(blob: &[u8], tamanho: usize) -> io::Result<Vec<u8>> {
    let mut dados = Vec::with_capacity(tamanho);
    GzDecoder::new(blob)
        .take(tamanho as u64 + 1)
        .read_to_end(&mut dados)?;
    if dados.len() != tamanho {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "tamanho descomprimido difere do gravado ({} ≠ {tamanho})",
                dados.len()
            ),
        ));
    }
    Ok(dados)
}

/// Comprime um XML; guarde `xml.len()` em `tamanho`.
pub fn comprimir_xml(xml: &str) -> io::Result<Vec<u8>> {
    comprimir(xml.as_bytes())
}

/// Descomprime um XML (UTF-8).
pub fn descomprimir_xml(blob: &[u8], tamanho: usize) -> io::Result<String> {
    String::from_utf8(descomprimir(blob, tamanho)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
