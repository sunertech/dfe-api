//! Fila de tarefas em segundo plano.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use super::cadastro::{inexistente, paginar};
use crate::db::tipos::enum_texto;
use crate::erro::ErroApi;
use crate::rotas::extrair::{Lista, Paginacao};
use crate::tempo::Instante;

enum_texto! {
    /// O que fazer.
    TipoTarefa {
        /// Transmitir a nota.
        Transmitir = "transmitir",
        /// Consultar o recibo do lote.
        ConsultarRecibo = "consultar_recibo",
        /// Descobrir o que aconteceu com uma nota incerta.
        Reconciliar = "reconciliar",
        /// Cancelar a nota.
        Cancelar = "cancelar",
        /// Cancelar por substituição (110112).
        Substituir = "substituir",
        /// Enviar um evento.
        Evento = "evento",
        /// Inutilizar uma faixa.
        Inutilizar = "inutilizar",
        /// Enviar e-mail (fora do v1).
        Email = "email",
        /// Fazer backup.
        Backup = "backup",
    }
}

enum_texto! {
    /// Estado da tarefa.
    EstadoTarefa {
        /// Na fila.
        Pendente = "pendente",
        /// Em execução.
        Executando = "executando",
        /// Feita.
        Concluida = "concluida",
        /// Não deu certo.
        Falhou = "falhou",
        /// Cancelada.
        Cancelada = "cancelada",
    }
}

/// Como terminou uma execução.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Desfecho {
    /// Feita.
    Concluida,
    /// Tentar de novo mais tarde.
    Adiar(String),
    /// Não adianta tentar de novo.
    Falhou(String),
}

/// Tarefa.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Tarefa {
    /// Id.
    pub id: i64,
    /// Tipo.
    pub tipo: TipoTarefa,
    /// Nota.
    pub nota_id: Option<i64>,
    /// Evento.
    pub evento_id: Option<i64>,
    /// Inutilização.
    pub inutilizacao_id: Option<i64>,
    /// Só começa depois desta.
    pub depende_de: Option<i64>,
    /// Parâmetros.
    pub parametros: Option<Json<Value>>,
    /// Estado.
    pub estado: EstadoTarefa,
    /// Prioridade (maior primeiro).
    pub prioridade: i64,
    /// Tentativas feitas.
    pub tentativas: i64,
    /// Máximo de tentativas.
    pub max_tentativas: i64,
    /// Não antes de.
    pub executar_apos: Instante,
    /// Erro da última tentativa.
    pub ultimo_erro: Option<String>,
    /// Criação.
    pub criado_em: Instante,
    /// Última mudança.
    pub atualizado_em: Instante,
}

/// Tarefa a criar.
#[derive(Debug, Clone)]
pub struct NovaTarefa {
    /// Tipo.
    pub tipo: TipoTarefa,
    /// Nota.
    pub nota_id: Option<i64>,
    /// Inutilização.
    pub inutilizacao_id: Option<i64>,
    /// Só começa depois desta.
    pub depende_de: Option<i64>,
    /// Parâmetros.
    pub parametros: Option<Value>,
    /// Máximo de tentativas.
    pub max_tentativas: i64,
    /// Não antes de.
    pub executar_apos: Instante,
}

impl NovaTarefa {
    /// Tarefa sobre uma nota.
    pub fn da_nota(tipo: TipoTarefa, nota_id: i64, executar_apos: DateTime<Utc>) -> Self {
        Self {
            nota_id: Some(nota_id),
            ..Self::nova(tipo, executar_apos)
        }
    }

    /// Tarefa que não é de uma nota.
    pub fn nova(tipo: TipoTarefa, executar_apos: DateTime<Utc>) -> Self {
        Self {
            tipo,
            nota_id: None,
            inutilizacao_id: None,
            depende_de: None,
            parametros: None,
            max_tentativas: 20,
            executar_apos: Instante(executar_apos),
        }
    }
}

/// Cria a tarefa e devolve o id.
pub async fn criar(conexao: &mut SqliteConnection, t: &NovaTarefa) -> Result<i64, sqlx::Error> {
    let agora = Instante::agora();
    sqlx::query_scalar(
        "INSERT INTO tarefas (tipo, nota_id, inutilizacao_id, depende_de, parametros,
             max_tentativas, executar_apos, criado_em, atualizado_em)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(t.tipo)
    .bind(t.nota_id)
    .bind(t.inutilizacao_id)
    .bind(t.depende_de)
    .bind(t.parametros.as_ref().map(Json))
    .bind(t.max_tentativas)
    .bind(t.executar_apos)
    .bind(agora)
    .bind(agora)
    .fetch_one(conexao)
    .await
}

/// Tarefa pelo id.
pub async fn tarefa(pool: &SqlitePool, id: i64) -> Result<Tarefa, ErroApi> {
    sqlx::query_as("SELECT * FROM tarefas WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| inexistente("tarefa", id))
}

/// A nota tem tarefa por fazer?
pub async fn da_nota_por_fazer(pool: &SqlitePool, nota_id: i64) -> Result<bool, ErroApi> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM tarefas
             WHERE nota_id = ? AND estado IN ('pendente', 'executando'))",
    )
    .bind(nota_id)
    .fetch_one(pool)
    .await?)
}

