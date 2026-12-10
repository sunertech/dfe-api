//! Contingência (plano §7.2): quando entrar, como emitir nela e quando sair.

use chrono::Duration;
use dfe::comum::DataHora;
use dfe::comunicacao::ErroComunicacao;
use dfe::entidade::Svc;
use dfe::operacao::{Contexto, NotaPreparada};
use serde::{Deserialize, Serialize};

use crate::db::repositorio::cadastro::{Registro, buscar};
use crate::db::repositorio::contingencias::{
    self, Contingencia, NovaContingencia, TipoContingencia,
};
use crate::db::repositorio::emitentes::{self, Emitente};
use crate::db::repositorio::notas::{Nota, Situacao};
use crate::db::repositorio::validacao::Erros;
use crate::db::tipos::Modelo;
use crate::erro::ErroApi;
use crate::estado::Estado;
use crate::tempo::Instante;

/// O erro justifica emitir em contingência? O caixa não fica parado: vale tanto o que não
/// chegou à SEFAZ quanto o que pode ter chegado.
pub fn justifica(erro: &ErroComunicacao) -> bool {
    erro.permite_contingencia() || erro.situacao_incerta()
}

/// Justificativa (`xJust`) para o erro: sem o texto técnico, que pode ter caracteres que o
/// XSD não aceita.
fn motivo(erro: &ErroComunicacao) -> String {
    let causa = match erro {
        ErroComunicacao::Conexao(_) => "sem conexão".into(),
        ErroComunicacao::Tls(_) => "falha na conexão segura".into(),
        ErroComunicacao::Timeout => "sem resposta no tempo limite".into(),
        ErroComunicacao::Http(c) => format!("erro HTTP {c}"),
        _ => "resposta inválida".into(),
    };
    format!("Falha de comunicação com a SEFAZ: {causa}")
}

/// Entra em contingência off-line por causa de um erro (ou devolve a que já está aberta).
pub async fn abrir_automatica(
    estado: &Estado,
    nota: &Nota,
    erro: &ErroComunicacao,
) -> Result<Contingencia, ErroApi> {
    let nova = NovaContingencia {
        emitente_id: nota.emitente_id,
        modelo: nota.modelo,
        tipo: TipoContingencia::Offline,
        motivo: motivo(erro),
        automatica: true,
        // A nota que a provocou já é dela: o início não pode ser depois da emissão.
        inicio: nota.data_emissao,
    };
    loop {
        if let Some(c) = contingencias::inserir(&estado.pool, &nova).await? {
            aberta(estado, &c).await?;
            return Ok(c);
        }
        if let Some(c) = contingencias::aberta(&estado.pool, nota.emitente_id, nota.modelo).await? {
            return Ok(c);
        }
        // Encerrada entre as duas consultas: abre outra.
    }
}

/// Entra em contingência SVC porque a SEFAZ da UF disse que está parada.
pub async fn abrir_svc(
    estado: &Estado,
    emitente: &Registro<Emitente>,
    cstat: i64,
) -> Result<(), ErroApi> {
    let Some(tipo) = svc_da_uf(estado, emitente).await? else {
        return Ok(());
    };
    let nova = NovaContingencia {
        emitente_id: emitente.id,
        modelo: Modelo::Nfe,
        tipo,
        motivo: format!("SEFAZ da UF fora de operação (cStat {cstat})"),
        automatica: true,
        inicio: Instante(estado.agora()),
    };
    if let Some(c) = contingencias::inserir(&estado.pool, &nova).await? {
        aberta(estado, &c).await?;
    }
    Ok(())
}

/// SVC que atende a UF do emitente.
async fn svc_da_uf(
    estado: &Estado,
    emitente: &Registro<Emitente>,
) -> Result<Option<TipoContingencia>, ErroApi> {
    let svc = Svc::padrao(emitente.dados.uf(estado).await?);
    Ok(svc.map(|svc| match svc {
        Svc::An => TipoContingencia::SvcAn,
        Svc::Rs => TipoContingencia::SvcRs,
    }))
}

/// Pedido de entrada manual.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntradaManual {
    /// Emitente (padrão: o único ativo).
    #[serde(default)]
    pub emitente_id: Option<i64>,
    /// Modelo.
    pub modelo: Modelo,
    /// Tipo (padrão: `offline` na NFC-e; o SVC da UF na NF-e).
    #[serde(default)]
    pub tipo: Option<TipoContingencia>,
    /// Justificativa.
    pub motivo: String,
}

