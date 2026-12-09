//! Cifragem de segredos em repouso (certificado, senha, CSC, CSRT) com a `DFE_CHAVE_MESTRA`:
//! AES-256-GCM, blob = nonce (12 bytes) + texto cifrado com a etiqueta.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Tamanho do nonce do GCM.
const NONCE: usize = 12;

/// Gera uma chave mestra nova: 32 bytes aleatórios em base64 (44 caracteres), para a
/// `DFE_CHAVE_MESTRA`.
pub fn gerar_chave() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    STANDARD.encode(bytes)
}

/// Falha ao decifrar: blob adulterado, de outro campo ou cifrado com outra chave mestra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("não foi possível decifrar {0}: a DFE_CHAVE_MESTRA mudou ou o dado está corrompido")]
pub struct ErroCripto(pub &'static str);

/// Cifra e decifra os segredos com a chave mestra.
#[derive(Clone)]
pub struct Cofre(Aes256Gcm);

impl std::fmt::Debug for Cofre {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cofre(<oculto>)")
    }
}

impl Cofre {
    /// Cofre com a chave mestra.
    pub fn new(chave: &[u8; 32]) -> Self {
        Self(Aes256Gcm::new(&Key::<Aes256Gcm>::from(*chave)))
    }

    /// Cifra com um nonce aleatório. O `campo` (`certificado.senha`…) entra na autenticação:
    /// um blob não serve no lugar de outro.
    pub fn cifrar(&self, claro: &[u8], campo: &'static str) -> Vec<u8> {
        let mut nonce = [0u8; NONCE];
        rand::fill(&mut nonce);
        let cifrado = self
            .0
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: claro,
                    aad: campo.as_bytes(),
                },
            )
            .expect("o AES-GCM só falha acima de 64 GiB");
        [nonce.as_slice(), &cifrado].concat()
    }

    /// Decifra um blob de [`Cofre::cifrar`] do mesmo `campo`.
    pub fn decifrar(&self, blob: &[u8], campo: &'static str) -> Result<Vec<u8>, ErroCripto> {
        let (nonce, cifrado) = blob.split_first_chunk::<NONCE>().ok_or(ErroCripto(campo))?;
        self.0
            .decrypt(
                &Nonce::from(*nonce),
                Payload {
                    msg: cifrado,
                    aad: campo.as_bytes(),
                },
            )
            .map_err(|_| ErroCripto(campo))
    }

    /// Cifra um texto.
    pub fn cifrar_texto(&self, claro: &str, campo: &'static str) -> Vec<u8> {
        self.cifrar(claro.as_bytes(), campo)
    }

    /// Decifra um texto.
    pub fn decifrar_texto(&self, blob: &[u8], campo: &'static str) -> Result<String, ErroCripto> {
        String::from_utf8(self.decifrar(blob, campo)?).map_err(|_| ErroCripto(campo))
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cifra_e_decifra() {
        let cofre = Cofre::new(&[7; 32]);
        let blob = cofre.cifrar_texto("segredo", "teste");
        assert!(!blob.windows(7).any(|j| j == b"segredo"));
        assert_eq!(cofre.decifrar_texto(&blob, "teste").unwrap(), "segredo");
        assert_ne!(
            blob,
            cofre.cifrar_texto("segredo", "teste"),
            "nonce aleatório"
        );
    }

    #[test]
    fn recusa_outra_chave_outro_campo_e_blob_adulterado() {
        let cofre = Cofre::new(&[7; 32]);
        let mut blob = cofre.cifrar(b"segredo", "teste");
        assert!(Cofre::new(&[8; 32]).decifrar(&blob, "teste").is_err());
        assert!(cofre.decifrar(&blob, "outro").is_err());
        *blob.last_mut().unwrap() ^= 1;
        assert!(cofre.decifrar(&blob, "teste").is_err());
        assert!(cofre.decifrar(b"curto", "teste").is_err());
    }
}
