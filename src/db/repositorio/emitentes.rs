//! Emitentes e o que é deles: CSC, certificados, séries e autorizados a baixar o XML.

use chrono::{DateTime, Utc};
use dfe::assinatura::Certificado;
use dfe::comum::{CodigoIbge, Documento, Municipio, ie_valida};
use dfe::provedor::{ErroProvedor, Localidades};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use super::cadastro::{Cadastro, Ciclo, Registro, buscar, colunas};
use super::validacao::{Erros, so_digitos};
use crate::db::tipos::{Ambiente, Modelo, Regime};
use crate::erro::ErroApi;
use crate::estado::Estado;
use crate::tempo::Instante;

/// Campos cifrados no banco (entram na autenticação do AES-GCM).
pub mod segredos {
    /// `.pfx`.
    pub const CERTIFICADO: &str = "certificados.conteudo";
    /// Senha do `.pfx`.
    pub const SENHA: &str = "certificados.senha";
    /// CSC da NFC-e.
    pub const CSC: &str = "emitentes.csc";
}

fn verdadeiro() -> bool {
    true
}

fn homologacao() -> Ambiente {
    Ambiente::Homologacao
}

fn qrcode_v2() -> i64 {
    2
}

/// Emitente.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Emitente {
    /// CNPJ (ou CPF, onde a UF aceita), sem máscara.
    pub documento: String,
    /// Razão social.
    pub razao_social: String,
    /// Nome fantasia.
    #[serde(default)]
    pub fantasia: Option<String>,
    /// Inscrição estadual (só dígitos, ou `ISENTO`).
    pub ie: String,
    /// IE do substituto tributário.
    #[serde(default)]
    pub iest: Option<String>,
    /// Inscrição municipal.
    #[serde(default)]
    pub im: Option<String>,
    /// CNAE.
    #[serde(default)]
    pub cnae: Option<String>,
    /// Regime tributário.
    pub regime: Regime,
    /// Logradouro.
    pub logradouro: String,
    /// Número.
    pub numero: String,
    /// Complemento.
    #[serde(default)]
    pub complemento: Option<String>,
    /// Bairro.
    pub bairro: String,
    /// Código IBGE do município.
    pub municipio_codigo: i64,
    /// CEP.
    pub cep: String,
    /// Telefone.
    #[serde(default)]
    pub telefone: Option<String>,
    /// E-mail.
    #[serde(default)]
    pub email: Option<String>,
    /// Ambiente de emissão.
    #[serde(default = "homologacao")]
    pub ambiente: Ambiente,
    /// Versão do QR Code da NFC-e (2 ou 3).
    #[serde(default = "qrcode_v2")]
    pub qrcode_versao: i64,
    /// Em uso?
    #[serde(default = "verdadeiro")]
    pub ativo: bool,
}

impl Emitente {
    /// Município (com a UF) pela tabela do IBGE.
    pub async fn municipio(&self, estado: &Estado) -> Result<Municipio, ErroApi> {
        let invalido = |m: String| ErroApi::campo("municipio_codigo", m);
        let codigo = u32::try_from(self.municipio_codigo)
            .ok()
            .and_then(|c| CodigoIbge::new(c).ok())
            .filter(|c| c.municipio())
            .ok_or_else(|| invalido("código IBGE de 7 dígitos".into()))?;
        match estado.provedor.municipio(codigo).await {
            Ok(m) => Ok(m),
            Err(ErroProvedor::NaoEncontrado(_)) => Err(invalido(format!("{codigo} não existe"))),
            Err(e) => Err(ErroApi::Interno(e.to_string())),
        }
    }

    /// UF do emitente.
    pub async fn uf(&self, estado: &Estado) -> Result<dfe::comum::Uf, ErroApi> {
        self.municipio(estado).await.map(|m| m.uf)
    }
}

