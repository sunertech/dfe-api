//! Tabelas de referência (`docs/banco.md` §3 e §10): importação a partir dos arquivos oficiais
//! (IBPT em CSV, NCM em JSON do Siscomex) ou dos CSVs de `dados/`.
//!
//! Cada importação é **transacional** (tudo ou nada): apaga e regrava a tabela (no IBPT, só as
//! UFs importadas) com `PRAGMA defer_foreign_keys = ON`, de modo que um código que continua
//! existindo não quebra as referências; um código em uso que some desfaz a importação inteira.
//! No fim, atualiza `tabelas_versoes`.

mod formatos;

pub use formatos::{SERVICOS, limpar_descricao_ncm};

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::db::agora;

/// Máximo de problemas devolvidos numa importação recusada.
pub const MAX_PROBLEMAS: usize = 50;

/// Tabela de referência.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tabela {
    /// `ufs`.
    Ufs,
    /// `municipios`.
    Municipios,
    /// `paises`.
    Paises,
    /// `cfops`.
    Cfops,
    /// `ncms` (JSON oficial do Siscomex).
    Ncms,
    /// `webservices`.
    Webservices,
    /// `ibpt` (CSV oficial, um arquivo por UF).
    Ibpt,
    /// `cclass_trib`.
    CclassTrib,
    /// `aliquotas_ibscbs`.
    AliquotasIbscbs,
    /// `servicos_nacionais`.
    ServicosNacionais,
}

impl Tabela {
    /// Todas, na ordem de importação (as referenciadas antes).
    pub const TODAS: [Tabela; 10] = [
        Tabela::Ufs,
        Tabela::Municipios,
        Tabela::Paises,
        Tabela::Cfops,
        Tabela::Ncms,
        Tabela::Webservices,
        Tabela::Ibpt,
        Tabela::CclassTrib,
        Tabela::AliquotasIbscbs,
        Tabela::ServicosNacionais,
    ];

    /// Nome da tabela no banco (e na rota `/v1/tabelas/{tabela}`).
    pub fn nome(self) -> &'static str {
        match self {
            Tabela::Ufs => "ufs",
            Tabela::Municipios => "municipios",
            Tabela::Paises => "paises",
            Tabela::Cfops => "cfops",
            Tabela::Ncms => "ncms",
            Tabela::Webservices => "webservices",
            Tabela::Ibpt => "ibpt",
            Tabela::CclassTrib => "cclass_trib",
            Tabela::AliquotasIbscbs => "aliquotas_ibscbs",
            Tabela::ServicosNacionais => "servicos_nacionais",
        }
    }

    /// Pelo nome.
    pub fn de_nome(nome: &str) -> Option<Self> {
        Self::TODAS.into_iter().find(|t| t.nome() == nome)
    }

    /// Colunas gravadas (a ordem dos valores de cada linha).
    fn colunas(self) -> &'static [&'static str] {
        match self {
            Tabela::Ufs => &[
                "codigo",
                "sigla",
                "nome",
                "fuso_horario",
                "autorizador_nfe",
                "autorizador_nfce",
                "svc",
            ],
            Tabela::Municipios => &["codigo", "uf_codigo", "nome", "nome_busca"],
            Tabela::Paises => &["codigo", "nome", "sigla_iso"],
            Tabela::Cfops => &["codigo", "descricao"],
            Tabela::Ncms => &[
                "codigo",
                "descricao",
                "descricao_completa",
                "descricao_busca",
                "vigencia_inicio",
                "vigencia_fim",
                "ato",
            ],
            Tabela::Webservices => &[
                "orgao",
                "modelo",
                "ambiente",
                "servico",
                "versao",
                "url",
                "operacao_soap",
            ],
            Tabela::Ibpt => &[
                "uf",
                "codigo",
                "ex",
                "tipo",
                "descricao",
                "nacional",
                "importado",
                "estadual",
                "municipal",
                "vigencia_inicio",
                "vigencia_fim",
                "versao",
                "fonte",
            ],
            Tabela::CclassTrib => &[
                "cst",
                "codigo",
                "descricao",
                "descricao_completa",
                "tipo_aliquota",
                "reducao_ibs",
                "reducao_cbs",
                "indicadores",
                "documentos",
                "vigencia_inicio",
                "vigencia_fim",
            ],
            Tabela::AliquotasIbscbs => &[
                "tributo",
                "ente_codigo",
                "aliquota",
                "vigencia_inicio",
                "vigencia_fim",
            ],
            Tabela::ServicosNacionais => &["codigo", "descricao", "item_lc116", "nbs"],
        }
    }
}

