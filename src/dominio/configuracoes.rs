//! Parâmetros de negócio (tabela `configuracoes`): mudam por `PATCH /v1/configuracoes`, sem
//! reiniciar. O banco guarda só o que foi alterado; o resto vale o padrão daqui.

use std::time::Duration;

use dfe::comum::Cnpj;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::SqlitePool;

use crate::db::escala::Escala4;
use crate::db::inicial::CHAVE_BANCO_INICIAL;
use crate::db::repositorio::cadastro::mesclar;
use crate::db::repositorio::validacao::{Erros, so_digitos};
use crate::erro::ErroApi;
use crate::rotas::extrair::de_json;
use crate::seguranca::cripto::Cofre;
use crate::tempo::{self, Instante};

/// CSRT do responsável técnico (segredo: cifrado no banco e nunca devolvido).
pub const CHAVE_CSRT: &str = "responsavel_tecnico_csrt";

/// Forma do cupom na resposta da emissão.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatoCupom {
    /// Linhas formatadas, prontas para imprimir.
    #[default]
    Linhas,
    /// Dados, sem leiaute.
    Dados,
    /// Sem cupom.
    Nenhum,
}

/// Quais corpos de requisição e resposta guardar em `comunicacoes`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorpoComunicacao {
    /// Só das comunicações que falharam.
    #[default]
    Erros,
    /// De todas.
    Todas,
    /// De nenhuma.
    Nenhuma,
}

/// Opções do cupom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cupom {
    /// Detalhar os itens (falso = resumido, onde a UF permite).
    pub detalhar_itens: bool,
    /// Imprimir a via do estabelecimento na contingência.
    pub via_estabelecimento_em_contingencia: bool,
    /// Mensagem no rodapé de toda nota.
    pub mensagem_contribuinte: Option<String>,
}

impl Default for Cupom {
    fn default() -> Self {
        Self {
            detalhar_itens: true,
            via_estabelecimento_em_contingencia: true,
            mensagem_contribuinte: None,
        }
    }
}

/// Responsável técnico pelo sistema (`infRespTec`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponsavelTecnico {
    /// CNPJ da desenvolvedora.
    pub cnpj: String,
    /// Contato.
    pub contato: String,
    /// E-mail.
    pub email: String,
    /// Telefone.
    pub telefone: String,
    /// Identificador do CSRT.
    #[serde(default)]
    pub csrt_id: Option<String>,
}

/// Backup diário.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Backup {
    /// Horário (`HH:MM`, no fuso configurado).
    pub horario: String,
    /// Quantos manter.
    pub manter: u32,
}

impl Default for Backup {
    fn default() -> Self {
        Self {
            horario: "03:00".into(),
            manter: 7,
        }
    }
}

/// Configurações de negócio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Configuracoes {
    /// Fuso das respostas e dos relatórios (nome IANA ou `-03:00`).
    pub fuso_horario: String,
    /// Espera pela autorização da NFC-e antes da contingência.
    pub timeout_nfce_ms: u64,
    /// Espera pela autorização da NF-e.
    pub timeout_nfe_ms: u64,
    /// Espera pelas consultas, eventos e inutilização.
    pub timeout_consulta_ms: u64,
    /// Entrar em contingência sozinha quando a SEFAZ não responde.
    pub contingencia_automatica: bool,
    /// Prazo para transmitir as notas em contingência.
    pub prazo_contingencia_h: u32,
    /// Respostas boas seguidas do status do serviço para sair da contingência.
    pub sucessos_para_sair_da_contingencia: u32,
    /// Intervalo do sincronizador.
    pub intervalo_sincronizacao_s: u64,
    /// Intervalo do reconciliador.
    pub intervalo_reconciliacao_s: u64,
    /// Intervalo do monitor da SEFAZ.
    pub intervalo_monitor_s: u64,
    /// Intervalo do monitor da SEFAZ em contingência.
    pub intervalo_monitor_contingencia_s: u64,
    /// Prazo de cancelamento da NFC-e.
    pub prazo_cancelamento_nfce_min: u32,
    /// Prazo de cancelamento da NF-e.
    pub prazo_cancelamento_nfe_h: u32,
    /// Inutilizar sozinha o número das notas descartadas.
    pub inutilizacao_automatica: bool,
    /// Valor a partir do qual a NFC-e exige o consumidor identificado (`0` = nunca).
    pub limite_identificacao_nfce: Escala4,
    /// Cupom.
    pub cupom: Cupom,
    /// Cupom na resposta da emissão, quando o pedido não diz.
    pub cupom_formato_resposta: FormatoCupom,
    /// Responsável técnico.
    pub responsavel_tecnico: Option<ResponsavelTecnico>,
    /// Backup diário.
    pub backup: Backup,
    /// Dias de registro das comunicações com a SEFAZ.
    pub retencao_comunicacoes_dias: u32,
    /// Corpos guardados no registro das comunicações.
    pub comunicacoes_corpo: CorpoComunicacao,
    /// Dias de alerta antes do vencimento do certificado.
    pub alerta_certificado_dias: u32,
}

