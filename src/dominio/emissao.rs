//! Emissão de NF-e e NFC-e (plano §7.1): verificar → reservar o número → preparar → assinar →
//! validar no XSD → **gravar** → transmitir. Cada passo fica gravado antes do seguinte: se o
//! processo cair, a nota é retomada do ponto em que parou.

use std::sync::Arc;

use dfe::comum::{ChaveAcesso, Modelo as ModeloLib, Valor};
use dfe::comunicacao::ErroComunicacao;
use dfe::comunicacao::retorno::RetornoAutorizacao;
use dfe::entidade::{Emissao, FormaPagamento, Nota as NotaLib, Svc};
use dfe::operacao::{Contexto, NotaPreparada, XmlAssinado, XmlValidado};

use super::contexto::{self, NOTA};
use super::montagem::Montada;
use super::numeracao;
use crate::db::repositorio::cadastro::Registro;
use crate::db::repositorio::emitentes::{Emitente, Serie};
use crate::db::repositorio::notas::{
    self, Assinatura, Dono, Mudanca, Nota, NovaNota, Situacao, TipoEmissao, TipoXml,
};
use crate::db::repositorio::vendas;
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;

/// O que emitir.
#[derive(Debug)]
pub struct Pedido {
    /// Emitente.
    pub emitente: Registro<Emitente>,
    /// Série em que a nota sai.
    pub serie: Serie,
    /// Nota montada.
    pub montada: Montada,
    /// Venda que a nota documenta (fechada na mesma transação).
    pub venda_id: Option<i64>,
    /// Caixa.
    pub caixa_id: Option<i64>,
    /// Chave de idempotência do pedido.
    pub idempotencia: Option<String>,
}

/// Resultado do envio à SEFAZ, já gravado na nota.
#[derive(Debug)]
pub enum Envio {
    /// A SEFAZ respondeu: a nota está na situação dada.
    Respondido(Situacao),
    /// Falha de comunicação: a nota não chegou (`assinada`) ou pode ter chegado (`incerta`).
    Falha(ErroComunicacao),
}

/// Emite e devolve o id da nota, que pode ter sido autorizada, rejeitada ou ficado pendente: a
/// situação está no registro. `Err` só quando nenhum número foi reservado ou o XML não passou
/// no XSD.
pub async fn emitir(estado: &AppState, pedido: Pedido) -> Result<i64, ErroApi> {
    let ctx = contexto::obter(estado, pedido.emitente.id).await?;
    let Montada { mut nota, produtos } = pedido.montada;
    nota.serie = u16::try_from(pedido.serie.serie)
        .map_err(|_| ErroApi::campo("serie", "a série vai até 999"))?;

    // Regras, tabelas e cálculo, com um número qualquer: um erro aqui não consome numeração.
    let previa = ctx.preparar(nota).await?;
    conferir_pagamentos(&previa.nota, previa.calculo.totais.valor_nota)?;
    let mut nota = previa.nota;
    nota.codigo = None;

    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let numero = numeracao::reservar(&mut tx, pedido.serie.id).await?;
    nota.numero = u32::try_from(numero).map_err(|e| ErroApi::Interno(e.to_string()))?;
    let destinatario = nota.destinatario.as_ref().map(|d| &d.pessoa);
    let id = notas::inserir(
        &mut tx,
        &NovaNota {
            emitente_id: pedido.emitente.id,
            venda_id: pedido.venda_id,
            caixa_id: pedido.caixa_id,
            modelo: pedido.serie.modelo,
            ambiente: pedido.emitente.dados.ambiente,
            serie: pedido.serie.serie,
            numero,
            data_emissao: Instante(nota.data_emissao.valor().to_utc()),
            destinatario_documento: destinatario
                .and_then(|p| p.documento.as_ref())
                .map(|d| d.como_str()),
            destinatario_nome: destinatario.and_then(|p| p.nome.as_deref()),
            valor_total: notas::valor_da_nota(&previa.calculo),
            payload: &serde_json::to_string(&nota)?,
            idempotencia_chave: pedido.idempotencia.as_deref(),
        },
    )
    .await?;
    notas::gravar_calculo(&mut tx, id, &nota, &previa.calculo, &produtos).await?;
    if let Some(venda) = pedido.venda_id {
        vendas::finalizar(&mut tx, venda, Instante(estado.agora())).await?;
    }
    // Ninguém mais mexe na nota enquanto ela é emitida.
    let _trava = estado.travas.tentar(Trava::Nota(id));
    tx.commit().await?;

    assinar_e_transmitir(estado, &ctx, id, nota).await?;
    Ok(id)
}

/// Assina, grava e transmite uma nota já numerada.
pub async fn assinar_e_transmitir(
    estado: &AppState,
    ctx: &Arc<Contexto>,
    id: i64,
    nota: NotaLib,
) -> Result<(), ErroApi> {
    let (_, xml) = assinar(estado, ctx, id, nota).await?;
    transmitir(estado, ctx, id, &xml).await?;
    Ok(())
}

