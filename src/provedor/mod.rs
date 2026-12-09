//! `Provedor` da DFe-Lib sobre o SQLite, com cache em memória (plano §7.11, `docs/banco.md`
//! §9). Só lê as tabelas de referência.

mod cache;
mod localidades;
mod tributarias;
mod webservices;

use chrono::NaiveDate;
use dfe::comum::{Ambiente, CodigoIbge, Modelo, Ncm, Uf};
use dfe::provedor::{
    ConsultaEndpoint, ErroProvedor, Localidades, Orgao, Servico, TabelasTributarias, Webservices,
};
use sqlx::SqlitePool;

pub use cache::Estatisticas;
use cache::{CacheProvedor, Chave, Valor, Vigencia};

/// Situação de um NCM na tabela oficial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SituacaoNcm {
    /// Existe e está vigente na data.
    Vigente,
    /// Existe, mas não está vigente na data.
    ForaDeVigencia,
    /// Não existe.
    Inexistente,
}

/// Provedor sobre o SQLite.
#[derive(Debug)]
pub struct ProvedorSqlite {
    pool: SqlitePool,
    cache: CacheProvedor,
}

impl ProvedorSqlite {
    /// Provedor com cache de até `cache_mb` MiB.
    pub fn new(pool: SqlitePool, cache_mb: usize) -> Self {
        Self::com_limite(pool, cache_mb as u64 * 1024 * 1024)
    }

    /// Provedor com o limite do cache em bytes.
    pub fn com_limite(pool: SqlitePool, limite_bytes: u64) -> Self {
        Self {
            pool,
            cache: CacheProvedor::new(limite_bytes),
        }
    }

    /// Esvazia o cache. Chamar depois do commit de uma importação ou atualização.
    pub fn limpar_cache(&self) {
        self.cache.limpar();
    }

    /// Números do cache.
    pub async fn estatisticas(&self) -> Estatisticas {
        self.cache.estatisticas().await
    }

    /// Situação do NCM na data. O NCM genérico de serviço (`00`) não está na tabela e vale
    /// sempre.
    pub async fn ncm(&self, ncm: &Ncm, data: NaiveDate) -> Result<SituacaoNcm, ErroProvedor> {
        if ncm.servico() {
            return Ok(SituacaoNcm::Vigente);
        }
        let codigo = ncm.como_str();
        let valor = self
            .cache
            .obter(Chave::Ncm(codigo.to_string()), async {
                let linhas: Vec<(String, Option<String>)> = sqlx::query_as(
                    "SELECT vigencia_inicio, vigencia_fim FROM ncms WHERE codigo = ?",
                )
                .bind(codigo)
                .fetch_all(&self.pool)
                .await
                .map_err(indisponivel)?;
                linhas
                    .into_iter()
                    .map(|(inicio, fim)| vigencia(&inicio, fim.as_deref()))
                    .collect::<Result<_, _>>()
                    .map(Valor::Ncm)
            })
            .await?;
        let Valor::Ncm(vigencias) = valor.as_ref() else {
            return Err(trocado("ncms"));
        };
        Ok(if vigencias.is_empty() {
            SituacaoNcm::Inexistente
        } else if vigencias.iter().any(|v| v.contem(data)) {
            SituacaoNcm::Vigente
        } else {
            SituacaoNcm::ForaDeVigencia
        })
    }

    /// Carrega no cache o que a emissão usa sempre: as UFs; dos emitentes ativos, os endpoints
    /// do ambiente e as alíquotas do município; e o NCM e o IBPT dos produtos ativos. Uma
    /// falha só interrompe o pré-aquecimento: a consulta da nota volta ao banco.
    pub async fn preaquecer(&self) {
        if let Err(erro) = self.tentar_preaquecer().await {
            tracing::warn!(%erro, "pré-aquecimento do cache interrompido");
        }
    }

