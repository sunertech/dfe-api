//! `Escala4`: decimal guardado como `INTEGER` com 4 casas implícitas (valor × 10.000), decisão
//! A2. Ex.: R$ 12,50 → `125000`; 0,9% → `9000`.

use std::fmt;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Casas decimais implícitas.
pub const CASAS: u32 = 4;

/// Valor com 4 casas implícitas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, sqlx::Type)]
#[sqlx(transparent)]
pub struct Escala4(i64);

/// Valor que não cabe na escala.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroEscala {
    /// Mais de 4 casas decimais significativas (nunca arredonda em silêncio).
    #[error("{0} tem mais de 4 casas decimais")]
    CasasDemais(Decimal),
    /// Fora do limite de um `i64` com 4 casas.
    #[error("{0} é grande demais")]
    ForaDoLimite(Decimal),
    /// Texto que não é número.
    #[error("'{0}' não é um número decimal")]
    Invalido(String),
}

impl Escala4 {
    /// Zero.
    pub const ZERO: Self = Self(0);

    /// A partir do valor guardado no banco (já multiplicado por 10.000).
    pub const fn de_bruto(bruto: i64) -> Self {
        Self(bruto)
    }

    /// Valor guardado no banco.
    pub const fn bruto(self) -> i64 {
        self.0
    }

    /// Converte um `Decimal` exato (zeros à direita não contam como casas).
    pub fn de_decimal(valor: Decimal) -> Result<Self, ErroEscala> {
        let mut normal = valor.normalize();
        if normal.scale() > CASAS {
            return Err(ErroEscala::CasasDemais(valor));
        }
        normal.rescale(CASAS);
        i64::try_from(normal.mantissa())
            .map(Self)
            .map_err(|_| ErroEscala::ForaDoLimite(valor))
    }

    /// Valor como `Decimal` (com 4 casas).
    pub fn para_decimal(self) -> Decimal {
        Decimal::new(self.0, CASAS)
    }
}

impl TryFrom<Decimal> for Escala4 {
    type Error = ErroEscala;

    fn try_from(valor: Decimal) -> Result<Self, Self::Error> {
        Self::de_decimal(valor)
    }
}

impl From<Escala4> for Decimal {
    fn from(valor: Escala4) -> Self {
        valor.para_decimal()
    }
}

impl FromStr for Escala4 {
    type Err = ErroEscala;

    /// Aceita ponto como separador decimal (`"12.50"`, `"-0.9"`, `"18"`).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let texto = s.trim();
        let valor =
            Decimal::from_str_exact(texto).map_err(|_| ErroEscala::Invalido(texto.into()))?;
        Self::de_decimal(valor)
    }
}

impl fmt::Display for Escala4 {
    /// Sem zeros à direita: `125000` → `12.5`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.para_decimal().normalize())
    }
}

impl Serialize for Escala4 {
    /// Como **string** decimal, nunca número de ponto flutuante (plano §11).
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Escala4 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let texto = String::deserialize(d)?;
        texto.parse().map_err(serde::de::Error::custom)
    }
}