impl Cadastro for Emitente {
    const TABELA: &'static str = "emitentes";
    const NOME: &'static str = "emitente";
    const BUSCA: &'static [&'static str] = &["razao_social", "fantasia", "documento"];
    const ORDEM: &'static str = "razao_social";
    const CICLO: Ciclo = Ciclo::Desativa;
    const DATAS: bool = true;

    colunas!(
        documento,
        razao_social,
        fantasia,
        ie,
        iest,
        im,
        cnae,
        regime,
        logradouro,
        numero,
        complemento,
        bairro,
        municipio_codigo,
        cep,
        telefone,
        email,
        ambiente,
        qrcode_versao,
        ativo,
    );

    async fn validar(&mut self, estado: &Estado, id: Option<i64>) -> Result<(), ErroApi> {
        let mut e = Erros::new();
        if let Some(d) = e.conferir("documento", Documento::analisar(&self.documento)) {
            self.documento = d.como_str().to_string();
        }
        e.texto("razao_social", &mut self.razao_social, 60);
        e.opcional("fantasia", &mut self.fantasia, 60);
        e.texto("logradouro", &mut self.logradouro, 60);
        e.texto("numero", &mut self.numero, 60);
        e.opcional("complemento", &mut self.complemento, 60);
        e.texto("bairro", &mut self.bairro, 60);
        e.opcional("email", &mut self.email, 60);
        e.opcional("iest", &mut self.iest, 14);
        e.opcional("im", &mut self.im, 15);
        e.digitos("cnae", &mut self.cnae, &[7]);
        e.digitos("telefone", &mut self.telefone, &[8, 9, 10, 11, 12, 13, 14]);
        self.cep = so_digitos(&self.cep);
        e.exigir(self.cep.len() == 8, "cep", "informe 8 dígitos");
        e.exigir(
            matches!(self.qrcode_versao, 2 | 3),
            "qrcode_versao",
            "use 2 ou 3",
        );
        self.ie = self.ie.trim().to_uppercase();
        if self.ie != "ISENTO" {
            self.ie = so_digitos(&self.ie);
        }
        match self.municipio(estado).await {
            Ok(m) => {
                e.conferir("ie", ie_valida(&self.ie, m.uf));
            }
            Err(ErroApi::Validacao { erros, .. }) => {
                for erro in erros {
                    e.anotar(erro.campo, erro.mensagem);
                }
            }
            Err(outro) => return Err(outro),
        }
        e.concluir()?;
        if let Some(id) = id {
            let atual: Registro<Self> = buscar(&estado.pool, id).await?;
            if atual.dados.documento != self.documento && tem_notas(&estado.pool, id).await? {
                return Err(ErroApi::Conflito(
                    "o documento de um emitente com notas não muda; cadastre outro emitente".into(),
                ));
            }
        }
        Ok(())
    }

    fn depois_de_gravar(estado: &Estado, id: i64) {
        estado.emitente_mudou(id);
    }
}

async fn tem_notas(pool: &SqlitePool, emitente_id: i64) -> Result<bool, ErroApi> {
    let achada: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM notas WHERE emitente_id = ? LIMIT 1")
            .bind(emitente_id)
            .fetch_optional(pool)
            .await?;
    Ok(achada.is_some())
}

/// Emitente do pedido: o informado ou, sem ele, o único ativo.
pub async fn do_pedido(
    pool: &SqlitePool,
    emitente_id: Option<i64>,
) -> Result<Registro<Emitente>, ErroApi> {
    if let Some(id) = emitente_id {
        return match super::cadastro::procurar::<Emitente>(pool, id).await? {
            Some(e) if e.dados.ativo => Ok(e),
            Some(_) => Err(ErroApi::campo("emitente_id", "emitente inativo")),
            None => Err(ErroApi::campo("emitente_id", format!("{id} não existe"))),
        };
    }
    let mut ativos: Vec<Registro<Emitente>> =
        sqlx::query_as("SELECT * FROM emitentes WHERE ativo = 1 LIMIT 2")
            .fetch_all(pool)
            .await?;
    match ativos.len() {
        0 => Err(ErroApi::Indisponivel("nenhum emitente cadastrado".into())),
        1 => Ok(ativos.remove(0)),
        _ => Err(ErroApi::campo(
            "emitente_id",
            "há mais de um emitente ativo: informe qual",
        )),
    }
}

