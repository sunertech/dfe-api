//! Clientes e endereços.

use dfe::comum::{Cnpj, Cpf, Documento, IdEstrangeiro, ie_valida};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, SqlitePool};

use super::cadastro::{Cadastro, Ciclo, Registro, colunas, inexistente, mesclar};
use super::municipios;
use super::validacao::Erros;
use crate::db::tipos::{IndicadorIe, TipoPessoa};
use crate::erro::ErroApi;
use crate::estado::Estado;
use crate::rotas::extrair::de_json;

/// Código BACEN do Brasil.
pub const BRASIL: i64 = 1058;

/// Cliente (destinatário das notas).
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Cliente {
    /// Tipo.
    pub tipo: TipoPessoa,
    /// CPF, CNPJ ou identificação do estrangeiro, sem máscara.
    #[serde(default)]
    pub documento: Option<String>,
    /// Nome ou razão social.
    pub nome: String,
    /// Nome fantasia.
    #[serde(default)]
    pub fantasia: Option<String>,
    /// Indicador da IE.
    #[serde(default = "nao_contribuinte")]
    pub indicador_ie: IndicadorIe,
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
}

fn nao_contribuinte() -> IndicadorIe {
    IndicadorIe::NaoContribuinte
}

/// Documento sem máscara, como o banco guarda.
pub fn normalizar_documento(texto: &str) -> String {
    match Documento::analisar(texto) {
        Ok(d) => d.como_str().to_string(),
        Err(_) => texto.trim().to_string(),
    }
}

impl Cliente {
    /// Documento da Lib.
    pub fn documento_fiscal(&self) -> Option<Documento> {
        let d = self.documento.as_deref()?;
        match self.tipo {
            TipoPessoa::Fisica => Cpf::novo(d).ok().map(Documento::Cpf),
            TipoPessoa::Juridica => Cnpj::novo(d).ok().map(Documento::Cnpj),
            TipoPessoa::Estrangeiro => IdEstrangeiro::novo(d).ok().map(Documento::Estrangeiro),
        }
    }
}

impl Cadastro for Cliente {
    const TABELA: &'static str = "clientes";
    const NOME: &'static str = "cliente";
    const BUSCA: &'static [&'static str] = &["nome", "fantasia", "documento", "email"];
    const ORDEM: &'static str = "nome";
    const CICLO: Ciclo = Ciclo::Arquiva;

    colunas!(
        tipo,
        documento,
        nome,
        fantasia,
        indicador_ie,
        ie,
        im,
        suframa,
        email,
        telefone,
    );

    async fn validar(&mut self, _: &Estado, _: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("nome", &mut self.nome, 60);
        e.opcional("fantasia", &mut self.fantasia, 60);
        e.opcional("im", &mut self.im, 15);
        e.opcional("email", &mut self.email, 60);
        e.digitos("suframa", &mut self.suframa, &[8, 9]);
        e.digitos("telefone", &mut self.telefone, &[8, 9, 10, 11, 12, 13, 14]);
        e.opcional("documento", &mut self.documento, 20);
        if let Some(d) = &self.documento {
            let limpo = match self.tipo {
                TipoPessoa::Fisica => Cpf::novo(d).map(|c| c.como_str().to_string()),
                TipoPessoa::Juridica => Cnpj::novo(d).map(|c| c.como_str().to_string()),
                TipoPessoa::Estrangeiro => IdEstrangeiro::novo(d).map(|c| c.como_str().to_string()),
            };
            if let Some(limpo) = e.conferir("documento", limpo) {
                self.documento = Some(limpo);
            }
        } else {
            e.exigir(
                self.tipo != TipoPessoa::Juridica,
                "documento",
                "obrigatório para pessoa jurídica",
            );
        }
        // O dígito da IE depende da UF, que está no endereço: quem confere é a emissão.
        e.digitos(
            "ie",
            &mut self.ie,
            &[2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
        );
        e.exigir(
            self.indicador_ie != IndicadorIe::Contribuinte || self.ie.is_some(),
            "ie",
            "obrigatória para contribuinte do ICMS",
        );
        e.concluir()
    }
}

