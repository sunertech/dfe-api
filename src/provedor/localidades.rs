//! UFs, municípios e países (IBGE e BACEN).

use async_trait::async_trait;
use dfe::comum::{CodigoIbge, Municipio, Pais, Uf};
use dfe::provedor::{ErroProvedor, Localidades, UfInfo};
use sqlx::AssertSqlSafe;

use super::cache::{Chave, Valor};
use super::{ProvedorSqlite, indisponivel, orgao_do_texto, trocado};
use crate::texto::normalizar_nome;

/// Colunas lidas de um município (com a sigla da UF).
type LinhaMunicipio = (u32, String, String);

fn montar_municipio((codigo, nome, sigla): LinhaMunicipio) -> Result<Municipio, ErroProvedor> {
    let invalido = |e: &dyn std::fmt::Display| ErroProvedor::Outro(format!("{nome}: {e}"));
    Ok(Municipio {
        codigo: Some(CodigoIbge::new(codigo).map_err(|e| invalido(&e))?),
        uf: sigla.parse().map_err(|e| invalido(&e))?,
        nome: nome.clone(),
    })
}

/// `nome_busca` sem espaço, hífen e apóstrofo, como [`normalizar_nome`] deixa o nome pedido.
const NOME_COMPARADO: &str = "replace(replace(replace(m.nome_busca, ' ', ''), '-', ''), '''', '')";

impl ProvedorSqlite {
    /// Municípios com o nome, em qualquer UF.
    pub async fn municipios_com_nome(&self, nome: &str) -> Result<Vec<Municipio>, ErroProvedor> {
        let linhas: Vec<LinhaMunicipio> = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT m.codigo, m.nome, u.sigla FROM municipios m
             JOIN ufs u ON u.codigo = m.uf_codigo
             WHERE {NOME_COMPARADO} = ? ORDER BY u.sigla"
        )))
        .bind(normalizar_nome(nome))
        .fetch_all(&self.pool)
        .await
        .map_err(indisponivel)?;
        linhas.into_iter().map(montar_municipio).collect()
    }
}

#[async_trait]
impl Localidades for ProvedorSqlite {
    async fn uf(&self, uf: Uf) -> Result<UfInfo, ErroProvedor> {
        let valor = self
            .cache
            .obter(Chave::Uf(uf), async {
                let linha: Option<(u8, String, String, String)> = sqlx::query_as(
                    "SELECT codigo, autorizador_nfe, autorizador_nfce, svc FROM ufs WHERE sigla = ?",
                )
                .bind(uf.sigla())
                .fetch_optional(&self.pool)
                .await
                .map_err(indisponivel)?;
                let Some((codigo, nfe, nfce, svc)) = linha else {
                    return Ok(Valor::Uf(None));
                };
                let orgao = |t: &str| {
                    orgao_do_texto(t).ok_or_else(|| {
                        ErroProvedor::Outro(format!("órgão desconhecido na UF {uf}: {t}"))
                    })
                };
                Ok(Valor::Uf(Some(UfInfo {
                    uf,
                    codigo,
                    autorizador_nfe: orgao(&nfe)?,
                    autorizador_nfce: orgao(&nfce)?,
                    svc: orgao(&svc)?,
                })))
            })
            .await?;
        match valor.as_ref() {
            Valor::Uf(Some(info)) => Ok(info.clone()),
            Valor::Uf(None) => Err(ErroProvedor::NaoEncontrado(format!("UF {uf}"))),
            _ => Err(trocado("ufs")),
        }
    }

    async fn municipio(&self, codigo: CodigoIbge) -> Result<Municipio, ErroProvedor> {
        let valor = self
            .cache
            .obter(Chave::Municipio(codigo.valor()), async {
                let linha: Option<LinhaMunicipio> = sqlx::query_as(
                    "SELECT m.codigo, m.nome, u.sigla FROM municipios m
                     JOIN ufs u ON u.codigo = m.uf_codigo WHERE m.codigo = ?",
                )
                .bind(codigo.valor())
                .fetch_optional(&self.pool)
                .await
                .map_err(indisponivel)?;
                Ok(Valor::Municipio(linha.map(montar_municipio).transpose()?))
            })
            .await?;
        match valor.as_ref() {
            Valor::Municipio(Some(m)) => Ok(m.clone()),
            Valor::Municipio(None) => Err(ErroProvedor::NaoEncontrado(format!(
                "município de código {codigo}"
            ))),
            _ => Err(trocado("municipios")),
        }
    }

    async fn buscar_municipio(&self, nome: &str, uf: Uf) -> Result<Municipio, ErroProvedor> {
        let busca = normalizar_nome(nome);
        let valor = self
            .cache
            .obter(Chave::BuscaMunicipio(uf, busca.clone()), async {
                let linha: Option<LinhaMunicipio> = sqlx::query_as(AssertSqlSafe(format!(
                    "SELECT m.codigo, m.nome, u.sigla FROM municipios m
                     JOIN ufs u ON u.codigo = m.uf_codigo
                     WHERE u.sigla = ? AND {NOME_COMPARADO} = ?"
                )))
                .bind(uf.sigla())
                .bind(&busca)
                .fetch_optional(&self.pool)
                .await
                .map_err(indisponivel)?;
                Ok(Valor::Municipio(linha.map(montar_municipio).transpose()?))
            })
            .await?;
        match valor.as_ref() {
            Valor::Municipio(Some(m)) => Ok(m.clone()),
            Valor::Municipio(None) => Err(ErroProvedor::NaoEncontrado(format!(
                "município {nome}/{uf}"
            ))),
            _ => Err(trocado("municipios")),
        }
    }

    async fn pais(&self, codigo_bacen: u16) -> Result<Pais, ErroProvedor> {
        let valor = self
            .cache
            .obter(Chave::Pais(codigo_bacen), async {
                let nome: Option<String> =
                    sqlx::query_scalar("SELECT nome FROM paises WHERE codigo = ?")
                        .bind(codigo_bacen)
                        .fetch_optional(&self.pool)
                        .await
                        .map_err(indisponivel)?;
                Ok(Valor::Pais(nome.map(|nome| Pais { codigo_bacen, nome })))
            })
            .await?;
        match valor.as_ref() {
            Valor::Pais(Some(p)) => Ok(p.clone()),
            Valor::Pais(None) => Err(ErroProvedor::NaoEncontrado(format!(
                "país de código {codigo_bacen}"
            ))),
            _ => Err(trocado("paises")),
        }
    }
}
