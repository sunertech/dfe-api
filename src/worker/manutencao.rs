//! Manutenção diária (plano §8): backup, limpeza e alertas preventivos.

use chrono::{DateTime, Duration, FixedOffset, NaiveTime, Utc};

use crate::db::repositorio::alertas::{self as tabela, Severidade};
use crate::db::repositorio::emitentes::Serie;
use crate::db::repositorio::inutilizacoes;
use crate::db::repositorio::tarefas::{self, NovaTarefa, TipoTarefa};
use crate::dominio::{alertas, backup};
use crate::erro::ErroApi;
use crate::estado::AppState;
use crate::tempo::{self, Instante};

/// Dias de guarda das respostas idempotentes.
const DIAS_IDEMPOTENCIA: i64 = 7;
/// Dias de guarda das tarefas encerradas e dos alertas resolvidos.
const DIAS_ENCERRADOS: i64 = 90;
/// Certificado a poucos dias do vencimento: alerta crítico.
const DIAS_CRITICOS: i64 = 7;

/// Alertas preventivos.
pub const ALERTA_CERTIFICADO: &str = "certificado_vencendo";
/// Números pulados.
pub const ALERTA_LACUNA: &str = "lacuna_numeracao";
/// Produtos com NCM que não vale mais.
pub const ALERTA_NCM: &str = "ncm_invalido";

/// Agenda a manutenção do dia, se ela ainda não foi feita. O computador pode ter ficado
/// desligado no horário: a que passou é feita assim que ele liga.
pub async fn ciclo(estado: &AppState) -> Result<(), ErroApi> {
    let horario = ultimo_horario(estado);
    let feito = backup::listar(estado)?
        .first()
        .is_some_and(|b| b.criado_em.0 >= horario);
    let agendada: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM tarefas WHERE tipo = 'backup'
             AND (estado IN ('pendente', 'executando') OR executar_apos >= ?))",
    )
    .bind(Instante(horario))
    .fetch_one(&estado.pool)
    .await?;
    if feito || agendada {
        return Ok(());
    }
    let tarefa = NovaTarefa {
        max_tentativas: 5,
        ..NovaTarefa::nova(TipoTarefa::Backup, estado.agora())
    };
    let mut conexao = estado.pool.acquire().await?;
    tarefas::criar(&mut conexao, &tarefa).await?;
    estado.sinais.fila.notify_one();
    Ok(())
}

/// Última vez que o relógio passou do horário da manutenção.
fn ultimo_horario(estado: &AppState) -> DateTime<Utc> {
    let horario = NaiveTime::parse_from_str(&estado.configuracoes().backup.horario, "%H:%M")
        .unwrap_or(NaiveTime::MIN);
    let agora: DateTime<FixedOffset> = estado.agora().with_timezone(&tempo::fuso());
    let hoje = agora
        .date_naive()
        .and_time(horario)
        .and_local_timezone(tempo::fuso())
        .single()
        .unwrap_or(agora);
    if hoje <= agora {
        hoje.to_utc()
    } else {
        hoje.to_utc() - Duration::days(1)
    }
}

/// A manutenção: limpa, faz o backup do que ficou e confere o que pede atenção.
pub async fn diaria(estado: &AppState) -> Result<(), ErroApi> {
    limpar(estado).await?;
    backup::fazer(estado).await?;
    backup::apagar_antigos(estado)?;
    conferir_certificados(estado).await?;
    conferir_lacunas(estado).await?;
    conferir_ncms(estado).await
}

/// Apaga os registros que já cumpriram o seu papel. Notas e XMLs nunca são apagados.
async fn limpar(estado: &AppState) -> Result<(), ErroApi> {
    let dias = |d: i64| Instante(Utc::now() - Duration::days(d));
    let comunicacoes = i64::from(estado.configuracoes().retencao_comunicacoes_dias);
    for (sql, limite) in [
        (
            "DELETE FROM comunicacoes WHERE inicio < ?",
            dias(comunicacoes),
        ),
        (
            "DELETE FROM idempotencias WHERE criado_em < ? AND status_http IS NOT NULL",
            dias(DIAS_IDEMPOTENCIA),
        ),
        (
            // Uma tarefa de que outra depende fica até a outra acabar.
            "DELETE FROM tarefas WHERE atualizado_em < ?
                 AND estado IN ('concluida', 'falhou', 'cancelada')
                 AND id NOT IN (SELECT depende_de FROM tarefas WHERE depende_de IS NOT NULL)",
            dias(DIAS_ENCERRADOS),
        ),
        (
            "DELETE FROM alertas WHERE resolvido_em < ?",
            dias(DIAS_ENCERRADOS),
        ),
    ] {
        sqlx::query(sql).bind(limite).execute(&estado.pool).await?;
    }
    sqlx::query("PRAGMA incremental_vacuum")
        .execute(&estado.pool)
        .await?;
    Ok(())
}

