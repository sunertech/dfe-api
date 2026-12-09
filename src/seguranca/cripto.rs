//! Cifragem de segredos em repouso (certificado, senha, CSC, CSRT) com a `DFE_CHAVE_MESTRA`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Gera uma chave mestra nova: 32 bytes aleatórios em base64 (44 caracteres), para a
/// `DFE_CHAVE_MESTRA`.
pub fn gerar_chave() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    STANDARD.encode(bytes)
}
