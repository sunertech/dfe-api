//! Notas fiscais: registro, estados (plano §6), itens, histórico e XMLs.

use chrono::NaiveDate;
use dfe::calculo::{Calculo, ItemCalculado};
use dfe::comum::Valor;
use dfe::entidade::Nota as NotaLib;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use super::cadastro::{inexistente, paginar};
use super::vendas::filtrar_periodo;
use crate::db::compressao;
use crate::db::escala::Escala4;
use crate::db::tipos::{Ambiente, Modelo, enum_texto};
use crate::erro::ErroApi;
use crate::rotas::extrair::{Lista, Paginacao};
use crate::tempo::Instante;
use crate::texto::sha256;

enum_texto! {
    /// Estado da nota.
    Situacao {
        /// Número reservado.
        Criada = "criada",
        /// XML assinado e válido no XSD.
        Assinada = "assinada",
        /// Enviada, esperando a resposta.
        Transmitindo = "transmitindo",
        /// Uso autorizado.
        Autorizada = "autorizada",
        /// Rejeitada pela SEFAZ ou pelo XSD.
        Rejeitada = "rejeitada",
        /// Uso denegado (o número fica consumido).
        Denegada = "denegada",
        /// Emitida em contingência off-line, por transmitir.
        Contingencia = "contingencia",
        /// Enviada sem resposta: pode ter sido autorizada.
        Incerta = "incerta",
        /// Cancelada (110111).
        Cancelada = "cancelada",
        /// Cancelada por substituição (110112).
        Substituida = "substituida",
        /// Abandonada antes de autorizar.
        Descartada = "descartada",
        /// Número inutilizado.
        Inutilizada = "inutilizada",
    }
}

impl Situacao {
    /// Não vale mais: a venda pode ter outra nota.
    pub fn sem_efeito(self) -> bool {
        matches!(
            self,
            Self::Descartada
                | Self::Inutilizada
                | Self::Cancelada
                | Self::Substituida
                | Self::Denegada
        )
    }

    /// Ainda depende da SEFAZ?
    pub fn pendente(self) -> bool {
        matches!(
            self,
            Self::Criada | Self::Assinada | Self::Transmitindo | Self::Contingencia | Self::Incerta
        )
    }
}

enum_texto! {
    /// Forma de emissão.
    TipoEmissao {
        /// Normal.
        Normal = "normal",
        /// Contingência off-line da NFC-e.
        Offline = "offline",
        /// Contingência SVC-AN.
        SvcAn = "svc_an",
        /// Contingência SVC-RS.
        SvcRs = "svc_rs",
    }
}

/// Nota fiscal (sem o *snapshot*).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Nota {
    /// Id.
    pub id: i64,
    /// Emitente.
    pub emitente_id: i64,
    /// Venda.
    pub venda_id: Option<i64>,
    /// Caixa.
    pub caixa_id: Option<i64>,
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Série.
    pub serie: i64,
    /// Número.
    pub numero: i64,
    /// Chave de acesso.
    pub chave: Option<String>,
    /// Forma de emissão.
    pub tipo_emissao: TipoEmissao,
    /// Contingência em que foi emitida.
    pub contingencia_id: Option<i64>,
    /// Estado.
    pub situacao: Situacao,
    /// Nota em contingência que substitui esta.
    pub substituta_id: Option<i64>,
    /// `cStat` da SEFAZ.
    pub cstat: Option<i64>,
    /// Motivo da SEFAZ ou erro do XSD.
    pub motivo: Option<String>,
    /// Protocolo de autorização.
    pub protocolo: Option<String>,
    /// Recibo do lote assíncrono.
    pub recibo: Option<String>,
    /// Emissão.
    pub data_emissao: Instante,
    /// Autorização.
    pub data_autorizacao: Option<Instante>,
    /// Documento do destinatário.
    pub destinatario_documento: Option<String>,
    /// Nome do destinatário.
    pub destinatario_nome: Option<String>,
    /// Valor da nota.
    pub valor_total: Escala4,
    /// Tributos aproximados (Lei 12.741).
    pub valor_tributos: Option<Escala4>,
    /// IBS.
    pub valor_ibs: Option<Escala4>,
    /// CBS.
    pub valor_cbs: Option<Escala4>,
    /// Imposto Seletivo.
    pub valor_is: Option<Escala4>,
    /// QR Code da NFC-e.
    pub qrcode: Option<String>,
    /// URL de consulta da NFC-e.
    pub url_consulta: Option<String>,
    /// Criação.
    pub criado_em: Instante,
    /// Última mudança.
    pub atualizado_em: Instante,
}

