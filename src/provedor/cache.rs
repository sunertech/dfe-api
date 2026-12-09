//! Cache em memória do Provedor (plano §7.11): `moka` com limite em **bytes** e sem expiração
//! por tempo. A referência só muda por importação ou atualização, e ambas limpam o cache.
//!
//! O valor de cada chave guarda **todas as vigências**; a data da nota é aplicada em memória,
//! então a mesma entrada atende a venda de hoje e a nota de ontem. Ausência também vai para o
//! cache; erro do banco, não.

use std::future::Future;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::NaiveDate;
use dfe::comum::{Modelo, Municipio, Pais, Percentual, Uf};
use dfe::provedor::{ConsultaEndpoint, Endpoint, ErroProvedor, GruposExigidos, UfInfo};
use dfe::tributo::AliquotasAproximadas;
use moka::future::Cache;
use serde::Serialize;

use crate::db::escala::Escala4;

/// Custo fixo estimado por entrada (nós e contadores do moka), em bytes.
const CUSTO_FIXO: usize = 160;

/// Chave do cache (sem data).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Chave {
    Uf(Uf),
    Municipio(u32),
    BuscaMunicipio(Uf, String),
    Pais(u16),
    Endpoint(ConsultaEndpoint),
    Ibpt(Uf, String, String),
    ClassTrib(String),
    Aliquotas(u32),
    Ncm(String),
}

/// Período de vigência (`fim` = `None`: sem fim).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Vigencia {
    pub inicio: NaiveDate,
    pub fim: Option<NaiveDate>,
}

impl Vigencia {
    pub fn contem(&self, data: NaiveDate) -> bool {
        self.inicio <= data && self.fim.is_none_or(|f| data <= f)
    }
}

/// Linha do IBPT.
#[derive(Debug, Clone)]
pub(super) struct Ibpt {
    pub vigencia: Vigencia,
    pub aliquotas: AliquotasAproximadas,
}

/// Linha do cClassTrib.
#[derive(Debug, Clone)]
pub(super) struct Classe {
    pub vigencia: Vigencia,
    pub cst: String,
    pub descricao: String,
    pub reducao_ibs: Percentual,
    pub reducao_cbs: Percentual,
    pub exige: GruposExigidos,
    pub modelos: Vec<Modelo>,
}

/// Linha das alíquotas do IBS/CBS.
#[derive(Debug, Clone)]
pub(super) struct Aliquota {
    pub vigencia: Vigencia,
    pub tributo: Tributo,
    /// Código IBGE do ente (`None` = todos).
    pub ente: Option<u32>,
    pub aliquota: Escala4,
}

/// Tributo de `aliquotas_ibscbs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tributo {
    Cbs,
    IbsUf,
    IbsMunicipio,
}

/// Valor guardado (ausência inclusive).
#[derive(Debug)]
pub(super) enum Valor {
    Uf(Option<UfInfo>),
    Municipio(Option<Municipio>),
    Pais(Option<Pais>),
    Endpoint(Option<Endpoint>),
    Ibpt(Vec<Ibpt>),
    Classes(Vec<Classe>),
    Aliquotas(Vec<Aliquota>),
    Ncm(Vec<Vigencia>),
}

/// Números do cache em `GET /v1/sistema`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Estatisticas {
    /// Entradas guardadas.
    pub entradas: u64,
    /// Memória estimada das entradas.
    pub bytes: u64,
    /// Limite (`DFE_CACHE_MB`).
    pub limite_bytes: u64,
    /// Consultas respondidas pelo cache.
    pub acertos: u64,
    /// Consultas que foram ao banco.
    pub faltas: u64,
}

/// Cache com contadores.
pub(super) struct CacheProvedor {
    cache: Cache<Chave, Arc<Valor>>,
    limite: u64,
    /// Muda a cada limpeza: uma carga iniciada antes dela não fica no cache.
    geracao: AtomicU64,
    acertos: AtomicU64,
    faltas: AtomicU64,
}

