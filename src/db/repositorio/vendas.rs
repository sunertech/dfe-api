//! Vendas (comandas, pedidos): itens, pagamentos e totais.

use chrono::NaiveDate;
use dfe::comum::decimal::arredondar;
use dfe::comum::{Cnpj, Documento};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use super::cadastro::{Registro, buscar, inexistente};
use super::caixas::{Caixa, FormaPagamento, bandeira};
use super::clientes::{Cliente, normalizar_documento};
use super::produtos::{Produto, por_codigo};
use super::validacao::Erros;
use crate::db::escala::Escala4;
use crate::db::tipos::enum_texto;
use crate::erro::ErroApi;
use crate::estado::Estado;
use crate::rotas::extrair::{Lista, Paginacao};
use crate::tempo::{Instante, inicio_do_dia};

enum_texto! {
    /// Estado da venda.
    EstadoVenda {
        /// Recebe itens e pagamentos.
        Aberta = "aberta",
        /// Fechada.
        Finalizada = "finalizada",
        /// Cancelada.
        Cancelada = "cancelada",
    }
}

// ───────────────────────────── registros ─────────────────────────────

/// Venda.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Venda {
    /// Id.
    pub id: i64,
    /// Caixa.
    pub caixa_id: i64,
    /// Cliente cadastrado.
    pub cliente_id: Option<i64>,
    /// CPF/CNPJ na nota.
    pub consumidor_documento: Option<String>,
    /// Nome na nota.
    pub consumidor_nome: Option<String>,
    /// E-mail do consumidor.
    pub consumidor_email: Option<String>,
    /// Estado.
    pub estado: EstadoVenda,
    /// Soma dos itens.
    pub subtotal: Escala4,
    /// Desconto da venda.
    pub desconto: Escala4,
    /// Acréscimo da venda (vira outras despesas na nota).
    pub acrescimo: Escala4,
    /// Total a pagar.
    pub total: Escala4,
    /// Pago.
    pub pago: Escala4,
    /// Troco.
    pub troco: Escala4,
    /// Id da comanda ou do pedido no PDV.
    pub referencia_externa: Option<String>,
    /// Observação.
    pub observacao: Option<String>,
    /// Motivo do cancelamento.
    pub motivo_cancelamento: Option<String>,
    /// Criação.
    pub criado_em: Instante,
    /// Finalização.
    pub finalizado_em: Option<Instante>,
    /// Cancelamento.
    pub cancelado_em: Option<Instante>,
}

/// Item da venda.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ItemVenda {
    /// Id.
    pub id: i64,
    /// Produto.
    pub produto_id: i64,
    /// Ordem.
    pub sequencia: i64,
    /// Descrição na hora da venda.
    pub descricao: String,
    /// Quantidade.
    pub quantidade: Escala4,
    /// Preço unitário.
    pub preco_unitario: Escala4,
    /// Desconto do item.
    pub desconto: Escala4,
    /// Acréscimo do item.
    pub acrescimo: Escala4,
    /// Total.
    pub total: Escala4,
    /// Observação.
    pub observacao: Option<String>,
    /// Cancelado?
    pub cancelado: bool,
}

/// Pagamento da venda.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct PagamentoVenda {
    /// Id.
    pub id: i64,
    /// Forma de pagamento.
    pub forma_pagamento_id: i64,
    /// Valor.
    pub valor: Escala4,
    /// Autorização do TEF ou identificador do PIX.
    pub autorizacao: Option<String>,
    /// Bandeira (`tBand`).
    pub bandeira: Option<String>,
    /// CNPJ da credenciadora.
    pub credenciadora_cnpj: Option<String>,
    /// `pago` ou `cancelado`.
    pub estado: String,
    /// Registro.
    pub criado_em: Instante,
}

/// Venda com itens e pagamentos.
#[derive(Debug, Clone, Serialize)]
pub struct VendaCompleta {
    /// Venda.
    #[serde(flatten)]
    pub venda: Venda,
    /// Itens.
    pub itens: Vec<ItemVenda>,
    /// Pagamentos.
    pub pagamentos: Vec<PagamentoVenda>,
}

impl VendaCompleta {
    /// Itens não cancelados.
    pub fn itens_validos(&self) -> impl Iterator<Item = &ItemVenda> {
        self.itens.iter().filter(|i| !i.cancelado)
    }

