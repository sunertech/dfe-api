//! CRUD genérico dos cadastros.
//!
//! Um tipo que implementa [`Cadastro`] descreve os campos que o cliente envia. O `PATCH` é um
//! *merge patch* (RFC 7396): o JSON do registro recebe as alterações e passa pela mesma
//! validação da criação; `null` limpa o campo.

use std::future::Future;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use sqlx::query_builder::Separated;
use sqlx::sqlite::SqliteRow;
use sqlx::{AssertSqlSafe, FromRow, QueryBuilder, Row, Sqlite, SqlitePool};

use crate::erro::ErroApi;
use crate::estado::Estado;
use crate::rotas::extrair::{Lista, Paginacao, de_json};
use crate::tempo::Instante;

/// Valores de uma linha, na ordem de [`Cadastro::COLUNAS`].
pub type Valores<'a> = Separated<'a, Sqlite, &'static str>;

/// O que acontece com um registro em uso quando ele é removido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ciclo {
    /// Recebe `arquivado_em`.
    Arquiva,
    /// Recebe `ativo = 0`.
    Desativa,
    /// Não pode ser removido (`409`).
    Mantem,
}

/// Cadastro com CRUD padrão.
pub trait Cadastro:
    Serialize + DeserializeOwned + for<'r> FromRow<'r, SqliteRow> + Send + Sync + Unpin + 'static
{
    /// Tabela.
    const TABELA: &'static str;
    /// Nome nas mensagens (`cliente`).
    const NOME: &'static str;
    /// Colunas gravadas.
    const COLUNAS: &'static [&'static str];
    /// Colunas do `?busca=`.
    const BUSCA: &'static [&'static str];
    /// Ordem da lista.
    const ORDEM: &'static str;
    /// Remoção de um registro em uso.
    const CICLO: Ciclo;
    /// A tabela tem `criado_em` e `atualizado_em`?
    const DATAS: bool = matches!(Self::CICLO, Ciclo::Arquiva);

    /// Grava os valores, na ordem de [`Self::COLUNAS`] (gerado por [`colunas!`]).
    fn ligar(&self, valores: &mut Valores<'_>);

    /// Normaliza e valida antes de gravar; `id` é `None` na criação.
    fn validar(
        &mut self,
        estado: &Estado,
        id: Option<i64>,
    ) -> impl Future<Output = Result<(), ErroApi>> + Send;

    /// Depois de gravar, alterar ou remover.
    fn depois_de_gravar(_estado: &Estado, _id: i64) {}
}

/// Declara as colunas de um [`Cadastro`] com os mesmos nomes dos campos.
macro_rules! colunas {
    ($($campo:ident),+ $(,)?) => {
        const COLUNAS: &'static [&'static str] = &[$(stringify!($campo)),+];

        fn ligar(&self, valores: &mut $crate::db::repositorio::cadastro::Valores<'_>) {
            $(valores.push_bind(&self.$campo);)+
        }
    };
}
pub(crate) use colunas;

/// Registro gravado.
#[derive(Debug, Clone, Serialize)]
pub struct Registro<C> {
    /// Id.
    pub id: i64,
    /// Campos do cadastro.
    #[serde(flatten)]
    pub dados: C,
    /// Datas.
    #[serde(flatten)]
    pub carimbos: Carimbos,
}

/// Datas de controle (só as que a tabela tem).
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Carimbos {
    /// Criação.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub criado_em: Option<Instante>,
    /// Última alteração.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub atualizado_em: Option<Instante>,
    /// Arquivamento.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arquivado_em: Option<Instante>,
}

/// Campos só de leitura: ignorados quando o cliente devolve o registro inteiro.
const SO_LEITURA: [&str; 4] = ["id", "criado_em", "atualizado_em", "arquivado_em"];

impl<'r, C: FromRow<'r, SqliteRow>> FromRow<'r, SqliteRow> for Registro<C> {
    fn from_row(linha: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        let data = |coluna: &str| match linha.try_get::<Option<Instante>, _>(coluna) {
            Err(sqlx::Error::ColumnNotFound(_)) => Ok(None),
            outro => outro,
        };
        Ok(Self {
            id: linha.try_get("id")?,
            dados: C::from_row(linha)?,
            carimbos: Carimbos {
                criado_em: data("criado_em")?,
                atualizado_em: data("atualizado_em")?,
                arquivado_em: data("arquivado_em")?,
            },
        })
    }
}

/// Resultado da remoção.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "situacao")]
pub enum Remocao {
    /// Apagado.
    Removido,
    /// Em uso: arquivado.
    Arquivado,
    /// Em uso: desativado.
    Desativado,
}

