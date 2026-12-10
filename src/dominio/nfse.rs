//! NFS-e Padrão Nacional (plano §7.13): emissão (DPS), reconciliação e cancelamento na Sefin Nacional.
//!
//! O *snapshot* da nota é a DPS. O número da nota é o da DPS; o da NFS-e, que a Sefin dá, vem
//! no motivo, e a chave (50 dígitos) só existe depois de autorizada.

use dfe::assinatura::xmldsig;
use dfe::comum::{Cnpj, CodigoIbge, Cpf, Data, DataHora, Documento, Nbs, Percentual, Valor};
use dfe::comunicacao::rest::MensagemNfse;
use dfe::entidade::dps::{
    CodigoServicoNfse, ComplementoNfse, DeducaoNfse, Dps, EmitenteDps, EnderecoNfse, IbsCbsDps,
    IdentificacaoNfse, LocalEnderecoNfse, LocalPrestacao, PessoaNfse, PrestadorNfse, RegimeNfse,
    ServicoNfse, SubstituicaoNfse, TotalTributosNfse, TributacaoFederal, TributacaoMunicipal,
    ValoresDps,
};
use dfe::entidade::evento_nfse::{DetalheEventoNfse, PedidoEventoNfse};
use dfe::layout::nfse_v1::escrever_dps;
use dfe::layout::nfse_v1::ler::NfseLida;
use dfe::operacao::{Contexto, RetornoEventoNfse, RetornoNfse};
use dfe::validacao::{Esquema, validar};
use serde::Deserialize;
use serde_json::Value;
use sqlx::SqliteConnection;

use super::contexto::{self, NOTA};
use super::emissao::{self, Envio};
use super::reconciliacao::{Consulta, NaSefaz};
use super::{montagem, notificacoes, numeracao};
use crate::db::escala::Escala4;
use crate::db::repositorio::cadastro::{Registro, buscar, mesclar, procurar};
use crate::db::repositorio::clientes::{self, Cliente, Endereco};
use crate::db::repositorio::emitentes::{self, Emitente};
use crate::db::repositorio::eventos::{self, EventoFiscal, Resultado, SituacaoEvento};
use crate::db::repositorio::notas::{self, Dono, Mudanca, Nota, NovaNota, Situacao, TipoXml};
use crate::db::repositorio::produtos::Servico;
use crate::db::repositorio::tarefas::Desfecho;
use crate::db::repositorio::validacao::Erros;
use crate::db::tipos::{Modelo, Regime, TipoPessoa};
use crate::erro::ErroApi;
use crate::estado::{AppState, Estado, Trava};
use crate::rotas::extrair::de_json;
use crate::tempo::Instante;

/// Tomador com os dados no pedido, sem cadastro.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TomadorAvulso {
    /// CPF ou CNPJ.
    pub documento: String,
    /// Nome ou razão social.
    pub nome: String,
    /// Inscrição municipal.
    #[serde(default)]
    pub im: Option<String>,
    /// E-mail.
    #[serde(default)]
    pub email: Option<String>,
    /// Telefone.
    #[serde(default)]
    pub telefone: Option<String>,
    /// Endereço.
    #[serde(default)]
    pub endereco: Option<Endereco>,
}