/// Confere a IE do cliente na UF do endereço.
pub fn conferir_ie(cliente: &Cliente, uf: dfe::comum::Uf) -> Result<(), String> {
    match (&cliente.indicador_ie, &cliente.ie) {
        (IndicadorIe::Contribuinte, Some(ie)) => ie_valida(ie, uf).map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}

/// Cliente não arquivado pelo documento.
pub async fn por_documento(
    pool: &SqlitePool,
    documento: &str,
) -> Result<Option<Registro<Cliente>>, ErroApi> {
    Ok(
        sqlx::query_as("SELECT * FROM clientes WHERE documento = ? AND arquivado_em IS NULL")
            .bind(normalizar_documento(documento))
            .fetch_optional(pool)
            .await?,
    )
}

// ───────────────────────────── endereços ─────────────────────────────

/// Endereço de um cliente.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Endereco {
    /// Principal (um por cliente).
    #[serde(default)]
    pub principal: bool,
    /// CEP.
    #[serde(default)]
    pub cep: Option<String>,
    /// Logradouro.
    pub logradouro: String,
    /// Número.
    pub numero: String,
    /// Complemento.
    #[serde(default)]
    pub complemento: Option<String>,
    /// Bairro.
    pub bairro: String,
    /// Nome do município (só no pedido).
    #[serde(default, skip_serializing)]
    #[sqlx(skip)]
    pub municipio: Option<String>,
    /// UF (só no pedido; sem ela, vale a do CEP).
    #[serde(default, skip_serializing)]
    #[sqlx(skip)]
    pub uf: Option<String>,
    /// Código IBGE do município, achado pelo nome.
    #[serde(skip)]
    pub municipio_codigo: i64,
    /// Código BACEN do país.
    #[serde(default = "brasil")]
    pub pais_codigo: i64,
}

fn brasil() -> i64 {
    BRASIL
}

/// Endereço gravado.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct EnderecoGravado {
    /// Id.
    pub id: i64,
    /// Dados.
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub dados: Endereco,
    /// Município.
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub municipio: MunicipioGravado,
}

/// Município de um endereço gravado.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct MunicipioGravado {
    /// Nome.
    pub municipio: String,
    /// UF.
    pub uf: String,
    /// Código IBGE.
    pub municipio_codigo: i64,
}

/// Endereço com o nome do município.
const SELECT_ENDERECO: &str = "SELECT e.*, m.nome AS municipio, u.sigla AS uf FROM enderecos e
     JOIN municipios m ON m.codigo = e.municipio_codigo
     JOIN ufs u ON u.codigo = m.uf_codigo";

impl Endereco {
    /// Normaliza e confere.
    pub async fn validar(&mut self, estado: &Estado) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.texto("logradouro", &mut self.logradouro, 60);
        e.texto("numero", &mut self.numero, 60);
        e.opcional("complemento", &mut self.complemento, 60);
        e.texto("bairro", &mut self.bairro, 60);
        e.digitos("cep", &mut self.cep, &[8]);
        let informado = municipios::Informado {
            nome: self.municipio.as_deref(),
            uf: self.uf.as_deref(),
            cep: self.cep.as_deref(),
            gravado: self.municipio_codigo,
        };
        if let Some(m) = municipios::conferir(estado, &mut e, informado).await? {
            self.municipio_codigo = municipios::codigo(&m)?;
        }
        e.existe(
            &estado.pool,
            "pais_codigo",
            "paises",
            "codigo",
            self.pais_codigo,
        )
        .await?;
        e.concluir()
    }
}

/// Endereços do cliente, o principal primeiro.
pub async fn enderecos(
    pool: &SqlitePool,
    cliente_id: i64,
) -> Result<Vec<EnderecoGravado>, ErroApi> {
    Ok(sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT_ENDERECO} WHERE e.cliente_id = ? ORDER BY e.principal DESC, e.id"
    )))
    .bind(cliente_id)
    .fetch_all(pool)
    .await?)
}

