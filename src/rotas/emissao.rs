//! Rotas que emitem nota: venda com finalização, finalizar, emissão avulsa e reemissão
//! (`docs/endpoints.md` §8, §9 e §14). Todas aceitam `Idempotency-Key`.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::extrair::{Corpo, de_json};
use super::idempotencia::{self, Resultado};
use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::caixas::Caixa;
use crate::db::repositorio::emitentes;
use crate::db::repositorio::notas::{self, Nota, Situacao};
use crate::db::repositorio::vendas::{self, EstadoVenda, NovaVenda, VendaCompleta};
use crate::db::tipos::Modelo;
use crate::dominio::avulsa::{self, PedidoNfce};
use crate::dominio::configuracoes::FormatoCupom;
use crate::dominio::nfe::{self as dominio_nfe, OpcoesDaVenda};
use crate::dominio::nfse as dominio_nfse;
use crate::dominio::reemissao::{self, Reemissao};
use crate::dominio::{contingencia, documentos, emissao, montagem, numeracao};
use crate::erro::ErroApi;
use crate::estado::{AppState, Trava};
use crate::tempo::Instante;

/// Rotas (o roteador limita quantas rodam ao mesmo tempo).
pub fn rotas() -> Router<AppState> {
    Router::new()
        .route("/v1/vendas", post(criar_venda))
        .route("/v1/vendas/{id}/finalizar", post(finalizar))
        .route("/v1/nfce", post(nfce))
        .route("/v1/nfe", post(avulsa_nfe))
        .route("/v1/nfse", post(nfse))
        .route("/v1/notas/{id}/reemitir", post(reemitir))
}

/// Documento a emitir ao fechar a venda.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Emitir {
    /// NFC-e.
    #[default]
    Nfce,
    /// NF-e.
    Nfe,
    /// Nada.
    Nenhum,
}

/// Opções da emissão (campos que acompanham o pedido).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Opcoes {
    /// Documento.
    #[serde(default)]
    pub emitir: Emitir,
    /// Forma do cupom na resposta.
    #[serde(default)]
    pub cupom: Option<FormatoCupom>,
    /// Colunas do cupom.
    #[serde(default)]
    pub colunas: Option<i64>,
    /// Colunas da fonte condensada.
    #[serde(default)]
    pub colunas_condensado: Option<i64>,
}

/// Campos de [`Opcoes`] no corpo do pedido.
const CAMPOS_DAS_OPCOES: [&str; 4] = ["emitir", "cupom", "colunas", "colunas_condensado"];

/// Campos de [`OpcoesDaVenda`] no corpo do pedido.
const CAMPOS_DA_NFE: [&str; 2] = ["destinatario", "endereco_id"];

/// Separa alguns campos do resto do corpo.
fn separar<T: DeserializeOwned>(corpo: &mut Value, campos: &[&str]) -> Result<T, ErroApi> {
    let mut separados = serde_json::Map::new();
    if let Some(objeto) = corpo.as_object_mut() {
        for campo in campos {
            if let Some(v) = objeto.remove(*campo) {
                separados.insert((*campo).into(), v);
            }
        }
    }
    de_json(Value::Object(separados))
}

impl Opcoes {
    /// Separa as opções do resto do corpo.
    fn separar(corpo: &mut Value) -> Result<Self, ErroApi> {
        separar(corpo, &CAMPOS_DAS_OPCOES)
    }
}

// ───────────────────────────── resposta ─────────────────────────────

