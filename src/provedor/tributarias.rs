//! IBPT, cClassTrib e alíquotas do IBS/CBS.

use async_trait::async_trait;
use chrono::NaiveDate;
use dfe::comum::{ClassTrib, CodigoIbge, CstIbsCbs, Modelo, Ncm, Percentual, Uf};
use dfe::provedor::{AliquotasIbsCbs, ClassificacaoTributaria, ErroProvedor, TabelasTributarias};
use dfe::tributo::AliquotasAproximadas;

use super::cache::{Aliquota, Chave, Classe, Ibpt, Tributo, Valor};
use super::{ProvedorSqlite, indisponivel, trocado, vigencia};
use crate::db::escala::Escala4;

/// Percentual sem zeros à direita (`9000` → `0.9`).
fn percentual(valor: Escala4) -> Percentual {
    Percentual::new(valor.para_decimal().normalize())
}

#[derive(sqlx::FromRow)]
struct LinhaIbpt {
    nacional: Escala4,
    importado: Escala4,
    estadual: Escala4,
    municipal: Escala4,
    vigencia_inicio: String,
    vigencia_fim: String,
    versao: String,
    fonte: String,
}

#[derive(sqlx::FromRow)]
struct LinhaClasse {
    cst: String,
    descricao: String,
    reducao_ibs: Escala4,
    reducao_cbs: Escala4,
    indicadores: String,
    documentos: String,
    vigencia_inicio: String,
    vigencia_fim: Option<String>,
}

#[async_trait]
impl TabelasTributarias for ProvedorSqlite {
    async fn tributos_aproximados(
        &self,
        ncm: &Ncm,
        ex: Option<&str>,
        uf: Uf,
        data: NaiveDate,
    ) -> Result<Option<AliquotasAproximadas>, ErroProvedor> {
        let codigo = ncm.como_str();
        let ex = ex.unwrap_or_default().trim();
        let chave = Chave::Ibpt(uf, codigo.to_string(), ex.to_string());
        let valor = self
            .cache
            .obter(chave, async {
                // Exceção da TIPI sem linha própria usa a do NCM.
                let linhas: Vec<LinhaIbpt> = sqlx::query_as(
                    "SELECT nacional, importado, estadual, municipal, vigencia_inicio,
                            vigencia_fim, versao, fonte
                     FROM ibpt WHERE uf = ? AND codigo = ? AND tipo = 0 AND ex IN (?, '')
                     ORDER BY ex DESC",
                )
                .bind(uf.sigla())
                .bind(codigo)
                .bind(ex)
                .fetch_all(&self.pool)
                .await
                .map_err(indisponivel)?;
                linhas
                    .into_iter()
                    .map(montar_ibpt)
                    .collect::<Result<_, _>>()
                    .map(Valor::Ibpt)
            })
            .await?;
        match valor.as_ref() {
            Valor::Ibpt(linhas) => Ok(linhas
                .iter()
                .find(|l| l.vigencia.contem(data))
                .map(|l| l.aliquotas.clone())),
            _ => Err(trocado("ibpt")),
        }
    }

    async fn classificacao(
        &self,
        cst: &CstIbsCbs,
        classificacao: &ClassTrib,
        data: NaiveDate,
    ) -> Result<ClassificacaoTributaria, ErroProvedor> {
        let codigo = classificacao.como_str();
        let valor = self
            .cache
            .obter(Chave::ClassTrib(codigo.to_string()), async {
                let linhas: Vec<LinhaClasse> = sqlx::query_as(
                    "SELECT cst, descricao, reducao_ibs, reducao_cbs, indicadores, documentos,
                            vigencia_inicio, vigencia_fim
                     FROM cclass_trib WHERE codigo = ? ORDER BY vigencia_inicio DESC",
                )
                .bind(codigo)
                .fetch_all(&self.pool)
                .await
                .map_err(indisponivel)?;
                linhas
                    .into_iter()
                    .map(montar_classe)
                    .collect::<Result<_, _>>()
                    .map(Valor::Classes)
            })
            .await?;
        let Valor::Classes(classes) = valor.as_ref() else {
            return Err(trocado("cclass_trib"));
        };
        let classe = classes
            .iter()
            .find(|c| c.vigencia.contem(data))
            .ok_or_else(|| {
                let situacao = if classes.is_empty() {
                    "não existe na tabela"
                } else {
                    "fora de vigência na data"
                };
                ErroProvedor::NaoEncontrado(format!(
                    "cClassTrib {codigo} (CST {}) {situacao}",
                    cst.como_str()
                ))
            })?;
        Ok(ClassificacaoTributaria {
            // O CST da tabela: a Lib aponta a divergência com o da nota.
            cst: CstIbsCbs::novo(&classe.cst).map_err(|e| ErroProvedor::Outro(e.to_string()))?,
            codigo: classificacao.clone(),
            descricao: classe.descricao.clone(),
            reducao_ibs: classe.reducao_ibs,
            reducao_cbs: classe.reducao_cbs,
            exige: classe.exige,
            modelos: classe.modelos.clone(),
        })
    }

