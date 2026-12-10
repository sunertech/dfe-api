//! Fila: executa a tabela `tarefas`, com nova tentativa cada vez mais espaçada.

use chrono::Duration;

use crate::db::repositorio::alertas::Severidade;
use crate::db::repositorio::tarefas::{self, Desfecho, EstadoTarefa, Tarefa, TipoTarefa};
use crate::dominio::reconciliacao::{self, ALERTA_INCERTA};
use crate::dominio::{alertas, cancelamento, emissao::Envio};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;
use crate::worker::{manutencao, sincronizador};

/// Espera depois da primeira tentativa.
const ESPERA_INICIAL: i64 = 30;
/// Maior espera entre tentativas.
const ESPERA_MAXIMA: i64 = 3_600;
/// Consultas sem resultado até avisar alguém.
const CONSULTAS_ATE_O_ALERTA: i64 = 5;

/// Executa as tarefas prontas. Devolve quantas executou.
pub async fn ciclo(estado: &AppState) -> Result<usize, ErroApi> {
    let mut executadas = 0;
    loop {
        tarefas::cancelar_orfas(&estado.pool).await?;
        let agora = Instante(estado.agora());
        let Some(tarefa) = tarefas::proxima(&estado.pool, agora).await? else {
            return Ok(executadas);
        };
        executadas += 1;
        // Um erro que o tempo resolve adia a tarefa; os outros a encerram.
        let desfecho = match executar(estado, &tarefa).await {
            Ok(d) => d,
            Err(erro @ (ErroApi::Ocupado(_) | ErroApi::Indisponivel(_) | ErroApi::Interno(_))) => {
                Desfecho::Adiar(erro.to_string())
            }
            Err(erro) => Desfecho::Falhou(detalhar(&erro)),
        };
        encerrar(estado, &tarefa, desfecho).await?;
    }
}

/// Mensagem com os campos, quando é erro de validação.
fn detalhar(erro: &ErroApi) -> String {
    match erro {
        ErroApi::Validacao { erros, .. } => erros
            .iter()
            .map(|e| format!("{}: {}", e.campo, e.mensagem))
            .collect::<Vec<_>>()
            .join("; "),
        outro => outro.to_string(),
    }
}

async fn executar(estado: &AppState, t: &Tarefa) -> Result<Desfecho, ErroApi> {
    let falta = |o_que: &str| ErroApi::Conflito(format!("a tarefa {} não tem {o_que}", t.id));
    match t.tipo {
        TipoTarefa::Reconciliar | TipoTarefa::ConsultarRecibo => {
            let nota = t.nota_id.ok_or_else(|| falta("nota"))?;
            reconciliacao::reconciliar(estado, nota).await
        }
        TipoTarefa::Substituir => {
            let nota = t.nota_id.ok_or_else(|| falta("nota"))?;
            reconciliacao::substituir(estado, nota).await
        }
        TipoTarefa::Inutilizar => {
            let id = t.inutilizacao_id.ok_or_else(|| falta("inutilização"))?;
            reconciliacao::inutilizar(estado, id, t.nota_id).await
        }
        TipoTarefa::Transmitir => {
            let nota = t.nota_id.ok_or_else(|| falta("nota"))?;
            transmitir(estado, nota).await
        }
        TipoTarefa::Cancelar => {
            let nota = t.nota_id.ok_or_else(|| falta("nota"))?;
            cancelar(estado, t, nota).await
        }
        TipoTarefa::Backup => {
            manutencao::diaria(estado).await?;
            Ok(Desfecho::Concluida)
        }
        TipoTarefa::Evento | TipoTarefa::Email => Ok(Desfecho::Falhou(format!(
            "tarefa {} ainda não existe",
            t.tipo
        ))),
    }
}

async fn transmitir(estado: &AppState, nota: i64) -> Result<Desfecho, ErroApi> {
    use crate::db::repositorio::notas::{self, Situacao};
    if let Some(Envio::Falha(erro)) = sincronizador::transmitir(estado, nota).await? {
        return Ok(Desfecho::Adiar(erro.to_string()));
    }
    let nota = notas::nota(&estado.pool, nota).await?;
    Ok(match nota.situacao {
        Situacao::Autorizada => Desfecho::Concluida,
        s if s.pendente() => Desfecho::Adiar(format!("a nota está {s}")),
        s => Desfecho::Falhou(format!("a nota está {s}")),
    })
}