/// Resposta de uma emissão, conforme a situação da nota: `201` autorizada ou em contingência,
/// `422` recusada, `202` pendente.
pub async fn responder(
    estado: &AppState,
    nota_id: i64,
    opcoes: &Opcoes,
) -> Result<(StatusCode, Value), ErroApi> {
    let nota = notas::nota(&estado.pool, nota_id).await?;
    let status = match nota.situacao {
        Situacao::Autorizada | Situacao::Contingencia => StatusCode::CREATED,
        Situacao::Rejeitada | Situacao::Denegada => {
            return Err(ErroApi::Rejeicao {
                nota_id: Some(nota_id),
                cstat: nota.cstat,
                motivo: nota.motivo.unwrap_or_default(),
            });
        }
        _ => StatusCode::ACCEPTED,
    };
    let mut corpo = json!({ "nota": &nota });
    if let Some(id) = nota.venda_id {
        corpo["venda"] = serde_json::to_value(vendas::venda(&estado.pool, id).await?)?;
    }
    if let Some(resumo) = contingencia::resumo(estado, &nota).await? {
        corpo["contingencia"] = serde_json::to_value(resumo)?;
    }
    if status == StatusCode::CREATED
        && let Some(cupom) = cupom_da_resposta(estado, &nota, opcoes).await?
    {
        corpo["cupom"] = cupom;
    }
    Ok((status, corpo))
}

async fn cupom_da_resposta(
    estado: &AppState,
    nota: &Nota,
    opcoes: &Opcoes,
) -> Result<Option<Value>, ErroApi> {
    if nota.modelo != Modelo::Nfce {
        return Ok(None);
    }
    let formato = opcoes
        .cupom
        .unwrap_or(estado.configuracoes().cupom_formato_resposta);
    let largura = documentos::largura(
        estado,
        nota.caixa_id,
        opcoes.colunas,
        opcoes.colunas_condensado,
    )
    .await?;
    documentos::cupom(estado, nota, formato, largura).await
}

/// Confere as opções antes de emitir: um erro nelas não pode aparecer depois da nota.
async fn conferir_opcoes(
    estado: &AppState,
    opcoes: &Opcoes,
    caixa_id: Option<i64>,
) -> Result<(), ErroApi> {
    documentos::largura(estado, caixa_id, opcoes.colunas, opcoes.colunas_condensado).await?;
    Ok(())
}

/// Resposta de um pedido que já gerou nota (o processo caiu antes de responder).
async fn ja_emitida(
    estado: &AppState,
    chave: Option<&String>,
    opcoes: &Opcoes,
) -> Result<Option<(StatusCode, Value)>, ErroApi> {
    let Some(chave) = chave else {
        return Ok(None);
    };
    match notas::por_idempotencia(&estado.pool, chave).await? {
        Some(nota) => responder(estado, nota.id, opcoes).await.map(Some),
        None => Ok(None),
    }
}

// ───────────────────────────── vendas ─────────────────────────────

/// `POST /v1/vendas`: cria a venda; com `finalizar`, fecha, emite e devolve o cupom.
pub async fn criar_venda(
    State(estado): State<AppState>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let pedido = corpo.clone();
    let e = estado.clone();
    idempotencia::executar(
        &estado,
        &cabecalhos,
        "POST /v1/vendas".into(),
        &corpo,
        move |chave| async move { criar_e_finalizar(&e, pedido, chave).await },
    )
    .await
}

async fn criar_e_finalizar(
    estado: &AppState,
    mut pedido: Value,
    chave: Option<String>,
) -> Resultado {
    let opcoes = Opcoes::separar(&mut pedido)?;
    let finalizar = match pedido.as_object_mut().and_then(|o| o.remove("finalizar")) {
        None => false,
        Some(Value::Bool(b)) => b,
        Some(_) => return Err(ErroApi::campo("finalizar", "use true ou false")),
    };
    if let Some(resposta) = ja_emitida(estado, chave.as_ref(), &opcoes).await? {
        return Ok(resposta);
    }
    let nfe = if finalizar && opcoes.emitir == Emitir::Nfe {
        separar(&mut pedido, &CAMPOS_DA_NFE)?
    } else {
        OpcoesDaVenda::default()
    };
    let nova: NovaVenda = de_json(pedido)?;
    conferir_opcoes(estado, &opcoes, Some(nova.caixa_id)).await?;
    if let Some(r) = &nova.referencia_externa
        && let Some(v) = vendas::por_referencia(&estado.pool, r.trim()).await?
    {
        return repetida(estado, &v, finalizar, &opcoes).await;
    }
    let id = vendas::criar(estado, nova).await?;
    if !finalizar {
        let venda = vendas::completa(&estado.pool, id).await?;
        return Ok((StatusCode::CREATED, serde_json::to_value(venda)?));
    }
    let resultado = finalizar_venda(estado, id, &opcoes, &nfe, chave).await;
    // Recusada antes de existir nota: a venda desta chamada é desfeita (o pedido corrigido
    // cria outra).
    if resultado.is_err() && notas::da_venda(&estado.pool, id).await?.is_empty() {
        vendas::desfazer(&estado.pool, id).await?;
    }
    resultado
}

