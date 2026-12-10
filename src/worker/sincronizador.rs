//! Sincronizador (plano §7.3): transmite as notas emitidas em contingência e as que ficaram
//! pelo caminho, das mais antigas para as mais novas, e cobra o prazo.

use std::collections::HashSet;

use crate::db::repositorio::alertas::{self as tabela, Severidade};
use crate::db::repositorio::contingencias::{self, TipoContingencia};
use crate::db::repositorio::notas::{self, Situacao};
use crate::db::tipos::Modelo;
use crate::dominio::emissao::{self, Envio};
use crate::dominio::{alertas, contexto, contingencia, nfse};
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;

/// Alerta de prazo de transmissão.
pub const ALERTA_PRAZO: &str = "prazo_contingencia";

/// Transmite o que dá para transmitir. Devolve quantas notas a SEFAZ respondeu.
pub async fn ciclo(estado: &AppState) -> Result<usize, ErroApi> {
    let pendentes = [Situacao::Criada, Situacao::Assinada, Situacao::Contingencia];
    let pendentes = notas::por_situacao(&estado.pool, &pendentes).await?;
    // Emitente e modelo em contingência, ou cuja SEFAZ não respondeu neste ciclo.
    let mut parados: HashSet<_> = contingencias::abertas(&estado.pool)
        .await?
        .iter()
        .filter(|c| c.tipo == TipoContingencia::Offline)
        .map(|c| (c.emitente_id, c.modelo))
        .collect();
    let mut respondidas = 0;
    for nota in pendentes {
        let quem = (nota.emitente_id, nota.modelo);
        if parados.contains(&quem) {
            continue;
        }
        match transmitir(estado, nota.id).await {
            Ok(Some(Envio::Respondido(_))) => respondidas += 1,
            Ok(Some(Envio::Falha(erro))) => {
                tracing::info!(nota = nota.id, %erro, "nota não transmitida");
                parados.insert(quem);
            }
            Ok(None) => {}
            Err(erro) => {
                tracing::warn!(nota = nota.id, %erro, "nota não transmitida");
                parados.insert(quem);
            }
        }
    }
    cobrar_prazo(estado).await?;
    Ok(respondidas)
}

/// Transmite uma nota pendente. `None` se ela está em processamento por outro caminho ou já
/// foi resolvida.
pub async fn transmitir(estado: &AppState, id: i64) -> Result<Option<Envio>, ErroApi> {
    let Some(_trava) = estado.travas.tentar(Trava::Nota(id)) else {
        return Ok(None);
    };
    let nota = notas::nota(&estado.pool, id).await?;
    match nota.situacao {
        Situacao::Criada => {
            emissao::retomar(estado, &nota).await?;
            let nota = notas::nota(&estado.pool, id).await?;
            Ok(Some(Envio::Respondido(nota.situacao)))
        }
        Situacao::Assinada if nota.modelo == Modelo::Nfse => {
            nfse::transmitir_pendente(estado, &nota).await.map(Some)
        }
        Situacao::Assinada | Situacao::Contingencia => {
            let ctx = contexto::da_nota(estado, &nota).await?;
            let xml = emissao::xml_assinado(estado, &ctx, &nota).await?;
            emissao::transmitir(estado, &ctx, id, &xml).await.map(Some)
        }
        _ => Ok(None),
    }
}

/// Alerta quando a nota em contingência mais antiga passa da metade (aviso) ou de 80%
/// (crítico) do prazo de transmissão.
async fn cobrar_prazo(estado: &AppState) -> Result<(), ErroApi> {
    let notas = notas::por_situacao(&estado.pool, &[Situacao::Contingencia]).await?;
    let Some(antiga) = notas.iter().min_by_key(|n| n.data_emissao) else {
        return tabela::resolver_tipo(&estado.pool, ALERTA_PRAZO, None).await;
    };
    let vence = contingencia::prazo(estado, antiga);
    let agora = Instante(estado.agora());
    let total = (vence.0 - antiga.data_emissao.0).num_seconds();
    let passou = (agora.0 - antiga.data_emissao.0).num_seconds();
    let severidade = if passou * 10 >= total * 8 {
        Severidade::Critico
    } else if passou * 2 >= total {
        Severidade::Aviso
    } else {
        return Ok(());
    };
    let mensagem = format!(
        "{} nota(s) em contingência por transmitir; o prazo da mais antiga ({}/{}) é {}",
        notas.len(),
        antiga.serie,
        antiga.numero,
        vence.local().format("%d/%m/%Y %H:%M"),
    );
    alertas::abrir(estado, ALERTA_PRAZO, severidade, None, mensagem).await;
    Ok(())
}