/// A soma dos pagamentos precisa cobrir o total da nota.
pub fn conferir_pagamentos(nota: &NotaLib, total: Valor) -> Result<(), ErroApi> {
    if nota.modelo != ModeloLib::Nfce
        || nota
            .pagamentos
            .iter()
            .any(|p| p.forma == FormaPagamento::SemPagamento)
    {
        return Ok(());
    }
    let pago: Valor = nota.pagamentos.iter().map(|p| p.valor).sum();
    if pago < total {
        return Err(ErroApi::campo(
            "pagamentos",
            format!(
                "a soma dos pagamentos (R$ {}) é menor que o total da nota (R$ {})",
                pago.exibir(),
                total.exibir()
            ),
        ));
    }
    Ok(())
}

/// Prepara (chave), assina e valida no XSD a nota numerada e grava o XML: `criada` →
/// `assinada`. Uma falha aqui é bug ou dado que escapou das regras: a nota fica `rejeitada`
/// localmente e pode ser reemitida ou descartada.
pub async fn assinar(
    estado: &AppState,
    ctx: &Contexto,
    id: i64,
    nota: NotaLib,
) -> Result<(NotaPreparada, XmlValidado), ErroApi> {
    let resultado = async {
        let preparada = ctx.preparar(nota).await?;
        let xml = ctx.validar(ctx.assinar(ctx.gerar_xml(&preparada)?)?)?;
        Ok::<_, dfe::Erro>((preparada, xml))
    }
    .await;
    match resultado {
        Ok((preparada, xml)) => {
            let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
            notas::transicionar(
                &mut tx,
                id,
                &[Situacao::Criada],
                &Mudanca::para(Situacao::Assinada),
            )
            .await?;
            gravar_assinada(&mut tx, id, &preparada, &xml, None).await?;
            tx.commit().await?;
            Ok((preparada, xml))
        }
        Err(erro) => Err(rejeitar_localmente(estado, id, erro).await?),
    }
}

/// Grava a chave, o *snapshot* e o XML assinado.
pub async fn gravar_assinada(
    conexao: &mut sqlx::SqliteConnection,
    id: i64,
    preparada: &NotaPreparada,
    xml: &XmlValidado,
    contingencia_id: Option<i64>,
) -> Result<(), ErroApi> {
    let assinado = xml.assinado();
    notas::gravar_assinatura(
        conexao,
        id,
        &Assinatura {
            chave: assinado.chave.como_str(),
            tipo_emissao: tipo_de_emissao(&preparada.nota.emissao),
            contingencia_id,
            qrcode: assinado.qrcode.as_deref(),
            url_consulta: assinado.url_consulta.as_deref(),
            payload: &serde_json::to_string(&preparada.nota)?,
        },
    )
    .await?;
    notas::gravar_xml(conexao, Dono::Nota(id), TipoXml::Assinado, xml.xml()).await
}

fn tipo_de_emissao(emissao: &Emissao) -> TipoEmissao {
    match emissao {
        Emissao::Svc {
            ambiente: Svc::An, ..
        } => TipoEmissao::SvcAn,
        Emissao::Svc {
            ambiente: Svc::Rs, ..
        } => TipoEmissao::SvcRs,
        Emissao::ContingenciaOffline { .. } => TipoEmissao::Offline,
        Emissao::Normal | Emissao::Epec { .. } => TipoEmissao::Normal,
    }
}

/// Marca a nota `rejeitada` sem `cStat` e devolve o erro para a resposta.
pub async fn rejeitar_localmente(
    estado: &AppState,
    id: i64,
    erro: dfe::Erro,
) -> Result<ErroApi, ErroApi> {
    let mensagens: Vec<String> = match &erro {
        dfe::Erro::Xsd(erros) => erros.iter().map(ToString::to_string).collect(),
        dfe::Erro::Validacao(violacoes) => violacoes.iter().map(ToString::to_string).collect(),
        outro => vec![outro.to_string()],
    };
    let motivo = mensagens.join("; ");
    tracing::error!(nota = id, %motivo, "a nota não passou na assinatura ou no XSD");
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    notas::transicionar(
        &mut tx,
        id,
        &[Situacao::Criada, Situacao::Assinada],
        &Mudanca::motivo(Situacao::Rejeitada, &motivo),
    )
    .await?;
    tx.commit().await?;
    Ok(ErroApi::Xsd {
        nota_id: id,
        erros: mensagens,
    })
}

