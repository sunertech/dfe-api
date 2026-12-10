//! Emissão de NF-e (modelo 55): avulsa (`POST /v1/nfe`) ou de uma venda.

use dfe::comum::{
    ChaveAcesso, DataHora, Documento, Modelo as ModeloLib, Operacao, Pais, Presenca, Uf,
};
use dfe::entidade::{
    Cobranca, Destinatario, Endereco as EnderecoLib, FinalidadeNota, Intermediador, Local,
    Nota as NotaLib, Pessoa, Referencia, Transporte,
};
use dfe::provedor::Localidades;
use serde::Deserialize;
use serde_json::{Value, json};

use super::avulsa::{self, ItemAvulso, PagamentoAvulso};
use super::emissao;
use super::montagem::{self, Montada};
use super::numeracao;
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::{Cadastro, Registro, buscar, procurar};
use crate::db::repositorio::caixas::Caixa;
use crate::db::repositorio::clientes::{self, BRASIL, Cliente, Endereco};
use crate::db::repositorio::emitentes;
use crate::db::repositorio::validacao::Erros;
use crate::db::repositorio::vendas::VendaCompleta;
use crate::db::tipos::{IndicadorIe, Modelo, TipoPessoa};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::rotas::extrair::de_json;

/// Destinatário com os dados no pedido, sem cadastro.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DestinatarioAvulso {
    /// CPF ou CNPJ.
    pub documento: String,
    /// Nome ou razão social.
    pub nome: String,
    /// Indicador da IE (padrão: não contribuinte).
    #[serde(default)]
    pub indicador_ie: Option<IndicadorIe>,
    /// Inscrição estadual.
    #[serde(default)]
    pub ie: Option<String>,
    /// Inscrição municipal.
    #[serde(default)]
    pub im: Option<String>,
    /// Inscrição SUFRAMA.
    #[serde(default)]
    pub suframa: Option<String>,
    /// E-mail.
    #[serde(default)]
    pub email: Option<String>,
    /// Telefone.
    #[serde(default)]
    pub telefone: Option<String>,
    /// Endereço.
    pub endereco: Endereco,
}

/// Pedido de NF-e.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PedidoNfe {
    /// Caixa.
    #[serde(default)]
    pub caixa_id: Option<i64>,
    /// Emitente (padrão: o do caixa ou o único ativo).
    #[serde(default)]
    pub emitente_id: Option<i64>,
    /// Série (padrão: a do caixa ou a primeira ativa).
    #[serde(default)]
    pub serie: Option<i64>,
    /// Natureza da operação.
    #[serde(default)]
    pub natureza: Option<String>,
    /// `saida` (padrão) ou `entrada`.
    #[serde(default)]
    pub operacao: Option<Operacao>,
    /// `normal` (padrão), `devolucao`, `complementar`, `ajuste` ou a entidade da DFe-Lib.
    #[serde(default)]
    pub finalidade: Option<Value>,
    /// Presença do comprador (padrão: presencial na venda; não se aplica nas demais).
    #[serde(default)]
    pub presenca: Option<Presenca>,
    /// Consumidor final? (padrão: destinatário não contribuinte)
    #[serde(default)]
    pub consumidor_final: Option<bool>,
    /// Saída ou entrada da mercadoria.
    #[serde(default)]
    pub data_saida: Option<DataHora>,
    /// Cliente cadastrado.
    #[serde(default)]
    pub cliente_id: Option<i64>,
    /// Endereço do cliente (padrão: o principal).
    #[serde(default)]
    pub endereco_id: Option<i64>,
    /// Destinatário sem cadastro.
    #[serde(default)]
    pub destinatario: Option<DestinatarioAvulso>,
    /// Itens.
    pub itens: Vec<ItemAvulso>,
    /// Pagamentos (sem nenhum: "sem pagamento").
    #[serde(default)]
    pub pagamentos: Vec<PagamentoAvulso>,
    /// Desconto da nota.
    #[serde(default)]
    pub desconto: Escala4,
    /// Acréscimo da nota (outras despesas).
    #[serde(default)]
    pub acrescimo: Escala4,
    /// Frete.
    #[serde(default)]
    pub frete: Escala4,
    /// Seguro.
    #[serde(default)]
    pub seguro: Escala4,
    /// Transporte (entidade da DFe-Lib).
    #[serde(default)]
    pub transporte: Option<Transporte>,
    /// Cobrança (entidade da DFe-Lib).
    #[serde(default)]
    pub cobranca: Option<Cobranca>,
    /// Documentos referenciados: chave de NF-e/NFC-e ou a entidade da DFe-Lib.
    #[serde(default)]
    pub referencias: Vec<Value>,
    /// Local de retirada (entidade da DFe-Lib).
    #[serde(default)]
    pub retirada: Option<Local>,
    /// Local de entrega (entidade da DFe-Lib).
    #[serde(default)]
    pub entrega: Option<Local>,
    /// Intermediador (entidade da DFe-Lib).
    #[serde(default)]
    pub intermediador: Option<Intermediador>,
    /// Informações complementares (padrão: a mensagem configurada).
    #[serde(default)]
    pub informacoes: Option<String>,
    /// Informações ao fisco.
    #[serde(default)]
    pub informacoes_fisco: Option<String>,
}

