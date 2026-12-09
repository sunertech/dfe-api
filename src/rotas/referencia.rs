//! Consultas às tabelas de referência (`docs/endpoints.md` §7): localidades, CFOP, NCM, IBPT,
//! cClassTrib, alíquotas, webservices e serviços nacionais.

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::NaiveDate;
use dfe::comum::CodigoIbge;
use dfe::provedor::{ErroProvedor, TabelasTributarias};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};

use super::extrair::{Consulta, Lista, Paginacao};
use crate::db::escala::Escala4;
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::texto::normalizar_busca;

/// Rotas.
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/ufs", get(ufs))
        .route("/v1/municipios", get(municipios))
        .route("/v1/paises", get(paises))
        .route("/v1/cfops", get(cfops))
        .route("/v1/ncms", get(ncms))
        .route("/v1/ncms/{codigo}", get(ncm))
        .route("/v1/ibpt/{ncm}", get(ibpt))
        .route("/v1/cclass-trib", get(cclass_trib))
        .route("/v1/aliquotas-ibscbs", get(aliquotas_ibscbs))
        .route("/v1/webservices", get(webservices))
        .route("/v1/servicos-nacionais", get(servicos_nacionais))
}

/// Só o texto procurado.
#[derive(Debug, Deserialize)]
struct Busca {
    busca: Option<String>,
}

impl Busca {
    /// O texto contém todas as palavras procuradas (sem acento e sem caixa)?
    fn confere(&self, texto: &str) -> bool {
        let Some(busca) = &self.busca else {
            return true;
        };
        let texto = normalizar_busca(texto);
        normalizar_busca(busca)
            .split(' ')
            .all(|palavra| texto.contains(palavra))
    }
}

/// Condição `coluna LIKE %palavra%` para cada palavra da busca normalizada.
fn contem_palavras(q: &mut QueryBuilder<Sqlite>, coluna: &'static str, busca: &str) {
    for palavra in normalizar_busca(busca).split(' ').filter(|p| !p.is_empty()) {
        q.push(" AND ")
            .push(coluna)
            .push(" LIKE ")
            .push_bind(format!("%{}%", escapar_like(palavra)))
            .push(" ESCAPE '\\'");
    }
}

