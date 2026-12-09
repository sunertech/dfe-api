//! Datas e fusos: o banco guarda UTC (`2026-12-09T13:15:00Z`); as respostas saem com o
//! deslocamento do fuso configurado (`docs/endpoints.md` §1) e o XML, com o do emitente.
//!
//! Os fusos são tratados como deslocamentos fixos: o Brasil não tem horário de verão desde
//! 2019 (Decreto 9.772).

use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};

use chrono::{DateTime, FixedOffset, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::sqlite::{SqliteArgumentsBuffer, SqliteTypeInfo, SqliteValueRef};
use sqlx::{Decode, Encode, Sqlite, Type};

/// Fuso padrão: Brasília (−03:00).
pub const BRASILIA: i32 = -3 * 3600;

/// Deslocamento usado nas respostas, em segundos.
static FUSO: AtomicI32 = AtomicI32::new(BRASILIA);

/// Deslocamento a partir de segundos (fora do limite vira Brasília).
fn deslocamento(segundos: i32) -> FixedOffset {
    FixedOffset::east_opt(segundos).unwrap_or_else(|| {
        FixedOffset::east_opt(BRASILIA).expect("deslocamento constante e válido")
    })
}

/// Fuso das respostas.
pub fn fuso() -> FixedOffset {
    deslocamento(FUSO.load(Ordering::Relaxed))
}

/// Troca o fuso das respostas (configuração `fuso_horario`).
pub fn definir_fuso(fuso: FixedOffset) {
    FUSO.store(fuso.local_minus_utc(), Ordering::Relaxed);
}

/// Fuso pelo nome IANA das zonas brasileiras (`America/Sao_Paulo`) ou pelo deslocamento
/// (`-03:00`).
pub fn fuso_do_texto(texto: &str) -> Option<FixedOffset> {
    let horas = match texto.trim() {
        "America/Noronha" => -2,
        "America/Araguaina" | "America/Bahia" | "America/Belem" | "America/Fortaleza"
        | "America/Maceio" | "America/Recife" | "America/Santarem" | "America/Sao_Paulo" => -3,
        "America/Boa_Vista"
        | "America/Campo_Grande"
        | "America/Cuiaba"
        | "America/Manaus"
        | "America/Porto_Velho" => -4,
        "America/Eirunepe" | "America/Rio_Branco" => -5,
        outro => {
            let d = DateTime::parse_from_rfc3339(&format!("2026-01-01T00:00:00{outro}")).ok()?;
            let segundos = d.offset().local_minus_utc();
            // O leiaute da NF-e só aceita horas inteiras, de −11:00 a +12:00.
            if segundos % 3600 != 0 || !(-11..=12).contains(&(segundos / 3600)) {
                return None;
            }
            segundos / 3600
        }
    };
    FixedOffset::east_opt(horas * 3600)
}

/// Instante em UTC, guardado como texto ordenável (`2026-12-09T13:15:00Z`) e devolvido no
/// JSON com o deslocamento do fuso configurado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instante(pub DateTime<Utc>);

impl Instante {
    /// Agora, pelo relógio do sistema.
    pub fn agora() -> Self {
        Self(Utc::now())
    }

    /// Como no banco.
    pub fn banco(self) -> String {
        self.0.to_rfc3339_opts(SecondsFormat::Secs, true)
    }

    /// Com o deslocamento do fuso configurado.
    pub fn local(self) -> DateTime<FixedOffset> {
        self.0.with_timezone(&fuso())
    }
}

impl fmt::Display for Instante {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.local().to_rfc3339_opts(SecondsFormat::Secs, true))
    }
}

impl From<DateTime<Utc>> for Instante {
    fn from(d: DateTime<Utc>) -> Self {
        Self(d)
    }
}

impl Serialize for Instante {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Instante {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let texto = String::deserialize(d)?;
        DateTime::parse_from_rfc3339(texto.trim())
            .map(|d| Self(d.with_timezone(&Utc)))
            .map_err(|_| serde::de::Error::custom("use data e hora RFC 3339 com fuso"))
    }
}

impl Type<Sqlite> for Instante {
    fn type_info() -> SqliteTypeInfo {
        <String as Type<Sqlite>>::type_info()
    }

    fn compatible(ty: &SqliteTypeInfo) -> bool {
        <String as Type<Sqlite>>::compatible(ty)
    }
}

impl Encode<'_, Sqlite> for Instante {
    fn encode_by_ref(&self, buf: &mut SqliteArgumentsBuffer) -> Result<IsNull, BoxDynError> {
        <String as Encode<'_, Sqlite>>::encode(self.banco(), buf)
    }
}

impl<'r> Decode<'r, Sqlite> for Instante {
    fn decode(valor: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        let texto = <&str as Decode<Sqlite>>::decode(valor)?;
        Ok(Self(
            DateTime::parse_from_rfc3339(texto)?.with_timezone(&Utc),
        ))
    }
}

/// Início do dia (no fuso das respostas) em UTC.
pub fn inicio_do_dia(dia: NaiveDate) -> Instante {
    let meia_noite = dia.and_hms_opt(0, 0, 0).expect("meia-noite existe");
    let local = fuso()
        .from_local_datetime(&meia_noite)
        .single()
        .expect("deslocamento fixo não tem horário ambíguo");
    Instante(local.with_timezone(&Utc))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn fusos_por_nome_e_deslocamento() {
        let horas = |t: &str| fuso_do_texto(t).map(|f| f.local_minus_utc() / 3600);
        assert_eq!(horas("America/Sao_Paulo"), Some(-3));
        assert_eq!(horas("America/Manaus"), Some(-4));
        assert_eq!(horas("America/Rio_Branco"), Some(-5));
        assert_eq!(horas("-02:00"), Some(-2));
        assert_eq!(horas("-03:30"), None);
        assert_eq!(horas("America/New_York"), None);
        assert_eq!(horas(""), None);
    }

    #[test]
    fn instante_no_banco_e_na_resposta() {
        let i: Instante = serde_json::from_str("\"2026-12-09T10:15:00-03:00\"").unwrap();
        assert_eq!(i.banco(), "2026-12-09T13:15:00Z");
        assert!(serde_json::from_str::<Instante>("\"2026-12-09\"").is_err());
    }
}