// ───────────────────────────── destinatário ─────────────────────────────

/// Destinatário cadastrado, no endereço dado ou no principal.
async fn do_cliente(
    estado: &AppState,
    id: i64,
    endereco_id: Option<i64>,
) -> Result<Destinatario, ErroApi> {
    let cliente = procurar::<Cliente>(&estado.pool, id)
        .await?
        .ok_or_else(|| ErroApi::campo("cliente_id", format!("{id} não existe")))?;
    let enderecos = clientes::enderecos(&estado.pool, id).await?;
    let endereco = match endereco_id {
        Some(e) => enderecos
            .into_iter()
            .find(|x| x.id == e)
            .ok_or_else(|| ErroApi::campo("endereco_id", "não é deste cliente"))?,
        None => enderecos
            .into_iter()
            .next()
            .ok_or_else(|| ErroApi::campo("cliente_id", "o cliente não tem endereço"))?,
    };
    destinatario(estado, "cliente.", &cliente.dados, &endereco.dados).await
}

/// Destinatário informado no pedido.
async fn do_pedido(estado: &AppState, d: DestinatarioAvulso) -> Result<Destinatario, ErroApi> {
    const PREFIXO: &str = "destinatario.";
    let tipo = match Documento::analisar(&d.documento) {
        Ok(Documento::Cpf(_)) => TipoPessoa::Fisica,
        Ok(Documento::Cnpj(_)) => TipoPessoa::Juridica,
        _ => {
            return Err(ErroApi::campo(
                "destinatario.documento",
                "informe um CPF ou CNPJ válido (estrangeiro: cadastre o cliente)",
            ));
        }
    };
    let mut cliente = Cliente {
        tipo,
        documento: Some(d.documento),
        nome: d.nome,
        fantasia: None,
        indicador_ie: d.indicador_ie.unwrap_or(IndicadorIe::NaoContribuinte),
        ie: d.ie,
        im: d.im,
        suframa: d.suframa,
        email: d.email,
        telefone: d.telefone,
    };
    let mut endereco = d.endereco;
    cliente
        .validar(estado, None)
        .await
        .map_err(|e| e.com_prefixo(PREFIXO))?;
    endereco
        .validar(estado)
        .await
        .map_err(|e| e.com_prefixo("destinatario.endereco."))?;
    destinatario(estado, PREFIXO, &cliente, &endereco).await
}

async fn destinatario(
    estado: &AppState,
    prefixo: &str,
    c: &Cliente,
    e: &Endereco,
) -> Result<Destinatario, ErroApi> {
    let campo = |nome: &str, m: String| ErroApi::campo(format!("{prefixo}{nome}"), m);
    let documento = c
        .documento_fiscal()
        .ok_or_else(|| campo("documento", "obrigatório na NF-e".into()))?;
    let codigo = u32::try_from(e.municipio_codigo)
        .ok()
        .and_then(|m| dfe::comum::CodigoIbge::new(m).ok())
        .ok_or_else(|| campo("endereco.municipio_codigo", "código inválido".into()))?;
    let municipio = estado
        .provedor
        .municipio(codigo)
        .await
        .map_err(|erro| campo("endereco.municipio_codigo", erro.to_string()))?;
    clientes::conferir_ie(c, municipio.uf).map_err(|m| campo("ie", m))?;
    let pais = if e.pais_codigo == BRASIL {
        Pais::brasil()
    } else {
        let nome: String = sqlx::query_scalar("SELECT nome FROM paises WHERE codigo = ?")
            .bind(e.pais_codigo)
            .fetch_one(&estado.pool)
            .await?;
        Pais {
            codigo_bacen: u16::try_from(e.pais_codigo)
                .map_err(|erro| ErroApi::Interno(erro.to_string()))?,
            nome,
        }
    };
    Ok(Destinatario {
        pessoa: Pessoa {
            documento: Some(documento),
            nome: Some(c.nome.clone()),
            endereco: Some(EnderecoLib {
                logradouro: e.logradouro.clone(),
                numero: e.numero.clone(),
                complemento: e.complemento.clone(),
                bairro: e.bairro.clone(),
                municipio,
                cep: e.cep.clone(),
                pais: Some(pais),
            }),
            telefone: c.telefone.clone(),
            email: c.email.clone(),
        },
        indicador_ie: c.indicador_ie.into(),
        ie: c.ie.clone(),
        im: c.im.clone(),
        suframa: c.suframa.clone(),
    })
}