const COLUNAS: &str = "id, emitente_id, venda_id, caixa_id, modelo, ambiente, serie, numero, chave,
     tipo_emissao, contingencia_id, situacao, substituta_id, cstat, motivo, protocolo, recibo,
     data_emissao, data_autorizacao, destinatario_documento, destinatario_nome, valor_total,
     valor_tributos, valor_ibs, valor_cbs, valor_is, qrcode, url_consulta, criado_em,
     atualizado_em";

// ───────────────────────────── leitura ─────────────────────────────

/// Nota pelo id.
pub async fn nota(pool: &SqlitePool, id: i64) -> Result<Nota, ErroApi> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUNAS} FROM notas WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| inexistente("nota", id))
}

/// Nota por uma coluna de texto única (`chave`, `idempotencia_chave`).
async fn por_texto(
    pool: &SqlitePool,
    coluna: &'static str,
    valor: &str,
) -> Result<Option<Nota>, ErroApi> {
    Ok(sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUNAS} FROM notas WHERE {coluna} = ? ORDER BY id DESC LIMIT 1"
    )))
    .bind(valor)
    .fetch_optional(pool)
    .await?)
}

/// Nota pela chave de acesso.
pub async fn por_chave(pool: &SqlitePool, chave: &str) -> Result<Option<Nota>, ErroApi> {
    por_texto(pool, "chave", chave).await
}

/// Última nota emitida com a chave de idempotência (a substituta, se houve contingência).
pub async fn por_idempotencia(pool: &SqlitePool, chave: &str) -> Result<Option<Nota>, ErroApi> {
    por_texto(pool, "idempotencia_chave", chave).await
}

/// Notas da venda, na ordem de emissão.
pub async fn da_venda(pool: &SqlitePool, venda_id: i64) -> Result<Vec<Nota>, ErroApi> {
    Ok(sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUNAS} FROM notas WHERE venda_id = ? ORDER BY id"
    )))
    .bind(venda_id)
    .fetch_all(pool)
    .await?)
}

/// Notas numa das situações, da mais antiga para a mais nova.
pub async fn por_situacao(pool: &SqlitePool, situacoes: &[Situacao]) -> Result<Vec<Nota>, ErroApi> {
    let mut q = QueryBuilder::new(format!("SELECT {COLUNAS} FROM notas WHERE situacao IN ("));
    let mut lista = q.separated(", ");
    for s in situacoes {
        lista.push_bind(*s);
    }
    q.push(") ORDER BY id");
    Ok(q.build_query_as().fetch_all(pool).await?)
}

/// *Snapshot* da entidade usada para gerar o XML (`Nota`, ou `Dps` na NFS-e).
pub async fn payload<T: DeserializeOwned>(pool: &SqlitePool, id: i64) -> Result<T, ErroApi> {
    let texto: String = sqlx::query_scalar("SELECT payload FROM notas WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("nota", id))?;
    Ok(serde_json::from_str(&texto)?)
}

/// Chave de idempotência com que a nota foi pedida.
pub async fn idempotencia(pool: &SqlitePool, id: i64) -> Result<Option<String>, ErroApi> {
    Ok(
        sqlx::query_scalar("SELECT idempotencia_chave FROM notas WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

/// Filtro da lista de notas.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroNotas {
    /// Modelo.
    pub modelo: Option<Modelo>,
    /// Estado.
    pub situacao: Option<Situacao>,
    /// Série.
    pub serie: Option<i64>,
    /// Número.
    pub numero: Option<i64>,
    /// Venda.
    pub venda_id: Option<i64>,
    /// Emitente.
    pub emitente_id: Option<i64>,
    /// Emitida a partir do dia.
    pub de: Option<NaiveDate>,
    /// Emitida até o dia (inclusive).
    pub ate: Option<NaiveDate>,
    /// Documento do destinatário.
    pub documento: Option<String>,
}

/// Notas, da mais nova para a mais antiga.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroNotas,
) -> Result<Lista<Nota>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM notas WHERE 1 = 1");
        if let Some(m) = f.modelo {
            q.push(" AND modelo = ").push_bind(m);
        }
        if let Some(s) = f.situacao {
            q.push(" AND situacao = ").push_bind(s);
        }
        for (coluna, valor) in [
            (" AND serie = ", f.serie),
            (" AND numero = ", f.numero),
            (" AND venda_id = ", f.venda_id),
            (" AND emitente_id = ", f.emitente_id),
        ] {
            if let Some(v) = valor {
                q.push(coluna).push_bind(v);
            }
        }
        if let Some(d) = &f.documento {
            q.push(" AND destinatario_documento = ")
                .push_bind(super::clientes::normalizar_documento(d));
        }
        filtrar_periodo(q, "data_emissao", f.de, f.ate);
    };
    paginar(pool, pagina, COLUNAS, "id DESC", montar).await
}

