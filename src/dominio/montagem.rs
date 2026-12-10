//! Cadastros e vendas → entidades da DFe-Lib.

use chrono::{DateTime, FixedOffset};
use dfe::comum::{
    Cest, Cfop, Cnpj, DataHora, Documento, Gtin, Modelo, Ncm, Origem, Pais, PrecoUnitario,
    Quantidade, Uf, Valor,
};
use dfe::entidade::{
    Ajustes, Bandeira, Cartao, Destinatario, Emitente as EmitenteLib, Endereco as EnderecoLib,
    FormaPagamento as Meio, Item, Nota, Pagamento, Pessoa, Produto as ProdutoLib,
};

use super::tributacao::{self, Operacao};
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::caixas::FormaPagamento;
use crate::db::repositorio::clientes::Cliente;
use crate::db::repositorio::emitentes::{self, Emitente};
use crate::db::repositorio::perfis::Perfil;
use crate::db::repositorio::produtos::{Produto, mensagem_ncm, sigla_da_unidade};
use crate::db::repositorio::validacao::Erros;
use crate::db::repositorio::vendas::VendaCompleta;
use crate::erro::ErroApi;
use crate::estado::Estado;

// ───────────────────────────── emitente ─────────────────────────────

/// Emitente da nota.
pub async fn emitente(estado: &Estado, e: &Emitente) -> Result<EmitenteLib, ErroApi> {
    let documento = Documento::analisar(&e.documento)
        .map_err(|erro| ErroApi::campo("emitente.documento", erro.to_string()))?;
    let municipio = e.municipio(estado).await?;
    Ok(EmitenteLib {
        pessoa: Pessoa {
            documento: Some(documento),
            nome: Some(e.razao_social.clone()),
            endereco: Some(EnderecoLib {
                logradouro: e.logradouro.clone(),
                numero: e.numero.clone(),
                complemento: e.complemento.clone(),
                bairro: e.bairro.clone(),
                municipio,
                cep: Some(e.cep.clone()),
                pais: Some(Pais::brasil()),
            }),
            telefone: e.telefone.clone(),
            email: e.email.clone(),
        },
        fantasia: e.fantasia.clone(),
        ie: Some(e.ie.clone()),
        suframa: None,
        iest: e.iest.clone(),
        im: e.im.clone(),
        cnae: e.cnae.clone(),
        regime: e.regime.into(),
        regime_ibs_cbs: None,
        regime_especial_iss: None,
    })
}

/// UF do emitente.
pub fn uf(emitente: &EmitenteLib) -> Option<Uf> {
    emitente
        .pessoa
        .endereco
        .as_ref()
        .map(|endereco| endereco.municipio.uf)
}

/// Agora, no fuso da UF do emitente (a data da nota leva o deslocamento local).
pub async fn agora_do_emitente(
    estado: &Estado,
    emitente: &EmitenteLib,
) -> Result<DateTime<FixedOffset>, ErroApi> {
    let fuso: Option<String> = sqlx::query_scalar("SELECT fuso_horario FROM ufs WHERE sigla = ?")
        .bind(uf(emitente).map(|u| u.sigla()))
        .fetch_optional(&estado.pool)
        .await?;
    let fuso = fuso
        .and_then(|f| crate::tempo::fuso_do_texto(&f))
        .unwrap_or_else(crate::tempo::fuso);
    Ok(estado.agora().with_timezone(&fuso))
}

// ───────────────────────────── itens ─────────────────────────────

/// CFOP do perfil para a operação interna ou interestadual.
pub fn cfop(perfil: &Perfil, interna: bool) -> Result<Cfop, String> {
    let codigo = if interna {
        perfil.cfop_interno
    } else {
        perfil.cfop_interestadual.ok_or_else(|| {
            format!(
                "o perfil \"{}\" não tem CFOP para venda interestadual",
                perfil.nome
            )
        })?
    };
    u16::try_from(codigo)
        .map_err(|e| e.to_string())
        .and_then(|c| Cfop::new(c).map_err(|e| e.to_string()))
}

/// Quantias do item.
#[derive(Debug, Clone, Copy)]
pub struct Quantias {
    /// Quantidade.
    pub quantidade: Escala4,
    /// Preço unitário.
    pub preco_unitario: Escala4,
    /// Desconto do item.
    pub desconto: Escala4,
    /// Acréscimo do item.
    pub acrescimo: Escala4,
}

/// Operação em que os itens entram.
#[derive(Debug, Clone, Copy)]
pub struct Contexto {
    /// Modelo, regime e data.
    pub operacao: Operacao,
    /// Dentro do estado?
    pub interna: bool,
}

