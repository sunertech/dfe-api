//! Documentos auxiliares (plano §7.8): cupom da NFC-e em dados, linhas ou PDF, e o comprovante
//! não fiscal da venda. O cupom sai sempre do **XML salvo**, nunca do cadastro.

use dfe::danfe::linhas::{Alinhamento, Estilo, ViaFormatada};
use dfe::danfe::nfce::Via;
use dfe::danfe::{
    CupomFormatado, CupomNfce, Formatador, OpcoesCupom, OpcoesLinhas, OpcoesPdf, OpcoesPdfCupom,
    nfce, nfce_linhas, nfce_pdf, nfe_pdf,
};
use dfe::layout::nfe_v400::ler::ler;
use serde_json::Value;

use super::configuracoes::FormatoCupom;
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::{Registro, buscar, procurar};
use crate::db::repositorio::caixas::{Caixa, FormaPagamento, conferir_colunas};
use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::notas::{self, Dono, Nota, TipoXml};
use crate::db::repositorio::validacao::Erros;
use crate::db::repositorio::vendas::{VendaCompleta, reais};
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::Estado;

/// Largura do cupom, em colunas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Largura {
    /// Fonte normal.
    pub colunas: u16,
    /// Fonte condensada.
    pub condensado: Option<u16>,
}

/// Largura pedida ou, sem ela, a do caixa (48 colunas sem caixa).
pub async fn largura(
    estado: &Estado,
    caixa_id: Option<i64>,
    colunas: Option<i64>,
    condensado: Option<i64>,
) -> Result<Largura, ErroApi> {
    let caixa = match caixa_id {
        Some(id) => procurar::<Caixa>(&estado.pool, id).await?,
        None => None,
    };
    let do_caixa = caixa.map(|c| (c.dados.cupom_colunas, c.dados.cupom_colunas_condensado));
    let (colunas, condensado) = match (colunas, do_caixa) {
        // Uma largura pedida não herda a condensada do caixa, que é de outro papel.
        (Some(c), _) => (c, condensado),
        (None, Some((c, do_caixa))) => (c, condensado.or(do_caixa)),
        (None, None) => (48, condensado),
    };
    let mut e = Erros::new();
    conferir_colunas(&mut e, "colunas", colunas, "colunas_condensado", condensado);
    e.concluir()?;
    let estreitar = |v: i64| u16::try_from(v).map_err(|e| ErroApi::Interno(e.to_string()));
    Ok(Largura {
        colunas: estreitar(colunas)?,
        condensado: condensado.map(estreitar).transpose()?,
    })
}

/// Dados do cupom da NFC-e.
async fn dados_do_cupom(estado: &Estado, nota: &Nota) -> Result<CupomNfce, ErroApi> {
    if nota.modelo != Modelo::Nfce {
        return Err(ErroApi::Conflito(format!(
            "cupom é da NFC-e, e a nota {} é {}: use /danfe",
            nota.id, nota.modelo
        )));
    }
    let xml = notas::xml_vigente(&estado.pool, nota.id)
        .await?
        .ok_or_else(|| ErroApi::Conflito(format!("a nota {} ainda não tem XML", nota.id)))?;
    let config = estado.configuracoes();
    Ok(nfce(
        &ler(&xml)?,
        &OpcoesCupom {
            detalhar_itens: config.cupom.detalhar_itens,
            via_estabelecimento_em_contingencia: config.cupom.via_estabelecimento_em_contingencia,
        },
    )?)
}

fn linhas(cupom: &CupomNfce, largura: Largura) -> Result<CupomFormatado, ErroApi> {
    Ok(nfce_linhas(
        cupom,
        &OpcoesLinhas {
            colunas: largura.colunas,
            colunas_condensado: largura.condensado,
        },
    )?)
}

/// Cupom da NFC-e em JSON (`None` quando o formato é `nenhum`).
pub async fn cupom(
    estado: &Estado,
    nota: &Nota,
    formato: FormatoCupom,
    largura: Largura,
) -> Result<Option<Value>, ErroApi> {
    Ok(match formato {
        FormatoCupom::Nenhum => None,
        FormatoCupom::Dados => Some(serde_json::to_value(dados_do_cupom(estado, nota).await?)?),
        FormatoCupom::Linhas => {
            let dados = dados_do_cupom(estado, nota).await?;
            Some(serde_json::to_value(linhas(&dados, largura)?)?)
        }
    })
}

/// Cupom da NFC-e em PDF (via do consumidor, para e-mail).
pub async fn cupom_em_pdf(
    estado: &Estado,
    nota: &Nota,
    largura: Largura,
) -> Result<Vec<u8>, ErroApi> {
    let dados = dados_do_cupom(estado, nota).await?;
    Ok(nfce_pdf(
        &linhas(&dados, largura)?,
        &OpcoesPdfCupom::default(),
    )?)
}