/// Põe o destinatário na nota. Não contribuinte é consumidor final.
fn com_destinatario(nota: &mut NotaLib, d: Destinatario) {
    nota.consumidor_final = d.indicador_ie == dfe::comum::IndicadorIe::NaoContribuinte;
    nota.destinatario = Some(d);
}

/// A operação é dentro do estado? (pela UF do local de entrega ou do destinatário)
fn interna(nota: &NotaLib) -> bool {
    let uf = |p: &Pessoa| p.endereco.as_ref().map(|e| e.municipio.uf);
    let destino: Option<Uf> = nota
        .entrega
        .as_ref()
        .and_then(|l| uf(&l.pessoa))
        .or_else(|| nota.destinatario.as_ref().and_then(|d| uf(&d.pessoa)));
    destino.is_none() || destino == montagem::uf(&nota.emitente)
}

// ───────────────────────────── avulsa ─────────────────────────────

/// Emite a NF-e do pedido e devolve o id da nota.
pub async fn emitir(
    estado: &AppState,
    pedido: PedidoNfe,
    idempotencia: Option<String>,
) -> Result<i64, ErroApi> {
    let (caixa, emitente) =
        avulsa::emitente_do_pedido(estado, pedido.caixa_id, pedido.emitente_id).await?;
    let mut nota = montagem::nota_base(estado, &emitente, ModeloLib::Nfe).await?;
    let destinatario = match (pedido.cliente_id, pedido.destinatario) {
        (Some(id), None) => do_cliente(estado, id, pedido.endereco_id).await?,
        (None, Some(d)) => do_pedido(estado, d).await?,
        (Some(_), Some(_)) => {
            return Err(ErroApi::campo(
                "destinatario",
                "informe cliente_id ou destinatario, não os dois",
            ));
        }
        (None, None) => {
            return Err(ErroApi::campo(
                "destinatario",
                "obrigatório na NF-e: informe cliente_id ou destinatario",
            ));
        }
    };
    com_destinatario(&mut nota, destinatario);

    let mut e = Erros::new();
    if let Some(f) = pedido.finalidade {
        nota.finalidade = finalidade(f)?;
    }
    let normal = nota.finalidade == FinalidadeNota::Normal;
    nota.natureza = match pedido.natureza {
        Some(mut n) => {
            e.texto("natureza", &mut n, 60);
            n
        }
        None if nota.finalidade == FinalidadeNota::Devolucao => "DEVOLUCAO".into(),
        None => "VENDA".into(),
    };
    nota.presenca = pedido.presenca.unwrap_or(if normal {
        Presenca::Presencial
    } else {
        Presenca::NaoSeAplica
    });
    if let Some(o) = pedido.operacao {
        nota.operacao = o;
    }
    if let Some(c) = pedido.consumidor_final {
        nota.consumidor_final = c;
    }
    nota.data_saida = pedido.data_saida;
    for (i, r) in pedido.referencias.into_iter().enumerate() {
        nota.referencias
            .extend(e.conferir(&format!("referencias[{i}]"), referencia(r)));
    }
    e.exigir(
        nota.finalidade != FinalidadeNota::Devolucao || !nota.referencias.is_empty(),
        "referencias",
        "a devolução precisa da chave da nota devolvida",
    );
    nota.ajustes = montagem::ajustes(pedido.desconto, pedido.acrescimo);
    nota.ajustes.frete = montagem::valor(pedido.frete);
    nota.ajustes.seguro = montagem::valor(pedido.seguro);
    nota.transporte = pedido.transporte.unwrap_or_default();
    nota.cobranca = pedido.cobranca;
    nota.retirada = pedido.retirada;
    nota.entrega = pedido.entrega;
    nota.intermediador = pedido.intermediador;
    if pedido.informacoes.is_some() {
        nota.informacoes.contribuinte = pedido.informacoes;
    }
    nota.informacoes.fisco = pedido.informacoes_fisco;

    let contexto = montagem::contexto_da_nota(&nota, interna(&nota));
    let produtos = avulsa::montar_itens(estado, &mut e, contexto, pedido.itens, &mut nota).await?;
    avulsa::montar_pagamentos(estado, &mut e, pedido.pagamentos, &mut nota).await?;
    e.concluir()?;
    let serie = numeracao::serie_para(
        &estado.pool,
        &emitente,
        Modelo::Nfe,
        caixa.as_ref(),
        pedido.serie,
    )
    .await?;
    emissao::emitir(
        estado,
        emissao::Pedido {
            emitente,
            serie,
            montada: Montada { nota, produtos },
            venda_id: None,
            caixa_id: pedido.caixa_id,
            idempotencia,
        },
    )
    .await
}