/// Pedido com a `referencia_externa` de uma venda que já existe: se ela já tem nota, devolve
/// a nota (o PDV repetiu o pedido); senão, conflito.
async fn repetida(
    estado: &AppState,
    venda: &vendas::Venda,
    finalizar: bool,
    opcoes: &Opcoes,
) -> Resultado {
    if finalizar
        && venda.estado == EstadoVenda::Finalizada
        && let Some(nota) = notas::da_venda(&estado.pool, venda.id).await?.last()
    {
        return responder(estado, nota.id, opcoes).await;
    }
    Err(ErroApi::Conflito(format!(
        "já existe a venda {} ({}) com esta referencia_externa",
        venda.id, venda.estado
    )))
}

async fn finalizar(
    State(estado): State<AppState>,
    Path(id): Path<i64>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let mut pedido = corpo.clone();
    let e = estado.clone();
    idempotencia::executar(
        &estado,
        &cabecalhos,
        format!("POST /v1/vendas/{id}/finalizar"),
        &corpo,
        move |chave| async move {
            let opcoes = Opcoes::separar(&mut pedido)?;
            if let Some(resposta) = ja_emitida(&e, chave.as_ref(), &opcoes).await? {
                return Ok(resposta);
            }
            let nfe: OpcoesDaVenda = de_json(pedido)?;
            finalizar_venda(&e, id, &opcoes, &nfe, chave).await
        },
    )
    .await
}

/// Fecha a venda e emite a nota.
async fn finalizar_venda(
    estado: &AppState,
    id: i64,
    opcoes: &Opcoes,
    nfe: &OpcoesDaVenda,
    chave: Option<String>,
) -> Resultado {
    let _trava = estado
        .travas
        .tentar(Trava::Venda(id))
        .ok_or_else(|| ErroApi::Ocupado(format!("a venda {id} já está sendo finalizada")))?;
    let v = vendas::completa(&estado.pool, id).await?;
    if v.venda.estado == EstadoVenda::Cancelada {
        return Err(ErroApi::Conflito(format!("a venda {id} está cancelada")));
    }
    if let Some(nota) = notas::da_venda(&estado.pool, id)
        .await?
        .iter()
        .find(|n| !n.situacao.sem_efeito())
    {
        return Err(ErroApi::Conflito(format!(
            "a venda {id} já tem a nota {} ({})",
            nota.id, nota.situacao
        )));
    }
    vendas::conferir_fechamento(&v)?;
    conferir_opcoes(estado, opcoes, Some(v.venda.caixa_id)).await?;
    match opcoes.emitir {
        Emitir::Nenhum => sem_nota(estado, id).await,
        Emitir::Nfce => {
            let nota = emitir_nfce(estado, &v, chave).await?;
            responder(estado, nota, opcoes).await
        }
        Emitir::Nfe => {
            let nota = dominio_nfe::emitir_da_venda(estado, &v, nfe, chave).await?;
            responder(estado, nota, opcoes).await
        }
    }
}

async fn sem_nota(estado: &AppState, id: i64) -> Resultado {
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    vendas::finalizar(&mut tx, id, Instante(estado.agora())).await?;
    tx.commit().await?;
    let venda = vendas::venda(&estado.pool, id).await?;
    Ok((StatusCode::OK, json!({ "venda": venda })))
}

