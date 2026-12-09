//! Enumerações guardadas como texto no banco (com `CHECK`) e usadas no JSON.

use serde::{Deserialize, Serialize};

/// Declara uma enumeração guardada como texto: a mesma grafia no banco e no JSON.
macro_rules! enum_texto {
    ($(#[$doc:meta])* $nome:ident { $($(#[$vdoc:meta])* $variante:ident = $texto:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
        #[serde(rename_all = "snake_case")]
        pub enum $nome {
            $($(#[$vdoc])* #[serde(rename = $texto)] #[sqlx(rename = $texto)] $variante),+
        }

        impl $nome {
            /// Grafia no banco e no JSON.
            pub const fn texto(self) -> &'static str {
                match self { $(Self::$variante => $texto),+ }
            }
        }

        impl std::fmt::Display for $nome {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.texto())
            }
        }

        impl std::str::FromStr for $nome {
            type Err = String;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($texto => Ok(Self::$variante),)+
                    _ => Err(format!("use um de: {}", [$($texto),+].join(", "))),
                }
            }
        }
    };
}
pub(crate) use enum_texto;

enum_texto! {
    /// Ambiente da SEFAZ.
    Ambiente {
        /// Produção.
        Producao = "producao",
        /// Homologação.
        Homologacao = "homologacao",
    }
}

impl From<Ambiente> for dfe::comum::Ambiente {
    fn from(a: Ambiente) -> Self {
        match a {
            Ambiente::Producao => Self::Producao,
            Ambiente::Homologacao => Self::Homologacao,
        }
    }
}

enum_texto! {
    /// Modelo do documento.
    Modelo {
        /// NF-e (55).
        Nfe = "nfe",
        /// NFC-e (65).
        Nfce = "nfce",
        /// NFS-e Padrão Nacional.
        Nfse = "nfse",
    }
}

impl Modelo {
    /// Modelo da Lib (`None` na NFS-e, que não tem `mod`).
    pub fn da_lib(self) -> Option<dfe::comum::Modelo> {
        match self {
            Self::Nfe => Some(dfe::comum::Modelo::Nfe),
            Self::Nfce => Some(dfe::comum::Modelo::Nfce),
            Self::Nfse => None,
        }
    }
}

enum_texto! {
    /// Regime tributário do emitente (CRT).
    Regime {
        /// CRT 1.
        Simples = "simples",
        /// CRT 2.
        SimplesExcesso = "simples_excesso",
        /// CRT 3.
        Normal = "normal",
        /// CRT 4.
        Mei = "mei",
    }
}

impl From<Regime> for dfe::comum::Regime {
    fn from(r: Regime) -> Self {
        match r {
            Regime::Simples => Self::SimplesNacional,
            Regime::SimplesExcesso => Self::SimplesExcessoSublimite,
            Regime::Normal => Self::Normal,
            Regime::Mei => Self::Mei,
        }
    }
}

enum_texto! {
    /// Tipo do cliente.
    TipoPessoa {
        /// Pessoa física (CPF).
        Fisica = "fisica",
        /// Pessoa jurídica (CNPJ).
        Juridica = "juridica",
        /// Estrangeiro.
        Estrangeiro = "estrangeiro",
    }
}

enum_texto! {
    /// Indicador da IE do destinatário.
    IndicadorIe {
        /// Contribuinte do ICMS.
        Contribuinte = "contribuinte",
        /// Contribuinte isento de inscrição.
        Isento = "isento",
        /// Não contribuinte.
        NaoContribuinte = "nao_contribuinte",
    }
}

impl From<IndicadorIe> for dfe::comum::IndicadorIe {
    fn from(i: IndicadorIe) -> Self {
        match i {
            IndicadorIe::Contribuinte => Self::Contribuinte,
            IndicadorIe::Isento => Self::Isento,
            IndicadorIe::NaoContribuinte => Self::NaoContribuinte,
        }
    }
}