/// Protege os curingas do `LIKE`.
pub(crate) fn escapar_like(texto: &str) -> String {
    texto
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Executa a busca (a partir de ` FROM …`) paginada.
async fn paginar<T>(
    pool: &SqlitePool,
    pagina: Paginacao,
    colunas: &str,
    ordem: &str,
    montar: impl Fn(&mut QueryBuilder<Sqlite>),
) -> Result<Lista<T>, ErroApi>
where
    T: for<'r> FromRow<'r, sqlx::sqlite::SqliteRow> + Send + Unpin,
{
    let mut q = QueryBuilder::new("SELECT COUNT(*)");
    montar(&mut q);
    let total: i64 = q.build_query_scalar().fetch_one(pool).await?;
    let mut q = QueryBuilder::new("SELECT ");
    q.push(colunas);
    montar(&mut q);
    q.push(" ORDER BY ")
        .push(ordem)
        .push(" LIMIT ")
        .push_bind(i64::from(pagina.por_pagina))
        .push(" OFFSET ")
        .push_bind(pagina.deslocamento());
    let dados = q.build_query_as().fetch_all(pool).await?;
    Ok(pagina.lista(dados, total))
}

/// Data da query (`AAAA-MM-DD`; padrão: hoje).
fn data_ou_hoje(texto: Option<&str>) -> Result<NaiveDate, ErroApi> {
    match texto {
        Some(t) => NaiveDate::parse_from_str(t, "%Y-%m-%d")
            .map_err(|_| ErroApi::campo("data", "use AAAA-MM-DD")),
        None => Ok(chrono::Local::now().date_naive()),
    }
}

// ───────────────────────────── localidades ─────────────────────────────

#[derive(Debug, Serialize, FromRow)]
struct LinhaUf {
    codigo: i64,
    sigla: String,
    nome: String,
    fuso_horario: String,
    autorizador_nfe: String,
    autorizador_nfce: String,
    svc: String,
}

async fn ufs(
    State(estado): State<AppState>,
    pagina: Paginacao,
) -> Result<Json<Lista<LinhaUf>>, ErroApi> {
    paginar(&estado.pool, pagina, "*", "sigla", |q| {
        q.push(" FROM ufs");
    })
    .await
    .map(Json)
}

#[derive(Debug, Deserialize)]
struct FiltroMunicipio {
    uf: Option<String>,
    busca: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
struct LinhaMunicipio {
    codigo: i64,
    nome: String,
    uf: String,
}

async fn municipios(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(f): Consulta<FiltroMunicipio>,
) -> Result<Json<Lista<LinhaMunicipio>>, ErroApi> {
    paginar(
        &estado.pool,
        pagina,
        "m.codigo, m.nome, u.sigla AS uf",
        "m.nome_busca, u.sigla",
        |q| {
            q.push(" FROM municipios m JOIN ufs u ON u.codigo = m.uf_codigo WHERE 1 = 1");
            if let Some(uf) = &f.uf {
                q.push(" AND u.sigla = ")
                    .push_bind(uf.trim().to_ascii_uppercase());
            }
            if let Some(busca) = &f.busca {
                contem_palavras(q, "m.nome_busca", busca);
            }
        },
    )
    .await
    .map(Json)
}

#[derive(Debug, Serialize, FromRow)]
struct LinhaPais {
    codigo: i64,
    nome: String,
    sigla_iso: Option<String>,
}

async fn paises(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(busca): Consulta<Busca>,
) -> Result<Json<Lista<LinhaPais>>, ErroApi> {
    let mut linhas: Vec<LinhaPais> = sqlx::query_as("SELECT * FROM paises ORDER BY nome")
        .fetch_all(&estado.pool)
        .await?;
    linhas.retain(|p| busca.confere(&p.nome));
    Ok(Json(pagina.fatiar(linhas)))
}

// ───────────────────────────── códigos fiscais ─────────────────────────────

#[derive(Debug, Serialize, FromRow)]
struct LinhaCfop {
    codigo: i64,
    descricao: String,
}

async fn cfops(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(busca): Consulta<Busca>,
) -> Result<Json<Lista<LinhaCfop>>, ErroApi> {
    let mut linhas: Vec<LinhaCfop> = sqlx::query_as("SELECT * FROM cfops ORDER BY codigo")
        .fetch_all(&estado.pool)
        .await?;
    linhas.retain(|c| busca.confere(&format!("{} {}", c.codigo, c.descricao)));
    Ok(Json(pagina.fatiar(linhas)))
}

#[derive(Debug, Deserialize)]
struct FiltroNcm {
    busca: Option<String>,
    data: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
struct LinhaNcm {
    codigo: String,
    descricao: String,
    descricao_completa: String,
    vigencia_inicio: String,
    vigencia_fim: Option<String>,
    ato: Option<String>,
}

const COLUNAS_NCM: &str =
    "codigo, descricao, descricao_completa, vigencia_inicio, vigencia_fim, ato";

async fn ncms(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(f): Consulta<FiltroNcm>,
) -> Result<Json<Lista<LinhaNcm>>, ErroApi> {
    let data = data_ou_hoje(f.data.as_deref())?.to_string();
    paginar(&estado.pool, pagina, COLUNAS_NCM, "codigo", |q| {
        q.push(" FROM ncms WHERE vigencia_inicio <= ")
            .push_bind(data.clone())
            .push(" AND (vigencia_fim IS NULL OR vigencia_fim >= ")
            .push_bind(data.clone())
            .push(")");
        let Some(busca) = &f.busca else {
            return;
        };
        // Código (com ou sem pontos) procura pelo começo; o resto, pela descrição.
        let digitos: String = busca.chars().filter(|c| !matches!(c, '.' | ' ')).collect();
        if !digitos.is_empty() && digitos.bytes().all(|b| b.is_ascii_digit()) {
            q.push(" AND codigo LIKE ").push_bind(format!("{digitos}%"));
        } else {
            contem_palavras(q, "descricao_busca", busca);
        }
    })
    .await
    .map(Json)
}

async fn ncm(
    State(estado): State<AppState>,
    Path(codigo): Path<String>,
) -> Result<Json<LinhaNcm>, ErroApi> {
    let codigo = codigo.replace('.', "");
    sqlx::query_as(
        "SELECT codigo, descricao, descricao_completa, vigencia_inicio, vigencia_fim, ato
         FROM ncms WHERE codigo = ? ORDER BY vigencia_inicio DESC LIMIT 1",
    )
    .bind(&codigo)
    .fetch_optional(&estado.pool)
    .await?
    .map(Json)
    .ok_or_else(|| ErroApi::NaoEncontrado(format!("NCM {codigo} inexistente")))
}

#[derive(Debug, Deserialize)]
struct FiltroIbpt {
    uf: String,
    #[serde(default)]
    ex: String,
}

#[derive(Debug, Serialize, FromRow)]
struct LinhaIbpt {
    uf: String,
    codigo: String,
    ex: String,
    descricao: String,
    nacional: Escala4,
    importado: Escala4,
    estadual: Escala4,
    municipal: Escala4,
    vigencia_inicio: String,
    vigencia_fim: String,
    versao: String,
    fonte: String,
}

async fn ibpt(
    State(estado): State<AppState>,
    Path(codigo): Path<String>,
    Consulta(f): Consulta<FiltroIbpt>,
) -> Result<Json<LinhaIbpt>, ErroApi> {
    let codigo = codigo.replace('.', "");
    let uf = f.uf.trim().to_ascii_uppercase();
    sqlx::query_as(
        "SELECT uf, codigo, ex, descricao, nacional, importado, estadual, municipal,
                vigencia_inicio, vigencia_fim, versao, fonte
         FROM ibpt WHERE uf = ? AND codigo = ? AND ex = ? AND tipo = 0",
    )
    .bind(&uf)
    .bind(&codigo)
    .bind(f.ex.trim())
    .fetch_optional(&estado.pool)
    .await?
    .map(Json)
    .ok_or_else(|| ErroApi::NaoEncontrado(format!("sem IBPT para {codigo} em {uf}")))
}

#[derive(Debug, Deserialize)]
struct FiltroClasse {
    cst: Option<String>,
    documento: Option<String>,
    data: Option<String>,
    busca: Option<String>,
}

#[derive(Debug, FromRow)]
struct LinhaClasse {
    cst: String,
    codigo: String,
    descricao: String,
    descricao_completa: String,
    tipo_aliquota: String,
    reducao_ibs: Escala4,
    reducao_cbs: Escala4,
    indicadores: String,
    documentos: String,
    vigencia_inicio: String,
    vigencia_fim: Option<String>,
}

#[derive(Debug, Serialize)]
struct ClasseTributaria {
    cst: String,
    codigo: String,
    descricao: String,
    descricao_completa: String,
    tipo_aliquota: String,
    reducao_ibs: Escala4,
    reducao_cbs: Escala4,
    indicadores: Value,
    documentos: Vec<String>,
    vigencia_inicio: String,
    vigencia_fim: Option<String>,
}

async fn cclass_trib(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(f): Consulta<FiltroClasse>,
) -> Result<Json<Lista<ClasseTributaria>>, ErroApi> {
    let data = data_ou_hoje(f.data.as_deref())?.to_string();
    let linhas: Vec<LinhaClasse> = sqlx::query_as(
        "SELECT cst, codigo, descricao, descricao_completa, tipo_aliquota, reducao_ibs,
                reducao_cbs, indicadores, documentos, vigencia_inicio, vigencia_fim
         FROM cclass_trib
         WHERE vigencia_inicio <= ?1 AND (vigencia_fim IS NULL OR vigencia_fim >= ?1)
           AND (?2 IS NULL OR cst = ?2)
         ORDER BY codigo",
    )
    .bind(&data)
    .bind(&f.cst)
    .fetch_all(&estado.pool)
    .await?;
    let busca = Busca { busca: f.busca };
    let mut classes = Vec::new();
    for l in linhas {
        let documentos: Vec<String> = serde_json::from_str(&l.documentos)?;
        if let Some(d) = &f.documento
            && !documentos.contains(d)
        {
            continue;
        }
        if !busca.confere(&format!(
            "{} {} {}",
            l.codigo, l.descricao, l.descricao_completa
        )) {
            continue;
        }
        classes.push(ClasseTributaria {
            indicadores: serde_json::from_str(&l.indicadores)?,
            documentos,
            cst: l.cst,
            codigo: l.codigo,
            descricao: l.descricao,
            descricao_completa: l.descricao_completa,
            tipo_aliquota: l.tipo_aliquota,
            reducao_ibs: l.reducao_ibs,
            reducao_cbs: l.reducao_cbs,
            vigencia_inicio: l.vigencia_inicio,
            vigencia_fim: l.vigencia_fim,
        });
    }
    Ok(Json(pagina.fatiar(classes)))
}

#[derive(Debug, Deserialize)]
struct FiltroAliquotas {
    municipio: u32,
    data: Option<String>,
}

#[derive(Debug, Serialize)]
struct AliquotasVigentes {
    cbs: String,
    ibs_uf: String,
    ibs_mun: String,
}

async fn aliquotas_ibscbs(
    State(estado): State<AppState>,
    Consulta(f): Consulta<FiltroAliquotas>,
) -> Result<Json<AliquotasVigentes>, ErroApi> {
    let data = data_ou_hoje(f.data.as_deref())?;
    let municipio = CodigoIbge::new(f.municipio)
        .ok()
        .filter(|c| c.municipio())
        .ok_or_else(|| ErroApi::campo("municipio", "código IBGE de 7 dígitos"))?;
    let a = estado
        .provedor
        .aliquotas_ibs_cbs(municipio, data)
        .await
        .map_err(|e| match e {
            ErroProvedor::NaoEncontrado(m) => {
                ErroApi::NaoEncontrado(format!("não encontrada: {m}"))
            }
            outro => ErroApi::Interno(outro.to_string()),
        })?;
    Ok(Json(AliquotasVigentes {
        cbs: a.cbs.to_string(),
        ibs_uf: a.ibs_uf.to_string(),
        ibs_mun: a.ibs_municipio.to_string(),
    }))
}

// ───────────────────────────── webservices e serviços ─────────────────────────────

#[derive(Debug, Deserialize)]
struct FiltroWebservice {
    orgao: Option<String>,
    modelo: Option<String>,
    ambiente: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
struct LinhaWebservice {
    orgao: String,
    modelo: String,
    ambiente: String,
    servico: String,
    versao: String,
    url: String,
    operacao_soap: Option<String>,
}

async fn webservices(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(f): Consulta<FiltroWebservice>,
) -> Result<Json<Lista<LinhaWebservice>>, ErroApi> {
    paginar(
        &estado.pool,
        pagina,
        "orgao, modelo, ambiente, servico, versao, url, operacao_soap",
        "orgao, modelo, ambiente, servico",
        |q| {
            q.push(" FROM webservices WHERE 1 = 1");
            for (coluna, valor) in [
                (" AND orgao = ", &f.orgao),
                (" AND modelo = ", &f.modelo),
                (" AND ambiente = ", &f.ambiente),
            ] {
                if let Some(v) = valor {
                    q.push(coluna).push_bind(v.clone());
                }
            }
        },
    )
    .await
    .map(Json)
}

#[derive(Debug, Serialize, FromRow)]
struct LinhaServico {
    codigo: String,
    descricao: String,
    item_lc116: Option<String>,
    nbs: Option<String>,
}

async fn servicos_nacionais(
    State(estado): State<AppState>,
    pagina: Paginacao,
    Consulta(busca): Consulta<Busca>,
) -> Result<Json<Lista<LinhaServico>>, ErroApi> {
    let mut linhas: Vec<LinhaServico> = sqlx::query_as(
        "SELECT codigo, descricao, item_lc116, nbs FROM servicos_nacionais ORDER BY codigo",
    )
    .fetch_all(&estado.pool)
    .await?;
    linhas.retain(|s| {
        busca.confere(&format!(
            "{} {} {}",
            s.codigo,
            s.item_lc116.as_deref().unwrap_or_default(),
            s.descricao
        ))
    });
    Ok(Json(pagina.fatiar(linhas)))
}
