//! Relatórios do período, a partir das notas válidas (autorizadas ou em contingência).

use std::collections::BTreeMap;

use chrono::NaiveDate;
use dfe::comum::Valor;
use dfe::entidade::{FormaPagamento, Pagamento};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};

use crate::db::escala::Escala4;
use crate::db::repositorio::contingencias::Contingencia;
use crate::db::repositorio::notas::Situacao;
use crate::db::repositorio::vendas::filtrar_periodo;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::tempo;

/// Período e emitente.
#[derive(Debug, Clone, Deserialize)]
pub struct Periodo {
    /// Do dia.
    pub de: NaiveDate,
    /// Até o dia (inclusive).
    pub ate: NaiveDate,
    /// Emitente.
    pub emitente_id: Option<i64>,
}

impl Periodo {
    /// `400` se está invertido.
    pub fn validar(&self) -> Result<(), ErroApi> {
        if self.de > self.ate {
            return Err(ErroApi::campo("ate", "anterior a \"de\""));
        }
        Ok(())
    }

    fn condicoes(&self, q: &mut QueryBuilder<Sqlite>, emitente: &'static str, data: &'static str) {
        if let Some(e) = self.emitente_id {
            q.push(" AND ").push(emitente).push(" = ").push_bind(e);
        }
        filtrar_periodo(q, data, Some(self.de), Some(self.ate));
    }
}

// ───────────────────────────── resumo ─────────────────────────────

/// Notas de um modelo numa situação.
#[derive(Debug, Serialize, FromRow)]
pub struct ResumoNotas {
    /// Modelo.
    pub modelo: Modelo,
    /// Situação.
    pub situacao: Situacao,
    /// Quantas.
    pub quantidade: i64,
    /// Soma.
    pub valor: Escala4,
}

/// Resumo do período.
#[derive(Debug, Serialize)]
pub struct Resumo {
    /// Por modelo e situação.
    pub notas: Vec<ResumoNotas>,
    /// Contingências que houve.
    pub contingencias: Vec<Contingencia>,
}

/// Resumo do período.
pub async fn resumo(pool: &SqlitePool, p: &Periodo) -> Result<Resumo, ErroApi> {
    p.validar()?;
    let mut q = QueryBuilder::new(
        "SELECT modelo, situacao, COUNT(*) AS quantidade, SUM(valor_total) AS valor
         FROM notas WHERE 1 = 1",
    );
    p.condicoes(&mut q, "emitente_id", "data_emissao");
    q.push(" GROUP BY modelo, situacao ORDER BY modelo, situacao");
    let notas = q.build_query_as().fetch_all(pool).await?;
    let mut q = QueryBuilder::new("SELECT * FROM contingencias WHERE 1 = 1");
    p.condicoes(&mut q, "emitente_id", "inicio");
    q.push(" ORDER BY id");
    Ok(Resumo {
        notas,
        contingencias: q.build_query_as().fetch_all(pool).await?,
    })
}

// ───────────────────────────── faturamento ─────────────────────────────

/// Notas que valem. A original que espera o 110112 já foi substituída por outra.
const VALIDAS: &str = " n.situacao IN ('autorizada', 'contingencia') AND n.substituta_id IS NULL";

/// Só vendas: sem devolução, ajuste ou entrada (a NFS-e é sempre prestação).
const VENDAS: &str = " AND (n.modelo = 'nfse' OR (
     json_extract(n.payload, '$.operacao') = 'saida'
     AND json_extract(n.payload, '$.finalidade.tipo') IN ('normal', 'complementar')))";

/// Agrupamento do faturamento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgruparFaturamento {
    /// Por dia.
    Dia,
    /// Por mês.
    Mes,
    /// Por forma de pagamento.
    FormaPagamento,
    /// Por produto.
    Produto,
    /// Por caixa.
    Caixa,
}

/// Grupo do faturamento.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Grupo {
    /// Dia, mês, forma, código do produto ou id do caixa (`null` = sem caixa).
    pub grupo: Option<String>,
    /// Descrição.
    pub descricao: Option<String>,
    /// Notas.
    pub notas: i64,
    /// Quantidade vendida (por produto).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantidade: Option<Escala4>,
    /// Valor.
    pub valor: Escala4,
}