    /// Pagamentos não estornados.
    pub fn pagamentos_validos(&self) -> impl Iterator<Item = &PagamentoVenda> {
        self.pagamentos.iter().filter(|p| p.estado == "pago")
    }
}

// ───────────────────────────── pedidos ─────────────────────────────

/// Consumidor identificado na nota, sem cadastro.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consumidor {
    /// CPF ou CNPJ.
    #[serde(default)]
    pub documento: Option<String>,
    /// Nome.
    #[serde(default)]
    pub nome: Option<String>,
    /// E-mail.
    #[serde(default)]
    pub email: Option<String>,
}

impl Consumidor {
    /// Normaliza e valida.
    pub fn validar(&mut self, e: &mut Erros) {
        e.opcional("consumidor.documento", &mut self.documento, 18);
        e.opcional("consumidor.nome", &mut self.nome, 60);
        e.opcional("consumidor.email", &mut self.email, 60);
        if let Some(d) = &self.documento
            && let Some(d) = e.conferir("consumidor.documento", Documento::analisar(d))
        {
            self.documento = Some(d.como_str().to_string());
        }
    }
}

/// Item pedido pelo id, pelo código interno ou pelo GTIN do produto.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NovoItem {
    /// Produto.
    #[serde(default)]
    pub produto_id: Option<i64>,
    /// Código interno ou GTIN.
    #[serde(default)]
    pub produto_codigo: Option<String>,
    /// Quantidade.
    #[serde(default = "um")]
    pub quantidade: Escala4,
    /// Preço unitário (padrão: o do cadastro).
    #[serde(default)]
    pub preco_unitario: Option<Escala4>,
    /// Desconto.
    #[serde(default)]
    pub desconto: Escala4,
    /// Acréscimo.
    #[serde(default)]
    pub acrescimo: Escala4,
    /// Observação.
    #[serde(default)]
    pub observacao: Option<String>,
}

fn um() -> Escala4 {
    Escala4::de_bruto(10_000)
}

/// Dados do cartão ou do PIX.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DadosCartao {
    /// Bandeira (código `tBand` ou nome).
    #[serde(default)]
    pub bandeira: Option<String>,
    /// Autorização.
    #[serde(default)]
    pub autorizacao: Option<String>,
    /// CNPJ da credenciadora.
    #[serde(default)]
    pub credenciadora_cnpj: Option<String>,
}

impl DadosCartao {
    /// Normaliza e valida.
    pub fn validar(&mut self, e: &mut Erros, prefixo: &str) {
        let campo = |c: &str| format!("{prefixo}.{c}");
        e.opcional(&campo("bandeira"), &mut self.bandeira, 30);
        if let Some(b) = &self.bandeira
            && let Some(b) = e.conferir(&campo("bandeira"), bandeira(b))
        {
            self.bandeira = Some(b.codigo().to_string());
        }
        e.opcional(&campo("autorizacao"), &mut self.autorizacao, 128);
        e.opcional(
            &campo("credenciadora_cnpj"),
            &mut self.credenciadora_cnpj,
            18,
        );
        if let Some(c) = &self.credenciadora_cnpj
            && let Some(c) = e.conferir(&campo("credenciadora_cnpj"), Cnpj::novo(c))
        {
            self.credenciadora_cnpj = Some(c.como_str().to_string());
        }
    }
}

/// Pagamento pedido.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NovoPagamento {
    /// Forma de pagamento.
    pub forma_pagamento_id: i64,
    /// Valor.
    pub valor: Escala4,
    /// Cartão ou PIX.
    #[serde(default)]
    pub cartao: Option<DadosCartao>,
}

/// Dados da venda (criação).
#[derive(Debug, Clone, Deserialize)]
pub struct NovaVenda {
    /// Caixa.
    pub caixa_id: i64,
    /// Cliente cadastrado.
    #[serde(default)]
    pub cliente_id: Option<i64>,
    /// Consumidor sem cadastro.
    #[serde(default)]
    pub consumidor: Option<Consumidor>,
    /// Id da comanda ou do pedido no PDV.
    #[serde(default)]
    pub referencia_externa: Option<String>,
    /// Observação.
    #[serde(default)]
    pub observacao: Option<String>,
    /// Desconto da venda.
    #[serde(default)]
    pub desconto: Escala4,
    /// Acréscimo da venda.
    #[serde(default)]
    pub acrescimo: Escala4,
    /// Itens.
    #[serde(default)]
    pub itens: Vec<NovoItem>,
    /// Pagamentos.
    #[serde(default)]
    pub pagamentos: Vec<NovoPagamento>,
}