/// Pedido de NFS-e.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PedidoNfse {
    /// Emitente (padrão: o único ativo).
    #[serde(default)]
    pub emitente_id: Option<i64>,
    /// Série da DPS (padrão: a primeira ativa).
    #[serde(default)]
    pub serie: Option<i64>,
    /// Cliente cadastrado.
    #[serde(default)]
    pub cliente_id: Option<i64>,
    /// Endereço do cliente (padrão: o principal).
    #[serde(default)]
    pub endereco_id: Option<i64>,
    /// Tomador sem cadastro (sem nenhum dos dois, a nota sai sem tomador).
    #[serde(default)]
    pub tomador: Option<TomadorAvulso>,
    /// Serviço cadastrado.
    pub servico_id: i64,
    /// Valor do serviço (padrão: o preço do cadastro).
    #[serde(default)]
    pub valor: Option<Escala4>,
    /// Descrição (padrão: a do cadastro).
    #[serde(default)]
    pub descricao: Option<String>,
    /// Competência (padrão: hoje).
    #[serde(default)]
    pub competencia: Option<Data>,
    /// Código IBGE do município da prestação (padrão: o do emitente).
    #[serde(default)]
    pub municipio_prestacao: Option<i64>,
    /// Desconto incondicionado.
    #[serde(default)]
    pub desconto_incondicionado: Escala4,
    /// Desconto condicionado.
    #[serde(default)]
    pub desconto_condicionado: Escala4,
    /// `tribISSQN` (padrão: 1, operação tributável).
    #[serde(default)]
    pub tributacao_iss: Option<u8>,
    /// Alíquota do ISS (padrão: a do cadastro).
    #[serde(default)]
    pub iss_aliquota: Option<Escala4>,
    /// ISS retido pelo tomador? (padrão: o do cadastro)
    #[serde(default)]
    pub iss_retido: Option<bool>,
    /// `regEspTrib` (padrão: 0, nenhum).
    #[serde(default)]
    pub regime_especial: Option<u8>,
    /// Deduções (entidade da DFe-Lib).
    #[serde(default)]
    pub deducao: Option<DeducaoNfse>,
    /// Tributos federais (entidade da DFe-Lib).
    #[serde(default)]
    pub federal: Option<TributacaoFederal>,
    /// Total aproximado dos tributos (entidade da DFe-Lib; padrão: não informado).
    #[serde(default)]
    pub total_tributos: Option<TotalTributosNfse>,
    /// IBS e CBS (entidade da DFe-Lib).
    #[serde(default)]
    pub ibs_cbs: Option<IbsCbsDps>,
    /// Nota que esta substitui (entidade da DFe-Lib).
    #[serde(default)]
    pub substituicao: Option<SubstituicaoNfse>,
    /// Informações complementares.
    #[serde(default)]
    pub informacoes: Option<String>,
}

fn interno(e: impl std::fmt::Display) -> ErroApi {
    ErroApi::Interno(e.to_string())
}

// ───────────────────────────── montagem ─────────────────────────────

/// CPF ou CNPJ na DPS.
fn identificacao(documento: &str) -> Option<IdentificacaoNfse> {
    match Documento::analisar(documento) {
        Ok(Documento::Cnpj(c)) => Some(IdentificacaoNfse::Cnpj(c)),
        Ok(Documento::Cpf(c)) => Some(IdentificacaoNfse::Cpf(c)),
        _ => None,
    }
}

/// Tomador do pedido.
async fn tomador(estado: &AppState, pedido: &PedidoNfse) -> Result<Option<PessoaNfse>, ErroApi> {
    match (pedido.cliente_id, &pedido.tomador) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(ErroApi::campo(
            "tomador",
            "informe cliente_id ou tomador, não os dois",
        )),
        (Some(id), None) => {
            let cliente = procurar::<Cliente>(&estado.pool, id)
                .await?
                .ok_or_else(|| ErroApi::campo("cliente_id", format!("{id} não existe")))?
                .dados;
            if cliente.tipo == TipoPessoa::Estrangeiro {
                return Err(ErroApi::campo(
                    "cliente_id",
                    "NFS-e para estrangeiro ainda não é emitida por aqui",
                ));
            }
            let enderecos = clientes::enderecos(&estado.pool, id).await?;
            let endereco = match pedido.endereco_id {
                Some(e) => Some(
                    enderecos
                        .into_iter()
                        .find(|x| x.id == e)
                        .ok_or_else(|| ErroApi::campo("endereco_id", "não é deste cliente"))?,
                ),
                None => enderecos.into_iter().next(),
            };
            let avulso = TomadorAvulso {
                documento: cliente.documento.unwrap_or_default(),
                nome: cliente.nome,
                im: cliente.im,
                email: cliente.email,
                telefone: cliente.telefone,
                endereco: endereco.map(|e| e.dados),
            };
            pessoa(estado, "cliente.", avulso).await.map(Some)
        }
        (None, Some(t)) => pessoa(estado, "tomador.", t.clone()).await.map(Some),
    }
}