/// Faturamento do período.
#[derive(Debug, Serialize)]
pub struct Faturamento {
    /// Agrupamento.
    pub agrupar: AgruparFaturamento,
    /// Grupos.
    pub grupos: Vec<Grupo>,
    /// Soma dos grupos.
    pub total: Escala4,
}

/// Faturamento do período.
pub async fn faturamento(
    pool: &SqlitePool,
    p: &Periodo,
    agrupar: AgruparFaturamento,
) -> Result<Faturamento, ErroApi> {
    p.validar()?;
    let grupos = match agrupar {
        AgruparFaturamento::Dia => por_data(pool, p, "%Y-%m-%d").await?,
        AgruparFaturamento::Mes => por_data(pool, p, "%Y-%m").await?,
        AgruparFaturamento::FormaPagamento => por_forma(pool, p).await?,
        AgruparFaturamento::Produto => {
            let consulta = "SELECT i.codigo AS grupo, MAX(i.descricao) AS descricao,
                     COUNT(DISTINCT n.id) AS notas, SUM(i.quantidade) AS quantidade,
                     SUM(i.valor_total) AS valor
                 FROM notas n JOIN nota_itens i ON i.nota_id = n.id WHERE";
            agrupado(
                pool,
                p,
                consulta,
                " GROUP BY i.codigo ORDER BY valor DESC, 1",
            )
            .await?
        }
        AgruparFaturamento::Caixa => {
            let consulta = "SELECT CAST(n.caixa_id AS TEXT) AS grupo, c.descricao,
                     COUNT(*) AS notas, NULL AS quantidade, SUM(n.valor_total) AS valor
                 FROM notas n LEFT JOIN caixas c ON c.id = n.caixa_id WHERE";
            agrupado(
                pool,
                p,
                consulta,
                " GROUP BY n.caixa_id ORDER BY n.caixa_id",
            )
            .await?
        }
    };
    let total = grupos.iter().map(|g| g.valor.bruto()).sum();
    Ok(Faturamento {
        agrupar,
        grupos,
        total: Escala4::de_bruto(total),
    })
}

async fn agrupado(
    pool: &SqlitePool,
    p: &Periodo,
    consulta: &'static str,
    fim: &'static str,
) -> Result<Vec<Grupo>, ErroApi> {
    let mut q = QueryBuilder::new(consulta);
    q.push(VALIDAS).push(VENDAS);
    p.condicoes(&mut q, "n.emitente_id", "n.data_emissao");
    q.push(fim);
    Ok(q.build_query_as().fetch_all(pool).await?)
}

/// Por dia ou mês, no fuso configurado.
async fn por_data(
    pool: &SqlitePool,
    p: &Periodo,
    formato: &'static str,
) -> Result<Vec<Grupo>, ErroApi> {
    let deslocamento = format!("{} seconds", tempo::fuso().local_minus_utc());
    let mut q = QueryBuilder::new("SELECT strftime(");
    q.push_bind(formato)
        .push(", n.data_emissao, ")
        .push_bind(deslocamento)
        .push(
            ") AS grupo, NULL AS descricao, COUNT(*) AS notas, NULL AS quantidade,
                 SUM(n.valor_total) AS valor
             FROM notas n WHERE",
        )
        .push(VALIDAS)
        .push(VENDAS);
    p.condicoes(&mut q, "n.emitente_id", "n.data_emissao");
    q.push(" GROUP BY 1 ORDER BY 1");
    Ok(q.build_query_as().fetch_all(pool).await?)
}

