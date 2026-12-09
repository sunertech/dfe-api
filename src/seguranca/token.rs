//! Token de acesso (`Authorization: Bearer <DFE_TOKEN>`).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Gera um token novo: 32 bytes aleatórios em base64url (43 caracteres), para o `DFE_TOKEN`.
pub fn gerar_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