/// Erro `404` de um registro.
pub fn inexistente(nome: &str, id: i64) -> ErroApi {
    ErroApi::NaoEncontrado(format!("{nome} {id} não existe"))
}

/// Registro pelo id.
pub async fn buscar<C: Cadastro>(pool: &SqlitePool, id: i64) -> Result<Registro<C>, ErroApi> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT * FROM {} WHERE id = ?",
        C::TABELA
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| inexistente(C::NOME, id))
}

/// Registro pelo id, quando existe.
pub async fn procurar<C: Cadastro>(
    pool: &SqlitePool,
    id: i64,
) -> Result<Option<Registro<C>>, ErroApi> {
    match buscar(pool, id).await {
        Ok(r) => Ok(Some(r)),
        Err(ErroApi::NaoEncontrado(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Filtro da lista.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Filtro {
    /// Texto procurado nas colunas de busca, sem acento e sem caixa.
    pub busca: Option<String>,
    /// Inclui os arquivados ou inativos.
    #[serde(default)]
    pub arquivados: bool,
}

/// Lista paginada.
pub async fn listar<C: Cadastro>(
    pool: &SqlitePool,
    pagina: Paginacao,
    filtro: &Filtro,
) -> Result<Lista<Registro<C>>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM ").push(C::TABELA).push(" WHERE 1 = 1");
        if !filtro.arquivados {
            match C::CICLO {
                Ciclo::Arquiva => q.push(" AND arquivado_em IS NULL"),
                Ciclo::Desativa => q.push(" AND ativo = 1"),
                Ciclo::Mantem => q,
            };
        }
        if let Some(busca) = &filtro.busca {
            condicao_busca(q, C::BUSCA, busca);
        }
    };
    paginar(pool, pagina, "*", &format!("{}, id", C::ORDEM), montar).await
}

/// Página de uma consulta: `montar` escreve do `FROM` em diante (sem `ORDER BY`).
pub async fn paginar<T>(
    pool: &SqlitePool,
    pagina: Paginacao,
    colunas: &str,
    ordem: &str,
    montar: impl Fn(&mut QueryBuilder<Sqlite>),
) -> Result<Lista<T>, ErroApi>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::sqlite::SqliteRow> + Send + Unpin,
{
    let mut q = QueryBuilder::new("SELECT COUNT(*)");
    montar(&mut q);
    let total: i64 = q.build_query_scalar().fetch_one(pool).await?;
    let mut q = QueryBuilder::new(format!("SELECT {colunas}"));
    montar(&mut q);
    q.push(format!(" ORDER BY {ordem} LIMIT "))
        .push_bind(i64::from(pagina.por_pagina))
        .push(" OFFSET ")
        .push_bind(pagina.deslocamento());
    let dados = q.build_query_as().fetch_all(pool).await?;
    Ok(pagina.lista(dados, total))
}

/// Cada palavra da busca precisa aparecer em alguma das colunas.
pub fn condicao_busca(q: &mut QueryBuilder<Sqlite>, colunas: &[&'static str], busca: &str) {
    let busca = crate::texto::normalizar_busca(busca);
    for palavra in busca.split(' ').filter(|p| !p.is_empty()) {
        let trecho = format!("%{}%", crate::rotas::referencia::escapar_like(palavra));
        q.push(" AND (");
        for (i, coluna) in colunas.iter().enumerate() {
            if i > 0 {
                q.push(" OR ");
            }
            q.push(sem_acento(coluna))
                .push(" LIKE ")
                .push_bind(trecho.clone())
                .push(" ESCAPE '\\'");
        }
        q.push(")");
    }
}

/// Expressão SQL com a coluna sem acento (o `LIKE` do SQLite só ignora a caixa do ASCII).
fn sem_acento(coluna: &str) -> String {
    const TROCAS: [(&str, &str); 13] = [
        ("áÁ", "a"),
        ("àÀ", "a"),
        ("âÂ", "a"),
        ("ãÃ", "a"),
        ("éÉ", "e"),
        ("êÊ", "e"),
        ("íÍ", "i"),
        ("óÓ", "o"),
        ("ôÔ", "o"),
        ("õÕ", "o"),
        ("úÚ", "u"),
        ("üÜ", "u"),
        ("çÇ", "c"),
    ];
    let mut expressao = coluna.to_string();
    for (letras, base) in TROCAS {
        for letra in letras.chars() {
            expressao = format!("replace({expressao},'{letra}','{base}')");
        }
    }
    expressao
}

/// Cria a partir do JSON do pedido.
pub async fn criar<C: Cadastro>(estado: &Estado, json: Value) -> Result<Registro<C>, ErroApi> {
    let mut dados: C = de_json(limpar(json)?)?;
    dados.validar(estado, None).await?;
    let mut q = QueryBuilder::new(format!("INSERT INTO {} (", C::TABELA));
    q.push(C::COLUNAS.join(", "));
    if C::DATAS {
        q.push(", criado_em, atualizado_em");
    }
    q.push(") VALUES (");
    let mut valores = q.separated(", ");
    dados.ligar(&mut valores);
    if C::DATAS {
        let agora = Instante::agora();
        valores.push_bind(agora).push_bind(agora);
    }
    q.push(") RETURNING id");
    let id: i64 = q.build_query_scalar().fetch_one(&estado.pool).await?;
    C::depois_de_gravar(estado, id);
    buscar(&estado.pool, id).await
}

/// Altera com um *merge patch*.
pub async fn alterar<C: Cadastro>(
    estado: &Estado,
    id: i64,
    alteracoes: Value,
) -> Result<Registro<C>, ErroApi> {
    let atual: Registro<C> = buscar(&estado.pool, id).await?;
    let mut json = serde_json::to_value(&atual.dados)?;
    mesclar(&mut json, limpar(alteracoes)?);
    let mut dados: C = de_json(json)?;
    dados.validar(estado, Some(id)).await?;
    let mut q = QueryBuilder::new(format!("UPDATE {} SET (", C::TABELA));
    q.push(C::COLUNAS.join(", "));
    if C::DATAS {
        q.push(", atualizado_em");
    }
    if C::CICLO == Ciclo::Arquiva {
        // Alterar um arquivado o traz de volta.
        q.push(", arquivado_em");
    }
    q.push(") = (");
    let mut valores = q.separated(", ");
    dados.ligar(&mut valores);
    if C::DATAS {
        valores.push_bind(Instante::agora());
    }
    if C::CICLO == Ciclo::Arquiva {
        valores.push("NULL");
    }
    q.push(") WHERE id = ").push_bind(id);
    q.build().execute(&estado.pool).await?;
    C::depois_de_gravar(estado, id);
    buscar(&estado.pool, id).await
}

/// Remove; um registro em uso é arquivado, desativado ou recusado, conforme o [`Ciclo`].
pub async fn remover<C: Cadastro>(estado: &Estado, id: i64) -> Result<Remocao, ErroApi> {
    let apagado = sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM {} WHERE id = ?",
        C::TABELA
    )))
    .bind(id)
    .execute(&estado.pool)
    .await;
    let remocao = match apagado {
        Ok(r) if r.rows_affected() == 0 => return Err(inexistente(C::NOME, id)),
        Ok(_) => Remocao::Removido,
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => match C::CICLO {
            Ciclo::Arquiva => {
                sqlx::query(AssertSqlSafe(format!(
                    "UPDATE {} SET arquivado_em = ? WHERE id = ?",
                    C::TABELA
                )))
                .bind(Instante::agora())
                .bind(id)
                .execute(&estado.pool)
                .await?;
                Remocao::Arquivado
            }
            Ciclo::Desativa => {
                sqlx::query(AssertSqlSafe(format!(
                    "UPDATE {} SET ativo = 0 WHERE id = ?",
                    C::TABELA
                )))
                .bind(id)
                .execute(&estado.pool)
                .await?;
                Remocao::Desativado
            }
            Ciclo::Mantem => {
                return Err(ErroApi::Conflito(format!(
                    "{} {id} está em uso e não pode ser removido",
                    C::NOME
                )));
            }
        },
        Err(e) => return Err(e.into()),
    };
    C::depois_de_gravar(estado, id);
    Ok(remocao)
}

/// O pedido precisa ser um objeto; os campos só de leitura são ignorados.
fn limpar(json: Value) -> Result<Value, ErroApi> {
    let Value::Object(mut objeto) = json else {
        return Err(ErroApi::campo("corpo", "envie um objeto JSON"));
    };
    for campo in SO_LEITURA {
        objeto.remove(campo);
    }
    Ok(Value::Object(objeto))
}

/// *Merge patch* (RFC 7396).
pub fn mesclar(alvo: &mut Value, alteracoes: Value) {
    let Value::Object(alteracoes) = alteracoes else {
        *alvo = alteracoes;
        return;
    };
    if !alvo.is_object() {
        *alvo = Value::Object(Map::new());
    }
    let objeto = alvo.as_object_mut().expect("acabou de virar objeto");
    for (campo, valor) in alteracoes {
        if valor.is_null() {
            objeto.remove(&campo);
        } else {
            mesclar(objeto.entry(campo).or_insert(Value::Null), valor);
        }
    }
}