    async fn aliquotas_ibs_cbs(
        &self,
        municipio: CodigoIbge,
        data: NaiveDate,
    ) -> Result<AliquotasIbsCbs, ErroProvedor> {
        let codigo = municipio.valor();
        let uf = u32::from(municipio.codigo_uf());
        let valor = self
            .cache
            .obter(Chave::Aliquotas(codigo), async {
                let linhas: Vec<LinhaAliquota> = sqlx::query_as(
                    "SELECT tributo, ente_codigo, aliquota, vigencia_inicio, vigencia_fim
                     FROM aliquotas_ibscbs
                     WHERE ente_codigo IS NULL OR ente_codigo IN (?, ?)
                     ORDER BY vigencia_inicio DESC",
                )
                .bind(codigo)
                .bind(uf)
                .fetch_all(&self.pool)
                .await
                .map_err(indisponivel)?;
                linhas
                    .into_iter()
                    .map(montar_aliquota)
                    .collect::<Result<_, _>>()
                    .map(Valor::Aliquotas)
            })
            .await?;
        let Valor::Aliquotas(linhas) = valor.as_ref() else {
            return Err(trocado("aliquotas_ibscbs"));
        };
        // Município > UF > todos, entre as vigentes na data.
        let vigente = |tributo: Tributo, nome: &str| {
            [Some(codigo), Some(uf), None]
                .into_iter()
                .find_map(|ente| {
                    linhas
                        .iter()
                        .find(|l| l.tributo == tributo && l.ente == ente && l.vigencia.contem(data))
                })
                .map(|l| percentual(l.aliquota))
                .ok_or_else(|| {
                    ErroProvedor::NaoEncontrado(format!(
                        "alíquota {nome} do município {codigo} em {data}"
                    ))
                })
        };
        Ok(AliquotasIbsCbs {
            cbs: vigente(Tributo::Cbs, "da CBS")?,
            ibs_uf: vigente(Tributo::IbsUf, "do IBS da UF")?,
            ibs_municipio: vigente(Tributo::IbsMunicipio, "do IBS do município")?,
        })
    }
}

/// Colunas lidas de `aliquotas_ibscbs`.
type LinhaAliquota = (String, Option<u32>, Escala4, String, Option<String>);

fn montar_aliquota(
    (tributo, ente, aliquota, inicio, fim): LinhaAliquota,
) -> Result<Aliquota, ErroProvedor> {
    Ok(Aliquota {
        vigencia: vigencia(&inicio, fim.as_deref())?,
        tributo: match tributo.as_str() {
            "cbs" => Tributo::Cbs,
            "ibs_uf" => Tributo::IbsUf,
            _ => Tributo::IbsMunicipio,
        },
        ente,
        aliquota,
    })
}

fn montar_ibpt(l: LinhaIbpt) -> Result<Ibpt, ErroProvedor> {
    Ok(Ibpt {
        vigencia: vigencia(&l.vigencia_inicio, Some(&l.vigencia_fim))?,
        aliquotas: AliquotasAproximadas {
            nacional: percentual(l.nacional),
            importado: percentual(l.importado),
            estadual: percentual(l.estadual),
            municipal: percentual(l.municipal),
            fonte: Some(l.fonte),
            versao: Some(l.versao),
        },
    })
}

fn montar_classe(l: LinhaClasse) -> Result<Classe, ErroProvedor> {
    let json = |e: serde_json::Error| ErroProvedor::Outro(format!("cclass_trib: {e}"));
    let documentos: Vec<String> = serde_json::from_str(&l.documentos).map_err(json)?;
    Ok(Classe {
        vigencia: vigencia(&l.vigencia_inicio, l.vigencia_fim.as_deref())?,
        cst: l.cst,
        descricao: l.descricao,
        reducao_ibs: percentual(l.reducao_ibs),
        reducao_cbs: percentual(l.reducao_cbs),
        exige: serde_json::from_str(&l.indicadores).map_err(json)?,
        // Lista exata (A19): só NF-e e NFC-e interessam à Lib; vazia = em nenhuma.
        modelos: documentos
            .iter()
            .filter_map(|d| match d.as_str() {
                "nfe" => Some(Modelo::Nfe),
                "nfce" => Some(Modelo::Nfce),
                _ => None,
            })
            .collect(),
    })
}