async fn emitir_nfce(
    estado: &AppState,
    v: &VendaCompleta,
    idempotencia: Option<String>,
) -> Result<i64, ErroApi> {
    let caixa: Registro<Caixa> = buscar(&estado.pool, v.venda.caixa_id).await?;
    let emitente = emitentes::do_pedido(&estado.pool, Some(caixa.dados.emitente_id)).await?;
    let serie = numeracao::serie_para(
        &estado.pool,
        &emitente,
        Modelo::Nfce,
        Some(&caixa.dados),
        None,
    )
    .await?;
    let montada = montagem::nfce_da_venda(estado, &emitente, v).await?;
    emissao::emitir(
        estado,
        emissao::Pedido {
            emitente,
            serie,
            montada,
            venda_id: Some(v.venda.id),
            caixa_id: Some(caixa.id),
            idempotencia,
        },
    )
    .await
}

// ───────────────────────────── reemissão ─────────────────────────────

async fn reemitir(
    State(estado): State<AppState>,
    Path(id): Path<i64>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let mut pedido = corpo.clone();
    let e = estado.clone();
    idempotencia::executar(
        &estado,
        &cabecalhos,
        format!("POST /v1/notas/{id}/reemitir"),
        &corpo,
        move |_| async move {
            let opcoes = Opcoes::separar(&mut pedido)?;
            let pedido: Reemissao = de_json(pedido)?;
            let nota = notas::nota(&e.pool, id).await?;
            conferir_opcoes(&e, &opcoes, nota.caixa_id).await?;
            let id = reemissao::reemitir(&e, id, pedido).await?;
            responder(&e, id, &opcoes).await
        },
    )
    .await
}

// ───────────────────────────── avulsa ─────────────────────────────

async fn nfce(
    State(estado): State<AppState>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let mut pedido = corpo.clone();
    let e = estado.clone();
    idempotencia::executar(
        &estado,
        &cabecalhos,
        "POST /v1/nfce".into(),
        &corpo,
        move |chave| async move {
            let opcoes = Opcoes::separar(&mut pedido)?;
            if let Some(resposta) = ja_emitida(&e, chave.as_ref(), &opcoes).await? {
                return Ok(resposta);
            }
            let pedido: PedidoNfce = de_json(pedido)?;
            conferir_opcoes(&e, &opcoes, pedido.caixa_id).await?;
            let nota = avulsa::emitir_nfce(&e, pedido, chave).await?;
            responder(&e, nota, &opcoes).await
        },
    )
    .await
}

async fn avulsa_nfe(
    State(estado): State<AppState>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let pedido = corpo.clone();
    let e = estado.clone();
    idempotencia::executar(
        &estado,
        &cabecalhos,
        "POST /v1/nfe".into(),
        &corpo,
        move |chave| async move {
            let opcoes = Opcoes::default();
            if let Some(resposta) = ja_emitida(&e, chave.as_ref(), &opcoes).await? {
                return Ok(resposta);
            }
            let nota = dominio_nfe::emitir(&e, de_json(pedido)?, chave).await?;
            responder(&e, nota, &opcoes).await
        },
    )
    .await
}

async fn nfse(
    State(estado): State<AppState>,
    cabecalhos: HeaderMap,
    Corpo(corpo): Corpo<Value>,
) -> Response {
    let pedido = corpo.clone();
    let e = estado.clone();
    idempotencia::executar(
        &estado,
        &cabecalhos,
        "POST /v1/nfse".into(),
        &corpo,
        move |chave| async move {
            let opcoes = Opcoes::default();
            if let Some(resposta) = ja_emitida(&e, chave.as_ref(), &opcoes).await? {
                return Ok(resposta);
            }
            let nota = dominio_nfse::emitir(&e, de_json(pedido)?, chave).await?;
            responder(&e, nota, &opcoes).await
        },
    )
    .await
}