async fn endereco(pool: &SqlitePool, cliente_id: i64, id: i64) -> Result<EnderecoGravado, ErroApi> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT_ENDERECO} WHERE e.id = ? AND e.cliente_id = ?"
    )))
    .bind(id)
    .bind(cliente_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| inexistente("endereço", id))
}

/// Grava (cria com `id` = `None`). O primeiro endereço do cliente é sempre o principal.
async fn gravar_endereco(
    estado: &Estado,
    cliente_id: i64,
    id: Option<i64>,
    mut dados: Endereco,
) -> Result<EnderecoGravado, ErroApi> {
    dados.validar(estado).await?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let outro_principal: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM enderecos WHERE cliente_id = ? AND principal = 1 AND id IS NOT ?",
    )
    .bind(cliente_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if outro_principal.is_none() {
        dados.principal = true;
    } else if dados.principal {
        sqlx::query("UPDATE enderecos SET principal = 0 WHERE cliente_id = ?")
            .bind(cliente_id)
            .execute(&mut *tx)
            .await?;
    }
    let sql = match id {
        None => {
            "INSERT INTO enderecos (principal, cep, logradouro, numero, complemento, bairro,
                 municipio_codigo, pais_codigo, cliente_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id"
        }
        Some(_) => {
            "UPDATE enderecos SET principal = ?, cep = ?, logradouro = ?, numero = ?,
                 complemento = ?, bairro = ?, municipio_codigo = ?, pais_codigo = ?
             WHERE cliente_id = ? AND id = ? RETURNING id"
        }
    };
    let mut q = sqlx::query_scalar(sql)
        .bind(dados.principal)
        .bind(&dados.cep)
        .bind(&dados.logradouro)
        .bind(&dados.numero)
        .bind(&dados.complemento)
        .bind(&dados.bairro)
        .bind(dados.municipio_codigo)
        .bind(dados.pais_codigo)
        .bind(cliente_id);
    if let Some(id) = id {
        q = q.bind(id);
    }
    let id: i64 = q.fetch_one(&mut *tx).await?;
    tx.commit().await?;
    endereco(&estado.pool, cliente_id, id).await
}

/// Cria um endereço.
pub async fn criar_endereco(
    estado: &Estado,
    cliente_id: i64,
    dados: Endereco,
) -> Result<EnderecoGravado, ErroApi> {
    gravar_endereco(estado, cliente_id, None, dados).await
}

/// Altera um endereço (*merge patch*).
pub async fn alterar_endereco(
    estado: &Estado,
    cliente_id: i64,
    id: i64,
    alteracoes: serde_json::Value,
) -> Result<EnderecoGravado, ErroApi> {
    let atual = endereco(&estado.pool, cliente_id, id).await?;
    let mut json = serde_json::to_value(&atual.dados)?;
    mesclar(&mut json, alteracoes);
    if let Some(objeto) = json.as_object_mut() {
        objeto.remove("id");
        // O cliente pode devolver o registro inteiro: quem vale é o nome.
        if objeto.contains_key("municipio") {
            objeto.remove("municipio_codigo");
        }
    }
    let mut dados: Endereco = de_json(json)?;
    dados.municipio_codigo = atual.dados.municipio_codigo;
    gravar_endereco(estado, cliente_id, Some(id), dados).await
}

/// Remove um endereço; se era o principal, o mais antigo que sobrar assume.
pub async fn remover_endereco(pool: &SqlitePool, cliente_id: i64, id: i64) -> Result<(), ErroApi> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let apagados = sqlx::query("DELETE FROM enderecos WHERE id = ? AND cliente_id = ?")
        .bind(id)
        .bind(cliente_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if apagados == 0 {
        return Err(inexistente("endereço", id));
    }
    sqlx::query(
        "UPDATE enderecos SET principal = 1
         WHERE id = (SELECT MIN(id) FROM enderecos WHERE cliente_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM enderecos WHERE cliente_id = ?1 AND principal = 1)",
    )
    .bind(cliente_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
