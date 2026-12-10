//! Emissão de NF-e e NFC-e (plano §7.1): verificar → reservar o número → preparar → assinar →
//! validar no XSD → **gravar** → transmitir. Cada passo fica gravado antes do seguinte: se o
//! processo cair, a nota é retomada do ponto em que parou.

use dfe::comum::{ChaveAcesso, DataHora, Modelo as ModeloLib, Valor};
use dfe::comunicacao::ErroComunicacao;
use dfe::comunicacao::retorno::{self, Protocolo, RetornoAutorizacao};
use dfe::entidade::{Emissao, FormaPagamento, Nota as NotaLib, Svc};
use dfe::operacao::{Contexto, NotaPreparada, XmlAssinado, XmlValidado};
use sqlx::SqliteConnection;

use super::contexto::{self, NOTA};
use super::montagem::{self, Montada};
use super::{alertas, contingencia, nfse, notificacoes, numeracao};
use crate::db::repositorio::alertas::Severidade;
use crate::db::repositorio::cadastro::Registro;
use crate::db::repositorio::contingencias::{self, Contingencia, TipoContingencia};
use crate::db::repositorio::emitentes::{Emitente, Serie};
use crate::db::repositorio::notas::{
    self, Assinatura, Dono, Mudanca, Nota, NovaNota, Situacao, TipoEmissao, TipoXml,
};
use crate::db::repositorio::tarefas;
use crate::db::repositorio::vendas;
use crate::db::tipos::{Ambiente, Modelo};
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;
use crate::travas::Guarda;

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
    /// Falha de comunicação: a nota não chegou (`assinada`), pode ter chegado (`incerta`) ou
    /// continua em `contingencia`.
    Falha(ErroComunicacao),
}

/// Emite e devolve o id da nota, que pode ter sido autorizada, emitida em contingência,
/// rejeitada ou ficado pendente: a situação está no registro. `Err` só quando nenhum número
/// foi reservado ou o XML não passou no XSD.
pub async fn emitir(estado: &AppState, pedido: Pedido) -> Result<i64, ErroApi> {
    let ctx = contexto::obter(estado, pedido.emitente.id).await?;
    let Montada { mut nota, produtos } = pedido.montada;
    nota.serie = u16::try_from(pedido.serie.serie)
        .map_err(|_| ErroApi::campo("serie", "a série vai até 999"))?;

    // Regras, tabelas e cálculo, com um número qualquer: um erro aqui não consome numeração.
    let mut previa = ctx.preparar(nota).await?;
    conferir_pagamentos(&previa.nota, previa.calculo.totais.valor_nota)?;
    previa.nota.codigo = None;

    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let numero = numeracao::reservar(&mut tx, pedido.serie.id).await?;
    previa.nota.numero = u32::try_from(numero).map_err(|e| ErroApi::Interno(e.to_string()))?;
    let origem = Origem {
        emitente_id: pedido.emitente.id,
        venda_id: pedido.venda_id,
        caixa_id: pedido.caixa_id,
        modelo: pedido.serie.modelo,
        ambiente: pedido.emitente.dados.ambiente,
        idempotencia: pedido.idempotencia,
    };
    let id = inserir(&mut tx, &origem, &previa, &produtos).await?;
    if let Some(venda) = pedido.venda_id {
        vendas::finalizar(&mut tx, venda, Instante(estado.agora())).await?;
    }
    // Ninguém mais mexe na nota enquanto ela é emitida.
    let _trava = estado.travas.tentar(Trava::Nota(id));
    tx.commit().await?;

    processar(estado, &ctx, id, previa.nota).await
}

/// De onde a nota veio.
struct Origem {
    emitente_id: i64,
    venda_id: Option<i64>,
    caixa_id: Option<i64>,
    modelo: Modelo,
    ambiente: Ambiente,
    idempotencia: Option<String>,
}

/// Grava a nota numerada, no estado `criada`.
async fn inserir(
    conexao: &mut SqliteConnection,
    origem: &Origem,
    preparada: &NotaPreparada,
    produtos: &[Option<i64>],
) -> Result<i64, ErroApi> {
    let nota = &preparada.nota;
    let destinatario = nota.destinatario.as_ref().map(|d| &d.pessoa);
    let id = notas::inserir(
        conexao,
        &NovaNota {
            emitente_id: origem.emitente_id,
            venda_id: origem.venda_id,
            caixa_id: origem.caixa_id,
            modelo: origem.modelo,
            ambiente: origem.ambiente,
            serie: i64::from(nota.serie),
            numero: i64::from(nota.numero),
            data_emissao: Instante(nota.data_emissao.valor().to_utc()),
            destinatario_documento: destinatario
                .and_then(|p| p.documento.as_ref())
                .map(|d| d.como_str()),
            destinatario_nome: destinatario.and_then(|p| p.nome.as_deref()),
            valor_total: notas::valor_da_nota(&preparada.calculo),
            payload: &serde_json::to_string(nota)?,
            idempotencia_chave: origem.idempotencia.as_deref(),
        },
    )
    .await?;
    notas::gravar_calculo(conexao, id, nota, &preparada.calculo, produtos).await?;
    Ok(id)
}