// ───────────────────────────── histórico ─────────────────────────────

/// Mudança de estado.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Historico {
    /// Estado anterior.
    pub de: Option<Situacao>,
    /// Estado novo.
    pub para: Situacao,
    /// `cStat`.
    pub cstat: Option<i64>,
    /// Motivo.
    pub motivo: Option<String>,
    /// Origem ou erro de comunicação.
    pub detalhe: Option<String>,
    /// Quando.
    pub criado_em: Instante,
}

/// Mudanças de estado da nota.
pub async fn historico(pool: &SqlitePool, nota_id: i64) -> Result<Vec<Historico>, ErroApi> {
    Ok(sqlx::query_as(
        "SELECT de, para, cstat, motivo, detalhe, criado_em FROM notas_historico
         WHERE nota_id = ? ORDER BY id",
    )
    .bind(nota_id)
    .fetch_all(pool)
    .await?)
}

async fn registrar(
    conexao: &mut SqliteConnection,
    nota_id: i64,
    de: Option<Situacao>,
    m: &Mudanca<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notas_historico (nota_id, de, para, cstat, motivo, detalhe, criado_em)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(nota_id)
    .bind(de)
    .bind(m.para)
    .bind(m.cstat)
    .bind(m.motivo)
    .bind(m.detalhe)
    .bind(Instante::agora())
    .execute(conexao)
    .await?;
    Ok(())
}

// ───────────────────────────── gravação ─────────────────────────────

/// Nota a gravar.
#[derive(Debug)]
pub struct NovaNota<'a> {
    /// Emitente.
    pub emitente_id: i64,
    /// Venda.
    pub venda_id: Option<i64>,
    /// Caixa.
    pub caixa_id: Option<i64>,
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Série.
    pub serie: i64,
    /// Número reservado.
    pub numero: i64,
    /// Emissão.
    pub data_emissao: Instante,
    /// Documento do destinatário.
    pub destinatario_documento: Option<&'a str>,
    /// Nome do destinatário.
    pub destinatario_nome: Option<&'a str>,
    /// Valor total.
    pub valor_total: Escala4,
    /// *Snapshot*.
    pub payload: &'a str,
    /// Chave de idempotência.
    pub idempotencia_chave: Option<&'a str>,
}

/// Grava a nota no estado `criada`.
pub async fn inserir(conexao: &mut SqliteConnection, n: &NovaNota<'_>) -> Result<i64, sqlx::Error> {
    let agora = Instante::agora();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO notas (emitente_id, venda_id, caixa_id, modelo, ambiente, serie, numero,
             situacao, data_emissao, destinatario_documento, destinatario_nome, valor_total,
             payload, idempotencia_chave, criado_em, atualizado_em)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'criada', ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(n.emitente_id)
    .bind(n.venda_id)
    .bind(n.caixa_id)
    .bind(n.modelo)
    .bind(n.ambiente)
    .bind(n.serie)
    .bind(n.numero)
    .bind(n.data_emissao)
    .bind(n.destinatario_documento)
    .bind(n.destinatario_nome)
    .bind(n.valor_total)
    .bind(n.payload)
    .bind(n.idempotencia_chave)
    .bind(agora)
    .bind(agora)
    .fetch_one(&mut *conexao)
    .await?;
    registrar(conexao, id, None, &Mudanca::para(Situacao::Criada)).await?;
    Ok(id)
}

/// Regrava o *snapshot* de uma nota corrigida.
pub async fn regravar(
    conexao: &mut SqliteConnection,
    id: i64,
    nota: &NotaLib,
) -> Result<(), ErroApi> {
    let destinatario = nota.destinatario.as_ref().map(|d| &d.pessoa);
    sqlx::query(
        "UPDATE notas SET payload = ?, data_emissao = ?, destinatario_documento = ?,
             destinatario_nome = ? WHERE id = ?",
    )
    .bind(serde_json::to_string(nota)?)
    .bind(Instante(nota.data_emissao.valor().to_utc()))
    .bind(
        destinatario
            .and_then(|p| p.documento.as_ref())
            .map(|d| d.como_str()),
    )
    .bind(destinatario.and_then(|p| p.nome.as_deref()))
    .bind(id)
    .execute(conexao)
    .await?;
    Ok(())
}