/// Item de um produto cadastrado, com o CFOP pedido ou o do perfil. Os problemas são
/// anotados com o `prefixo` (`itens[0].`).
pub async fn item_do_produto(
    estado: &Estado,
    e: &mut Erros,
    prefixo: &str,
    contexto: Contexto,
    produto: &Produto,
    cfop_pedido: Option<u16>,
    quantias: Quantias,
) -> Result<Option<Item>, ErroApi> {
    let perfil: Registro<Perfil> = buscar(&estado.pool, produto.perfil_tributario_id).await?;
    let unidade = sigla_da_unidade(&estado.pool, produto.unidade_id).await?;
    let campo = |c: &str| format!("{prefixo}{c}");
    let antes = e.quantos();
    let ncm = e.conferir(&campo("produto.ncm"), Ncm::novo(&produto.ncm));
    if let Some(ncm) = &ncm
        && let Some(m) = mensagem_ncm(estado, ncm, contexto.operacao.data).await?
    {
        e.anotar(campo("produto.ncm"), m);
    }
    let cfop = match cfop_pedido {
        Some(c) => Cfop::new(c).map_err(|e| e.to_string()),
        None => cfop(&perfil.dados, contexto.interna),
    };
    let cfop = e.conferir(&campo("cfop"), cfop);
    let origem = e.conferir(
        &campo("produto.origem"),
        Origem::de_codigo(u8::try_from(produto.origem).unwrap_or(u8::MAX)),
    );
    let tributacao = origem.and_then(|origem| {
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
    });
    let (Some(ncm), Some(cfop), Some(tributacao)) = (ncm, cfop, tributacao) else {
        return Ok(None);
    };
    if e.quantos() > antes {
        return Ok(None);
    }
    let mut p = ProdutoLib::new(
        produto.codigo.clone(),
        produto.descricao.clone(),
        ncm,
        unidade,
    );
    p.gtin = produto.gtin.as_deref().and_then(|g| Gtin::novo(g).ok());
    p.cest = produto.cest.as_deref().and_then(|c| Cest::novo(c).ok());
    p.ex_tipi = produto.ex_tipi.clone();
    p.beneficio_fiscal = perfil.dados.icms_beneficio.clone();
    Ok(Some(item(p, cfop, tributacao, quantias)))
}

/// Item com as quantias.
pub fn item(
    produto: ProdutoLib,
    cfop: Cfop,
    tributacao: dfe::tributo::Tributacao,
    q: Quantias,
) -> Item {
    let mut item = Item::new(
        produto,
        cfop,
        Quantidade::new(q.quantidade.para_decimal().normalize()),
        PrecoUnitario::new(q.preco_unitario.para_decimal().normalize()),
        tributacao,
    );
    item.ajustes = ajustes(q.desconto, q.acrescimo);
    item
}

/// Valor monetário da Lib.
pub fn valor(v: Escala4) -> Valor {
    Valor::new(v.para_decimal()).arredondado()
}

/// Desconto e acréscimo (que vira outras despesas).
pub fn ajustes(desconto: Escala4, acrescimo: Escala4) -> Ajustes {
    Ajustes {
        desconto: valor(desconto),
        outras: valor(acrescimo),
        ..Ajustes::default()
    }
}

// ───────────────────────────── pagamentos ─────────────────────────────

/// Pagamento com a forma cadastrada. Cartão e PIX levam o grupo `card`, que a SEFAZ exige.
pub fn pagamento(
    forma: &FormaPagamento,
    v: Escala4,
    bandeira: Option<&str>,
    autorizacao: Option<&str>,
    credenciadora: Option<&str>,
) -> Result<Pagamento, String> {
    let meio = Meio::de_codigo(&forma.codigo_sefaz).map_err(|e| e.to_string())?;
    let mut p = Pagamento::new(meio, valor(v));
    if meio == Meio::Outros {
        p.descricao = Some(forma.descricao.clone());
    }
    let bandeira = bandeira.or(forma.bandeira.as_deref());
    let credenciadora = credenciadora.or(forma.credenciadora_cnpj.as_deref());
    if meio.cartao() || meio == Meio::PixDinamico {
        p.cartao = Some(Cartao {
            integrado: forma.integrado,
            credenciadora: credenciadora
                .map(Cnpj::novo)
                .transpose()
                .map_err(|e| e.to_string())?,
            bandeira: bandeira
                .map(Bandeira::de_codigo)
                .transpose()
                .map_err(|e| e.to_string())?,
            autorizacao: autorizacao.map(str::to_string),
            recebedor: None,
            terminal: None,
        });
    }
    Ok(p)
}

// ───────────────────────────── venda → NFC-e ─────────────────────────────

/// Nota montada, com o produto de cada item.
#[derive(Debug, Clone)]
pub struct Montada {
    /// Nota (série e número ainda por definir).
    pub nota: Nota,
    /// Produto cadastrado de cada item.
    pub produtos: Vec<Option<i64>>,
}

/// Nota vazia do emitente, com a data de agora e a mensagem configurada.
pub async fn nota_base(
    estado: &Estado,
    emitente_da_nota: &Registro<Emitente>,
    modelo: Modelo,
) -> Result<Nota, ErroApi> {
    let lib = emitente(estado, &emitente_da_nota.dados).await?;
    let agora = agora_do_emitente(estado, &lib).await?;
    // Série e número de verdade entram na reserva, depois da verificação.
    let mut nota = Nota::nova(modelo, 1, 1, DataHora::new(agora), lib);
    nota.informacoes.contribuinte = estado.configuracoes().cupom.mensagem_contribuinte.clone();
    for a in emitentes::autorizados_xml(&estado.pool, emitente_da_nota.id).await? {
        nota.autorizados_xml
            .extend(Documento::analisar(&a.documento));
    }
    Ok(nota)
}