/// Transmite a nota assinada e grava o resultado.
pub async fn transmitir(
    estado: &AppState,
    ctx: &Contexto,
    id: i64,
    xml: &XmlValidado,
) -> Result<Envio, ErroApi> {
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    notas::transicionar(
        &mut tx,
        id,
        &[Situacao::Assinada],
        &Mudanca::para(Situacao::Transmitindo),
    )
    .await?;
    tx.commit().await?;
    let retorno = NOTA.scope(id, ctx.autorizar(xml)).await;
    concluir_envio(estado, id, retorno).await
}

/// Grava o resultado do envio de uma nota `transmitindo`.
async fn concluir_envio(
    estado: &AppState,
    id: i64,
    retorno: Result<RetornoAutorizacao, dfe::Erro>,
) -> Result<Envio, ErroApi> {
    let de = [Situacao::Transmitindo];
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let envio = match retorno {
        Ok(RetornoAutorizacao::Autorizada {
            protocolo,
            xml_processado,
        }) => {
            let m = Mudanca::sefaz(Situacao::Autorizada, protocolo.status, &protocolo.motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            gravar_autorizacao(
                &mut tx,
                id,
                protocolo.numero.as_deref(),
                protocolo.recebimento.valor().to_utc().into(),
                &xml_processado,
            )
            .await?;
            Envio::Respondido(Situacao::Autorizada)
        }
        Ok(RetornoAutorizacao::Denegada {
            protocolo,
            xml_processado,
        }) => {
            let m = Mudanca::sefaz(Situacao::Denegada, protocolo.status, &protocolo.motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            gravar_autorizacao(
                &mut tx,
                id,
                protocolo.numero.as_deref(),
                protocolo.recebimento.valor().to_utc().into(),
                &xml_processado,
            )
            .await?;
            Envio::Respondido(Situacao::Denegada)
        }
        Ok(RetornoAutorizacao::Rejeitada { cstat, motivo }) => {
            let m = Mudanca::sefaz(Situacao::Rejeitada, cstat, &motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Respondido(Situacao::Rejeitada)
        }
        Ok(RetornoAutorizacao::EmProcessamento { recibo, .. }) => {
            let m = Mudanca::motivo(Situacao::Incerta, "lote em processamento");
            notas::transicionar(&mut tx, id, &de, &m).await?;
            sqlx::query("UPDATE notas SET recibo = ? WHERE id = ?")
                .bind(recibo)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            Envio::Respondido(Situacao::Incerta)
        }
        Ok(RetornoAutorizacao::Duplicidade { cstat, motivo, .. }) => {
            let m = Mudanca::sefaz(Situacao::Incerta, cstat, &motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Respondido(Situacao::Incerta)
        }
        Err(dfe::Erro::Comunicacao(erro)) => {
            let texto = erro.to_string();
            let para = if erro.situacao_incerta() {
                Situacao::Incerta
            } else {
                Situacao::Assinada
            };
            let m = Mudanca::para(para).detalhe(&texto);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Falha(erro)
        }
        Err(outro) => {
            // Sem endereço do webservice, a nota nem saiu; qualquer outro erro pode ter
            // acontecido depois de a SEFAZ receber.
            let para = if matches!(outro, dfe::Erro::Provedor(_)) {
                Situacao::Assinada
            } else {
                Situacao::Incerta
            };
            let texto = outro.to_string();
            let m = Mudanca::para(para).detalhe(&texto);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            tx.commit().await?;
            return Err(outro.into());
        }
    };
    tx.commit().await?;
    Ok(envio)
}

/// Grava o protocolo e o `nfeProc`.
pub async fn gravar_autorizacao(
    conexao: &mut sqlx::SqliteConnection,
    id: i64,
    protocolo: Option<&str>,
    data: Instante,
    nfe_proc: &str,
) -> Result<(), ErroApi> {
    notas::gravar_protocolo(conexao, id, protocolo, data).await?;
    notas::gravar_xml(conexao, Dono::Nota(id), TipoXml::Autorizado, nfe_proc).await
}

/// XML assinado de uma nota gravada, revalidado no XSD.
pub async fn xml_assinado(
    estado: &AppState,
    ctx: &Contexto,
    nota: &Nota,
) -> Result<XmlValidado, ErroApi> {
    let sem_xml = || ErroApi::Conflito(format!("a nota {} não tem XML assinado", nota.id));
    let xml = notas::ler_xml(&estado.pool, Dono::Nota(nota.id), TipoXml::Assinado)
        .await?
        .ok_or_else(sem_xml)?;
    let chave = nota.chave.as_deref().ok_or_else(sem_xml)?;
    let chave = ChaveAcesso::analisar(chave).map_err(|e| ErroApi::Interno(e.to_string()))?;
    let modelo = nota.modelo.da_lib().ok_or_else(sem_xml)?;
    Ok(ctx.validar(XmlAssinado {
        chave,
        modelo,
        xml,
        digest: String::new(),
        qrcode: nota.qrcode.clone(),
        url_consulta: nota.url_consulta.clone(),
    })?)
}