/// Assina e transmite uma nota `criada`. Com uma contingência aberta, ou se a SEFAZ não
/// responder, a emite em contingência. Devolve o id da nota que vale: a mesma ou, quando não
/// se sabe se a primeira chegou à SEFAZ, a que a substitui com outro número.
pub async fn processar(
    estado: &AppState,
    ctx: &Contexto,
    id: i64,
    nota: NotaLib,
) -> Result<i64, ErroApi> {
    let registro = notas::nota(&estado.pool, id).await?;
    // Uma nota que já era de contingência (rejeitada e corrigida) só precisa ser transmitida.
    let aberta = if nota.emissao == Emissao::Normal {
        contingencias::aberta(&estado.pool, registro.emitente_id, registro.modelo).await?
    } else {
        None
    };
    let criada = Situacao::Criada;
    let (preparada, xml) = assinar(estado, ctx, &registro, criada, nota, aberta.as_ref()).await?;
    if aberta.is_some_and(|c| c.tipo == TipoContingencia::Offline) {
        return Ok(id);
    }
    match transmitir(estado, ctx, id, &xml).await? {
        Envio::Falha(erro) => em_contingencia(estado, ctx, id, preparada, &erro).await,
        Envio::Respondido(_) => Ok(id),
    }
}

/// Retoma uma nota `criada` que não chegou a ser assinada (o processo parou no meio).
pub async fn retomar(estado: &AppState, registro: &Nota) -> Result<i64, ErroApi> {
    if registro.modelo == Modelo::Nfse {
        nfse::retomar(estado, registro).await?;
        return Ok(registro.id);
    }
    let ctx = contexto::da_nota(estado, registro).await?;
    let mut nota: NotaLib = notas::payload(&estado.pool, registro.id).await?;
    if nota.emissao == Emissao::Normal {
        // Ninguém viu a nota ainda: ela sai com a data de agora.
        let agora = montagem::agora_do_emitente(estado, &nota.emitente).await?;
        nota.data_emissao = DataHora::new(agora);
        nota.codigo = None;
    }
    let mut conexao = estado.pool.acquire().await?;
    notas::regravar(&mut conexao, registro.id, &nota).await?;
    drop(conexao);
    processar(estado, &ctx, registro.id, nota).await
}

/// Emite em contingência off-line a NFC-e que não conseguiu resposta da SEFAZ (plano §7.2).
async fn em_contingencia(
    estado: &AppState,
    ctx: &Contexto,
    id: i64,
    preparada: NotaPreparada,
    erro: &ErroComunicacao,
) -> Result<i64, ErroApi> {
    let nota = &preparada.nota;
    if nota.modelo != ModeloLib::Nfce
        || nota.emissao != Emissao::Normal
        || !estado.configuracoes().contingencia_automatica
        || !contingencia::justifica(erro)
    {
        return Ok(id);
    }
    let registro = notas::nota(&estado.pool, id).await?;
    let aberta = contingencia::abrir_automatica(estado, &registro, erro).await?;
    match registro.situacao {
        // Não chegou à SEFAZ: o mesmo número serve.
        Situacao::Assinada => {
            let de = Situacao::Assinada;
            assinar(estado, ctx, &registro, de, preparada.nota, Some(&aberta)).await?;
            Ok(id)
        }
        // Pode ter chegado: sai com outro número, e a reconciliação resolve a primeira.
        Situacao::Incerta => {
            let (nova, _trava, nota) = substituir(estado, &registro, preparada).await?;
            let de = Situacao::Criada;
            assinar(estado, ctx, &nova, de, nota, Some(&aberta)).await?;
            Ok(nova.id)
        }
        _ => Ok(id),
    }
}