/// Por forma de pagamento, sem o troco (que sai do dinheiro).
async fn por_forma(pool: &SqlitePool, p: &Periodo) -> Result<Vec<Grupo>, ErroApi> {
    let mut q = QueryBuilder::new(
        "SELECT json_extract(n.payload, '$.pagamentos'), n.valor_total FROM notas n WHERE",
    );
    q.push(VALIDAS).push(VENDAS);
    p.condicoes(&mut q, "n.emitente_id", "n.data_emissao");
    let linhas: Vec<(Option<String>, Escala4)> = q.build_query_as().fetch_all(pool).await?;
    // Código da SEFAZ → (forma, notas, valor).
    let mut formas: BTreeMap<String, (FormaPagamento, i64, Valor)> = BTreeMap::new();
    for (pagamentos, total) in linhas {
        let pagamentos: Vec<Pagamento> = match pagamentos {
            Some(json) => serde_json::from_str(&json)?,
            None => continue,
        };
        let pago: Valor = pagamentos.iter().map(|p| p.valor).sum();
        let mut troco = (pago - Valor::new(total.para_decimal())).max(Valor::ZERO);
        let mut da_nota: BTreeMap<String, (FormaPagamento, Valor)> = BTreeMap::new();
        for p in pagamentos {
            let mut valor = p.valor;
            if p.forma == FormaPagamento::Dinheiro {
                let devolvido = troco.min(valor);
                valor -= devolvido;
                troco -= devolvido;
            }
            da_nota
                .entry(p.forma.codigo().to_string())
                .or_insert((p.forma, Valor::ZERO))
                .1 += valor;
        }
        for (codigo, (forma, valor)) in da_nota {
            let soma = formas.entry(codigo).or_insert((forma, 0, Valor::ZERO));
            soma.1 += 1;
            soma.2 += valor;
        }
    }
    formas
        .into_iter()
        .map(|(codigo, (forma, notas, valor))| {
            Ok(Grupo {
                grupo: Some(codigo),
                descricao: Some(forma.descricao().to_string()),
                notas,
                quantidade: None,
                valor: Escala4::de_decimal(valor.valor())
                    .map_err(|e| ErroApi::Interno(e.to_string()))?,
            })
        })
        .collect()
}

// ───────────────────────────── tributos ─────────────────────────────

/// Agrupamento dos tributos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgruparTributos {
    /// Por CFOP.
    Cfop,
    /// Por CST/CSOSN do ICMS.
    Icms,
    /// Por CST do PIS e da COFINS.
    PisCofins,
    /// Por cClassTrib.
    CclassTrib,
}

/// Tributos de um grupo de itens.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct GrupoTributos {
    /// CFOP, CST ou cClassTrib (`null` = item sem o tributo).
    pub grupo: Option<String>,
    /// Itens.
    pub itens: i64,
    /// Valor dos itens.
    pub valor: Escala4,
    /// ICMS.
    pub icms: Escala4,
    /// PIS.
    pub pis: Escala4,
    /// COFINS.
    pub cofins: Escala4,
    /// Base do IBS e da CBS.
    pub base_ibscbs: Escala4,
    /// IBS da UF.
    pub ibs_uf: Escala4,
    /// IBS do município.
    pub ibs_mun: Escala4,
    /// CBS.
    pub cbs: Escala4,
    /// Imposto Seletivo.
    #[sqlx(rename = "seletivo")]
    #[serde(rename = "is")]
    pub seletivo: Escala4,
}

/// Tributos do período, por agrupamento.
pub async fn tributos(
    pool: &SqlitePool,
    p: &Periodo,
    agrupar: AgruparTributos,
) -> Result<Vec<GrupoTributos>, ErroApi> {
    p.validar()?;
    let grupo = match agrupar {
        AgruparTributos::Cfop => "CAST(i.cfop AS TEXT)",
        AgruparTributos::Icms => "i.icms_codigo",
        AgruparTributos::PisCofins => "i.pis_cst || '/' || i.cofins_cst",
        AgruparTributos::CclassTrib => "i.cclass_trib",
    };
    let mut q = QueryBuilder::new("SELECT ");
    q.push(grupo)
        .push(
            " AS grupo, COUNT(*) AS itens, SUM(i.valor_total) AS valor,
             coalesce(SUM(i.valor_icms), 0) AS icms, coalesce(SUM(i.valor_pis), 0) AS pis,
             coalesce(SUM(i.valor_cofins), 0) AS cofins,
             coalesce(SUM(i.base_ibscbs), 0) AS base_ibscbs,
             coalesce(SUM(i.valor_ibs_uf), 0) AS ibs_uf,
             coalesce(SUM(i.valor_ibs_mun), 0) AS ibs_mun,
             coalesce(SUM(i.valor_cbs), 0) AS cbs, coalesce(SUM(i.valor_is), 0) AS seletivo
         FROM notas n JOIN nota_itens i ON i.nota_id = n.id WHERE",
        )
        .push(VALIDAS);
    p.condicoes(&mut q, "n.emitente_id", "n.data_emissao");
    q.push(" GROUP BY 1 ORDER BY 1");
    Ok(q.build_query_as().fetch_all(pool).await?)
}