// ───────────────────────────── CSC ─────────────────────────────

/// Grava o CSC (cifrado) do ambiente.
pub async fn gravar_csc(
    estado: &Estado,
    emitente_id: i64,
    ambiente: Ambiente,
    id: &str,
    csc: &str,
) -> Result<(), ErroApi> {
    let cifrado = estado.cofre.cifrar_texto(csc, segredos::CSC);
    let sql = match ambiente {
        Ambiente::Producao => {
            "UPDATE emitentes SET csc_id_producao = ?, csc_producao = ?, atualizado_em = ? WHERE id = ?"
        }
        Ambiente::Homologacao => {
            "UPDATE emitentes SET csc_id_homologacao = ?, csc_homologacao = ?, atualizado_em = ? WHERE id = ?"
        }
    };
    sqlx::query(sql)
        .bind(id)
        .bind(cifrado)
        .bind(Instante::agora())
        .bind(emitente_id)
        .execute(&estado.pool)
        .await?;
    estado.emitente_mudou(emitente_id);
    Ok(())
}

/// CSC do ambiente, decifrado: (id, código).
pub async fn csc(
    estado: &Estado,
    emitente_id: i64,
    ambiente: Ambiente,
) -> Result<Option<(String, String)>, ErroApi> {
    let sql = match ambiente {
        Ambiente::Producao => "SELECT csc_id_producao, csc_producao FROM emitentes WHERE id = ?",
        Ambiente::Homologacao => {
            "SELECT csc_id_homologacao, csc_homologacao FROM emitentes WHERE id = ?"
        }
    };
    let linha: Option<(Option<String>, Option<Vec<u8>>)> = sqlx::query_as(sql)
        .bind(emitente_id)
        .fetch_optional(&estado.pool)
        .await?;
    let Some((Some(id), Some(blob))) = linha else {
        return Ok(None);
    };
    let codigo = estado.cofre.decifrar_texto(&blob, segredos::CSC)?;
    Ok(Some((id, codigo)))
}

/// Ambientes com CSC gravado.
#[derive(Debug, Clone, Copy, Serialize, FromRow)]
pub struct CscConfigurado {
    /// Produção.
    pub producao: bool,
    /// Homologação.
    pub homologacao: bool,
}

/// Em quais ambientes o emitente tem CSC.
pub async fn csc_configurado(
    pool: &SqlitePool,
    emitente_id: i64,
) -> Result<CscConfigurado, ErroApi> {
    Ok(sqlx::query_as(
        "SELECT csc_producao IS NOT NULL AS producao, csc_homologacao IS NOT NULL AS homologacao
         FROM emitentes WHERE id = ?",
    )
    .bind(emitente_id)
    .fetch_one(pool)
    .await?)
}

// ───────────────────────────── certificados ─────────────────────────────

/// Certificado guardado (sem o conteúdo nem a senha).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct CertificadoGuardado {
    /// Id.
    pub id: i64,
    /// Emitente.
    pub emitente_id: i64,
    /// Titular.
    pub titular: String,
    /// CNPJ/CPF do titular.
    pub documento: String,
    /// Emissor.
    pub emissor: String,
    /// Número de série.
    pub numero_serie: String,
    /// SHA-256.
    pub impressao_digital: String,
    /// Início da validade.
    pub valido_de: Instante,
    /// Fim da validade.
    pub valido_ate: Instante,
    /// Em uso?
    pub ativo: bool,
    /// Envio.
    pub criado_em: Instante,
}

const COLUNAS_CERTIFICADO: &str = "id, emitente_id, titular, documento, emissor, numero_serie,
     impressao_digital, valido_de, valido_ate, ativo, criado_em";