/// Cria a nota que substitui uma `incerta`, com o próximo número da série.
async fn substituir(
    estado: &AppState,
    original: &Nota,
    mut preparada: NotaPreparada,
) -> Result<(Nota, Option<Guarda>, NotaLib), ErroApi> {
    let produtos = notas::produtos(&estado.pool, original.id).await?;
    let origem = Origem {
        emitente_id: original.emitente_id,
        venda_id: original.venda_id,
        caixa_id: original.caixa_id,
        modelo: original.modelo,
        ambiente: original.ambiente,
        idempotencia: notas::idempotencia(&estado.pool, original.id).await?,
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let numero = numeracao::reservar_na_serie_de(&mut tx, original).await?;
    preparada.nota.numero = u32::try_from(numero).map_err(|e| ErroApi::Interno(e.to_string()))?;
    preparada.nota.codigo = None;
    let id = inserir(&mut tx, &origem, &preparada, &produtos).await?;
    notas::gravar_substituta(&mut tx, original.id, id).await?;
    let trava = estado.travas.tentar(Trava::Nota(id));
    tx.commit().await?;
    let nova = notas::nota(&estado.pool, id).await?;
    Ok((nova, trava, preparada.nota))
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

/// Prepara (chave), assina e valida no XSD a nota numerada e grava o XML: passa a `assinada`
/// ou, na contingência off-line, a `contingencia`. Uma falha aqui é bug ou dado que escapou
/// das regras: a nota fica `rejeitada` localmente e pode ser reemitida ou descartada.
async fn assinar(
    estado: &AppState,
    ctx: &Contexto,
    registro: &Nota,
    de: Situacao,
    nota: NotaLib,
    contingencia: Option<&Contingencia>,
) -> Result<(NotaPreparada, XmlValidado), ErroApi> {
    let resultado = async {
        let mut preparada = ctx.preparar(nota).await?;
        if let Some(c) = contingencia {
            preparada = contingencia::aplicar(ctx, preparada, c)?;
        }
        let xml = ctx.validar(ctx.assinar(ctx.gerar_xml(&preparada)?)?)?;
        Ok::<_, dfe::Erro>((preparada, xml))
    }
    .await;
    let (preparada, xml) = match resultado {
        Ok(pronta) => pronta,
        Err(erro) => return Err(rejeitar_localmente(estado, registro.id, erro).await?),
    };
    let off_line = contingencia.is_some_and(|c| c.tipo == TipoContingencia::Offline);
    let para = if off_line {
        Situacao::Contingencia
    } else {
        Situacao::Assinada
    };
    let contingencia_id = match contingencia {
        Some(c) => Some(c.id),
        None if preparada.nota.emissao != Emissao::Normal => registro.contingencia_id,
        None => None,
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    notas::transicionar(&mut tx, registro.id, &[de], &Mudanca::para(para)).await?;
    gravar_assinada(&mut tx, registro.id, &preparada, &xml, contingencia_id).await?;
    tx.commit().await?;
    if off_line {
        notificacoes::nota(estado, registro.id).await;
    }
    Ok((preparada, xml))
}

/// Grava a chave, o *snapshot* e o XML assinado.
async fn gravar_assinada(
    conexao: &mut SqliteConnection,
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
    notificacoes::nota(estado, id).await;
    let mensagem = format!("A nota {id} não passou na assinatura ou no XSD: {motivo}");
    alertas::abrir(estado, "falha_xsd", Severidade::Critico, Some(id), mensagem).await;
    Ok(ErroApi::Xsd {
        nota_id: id,
        erros: mensagens,
    })
}

/// Transmite a nota `assinada` ou em `contingencia` e grava o resultado.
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
        &[Situacao::Assinada, Situacao::Contingencia],
        &Mudanca::para(Situacao::Transmitindo),
    )
    .await?;
    tx.commit().await?;
    let retorno = NOTA.scope(id, ctx.autorizar(xml)).await;
    concluir_envio(estado, id, xml.chave(), retorno).await
}

/// Grava o resultado do envio de uma nota `transmitindo`.
pub async fn concluir_envio(
    estado: &AppState,
    id: i64,
    chave: &ChaveAcesso,
    retorno: Result<RetornoAutorizacao, dfe::Erro>,
) -> Result<Envio, ErroApi> {
    let de = [Situacao::Transmitindo];
    let off_line = notas::nota(&estado.pool, id).await?.tipo_emissao == TipoEmissao::Offline;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let envio = match retorno {
        Ok(
            RetornoAutorizacao::Autorizada {
                protocolo,
                xml_processado,
            }
            | RetornoAutorizacao::Denegada {
                protocolo,
                xml_processado,
            },
        ) => {
            let para = gravar_autorizacao(&mut tx, id, &de, &protocolo, &xml_processado).await?;
            Envio::Respondido(para)
        }
        Ok(RetornoAutorizacao::Rejeitada { cstat, motivo }) => {
            let m = Mudanca::sefaz(Situacao::Rejeitada, cstat, &motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Respondido(Situacao::Rejeitada)
        }
        Ok(RetornoAutorizacao::EmProcessamento { recibo, .. }) => {
            let m = Mudanca::motivo(Situacao::Incerta, "lote em processamento");
            notas::transicionar(&mut tx, id, &de, &m).await?;
            notas::gravar_recibo(&mut tx, id, &recibo).await?;
            Envio::Respondido(Situacao::Incerta)
        }
        // O número já é de outra nota na SEFAZ: consultar a chave desta não resolve.
        Ok(RetornoAutorizacao::Duplicidade {
            cstat,
            motivo,
            chave_existente,
        }) if cstat == 539 || chave_existente.as_ref().is_some_and(|c| c != chave) => {
            let m = Mudanca::sefaz(Situacao::Rejeitada, cstat, &motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Respondido(Situacao::Rejeitada)
        }
        Ok(RetornoAutorizacao::Duplicidade { cstat, motivo, .. }) => {
            let m = Mudanca::sefaz(Situacao::Incerta, cstat, &motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Respondido(Situacao::Incerta)
        }
        Err(dfe::Erro::Comunicacao(erro)) => {
            let texto = erro.to_string();
            let m = Mudanca::para(depois_da_falha(off_line, erro.situacao_incerta()));
            notas::transicionar(&mut tx, id, &de, &m.detalhe(&texto)).await?;
            Envio::Falha(erro)
        }
        Err(outro) => {
            // Sem endereço do webservice, a nota nem saiu; qualquer outro erro pode ter
            // acontecido depois de a SEFAZ receber.
            let incerta = !matches!(outro, dfe::Erro::Provedor(_));
            let texto = outro.to_string();
            let m = Mudanca::para(depois_da_falha(off_line, incerta));
            notas::transicionar(&mut tx, id, &de, &m.detalhe(&texto)).await?;
            tx.commit().await?;
            return Err(outro.into());
        }
    };
    tx.commit().await?;
    notificacoes::nota(estado, id).await;
    if let Envio::Respondido(situacao) = envio {
        avisar(estado, id, situacao).await?;
    }
    if matches!(envio, Envio::Respondido(Situacao::Autorizada)) {
        // Pode haver um cancelamento à espera.
        tarefas::antecipar(&estado.pool, id, Instante(estado.agora())).await?;
        estado.sinais.fila.notify_one();
    }
    // Pode haver o que consultar (incerta) ou substituir (autorizada).
    estado.sinais.reconciliador.notify_one();
    Ok(envio)
}

/// Situação depois de uma falha no envio. Uma nota off-line continua em contingência:
/// reenviar o mesmo XML não tem risco, porque a chave é a mesma.
fn depois_da_falha(off_line: bool, incerta: bool) -> Situacao {
    match (off_line, incerta) {
        (true, _) => Situacao::Contingencia,
        (false, true) => Situacao::Incerta,
        (false, false) => Situacao::Assinada,
    }
}

/// Alertas do resultado do envio.
async fn avisar(estado: &AppState, id: i64, situacao: Situacao) -> Result<(), ErroApi> {
    let nota = notas::nota(&estado.pool, id).await?;
    let recusada = matches!(situacao, Situacao::Rejeitada | Situacao::Denegada);
    let numero = format!("{}/{}", nota.serie, nota.numero);
    let motivo = nota.motivo.unwrap_or_default();
    let (tipo, mensagem) = if recusada && nota.tipo_emissao == TipoEmissao::Offline {
        (
            "rejeicao_contingencia",
            format!(
                "A nota {numero}, emitida em contingência, foi recusada: {motivo}. O consumidor \
                 já levou o cupom: corrija e reemita"
            ),
        )
    } else if nota.cstat == Some(539) {
        (
            "numero_duplicado",
            format!("O número {numero} já é de outra nota na SEFAZ: {motivo}"),
        )
    } else {
        return Ok(());
    };
    alertas::abrir(estado, tipo, Severidade::Critico, Some(id), mensagem).await;
    Ok(())
}

/// Grava a autorização ou a denegação: situação, protocolo e `nfeProc`.
pub async fn gravar_autorizacao(
    conexao: &mut SqliteConnection,
    id: i64,
    de: &[Situacao],
    protocolo: &Protocolo,
    nfe_proc: &str,
) -> Result<Situacao, ErroApi> {
    let para = if retorno::denegado(protocolo.status) {
        Situacao::Denegada
    } else {
        Situacao::Autorizada
    };
    let m = Mudanca::sefaz(para, protocolo.status, &protocolo.motivo);
    notas::transicionar(conexao, id, de, &m).await?;
    let data = Instante(protocolo.recebimento.valor().to_utc());
    notas::gravar_protocolo(conexao, id, protocolo.numero.as_deref(), data).await?;
    notas::gravar_xml(conexao, Dono::Nota(id), TipoXml::Autorizado, nfe_proc).await?;
    Ok(para)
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