/// Arquivo recebido para importação.
#[derive(Debug, Clone)]
pub struct Arquivo {
    /// Nome (usado nas mensagens e, no IBPT, para descobrir a UF).
    pub nome: String,
    /// Conteúdo.
    pub conteudo: Vec<u8>,
}

/// Opções da importação.
#[derive(Debug, Clone, Default)]
pub struct Opcoes {
    /// Versão gravada em `tabelas_versoes`. Sem ela: a versão do próprio arquivo (IBPT, NCM) ou
    /// os 12 primeiros dígitos do SHA-256 do conteúdo.
    pub versao: Option<String>,
    /// Fonte gravada em `tabelas_versoes`.
    pub fonte: Option<String>,
    /// UF do IBPT quando o nome do arquivo não traz (`TabelaIBPTaxSP…csv`).
    pub uf: Option<String>,
}

/// Resultado de uma importação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Resumo {
    /// Tabela.
    pub tabela: &'static str,
    /// Versão gravada.
    pub versao: String,
    /// Fonte gravada.
    pub fonte: String,
    /// Linhas lidas dos arquivos.
    pub importados: usize,
    /// Linhas da tabela depois da importação.
    pub registros: i64,
}

/// Versão de uma tabela (`tabelas_versoes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct VersaoTabela {
    /// Tabela.
    pub tabela: String,
    /// Versão.
    pub versao: String,
    /// Fonte.
    pub fonte: Option<String>,
    /// Registros.
    pub registros: i64,
    /// Data da importação (UTC).
    pub importado_em: String,
}

/// Problema numa linha ou num arquivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problema {
    /// `arquivo:linha` ou só o arquivo.
    pub local: String,
    /// O que está errado.
    pub mensagem: String,
}

impl Problema {
    /// Novo problema.
    pub fn new(local: impl Into<String>, mensagem: impl Into<String>) -> Self {
        Self {
            local: local.into(),
            mensagem: mensagem.into(),
        }
    }
}

