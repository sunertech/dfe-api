//! Monitor da SEFAZ: consulta o status do serviço e tira os emitentes da contingência
//! automática quando ela volta.

use std::collections::HashSet;

use chrono::Duration;

use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::contingencias;
use crate::db::repositorio::emitentes::Emitente;
use crate::db::repositorio::sefaz_status::{self, StatusSefaz};
use crate::db::tipos::Modelo;
use crate::dominio::{contexto, contingencia};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;

/// Um ciclo: consulta quem está na hora de consultar e encerra as contingências resolvidas.
pub async fn ciclo(estado: &AppState) -> Result<(), ErroApi> {
    let alvos: Vec<(i64, Modelo)> = sqlx::query_as(
        "SELECT DISTINCT s.emitente_id, s.modelo
         FROM series s
         JOIN emitentes e ON e.id = s.emitente_id AND e.ambiente = s.ambiente
         JOIN certificados c ON c.emitente_id = e.id AND c.ativo = 1
         WHERE s.ativo = 1 AND e.ativo = 1 AND s.modelo IN ('nfe', 'nfce')
         ORDER BY s.emitente_id",
    )
    .fetch_all(&estado.pool)
    .await?;
    let abertas = contingencias::abertas(&estado.pool).await?;
    let config = estado.configuracoes();
    // O status é da UF: um emitente de cada basta.
    let mut consultados = HashSet::new();
    for (emitente_id, modelo) in alvos {
        let emitente: Registro<Emitente> = buscar(&estado.pool, emitente_id).await?;
        let uf = emitente.dados.uf(estado).await?;
        if !consultados.insert((uf, modelo, emitente.dados.ambiente)) {
            continue;
        }
        let em_contingencia = abertas
            .iter()
            .any(|c| c.emitente_id == emitente_id && c.modelo == modelo);
        let intervalo = if em_contingencia {
            config.intervalo_monitor_contingencia_s
        } else {
            config.intervalo_monitor_s
        };
        let intervalo = i64::try_from(intervalo).unwrap_or(i64::MAX);
        if espera(estado, &emitente, modelo, intervalo).await? > 0 {
            continue;
        }
        if let Err(erro) = consultar(estado, &emitente, modelo).await {
            tracing::warn!(emitente = emitente_id, %modelo, %erro, "status da SEFAZ não consultado");
        }
    }
    if config.contingencia_automatica {
        entrar_no_svc(estado).await?;
    }
    for c in abertas.iter().filter(|c| c.automatica) {
        let emitente: Registro<Emitente> = buscar(&estado.pool, c.emitente_id).await?;
        let status = ultimo(estado, &emitente, c.modelo).await?;
        let necessarios = i64::from(config.sucessos_para_sair_da_contingencia);
        if status.is_some_and(|s| s.operando && s.sucessos_seguidos >= necessarios) {
            contingencia::encerrar(estado, c.id).await?;
        }
    }
    Ok(())
}

/// `cStat` de serviço paralisado (momentaneamente ou sem previsão de volta).
const PARALISADO: [i64; 2] = [108, 109];

/// Põe em SVC os emitentes de NF-e cuja SEFAZ disse que está parada. Uma falha de conexão
/// não basta: ela pode ser da internet da loja.
async fn entrar_no_svc(estado: &AppState) -> Result<(), ErroApi> {
    let emitentes: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT s.emitente_id FROM series s
         JOIN emitentes e ON e.id = s.emitente_id AND e.ambiente = s.ambiente
         WHERE s.ativo = 1 AND e.ativo = 1 AND s.modelo = 'nfe'
           AND NOT EXISTS (SELECT 1 FROM contingencias c
                           WHERE c.emitente_id = e.id AND c.modelo = 'nfe' AND c.fim IS NULL)",
    )
    .fetch_all(&estado.pool)
    .await?;
    for id in emitentes {
        let emitente: Registro<Emitente> = buscar(&estado.pool, id).await?;
        let status = ultimo(estado, &emitente, Modelo::Nfe).await?;
        if let Some(cstat) = status.and_then(|s| s.cstat)
            && PARALISADO.contains(&cstat)
        {
            contingencia::abrir_svc(estado, &emitente, cstat).await?;
        }
    }
    Ok(())
}

/// Último status conhecido da UF do emitente.
async fn ultimo(
    estado: &AppState,
    emitente: &Registro<Emitente>,
    modelo: Modelo,
) -> Result<Option<StatusSefaz>, ErroApi> {
    let uf = emitente.dados.uf(estado).await?;
    sefaz_status::buscar(&estado.pool, uf.sigla(), modelo, emitente.dados.ambiente).await
}

/// Segundos que faltam para poder consultar de novo.
pub async fn espera(
    estado: &AppState,
    emitente: &Registro<Emitente>,
    modelo: Modelo,
    intervalo_s: i64,
) -> Result<i64, ErroApi> {
    let Some(status) = ultimo(estado, emitente, modelo).await? else {
        return Ok(0);
    };
    let pode = status.verificado_em.0 + Duration::seconds(intervalo_s);
    Ok((pode - estado.agora()).num_seconds().max(0))
}

/// Consulta o status agora e grava o resultado.
pub async fn consultar(
    estado: &AppState,
    emitente: &Registro<Emitente>,
    modelo: Modelo,
) -> Result<StatusSefaz, ErroApi> {
    let Some(da_lib) = modelo.da_lib() else {
        return Err(ErroApi::campo("modelo", "use nfe ou nfce"));
    };
    let uf = emitente.dados.uf(estado).await?;
    let ctx = contexto::obter(estado, emitente.id).await?;
    let (operando, cstat, motivo, tempo_medio_s) = match ctx.status_servico(uf, da_lib).await {
        Ok(r) => (
            r.operando(),
            Some(i64::from(r.cstat)),
            r.motivo,
            r.tempo_medio.map(i64::from),
        ),
        Err(dfe::Erro::Comunicacao(erro)) => (false, None, erro.to_string(), None),
        Err(outro) => return Err(outro.into()),
    };
    sefaz_status::gravar(
        &estado.pool,
        &StatusSefaz {
            orgao: uf.sigla().to_string(),
            modelo,
            ambiente: emitente.dados.ambiente,
            operando,
            cstat,
            motivo: Some(motivo),
            tempo_medio_s,
            sucessos_seguidos: 1,
            verificado_em: Instante(estado.agora()),
        },
    )
    .await
}