/// Nova situação da nota.
#[derive(Debug, Clone, Copy)]
pub struct Mudanca<'a> {
    /// Situação.
    pub para: Situacao,
    /// `cStat`.
    pub cstat: Option<i64>,
    /// Motivo.
    pub motivo: Option<&'a str>,
    /// Origem ou erro de comunicação (só no histórico).
    pub detalhe: Option<&'a str>,
}

impl<'a> Mudanca<'a> {
    /// Só a situação.
    pub fn para(para: Situacao) -> Self {
        Self {
            para,
            cstat: None,
            motivo: None,
            detalhe: None,
        }
    }

    /// Com o resultado da SEFAZ.
    pub fn sefaz(para: Situacao, cstat: u16, motivo: &'a str) -> Self {
        Self {
            cstat: Some(i64::from(cstat)),
            motivo: Some(motivo),
            ..Self::para(para)
        }
    }

    /// Com um motivo da própria API.
    pub fn motivo(para: Situacao, motivo: &'a str) -> Self {
        Self {
            motivo: Some(motivo),
            ..Self::para(para)
        }
    }

    /// Com detalhe no histórico.
    pub fn detalhe(mut self, detalhe: &'a str) -> Self {
        self.detalhe = Some(detalhe);
        self
    }
}

/// Muda a situação e grava o histórico. `409` se a nota não está numa das situações `de`.
pub async fn transicionar(
    conexao: &mut SqliteConnection,
    id: i64,
    de: &[Situacao],
    mudanca: &Mudanca<'_>,
) -> Result<Situacao, ErroApi> {
    let atual: Situacao = sqlx::query_scalar("SELECT situacao FROM notas WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *conexao)
        .await?
        .ok_or_else(|| inexistente("nota", id))?;
    if !de.contains(&atual) {
        return Err(ErroApi::Conflito(format!("a nota {id} está {atual}")));
    }
    sqlx::query(
        "UPDATE notas SET situacao = ?, cstat = ?, motivo = ?, atualizado_em = ? WHERE id = ?",
    )
    .bind(mudanca.para)
    .bind(mudanca.cstat)
    .bind(mudanca.motivo)
    .bind(Instante::agora())
    .bind(id)
    .execute(&mut *conexao)
    .await?;
    registrar(conexao, id, Some(atual), mudanca).await?;
    Ok(atual)
}

/// Dados do XML assinado.
#[derive(Debug)]
pub struct Assinatura<'a> {
    /// Chave.
    pub chave: &'a str,
    /// Forma de emissão.
    pub tipo_emissao: TipoEmissao,
    /// Contingência.
    pub contingencia_id: Option<i64>,
    /// QR Code.
    pub qrcode: Option<&'a str>,
    /// URL de consulta.
    pub url_consulta: Option<&'a str>,
    /// *Snapshot* com o código numérico da chave.
    pub payload: &'a str,
}

/// Grava o que saiu da assinatura.
pub async fn gravar_assinatura(
    conexao: &mut SqliteConnection,
    id: i64,
    a: &Assinatura<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE notas SET chave = ?, tipo_emissao = ?, contingencia_id = ?, qrcode = ?,
             url_consulta = ?, payload = ? WHERE id = ?",
    )
    .bind(a.chave)
    .bind(a.tipo_emissao)
    .bind(a.contingencia_id)
    .bind(a.qrcode)
    .bind(a.url_consulta)
    .bind(a.payload)
    .bind(id)
    .execute(conexao)
    .await?;
    Ok(())
}

/// Grava o protocolo de autorização.
pub async fn gravar_protocolo(
    conexao: &mut SqliteConnection,
    id: i64,
    numero: Option<&str>,
    data: Instante,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE notas SET protocolo = ?, data_autorizacao = ? WHERE id = ?")
        .bind(numero)
        .bind(data)
        .bind(id)
        .execute(conexao)
        .await?;
    Ok(())
}

/// Grava a chave da NFS-e, que só existe depois de autorizada.
pub async fn gravar_chave(
    conexao: &mut SqliteConnection,
    id: i64,
    chave: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE notas SET chave = ? WHERE id = ?")
        .bind(chave)
        .bind(id)
        .execute(conexao)
        .await?;
    Ok(())
}

