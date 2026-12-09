//! `Contexto` da DFe-Lib por emitente: certificado, CSC, ambiente, tempos limite e
//! transporte. Fica em memória (abrir o `.pfx` é caro) até o emitente ou as configurações
//! mudarem.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dfe::assinatura::Certificado;
use dfe::comum::Cnpj;
use dfe::comunicacao::http::{ClienteReqwest, OpcoesHttp};
use dfe::comunicacao::{ClienteHttp, ErroComunicacao, RequisicaoHttp, RespostaHttp};
use dfe::entidade::{Csrt, ResponsavelTecnico};
use dfe::layout::nfe_v400::suplemento::{Csc, VersaoQrCode};
use dfe::operacao::{Contexto, Timeouts};

use super::configuracoes::{self, CorpoComunicacao};
use crate::db::compressao;
use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::emitentes::{self, Emitente};
use crate::db::repositorio::notas::Nota;
use crate::erro::ErroApi;
use crate::estado::{AppState, Estado};
use crate::tempo::Instante;

/// Monta o transporte de um certificado (trocado nos testes pela SEFAZ simulada).
pub type Transporte =
    Arc<dyn Fn(&Certificado) -> Result<Arc<dyn ClienteHttp>, dfe::Erro> + Send + Sync>;

/// Espera pela conexão (TCP + TLS): curta, para o caixa não ficar parado.
const TIMEOUT_CONEXAO: Duration = Duration::from_secs(5);

/// Transporte HTTPS com o certificado do emitente.
pub fn transporte_https() -> Transporte {
    Arc::new(|certificado| {
        let opcoes = OpcoesHttp {
            timeout_conexao: TIMEOUT_CONEXAO,
            ..OpcoesHttp::default()
        };
        Ok(Arc::new(ClienteReqwest::new(certificado, &opcoes)?))
    })
}

/// Contextos montados, por emitente.
#[derive(Default)]
pub struct Contextos {
    mapa: RwLock<HashMap<i64, Arc<Contexto>>>,
    /// Muda a cada limpeza: um contexto montado com dados antigos não fica guardado.
    geracao: AtomicU64,
}

impl Contextos {
    fn guardado(&self, emitente_id: i64) -> Option<Arc<Contexto>> {
        self.mapa
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&emitente_id)
            .cloned()
    }

    fn guardar(&self, emitente_id: i64, contexto: &Arc<Contexto>, geracao: u64) {
        let mut mapa = self.mapa.write().unwrap_or_else(PoisonError::into_inner);
        if self.geracao.load(Ordering::Acquire) == geracao {
            mapa.insert(emitente_id, contexto.clone());
        }
    }

    /// Esquece todos.
    pub fn limpar(&self) {
        let mut mapa = self.mapa.write().unwrap_or_else(PoisonError::into_inner);
        self.geracao.fetch_add(1, Ordering::AcqRel);
        mapa.clear();
    }
}

/// Contexto do emitente. `503` sem certificado ativo.
pub async fn obter(estado: &AppState, emitente_id: i64) -> Result<Arc<Contexto>, ErroApi> {
    if let Some(c) = estado.contextos.guardado(emitente_id) {
        return Ok(c);
    }
    let geracao = estado.contextos.geracao.load(Ordering::Acquire);
    let contexto = Arc::new(montar(estado, emitente_id).await?);
    estado.contextos.guardar(emitente_id, &contexto, geracao);
    Ok(contexto)
}

/// Contexto para falar de uma nota com a SEFAZ. `409` se o emitente trocou de ambiente
/// depois dela: a nota só existe no ambiente em que foi emitida.
pub async fn da_nota(estado: &AppState, nota: &Nota) -> Result<Arc<Contexto>, ErroApi> {
    let contexto = obter(estado, nota.emitente_id).await?;
    if contexto.ambiente != nota.ambiente.into() {
        return Err(ErroApi::Conflito(format!(
            "a nota {} é de {}, e o emitente está em outro ambiente",
            nota.id, nota.ambiente
        )));
    }
    Ok(contexto)
}

async fn montar(estado: &AppState, emitente_id: i64) -> Result<Contexto, ErroApi> {
    let emitente: Registro<Emitente> = buscar(&estado.pool, emitente_id).await?;
    let e = &emitente.dados;
    let certificado = emitentes::certificado_ativo(estado, emitente_id)
        .await?
        .ok_or_else(|| {
            ErroApi::Indisponivel(format!(
                "o emitente {} não tem certificado ativo",
                e.razao_social
            ))
        })?;
    let interno = (estado.transporte)(&certificado)?;
    let http = Arc::new(Registrador {
        interno,
        estado: Arc::downgrade(estado),
        emitente_id,
        ambiente: e.ambiente.texto(),
    });
    let config = estado.configuracoes();
    let mut contexto = Contexto::new(
        e.ambiente.into(),
        certificado,
        estado.provedor.clone(),
        http,
    );
    contexto.versao_processo = concat!("DFe-API ", env!("CARGO_PKG_VERSION")).into();
    contexto.timeouts = Timeouts {
        nfce_autorizacao: config.timeout_nfce(),
        nfe_autorizacao: Duration::from_millis(config.timeout_nfe_ms),
        consulta: Duration::from_millis(config.timeout_consulta_ms),
    };
    contexto.versao_qrcode = if e.qrcode_versao == 3 {
        VersaoQrCode::V3
    } else {
        VersaoQrCode::V2
    };
    contexto.csc = emitentes::csc(estado, emitente_id, e.ambiente)
        .await?
        .map(|(id, codigo)| Csc { id, codigo });
    if let Some(r) = &config.responsavel_tecnico {
        let csrt = match &r.csrt_id {
            Some(id) => configuracoes::csrt(&estado.pool, &estado.cofre)
                .await?
                .map(|codigo| Csrt {
                    id: id.clone(),
                    codigo,
                }),
            None => None,
        };
        contexto.responsavel_tecnico = Some(ResponsavelTecnico {
            cnpj: Cnpj::novo(&r.cnpj).map_err(|e| ErroApi::Interno(e.to_string()))?,
            contato: r.contato.clone(),
            email: r.email.clone(),
            telefone: r.telefone.clone(),
            csrt,
        });
    }
    contexto.relogio = estado.relogio();
    Ok(contexto)
}