/// Alteração de uma venda aberta.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlteracaoVenda {
    /// Cliente (`null` tira).
    #[serde(default, deserialize_with = "presente")]
    pub cliente_id: Option<Option<i64>>,
    /// Consumidor (`null` tira).
    #[serde(default, deserialize_with = "presente")]
    pub consumidor: Option<Option<Consumidor>>,
    /// Observação (`null` tira).
    #[serde(default, deserialize_with = "presente")]
    pub observacao: Option<Option<String>>,
    /// Desconto.
    #[serde(default)]
    pub desconto: Option<Escala4>,
    /// Acréscimo.
    #[serde(default)]
    pub acrescimo: Option<Escala4>,
}

/// Distingue campo ausente (`None`) de `null` (`Some(None)`).
fn presente<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Alteração de um item.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlteracaoItem {
    /// Quantidade.
    #[serde(default)]
    pub quantidade: Option<Escala4>,
    /// Preço unitário.
    #[serde(default)]
    pub preco_unitario: Option<Escala4>,
    /// Desconto.
    #[serde(default)]
    pub desconto: Option<Escala4>,
    /// Acréscimo.
    #[serde(default)]
    pub acrescimo: Option<Escala4>,
    /// Observação.
    #[serde(default)]
    pub observacao: Option<String>,
}

// ───────────────────────────── leitura ─────────────────────────────

/// Venda pelo id.
pub async fn venda(pool: &SqlitePool, id: i64) -> Result<Venda, ErroApi> {
    sqlx::query_as("SELECT * FROM vendas WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("venda", id))
}

/// Venda com itens e pagamentos.
pub async fn completa(pool: &SqlitePool, id: i64) -> Result<VendaCompleta, ErroApi> {
    let venda = venda(pool, id).await?;
    let itens = sqlx::query_as("SELECT * FROM venda_itens WHERE venda_id = ? ORDER BY sequencia")
        .bind(id)
        .fetch_all(pool)
        .await?;
    let pagamentos =
        sqlx::query_as("SELECT * FROM venda_pagamentos WHERE venda_id = ? ORDER BY id")
            .bind(id)
            .fetch_all(pool)
            .await?;
    Ok(VendaCompleta {
        venda,
        itens,
        pagamentos,
    })
}

/// Venda pela referência do PDV.
pub async fn por_referencia(pool: &SqlitePool, referencia: &str) -> Result<Option<Venda>, ErroApi> {
    Ok(
        sqlx::query_as("SELECT * FROM vendas WHERE referencia_externa = ?")
            .bind(referencia)
            .fetch_optional(pool)
            .await?,
    )
}

/// Filtro da lista de vendas.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroVendas {
    /// Estado.
    pub estado: Option<EstadoVenda>,
    /// Caixa.
    pub caixa_id: Option<i64>,
    /// A partir do dia.
    pub de: Option<NaiveDate>,
    /// Até o dia (inclusive).
    pub ate: Option<NaiveDate>,
    /// Referência do PDV.
    pub referencia_externa: Option<String>,
}

/// Acrescenta o período (dias no fuso configurado) sobre uma coluna de data em UTC.
pub fn filtrar_periodo(
    q: &mut QueryBuilder<Sqlite>,
    coluna: &'static str,
    de: Option<NaiveDate>,
    ate: Option<NaiveDate>,
) {
    if let Some(de) = de {
        q.push(" AND ")
            .push(coluna)
            .push(" >= ")
            .push_bind(inicio_do_dia(de));
    }
    if let Some(seguinte) = ate.and_then(|d| d.succ_opt()) {
        q.push(" AND ")
            .push(coluna)
            .push(" < ")
            .push_bind(inicio_do_dia(seguinte));
    }
}

