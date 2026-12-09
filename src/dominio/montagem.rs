//! Cadastros → entidades da DFe-Lib.

use dfe::comum::{Cfop, Documento, Pais, Uf};
use dfe::entidade::{Emitente as EmitenteLib, Endereco as EnderecoLib, Pessoa};

use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::perfis::Perfil;
use crate::erro::ErroApi;
use crate::estado::Estado;

/// Emitente da nota.
pub async fn emitente(estado: &Estado, e: &Emitente) -> Result<EmitenteLib, ErroApi> {
    let documento = Documento::analisar(&e.documento)
        .map_err(|erro| ErroApi::campo("emitente.documento", erro.to_string()))?;
    let municipio = e.municipio(estado).await?;
    Ok(EmitenteLib {
        pessoa: Pessoa {
            documento: Some(documento),
            nome: Some(e.razao_social.clone()),
            endereco: Some(EnderecoLib {
                logradouro: e.logradouro.clone(),
                numero: e.numero.clone(),
                complemento: e.complemento.clone(),
                bairro: e.bairro.clone(),
                municipio,
                cep: Some(e.cep.clone()),
                pais: Some(Pais::brasil()),
            }),
            telefone: e.telefone.clone(),
            email: e.email.clone(),
        },
        fantasia: e.fantasia.clone(),
        ie: Some(e.ie.clone()),
        suframa: None,
        iest: e.iest.clone(),
        im: e.im.clone(),
        cnae: e.cnae.clone(),
        regime: e.regime.into(),
        regime_ibs_cbs: None,
        regime_especial_iss: None,
    })
}

/// UF do emitente.
pub fn uf(emitente: &EmitenteLib) -> Option<Uf> {
    emitente
        .pessoa
        .endereco
        .as_ref()
        .map(|endereco| endereco.municipio.uf)
}

/// CFOP do perfil para a operação interna ou interestadual.
pub fn cfop(perfil: &Perfil, interna: bool) -> Result<Cfop, String> {
    let codigo = if interna {
        perfil.cfop_interno
    } else {
        perfil.cfop_interestadual.ok_or_else(|| {
            format!(
                "o perfil \"{}\" não tem CFOP para venda interestadual",
                perfil.nome
            )
        })?
    };
    u16::try_from(codigo)
        .map_err(|e| e.to_string())
        .and_then(|c| Cfop::new(c).map_err(|e| e.to_string()))
}