/// DANFE A4 em PDF, do XML autorizado.
pub async fn danfe(estado: &Estado, nota: &Nota) -> Result<Vec<u8>, ErroApi> {
    if nota.modelo == Modelo::Nfce {
        return Err(ErroApi::Conflito(format!(
            "a nota {} é uma NFC-e: use /cupom",
            nota.id
        )));
    }
    if nota.modelo == Modelo::Nfse {
        return Err(ErroApi::Conflito(
            "o DANFSe ainda não é gerado por aqui: use o XML ou o portal nacional da NFS-e".into(),
        ));
    }
    let xml = notas::ler_xml(&estado.pool, Dono::Nota(nota.id), TipoXml::Autorizado)
        .await?
        .ok_or_else(|| ErroApi::Conflito(format!("a nota {} não foi autorizada", nota.id)))?;
    Ok(nfe_pdf(&ler(&xml)?, &OpcoesPdf::default())?)
}

/// Quantidade sem zeros à direita, com vírgula (`1,5`).
fn quantidade(v: Escala4) -> String {
    v.to_string().replace('.', ",")
}

/// Comprovante não fiscal (pré-conta, conferência), no mesmo contrato de linhas do cupom.
pub async fn comprovante(
    estado: &Estado,
    venda: &VendaCompleta,
    largura: Largura,
) -> Result<CupomFormatado, ErroApi> {
    let caixa: Registro<Caixa> = buscar(&estado.pool, venda.venda.caixa_id).await?;
    let emitente: Registro<Emitente> = buscar(&estado.pool, caixa.dados.emitente_id).await?;
    let e = &emitente.dados;
    let v = &venda.venda;
    let mut f = Formatador::new(largura.colunas, largura.condensado);
    f.texto(
        e.fantasia.as_deref().unwrap_or(&e.razao_social),
        Alinhamento::Centro,
        &[Estilo::Negrito],
    );
    f.texto(
        "NÃO É DOCUMENTO FISCAL",
        Alinhamento::Centro,
        &[Estilo::Negrito],
    );
    f.separador('-');
    let titulo = match &v.referencia_externa {
        Some(r) => format!("{r} (venda {})", v.id),
        None => format!("Venda {}", v.id),
    };
    f.texto(&titulo, Alinhamento::Centro, &[]);
    let abertura = v.criado_em.local().format("%d/%m/%Y %H:%M").to_string();
    f.texto(&abertura, Alinhamento::Centro, &[]);
    f.separador('-');
    for item in venda.itens_validos() {
        f.texto(&item.descricao, Alinhamento::Esquerda, &[]);
        f.par(
            &format!(
                "  {} x {}",
                quantidade(item.quantidade),
                reais(item.preco_unitario)
            ),
            &reais(item.total),
            None,
            &[],
            &[],
        );
        if let Some(o) = &item.observacao {
            f.texto(&format!("  {o}"), Alinhamento::Esquerda, &[]);
        }
    }
    f.separador('-');
    if v.desconto > Escala4::ZERO || v.acrescimo > Escala4::ZERO {
        f.par("Subtotal R$", &reais(v.subtotal), None, &[], &[]);
    }
    if v.desconto > Escala4::ZERO {
        f.par("Desconto R$", &reais(v.desconto), None, &[], &[]);
    }
    if v.acrescimo > Escala4::ZERO {
        f.par("Acréscimo R$", &reais(v.acrescimo), None, &[], &[]);
    }
    f.par(
        "Total R$",
        &reais(v.total),
        None,
        &[Estilo::Negrito],
        &[Estilo::Negrito],
    );
    for p in venda.pagamentos_validos() {
        let forma: Registro<FormaPagamento> = buscar(&estado.pool, p.forma_pagamento_id).await?;
        f.par(&forma.dados.descricao, &reais(p.valor), Some('.'), &[], &[]);
    }
    if v.troco > Escala4::ZERO {
        f.par("Troco R$", &reais(v.troco), None, &[], &[]);
    }
    f.corte();
    Ok(CupomFormatado {
        versao: "1".into(),
        colunas: largura.colunas,
        colunas_condensado: largura.condensado,
        vias: vec![ViaFormatada {
            via: Via::Consumidor,
            linhas: f.concluir(),
        }],
    })
}

/// Comprovante em PDF.
pub fn comprovante_em_pdf(comprovante: &CupomFormatado) -> Result<Vec<u8>, ErroApi> {
    Ok(nfce_pdf(comprovante, &OpcoesPdfCupom::default())?)
}