/// Vendas, da mais nova para a mais antiga.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroVendas,
) -> Result<Lista<Venda>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM vendas WHERE 1 = 1");
        if let Some(estado) = f.estado {
            q.push(" AND estado = ").push_bind(estado);
        }
        if let Some(caixa) = f.caixa_id {
            q.push(" AND caixa_id = ").push_bind(caixa);
        }
        if let Some(r) = &f.referencia_externa {
            q.push(" AND referencia_externa = ").push_bind(r.clone());
        }
        filtrar_periodo(q, "criado_em", f.de, f.ate);
    };
    let mut q = QueryBuilder::new("SELECT COUNT(*)");
    montar(&mut q);
    let total: i64 = q.build_query_scalar().fetch_one(pool).await?;
    let mut q = QueryBuilder::new("SELECT *");
    montar(&mut q);
    q.push(" ORDER BY id DESC LIMIT ")
        .push_bind(i64::from(pagina.por_pagina))
        .push(" OFFSET ")
        .push_bind(pagina.deslocamento());
    let dados = q.build_query_as().fetch_all(pool).await?;
    Ok(pagina.lista(dados, total))
}

// ───────────────────────────── gravação ─────────────────────────────

/// Item conferido, pronto para gravar.
struct ItemPronto {
    produto_id: i64,
    descricao: String,
    quantidade: Escala4,
    preco_unitario: Escala4,
    desconto: Escala4,
    acrescimo: Escala4,
    total: Escala4,
    observacao: Option<String>,
}

/// Total do item: quantidade × preço, arredondado em centavos (como o `vProd` da nota), menos o
/// desconto e mais o acréscimo.
fn total_do_item(
    quantidade: Escala4,
    preco: Escala4,
    desconto: Escala4,
    acrescimo: Escala4,
) -> Result<Escala4, String> {
    let bruto = arredondar(quantidade.para_decimal() * preco.para_decimal(), 2);
    let total = bruto - desconto.para_decimal() + acrescimo.para_decimal();
    if total < Decimal::ZERO {
        return Err("o desconto é maior que o valor do item".into());
    }
    Escala4::de_decimal(total).map_err(|e| e.to_string())
}

/// Confere as quantias de um item e devolve o total.
fn conferir_item(
    e: &mut Erros,
    prefixo: &str,
    quantidade: Escala4,
    preco: Escala4,
    desconto: Escala4,
    acrescimo: Escala4,
    casas: u32,
) -> Option<Escala4> {
    let campo = |c: &str| format!("{prefixo}{c}");
    let antes = e.quantos();
    e.exigir(
        quantidade > Escala4::ZERO,
        &campo("quantidade"),
        "precisa ser maior que zero",
    );
    e.exigir(
        quantidade.para_decimal().normalize().scale() <= casas,
        &campo("quantidade"),
        format!("a unidade aceita até {casas} casas decimais"),
    );
    for (nome, v) in [
        ("preco_unitario", preco),
        ("desconto", desconto),
        ("acrescimo", acrescimo),
    ] {
        e.exigir(v >= Escala4::ZERO, &campo(nome), "não pode ser negativo");
    }
    if e.quantos() > antes {
        return None;
    }
    e.conferir(
        &campo("desconto"),
        total_do_item(quantidade, preco, desconto, acrescimo),
    )
}

/// Produto do pedido, pelo id ou pelo código.
pub async fn produto_do_pedido(
    pool: &SqlitePool,
    e: &mut Erros,
    prefixo: &str,
    id: Option<i64>,
    codigo: Option<&str>,
) -> Result<Option<Registro<Produto>>, ErroApi> {
    let (campo, achado) = match (id, codigo) {
        (Some(id), _) => (
            "produto_id",
            super::cadastro::procurar::<Produto>(pool, id)
                .await?
                .filter(|p| p.carimbos.arquivado_em.is_none()),
        ),
        (None, Some(codigo)) => ("produto_codigo", por_codigo(pool, codigo).await?),
        (None, None) => {
            e.anotar(
                format!("{prefixo}produto_id"),
                "informe produto_id ou produto_codigo",
            );
            return Ok(None);
        }
    };
    if achado.is_none() {
        e.anotar(format!("{prefixo}{campo}"), "produto não encontrado");
    }
    Ok(achado)
}

async fn casas_da_unidade(pool: &SqlitePool, unidade_id: i64) -> Result<u32, ErroApi> {
    Ok(
        sqlx::query_scalar("SELECT casas_decimais FROM unidades WHERE id = ?")
            .bind(unidade_id)
            .fetch_one(pool)
            .await?,
    )
}

