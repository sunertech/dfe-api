//! Perfis tributários: as regras de tributação que vários produtos compartilham.

use dfe::comum::{ClassTrib, CstIbsCbs, Percentual, Valor};
use dfe::provedor::{ErroProvedor, TabelasTributarias};
use dfe::tributo::ComposicaoSimples;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use sqlx::types::Json;

use super::cadastro::{Cadastro, Ciclo, colunas};
use super::validacao::Erros;
use crate::db::escala::Escala4;
use crate::dominio::tributacao;
use crate::erro::ErroApi;
use crate::estado::Estado;

/// Alíquotas do IBS/CBS que sobrepõem as da tabela (`None` = a da tabela).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliquotasIbsCbs {
    /// CBS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cbs: Option<Percentual>,
    /// IBS da UF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ibs_uf: Option<Percentual>,
    /// IBS do município.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ibs_mun: Option<Percentual>,
}

/// Alíquota específica do Imposto Seletivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliquotaEspecifica {
    /// Valor por unidade.
    pub valor: Valor,
    /// Unidade de medida.
    pub unidade: String,
}

/// Parâmetros pouco usados, sem coluna própria.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extras {
    /// Percentual do diferimento do ICMS (CST 51 e 90).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icms_diferimento: Option<Percentual>,
    /// Redução da base do ICMS ST.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icms_st_reducao_base: Option<Percentual>,
    /// Composição do IBS/CBS no Simples Nacional (`gTribSN`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ibscbs_simples: Option<ComposicaoSimples>,
}

/// Perfil tributário.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Perfil {
    /// Nome.
    pub nome: String,
    /// CFOP das vendas dentro do estado.
    pub cfop_interno: i64,
    /// CFOP das vendas para outro estado.
    #[serde(default)]
    pub cfop_interestadual: Option<i64>,
    /// CST (2 dígitos) ou CSOSN (3 dígitos) do ICMS.
    pub icms_codigo: String,
    /// Alíquota do ICMS (no CSOSN 101, 201 e 900, a do crédito).
    #[serde(default)]
    pub icms_aliquota: Option<Escala4>,
    /// Redução da base do ICMS.
    #[serde(default)]
    pub icms_reducao_base: Option<Escala4>,
    /// Alíquota do FCP.
    #[serde(default)]
    pub icms_fcp_aliquota: Option<Escala4>,
    /// Margem de valor agregado da ST.
    #[serde(default)]
    pub icms_st_mva: Option<Escala4>,
    /// Alíquota da ST.
    #[serde(default)]
    pub icms_st_aliquota: Option<Escala4>,
    /// Código de benefício fiscal (cBenef).
    #[serde(default)]
    pub icms_beneficio: Option<String>,
    /// CST do PIS.
    pub pis_cst: String,
    /// Alíquota do PIS (no CST 03, o valor por unidade).
    #[serde(default)]
    pub pis_aliquota: Option<Escala4>,
    /// CST da COFINS.
    pub cofins_cst: String,
    /// Alíquota da COFINS (no CST 03, o valor por unidade).
    #[serde(default)]
    pub cofins_aliquota: Option<Escala4>,
    /// CST do IPI (NF-e).
    #[serde(default)]
    pub ipi_cst: Option<String>,
    /// Enquadramento legal do IPI (cEnq).
    #[serde(default)]
    pub ipi_enquadramento: Option<String>,
    /// Alíquota do IPI.
    #[serde(default)]
    pub ipi_aliquota: Option<Escala4>,
    /// CST do IBS/CBS.
    #[serde(default)]
    pub ibscbs_cst: Option<String>,
    /// cClassTrib do IBS/CBS.
    #[serde(default)]
    pub ibscbs_cclass_trib: Option<String>,
    /// Alíquotas que sobrepõem as da tabela.
    #[serde(default)]
    pub ibscbs_aliquotas: Option<Json<AliquotasIbsCbs>>,
    /// CST do Imposto Seletivo.
    #[serde(default)]
    pub is_cst: Option<String>,
    /// cClassTrib do Imposto Seletivo.
    #[serde(default)]
    pub is_cclass_trib: Option<String>,
    /// Alíquota do Imposto Seletivo.
    #[serde(default)]
    pub is_aliquota: Option<Escala4>,
    /// Alíquota específica do Imposto Seletivo.
    #[serde(default)]
    pub is_aliquota_especifica: Option<Json<AliquotaEspecifica>>,
    /// Parâmetros sem coluna própria.
    #[serde(default)]
    pub extras: Option<Json<Extras>>,
}

impl Perfil {
    /// Parâmetros sem coluna própria (vazios quando não informados).
    pub fn extras(&self) -> Extras {
        self.extras.as_ref().map(|e| e.0).unwrap_or_default()
    }
}

