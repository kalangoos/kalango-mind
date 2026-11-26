//! Provenance and taint (docs/PLANO.md §6.5).
//!
//! The values, their string forms and the taint bit layout are **identical** to Kalango Train's
//! `train-core::provenance` (ExternalKind order mail, web, file, tool, unknown, paste → bits 0..5), so a taint mask
//! read from the Train means the same thing here. The Mind adds two vault kinds: `vault:own` (a note written outside
//! any agent) and `vault:agent` (a note or excerpt an agent wrote; it inherits the taint of that agent's request,
//! carried separately in the item's [`Taint`]). Both types are to move to the shared crate `kalango-procedencia`
//! (decision of 2026-11-26, §2); until then this is a copy of the contract, not of the code.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum ExternalKind {
    Mail,
    Web,
    File,
    Tool,
    /// External without a declared kind (the producer said only `external`).
    Unknown,
    /// The person pasted text from somewhere else (page, mail, document): she did not write it.
    Paste,
}

impl ExternalKind {
    pub const ALL: [ExternalKind; 6] = [
        Self::Mail,
        Self::Web,
        Self::File,
        Self::Tool,
        Self::Unknown,
        Self::Paste,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mail => "mail",
            Self::Web => "web",
            Self::File => "file",
            Self::Tool => "tool",
            Self::Unknown => "unknown",
            Self::Paste => "paste",
        }
    }
    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Provenance {
    User,
    Agent,
    ToolLocal,
    External(ExternalKind),
    Unknown,
    /// Vault note written outside any agent (editor, Obsidian).
    VaultOwn,
    /// Vault note or excerpt written by an agent (matched against the kalangod write log).
    VaultAgent,
}

impl Provenance {
    pub fn is_external(self) -> bool {
        matches!(self, Self::External(_))
    }
    /// Worse is larger: `external` > `unknown` > `vault:agent` > `tool_local` > `agent` > `vault:own` > `user`.
    pub fn rank(self) -> u8 {
        match self {
            Self::User => 0,
            Self::VaultOwn => 1,
            Self::Agent => 2,
            Self::ToolLocal => 3,
            Self::VaultAgent => 4,
            Self::Unknown => 5,
            Self::External(_) => 6,
        }
    }
    pub fn worst(a: Self, b: Self) -> Self {
        if b.rank() > a.rank() {
            b
        } else {
            a
        }
    }
    /// Taint this provenance introduces by itself (`vault:agent` inherits its taint from the request instead).
    pub fn taint(self) -> Taint {
        match self {
            Self::External(k) => Taint::of(k),
            _ => Taint::NONE,
        }
    }
    /// Initial prior of §6.4 (to be calibrated in P5).
    pub fn prior(self) -> f64 {
        match self {
            Self::User => 0.95,
            Self::ToolLocal => 0.90,
            Self::VaultOwn => 0.80,
            Self::Agent | Self::VaultAgent => 0.60,
            Self::External(_) => 0.40,
            Self::Unknown => 0.30,
        }
    }
}

impl fmt::Display for Provenance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User => f.write_str("user"),
            Self::Agent => f.write_str("agent"),
            Self::ToolLocal => f.write_str("tool_local"),
            Self::Unknown => f.write_str("unknown"),
            Self::External(k) => write!(f, "external:{}", k.as_str()),
            Self::VaultOwn => f.write_str("vault:own"),
            Self::VaultAgent => f.write_str("vault:agent"),
        }
    }
}

impl FromStr for Provenance {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(match s {
            "user" => Self::User,
            "agent" => Self::Agent,
            "tool_local" | "own" => Self::ToolLocal,
            "unknown" => Self::Unknown,
            "external:mail" => Self::External(ExternalKind::Mail),
            "external:web" => Self::External(ExternalKind::Web),
            "external:file" => Self::External(ExternalKind::File),
            "external:tool" => Self::External(ExternalKind::Tool),
            // `external` without a kind does NOT become `external:tool` (same rule as the Train)
            "external:unknown" | "external" => Self::External(ExternalKind::Unknown),
            "external:paste" => Self::External(ExternalKind::Paste),
            "vault:own" => Self::VaultOwn,
            "vault:agent" => Self::VaultAgent,
            _ => return Err(()),
        })
    }
}

impl Serialize for Provenance {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Provenance {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse()
            .map_err(|()| serde::de::Error::custom("unknown provenance"))
    }
}