async fn pessoa(
    estado: &AppState,
    prefixo: &str,
    mut t: TomadorAvulso,
) -> Result<PessoaNfse, ErroApi> {
    let campo = |nome: &str| format!("{prefixo}{nome}");
    let mut e = Erros::new();
    e.texto(&campo("nome"), &mut t.nome, 150);
    e.opcional(&campo("im"), &mut t.im, 15);
    e.opcional(&campo("email"), &mut t.email, 80);
    e.digitos(
        &campo("telefone"),
        &mut t.telefone,
        &[8, 9, 10, 11, 12, 13, 14],
    );
    let identificacao = identificacao(&t.documento);
    e.exigir(
        identificacao.is_some(),
        &campo("documento"),
        "informe um CPF ou CNPJ válido",
    );
    e.concluir()?;
    let endereco = match t.endereco {
        Some(mut x) => {
            x.validar(estado)
                .await
                .map_err(|erro| erro.com_prefixo(&campo("endereco.")))?;
            let municipio = municipio(x.municipio_codigo).ok_or_else(|| {
                ErroApi::campo(campo("endereco.municipio_codigo"), "código inválido")
            })?;
            let cep = x
                .cep
                .ok_or_else(|| ErroApi::campo(campo("endereco.cep"), "obrigatório na NFS-e"))?;
            Some(EnderecoNfse {
                local: LocalEnderecoNfse::Nacional { municipio, cep },
                logradouro: x.logradouro,
                numero: x.numero,
                complemento: x.complemento,
                bairro: x.bairro,
            })
        }
        None => None,
    };
    Ok(PessoaNfse {
        identificacao: identificacao
            .ok_or_else(|| ErroApi::campo(campo("documento"), "obrigatório"))?,
        caepf: None,
        im: t.im,
        nome: t.nome,
        endereco,
        telefone: t.telefone,
        email: t.email,
    })
}

fn municipio(codigo: i64) -> Option<CodigoIbge> {
    u32::try_from(codigo)
        .ok()
        .and_then(|c| CodigoIbge::new(c).ok())
        .filter(|c| c.municipio())
}

/// Regime na NFS-e, pelo CRT do emitente.
fn regime(e: &Emitente, especial: Option<u8>) -> RegimeNfse {
    let (simples_nacional, apuracao_simples) = match e.regime {
        Regime::Normal => (1, None),
        Regime::Mei => (2, None),
        // Tributos federais e ISS pelo Simples.
        Regime::Simples => (3, Some(1)),
        // Acima do sublimite, o ISS é recolhido por fora.
        Regime::SimplesExcesso => (3, Some(2)),
    };
    RegimeNfse {
        simples_nacional,
        apuracao_simples,
        especial: especial.unwrap_or(0),
    }
}

/// Agora, no fuso do emitente.
async fn agora(estado: &AppState, e: &Emitente) -> Result<DataHora, ErroApi> {
    let da_lib = montagem::emitente(estado, e).await?;
    Ok(DataHora::new(
        montagem::agora_do_emitente(estado, &da_lib).await?,
    ))
}