impl Default for Configuracoes {
    fn default() -> Self {
        Self {
            fuso_horario: "America/Sao_Paulo".into(),
            timeout_nfce_ms: 5_000,
            timeout_nfe_ms: 60_000,
            timeout_consulta_ms: 30_000,
            contingencia_automatica: true,
            prazo_contingencia_h: 24,
            sucessos_para_sair_da_contingencia: 2,
            intervalo_sincronizacao_s: 30,
            intervalo_reconciliacao_s: 60,
            intervalo_monitor_s: 300,
            intervalo_monitor_contingencia_s: 60,
            prazo_cancelamento_nfce_min: 30,
            prazo_cancelamento_nfe_h: 24,
            inutilizacao_automatica: true,
            limite_identificacao_nfce: Escala4::de_decimal(Decimal::from(10_000))
                .expect("inteiro cabe na escala"),
            cupom: Cupom::default(),
            cupom_formato_resposta: FormatoCupom::Linhas,
            responsavel_tecnico: None,
            backup: Backup::default(),
            retencao_comunicacoes_dias: 30,
            comunicacoes_corpo: CorpoComunicacao::Erros,
            alerta_certificado_dias: 30,
        }
    }
}

impl Configuracoes {
    /// Espera pela autorização da NFC-e.
    pub fn timeout_nfce(&self) -> Duration {
        Duration::from_millis(self.timeout_nfce_ms)
    }

    fn validar(&mut self) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        e.exigir(
            tempo::fuso_do_texto(&self.fuso_horario).is_some(),
            "fuso_horario",
            "use um fuso brasileiro (America/Sao_Paulo) ou o deslocamento (-03:00)",
        );
        for (campo, v, minimo, maximo) in [
            ("timeout_nfce_ms", self.timeout_nfce_ms, 1_000, 60_000),
            ("timeout_nfe_ms", self.timeout_nfe_ms, 1_000, 120_000),
            (
                "timeout_consulta_ms",
                self.timeout_consulta_ms,
                1_000,
                120_000,
            ),
            (
                "prazo_contingencia_h",
                u64::from(self.prazo_contingencia_h),
                1,
                720,
            ),
            (
                "sucessos_para_sair_da_contingencia",
                u64::from(self.sucessos_para_sair_da_contingencia),
                1,
                20,
            ),
            (
                "intervalo_sincronizacao_s",
                self.intervalo_sincronizacao_s,
                5,
                3_600,
            ),
            (
                "intervalo_reconciliacao_s",
                self.intervalo_reconciliacao_s,
                10,
                3_600,
            ),
            // Consultar o status a todo instante é consumo indevido (cStat 656).
            ("intervalo_monitor_s", self.intervalo_monitor_s, 60, 86_400),
            (
                "intervalo_monitor_contingencia_s",
                self.intervalo_monitor_contingencia_s,
                30,
                3_600,
            ),
            (
                "prazo_cancelamento_nfce_min",
                u64::from(self.prazo_cancelamento_nfce_min),
                1,
                44_640,
            ),
            (
                "prazo_cancelamento_nfe_h",
                u64::from(self.prazo_cancelamento_nfe_h),
                1,
                720,
            ),
            ("backup.manter", u64::from(self.backup.manter), 1, 365),
            (
                "retencao_comunicacoes_dias",
                u64::from(self.retencao_comunicacoes_dias),
                1,
                3_650,
            ),
            (
                "alerta_certificado_dias",
                u64::from(self.alerta_certificado_dias),
                1,
                365,
            ),
        ] {
            e.exigir(
                (minimo..=maximo).contains(&v),
                campo,
                format!("entre {minimo} e {maximo}"),
            );
        }
        e.exigir(
            chrono::NaiveTime::parse_from_str(&self.backup.horario, "%H:%M").is_ok(),
            "backup.horario",
            "use HH:MM",
        );
        e.exigir(
            self.limite_identificacao_nfce >= Escala4::ZERO,
            "limite_identificacao_nfce",
            "não pode ser negativo",
        );
        e.opcional(
            "cupom.mensagem_contribuinte",
            &mut self.cupom.mensagem_contribuinte,
            1_000,
        );
        if let Some(r) = &mut self.responsavel_tecnico {
            if let Some(c) = e.conferir("responsavel_tecnico.cnpj", Cnpj::novo(&r.cnpj)) {
                r.cnpj = c.como_str().to_string();
            }
            e.texto("responsavel_tecnico.contato", &mut r.contato, 60);
            e.texto("responsavel_tecnico.email", &mut r.email, 60);
            r.telefone = so_digitos(&r.telefone);
            e.exigir(
                (6..=14).contains(&r.telefone.len()),
                "responsavel_tecnico.telefone",
                "de 6 a 14 dígitos",
            );
            e.digitos("responsavel_tecnico.csrt_id", &mut r.csrt_id, &[2, 3]);
        }
        e.concluir()
    }
}

