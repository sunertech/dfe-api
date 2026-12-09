//! Emissão avulsa (sem venda): itens do cadastro ou com os dados completos no pedido, para
//! PDVs que mantêm o próprio catálogo.

use dfe::comum::{Cest, Cfop, Gtin, Modelo as ModeloLib, Ncm, Origem, Presenca};
use dfe::entidade::{Item, Nota as NotaLib, Produto as ProdutoLib};
use dfe::tributo::Tributacao;
use serde::Deserialize;
use serde_json::Value;

use super::emissao;
use super::montagem::{self, Contexto, Montada, Quantias};
use super::numeracao;
use super::tributacao;
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::{Registro, procurar};
use crate::db::repositorio::caixas::{Caixa, FormaPagamento};
use crate::db::repositorio::emitentes::{self, Emitente};
use crate::db::repositorio::perfis::Perfil;
use crate::db::repositorio::produtos::mensagem_ncm;
use crate::db::repositorio::validacao::Erros;
use crate::db::repositorio::vendas::{Consumidor, DadosCartao, produto_do_pedido};
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::rotas::extrair::de_json;

/// Item do pedido.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemAvulso {
    /// Produto cadastrado.
    #[serde(default)]
    pub produto_id: Option<i64>,
    /// Código interno ou GTIN do produto cadastrado.
    #[serde(default)]
    pub produto_codigo: Option<String>,
    /// Código (sem produto cadastrado).
    #[serde(default)]
    pub codigo: Option<String>,
    /// Descrição.
    #[serde(default)]
    pub descricao: Option<String>,
    /// NCM.
    #[serde(default)]
    pub ncm: Option<String>,
    /// GTIN.
    #[serde(default)]
    pub gtin: Option<String>,
    /// CEST.
    #[serde(default)]
    pub cest: Option<String>,
    /// Unidade.
    #[serde(default)]
    pub unidade: Option<String>,
    /// Origem da mercadoria (0 a 8).
    #[serde(default)]
    pub origem: u8,
    /// CFOP (padrão: o do perfil).
    #[serde(default)]
    pub cfop: Option<u16>,
    /// Perfil tributário.
    #[serde(default)]
    pub perfil_tributario_id: Option<i64>,
    /// Tributação explícita (entidade `Tributacao` da DFe-Lib), no lugar do perfil.
    #[serde(default)]
    pub tributacao: Option<Value>,
    /// Quantidade.
    #[serde(default = "um")]
    pub quantidade: Escala4,
    /// Preço unitário (padrão: o do produto cadastrado).
    #[serde(default)]
    pub preco_unitario: Option<Escala4>,
    /// Desconto.
    #[serde(default)]
    pub desconto: Escala4,
    /// Acréscimo.
    #[serde(default)]
    pub acrescimo: Escala4,
    /// Informações adicionais do item.
    #[serde(default)]
    pub informacoes: Option<String>,
}

fn um() -> Escala4 {
    Escala4::de_bruto(10_000)
}

/// Pagamento do pedido.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PagamentoAvulso {
    /// Forma cadastrada.
    #[serde(default)]
    pub forma_pagamento_id: Option<i64>,
    /// Código da SEFAZ (`tPag`), sem forma cadastrada.
    #[serde(default)]
    pub codigo_sefaz: Option<String>,
    /// Descrição (obrigatória no `99`).
    #[serde(default)]
    pub descricao: Option<String>,
    /// Valor.
    pub valor: Escala4,
    /// Cartão ou PIX.
    #[serde(default)]
    pub cartao: Option<DadosCartao>,
}

/// Pedido de NFC-e avulsa.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PedidoNfce {
    /// Caixa.
    #[serde(default)]
    pub caixa_id: Option<i64>,
    /// Emitente (padrão: o do caixa ou o único ativo).
    #[serde(default)]
    pub emitente_id: Option<i64>,
    /// Série (padrão: a do caixa ou a primeira ativa).
    #[serde(default)]
    pub serie: Option<i64>,
    /// Cliente cadastrado.
    #[serde(default)]
    pub cliente_id: Option<i64>,
    /// Consumidor sem cadastro.
    #[serde(default)]
    pub consumidor: Option<Consumidor>,
    /// Itens.
    pub itens: Vec<ItemAvulso>,
    /// Pagamentos.
    #[serde(default)]
    pub pagamentos: Vec<PagamentoAvulso>,
    /// Desconto da nota.
    #[serde(default)]
    pub desconto: Escala4,
    /// Acréscimo da nota.
    #[serde(default)]
    pub acrescimo: Escala4,
    /// Presença do comprador (padrão: presencial).
    #[serde(default)]
    pub presenca: Option<Presenca>,
    /// Informações complementares (padrão: a mensagem configurada).
    #[serde(default)]
    pub informacoes: Option<String>,
}

