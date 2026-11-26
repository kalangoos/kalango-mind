//! Sensitivity (docs/PLANO.md §6.5). `segredo` is not a variant: secrets are discarded before writing, never stored.

use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub enum Sensitivity {
    #[default]
    Common = 0,
    /// Third-party names, contacts, addresses.
    Personal = 1,
    /// LGPD sensitive categories: health, finances, documents (CPF/CNPJ), belief, orientation.
    Sensitive = 2,
}

impl Sensitivity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Common => "comum",
            Self::Personal => "pessoal",
            Self::Sensitive => "sensivel",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "comum" => Self::Common,
            "pessoal" => Self::Personal,
            "sensivel" => Self::Sensitive,
            _ => return None,
        })
    }
    pub fn level(self) -> i64 {
        self as i64
    }
    pub fn from_level(n: i64) -> Option<Self> {
        Some(match n {
            0 => Self::Common,
            1 => Self::Personal,
            2 => Self::Sensitive,
            _ => return None,
        })
    }
    /// Classification only goes up ("the model only suggests, never lowers one").
    pub fn raise(self, o: Self) -> Self {
        self.max(o)
    }
}

impl fmt::Display for Sensitivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