/// Certificados do emitente, do mais novo para o mais antigo.
pub async fn certificados(
    pool: &SqlitePool,
    emitente_id: i64,
) -> Result<Vec<CertificadoGuardado>, ErroApi> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUNAS_CERTIFICADO} FROM certificados WHERE emitente_id = ? ORDER BY id DESC"
    )))
    .bind(emitente_id)
    .fetch_all(pool)
    .await?)
}

/// Certificado pelo id.
pub async fn certificado(pool: &SqlitePool, id: i64) -> Result<CertificadoGuardado, ErroApi> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUNAS_CERTIFICADO} FROM certificados WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| super::cadastro::inexistente("certificado", id))
}

/// Raiz do CNPJ (a filial usa o certificado da matriz) ou o CPF inteiro.
fn raiz(documento: &str) -> &str {
    if documento.len() == 14 {
        &documento[..8]
    } else {
        documento
    }
}

/// Confere (senha, titular e validade), cifra e guarda o `.pfx`.
pub async fn guardar_certificado(
    estado: &Estado,
    emitente: &Registro<Emitente>,
    pfx: &[u8],
    senha: &str,
    ativar: bool,
) -> Result<CertificadoGuardado, ErroApi> {
    let invalido = |m: String| ErroApi::campo("arquivo", m);
    let certificado = Certificado::de_pfx(pfx, senha).map_err(|e| invalido(e.to_string()))?;
    let info = certificado.info();
    let documento = info
        .documento
        .as_ref()
        .ok_or_else(|| invalido("o certificado não traz o CNPJ/CPF do titular".into()))?;
    if raiz(documento.como_str()) != raiz(&emitente.dados.documento) {
        return Err(invalido(format!(
            "o certificado é de {}, não do emitente",
            documento.formatado()
        )));
    }
    let agora: DateTime<Utc> = estado.agora();
    if !info.valido_em(agora) {
        return Err(invalido(format!(
            "fora da validade ({} a {})",
            info.valido_de.format("%d/%m/%Y"),
            info.valido_ate.format("%d/%m/%Y")
        )));
    }
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    if ativar {
        sqlx::query("UPDATE certificados SET ativo = 0 WHERE emitente_id = ?")
            .bind(emitente.id)
            .execute(&mut *tx)
            .await?;
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO certificados (emitente_id, conteudo, senha, titular, documento, emissor,
             numero_serie, impressao_digital, valido_de, valido_ate, ativo, criado_em)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(emitente.id)
    .bind(estado.cofre.cifrar(pfx, segredos::CERTIFICADO))
    .bind(estado.cofre.cifrar_texto(senha, segredos::SENHA))
    .bind(&info.titular)
    .bind(documento.como_str())
    .bind(&info.emissor)
    .bind(&info.numero_serie)
    .bind(&info.impressao_digital)
    .bind(Instante(info.valido_de))
    .bind(Instante(info.valido_ate))
    .bind(ativar)
    .bind(Instante::agora())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ErroApi::Conflito("este certificado já foi enviado".into())
        }
        outro => outro.into(),
    })?;
    tx.commit().await?;
    estado.emitente_mudou(emitente.id);
    self::certificado(&estado.pool, id).await
}

