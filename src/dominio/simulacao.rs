//! Simulação dos tributos de um perfil, para conferência do contador: monta uma nota de um
//! item e devolve o cálculo da Lib, sem emitir nada.

use chrono::NaiveDate;
use dfe::calculo::{ItemCalculado, Totais, calcular};
use dfe::comum::{Cfop, DataHora, Modelo, Ncm, Origem, PrecoUnitario, Quantidade, Uf};
use dfe::entidade::{Item, Nota, Produto};
use dfe::provedor::resolver::resolver_tributacao;
use serde::Serialize;

use super::montagem;
use super::tributacao::{self, Operacao};
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::Registro;
use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::perfis::Perfil;
use crate::erro::ErroApi;
use crate::estado::Estado;

/// O que simular.
#[derive(Debug, Clone)]
pub struct Pedido {
    /// Valor unitário.
    pub valor: Escala4,
    /// Quantidade.
    pub quantidade: Escala4,
    /// UF do destinatário.
    pub uf_destino: Option<String>,
    /// Data da operação.
    pub data: Option<NaiveDate>,
    /// NCM.
    pub ncm: Option<String>,
    /// Origem da mercadoria (0 a 8).
    pub origem: u8,
}

/// Tributos calculados.
#[derive(Debug, Serialize)]
pub struct Simulacao {
    /// CFOP da operação.
    pub cfop: u16,
    /// CST ou CSOSN do ICMS.
    pub icms_codigo: String,
    /// Valores do item.
    pub item: ItemCalculado,
    /// Totais da nota.
    pub totais: Totais,
}

/// Calcula os tributos de um item. Interestadual é simulada como NF-e (a NFC-e é só interna).
pub async fn simular(
    estado: &Estado,
    emitente: &Registro<Emitente>,
    perfil: &Perfil,
    pedido: Pedido,
) -> Result<Simulacao, ErroApi> {
    let invalido =
        |campo: &'static str| move |e: dfe::comum::ErroValor| ErroApi::campo(campo, e.to_string());
    let emitente_lib = montagem::emitente(estado, &emitente.dados).await?;
    let uf_emitente = montagem::uf(&emitente_lib);
    let uf_destino = match &pedido.uf_destino {
        Some(uf) => Some(uf.parse::<Uf>().map_err(invalido("uf_destino"))?),
        None => uf_emitente,
    };
    let interna = uf_destino == uf_emitente;
    let modelo = if interna { Modelo::Nfce } else { Modelo::Nfe };
    let agora = estado.agora().with_timezone(&crate::tempo::fuso());
    let data = pedido.data.unwrap_or_else(|| agora.date_naive());
    let emissao = data
        .and_hms_opt(12, 0, 0)
        .and_then(|d| d.and_local_timezone(*agora.offset()).single())
        .unwrap_or(agora);
    let operacao = Operacao {
        modelo,
        regime: emitente.dados.regime.into(),
        data,
    };
    let origem = Origem::de_codigo(pedido.origem).map_err(invalido("origem"))?;
    let tributacao = tributacao::montar(perfil, origem, operacao).map_err(ErroApi::validacao)?;
    let icms_codigo = tributacao
        .icms
        .as_ref()
        .map(|i| i.codigo().to_string())
        .unwrap_or_default();
    let cfop: Cfop =
        montagem::cfop(perfil, interna).map_err(|m| ErroApi::campo("uf_destino", m))?;
    let ncm = Ncm::novo(pedido.ncm.as_deref().unwrap_or("00")).map_err(invalido("ncm"))?;
    let mut nota = Nota::nova(modelo, 1, 1, DataHora::new(emissao), emitente_lib);
    nota.consumidor_final = true;
    nota.itens.push(Item::new(
        Produto::new("1", "SIMULACAO", ncm, "UN"),
        cfop,
        Quantidade::new(pedido.quantidade.para_decimal()),
        PrecoUnitario::new(pedido.valor.para_decimal()),
        tributacao,
    ));
    resolver_tributacao(&mut nota, estado.provedor.as_ref()).await?;
    let mut calculo = calcular(&nota)?;
    Ok(Simulacao {
        cfop: cfop.valor(),
        icms_codigo,
        item: calculo.itens.remove(0),
        totais: calculo.totais,
    })
}