async fn montar(
    estado: &AppState,
    emitente: &Emitente,
    serie: i64,
    pedido: PedidoNfse,
) -> Result<(Dps, Servico), ErroApi> {
    let servico = procurar::<Servico>(&estado.pool, pedido.servico_id)
        .await?
        .ok_or_else(|| ErroApi::campo("servico_id", format!("{} não existe", pedido.servico_id)))?
        .dados;
    let tomador = tomador(estado, &pedido).await?;
    let mut e = Erros::new();
    let valor = pedido.valor.unwrap_or(servico.preco);
    e.exigir(valor > Escala4::ZERO, "valor", "precisa ser maior que zero");
    for (campo, v) in [
        ("desconto_incondicionado", pedido.desconto_incondicionado),
        ("desconto_condicionado", pedido.desconto_condicionado),
        ("iss_aliquota", pedido.iss_aliquota.unwrap_or_default()),
    ] {
        e.exigir(v >= Escala4::ZERO, campo, "não pode ser negativo");
    }
    let mut descricao = pedido
        .descricao
        .unwrap_or_else(|| servico.descricao.clone());
    e.texto("descricao", &mut descricao, 2_000);
    let do_emitente = municipio(emitente.municipio_codigo);
    let prestacao = match pedido.municipio_prestacao {
        Some(m) => municipio(m),
        None => do_emitente,
    };
    e.exigir(
        prestacao.is_some(),
        "municipio_prestacao",
        "código IBGE de 7 dígitos",
    );
    let nbs = match &servico.nbs {
        Some(n) => e.conferir("servico.nbs", Nbs::novo(n)),
        None => None,
    };
    let prestador = identificacao(&emitente.documento);
    e.exigir(
        prestador.is_some(),
        "emitente.documento",
        "precisa de CPF ou CNPJ",
    );
    e.concluir()?;
    let (Some(municipio_emissor), Some(prestacao), Some(prestador)) =
        (do_emitente, prestacao, prestador)
    else {
        return Err(ErroApi::campo("emitente", "cadastro incompleto"));
    };
    let data_emissao = agora(estado, emitente).await?;
    let positivo = |v: Escala4| (v > Escala4::ZERO).then(|| montagem::valor(v));
    let aliquota = pedido.iss_aliquota.or(servico.iss_aliquota);
    let retido = pedido.iss_retido.unwrap_or(servico.iss_retido);
    let dps = Dps {
        serie: serie.to_string(),
        numero: 1,
        data_emissao,
        competencia: pedido.competencia.unwrap_or_else(|| data_emissao.data()),
        emitente: EmitenteDps::Prestador,
        motivo_emissao: None,
        chave_rejeitada: None,
        municipio_emissor,
        substituicao: pedido.substituicao,
        // Nome e endereço do prestador são os do cadastro da Sefin.
        prestador: PrestadorNfse {
            identificacao: prestador,
            caepf: None,
            im: emitente.im.clone(),
            nome: None,
            endereco: None,
            telefone: None,
            email: None,
            regime: regime(emitente, pedido.regime_especial),
        },
        tomador,
        intermediario: None,
        servico: ServicoNfse {
            local: LocalPrestacao::Municipio(prestacao),
            codigo: CodigoServicoNfse {
                tributacao_nacional: servico.codigo_tributacao_nacional.clone(),
                tributacao_municipal: servico.codigo_tributacao_municipal.clone(),
                descricao,
                nbs,
                interno: Some(servico.codigo.clone()),
            },
            comercio_exterior: None,
            obra: None,
            evento: None,
            complemento: pedido.informacoes.map(|texto| ComplementoNfse {
                texto: Some(texto),
                ..ComplementoNfse::default()
            }),
        },
        valores: ValoresDps {
            servico: montagem::valor(valor),
            recebido: None,
            desconto_incondicionado: positivo(pedido.desconto_incondicionado),
            desconto_condicionado: positivo(pedido.desconto_condicionado),
            deducao: pedido.deducao,
            municipal: TributacaoMunicipal {
                tributacao: pedido.tributacao_iss.unwrap_or(1),
                pais_resultado: None,
                imunidade: None,
                exigibilidade_suspensa: None,
                beneficio: None,
                retencao: if retido { 2 } else { 1 },
                aliquota: aliquota
                    .filter(|a| *a > Escala4::ZERO)
                    .map(|a| Percentual::new(a.para_decimal())),
            },
            federal: pedido.federal,
            total_tributos: pedido
                .total_tributos
                .unwrap_or(TotalTributosNfse::NaoInformado),
        },
        ibs_cbs: pedido.ibs_cbs,
    };
    Ok((dps, servico))
}

/// DPS assinada e válida no XSD.
fn assinar(ctx: &Contexto, dps: &Dps) -> Result<String, dfe::Erro> {
    let xml = escrever_dps(dps, ctx.ambiente, &ctx.versao_processo)?;
    let assinado = xmldsig::assinar(&xml, &dps.id()?, &ctx.certificado)?;
    validar(&assinado, Esquema::DPS)?;
    Ok(assinado)
}

/// O XML recusado pelo XSD antes de reservar o número é erro no pedido.
fn erro_do_pedido(erro: dfe::Erro) -> ErroApi {
    match erro {
        dfe::Erro::Xsd(erros) => {
            let mensagens: Vec<String> = erros.iter().map(ToString::to_string).collect();
            ErroApi::campo("dps", mensagens.join("; "))
        }
        outro => outro.into(),
    }
}

/// Valor da nota: o do serviço menos o desconto incondicionado.
fn valor_da_nota(dps: &Dps) -> Result<Escala4, ErroApi> {
    let desconto = dps.valores.desconto_incondicionado.unwrap_or(Valor::ZERO);
    let total = dps.valores.servico - desconto;
    Escala4::de_decimal(total.valor()).map_err(interno)
}

/// Documento e nome do tomador.
fn quem(dps: &Dps) -> (Option<String>, Option<String>) {
    let documento = dps.tomador.as_ref().and_then(|t| match &t.identificacao {
        IdentificacaoNfse::Cnpj(c) => Some(Cnpj::como_str(c).to_string()),
        IdentificacaoNfse::Cpf(c) => Some(Cpf::como_str(c).to_string()),
        _ => None,
    });
    (documento, dps.tomador.as_ref().map(|t| t.nome.clone()))
}