impl Cadastro for Perfil {
    const TABELA: &'static str = "perfis_tributarios";
    const NOME: &'static str = "perfil tributário";
    const BUSCA: &'static [&'static str] = &["nome"];
    const ORDEM: &'static str = "nome";
    const CICLO: Ciclo = Ciclo::Arquiva;

    colunas!(
        nome,
        cfop_interno,
        cfop_interestadual,
        icms_codigo,
        icms_aliquota,
        icms_reducao_base,
        icms_fcp_aliquota,
        icms_st_mva,
        icms_st_aliquota,
        icms_beneficio,
        pis_cst,
        pis_aliquota,
        cofins_cst,
        cofins_aliquota,
        ipi_cst,
        ipi_enquadramento,
        ipi_aliquota,
        ibscbs_cst,
        ibscbs_cclass_trib,
        ibscbs_aliquotas,
        is_cst,
        is_cclass_trib,
        is_aliquota,
        is_aliquota_especifica,
        extras,
    );

    async fn validar(&mut self, estado: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("nome", &mut self.nome, 60);
        e.opcional("icms_beneficio", &mut self.icms_beneficio, 10);
        e.digitos("ipi_cst", &mut self.ipi_cst, &[2]);
        e.digitos("ipi_enquadramento", &mut self.ipi_enquadramento, &[3]);
        e.digitos("is_cst", &mut self.is_cst, &[3]);
        e.digitos("is_cclass_trib", &mut self.is_cclass_trib, &[6]);
        for (campo, cfop) in [
            ("cfop_interno", Some(self.cfop_interno)),
            ("cfop_interestadual", self.cfop_interestadual),
        ] {
            let Some(cfop) = cfop else {
                continue;
            };
            e.existe(&estado.pool, campo, "cfops", "codigo", cfop)
                .await?;
            let esperado = if campo == "cfop_interno" { 5 } else { 6 };
            e.exigir(
                cfop / 1000 == esperado,
                campo,
                format!("CFOP de saída começando em {esperado}"),
            );
        }
        for (campo, v) in [
            ("icms_aliquota", self.icms_aliquota),
            ("icms_reducao_base", self.icms_reducao_base),
            ("icms_fcp_aliquota", self.icms_fcp_aliquota),
            ("icms_st_mva", self.icms_st_mva),
            ("icms_st_aliquota", self.icms_st_aliquota),
            ("pis_aliquota", self.pis_aliquota),
            ("cofins_aliquota", self.cofins_aliquota),
            ("ipi_aliquota", self.ipi_aliquota),
            ("is_aliquota", self.is_aliquota),
        ] {
            e.exigir(
                v.is_none_or(|v| v >= Escala4::ZERO),
                campo,
                "não pode ser negativa",
            );
        }
        conferir_ibs_cbs(
            estado,
            &mut e,
            "ibscbs",
            &mut self.ibscbs_cst,
            &mut self.ibscbs_cclass_trib,
        )
        .await?;
        for erro in tributacao::conferir(self) {
            e.anotar(erro.campo, erro.mensagem);
        }
        e.concluir()
    }
}

/// Confere o par CST + cClassTrib na tabela oficial, vigente hoje. Os dois ou nenhum.
pub async fn conferir_ibs_cbs(
    estado: &Estado,
    e: &mut Erros,
    prefixo: &str,
    cst: &mut Option<String>,
    classe: &mut Option<String>,
) -> Result<(), ErroApi> {
    let (campo_cst, campo_classe) = (format!("{prefixo}_cst"), format!("{prefixo}_cclass_trib"));
    e.digitos(&campo_cst, cst, &[3]);
    e.digitos(&campo_classe, classe, &[6]);
    let (Some(c), Some(cl)) = (cst.as_deref(), classe.as_deref()) else {
        e.exigir(
            cst.is_some() == classe.is_some(),
            &campo_classe,
            "informe o CST e o cClassTrib, ou nenhum dos dois",
        );
        return Ok(());
    };
    let (Ok(c), Ok(cl)) = (CstIbsCbs::novo(c), ClassTrib::novo(cl)) else {
        return Ok(());
    };
    match estado
        .provedor
        .classificacao(&c, &cl, estado.agora().date_naive())
        .await
    {
        Ok(tabela) => e.exigir(
            tabela.cst == c,
            &campo_cst,
            format!("o cClassTrib é do CST {}", tabela.cst.como_str()),
        ),
        Err(ErroProvedor::NaoEncontrado(m)) => e.anotar(campo_classe, m),
        Err(outro) => return Err(ErroApi::Interno(outro.to_string())),
    }
    Ok(())
}
