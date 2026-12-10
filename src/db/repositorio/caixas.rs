//! Caixas (PDVs) e formas de pagamento.

use dfe::comum::Cnpj;
use dfe::entidade::{Bandeira, FormaPagamento as Meio};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::FromRow;

use super::cadastro::{Cadastro, Ciclo, colunas, procurar};
use super::emitentes::{Emitente, Serie, do_pedido, serie};
use super::validacao::Erros;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::Estado;

fn verdadeiro() -> bool {
    true
}

// ───────────────────────────── caixas ─────────────────────────────

/// Caixa (PDV). A API não imprime: o caixa só guarda a largura do cupom.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Caixa {
    /// Emitente. No pedido, sem ele (`0`), vale o único ativo.
    #[serde(default, deserialize_with = "id_ou_zero")]
    pub emitente_id: i64,
    /// Descrição.
    pub descricao: String,
    /// Série da NFC-e.
    #[serde(default)]
    pub serie_nfce_id: Option<i64>,
    /// Série da NF-e.
    #[serde(default)]
    pub serie_nfe_id: Option<i64>,
    /// Colunas da fonte normal (80 mm ≈ 48; 58 mm ≈ 32).
    #[serde(default = "colunas_padrao")]
    pub cupom_colunas: i64,
    /// Colunas da fonte condensada (80 mm ≈ 64).
    #[serde(default)]
    pub cupom_colunas_condensado: Option<i64>,
    /// Em uso?
    #[serde(default = "verdadeiro")]
    pub ativo: bool,
}

fn colunas_padrao() -> i64 {
    48
}

/// Id que pode faltar ou vir `null`.
fn id_ou_zero<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Option::deserialize(d).map(Option::unwrap_or_default)
}

impl Cadastro for Caixa {
    const TABELA: &'static str = "caixas";
    const NOME: &'static str = "caixa";
    const BUSCA: &'static [&'static str] = &["descricao"];
    const ORDEM: &'static str = "descricao";
    const CICLO: Ciclo = Ciclo::Desativa;

    colunas!(
        emitente_id,
        descricao,
        serie_nfce_id,
        serie_nfe_id,
        cupom_colunas,
        cupom_colunas_condensado,
        ativo,
    );

    async fn validar(&mut self, estado: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("descricao", &mut self.descricao, 60);
        conferir_colunas(
            &mut e,
            "cupom_colunas",
            self.cupom_colunas,
            "cupom_colunas_condensado",
            self.cupom_colunas_condensado,
        );
        if self.emitente_id == 0 {
            self.emitente_id = do_pedido(&estado.pool, None).await?.id;
        } else if procurar::<Emitente>(&estado.pool, self.emitente_id)
            .await?
            .is_none()
        {
            e.anotar("emitente_id", format!("{} não existe", self.emitente_id));
        }
        for (campo, id, modelo) in [
            ("serie_nfce_id", self.serie_nfce_id, Modelo::Nfce),
            ("serie_nfe_id", self.serie_nfe_id, Modelo::Nfe),
        ] {
            let Some(id) = id else {
                continue;
            };
            match serie(&estado.pool, id).await {
                Ok(Serie {
                    emitente_id,
                    modelo: da_serie,
                    ..
                }) => {
                    e.exigir(
                        emitente_id == self.emitente_id,
                        campo,
                        "a série é de outro emitente",
                    );
                    e.exigir(
                        da_serie == modelo,
                        campo,
                        format!("a série é de {da_serie}"),
                    );
                }
                Err(ErroApi::NaoEncontrado(m)) => e.anotar(campo, m),
                Err(outro) => return Err(outro),
            }
        }
        e.concluir()
    }
}

/// Larguras do cupom: de 24 a 80 colunas, e a condensada maior que a normal.
pub fn conferir_colunas(
    e: &mut Erros,
    campo: &str,
    colunas: i64,
    campo_condensado: &str,
    condensado: Option<i64>,
) {
    e.exigir((24..=80).contains(&colunas), campo, "entre 24 e 80");
    if let Some(c) = condensado {
        e.exigir(
            c > colunas && c <= 120,
            campo_condensado,
            "maior que a normal, até 120",
        );
    }
}

// ───────────────────────────── formas de pagamento ─────────────────────────────

/// Forma de pagamento.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct FormaPagamento {
    /// Descrição.
    pub descricao: String,
    /// Código da SEFAZ (`tPag`): `01` dinheiro, `03` crédito, `17` PIX…
    pub codigo_sefaz: String,
    /// TEF ou POS integrado à automação?
    #[serde(default)]
    pub integrado: bool,
    /// CNPJ da credenciadora.
    #[serde(default)]
    pub credenciadora_cnpj: Option<String>,
    /// Bandeira (`tBand` ou o nome: `visa`, `mastercard`…).
    #[serde(default)]
    pub bandeira: Option<String>,
    /// Em uso?
    #[serde(default = "verdadeiro")]
    pub ativo: bool,
}

/// Bandeira pelo código (`01`) ou pelo nome (`visa`).
pub fn bandeira(texto: &str) -> Result<Bandeira, String> {
    let texto = texto.trim().to_lowercase();
    if let Ok(b) = Bandeira::de_codigo(&texto) {
        return Ok(b);
    }
    let nome = crate::texto::normalizar_busca(&texto).replace([' ', '-'], "_");
    serde_json::from_value(nome.into())
        .map_err(|_| "bandeira desconhecida: use o código tBand ou o nome (visa, elo…)".into())
}

impl Cadastro for FormaPagamento {
    const TABELA: &'static str = "formas_pagamento";
    const NOME: &'static str = "forma de pagamento";
    const BUSCA: &'static [&'static str] = &["descricao"];
    const ORDEM: &'static str = "descricao";
    const CICLO: Ciclo = Ciclo::Desativa;

    colunas!(
        descricao,
        codigo_sefaz,
        integrado,
        credenciadora_cnpj,
        bandeira,
        ativo,
    );

    async fn validar(&mut self, _: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("descricao", &mut self.descricao, 60);
        e.conferir("codigo_sefaz", Meio::de_codigo(self.codigo_sefaz.trim()));
        self.codigo_sefaz = self.codigo_sefaz.trim().to_string();
        e.opcional("credenciadora_cnpj", &mut self.credenciadora_cnpj, 18);
        if let Some(c) = &self.credenciadora_cnpj
            && let Some(c) = e.conferir("credenciadora_cnpj", Cnpj::novo(c))
        {
            self.credenciadora_cnpj = Some(c.como_str().to_string());
        }
        e.opcional("bandeira", &mut self.bandeira, 30);
        if let Some(b) = &self.bandeira
            && let Some(b) = e.conferir("bandeira", bandeira(b))
        {
            self.bandeira = Some(b.codigo().to_string());
        }
        e.concluir()
    }
}