async fn preparar_item(
    pool: &SqlitePool,
    e: &mut Erros,
    prefixo: &str,
    mut novo: NovoItem,
) -> Result<Option<ItemPronto>, ErroApi> {
    let produto = produto_do_pedido(
        pool,
        e,
        prefixo,
        novo.produto_id,
        novo.produto_codigo.as_deref(),
    )
    .await?;
    let Some(produto) = produto else {
        return Ok(None);
    };
    e.opcional(&format!("{prefixo}observacao"), &mut novo.observacao, 500);
    let casas = casas_da_unidade(pool, produto.dados.unidade_id).await?;
    let preco = novo.preco_unitario.unwrap_or(produto.dados.preco);
    let total = conferir_item(
        e,
        prefixo,
        novo.quantidade,
        preco,
        novo.desconto,
        novo.acrescimo,
        casas,
    );
    Ok(total.map(|total| ItemPronto {
        produto_id: produto.id,
        descricao: produto.dados.descricao,
        quantidade: novo.quantidade,
        preco_unitario: preco,
        desconto: novo.desconto,
        acrescimo: novo.acrescimo,
        total,
        observacao: novo.observacao,
    }))
}

async fn preparar_pagamento(
    pool: &SqlitePool,
    e: &mut Erros,
    prefixo: &str,
    pagamento: &mut NovoPagamento,
) -> Result<(), ErroApi> {
    e.exigir(
        pagamento.valor > Escala4::ZERO,
        &format!("{prefixo}valor"),
        "precisa ser maior que zero",
    );
    e.exigir(
        pagamento.valor.para_decimal().normalize().scale() <= 2,
        &format!("{prefixo}valor"),
        "até 2 casas decimais",
    );
    let forma =
        super::cadastro::procurar::<FormaPagamento>(pool, pagamento.forma_pagamento_id).await?;
    e.exigir(
        forma.is_some_and(|f| f.dados.ativo),
        &format!("{prefixo}forma_pagamento_id"),
        "forma de pagamento não encontrada",
    );
    if let Some(c) = &mut pagamento.cartao {
        c.validar(e, &format!("{prefixo}cartao"));
    }
    Ok(())
}

async fn inserir_item(
    conexao: &mut SqliteConnection,
    venda_id: i64,
    item: &ItemPronto,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO venda_itens (venda_id, produto_id, sequencia, descricao, quantidade,
             preco_unitario, desconto, acrescimo, total, observacao, criado_em)
         VALUES (?1, ?2, (SELECT coalesce(MAX(sequencia), 0) + 1 FROM venda_itens WHERE venda_id = ?1),
                 ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) RETURNING id",
    )
    .bind(venda_id)
    .bind(item.produto_id)
    .bind(&item.descricao)
    .bind(item.quantidade)
    .bind(item.preco_unitario)
    .bind(item.desconto)
    .bind(item.acrescimo)
    .bind(item.total)
    .bind(&item.observacao)
    .bind(Instante::agora())
    .fetch_one(conexao)
    .await
}

async fn inserir_pagamento(
    conexao: &mut SqliteConnection,
    venda_id: i64,
    p: &NovoPagamento,
) -> Result<i64, sqlx::Error> {
    let cartao = p.cartao.clone().unwrap_or_default();
    sqlx::query_scalar(
        "INSERT INTO venda_pagamentos (venda_id, forma_pagamento_id, valor, autorizacao, bandeira,
             credenciadora_cnpj, criado_em) VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(venda_id)
    .bind(p.forma_pagamento_id)
    .bind(p.valor)
    .bind(cartao.autorizacao)
    .bind(cartao.bandeira)
    .bind(cartao.credenciadora_cnpj)
    .bind(Instante::agora())
    .fetch_one(conexao)
    .await
}

/// Soma itens e pagamentos da venda. O desconto não pode passar do subtotal.
async fn recalcular(conexao: &mut SqliteConnection, venda_id: i64) -> Result<(), ErroApi> {
    let (subtotal, desconto, acrescimo, pago): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT coalesce(SUM(total), 0) FROM venda_itens
                  WHERE venda_id = v.id AND cancelado = 0),
                v.desconto, v.acrescimo,
                (SELECT coalesce(SUM(valor), 0) FROM venda_pagamentos
                  WHERE venda_id = v.id AND estado = 'pago')
         FROM vendas v WHERE v.id = ?",
    )
    .bind(venda_id)
    .fetch_one(&mut *conexao)
    .await?;
    if desconto > subtotal {
        return Err(ErroApi::campo("desconto", "maior que a soma dos itens"));
    }
    let total = subtotal - desconto + acrescimo;
    sqlx::query("UPDATE vendas SET subtotal = ?, total = ?, pago = ?, troco = ? WHERE id = ?")
        .bind(subtotal)
        .bind(total)
        .bind(pago)
        .bind((pago - total).max(0))
        .bind(venda_id)
        .execute(conexao)
        .await?;
    Ok(())
}