/// Importação recusada.
#[derive(Debug, thiserror::Error)]
pub enum ErroImportacao {
    /// Nome de tabela desconhecido.
    #[error("tabela desconhecida: {0}")]
    TabelaDesconhecida(String),
    /// Conteúdo inválido (até [`MAX_PROBLEMAS`] problemas).
    #[error("{} problema(s) no conteúdo", .0.len())]
    Conteudo(Vec<Problema>),
    /// Registro em uso por outra tabela sumiria (chave estrangeira).
    #[error("{0}")]
    EmUso(String),
    /// Erro do banco.
    #[error(transparent)]
    Banco(#[from] sqlx::Error),
}

/// Valor de uma coluna.
#[derive(Debug, Clone, PartialEq)]
enum Valor {
    Texto(String),
    Inteiro(i64),
    Nulo,
}

/// Que parte da tabela a importação substitui.
#[derive(Debug, Clone, PartialEq)]
enum Escopo {
    Tudo,
    /// Só as linhas destas UFs (IBPT).
    Ufs(Vec<String>),
}

/// Linhas lidas, prontas para gravar.
#[derive(Debug)]
struct Lote {
    linhas: Vec<Vec<Valor>>,
    escopo: Escopo,
    /// Versão encontrada no próprio arquivo.
    versao: Option<String>,
    /// Fonte encontrada no próprio arquivo.
    fonte: Option<String>,
}

/// Importa os arquivos para a tabela.
pub async fn importar(
    pool: &SqlitePool,
    tabela: Tabela,
    arquivos: &[Arquivo],
    opcoes: &Opcoes,
) -> Result<Resumo, ErroImportacao> {
    if arquivos.is_empty() {
        return Err(ErroImportacao::Conteudo(vec![Problema::new(
            "arquivo",
            "nenhum arquivo enviado",
        )]));
    }
    let lote = formatos::ler(tabela, arquivos, opcoes)?;
    let versao = opcoes
        .versao
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or(lote.versao.clone())
        .unwrap_or_else(|| resumo_sha256(arquivos));
    let fonte = opcoes
        .fonte
        .clone()
        .filter(|f| !f.trim().is_empty())
        .or(lote.fonte.clone())
        .unwrap_or_else(|| "importação manual".into());
    gravar(pool, tabela, lote, versao, fonte).await
}

/// Versões importadas (`tabelas_versoes`), por tabela.
pub async fn versoes(pool: &SqlitePool) -> Result<Vec<VersaoTabela>, sqlx::Error> {
    sqlx::query_as(
        "SELECT tabela, versao, fonte, registros, importado_em FROM tabelas_versoes ORDER BY tabela",
    )
    .fetch_all(pool)
    .await
}

fn resumo_sha256(arquivos: &[Arquivo]) -> String {
    let mut hash = Sha256::new();
    for a in arquivos {
        hash.update(&a.conteudo);
    }
    hash.finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn gravar(
    pool: &SqlitePool,
    tabela: Tabela,
    lote: Lote,
    versao: String,
    fonte: String,
) -> Result<Resumo, ErroImportacao> {
    let nome = tabela.nome();
    let colunas = tabela.colunas();
    let importados = lote.linhas.len();

    let mut tx = pool.begin().await?;
    sqlx::query("PRAGMA defer_foreign_keys = ON")
        .execute(&mut *tx)
        .await?;

    match &lote.escopo {
        Escopo::Tudo => {
            sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {nome}")))
                .execute(&mut *tx)
                .await?;
        }
        Escopo::Ufs(ufs) => {
            let mut apagar =
                QueryBuilder::<Sqlite>::new(format!("DELETE FROM {nome} WHERE uf IN ("));
            let mut lista = apagar.separated(", ");
            for uf in ufs {
                lista.push_bind(uf.clone());
            }
            apagar.push(")");
            apagar.build().execute(&mut *tx).await?;
        }
    }

    // Lotes dentro do limite de variáveis do SQLite (32.766).
    let por_comando = (30_000 / colunas.len()).max(1);
    for pedaco in lote.linhas.chunks(por_comando) {
        let mut inserir =
            QueryBuilder::<Sqlite>::new(format!("INSERT INTO {nome} ({}) ", colunas.join(", ")));
        inserir.push_values(pedaco, |mut b, linha| {
            for valor in linha {
                match valor {
                    Valor::Texto(t) => b.push_bind(t.clone()),
                    Valor::Inteiro(i) => b.push_bind(*i),
                    Valor::Nulo => b.push_bind(None::<i64>),
                };
            }
        });
        inserir.build().execute(&mut *tx).await?;
    }

    if tabela == Tabela::Ncms {
        alertar_ncms_invalidos(&mut tx).await?;
    }

    let registros: i64 =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {nome}")))
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "INSERT INTO tabelas_versoes (tabela, versao, fonte, registros, importado_em)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (tabela) DO UPDATE SET versao = excluded.versao, fonte = excluded.fonte,
             registros = excluded.registros, importado_em = excluded.importado_em",
    )
    .bind(nome)
    .bind(&versao)
    .bind(&fonte)
    .bind(registros)
    .bind(agora())
    .execute(&mut *tx)
    .await?;

    tx.commit().await.map_err(|e| {
        if e.to_string().contains("FOREIGN KEY") {
            ErroImportacao::EmUso(format!(
                "a importação removeria registros de {nome} que estão em uso (ex.: município de um emitente); nada foi alterado"
            ))
        } else {
            ErroImportacao::Banco(e)
        }
    })?;

    Ok(Resumo {
        tabela: nome,
        versao,
        fonte,
        importados,
        registros,
    })
}

/// Alerta `ncm_invalido` para cada produto ativo cujo NCM não existe ou não está vigente hoje
/// (plano §8), sem repetir alertas ainda abertos.
async fn alertar_ncms_invalidos(tx: &mut sqlx::Transaction<'_, Sqlite>) -> Result<(), sqlx::Error> {
    let hoje = chrono::Utc::now().format("%Y-%m-%d").to_string();
    sqlx::query(
        "INSERT INTO alertas (tipo, severidade, mensagem, dados, criado_em)
         SELECT 'ncm_invalido', 'aviso',
                'Produto ' || p.codigo || ' com NCM ' || p.ncm || ' inexistente ou fora de vigência',
                json_object('produto_id', p.id, 'ncm', p.ncm), ?1
           FROM produtos p
          WHERE p.arquivado_em IS NULL
            AND NOT EXISTS (SELECT 1 FROM ncms n
                             WHERE n.codigo = p.ncm AND n.vigencia_inicio <= ?2
                               AND (n.vigencia_fim IS NULL OR n.vigencia_fim >= ?2))
            AND NOT EXISTS (SELECT 1 FROM alertas a
                             WHERE a.tipo = 'ncm_invalido' AND a.resolvido_em IS NULL
                               AND json_extract(a.dados, '$.produto_id') = p.id)",
    )
    .bind(agora())
    .bind(hoje)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