/// `"devolucao"` ou a entidade (`{"tipo": "credito", "subtipo": …}`).
fn finalidade(valor: Value) -> Result<FinalidadeNota, ErroApi> {
    let valor = match valor {
        Value::String(nome) => json!({ "tipo": nome }),
        outro => outro,
    };
    serde_json::from_value(valor).map_err(|_| {
        ErroApi::campo(
            "finalidade",
            "use normal, devolucao, complementar, ajuste ou {tipo, subtipo}",
        )
    })
}

/// Chave de uma NF-e ou a entidade (`{"tipo": "nfe", "chave": …}`).
fn referencia(valor: Value) -> Result<Referencia, String> {
    match valor {
        Value::String(chave) => ChaveAcesso::analisar(&chave)
            .map(|chave| Referencia::Nfe { chave })
            .map_err(|e| e.to_string()),
        outro => serde_json::from_value(outro).map_err(|e| e.to_string()),
    }
}

// ───────────────────────────── da venda ─────────────────────────────

/// Destinatário da NF-e de uma venda, quando não é o cliente dela.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpcoesDaVenda {
    /// Destinatário sem cadastro.
    #[serde(default)]
    pub destinatario: Option<Value>,
    /// Endereço do cliente (padrão: o principal).
    #[serde(default)]
    pub endereco_id: Option<i64>,
}

/// Emite a NF-e da venda e devolve o id da nota.
pub async fn emitir_da_venda(
    estado: &AppState,
    v: &VendaCompleta,
    opcoes: &OpcoesDaVenda,
    idempotencia: Option<String>,
) -> Result<i64, ErroApi> {
    let caixa: Registro<Caixa> = buscar(&estado.pool, v.venda.caixa_id).await?;
    let emitente = emitentes::do_pedido(&estado.pool, Some(caixa.dados.emitente_id)).await?;
    let mut nota = montagem::nota_base(estado, &emitente, ModeloLib::Nfe).await?;
    let destinatario = match (&opcoes.destinatario, v.venda.cliente_id) {
        (Some(d), _) => {
            let d = de_json(d.clone()).map_err(|e| e.com_prefixo("destinatario."))?;
            do_pedido(estado, d).await?
        }
        (None, Some(id)) => do_cliente(estado, id, opcoes.endereco_id).await?,
        (None, None) => {
            return Err(ErroApi::campo(
                "destinatario",
                "obrigatório na NF-e: informe o cliente da venda ou o destinatario",
            ));
        }
    };
    com_destinatario(&mut nota, destinatario);
    let dentro = interna(&nota);
    let produtos = montagem::preencher_com_venda(estado, &mut nota, v, dentro).await?;
    let modelo = Modelo::Nfe;
    let serie =
        numeracao::serie_para(&estado.pool, &emitente, modelo, Some(&caixa.dados), None).await?;
    emissao::emitir(
        estado,
        emissao::Pedido {
            emitente,
            serie,
            montada: Montada { nota, produtos },
            venda_id: Some(v.venda.id),
            caixa_id: Some(caixa.id),
            idempotencia,
        },
    )
    .await
}