fn conferir_ajustes(e: &mut Erros, desconto: Escala4, acrescimo: Escala4) {
    for (campo, v) in [("desconto", desconto), ("acrescimo", acrescimo)] {
        e.exigir(v >= Escala4::ZERO, campo, "não pode ser negativo");
        e.exigir(
            v.para_decimal().normalize().scale() <= 2,
            campo,
            "até 2 casas decimais",
        );
    }
}

async fn conferir_cliente(
    pool: &SqlitePool,
    e: &mut Erros,
    cliente_id: Option<i64>,
) -> Result<(), ErroApi> {
    let Some(id) = cliente_id else {
        return Ok(());
    };
    let achado = super::cadastro::procurar::<Cliente>(pool, id).await?;
    e.exigir(
        achado.is_some_and(|c| c.carimbos.arquivado_em.is_none()),
        "cliente_id",
        "cliente não encontrado",
    );
    Ok(())
}

/// Cria a venda com os itens e pagamentos que vieram.
pub async fn criar(estado: &Estado, mut nova: NovaVenda) -> Result<i64, ErroApi> {
    let pool = &estado.pool;
    let mut e = Erros::new();
    match super::cadastro::procurar::<Caixa>(pool, nova.caixa_id).await? {
        Some(c) if c.dados.ativo => {}
        _ => e.anotar("caixa_id", "caixa não encontrado"),
    }
    conferir_cliente(pool, &mut e, nova.cliente_id).await?;
    let mut consumidor = nova.consumidor.unwrap_or_default();
    consumidor.validar(&mut e);
    e.opcional("referencia_externa", &mut nova.referencia_externa, 100);
    e.opcional("observacao", &mut nova.observacao, 500);
    conferir_ajustes(&mut e, nova.desconto, nova.acrescimo);
    let mut itens = Vec::new();
    for (i, item) in nova.itens.into_iter().enumerate() {
        itens.extend(preparar_item(pool, &mut e, &format!("itens[{i}]."), item).await?);
    }
    for (i, p) in nova.pagamentos.iter_mut().enumerate() {
        preparar_pagamento(pool, &mut e, &format!("pagamentos[{i}]."), p).await?;
    }
    e.concluir()?;

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO vendas (caixa_id, cliente_id, consumidor_documento, consumidor_nome,
             consumidor_email, desconto, acrescimo, referencia_externa, observacao, criado_em)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(nova.caixa_id)
    .bind(nova.cliente_id)
    .bind(consumidor.documento)
    .bind(consumidor.nome)
    .bind(consumidor.email)
    .bind(nova.desconto)
    .bind(nova.acrescimo)
    .bind(&nova.referencia_externa)
    .bind(&nova.observacao)
    .bind(Instante(estado.agora()))
    .fetch_one(&mut *tx)
    .await?;
    for item in &itens {
        inserir_item(&mut tx, id, item).await?;
    }
    for p in &nova.pagamentos {
        inserir_pagamento(&mut tx, id, p).await?;
    }
    recalcular(&mut tx, id).await?;
    tx.commit().await?;
    Ok(id)
}

