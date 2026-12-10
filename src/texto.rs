//! Utilitários de texto: decodificação de arquivos importados, normalização para busca e datas.

use chrono::NaiveDate;
use sha2::{Digest, Sha256};

/// SHA-256 em hexadecimal.
pub fn sha256(dados: &[u8]) -> String {
    Sha256::digest(dados)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Decodifica um arquivo de texto: UTF-8 (com ou sem BOM) ou, se não for UTF-8 válido,
/// Windows-1252 (o IBPT e vários arquivos oficiais vêm assim).
pub fn decodificar(bytes: &[u8]) -> String {
    let sem_bom = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(sem_bom) {
        Ok(texto) => texto.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(sem_bom).0.into_owned(),
    }
}

/// Minúsculas, sem acento e com espaços simples, para busca (`São Paulo` → `sao paulo`).
pub fn normalizar_busca(texto: &str) -> String {
    let mut saida = String::with_capacity(texto.len());
    for c in texto.chars().flat_map(char::to_lowercase) {
        let base = match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ý' | 'ÿ' => 'y',
            outro => outro,
        };
        if base.is_whitespace() {
            if !saida.is_empty() && !saida.ends_with(' ') {
                saida.push(' ');
            }
        } else {
            saida.push(base);
        }
    }
    saida.trim_end().to_string()
}

/// Como [`normalizar_busca`], só com letras e números (`Santa Bárbara d'Oeste` →
/// `santabarbaradoeste`).
pub fn normalizar_nome(texto: &str) -> String {
    normalizar_busca(texto)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// `dd/mm/aaaa` → `aaaa-mm-dd`.
pub fn data_brasileira(texto: &str) -> Option<String> {
    NaiveDate::parse_from_str(texto.trim(), "%d/%m/%Y")
        .ok()
        .map(|d| d.format("%Y-%m-%d").to_string())
}

/// Valida `aaaa-mm-dd`.
pub fn data_iso(texto: &str) -> Option<String> {
    NaiveDate::parse_from_str(texto.trim(), "%Y-%m-%d")
        .ok()
        .map(|d| d.format("%Y-%m-%d").to_string())
}