tokio::task_local! {
    /// Nota a que a comunicação se refere, para o registro em `comunicacoes`.
    pub static NOTA: i64;
}

/// Transporte que registra cada comunicação em `comunicacoes`.
struct Registrador {
    interno: Arc<dyn ClienteHttp>,
    estado: Weak<Estado>,
    emitente_id: i64,
    ambiente: &'static str,
}

/// Comunicação a registrar.
struct Comunicacao {
    emitente_id: i64,
    nota_id: Option<i64>,
    ambiente: &'static str,
    url: String,
    inicio: Instante,
    duracao: Duration,
    requisicao: String,
    resultado: Result<RespostaHttp, ErroComunicacao>,
}

#[async_trait]
impl ClienteHttp for Registrador {
    async fn enviar(&self, requisicao: RequisicaoHttp) -> Result<RespostaHttp, ErroComunicacao> {
        let inicio = Instante::agora();
        let cronometro = Instant::now();
        let (url, corpo) = (requisicao.url.clone(), requisicao.corpo.clone());
        let resultado = self.interno.enviar(requisicao).await;
        if let Some(estado) = self.estado.upgrade() {
            let comunicacao = Comunicacao {
                emitente_id: self.emitente_id,
                nota_id: NOTA.try_with(|n| *n).ok(),
                ambiente: self.ambiente,
                url,
                inicio,
                duracao: cronometro.elapsed(),
                requisicao: corpo,
                resultado: resultado.clone(),
            };
            // Em segundo plano: o registro não atrasa o caixa.
            tokio::spawn(async move {
                if let Err(erro) = registrar(&estado, comunicacao).await {
                    tracing::warn!(%erro, "comunicação não registrada");
                }
            });
        }
        resultado
    }
}

async fn registrar(estado: &Estado, c: Comunicacao) -> Result<(), sqlx::Error> {
    // O serviço sai da URL (na NFS-e ela é só o começo do endereço).
    let servico: Option<(String, String, String)> = sqlx::query_as(
        "SELECT orgao, modelo, servico FROM webservices
         WHERE ambiente = ?1 AND ?2 LIKE url || '%' ORDER BY length(url) DESC LIMIT 1",
    )
    .bind(c.ambiente)
    .bind(&c.url)
    .fetch_optional(&estado.pool)
    .await?;
    let (orgao, modelo, servico) = servico.unwrap_or_default();
    let (status, erro, resposta) = match &c.resultado {
        Ok(r) => (Some(i64::from(r.status)), None, Some(r.corpo.as_str())),
        Err(e) => (None, Some(e.to_string()), None),
    };
    let (cstat, motivo) = resposta.map(resultado_da_sefaz).unwrap_or_default();
    let falhou = erro.is_some() || status.is_some_and(|s| !(200..300).contains(&s));
    let guardar = match estado.configuracoes().comunicacoes_corpo {
        CorpoComunicacao::Todas => true,
        CorpoComunicacao::Erros => falhou,
        CorpoComunicacao::Nenhuma => false,
    };
    let comprimir = |texto: Option<&str>| {
        texto
            .filter(|t| guardar && !t.is_empty())
            .and_then(|t| compressao::comprimir(t.as_bytes()).ok())
    };
    sqlx::query(
        "INSERT INTO comunicacoes (emitente_id, nota_id, orgao, modelo, ambiente, servico, url,
             inicio, duracao_ms, http_status, cstat, motivo, erro, requisicao, resposta)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(c.emitente_id)
    .bind(c.nota_id)
    .bind(orgao)
    .bind(modelo)
    .bind(c.ambiente)
    .bind(servico)
    .bind(&c.url)
    .bind(c.inicio)
    .bind(i64::try_from(c.duracao.as_millis()).unwrap_or(i64::MAX))
    .bind(status)
    .bind(cstat)
    .bind(motivo)
    .bind(erro)
    .bind(comprimir(Some(&c.requisicao)))
    .bind(comprimir(resposta))
    .execute(&estado.pool)
    .await?;
    Ok(())
}

/// Último `cStat`/`xMotivo` da resposta (o da nota vem depois do do lote).
fn resultado_da_sefaz(resposta: &str) -> (Option<i64>, Option<String>) {
    let ultimo = |tag: &str| {
        let (_, depois) = resposta.rsplit_once(&format!("<{tag}>"))?;
        let (valor, _) = depois.split_once('<')?;
        Some(valor.to_string())
    };
    (
        ultimo("cStat").and_then(|c| c.parse().ok()),
        ultimo("xMotivo"),
    )
}