// ───────────────────────────── emissão ─────────────────────────────

/// Emite a NFS-e do pedido e devolve o id da nota.
pub async fn emitir(
    estado: &AppState,
    pedido: PedidoNfse,
    idempotencia: Option<String>,
) -> Result<i64, ErroApi> {
    let emitente = emitentes::do_pedido(&estado.pool, pedido.emitente_id).await?;
    let modelo = Modelo::Nfse;
    let serie = numeracao::serie_para(&estado.pool, &emitente, modelo, None, pedido.serie).await?;
    let (mut dps, servico) = montar(estado, &emitente.dados, serie.serie, pedido).await?;
    let ctx = contexto::obter(estado, emitente.id).await?;
    // Com um número qualquer: um erro aqui não consome numeração.
    assinar(&ctx, &dps).map_err(erro_do_pedido)?;

    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let numero = numeracao::reservar(&mut tx, serie.id).await?;
    dps.numero = u64::try_from(numero).map_err(interno)?;
    let valor_total = valor_da_nota(&dps)?;
    let (documento, nome) = quem(&dps);
    let id = notas::inserir(
        &mut tx,
        &NovaNota {
            emitente_id: emitente.id,
            venda_id: None,
            caixa_id: None,
            modelo,
            ambiente: emitente.dados.ambiente,
            serie: serie.serie,
            numero,
            data_emissao: Instante(dps.data_emissao.valor().to_utc()),
            destinatario_documento: documento.as_deref(),
            destinatario_nome: nome.as_deref(),
            valor_total,
            payload: &serde_json::to_string(&dps)?,
            idempotencia_chave: idempotencia.as_deref(),
        },
    )
    .await?;
    notas::gravar_servico(
        &mut tx,
        id,
        &servico.codigo,
        &servico.descricao,
        valor_total,
    )
    .await?;
    let _trava = estado.travas.tentar(Trava::Nota(id));
    tx.commit().await?;
    processar(estado, &ctx, id, &dps).await?;
    Ok(id)
}

/// Assina, grava e transmite uma DPS numerada.
async fn processar(
    estado: &AppState,
    ctx: &Contexto,
    id: i64,
    dps: &Dps,
) -> Result<Envio, ErroApi> {
    let xml = match assinar(ctx, dps) {
        Ok(xml) => xml,
        Err(erro) => return Err(emissao::rejeitar_localmente(estado, id, erro).await?),
    };
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let m = Mudanca::para(Situacao::Assinada);
    notas::transicionar(&mut tx, id, &[Situacao::Criada], &m).await?;
    notas::gravar_xml(&mut tx, Dono::Nota(id), TipoXml::Dps, &xml).await?;
    tx.commit().await?;
    transmitir(estado, ctx, id, dps).await
}

/// Envia a DPS de uma nota `assinada` e grava o resultado.
async fn transmitir(
    estado: &AppState,
    ctx: &Contexto,
    id: i64,
    dps: &Dps,
) -> Result<Envio, ErroApi> {
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let m = Mudanca::para(Situacao::Transmitindo);
    notas::transicionar(&mut tx, id, &[Situacao::Assinada], &m).await?;
    tx.commit().await?;
    let retorno = NOTA.scope(id, ctx.emitir_nfse(dps)).await;
    let de = [Situacao::Transmitindo];
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let envio = match retorno {
        Ok(RetornoNfse::Autorizada { nfse, alertas }) => {
            for a in alertas {
                tracing::warn!(nota = id, codigo = %a.codigo, "alerta da Sefin: {}", a.descricao);
            }
            gravar_autorizacao(&mut tx, id, &de, dps, &nfse).await?;
            Envio::Respondido(Situacao::Autorizada)
        }
        Ok(RetornoNfse::Rejeitada { erros, .. }) => {
            let motivo = juntar(&erros);
            // Já virou nota numa tentativa cuja resposta se perdeu: a consulta descobre.
            let para = if erros.iter().any(|e| e.codigo == DPS_JA_USADA) {
                Situacao::Incerta
            } else {
                Situacao::Rejeitada
            };
            let m = Mudanca::motivo(para, &motivo);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            Envio::Respondido(para)
        }
        Err(erro) => {
            let para = match &erro {
                dfe::Erro::Comunicacao(c) if !c.situacao_incerta() => Situacao::Assinada,
                dfe::Erro::Provedor(_) => Situacao::Assinada,
                _ => Situacao::Incerta,
            };
            let texto = erro.to_string();
            let m = Mudanca::para(para).detalhe(&texto);
            notas::transicionar(&mut tx, id, &de, &m).await?;
            match erro {
                dfe::Erro::Comunicacao(c) => Envio::Falha(c),
                outro => {
                    tx.commit().await?;
                    return Err(outro.into());
                }
            }
        }
    };
    tx.commit().await?;
    notificacoes::nota(estado, id).await;
    estado.sinais.reconciliador.notify_one();
    Ok(envio)
}