/// Configurações gravadas, por cima dos padrões. Uma chave com valor que este binário não
/// entende é ignorada (com aviso no log), para não impedir a subida.
pub async fn carregar(pool: &SqlitePool) -> Result<Configuracoes, sqlx::Error> {
    let linhas: Vec<(String, String)> =
        sqlx::query_as("SELECT chave, valor FROM configuracoes WHERE segredo = 0 AND chave <> ?")
            .bind(CHAVE_BANCO_INICIAL)
            .fetch_all(pool)
            .await?;
    let mut aceitas = Map::new();
    for (chave, valor) in linhas {
        let Ok(valor) = serde_json::from_str::<Value>(&valor) else {
            continue;
        };
        let mut tentativa = aceitas.clone();
        tentativa.insert(chave.clone(), valor);
        if serde_json::from_value::<Configuracoes>(Value::Object(tentativa.clone())).is_ok() {
            aceitas = tentativa;
        } else {
            tracing::warn!(%chave, "configuração ignorada: valor não reconhecido");
        }
    }
    let config = serde_json::from_value(Value::Object(aceitas)).unwrap_or_default();
    Ok(config)
}

/// Altera com um *merge patch* (`null` volta ao padrão) e devolve as novas configurações.
pub async fn alterar(
    pool: &SqlitePool,
    atuais: &Configuracoes,
    mut alteracoes: Value,
    cofre: &Cofre,
) -> Result<Configuracoes, ErroApi> {
    let Some(objeto) = alteracoes.as_object_mut() else {
        return Err(ErroApi::campo("corpo", "envie um objeto JSON"));
    };
    let csrt = objeto.remove(CHAVE_CSRT);
    let chaves: Vec<String> = objeto.keys().cloned().collect();
    let mut json = serde_json::to_value(atuais)?;
    mesclar(&mut json, alteracoes);
    let mut novas: Configuracoes = de_json(json)?;
    novas.validar()?;

    let gravaveis = serde_json::to_value(&novas)?;
    let padrao = serde_json::to_value(Configuracoes::default())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for chave in chaves {
        let valor = &gravaveis[&chave];
        if *valor == padrao[&chave] {
            apagar(&mut tx, &chave).await?;
        } else {
            gravar(&mut tx, &chave, &valor.to_string(), false).await?;
        }
    }
    match csrt {
        None => {}
        Some(Value::String(codigo)) if !codigo.trim().is_empty() => {
            use base64::Engine;
            let blob = cofre.cifrar_texto(codigo.trim(), CHAVE_CSRT);
            let texto = base64::engine::general_purpose::STANDARD.encode(blob);
            gravar(&mut tx, CHAVE_CSRT, &Value::from(texto).to_string(), true).await?;
        }
        Some(Value::Null) => apagar(&mut tx, CHAVE_CSRT).await?,
        Some(_) => return Err(ErroApi::campo(CHAVE_CSRT, "envie um texto")),
    }
    tx.commit().await?;
    Ok(novas)
}

async fn gravar(
    conexao: &mut sqlx::SqliteConnection,
    chave: &str,
    valor: &str,
    segredo: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO configuracoes (chave, valor, segredo, atualizado_em) VALUES (?, ?, ?, ?)
         ON CONFLICT (chave) DO UPDATE SET valor = excluded.valor, segredo = excluded.segredo,
             atualizado_em = excluded.atualizado_em",
    )
    .bind(chave)
    .bind(valor)
    .bind(segredo)
    .bind(Instante::agora())
    .execute(conexao)
    .await?;
    Ok(())
}

async fn apagar(conexao: &mut sqlx::SqliteConnection, chave: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM configuracoes WHERE chave = ?")
        .bind(chave)
        .execute(conexao)
        .await?;
    Ok(())
}

/// CSRT decifrado, se houver.
pub async fn csrt(pool: &SqlitePool, cofre: &Cofre) -> Result<Option<String>, ErroApi> {
    use base64::Engine;
    let valor: Option<String> =
        sqlx::query_scalar("SELECT valor FROM configuracoes WHERE chave = ? AND segredo = 1")
            .bind(CHAVE_CSRT)
            .fetch_optional(pool)
            .await?;
    let Some(valor) = valor else {
        return Ok(None);
    };
    let texto: String = serde_json::from_str(&valor)?;
    let blob = base64::engine::general_purpose::STANDARD
        .decode(texto)
        .map_err(|e| ErroApi::Interno(format!("{CHAVE_CSRT}: {e}")))?;
    Ok(Some(cofre.decifrar_texto(&blob, CHAVE_CSRT)?))
}

/// Há CSRT gravado?
pub async fn csrt_configurado(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
    let achado: Option<i64> = sqlx::query_scalar("SELECT 1 FROM configuracoes WHERE chave = ?")
        .bind(CHAVE_CSRT)
        .fetch_optional(pool)
        .await?;
    Ok(achado.is_some())
}