    async fn tentar_preaquecer(&self) -> Result<(), ErroProvedor> {
        for uf in Uf::TODAS.iter().copied().filter(|u| *u != Uf::EX) {
            tolerar(self.uf(uf).await)?;
        }
        let emitentes: Vec<(u32, String, String)> = sqlx::query_as(
            "SELECT e.municipio_codigo, e.ambiente, u.sigla FROM emitentes e
             JOIN municipios m ON m.codigo = e.municipio_codigo
             JOIN ufs u ON u.codigo = m.uf_codigo WHERE e.ativo = 1",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(indisponivel)?;
        let hoje = chrono::Utc::now().date_naive();
        let mut ufs = Vec::new();
        for (municipio, ambiente, sigla) in emitentes {
            let Ok(uf) = sigla.parse::<Uf>() else {
                continue;
            };
            if !ufs.contains(&uf) {
                ufs.push(uf);
            }
            if let Ok(codigo) = CodigoIbge::new(municipio) {
                tolerar(self.aliquotas_ibs_cbs(codigo, hoje).await)?;
            }
            let ambiente = if ambiente == "producao" {
                Ambiente::Producao
            } else {
                Ambiente::Homologacao
            };
            self.preaquecer_endpoints(uf, ambiente).await?;
        }
        let ncms: Vec<(String, Option<String>)> =
            sqlx::query_as("SELECT DISTINCT ncm, ex_tipi FROM produtos WHERE arquivado_em IS NULL")
                .fetch_all(&self.pool)
                .await
                .map_err(indisponivel)?;
        for (codigo, ex) in ncms {
            let Ok(ncm) = Ncm::novo(&codigo) else {
                continue;
            };
            self.ncm(&ncm, hoje).await?;
            for uf in &ufs {
                tolerar(
                    self.tributos_aproximados(&ncm, ex.as_deref(), *uf, hoje)
                        .await,
                )?;
            }
        }
        Ok(())
    }

    async fn preaquecer_endpoints(&self, uf: Uf, ambiente: Ambiente) -> Result<(), ErroProvedor> {
        let info = match self.uf(uf).await {
            Ok(info) => info,
            Err(ErroProvedor::NaoEncontrado(_)) => return Ok(()),
            Err(e) => return Err(e),
        };
        let comuns = [
            Servico::Autorizacao,
            Servico::ConsultaProtocolo,
            Servico::StatusServico,
            Servico::RecepcaoEvento,
            Servico::Inutilizacao,
        ];
        let urls = [Servico::UrlQrCode, Servico::UrlConsultaChave];
        let consultas = comuns
            .iter()
            .map(|s| (info.autorizador_nfce, Modelo::Nfce, *s))
            .chain(
                comuns
                    .iter()
                    .map(|s| (info.autorizador_nfe, Modelo::Nfe, *s)),
            )
            .chain(urls.iter().map(|s| (Orgao::Uf(uf), Modelo::Nfce, *s)));
        for (orgao, modelo, servico) in consultas {
            tolerar(
                self.endpoint(&ConsultaEndpoint {
                    orgao,
                    modelo: Some(modelo),
                    ambiente,
                    servico,
                })
                .await,
            )?;
        }
        Ok(())
    }
}

/// `NaoEncontrado` não interrompe (a ausência já foi para o cache).
fn tolerar<T>(resultado: Result<T, ErroProvedor>) -> Result<(), ErroProvedor> {
    match resultado {
        Ok(_) | Err(ErroProvedor::NaoEncontrado(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Órgão como as tabelas `webservices` e `ufs` guardam.
pub fn texto_do_orgao(orgao: Orgao) -> &'static str {
    match orgao {
        Orgao::Uf(uf) => uf.sigla(),
        Orgao::Svrs => "SVRS",
        Orgao::Svan => "SVAN",
        Orgao::SvcAn => "SVC-AN",
        Orgao::SvcRs => "SVC-RS",
        Orgao::AmbienteNacional => "AN",
        Orgao::SefinNacional => "SEFIN",
        Orgao::AdnNfse => "ADN",
    }
}

/// Órgão a partir do texto da tabela.
pub fn orgao_do_texto(texto: &str) -> Option<Orgao> {
    Some(match texto {
        "SVRS" => Orgao::Svrs,
        "SVAN" => Orgao::Svan,
        "SVC-AN" => Orgao::SvcAn,
        "SVC-RS" => Orgao::SvcRs,
        "AN" => Orgao::AmbienteNacional,
        "SEFIN" => Orgao::SefinNacional,
        "ADN" => Orgao::AdnNfse,
        uf => Orgao::Uf(uf.parse().ok()?),
    })
}

/// Serviço como a tabela `webservices` guarda (o mesmo nome do serde da Lib).
pub fn texto_do_servico(servico: Servico) -> String {
    match serde_json::to_value(servico) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// Ambiente como o banco guarda.
pub fn texto_do_ambiente(ambiente: Ambiente) -> &'static str {
    match ambiente {
        Ambiente::Producao => "producao",
        Ambiente::Homologacao => "homologacao",
    }
}

fn indisponivel(e: sqlx::Error) -> ErroProvedor {
    ErroProvedor::Indisponivel(e.to_string())
}

/// Chave do cache com valor de outro tipo (nunca acontece: cada chave grava o seu).
fn trocado(tabela: &str) -> ErroProvedor {
    ErroProvedor::Outro(format!("cache do provedor inconsistente: {tabela}"))
}

fn data(texto: &str) -> Result<NaiveDate, ErroProvedor> {
    NaiveDate::parse_from_str(texto, "%Y-%m-%d")
        .map_err(|_| ErroProvedor::Outro(format!("data inválida na referência: {texto}")))
}

fn vigencia(inicio: &str, fim: Option<&str>) -> Result<Vigencia, ErroProvedor> {
    Ok(Vigencia {
        inicio: data(inicio)?,
        fim: fim.map(data).transpose()?,
    })
}