/// Pega a próxima tarefa pronta e a marca em execução.
pub async fn proxima(pool: &SqlitePool, agora: Instante) -> Result<Option<Tarefa>, ErroApi> {
    Ok(sqlx::query_as(
        "UPDATE tarefas SET estado = 'executando', tentativas = tentativas + 1,
             atualizado_em = ?
         WHERE id = (SELECT t.id FROM tarefas t LEFT JOIN tarefas d ON d.id = t.depende_de
                     WHERE t.estado = 'pendente' AND t.executar_apos <= ?
                       AND (d.id IS NULL OR d.estado = 'concluida')
                     ORDER BY t.prioridade DESC, t.executar_apos, t.id LIMIT 1)
         RETURNING *",
    )
    .bind(Instante::agora())
    .bind(agora)
    .fetch_optional(pool)
    .await?)
}

/// Muda o estado de uma tarefa.
pub async fn mudar(
    pool: &SqlitePool,
    id: i64,
    estado: EstadoTarefa,
    erro: Option<&str>,
    executar_apos: Option<Instante>,
) -> Result<(), ErroApi> {
    sqlx::query(
        "UPDATE tarefas SET estado = ?, ultimo_erro = ?,
             executar_apos = coalesce(?, executar_apos), atualizado_em = ?
         WHERE id = ?",
    )
    .bind(estado)
    .bind(erro)
    .bind(executar_apos)
    .bind(Instante::agora())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Executa já as tarefas pendentes da nota: o que elas esperavam aconteceu.
pub async fn antecipar(pool: &SqlitePool, nota_id: i64, agora: Instante) -> Result<(), ErroApi> {
    sqlx::query(
        "UPDATE tarefas SET executar_apos = min(executar_apos, ?)
         WHERE nota_id = ? AND estado = 'pendente'",
    )
    .bind(agora)
    .bind(nota_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Cancela as tarefas que dependem de uma que não deu certo.
pub async fn cancelar_orfas(pool: &SqlitePool) -> Result<(), ErroApi> {
    sqlx::query(
        "UPDATE tarefas SET estado = 'cancelada', atualizado_em = ?,
             ultimo_erro = 'a tarefa ' || depende_de || ', da qual esta depende, não foi feita'
         WHERE estado = 'pendente' AND depende_de IN
             (SELECT id FROM tarefas WHERE estado IN ('falhou', 'cancelada'))",
    )
    .bind(Instante::agora())
    .execute(pool)
    .await?;
    Ok(())
}

/// Devolve à fila as que o processo anterior deixou pela metade (na subida).
pub async fn liberar_interrompidas(pool: &SqlitePool) -> Result<(), ErroApi> {
    sqlx::query("UPDATE tarefas SET estado = 'pendente' WHERE estado = 'executando'")
        .execute(pool)
        .await?;
    Ok(())
}

/// Volta uma tarefa para a fila, agora e com as tentativas zeradas.
pub async fn reexecutar(pool: &SqlitePool, id: i64, agora: Instante) -> Result<Tarefa, ErroApi> {
    tarefa(pool, id).await?;
    sqlx::query_as(
        "UPDATE tarefas SET estado = 'pendente', tentativas = 0, executar_apos = ?,
             atualizado_em = ?
         WHERE id = ? AND estado IN ('pendente', 'falhou', 'cancelada') RETURNING *",
    )
    .bind(agora)
    .bind(Instante::agora())
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ErroApi::Conflito(format!("a tarefa {id} já foi feita ou está em execução")))
}

/// Cancela uma tarefa da fila.
pub async fn cancelar(pool: &SqlitePool, id: i64) -> Result<Tarefa, ErroApi> {
    tarefa(pool, id).await?;
    sqlx::query_as(
        "UPDATE tarefas SET estado = 'cancelada', atualizado_em = ?
         WHERE id = ? AND estado = 'pendente' RETURNING *",
    )
    .bind(Instante::agora())
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ErroApi::Conflito(format!("a tarefa {id} não está pendente")))
}

/// Filtro da lista.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FiltroTarefas {
    /// Estado.
    pub estado: Option<EstadoTarefa>,
    /// Tipo.
    pub tipo: Option<TipoTarefa>,
    /// Nota.
    pub nota_id: Option<i64>,
}

/// Tarefas, da mais nova para a mais antiga.
pub async fn listar(
    pool: &SqlitePool,
    pagina: Paginacao,
    f: &FiltroTarefas,
) -> Result<Lista<Tarefa>, ErroApi> {
    let montar = |q: &mut QueryBuilder<Sqlite>| {
        q.push(" FROM tarefas WHERE 1 = 1");
        if let Some(e) = f.estado {
            q.push(" AND estado = ").push_bind(e);
        }
        if let Some(t) = f.tipo {
            q.push(" AND tipo = ").push_bind(t);
        }
        if let Some(n) = f.nota_id {
            q.push(" AND nota_id = ").push_bind(n);
        }
    };
    paginar(pool, pagina, "*", "id DESC", montar).await
}
