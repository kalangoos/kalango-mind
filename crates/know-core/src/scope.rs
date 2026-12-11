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
    /// What an agent proposed and the person has not confirmed yet: in no agent's grant (only the person's own
    /// filter, which takes every scope in the database, sees it); `confirmar` moves it to [`Scope::Personal`].
    Pending,
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Personal => f.write_str("pessoal"),
            Self::Space(n) => write!(f, "espaco:{n}"),
            Self::Agent(n) => write!(f, "agente:{n}"),
            Self::Flow(n) => write!(f, "fluxo:{n}"),
            Self::Shared => f.write_str("compartilhado"),
            Self::Pending => f.write_str("pendente"),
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
            "pendente" => Self::Pending,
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

impl Scope {
    /// How open the scope is: shared 3; personal 2 (in every agent's grant); a space's, a flow's or an agent's 1 (one
    /// context's); pending 0 (only the person's). What already exists never moves to a more open scope by a write
    /// that merely mentions it, nor to another context's of the same openness.
    pub fn openness(&self) -> u8 {
        match self {
            Self::Shared => 3,
            Self::Personal => 2,
            Self::Space(_) | Self::Agent(_) | Self::Flow(_) => 1,
            Self::Pending => 0,
        }
    }

    /// The narrower of two scopes for something that already is in `self`: `other` only when it is strictly less
    /// open (same openness, another context: `self` stays).
    pub fn narrower(&self, other: &Scope) -> Scope {
        if other.openness() < self.openness() {
            other.clone()
        } else {
            self.clone()
        }
    }
}

/// What a caller may see: a set of scopes and a sensitivity ceiling. There is no "all" constructor besides
/// [`ScopeFilter::person`], used only by the person's own tools (CLI, app).
#[derive(Clone, Debug)]
pub struct ScopeFilter {
    scopes: Vec<Scope>,
    max_sensitivity: Sensitivity,
    whole: bool,
}

impl ScopeFilter {
    pub fn new(scopes: Vec<Scope>, max_sensitivity: Sensitivity) -> Self {
        Self {
            scopes,
            max_sensitivity,
            whole: false,
        }
    }
    /// The person sees her whole database (CLI and app).
    pub fn person(all_scopes: Vec<Scope>) -> Self {
        Self {
            whole: true,
            ..Self::new(all_scopes, Sensitivity::Sensitive)
        }
    }
    /// Whether this is the person's whole view ([`ScopeFilter::person`]). Everyone else gets answers that never
    /// depend on what they may not see: a ranking or a score computed over the whole database (BM25 counts every
    /// note) would tell how much of it hides a word.
    pub fn sees_everything(&self) -> bool {
        self.whole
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
            Scope::Pending,
        ] {
            assert_eq!(s.to_string().parse::<Scope>(), Ok(s));
        }
        assert!("agente:".parse::<Scope>().is_err());
        // never more open, never another context's
        let a1 = Scope::Agent("a1".into());
        assert_eq!(a1.narrower(&Scope::Personal), a1);
        assert_eq!(a1.narrower(&Scope::Agent("a2".into())), a1);
        assert_eq!(Scope::Personal.narrower(&a1), a1);
        assert_eq!(Scope::Shared.narrower(&Scope::Personal), Scope::Personal);
        assert_eq!(Scope::Personal.narrower(&Scope::Pending), Scope::Pending);
        assert!("agente:a b".parse::<Scope>().is_err());
        assert!("tudo".parse::<Scope>().is_err());
        // no agent's grant holds what waits for the person
        assert!(!ScopeFilter::agent_default("pendente")
            .scopes()
            .contains(&Scope::Pending));
    }
}