/// Contexto tributário da nota.
pub fn contexto_da_nota(nota: &Nota, interna: bool) -> Contexto {
    Contexto {
        operacao: Operacao {
            modelo: nota.modelo,
            regime: nota.emitente.regime,
            data: nota.data_emissao.data().valor(),
        },
        interna,
    }
}

/// Consumidor da NFC-e: só entra na nota com CPF, CNPJ ou identificação de estrangeiro.
pub async fn consumidor(
    estado: &Estado,
    cliente_id: Option<i64>,
    documento: Option<&str>,
    nome: Option<&str>,
    email: Option<&str>,
) -> Result<Option<Destinatario>, ErroApi> {
    let texto = |t: Option<&str>| t.map(str::to_string);
    if let Some(id) = cliente_id {
        let cliente: Registro<Cliente> = buscar(&estado.pool, id).await?;
        if let Some(documento) = cliente.dados.documento_fiscal() {
            return Ok(Some(Destinatario::consumidor(Pessoa {
                documento: Some(documento),
                nome: Some(cliente.dados.nome),
                endereco: None,
                telefone: None,
                email: cliente.dados.email,
            })));
        }
    }
    let Some(documento) = documento else {
        return Ok(None);
    };
    let documento = Documento::analisar(documento)
        .map_err(|e| ErroApi::campo("consumidor.documento", e.to_string()))?;
    Ok(Some(Destinatario::consumidor(Pessoa {
        documento: Some(documento),
        nome: texto(nome),
        endereco: None,
        telefone: None,
        email: texto(email),
    })))
}

/// NFC-e acima do limite exige o consumidor identificado.
pub fn conferir_identificacao(estado: &Estado, e: &mut Erros, total: Escala4, identificado: bool) {
    let limite = estado.configuracoes().limite_identificacao_nfce;
    e.exigir(
        limite == Escala4::ZERO || total < limite || identificado,
        "consumidor.documento",
        format!(
            "obrigatório em NFC-e a partir de R$ {}",
            crate::db::repositorio::vendas::reais(limite)
        ),
    );
}

/// Monta os itens e pagamentos da venda na nota.
pub async fn preencher_com_venda(
    estado: &Estado,
    nota: &mut Nota,
    v: &VendaCompleta,
    interna: bool,
) -> Result<Vec<Option<i64>>, ErroApi> {
    let contexto = contexto_da_nota(nota, interna);
    let mut e = Erros::new();
    let mut produtos = Vec::new();
    for (i, item) in v.itens_validos().enumerate() {
        let mut produto: Registro<Produto> = buscar(&estado.pool, item.produto_id).await?;
        // A descrição da venda prevalece: o cadastro pode ter mudado depois.
        produto.dados.descricao.clone_from(&item.descricao);
        let montado = item_do_produto(
            estado,
            &mut e,
            &format!("itens[{i}]."),
            contexto,
            &produto.dados,
            None,
            Quantias {
                quantidade: item.quantidade,
                preco_unitario: item.preco_unitario,
                desconto: item.desconto,
                acrescimo: item.acrescimo,
            },
        )
        .await?;
        nota.itens.extend(montado);
        produtos.push(Some(item.produto_id));
    }
    for (i, p) in v.pagamentos_validos().enumerate() {
        let forma: Registro<FormaPagamento> = buscar(&estado.pool, p.forma_pagamento_id).await?;
        let montado = pagamento(
            &forma.dados,
            p.valor,
            p.bandeira.as_deref(),
            p.autorizacao.as_deref(),
            p.credenciadora_cnpj.as_deref(),
        );
        nota.pagamentos
            .extend(e.conferir(&format!("pagamentos[{i}]"), montado));
    }
    nota.ajustes = ajustes(v.venda.desconto, v.venda.acrescimo);
    e.concluir()?;
    Ok(produtos)
}

/// NFC-e da venda.
pub async fn nfce_da_venda(
    estado: &Estado,
    emitente_da_nota: &Registro<Emitente>,
    v: &VendaCompleta,
) -> Result<Montada, ErroApi> {
    let mut nota = nota_base(estado, emitente_da_nota, Modelo::Nfce).await?;
    nota.destinatario = consumidor(
        estado,
        v.venda.cliente_id,
        v.venda.consumidor_documento.as_deref(),
        v.venda.consumidor_nome.as_deref(),
        v.venda.consumidor_email.as_deref(),
    )
    .await?;
    let mut e = Erros::new();
    conferir_identificacao(estado, &mut e, v.venda.total, nota.destinatario.is_some());
    e.concluir()?;
    let produtos = preencher_com_venda(estado, &mut nota, v, true).await?;
    Ok(Montada { nota, produtos })
}