/// Código da Sefin: a DPS já gerou uma NFS-e.
const DPS_JA_USADA: &str = "E0014";

/// Mensagens da Sefin numa linha.
fn juntar(erros: &[MensagemNfse]) -> String {
    let textos: Vec<String> = erros
        .iter()
        .map(|e| match &e.complemento {
            Some(c) => format!("{}: {} ({c})", e.codigo, e.descricao),
            None => format!("{}: {}", e.codigo, e.descricao),
        })
        .collect();
    if textos.is_empty() {
        "recusada pela Sefin Nacional, sem dizer por quê".into()
    } else {
        textos.join("; ")
    }
}

/// Grava a NFS-e gerada. A nota que ela substitui, se houver, deixa de valer.
async fn gravar_autorizacao(
    conexao: &mut SqliteConnection,
    id: i64,
    de: &[Situacao],
    dps: &Dps,
    nfse: &NfseLida,
) -> Result<(), ErroApi> {
    let motivo = format!("NFS-e nº {}", nfse.numero);
    let m = Mudanca::sefaz(Situacao::Autorizada, nfse.status, &motivo);
    notas::transicionar(conexao, id, de, &m).await?;
    let data = Instante(nfse.processamento.valor().to_utc());
    notas::gravar_protocolo(conexao, id, Some(&nfse.numero_dfse), data).await?;
    notas::gravar_chave(conexao, id, &nfse.chave).await?;
    notas::gravar_xml(conexao, Dono::Nota(id), TipoXml::Nfse, &nfse.xml).await?;
    if let Some(s) = &dps.substituicao {
        let antiga: Option<i64> =
            sqlx::query_scalar("SELECT id FROM notas WHERE chave = ? AND situacao = 'autorizada'")
                .bind(&s.chave)
                .fetch_optional(&mut *conexao)
                .await?;
        if let Some(antiga) = antiga {
            let m = Mudanca::motivo(Situacao::Substituida, &motivo);
            notas::transicionar(conexao, antiga, &[Situacao::Autorizada], &m).await?;
            notas::gravar_substituta(conexao, antiga, id).await?;
        }
    }
    Ok(())
}

// ───────────────────────────── retomada e reemissão ─────────────────────────────

/// Transmite uma nota que ficou `assinada`.
pub async fn transmitir_pendente(estado: &AppState, nota: &Nota) -> Result<Envio, ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let dps: Dps = notas::payload(&estado.pool, nota.id).await?;
    transmitir(estado, &ctx, nota.id, &dps).await
}

/// Retoma uma nota `criada`, com a data de agora.
pub async fn retomar(estado: &AppState, nota: &Nota) -> Result<(), ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let emitente: Registro<Emitente> = buscar(&estado.pool, nota.emitente_id).await?;
    let mut dps: Dps = notas::payload(&estado.pool, nota.id).await?;
    dps.data_emissao = agora(estado, &emitente.dados).await?;
    let mut conexao = estado.pool.acquire().await?;
    regravar(&mut conexao, nota.id, &dps).await?;
    drop(conexao);
    processar(estado, &ctx, nota.id, &dps).await?;
    Ok(())
}

async fn regravar(conexao: &mut SqliteConnection, id: i64, dps: &Dps) -> Result<(), ErroApi> {
    let (documento, nome) = quem(dps);
    sqlx::query(
        "UPDATE notas SET payload = ?, data_emissao = ?, destinatario_documento = ?,
             destinatario_nome = ?, valor_total = ? WHERE id = ?",
    )
    .bind(serde_json::to_string(dps)?)
    .bind(Instante(dps.data_emissao.valor().to_utc()))
    .bind(documento)
    .bind(nome)
    .bind(valor_da_nota(dps)?)
    .bind(id)
    .execute(&mut *conexao)
    .await?;
    sqlx::query("UPDATE nota_itens SET valor_total = ? WHERE nota_id = ?")
        .bind(valor_da_nota(dps)?)
        .bind(id)
        .execute(conexao)
        .await?;
    Ok(())
}