/// Grava o serviço da NFS-e como item (relatórios).
pub async fn gravar_servico(
    conexao: &mut SqliteConnection,
    id: i64,
    codigo: &str,
    descricao: &str,
    valor: Escala4,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO nota_itens (nota_id, numero, codigo, descricao, quantidade, valor_total)
         VALUES (?, 1, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(codigo)
    .bind(descricao)
    .bind(Escala4::de_bruto(10_000))
    .bind(valor)
    .execute(conexao)
    .await?;
    Ok(())
}

/// Grava o recibo do lote em processamento.
pub async fn gravar_recibo(
    conexao: &mut SqliteConnection,
    id: i64,
    recibo: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE notas SET recibo = ? WHERE id = ?")
        .bind(recibo)
        .bind(id)
        .execute(conexao)
        .await?;
    Ok(())
}

/// Liga a nota à que a substitui.
pub async fn gravar_substituta(
    conexao: &mut SqliteConnection,
    id: i64,
    substituta_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE notas SET substituta_id = ? WHERE id = ?")
        .bind(substituta_id)
        .bind(id)
        .execute(conexao)
        .await?;
    Ok(())
}

/// Valor da Lib (2 casas) na escala do banco.
fn escala(v: Valor) -> Escala4 {
    Escala4::de_decimal(v.arredondado().valor()).unwrap_or_default()
}

/// Valor total da nota calculada.
pub fn valor_da_nota(calculo: &Calculo) -> Escala4 {
    escala(calculo.totais.valor_nota)
}

/// Regrava os totais e o resumo dos itens (relatórios).
pub async fn gravar_calculo(
    conexao: &mut SqliteConnection,
    id: i64,
    nota: &NotaLib,
    calculo: &Calculo,
    produtos: &[Option<i64>],
) -> Result<(), sqlx::Error> {
    let t = &calculo.totais;
    sqlx::query(
        "UPDATE notas SET valor_total = ?, valor_tributos = ?, valor_ibs = ?, valor_cbs = ?,
             valor_is = ? WHERE id = ?",
    )
    .bind(escala(t.valor_nota))
    .bind(escala(t.tributos_aproximados))
    .bind(t.ibs_cbs.as_ref().map(|x| escala(x.ibs)))
    .bind(t.ibs_cbs.as_ref().map(|x| escala(x.cbs.valor)))
    .bind(t.seletivo.map(escala))
    .bind(id)
    .execute(&mut *conexao)
    .await?;
    sqlx::query("DELETE FROM nota_itens WHERE nota_id = ?")
        .bind(id)
        .execute(&mut *conexao)
        .await?;
    for (i, (item, c)) in nota.itens.iter().zip(&calculo.itens).enumerate() {
        let produto = produtos.get(i).copied().flatten();
        inserir_item(conexao, id, item, c, produto).await?;
    }
    Ok(())
}

async fn inserir_item(
    conexao: &mut SqliteConnection,
    nota_id: i64,
    item: &dfe::entidade::Item,
    c: &ItemCalculado,
    produto_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    use dfe::calculo::ValoresApuracao;
    let t = &item.tributacao;
    let ibs_cbs = c.ibs_cbs.as_ref();
    let (ibs_uf, ibs_mun) = match ibs_cbs.map(|i| &i.apuracao) {
        Some(ValoresApuracao::Padrao(g)) => (Some(g.ibs_uf.valor), Some(g.ibs_municipio.valor)),
        _ => (None, None),
    };
    sqlx::query(
        "INSERT INTO nota_itens (nota_id, numero, produto_id, codigo, descricao, ncm, cfop,
             quantidade, valor_total, icms_codigo, valor_icms, pis_cst, valor_pis, cofins_cst,
             valor_cofins, ibscbs_cst, cclass_trib, base_ibscbs, valor_ibs_uf, valor_ibs_mun,
             valor_cbs, valor_is)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(nota_id)
    .bind(i64::from(c.numero))
    .bind(produto_id)
    .bind(&item.produto.codigo)
    .bind(&item.produto.descricao)
    .bind(item.produto.ncm.como_str())
    .bind(i64::from(item.cfop.valor()))
    .bind(Escala4::de_decimal(item.quantidade.valor()).unwrap_or_default())
    .bind(escala(
        c.valor_bruto - c.ajustes.desconto + c.ajustes.frete + c.ajustes.seguro + c.ajustes.outras,
    ))
    .bind(t.icms.as_ref().map(|i| i.codigo()))
    .bind(c.icms.valor.map(escala))
    .bind(t.pis.as_ref().map(|p| p.codigo()))
    .bind(escala(c.pis.valor))
    .bind(t.cofins.as_ref().map(|p| p.codigo()))
    .bind(escala(c.cofins.valor))
    .bind(t.ibs_cbs.as_ref().map(|i| i.cst.como_str().to_string()))
    .bind(
        t.ibs_cbs
            .as_ref()
            .map(|i| i.classificacao.como_str().to_string()),
    )
    .bind(ibs_cbs.and_then(|i| i.base()).map(escala))
    .bind(ibs_uf.map(escala))
    .bind(ibs_mun.map(escala))
    .bind(ibs_cbs.map(|i| escala(i.cbs())))
    .bind(c.seletivo.as_ref().map(|s| escala(s.valor)))
    .execute(conexao)
    .await?;
    Ok(())
}

/// Produtos dos itens da nota, na ordem (para reemitir).
pub async fn produtos(pool: &SqlitePool, nota_id: i64) -> Result<Vec<Option<i64>>, ErroApi> {
    Ok(
        sqlx::query_scalar("SELECT produto_id FROM nota_itens WHERE nota_id = ? ORDER BY numero")
            .bind(nota_id)
            .fetch_all(pool)
            .await?,
    )
}

// ───────────────────────────── XMLs ─────────────────────────────

enum_texto! {
    /// Tipo do XML guardado.
    TipoXml {
        /// `NFe` assinada.
        Assinado = "assinado",
        /// `nfeProc`.
        Autorizado = "autorizado",
        /// Retorno da SEFAZ.
        Retorno = "retorno",
        /// Pedido de evento.
        Evento = "evento",
        /// `procEventoNFe`.
        EventoProcessado = "evento_processado",
        /// `procInutNFe`.
        InutilizacaoProcessada = "inutilizacao_processada",
        /// DPS da NFS-e.
        Dps = "dps",
        /// NFS-e.
        Nfse = "nfse",
    }
}

/// A que o XML pertence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dono {
    /// Nota.
    Nota(i64),
    /// Evento fiscal.
    Evento(i64),
    /// Inutilização.
    Inutilizacao(i64),
}