/// Torna o certificado o ativo do emitente.
pub async fn ativar_certificado(estado: &Estado, id: i64) -> Result<CertificadoGuardado, ErroApi> {
    let guardado = certificado(&estado.pool, id).await?;
    if guardado.valido_ate.0 < estado.agora() {
        return Err(ErroApi::Conflito("o certificado está vencido".into()));
    }
    let mut tx = estado.pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE certificados SET ativo = 0 WHERE emitente_id = ?")
        .bind(guardado.emitente_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE certificados SET ativo = 1 WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    estado.emitente_mudou(guardado.emitente_id);
    certificado(&estado.pool, id).await
}

/// Remove um certificado inativo.
pub async fn remover_certificado(estado: &Estado, id: i64) -> Result<(), ErroApi> {
    if certificado(&estado.pool, id).await?.ativo {
        return Err(ErroApi::Conflito(
            "o certificado está ativo: ative outro antes de remover".into(),
        ));
    }
    sqlx::query("DELETE FROM certificados WHERE id = ? AND ativo = 0")
        .bind(id)
        .execute(&estado.pool)
        .await?;
    Ok(())
}

/// Certificado ativo do emitente, decifrado e aberto.
pub async fn certificado_ativo(
    estado: &Estado,
    emitente_id: i64,
) -> Result<Option<Certificado>, ErroApi> {
    let linha: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT conteudo, senha FROM certificados WHERE emitente_id = ? AND ativo = 1",
    )
    .bind(emitente_id)
    .fetch_optional(&estado.pool)
    .await?;
    let Some((conteudo, senha)) = linha else {
        return Ok(None);
    };
    let pfx = estado.cofre.decifrar(&conteudo, segredos::CERTIFICADO)?;
    let senha = estado.cofre.decifrar_texto(&senha, segredos::SENHA)?;
    Certificado::de_pfx(&pfx, &senha)
        .map(Some)
        .map_err(|e| ErroApi::Indisponivel(e.to_string()))
}

// ───────────────────────────── séries ─────────────────────────────

/// Série de numeração.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Serie {
    /// Id.
    pub id: i64,
    /// Emitente.
    pub emitente_id: i64,
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente.
    pub ambiente: Ambiente,
    /// Série.
    pub serie: i64,
    /// Próximo número a usar.
    pub proximo_numero: i64,
    /// Em uso?
    pub ativo: bool,
}

/// Pedido de criação de uma série.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NovaSerie {
    /// Modelo.
    pub modelo: Modelo,
    /// Ambiente (padrão: o do emitente).
    #[serde(default)]
    pub ambiente: Option<Ambiente>,
    /// Série.
    pub serie: i64,
    /// Primeiro número a usar.
    #[serde(default = "primeiro")]
    pub proximo_numero: i64,
}

fn primeiro() -> i64 {
    1
}

/// Maior número do leiaute (`nNF`).
pub const MAIOR_NUMERO: i64 = 999_999_999;

fn validar_numero(e: &mut Erros, numero: i64) {
    e.exigir(
        (1..=MAIOR_NUMERO).contains(&numero),
        "proximo_numero",
        "entre 1 e 999.999.999",
    );
}

/// Séries do emitente.
pub async fn series(pool: &SqlitePool, emitente_id: i64) -> Result<Vec<Serie>, ErroApi> {
    Ok(sqlx::query_as(
        "SELECT * FROM series WHERE emitente_id = ? ORDER BY modelo, ambiente, serie",
    )
    .bind(emitente_id)
    .fetch_all(pool)
    .await?)
}

/// Série pelo id.
pub async fn serie(pool: &SqlitePool, id: i64) -> Result<Serie, ErroApi> {
    sqlx::query_as("SELECT * FROM series WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| super::cadastro::inexistente("série", id))
}

/// Cria uma série.
pub async fn criar_serie(
    pool: &SqlitePool,
    emitente: &Registro<Emitente>,
    nova: &NovaSerie,
) -> Result<Serie, ErroApi> {
    let mut e = Erros::new();
    let maxima = if nova.modelo == Modelo::Nfse {
        99_999
    } else {
        999
    };
    e.exigir(
        (0..=maxima).contains(&nova.serie),
        "serie",
        format!("entre 0 e {maxima}"),
    );
    validar_numero(&mut e, nova.proximo_numero);
    e.concluir()?;
    sqlx::query_as(
        "INSERT INTO series (emitente_id, modelo, ambiente, serie, proximo_numero)
         VALUES (?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(emitente.id)
    .bind(nova.modelo)
    .bind(nova.ambiente.unwrap_or(emitente.dados.ambiente))
    .bind(nova.serie)
    .bind(nova.proximo_numero)
    .fetch_one(pool)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => ErroApi::Conflito(format!(
            "a série {} já existe neste modelo e ambiente",
            nova.serie
        )),
        outro => outro.into(),
    })
}

/// Alteração de uma série.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlteracaoSerie {
    /// Próximo número (nunca um já usado).
    pub proximo_numero: Option<i64>,
    /// Em uso?
    pub ativo: Option<bool>,
}