/// Corrige e reemite uma NFS-e rejeitada (a nota já está travada por quem chama).
pub async fn reemitir(
    estado: &AppState,
    nota: &Nota,
    correcoes: Option<Value>,
) -> Result<(), ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let emitente: Registro<Emitente> = buscar(&estado.pool, nota.emitente_id).await?;
    let gravada: Dps = notas::payload(&estado.pool, nota.id).await?;
    let mut dps = gravada.clone();
    if let Some(correcoes) = correcoes {
        let mut json = serde_json::to_value(&gravada)?;
        mesclar(&mut json, correcoes);
        dps = de_json(json).map_err(|e| e.com_prefixo("correcoes."))?;
    }
    // O que identifica a DPS não muda.
    dps.serie = gravada.serie;
    dps.numero = gravada.numero;
    dps.municipio_emissor = gravada.municipio_emissor;
    dps.emitente = gravada.emitente;
    dps.prestador.identificacao = gravada.prestador.identificacao;
    dps.data_emissao = agora(estado, &emitente.dados).await?;
    assinar(&ctx, &dps).map_err(erro_do_pedido)?;
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    let m = Mudanca::para(Situacao::Criada).detalhe("reemissão");
    notas::transicionar(&mut tx, nota.id, &[Situacao::Rejeitada], &m).await?;
    regravar(&mut tx, nota.id, &dps).await?;
    tx.commit().await?;
    processar(estado, &ctx, nota.id, &dps).await?;
    Ok(())
}

// ───────────────────────────── reconciliação ─────────────────────────────

/// Procura na Sefin a NFS-e da DPS e a grava. `None` se a DPS não gerou nota.
async fn procurar_na_sefin(
    ctx: &Contexto,
    nota: &Nota,
    dps: &Dps,
) -> Result<Option<NfseLida>, dfe::Erro> {
    let Some(chave) = NOTA.scope(nota.id, ctx.consultar_dps(&dps.id()?)).await? else {
        return Ok(None);
    };
    NOTA.scope(nota.id, ctx.consultar_nfse(&chave)).await
}

/// Descobre o que aconteceu com uma NFS-e `incerta` (já travada por quem chama).
pub async fn reconciliar(estado: &AppState, nota: &Nota) -> Result<Desfecho, ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let dps: Dps = notas::payload(&estado.pool, nota.id).await?;
    let achada = match procurar_na_sefin(&ctx, nota, &dps).await {
        Ok(a) => a,
        Err(dfe::Erro::Comunicacao(erro)) => return Ok(Desfecho::Adiar(erro.to_string())),
        Err(outro) => return Err(outro.into()),
    };
    let incerta = [Situacao::Incerta];
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(nfse) = achada {
        gravar_autorizacao(&mut tx, nota.id, &incerta, &dps, &nfse).await?;
        tx.commit().await?;
        notificacoes::nota(estado, nota.id).await;
        return Ok(Desfecho::Concluida);
    }
    let m = Mudanca::para(Situacao::Assinada).detalhe("a DPS não gerou nota");
    notas::transicionar(&mut tx, nota.id, &incerta, &m).await?;
    tx.commit().await?;
    // A mesma DPS: reenviar não gera duas notas.
    Ok(match transmitir(estado, &ctx, nota.id, &dps).await? {
        Envio::Falha(erro)
            if notas::nota(&estado.pool, nota.id).await?.situacao == Situacao::Incerta =>
        {
            Desfecho::Adiar(erro.to_string())
        }
        _ => Desfecho::Concluida,
    })
}