/// Apaga uma venda aberta (quando a emissão na mesma chamada é recusada).
pub async fn desfazer(pool: &SqlitePool, id: i64) -> Result<(), ErroApi> {
    sqlx::query("DELETE FROM vendas WHERE id = ? AND estado = 'aberta'")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Confere, dentro da transação, se a venda existe e está aberta.
async fn exigir_aberta(conexao: &mut SqliteConnection, id: i64) -> Result<(), ErroApi> {
    let estado: Option<EstadoVenda> = sqlx::query_scalar("SELECT estado FROM vendas WHERE id = ?")
        .bind(id)
        .fetch_optional(conexao)
        .await?;
    match estado {
        None => Err(inexistente("venda", id)),
        Some(EstadoVenda::Aberta) => Ok(()),
        Some(outro) => Err(ErroApi::Conflito(format!("a venda {id} está {outro}"))),
    }
}

/// Altera os dados de uma venda aberta.
pub async fn alterar(estado: &Estado, id: i64, a: AlteracaoVenda) -> Result<(), ErroApi> {
    let atual = venda(&estado.pool, id).await?;
    let mut e = Erros::new();
    let cliente_id = a.cliente_id.unwrap_or(atual.cliente_id);
    conferir_cliente(&estado.pool, &mut e, cliente_id).await?;
    let mut consumidor = match a.consumidor {
        Some(novo) => novo.unwrap_or_default(),
        None => Consumidor {
            documento: atual.consumidor_documento,
            nome: atual.consumidor_nome,
            email: atual.consumidor_email,
        },
    };
    consumidor.validar(&mut e);
    let mut observacao = a.observacao.unwrap_or(atual.observacao);
    e.opcional("observacao", &mut observacao, 500);
    let desconto = a.desconto.unwrap_or(atual.desconto);
    let acrescimo = a.acrescimo.unwrap_or(atual.acrescimo);
    conferir_ajustes(&mut e, desconto, acrescimo);
    e.concluir()?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    exigir_aberta(&mut tx, id).await?;
    sqlx::query(
        "UPDATE vendas SET cliente_id = ?, consumidor_documento = ?, consumidor_nome = ?,
             consumidor_email = ?, observacao = ?, desconto = ?, acrescimo = ? WHERE id = ?",
    )
    .bind(cliente_id)
    .bind(consumidor.documento)
    .bind(consumidor.nome)
    .bind(consumidor.email)
    .bind(observacao)
    .bind(desconto)
    .bind(acrescimo)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    recalcular(&mut tx, id).await?;
    tx.commit().await?;
    Ok(())
}

/// Acrescenta um item.
pub async fn acrescentar_item(
    estado: &Estado,
    venda_id: i64,
    novo: NovoItem,
) -> Result<ItemVenda, ErroApi> {
    venda(&estado.pool, venda_id).await?;
    let mut e = Erros::new();
    let item = preparar_item(&estado.pool, &mut e, "", novo).await?;
    e.concluir()?;
    let Some(item) = item else {
        return Err(ErroApi::Interno("item sem produto e sem erro".into()));
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    exigir_aberta(&mut tx, venda_id).await?;
    let id = inserir_item(&mut tx, venda_id, &item).await?;
    recalcular(&mut tx, venda_id).await?;
    tx.commit().await?;
    buscar_item(&estado.pool, venda_id, id).await
}

async fn buscar_item(pool: &SqlitePool, venda_id: i64, id: i64) -> Result<ItemVenda, ErroApi> {
    sqlx::query_as("SELECT * FROM venda_itens WHERE id = ? AND venda_id = ?")
        .bind(id)
        .bind(venda_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("item", id))
}

/// Altera um item não cancelado.
pub async fn alterar_item(
    estado: &Estado,
    venda_id: i64,
    id: i64,
    a: AlteracaoItem,
) -> Result<ItemVenda, ErroApi> {
    let atual = buscar_item(&estado.pool, venda_id, id).await?;
    if atual.cancelado {
        return Err(ErroApi::Conflito("o item está cancelado".into()));
    }
    let produto: Registro<Produto> = buscar(&estado.pool, atual.produto_id).await?;
    let casas = casas_da_unidade(&estado.pool, produto.dados.unidade_id).await?;
    let quantidade = a.quantidade.unwrap_or(atual.quantidade);
    let preco = a.preco_unitario.unwrap_or(atual.preco_unitario);
    let desconto = a.desconto.unwrap_or(atual.desconto);
    let acrescimo = a.acrescimo.unwrap_or(atual.acrescimo);
    let mut e = Erros::new();
    let total = conferir_item(&mut e, "", quantidade, preco, desconto, acrescimo, casas);
    let mut observacao = a.observacao.or(atual.observacao);
    e.opcional("observacao", &mut observacao, 500);
    e.concluir()?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    exigir_aberta(&mut tx, venda_id).await?;
    sqlx::query(
        "UPDATE venda_itens SET quantidade = ?, preco_unitario = ?, desconto = ?, acrescimo = ?,
             total = ?, observacao = ? WHERE id = ?",
    )
    .bind(quantidade)
    .bind(preco)
    .bind(desconto)
    .bind(acrescimo)
    .bind(total.unwrap_or_default())
    .bind(observacao)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    recalcular(&mut tx, venda_id).await?;
    tx.commit().await?;
    buscar_item(&estado.pool, venda_id, id).await
}

/// Cancela um item (fica na venda, sem somar).
pub async fn cancelar_item(estado: &Estado, venda_id: i64, id: i64) -> Result<(), ErroApi> {
    buscar_item(&estado.pool, venda_id, id).await?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    exigir_aberta(&mut tx, venda_id).await?;
    sqlx::query("UPDATE venda_itens SET cancelado = 1 WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    recalcular(&mut tx, venda_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Acrescenta um pagamento.
pub async fn acrescentar_pagamento(
    estado: &Estado,
    venda_id: i64,
    mut novo: NovoPagamento,
) -> Result<PagamentoVenda, ErroApi> {
    venda(&estado.pool, venda_id).await?;
    let mut e = Erros::new();
    preparar_pagamento(&estado.pool, &mut e, "", &mut novo).await?;
    e.concluir()?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    exigir_aberta(&mut tx, venda_id).await?;
    let id = inserir_pagamento(&mut tx, venda_id, &novo).await?;
    recalcular(&mut tx, venda_id).await?;
    tx.commit().await?;
    Ok(
        sqlx::query_as("SELECT * FROM venda_pagamentos WHERE id = ?")
            .bind(id)
            .fetch_one(&estado.pool)
            .await?,
    )
}

/// Estorna um pagamento.
pub async fn estornar_pagamento(estado: &Estado, venda_id: i64, id: i64) -> Result<(), ErroApi> {
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    exigir_aberta(&mut tx, venda_id).await?;
    let alterados = sqlx::query(
        "UPDATE venda_pagamentos SET estado = 'cancelado' WHERE id = ? AND venda_id = ?",
    )
    .bind(id)
    .bind(venda_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if alterados == 0 {
        return Err(inexistente("pagamento", id));
    }
    recalcular(&mut tx, venda_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Confere se a venda pode ser fechada: tem itens e está paga.
pub fn conferir_fechamento(v: &VendaCompleta) -> Result<(), ErroApi> {
    let mut e = Erros::new();
    e.exigir(
        v.itens_validos().next().is_some(),
        "itens",
        "a venda não tem itens",
    );
    e.exigir(
        v.venda.pago >= v.venda.total,
        "pagamentos",
        format!(
            "a soma dos pagamentos (R$ {}) é menor que o total (R$ {})",
            reais(v.venda.pago),
            reais(v.venda.total)
        ),
    );
    e.concluir()
}

/// Valor em reais para as mensagens (`1.234,50`).
pub fn reais(v: Escala4) -> String {
    dfe::comum::Valor::new(v.para_decimal()).exibir()
}

/// Fecha a venda, dentro da transação de quem chama.
pub async fn finalizar(
    conexao: &mut SqliteConnection,
    id: i64,
    agora: Instante,
) -> Result<(), ErroApi> {
    sqlx::query(
        "UPDATE vendas SET estado = 'finalizada', finalizado_em = coalesce(finalizado_em, ?)
         WHERE id = ? AND estado <> 'cancelada'",
    )
    .bind(agora)
    .bind(id)
    .execute(conexao)
    .await?;
    Ok(())
}

/// Cancela a venda, dentro da transação de quem chama.
pub async fn cancelar(
    conexao: &mut SqliteConnection,
    id: i64,
    motivo: &str,
    agora: Instante,
) -> Result<(), ErroApi> {
    sqlx::query(
        "UPDATE vendas SET estado = 'cancelada', motivo_cancelamento = ?, cancelado_em = ?
         WHERE id = ?",
    )
    .bind(motivo)
    .bind(agora)
    .bind(id)
    .execute(conexao)
    .await?;
    Ok(())
}

/// Documento do consumidor da venda: o do cliente cadastrado ou o informado.
pub async fn documento_do_consumidor(
    pool: &SqlitePool,
    v: &Venda,
) -> Result<Option<String>, ErroApi> {
    if let Some(id) = v.cliente_id {
        let cliente: Registro<Cliente> = buscar(pool, id).await?;
        if cliente.dados.documento.is_some() {
            return Ok(cliente.dados.documento);
        }
    }
    Ok(v.consumidor_documento.as_deref().map(normalizar_documento))
}
