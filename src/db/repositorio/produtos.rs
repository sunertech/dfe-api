//! Produtos, unidades de medida e serviços (NFS-e).

use dfe::comum::{Cest, Gtin, Nbs, Ncm};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use super::cadastro::{Cadastro, Ciclo, Registro, colunas};
use super::perfis::conferir_ibs_cbs;
use super::validacao::Erros;
use crate::db::escala::Escala4;
use crate::erro::ErroApi;
use crate::estado::Estado;
use crate::provedor::SituacaoNcm;

// ───────────────────────────── unidades ─────────────────────────────

/// Unidade de medida.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Unidade {
    /// Sigla (`UN`, `KG`).
    pub sigla: String,
    /// Descrição.
    #[serde(default)]
    pub descricao: Option<String>,
    /// Casas decimais da quantidade (0 a 4).
    #[serde(default)]
    pub casas_decimais: i64,
}

impl Cadastro for Unidade {
    const TABELA: &'static str = "unidades";
    const NOME: &'static str = "unidade";
    const BUSCA: &'static [&'static str] = &["sigla", "descricao"];
    const ORDEM: &'static str = "sigla";
    const CICLO: Ciclo = Ciclo::Mantem;

    colunas!(sigla, descricao, casas_decimais);

    async fn validar(&mut self, _: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("sigla", &mut self.sigla, 6);
        self.sigla = self.sigla.to_uppercase();
        e.opcional("descricao", &mut self.descricao, 60);
        e.exigir(
            (0..=4).contains(&self.casas_decimais),
            "casas_decimais",
            "entre 0 e 4",
        );
        e.concluir()
    }
}

// ───────────────────────────── produtos ─────────────────────────────

/// Produto.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Produto {
    /// Código interno.
    pub codigo: String,
    /// GTIN (código de barras).
    #[serde(default)]
    pub gtin: Option<String>,
    /// Descrição.
    pub descricao: String,
    /// Unidade.
    pub unidade_id: i64,
    /// Preço de venda.
    pub preco: Escala4,
    /// NCM vigente na tabela oficial.
    pub ncm: String,
    /// CEST.
    #[serde(default)]
    pub cest: Option<String>,
    /// Exceção da TIPI.
    #[serde(default)]
    pub ex_tipi: Option<String>,
    /// Origem da mercadoria (0 a 8).
    #[serde(default)]
    pub origem: i64,
    /// Perfil tributário.
    pub perfil_tributario_id: i64,
    /// Imagem.
    #[serde(default)]
    pub imagem_url: Option<String>,
}

impl Cadastro for Produto {
    const TABELA: &'static str = "produtos";
    const NOME: &'static str = "produto";
    const BUSCA: &'static [&'static str] = &["codigo", "gtin", "descricao"];
    const ORDEM: &'static str = "descricao";
    const CICLO: Ciclo = Ciclo::Arquiva;

    colunas!(
        codigo,
        gtin,
        descricao,
        unidade_id,
        preco,
        ncm,
        cest,
        ex_tipi,
        origem,
        perfil_tributario_id,
        imagem_url,
    );

    async fn validar(&mut self, estado: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("codigo", &mut self.codigo, 60);
        e.texto("descricao", &mut self.descricao, 120);
        e.opcional("gtin", &mut self.gtin, 14);
        if let Some(g) = &self.gtin {
            e.conferir("gtin", Gtin::novo(g));
        }
        e.exigir(
            self.preco >= Escala4::ZERO,
            "preco",
            "não pode ser negativo",
        );
        if let Some(ncm) = e.conferir("ncm", Ncm::novo(&self.ncm)) {
            self.ncm = ncm.como_str().to_string();
            if ncm.servico() {
                e.anotar("ncm", "informe os 8 dígitos");
            } else if let Some(m) = ncm_fora(estado, &ncm).await? {
                e.anotar("ncm", m);
            }
        }
        e.opcional("cest", &mut self.cest, 9);
        if let Some(c) = &self.cest
            && let Some(c) = e.conferir("cest", Cest::novo(c))
        {
            self.cest = Some(c.como_str().to_string());
        }
        e.digitos("ex_tipi", &mut self.ex_tipi, &[2, 3]);
        e.opcional("imagem_url", &mut self.imagem_url, 2000);
        e.exigir((0..=8).contains(&self.origem), "origem", "entre 0 e 8");
        e.existe(
            &estado.pool,
            "unidade_id",
            "unidades",
            "id",
            self.unidade_id,
        )
        .await?;
        e.existe(
            &estado.pool,
            "perfil_tributario_id",
            "perfis_tributarios",
            "id",
            self.perfil_tributario_id,
        )
        .await?;
        e.concluir()
    }
}

/// Motivo de o NCM não valer hoje (`None` = vale).
async fn ncm_fora(estado: &Estado, ncm: &Ncm) -> Result<Option<String>, ErroApi> {
    let hoje = estado.agora().with_timezone(&crate::tempo::fuso());
    mensagem_ncm(estado, ncm, hoje.date_naive()).await
}