/// Consulta a nota na Sefin, a pedido (já travada por quem chama).
pub async fn consultar(estado: &AppState, nota: &Nota) -> Result<Consulta, ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let dps: Dps = notas::payload(&estado.pool, nota.id).await?;
    let achada = procurar_na_sefin(&ctx, nota, &dps).await?;
    let sefaz = match &achada {
        Some(nfse) => NaSefaz {
            situacao: "autorizada",
            cstat: Some(nfse.status),
            motivo: Some(format!("NFS-e nº {}", nfse.numero)),
        },
        None => NaSefaz {
            situacao: "inexistente",
            cstat: None,
            motivo: Some("a DPS não gerou nota".into()),
        },
    };
    if let Some(nfse) = achada
        && matches!(
            nota.situacao,
            Situacao::Incerta | Situacao::Assinada | Situacao::Rejeitada
        )
    {
        let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
        gravar_autorizacao(&mut tx, nota.id, &[nota.situacao], &dps, &nfse).await?;
        tx.commit().await?;
        notificacoes::nota(estado, nota.id).await;
    }
    Ok(Consulta {
        nota: notas::nota(&estado.pool, nota.id).await?,
        sefaz,
    })
}

// ───────────────────────────── cancelamento ─────────────────────────────

/// Motivos do cancelamento (`cMotivo`): erro na emissão, serviço não prestado e outros.
pub const MOTIVOS: [u8; 3] = [1, 2, 9];

/// Cancela uma NFS-e autorizada (já travada por quem chama).
pub async fn cancelar(
    estado: &AppState,
    nota: &Nota,
    motivo: u8,
    justificativa: &str,
) -> Result<EventoFiscal, ErroApi> {
    let ctx = contexto::da_nota(estado, nota).await?;
    let emitente: Registro<Emitente> = buscar(&estado.pool, nota.emitente_id).await?;
    let data = agora(estado, &emitente.dados).await?;
    let pedido = PedidoEventoNfse {
        chave: nota
            .chave
            .clone()
            .ok_or_else(|| ErroApi::Conflito(format!("a nota {} não tem chave", nota.id)))?,
        autor: Documento::analisar(&emitente.dados.documento).map_err(interno)?,
        data,
        detalhe: DetalheEventoNfse::Cancelamento {
            motivo,
            justificativa: justificativa.into(),
        },
    };
    pedido.validar()?;
    let tipo: u32 = pedido.detalhe.tipo().parse().map_err(interno)?;
    let dados = serde_json::to_value(&pedido.detalhe)?;
    let quando = Instante(data.valor().to_utc());
    let id = eventos::preparar(&estado.pool, nota.id, tipo, 1, &dados, quando)
        .await?
        .ok_or_else(|| ErroApi::Conflito(format!("a nota {} já foi cancelada", nota.id)))?;
    match NOTA.scope(nota.id, ctx.evento_nfse(&pedido)).await {
        Ok(RetornoEventoNfse::Registrado { evento }) => {
            let motivo = "Cancelamento registrado";
            let r = Resultado {
                situacao: SituacaoEvento::Registrado,
                cstat: None,
                motivo,
                protocolo: Some(&evento.numero_dfse),
                registro: Some(Instante(evento.processamento.valor().to_utc())),
            };
            let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
            eventos::concluir(&mut tx, id, &r).await?;
            let tipo = TipoXml::EventoProcessado;
            notas::gravar_xml(&mut tx, Dono::Evento(id), tipo, &evento.xml).await?;
            let m = Mudanca::motivo(Situacao::Cancelada, motivo);
            notas::transicionar(&mut tx, nota.id, &[Situacao::Autorizada], &m).await?;
            tx.commit().await?;
            notificacoes::nota(estado, nota.id).await;
        }
        Ok(RetornoEventoNfse::Rejeitado { erros }) => {
            gravar_falha(estado, id, SituacaoEvento::Rejeitado, &juntar(&erros)).await?;
        }
        Err(erro) => {
            // Sem resposta, o evento pode ter sido registrado: dá para pedir de novo.
            let situacao = if matches!(erro, dfe::Erro::Comunicacao(_)) {
                SituacaoEvento::Pendente
            } else {
                SituacaoEvento::Erro
            };
            gravar_falha(estado, id, situacao, &erro.to_string()).await?;
            return Err(erro.into());
        }
    }
    eventos::evento(&estado.pool, id).await
}

async fn gravar_falha(
    estado: &Estado,
    id: i64,
    situacao: SituacaoEvento,
    motivo: &str,
) -> Result<(), ErroApi> {
    let r = Resultado {
        situacao,
        cstat: None,
        motivo,
        protocolo: None,
        registro: None,
    };
    let mut conexao = estado.pool.acquire().await?;
    eventos::concluir(&mut conexao, id, &r).await?;
    Ok(())
}