async fn cancelar(estado: &AppState, t: &Tarefa, nota: i64) -> Result<Desfecho, ErroApi> {
    let justificativa = t
        .parametros
        .as_ref()
        .and_then(|p| p["justificativa"].as_str())
        .ok_or_else(|| ErroApi::Conflito(format!("a tarefa {} não tem justificativa", t.id)))?;
    let codigo = t
        .parametros
        .as_ref()
        .and_then(|p| p["codigo"].as_u64())
        .and_then(|c| u8::try_from(c).ok());
    let feito = cancelamento::cancelar_autorizada(estado, nota, justificativa, codigo).await;
    let erro = match feito {
        Ok(_) => return Ok(Desfecho::Concluida),
        Err(erro @ (ErroApi::Rejeicao { .. } | ErroApi::Conflito(_))) => erro.to_string(),
        Err(outro) => return Err(outro),
    };
    let mensagem = format!("A nota {nota} foi autorizada, mas não pôde ser cancelada: {erro}");
    let critico = Severidade::Critico;
    alertas::abrir(
        estado,
        "cancelamento_recusado",
        critico,
        Some(nota),
        mensagem,
    )
    .await;
    Ok(Desfecho::Falhou(erro))
}

/// Grava o desfecho da tarefa.
async fn encerrar(estado: &AppState, t: &Tarefa, desfecho: Desfecho) -> Result<(), ErroApi> {
    let pool = &estado.pool;
    match desfecho {
        Desfecho::Concluida => {
            tarefas::mudar(pool, t.id, EstadoTarefa::Concluida, None, None).await
        }
        Desfecho::Adiar(motivo) if t.tentativas < t.max_tentativas => {
            tracing::info!(tarefa = t.id, tipo = %t.tipo, tentativa = t.tentativas, %motivo, "tarefa adiada");
            let consulta = matches!(
                t.tipo,
                TipoTarefa::Reconciliar | TipoTarefa::ConsultarRecibo
            );
            if consulta && t.tentativas == CONSULTAS_ATE_O_ALERTA {
                let mensagem = format!(
                    "A SEFAZ ainda não disse o que aconteceu com a nota {}: {motivo}",
                    t.nota_id.unwrap_or_default()
                );
                let aviso = Severidade::Aviso;
                alertas::abrir(estado, ALERTA_INCERTA, aviso, t.nota_id, mensagem).await;
            }
            let apos = Instante(estado.agora() + espera(t.tentativas));
            let pendente = EstadoTarefa::Pendente;
            tarefas::mudar(pool, t.id, pendente, Some(&motivo), Some(apos)).await
        }
        Desfecho::Adiar(motivo) | Desfecho::Falhou(motivo) => {
            let mensagem = format!("A tarefa {} ({}) não foi feita: {motivo}", t.id, t.tipo);
            let aviso = Severidade::Aviso;
            alertas::abrir(estado, "tarefa_falhou", aviso, t.nota_id, mensagem).await;
            tarefas::mudar(pool, t.id, EstadoTarefa::Falhou, Some(&motivo), None).await
        }
    }
}

/// Espera depois da tentativa: dobra a cada uma, até uma hora.
fn espera(tentativas: i64) -> Duration {
    let dobras = u32::try_from(tentativas.clamp(1, 20) - 1).unwrap_or(0);
    Duration::seconds((ESPERA_INICIAL << dobras).min(ESPERA_MAXIMA))
}

#[cfg(test)]
mod testes {
    use super::espera;

    #[test]
    fn espera_dobra_ate_uma_hora() {
        let segundos: Vec<i64> = [1, 2, 3, 7, 8, 100]
            .into_iter()
            .map(|n| espera(n).num_seconds())
            .collect();
        assert_eq!(segundos, [30, 60, 120, 1_920, 3_600, 3_600]);
    }
}
