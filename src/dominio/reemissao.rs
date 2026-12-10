//! O que fazer com uma nota recusada: corrigir e reemitir com o mesmo número ou descartar.

use dfe::entidade::{Emissao, Nota as NotaLib};
use serde::Deserialize;
use serde_json::Value;

use super::contexto;
use super::emissao;
use super::montagem;
use super::nfse;
use crate::db::repositorio::cadastro::{Registro, buscar, mesclar};
use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::notas::{self, Mudanca, Nota, Situacao, TipoEmissao};
use crate::db::repositorio::vendas;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::rotas::extrair::de_json;

/// Correção de uma nota rejeitada.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reemissao {
    /// *Merge patch* sobre a entidade da nota (o *snapshot* gravado).
    #[serde(default)]
    pub correcoes: Option<Value>,
    /// Monta a nota de novo a partir da venda, com o cadastro de hoje.
    #[serde(default)]
    pub remontar: bool,
}

/// Campos que identificam a nota e não mudam na correção.
const FIXOS: [&str; 5] = ["modelo", "serie", "numero", "emissao", "codigo"];

/// Corrige e reemite a nota rejeitada, com o mesmo número. Devolve o id da nota que vale
/// (outra, se a SEFAZ não responder: ver [`emissao::processar`]).
pub async fn reemitir(estado: &AppState, id: i64, pedido: Reemissao) -> Result<i64, ErroApi> {
    let _trava = estado
        .travas
        .tentar(Trava::Nota(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a nota {id} está sendo processada")))?;
    let nota = notas::nota(&estado.pool, id).await?;
    exigir(&nota, &[Situacao::Rejeitada])?;
    if nota.modelo == Modelo::Nfse {
        if pedido.remontar {
            return Err(ErroApi::campo("remontar", "só para NFC-e: use correcoes"));
        }
        nfse::reemitir(estado, &nota, pedido.correcoes).await?;
        return Ok(id);
    }
    let ctx = contexto::da_nota(estado, &nota).await?;
    let gravada: NotaLib = notas::payload(&estado.pool, id).await?;
    let mut produtos = notas::produtos(&estado.pool, id).await?;
    let mut nova = if pedido.remontar {
        let montada = remontar(estado, &nota).await?;
        produtos = montada.produtos;
        montada.nota
    } else {
        gravada.clone()
    };
    if let Some(correcoes) = pedido.correcoes {
        nova = corrigir(nova, correcoes)?;
    }
    nova.emitente.pessoa.documento = gravada.emitente.pessoa.documento;
    nova.modelo = gravada.modelo;
    nova.serie = gravada.serie;
    nova.numero = gravada.numero;
    if nota.tipo_emissao == TipoEmissao::Offline {
        // O consumidor já levou o cupom: a chave precisa ser a mesma.
        nova.emissao = gravada.emissao;
        nova.codigo = gravada.codigo;
        nova.data_emissao = gravada.data_emissao;
    } else {
        let agora = montagem::agora_do_emitente(estado, &nova.emitente).await?;
        nova.emissao = Emissao::Normal;
        nova.codigo = None;
        nova.data_emissao = dfe::comum::DataHora::new(agora);
    }
    produtos.resize(nova.itens.len(), None);

    // Como na emissão: um erro aqui não muda nada.
    let mut previa = ctx.preparar(nova).await?;
    emissao::conferir_pagamentos(&previa.nota, previa.calculo.totais.valor_nota)?;
    if nota.tipo_emissao != TipoEmissao::Offline {
        previa.nota.codigo = None;
    }
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    notas::transicionar(
        &mut tx,
        id,
        &[Situacao::Rejeitada],
        &Mudanca::para(Situacao::Criada).detalhe("reemissão"),
    )
    .await?;
    notas::regravar(&mut tx, id, &previa.nota).await?;
    notas::gravar_calculo(&mut tx, id, &previa.nota, &previa.calculo, &produtos).await?;
    tx.commit().await?;
    emissao::processar(estado, &ctx, id, previa.nota).await
}

/// Monta de novo a nota da venda.
async fn remontar(estado: &AppState, nota: &Nota) -> Result<montagem::Montada, ErroApi> {
    let Some(venda) = nota.venda_id else {
        return Err(ErroApi::campo(
            "remontar",
            "só para nota de venda: use correcoes",
        ));
    };
    if nota.modelo != Modelo::Nfce {
        return Err(ErroApi::campo("remontar", "só para NFC-e: use correcoes"));
    }
    let emitente: Registro<Emitente> = buscar(&estado.pool, nota.emitente_id).await?;
    let venda = vendas::completa(&estado.pool, venda).await?;
    montagem::nfce_da_venda(estado, &emitente, &venda).await
}

fn corrigir(nota: NotaLib, correcoes: Value) -> Result<NotaLib, ErroApi> {
    let Some(objeto) = correcoes.as_object() else {
        return Err(ErroApi::campo(
            "correcoes",
            "envie um objeto com os campos a mudar",
        ));
    };
    if let Some(fixo) = FIXOS.iter().find(|c| objeto.contains_key(**c)) {
        return Err(ErroApi::campo(
            format!("correcoes.{fixo}"),
            "não muda na reemissão",
        ));
    }
    let mut json = serde_json::to_value(nota)?;
    mesclar(&mut json, correcoes);
    de_json(json).map_err(|e| e.com_prefixo("correcoes."))
}

/// Abandona uma nota que a SEFAZ não autorizou. O número fica para inutilizar.
pub async fn descartar(estado: &AppState, id: i64) -> Result<Nota, ErroApi> {
    let _trava = estado
        .travas
        .tentar(Trava::Nota(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a nota {id} está sendo processada")))?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    notas::transicionar(
        &mut tx,
        id,
        &[Situacao::Rejeitada, Situacao::Criada, Situacao::Assinada],
        &Mudanca::para(Situacao::Descartada),
    )
    .await?;
    tx.commit().await?;
    notas::nota(&estado.pool, id).await
}

/// `409` se a nota não está numa das situações.
pub fn exigir(nota: &Nota, situacoes: &[Situacao]) -> Result<(), ErroApi> {
    if situacoes.contains(&nota.situacao) {
        return Ok(());
    }
    Err(ErroApi::Conflito(format!(
        "a nota {} está {}",
        nota.id, nota.situacao
    )))
}
