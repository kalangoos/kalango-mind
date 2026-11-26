//! Scopes (docs/PLANO.md §6.6). Every item has exactly one owner scope; queries carry the caller's filter, applied
//! in SQL by the store.

use crate::Sensitivity;
use std::fmt;
use std::str::FromStr;

#[derive(Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Scope {
    /// The person.
    Personal,
    Space(String),
    Agent(String),
    Flow(String),
    Shared,
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Personal => f.write_str("pessoal"),
            Self::Space(n) => write!(f, "espaco:{n}"),
            Self::Agent(n) => write!(f, "agente:{n}"),
            Self::Flow(n) => write!(f, "fluxo:{n}"),
            Self::Shared => f.write_str("compartilhado"),
        }
    }
}

impl FromStr for Scope {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let named = |p: &str| -> Option<String> {
            s.strip_prefix(p)
                .filter(|n| !n.is_empty() && !n.contains(char::is_whitespace))
                .map(str::to_owned)
        };
        Ok(match s {
            "pessoal" => Self::Personal,
            "compartilhado" => Self::Shared,
            _ => {
                if let Some(n) = named("espaco:") {
                    Self::Space(n)
                } else if let Some(n) = named("agente:") {
                    Self::Agent(n)
                } else if let Some(n) = named("fluxo:") {
                    Self::Flow(n)
                } else {
                    return Err(());
                }
            }
        })
    }
}

/// What a caller may see: a set of scopes and a sensitivity ceiling. There is no "all" constructor besides
/// [`ScopeFilter::person`], used only by the person's own tools (CLI, app).
#[derive(Clone, Debug)]
pub struct ScopeFilter {
    scopes: Vec<Scope>,
    max_sensitivity: Sensitivity,
}

impl ScopeFilter {
    pub fn new(scopes: Vec<Scope>, max_sensitivity: Sensitivity) -> Self {
        Self {
            scopes,
            max_sensitivity,
        }
    }
    /// The person sees her whole database (CLI and app).
    pub fn person(all_scopes: Vec<Scope>) -> Self {
        Self::new(all_scopes, Sensitivity::Sensitive)
    }
    /// Default grant for an agent (§6.6): `comum` and `pessoal` of `pessoal` plus its own scope.
    pub fn agent_default(agent_id: &str) -> Self {
        Self::new(
            vec![Scope::Personal, Scope::Agent(agent_id.to_owned())],
            Sensitivity::Personal,
        )
    }
    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }
    pub fn max_sensitivity(&self) -> Sensitivity {
        self.max_sensitivity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for s in [
            Scope::Personal,
            Scope::Shared,
            Scope::Space("trabalho".into()),
            Scope::Agent("a1".into()),
            Scope::Flow("f".into()),
        ] {
            assert_eq!(s.to_string().parse::<Scope>(), Ok(s));
        }
        assert!("agente:".parse::<Scope>().is_err());
        assert!("agente:a b".parse::<Scope>().is_err());
        assert!("tudo".parse::<Scope>().is_err());
    }
}