/// Certificado ativo perto do vencimento.
pub async fn conferir_certificados(estado: &AppState) -> Result<(), ErroApi> {
    let dias = i64::from(estado.configuracoes().alerta_certificado_dias);
    let limite = Instante(estado.agora() + Duration::days(dias));
    let vencendo: Vec<(String, Instante)> = sqlx::query_as(
        "SELECT e.razao_social, c.valido_ate FROM certificados c
         JOIN emitentes e ON e.id = c.emitente_id
         WHERE c.ativo = 1 AND e.ativo = 1 AND c.valido_ate <= ? ORDER BY c.valido_ate",
    )
    .bind(limite)
    .fetch_all(&estado.pool)
    .await?;
    let Some((_, primeiro)) = vencendo.first() else {
        return tabela::resolver_tipo(&estado.pool, ALERTA_CERTIFICADO, None).await;
    };
    let severidade = if primeiro.0 <= estado.agora() + Duration::days(DIAS_CRITICOS) {
        Severidade::Critico
    } else {
        Severidade::Aviso
    };
    let lista: Vec<String> = vencendo
        .iter()
        .map(|(nome, ate)| format!("{nome} ({})", ate.local().format("%d/%m/%Y")))
        .collect();
    let mensagem = format!(
        "Certificado vencido ou perto de vencer: {}",
        lista.join(", ")
    );
    alertas::abrir(estado, ALERTA_CERTIFICADO, severidade, None, mensagem).await;
    Ok(())
}

/// Números pulados nas séries em uso.
async fn conferir_lacunas(estado: &AppState) -> Result<(), ErroApi> {
    let series: Vec<Serie> = sqlx::query_as(
        "SELECT s.* FROM series s JOIN emitentes e ON e.id = s.emitente_id
         WHERE s.ativo = 1 AND e.ativo = 1 AND s.ambiente = e.ambiente
           AND s.modelo IN ('nfe', 'nfce')",
    )
    .fetch_all(&estado.pool)
    .await?;
    let mut faltas = Vec::new();
    for s in series {
        for l in inutilizacoes::lacunas(&estado.pool, &s).await? {
            if l.situacao == "sem_nota" {
                faltas.push(format!(
                    "{} série {}: {} a {}",
                    s.modelo, s.serie, l.numero_inicial, l.numero_final
                ));
            }
        }
    }
    if faltas.is_empty() {
        return tabela::resolver_tipo(&estado.pool, ALERTA_LACUNA, None).await;
    }
    let mensagem = format!(
        "Números pulados, por inutilizar até o dia 10 do mês seguinte: {}",
        faltas.join("; ")
    );
    alertas::abrir(estado, ALERTA_LACUNA, Severidade::Aviso, None, mensagem).await;
    Ok(())
}

/// Produtos ativos com NCM inexistente ou fora de vigência.
pub async fn conferir_ncms(estado: &AppState) -> Result<(), ErroApi> {
    let hoje = estado.agora().with_timezone(&tempo::fuso()).date_naive();
    let produtos: Vec<String> = sqlx::query_scalar(
        "SELECT p.codigo || ' (' || p.ncm || ')' FROM produtos p
         WHERE p.arquivado_em IS NULL AND NOT EXISTS (
             SELECT 1 FROM ncms n WHERE n.codigo = p.ncm AND n.vigencia_inicio <= ?1
                 AND (n.vigencia_fim IS NULL OR n.vigencia_fim >= ?1))
         ORDER BY p.codigo",
    )
    .bind(hoje.to_string())
    .fetch_all(&estado.pool)
    .await?;
    if produtos.is_empty() {
        return tabela::resolver_tipo(&estado.pool, ALERTA_NCM, None).await;
    }
    const MOSTRAR: usize = 10;
    let mut lista = produtos[..produtos.len().min(MOSTRAR)].join(", ");
    if produtos.len() > MOSTRAR {
        lista.push_str(&format!(" e mais {}", produtos.len() - MOSTRAR));
    }
    let mensagem = format!("Produtos com NCM que não vale mais (não dá para emitir): {lista}");
    alertas::abrir(estado, ALERTA_NCM, Severidade::Critico, None, mensagem).await;
    Ok(())
}