/// Ajusta o próximo número ou desativa a série.
pub async fn alterar_serie(
    pool: &SqlitePool,
    id: i64,
    alteracao: &AlteracaoSerie,
) -> Result<Serie, ErroApi> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let atual: Serie = sqlx::query_as("SELECT * FROM series WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| super::cadastro::inexistente("série", id))?;
    if let Some(numero) = alteracao.proximo_numero {
        let mut e = Erros::new();
        validar_numero(&mut e, numero);
        e.concluir()?;
        let usado: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(n) FROM (
                SELECT MAX(numero) AS n FROM notas
                 WHERE emitente_id = ?1 AND modelo = ?2 AND ambiente = ?3 AND serie = ?4
                UNION ALL
                SELECT MAX(numero_final) FROM inutilizacoes
                 WHERE emitente_id = ?1 AND modelo = ?2 AND ambiente = ?3 AND serie = ?4
                   AND situacao IN ('pendente', 'homologada'))",
        )
        .bind(atual.emitente_id)
        .bind(atual.modelo)
        .bind(atual.ambiente)
        .bind(atual.serie)
        .fetch_one(&mut *tx)
        .await?;
        if let Some(usado) = usado.filter(|u| numero <= *u) {
            return Err(ErroApi::Conflito(format!(
                "o número {usado} já foi usado nesta série: o próximo precisa ser maior"
            )));
        }
    }
    let nova = sqlx::query_as(
        "UPDATE series SET proximo_numero = coalesce(?, proximo_numero), ativo = coalesce(?, ativo)
         WHERE id = ? RETURNING *",
    )
    .bind(alteracao.proximo_numero)
    .bind(alteracao.ativo)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(nova)
}

// ───────────────────────────── autXML ─────────────────────────────

/// Autorizado a baixar o XML (`autXML`), ex.: o contador.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct AutorizadoXml {
    /// CNPJ ou CPF.
    pub documento: String,
    /// Descrição.
    #[serde(default)]
    pub descricao: Option<String>,
}

/// Autorizados do emitente.
pub async fn autorizados_xml(
    pool: &SqlitePool,
    emitente_id: i64,
) -> Result<Vec<AutorizadoXml>, ErroApi> {
    Ok(sqlx::query_as(
        "SELECT documento, descricao FROM autorizados_xml WHERE emitente_id = ? ORDER BY documento",
    )
    .bind(emitente_id)
    .fetch_all(pool)
    .await?)
}

/// Substitui a lista de autorizados (até 10, limite do leiaute).
pub async fn trocar_autorizados_xml(
    pool: &SqlitePool,
    emitente_id: i64,
    mut lista: Vec<AutorizadoXml>,
) -> Result<Vec<AutorizadoXml>, ErroApi> {
    let mut e = Erros::new();
    e.exigir(lista.len() <= 10, "corpo", "até 10 autorizados");
    for (i, a) in lista.iter_mut().enumerate() {
        let campo = format!("[{i}].documento");
        if let Some(d) = e.conferir(&campo, Documento::analisar(&a.documento)) {
            a.documento = d.como_str().to_string();
        }
        e.opcional(&format!("[{i}].descricao"), &mut a.descricao, 60);
    }
    e.concluir()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM autorizados_xml WHERE emitente_id = ?")
        .bind(emitente_id)
        .execute(&mut *tx)
        .await?;
    for a in &lista {
        sqlx::query(
            "INSERT INTO autorizados_xml (emitente_id, documento, descricao) VALUES (?, ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(emitente_id)
        .bind(&a.documento)
        .bind(&a.descricao)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    autorizados_xml(pool, emitente_id).await
}