/// Entrada manual em contingência.
pub async fn abrir_manual(
    estado: &Estado,
    mut pedido: EntradaManual,
) -> Result<Contingencia, ErroApi> {
    let emitente = emitentes::do_pedido(&estado.pool, pedido.emitente_id).await?;
    let mut e = Erros::new();
    // Um caractere que o XSD não aceita impediria toda emissão.
    e.justificativa("motivo", &mut pedido.motivo, 256);
    let tipo = match (pedido.modelo, pedido.tipo) {
        (Modelo::Nfce, None | Some(TipoContingencia::Offline)) => Some(TipoContingencia::Offline),
        (Modelo::Nfe, None) => svc_da_uf(estado, &emitente).await?,
        (Modelo::Nfe, Some(t @ (TipoContingencia::SvcAn | TipoContingencia::SvcRs))) => Some(t),
        _ => None,
    };
    e.exigir(
        tipo.is_some(),
        "tipo",
        "a NFC-e usa offline; a NF-e, svc_an ou svc_rs; a NFS-e não tem contingência",
    );
    e.concluir()?;
    let nova = NovaContingencia {
        emitente_id: emitente.id,
        modelo: pedido.modelo,
        tipo: tipo.ok_or_else(|| ErroApi::campo("tipo", "obrigatório"))?,
        motivo: pedido.motivo,
        automatica: false,
        inicio: Instante(estado.agora()),
    };
    let c = contingencias::inserir(&estado.pool, &nova)
        .await?
        .ok_or_else(|| {
            ErroApi::Conflito(format!(
                "já há uma contingência aberta para {}",
                nova.modelo
            ))
        })?;
    aberta(estado, &c).await?;
    Ok(c)
}

async fn aberta(estado: &Estado, c: &Contingencia) -> Result<(), ErroApi> {
    tracing::warn!(
        emitente = c.emitente_id,
        modelo = %c.modelo,
        tipo = %c.tipo,
        motivo = %c.motivo,
        "contingência aberta"
    );
    estado.notificacoes.publicar("contingencia.aberta", c);
    estado.sinais.monitor.notify_one();
    let emitente: Registro<Emitente> = buscar(&estado.pool, c.emitente_id).await?;
    // Só contam as respostas boas depois da entrada.
    sqlx::query(
        "UPDATE sefaz_status SET sucessos_seguidos = 0
         WHERE orgao = ? AND modelo = ? AND ambiente = ?",
    )
    .bind(emitente.dados.uf(estado).await?.sigla())
    .bind(c.modelo)
    .bind(emitente.dados.ambiente)
    .execute(&estado.pool)
    .await?;
    Ok(())
}

/// Encerra a contingência e chama o sincronizador para transmitir as notas dela.
pub async fn encerrar(estado: &Estado, id: i64) -> Result<Contingencia, ErroApi> {
    contingencias::contingencia(&estado.pool, id).await?;
    let c = contingencias::encerrar(&estado.pool, id, Instante(estado.agora()))
        .await?
        .ok_or_else(|| ErroApi::Conflito(format!("a contingência {id} já foi encerrada")))?;
    tracing::info!(
        emitente = c.emitente_id,
        modelo = %c.modelo,
        "contingência encerrada"
    );
    estado.notificacoes.publicar("contingencia.encerrada", &c);
    estado.sinais.sincronizador.notify_one();
    Ok(c)
}

/// Passa a nota preparada para a contingência (nova chave, `dhCont` e `xJust`).
pub fn aplicar(
    ctx: &Contexto,
    preparada: NotaPreparada,
    c: &Contingencia,
) -> Result<NotaPreparada, dfe::Erro> {
    let emissao = preparada.nota.data_emissao.valor();
    let desde = c.inicio.0.with_timezone(emissao.offset()).min(emissao);
    let desde = DataHora::new(desde);
    match c.tipo {
        TipoContingencia::Offline => ctx.contingencia_offline(preparada, desde, &c.motivo),
        TipoContingencia::SvcAn => ctx.contingencia_svc(preparada, Svc::An, desde, &c.motivo),
        TipoContingencia::SvcRs => ctx.contingencia_svc(preparada, Svc::Rs, desde, &c.motivo),
    }
}

/// Até quando transmitir uma nota emitida em contingência.
pub fn prazo(estado: &Estado, nota: &Nota) -> Instante {
    let horas = estado.configuracoes().prazo_contingencia_h;
    Instante(nota.data_emissao.0 + Duration::hours(i64::from(horas)))
}

/// Bloco `contingencia` da resposta de uma nota ainda por transmitir.
#[derive(Debug, Clone, Serialize)]
pub struct Resumo {
    /// Início.
    pub desde: Instante,
    /// Justificativa.
    pub motivo: String,
    /// Até quando transmitir.
    pub prazo_ate: Instante,
}

/// Resumo da contingência da nota.
pub async fn resumo(estado: &Estado, nota: &Nota) -> Result<Option<Resumo>, ErroApi> {
    let Some(id) = nota
        .contingencia_id
        .filter(|_| nota.situacao == Situacao::Contingencia)
    else {
        return Ok(None);
    };
    let c = contingencias::contingencia(&estado.pool, id).await?;
    Ok(Some(Resumo {
        desde: c.inicio,
        motivo: c.motivo,
        prazo_ate: prazo(estado, nota),
    }))
}