impl Dono {
    fn coluna(self) -> (&'static str, i64) {
        match self {
            Self::Nota(id) => ("nota_id", id),
            Self::Evento(id) => ("evento_id", id),
            Self::Inutilizacao(id) => ("inutilizacao_id", id),
        }
    }
}

/// Guarda um XML comprimido (nunca apaga os anteriores).
pub async fn gravar_xml(
    conexao: &mut SqliteConnection,
    dono: Dono,
    tipo: TipoXml,
    xml: &str,
) -> Result<(), ErroApi> {
    let (coluna, id) = dono.coluna();
    let conteudo = compressao::comprimir_xml(xml).map_err(|e| ErroApi::Interno(e.to_string()))?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO xmls ({coluna}, tipo, conteudo, sha256, tamanho, criado_em)
         VALUES (?, ?, ?, ?, ?, ?)"
    )))
    .bind(id)
    .bind(tipo)
    .bind(conteudo)
    .bind(sha256(xml.as_bytes()))
    .bind(xml.len() as i64)
    .bind(Instante::agora())
    .execute(conexao)
    .await?;
    Ok(())
}

/// Lê o XML mais recente do tipo.
pub async fn ler_xml(
    pool: &SqlitePool,
    dono: Dono,
    tipo: TipoXml,
) -> Result<Option<String>, ErroApi> {
    let (coluna, id) = dono.coluna();
    let linha: Option<(Vec<u8>, i64)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT conteudo, tamanho FROM xmls WHERE {coluna} = ? AND tipo = ?
         ORDER BY id DESC LIMIT 1"
    )))
    .bind(id)
    .bind(tipo)
    .fetch_optional(pool)
    .await?;
    linha
        .map(|(conteudo, tamanho)| {
            compressao::descomprimir_xml(&conteudo, usize::try_from(tamanho).unwrap_or(0))
                .map_err(|e| ErroApi::Interno(format!("XML {tipo} de {coluna} {id}: {e}")))
        })
        .transpose()
}

/// XML que vale hoje: o autorizado ou, antes dele, o assinado.
pub async fn xml_vigente(pool: &SqlitePool, nota_id: i64) -> Result<Option<String>, ErroApi> {
    let dono = Dono::Nota(nota_id);
    match ler_xml(pool, dono, TipoXml::Autorizado).await? {
        Some(xml) => Ok(Some(xml)),
        None => ler_xml(pool, dono, TipoXml::Assinado).await,
    }
}