/// Mensagem quando o NCM não existe ou não está vigente na data.
pub async fn mensagem_ncm(
    estado: &Estado,
    ncm: &Ncm,
    data: chrono::NaiveDate,
) -> Result<Option<String>, ErroApi> {
    let situacao = estado
        .provedor
        .ncm(ncm, data)
        .await
        .map_err(|e| ErroApi::Interno(e.to_string()))?;
    Ok(match situacao {
        SituacaoNcm::Vigente => None,
        SituacaoNcm::ForaDeVigencia => Some(format!(
            "o NCM {} não está vigente em {}",
            ncm.como_str(),
            data.format("%d/%m/%Y")
        )),
        SituacaoNcm::Inexistente => Some(format!("o NCM {} não existe", ncm.como_str())),
    })
}

/// Produto não arquivado pelo código interno ou pelo GTIN (o código interno tem preferência).
pub async fn por_codigo(
    pool: &SqlitePool,
    codigo: &str,
) -> Result<Option<Registro<Produto>>, ErroApi> {
    Ok(sqlx::query_as(
        "SELECT * FROM produtos WHERE (codigo = ?1 OR gtin = ?1) AND arquivado_em IS NULL
         ORDER BY codigo = ?1 DESC, id LIMIT 1",
    )
    .bind(codigo.trim())
    .fetch_optional(pool)
    .await?)
}

/// Sigla da unidade.
pub async fn sigla_da_unidade(pool: &SqlitePool, unidade_id: i64) -> Result<String, ErroApi> {
    Ok(
        sqlx::query_scalar("SELECT sigla FROM unidades WHERE id = ?")
            .bind(unidade_id)
            .fetch_one(pool)
            .await?,
    )
}

// ───────────────────────────── serviços ─────────────────────────────

/// Serviço (NFS-e).
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Servico {
    /// Código interno.
    pub codigo: String,
    /// Descrição.
    pub descricao: String,
    /// Código de tributação nacional (cTribNac, 6 dígitos).
    pub codigo_tributacao_nacional: String,
    /// Código de tributação municipal (cTribMun).
    #[serde(default)]
    pub codigo_tributacao_municipal: Option<String>,
    /// NBS.
    #[serde(default)]
    pub nbs: Option<String>,
    /// Preço.
    pub preco: Escala4,
    /// Alíquota do ISS.
    #[serde(default)]
    pub iss_aliquota: Option<Escala4>,
    /// ISS retido pelo tomador?
    #[serde(default)]
    pub iss_retido: bool,
    /// CST do IBS/CBS.
    #[serde(default)]
    pub ibscbs_cst: Option<String>,
    /// cClassTrib.
    #[serde(default)]
    pub ibscbs_cclass_trib: Option<String>,
}

impl Cadastro for Servico {
    const TABELA: &'static str = "servicos";
    const NOME: &'static str = "serviço";
    const BUSCA: &'static [&'static str] = &["codigo", "descricao"];
    const ORDEM: &'static str = "descricao";
    const CICLO: Ciclo = Ciclo::Arquiva;

    colunas!(
        codigo,
        descricao,
        codigo_tributacao_nacional,
        codigo_tributacao_municipal,
        nbs,
        preco,
        iss_aliquota,
        iss_retido,
        ibscbs_cst,
        ibscbs_cclass_trib,
    );

    async fn validar(&mut self, estado: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("codigo", &mut self.codigo, 60);
        e.texto("descricao", &mut self.descricao, 1000);
        e.exigir(
            self.preco >= Escala4::ZERO,
            "preco",
            "não pode ser negativo",
        );
        let nacional: String = self.codigo_tributacao_nacional.replace('.', "");
        self.codigo_tributacao_nacional = nacional.trim().to_string();
        let existe: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM servicos_nacionais WHERE codigo = ?")
                .bind(&self.codigo_tributacao_nacional)
                .fetch_optional(&estado.pool)
                .await?;
        e.exigir(
            existe.is_some(),
            "codigo_tributacao_nacional",
            "não está na lista nacional de serviços",
        );
        e.opcional(
            "codigo_tributacao_municipal",
            &mut self.codigo_tributacao_municipal,
            3,
        );
        e.opcional("nbs", &mut self.nbs, 12);
        if let Some(n) = &self.nbs
            && let Some(n) = e.conferir("nbs", Nbs::novo(n))
        {
            self.nbs = Some(n.como_str().to_string());
        }
        if let Some(a) = self.iss_aliquota {
            let maxima = Escala4::de_bruto(5 * 10_000);
            e.exigir(
                (Escala4::ZERO..=maxima).contains(&a),
                "iss_aliquota",
                "entre 0 e 5%",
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
        e.concluir()
    }
}