/// Caixa e emitente do pedido.
pub async fn emitente_do_pedido(
    estado: &AppState,
    caixa_id: Option<i64>,
    emitente_id: Option<i64>,
) -> Result<(Option<Caixa>, Registro<Emitente>), ErroApi> {
    let caixa = match caixa_id {
        Some(id) => Some(
            procurar::<Caixa>(&estado.pool, id)
                .await?
                .filter(|c| c.dados.ativo)
                .ok_or_else(|| ErroApi::campo("caixa_id", "caixa não encontrado"))?
                .dados,
        ),
        None => None,
    };
    let do_caixa = caixa.as_ref().map(|c| c.emitente_id);
    if let (Some(a), Some(b)) = (emitente_id, do_caixa)
        && a != b
    {
        return Err(ErroApi::campo("emitente_id", "o caixa é de outro emitente"));
    }
    let emitente = emitentes::do_pedido(&estado.pool, emitente_id.or(do_caixa)).await?;
    Ok((caixa, emitente))
}

/// Emite a NFC-e avulsa e devolve o id da nota.
pub async fn emitir_nfce(
    estado: &AppState,
    mut pedido: PedidoNfce,
    idempotencia: Option<String>,
) -> Result<i64, ErroApi> {
    let (caixa, emitente) = emitente_do_pedido(estado, pedido.caixa_id, pedido.emitente_id).await?;
    let mut e = Erros::new();
    let mut consumidor = pedido.consumidor.take().unwrap_or_default();
    consumidor.validar(&mut e);
    e.concluir()?;
    let mut nota = montagem::nota_base(estado, &emitente, ModeloLib::Nfce).await?;
    nota.destinatario = montagem::consumidor(
        estado,
        pedido.cliente_id,
        consumidor.documento.as_deref(),
        consumidor.nome.as_deref(),
        consumidor.email.as_deref(),
    )
    .await?;
    if let Some(p) = pedido.presenca {
        nota.presenca = p;
    }
    if pedido.informacoes.is_some() {
        nota.informacoes.contribuinte = pedido.informacoes.take();
    }
    nota.ajustes = montagem::ajustes(pedido.desconto, pedido.acrescimo);
    let contexto = montagem::contexto_da_nota(&nota, true);
    let mut e = Erros::new();
    let produtos = montar_itens(estado, &mut e, contexto, pedido.itens, &mut nota).await?;
    montar_pagamentos(estado, &mut e, pedido.pagamentos, &mut nota).await?;
    let total = nota
        .pagamentos
        .iter()
        .map(|p| p.valor)
        .sum::<dfe::comum::Valor>();
    if let Ok(total) = Escala4::de_decimal(total.valor()) {
        montagem::conferir_identificacao(estado, &mut e, total, nota.destinatario.is_some());
    }
    e.concluir()?;
    let serie = numeracao::serie_para(
        &estado.pool,
        &emitente,
        Modelo::Nfce,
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

/// Acrescenta os itens à nota e devolve o produto cadastrado de cada um.
pub async fn montar_itens(
    estado: &AppState,
    e: &mut Erros,
    contexto: Contexto,
    itens: Vec<ItemAvulso>,
    nota: &mut NotaLib,
) -> Result<Vec<Option<i64>>, ErroApi> {
    e.exigir(!itens.is_empty(), "itens", "informe ao menos um item");
    let mut produtos = Vec::new();
    for (i, avulso) in itens.into_iter().enumerate() {
        let prefixo = format!("itens[{i}].");
        let campo = |c: &str| format!("{prefixo}{c}");
        e.exigir(
            avulso.quantidade > Escala4::ZERO,
            &campo("quantidade"),
            "precisa ser maior que zero",
        );
        for (c, v) in [
            ("preco_unitario", avulso.preco_unitario.unwrap_or_default()),
            ("desconto", avulso.desconto),
            ("acrescimo", avulso.acrescimo),
        ] {
            e.exigir(v >= Escala4::ZERO, &campo(c), "não pode ser negativo");
        }
        let informacoes = avulso.informacoes.clone();
        let (produto, item) = if avulso.produto_id.is_some() || avulso.produto_codigo.is_some() {
            item_cadastrado(estado, e, &prefixo, contexto, &avulso).await?
        } else {
            let item = item_completo(estado, e, &prefixo, contexto, avulso).await?;
            (None, item)
        };
        if let Some(mut item) = item {
            item.informacoes = informacoes;
            nota.itens.push(item);
        }
        produtos.push(produto);
    }
    Ok(produtos)
}

async fn item_cadastrado(
    estado: &AppState,
    e: &mut Erros,
    prefixo: &str,
    contexto: Contexto,
    avulso: &ItemAvulso,
) -> Result<(Option<i64>, Option<Item>), ErroApi> {
    let produto = produto_do_pedido(
        &estado.pool,
        e,
        prefixo,
        avulso.produto_id,
        avulso.produto_codigo.as_deref(),
    )
    .await?;
    let Some(produto) = produto else {
        return Ok((None, None));
    };
    let quantias = Quantias {
        quantidade: avulso.quantidade,
        preco_unitario: avulso.preco_unitario.unwrap_or(produto.dados.preco),
        desconto: avulso.desconto,
        acrescimo: avulso.acrescimo,
    };
    let mut item =
        montagem::item_do_produto(estado, e, prefixo, contexto, &produto.dados, quantias).await?;
    if let (Some(item), Some(cfop)) = (&mut item, avulso.cfop)
        && let Some(cfop) = e.conferir(&format!("{prefixo}cfop"), Cfop::new(cfop))
    {
        item.cfop = cfop;
    }
    Ok((Some(produto.id), item))
}

async fn item_completo(
    estado: &AppState,
    e: &mut Erros,
    prefixo: &str,
    contexto: Contexto,
    mut avulso: ItemAvulso,
) -> Result<Option<Item>, ErroApi> {
    let campo = |c: &str| format!("{prefixo}{c}");
    let antes = e.quantos();
    let texto = |e: &mut Erros, nome: &str, valor: Option<String>, maximo: usize| {
        let mut v = valor.unwrap_or_default();
        e.texto(&campo(nome), &mut v, maximo);
        v
    };
    let codigo = texto(e, "codigo", avulso.codigo.take(), 60);
    let descricao = texto(e, "descricao", avulso.descricao.take(), 120);
    let unidade = texto(e, "unidade", avulso.unidade.take(), 6);
    let ncm = texto(e, "ncm", avulso.ncm.take(), 10);
    e.exigir(
        avulso.preco_unitario.is_some(),
        &campo("preco_unitario"),
        "obrigatório",
    );
    let ncm = if ncm.is_empty() {
        None
    } else {
        e.conferir(&campo("ncm"), Ncm::novo(&ncm))
    };
    if let Some(ncm) = &ncm
        && let Some(m) = mensagem_ncm(estado, ncm, contexto.operacao.data).await?
    {
        e.anotar(campo("ncm"), m);
    }
    let gtin = avulso
        .gtin
        .as_deref()
        .and_then(|g| e.conferir(&campo("gtin"), Gtin::novo(g)));
    let cest = avulso
        .cest
        .as_deref()
        .and_then(|c| e.conferir(&campo("cest"), Cest::novo(c)));
    let origem = e.conferir(&campo("origem"), Origem::de_codigo(avulso.origem));
    let mut cfop = avulso
        .cfop
        .and_then(|c| e.conferir(&campo("cfop"), Cfop::new(c)));
    let mut beneficio = None;
    let tributacao = match (avulso.perfil_tributario_id, avulso.tributacao) {
        (_, Some(mut json)) => {
            e.exigir(cfop.is_some(), &campo("cfop"), "obrigatório sem perfil");
            // A origem é a do item, se a tributação não disser outra.
            if let (Some(objeto), Some(origem)) = (json.as_object_mut(), origem) {
                let origem = serde_json::to_value(origem)?;
                objeto.entry("origem").or_insert(origem);
            }
            match de_json::<Tributacao>(json) {
                Ok(t) => Some(t),
                Err(ErroApi::Validacao { erros, .. }) => {
                    for erro in erros {
                        let nome = match erro.campo.as_str() {
                            "corpo" => campo("tributacao"),
                            c => campo(&format!("tributacao.{c}")),
                        };
                        e.anotar(nome, erro.mensagem);
                    }
                    None
                }
                Err(outro) => return Err(outro),
            }
        }
        (Some(id), None) => match procurar::<Perfil>(&estado.pool, id).await? {
            Some(perfil) => {
                if cfop.is_none() {
                    cfop = e.conferir(
                        &campo("cfop"),
                        montagem::cfop(&perfil.dados, contexto.interna),
                    );
                }
                beneficio.clone_from(&perfil.dados.icms_beneficio);
                origem.and_then(|origem| {
                    tributacao::montar(&perfil.dados, origem, contexto.operacao)
                        .map_err(|erros| {
                            for erro in erros {
                                e.anotar(
                                    campo(&format!("perfil_tributario.{}", erro.campo)),
                                    erro.mensagem,
                                );
                            }
                        })
                        .ok()
                })
            }
            None => {
                e.anotar(
                    campo("perfil_tributario_id"),
                    "perfil tributário não encontrado",
                );
                None
            }
        },
        (None, None) => {
            e.anotar(
                campo("perfil_tributario_id"),
                "informe perfil_tributario_id, tributacao ou um produto cadastrado",
            );
            None
        }
    };
    if e.quantos() > antes {
        return Ok(None);
    }
    let (Some(ncm), Some(cfop), Some(tributacao)) = (ncm, cfop, tributacao) else {
        return Ok(None);
    };
    let mut produto = ProdutoLib::new(codigo, descricao, ncm, unidade);
    produto.gtin = gtin;
    produto.cest = cest;
    produto.beneficio_fiscal = beneficio;
    Ok(Some(montagem::item(
        produto,
        cfop,
        tributacao,
        Quantias {
            quantidade: avulso.quantidade,
            preco_unitario: avulso.preco_unitario.unwrap_or_default(),
            desconto: avulso.desconto,
            acrescimo: avulso.acrescimo,
        },
    )))
}

/// Acrescenta os pagamentos à nota.
pub async fn montar_pagamentos(
    estado: &AppState,
    e: &mut Erros,
    pagamentos: Vec<PagamentoAvulso>,
    nota: &mut NotaLib,
) -> Result<(), ErroApi> {
    for (i, p) in pagamentos.into_iter().enumerate() {
        let prefixo = format!("pagamentos[{i}]");
        e.exigir(
            p.valor >= Escala4::ZERO,
            &format!("{prefixo}.valor"),
            "não pode ser negativo",
        );
        let forma = match (p.forma_pagamento_id, p.codigo_sefaz) {
            (Some(id), _) => {
                let forma = procurar::<FormaPagamento>(&estado.pool, id).await?;
                if forma.is_none() {
                    e.anotar(
                        format!("{prefixo}.forma_pagamento_id"),
                        "forma de pagamento não encontrada",
                    );
                }
                forma.map(|f| f.dados)
            }
            (None, Some(codigo)) => Some(FormaPagamento {
                descricao: p.descricao.unwrap_or_default(),
                codigo_sefaz: codigo,
                integrado: false,
                credenciadora_cnpj: None,
                bandeira: None,
                ativo: true,
            }),
            (None, None) => {
                e.anotar(
                    format!("{prefixo}.forma_pagamento_id"),
                    "informe forma_pagamento_id ou codigo_sefaz",
                );
                None
            }
        };
        let mut cartao = p.cartao.unwrap_or_default();
        cartao.validar(e, &format!("{prefixo}.cartao"));
        let Some(forma) = forma else {
            continue;
        };
        let montado = montagem::pagamento(
            &forma,
            p.valor,
            cartao.bandeira.as_deref(),
            cartao.autorizacao.as_deref(),
            cartao.credenciadora_cnpj.as_deref(),
        );
        nota.pagamentos.extend(e.conferir(&prefixo, montado));
    }
    Ok(())
}