impl std::fmt::Debug for CacheProvedor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheProvedor")
            .field("limite", &self.limite)
            .finish_non_exhaustive()
    }
}

impl CacheProvedor {
    pub fn new(limite_bytes: u64) -> Self {
        Self {
            cache: Cache::builder()
                .max_capacity(limite_bytes)
                .weigher(peso)
                .build(),
            limite: limite_bytes,
            geracao: AtomicU64::new(0),
            acertos: AtomicU64::new(0),
            faltas: AtomicU64::new(0),
        }
    }

    /// Valor da chave, do cache ou de `carregar`. Consultas simultâneas da mesma chave fazem
    /// uma carga só; erro não fica guardado.
    pub async fn obter(
        &self,
        chave: Chave,
        carregar: impl Future<Output = Result<Valor, ErroProvedor>>,
    ) -> Result<Arc<Valor>, ErroProvedor> {
        let geracao = self.geracao.load(Ordering::Acquire);
        let entrada = self
            .cache
            .entry_by_ref(&chave)
            .or_try_insert_with(async { carregar.await.map(Arc::new) })
            .await
            .map_err(|e: Arc<ErroProvedor>| (*e).clone())?;
        if entrada.is_fresh() {
            self.faltas.fetch_add(1, Ordering::Relaxed);
            if self.geracao.load(Ordering::Acquire) != geracao {
                self.cache.invalidate(&chave).await;
            }
        } else {
            self.acertos.fetch_add(1, Ordering::Relaxed);
        }
        Ok(entrada.into_value())
    }

    /// Esvazia o cache (depois de importar ou atualizar a referência).
    pub fn limpar(&self) {
        self.geracao.fetch_add(1, Ordering::AcqRel);
        self.cache.invalidate_all();
    }

    pub async fn estatisticas(&self) -> Estatisticas {
        self.cache.run_pending_tasks().await;
        Estatisticas {
            entradas: self.cache.entry_count(),
            bytes: self.cache.weighted_size(),
            limite_bytes: self.limite,
            acertos: self.acertos.load(Ordering::Relaxed),
            faltas: self.faltas.load(Ordering::Relaxed),
        }
    }
}

/// Peso (bytes) de uma entrada: as partes fixas mais os textos e listas na heap.
fn peso(chave: &Chave, valor: &Arc<Valor>) -> u32 {
    let chave_heap = match chave {
        Chave::BuscaMunicipio(_, a) | Chave::ClassTrib(a) | Chave::Ncm(a) => a.capacity(),
        Chave::Ibpt(_, a, b) => a.capacity() + b.capacity(),
        _ => 0,
    };
    let texto = |t: &Option<String>| t.as_ref().map_or(0, String::capacity);
    let valor_heap = match valor.as_ref() {
        Valor::Uf(_) => 0,
        Valor::Municipio(m) => m.as_ref().map_or(0, |m| m.nome.capacity()),
        Valor::Pais(p) => p.as_ref().map_or(0, |p| p.nome.capacity()),
        Valor::Endpoint(e) => e.as_ref().map_or(0, |e| {
            e.url.capacity() + e.versao.capacity() + texto(&e.operacao_soap)
        }),
        Valor::Ibpt(l) => l
            .iter()
            .map(|i| size_of::<Ibpt>() + texto(&i.aliquotas.fonte) + texto(&i.aliquotas.versao))
            .sum(),
        Valor::Classes(l) => l
            .iter()
            .map(|c| {
                size_of::<Classe>()
                    + c.cst.capacity()
                    + c.descricao.capacity()
                    + c.modelos.capacity() * size_of::<Modelo>()
            })
            .sum(),
        Valor::Aliquotas(l) => l.len() * size_of::<Aliquota>(),
        Valor::Ncm(l) => l.len() * size_of::<Vigencia>(),
    };
    let total = size_of::<Chave>() + chave_heap + size_of::<Valor>() + valor_heap + CUSTO_FIXO;
    u32::try_from(total).unwrap_or(u32::MAX)
}
