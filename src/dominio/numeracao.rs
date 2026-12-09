//! Numeração: reserva transacional do número na série.

use sqlx::{SqliteConnection, SqlitePool};

use crate::db::repositorio::cadastro::Registro;
use crate::db::repositorio::caixas::Caixa;
use crate::db::repositorio::emitentes::{Emitente, Serie};
use crate::db::repositorio::notas::Nota;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;

/// Série em que a nota sai: a pedida; a do caixa, se for do ambiente do emitente; ou a
/// primeira ativa do modelo. `503` se não houver nenhuma.
pub async fn serie_para(
    pool: &SqlitePool,
    emitente: &Registro<Emitente>,
    modelo: Modelo,
    caixa: Option<&Caixa>,
    pedida: Option<i64>,
) -> Result<Serie, ErroApi> {
    let ambiente = emitente.dados.ambiente;
    if let Some(numero) = pedida {
        let serie: Option<Serie> = sqlx::query_as(
            "SELECT * FROM series WHERE emitente_id = ? AND modelo = ? AND ambiente = ?
                 AND serie = ? AND ativo = 1",
        )
        .bind(emitente.id)
        .bind(modelo)
        .bind(ambiente)
        .bind(numero)
        .fetch_optional(pool)
        .await?;
        return serie.ok_or_else(|| {
            ErroApi::campo(
                "serie",
                format!("o emitente não tem a série {numero} de {modelo} ativa em {ambiente}"),
            )
        });
    }
    let do_caixa = caixa.and_then(|c| match modelo {
        Modelo::Nfce => c.serie_nfce_id,
        Modelo::Nfe => c.serie_nfe_id,
        Modelo::Nfse => None,
    });
    let serie: Option<Serie> = sqlx::query_as(
        "SELECT * FROM series WHERE emitente_id = ?1 AND modelo = ?2 AND ambiente = ?3 AND ativo = 1
         ORDER BY id IS ?4 DESC, serie LIMIT 1",
    )
    .bind(emitente.id)
    .bind(modelo)
    .bind(ambiente)
    .bind(do_caixa)
    .fetch_optional(pool)
    .await?;
    serie.ok_or_else(|| {
        ErroApi::Indisponivel(format!(
            "o emitente não tem série de {modelo} ativa em {ambiente}"
        ))
    })
}

/// Reserva o próximo número da série de uma nota já emitida.
pub async fn reservar_na_serie_de(
    conexao: &mut SqliteConnection,
    nota: &Nota,
) -> Result<i64, ErroApi> {
    let serie: i64 = sqlx::query_scalar(
        "SELECT id FROM series WHERE emitente_id = ? AND modelo = ? AND ambiente = ?
             AND serie = ?",
    )
    .bind(nota.emitente_id)
    .bind(nota.modelo)
    .bind(nota.ambiente)
    .bind(nota.serie)
    .fetch_one(&mut *conexao)
    .await?;
    reservar(conexao, serie).await
}

/// Reserva o próximo número da série, dentro da transação que grava a nota: se ela for
/// desfeita, o número volta.
pub async fn reservar(conexao: &mut SqliteConnection, serie_id: i64) -> Result<i64, ErroApi> {
    sqlx::query_scalar(
        "UPDATE series SET proximo_numero = proximo_numero + 1 WHERE id = ? AND ativo = 1
         RETURNING proximo_numero - 1",
    )
    .bind(serie_id)
    .fetch_optional(conexao)
    .await?
    .ok_or_else(|| ErroApi::Conflito("a série foi desativada".into()))
}
