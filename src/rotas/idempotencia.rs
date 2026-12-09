//! `Idempotency-Key` (`docs/endpoints.md` §1): a mesma chave com o mesmo corpo devolve a
//! resposta gravada, sem repetir a operação.
//!
//! A operação roda numa tarefa própria: se o PDV desistir de esperar, ela termina mesmo
//! assim e a resposta fica gravada para a próxima tentativa.

use std::future::Future;

use axum::Json;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::Instante;

const CABECALHO: &str = "idempotency-key";
/// Tamanho máximo da chave.
const MAXIMO: usize = 100;

/// Resultado de uma operação: status e corpo JSON.
pub type Resultado = Result<(StatusCode, Value), ErroApi>;

/// Executa a operação, uma vez por `Idempotency-Key`. Ela recebe a chave para gravar na nota.
pub async fn executar<F, Fut>(
    estado: &AppState,
    cabecalhos: &HeaderMap,
    rota: String,
    corpo: &Value,
    operacao: F,
) -> Response
where
    F: FnOnce(Option<String>) -> Fut,
    Fut: Future<Output = Resultado> + Send + 'static,
{
    let chave = match chave(cabecalhos) {
        Ok(Some(c)) => c,
        Ok(None) => return responder(em_tarefa(operacao(None)).await),
        Err(e) => return e.into_response(),
    };
    match reservar(&estado.pool, &chave, &rota, &hash(corpo)).await {
        Ok(Reserva::Nova) => {}
        Ok(Reserva::Respondida(status, texto)) => return repetir(status, texto),
        Ok(Reserva::Recusada(e)) | Err(e) => return e.into_response(),
    }
    let resultado = em_tarefa(operacao(Some(chave.clone()))).await;
    if let Err(erro) = guardar(&estado.pool, &chave, &resultado).await {
        tracing::warn!(%erro, "resposta idempotente não gravada");
    }
    responder(resultado)
}

/// Roda numa tarefa própria, que sobrevive ao cancelamento da requisição.
async fn em_tarefa(operacao: impl Future<Output = Resultado> + Send + 'static) -> Resultado {
    tokio::spawn(operacao)
        .await
        .unwrap_or_else(|e| Err(ErroApi::Interno(format!("a operação parou: {e}"))))
}

/// Apaga as reservas de operações que o processo anterior não terminou (na subida).
pub async fn limpar_interrompidas(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM idempotencias WHERE status_http IS NULL")
        .execute(pool)
        .await?;
    Ok(())
}

fn chave(cabecalhos: &HeaderMap) -> Result<Option<String>, ErroApi> {
    let Some(valor) = cabecalhos.get(CABECALHO) else {
        return Ok(None);
    };
    valor
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.len() <= MAXIMO)
        .map(|c| Some(c.to_string()))
        .ok_or_else(|| {
            ErroApi::campo(
                "Idempotency-Key",
                format!("de 1 a {MAXIMO} caracteres (um UUID, por exemplo)"),
            )
        })
}

/// SHA-256 do corpo (os campos em ordem, então a ordem do JSON enviado não importa).
fn hash(corpo: &Value) -> String {
    Sha256::digest(corpo.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

enum Reserva {
    Nova,
    Respondida(u16, String),
    Recusada(ErroApi),
}

async fn reservar(
    pool: &SqlitePool,
    chave: &str,
    rota: &str,
    hash: &str,
) -> Result<Reserva, ErroApi> {
    let novas = sqlx::query(
        "INSERT INTO idempotencias (chave, rota, hash_requisicao, criado_em) VALUES (?, ?, ?, ?)
         ON CONFLICT (chave) DO NOTHING",
    )
    .bind(chave)
    .bind(rota)
    .bind(hash)
    .bind(Instante::agora())
    .execute(pool)
    .await?
    .rows_affected();
    if novas == 1 {
        return Ok(Reserva::Nova);
    }
    let linha: Option<(String, String, Option<u16>, Option<String>)> = sqlx::query_as(
        "SELECT rota, hash_requisicao, status_http, resposta FROM idempotencias WHERE chave = ?",
    )
    .bind(chave)
    .fetch_optional(pool)
    .await?;
    Ok(match linha {
        Some((r, h, ..)) if r != rota || h != hash => Reserva::Recusada(ErroApi::Conflito(
            "Idempotency-Key já usada com outro pedido".into(),
        )),
        Some((_, _, Some(status), resposta)) => {
            Reserva::Respondida(status, resposta.unwrap_or_default())
        }
        _ => Reserva::Recusada(ErroApi::Ocupado(
            "o pedido com esta Idempotency-Key ainda está em andamento".into(),
        )),
    })
}

/// Guarda o que não muda se o pedido for repetido: sucesso e recusa da SEFAZ ou do XSD (a
/// nota existe). Os demais erros soltam a chave, para o pedido corrigido poder usá-la.
async fn guardar(pool: &SqlitePool, chave: &str, resultado: &Resultado) -> Result<(), sqlx::Error> {
    let (status, corpo) = match resultado {
        Ok((status, corpo)) => (*status, corpo.clone()),
        Err(e) if e.status() == StatusCode::UNPROCESSABLE_ENTITY => (e.status(), e.problema()),
        Err(_) => {
            sqlx::query("DELETE FROM idempotencias WHERE chave = ?")
                .bind(chave)
                .execute(pool)
                .await?;
            return Ok(());
        }
    };
    sqlx::query("UPDATE idempotencias SET status_http = ?, resposta = ? WHERE chave = ?")
        .bind(status.as_u16())
        .bind(corpo.to_string())
        .bind(chave)
        .execute(pool)
        .await?;
    Ok(())
}

fn responder(resultado: Resultado) -> Response {
    match resultado {
        Ok((status, corpo)) => (status, Json(corpo)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// Repete a resposta gravada.
fn repetir(status: u16, texto: String) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let tipo = if status.is_client_error() {
        crate::erro::TIPO_PROBLEMA
    } else {
        "application/json"
    };
    let mut resposta = (status, texto).into_response();
    resposta
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(tipo));
    resposta
        .headers_mut()
        .insert("idempotent-replayed", HeaderValue::from_static("true"));
    resposta
}