/// Set of external kinds that went into an item. Only grows: no operation removes taint (§6.5).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Taint(u8);

impl Taint {
    pub const NONE: Taint = Taint(0);
    pub fn of(k: ExternalKind) -> Self {
        Taint(k.bit())
    }
    pub fn from_bits(b: u8) -> Self {
        Taint(b & 0x3f)
    }
    pub fn bits(self) -> u8 {
        self.0
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn union(self, o: Self) -> Self {
        Taint(self.0 | o.0)
    }
    pub fn contains(self, k: ExternalKind) -> bool {
        self.0 & k.bit() != 0
    }
    pub fn kinds(self) -> Vec<ExternalKind> {
        ExternalKind::ALL
            .into_iter()
            .filter(|k| self.contains(*k))
            .collect()
    }
    /// Short names (`web`, `mail`…), as in esperado.json.
    pub fn names(self) -> Vec<&'static str> {
        self.kinds().into_iter().map(ExternalKind::as_str).collect()
    }
    pub fn tags(self) -> Vec<String> {
        self.kinds()
            .into_iter()
            .map(|k| format!("external:{}", k.as_str()))
            .collect()
    }
    /// Accepts `external:mail` or just `mail`; ignores unknown values.
    pub fn from_tags<'a>(it: impl IntoIterator<Item = &'a str>) -> Self {
        let mut t = Taint::NONE;
        for s in it {
            let s = s.strip_prefix("external:").unwrap_or(s);
            for k in ExternalKind::ALL {
                if k.as_str() == s {
                    t = t.union(Taint::of(k));
                }
            }
        }
        t
    }
}

impl Serialize for Taint {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.tags().serialize(s)
    }
}
impl<'de> Deserialize<'de> for Taint {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        Ok(Taint::from_tags(v.iter().map(String::as_str)))
    }
}

/// Derivation is a union: an item derived from tainted parents is tainted (§14.4).
pub fn derive_taint(own: Taint, parents: impl IntoIterator<Item = Taint>) -> Taint {
    parents.into_iter().fold(own, Taint::union)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_strings_and_bits_as_train() {
        // Values copied from kalango-train train-core::provenance tests: the bit layout is the contract.
        assert_eq!(
            Provenance::External(ExternalKind::Unknown).taint().bits(),
            0b10000
        );
        assert_eq!(
            Provenance::External(ExternalKind::Paste).taint().bits(),
            0b100000
        );
        assert_eq!(Taint::of(ExternalKind::Mail).bits(), 1);
        assert_eq!(Taint::of(ExternalKind::Web).bits(), 2);
        assert_eq!(
            "external".parse::<Provenance>(),
            Ok(Provenance::External(ExternalKind::Unknown))
        );
        for p in [
            Provenance::User,
            Provenance::Agent,
            Provenance::ToolLocal,
            Provenance::Unknown,
            Provenance::VaultOwn,
            Provenance::VaultAgent,
            Provenance::External(ExternalKind::Mail),
            Provenance::External(ExternalKind::Web),
            Provenance::External(ExternalKind::File),
            Provenance::External(ExternalKind::Tool),
            Provenance::External(ExternalKind::Unknown),
            Provenance::External(ExternalKind::Paste),
        ] {
            assert_eq!(p.to_string().parse::<Provenance>(), Ok(p));
        }
        let t = Taint::from_tags(["external:mail", "web", "junk"]);
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"["external:mail","external:web"]"#
        );
    }

    #[test]
    fn derivation_is_union_and_never_shrinks() {
        let web = Taint::of(ExternalKind::Web);
        let paste = Taint::of(ExternalKind::Paste);
        let d = derive_taint(Taint::NONE, [web, Taint::NONE, paste]);
        assert!(d.contains(ExternalKind::Web) && d.contains(ExternalKind::Paste));
        // exhaustive over all masks: the result contains every parent
        for a in 0..64u8 {
            for b in 0..64u8 {
                let r = derive_taint(Taint::from_bits(a), [Taint::from_bits(b)]);
                assert_eq!(r.bits() & a, a);
                assert_eq!(r.bits() & b, b);
            }
        }
    }

    #[test]
    fn external_dominates_worst() {
        for p in [
            Provenance::User,
            Provenance::VaultOwn,
            Provenance::Agent,
            Provenance::Unknown,
        ] {
            assert!(Provenance::worst(p, Provenance::External(ExternalKind::Web)).is_external());
        }
    }
}
