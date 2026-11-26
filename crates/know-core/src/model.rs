//! Units of knowledge (docs/PLANO.md §6.1): entities and assertions as producers hand them to the store.

use crate::epistemic::{AssertionKind, Unconfirmed};
use crate::provenance::Taint;
use crate::scope::Scope;
use crate::sensitivity::Sensitivity;
use crate::time::Validity;

/// Closed list of predicates (pt-BR identifiers are data values, translated in the interface).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Predicate {
    WorksOn,
    PartOf,
    BelongsTo,
    Uses,
    Prefers,
    Avoids,
    Knows,
    LivesIn,
    DependsOn,
    Caused,
    Solves,
    FailedWith,
    HappenedIn,
    Mentions,
    LinksTo,
    RelatedTo,
}

impl Predicate {
    pub const ALL: [Predicate; 16] = [
        Self::WorksOn,
        Self::PartOf,
        Self::BelongsTo,
        Self::Uses,
        Self::Prefers,
        Self::Avoids,
        Self::Knows,
        Self::LivesIn,
        Self::DependsOn,
        Self::Caused,
        Self::Solves,
        Self::FailedWith,
        Self::HappenedIn,
        Self::Mentions,
        Self::LinksTo,
        Self::RelatedTo,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorksOn => "trabalha_em",
            Self::PartOf => "parte_de",
            Self::BelongsTo => "pertence_a",
            Self::Uses => "usa",
            Self::Prefers => "prefere",
            Self::Avoids => "evita",
            Self::Knows => "conhece",
            Self::LivesIn => "mora_em",
            Self::DependsOn => "depende_de",
            Self::Caused => "causou",
            Self::Solves => "resolve",
            Self::FailedWith => "falhou_com",
            Self::HappenedIn => "aconteceu_em",
            Self::Mentions => "menciona",
            Self::LinksTo => "liga_a",
            Self::RelatedTo => "relacionado_a",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }
    /// `mora_em` is sensitive by itself.
    pub fn min_sensitivity(self) -> Sensitivity {
        match self {
            Self::LivesIn => Sensitivity::Personal,
            _ => Sensitivity::Common,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Object {
    Entity(String),
    Value(String),
    None,
}

/// An entity a producer wants to create.
#[derive(Clone, Debug)]
pub struct NewEntity {
    pub kind: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub scope: Scope,
    pub sensitivity: Sensitivity,
    pub taint: Taint,
    pub prov_rank: u8,
}

/// An assertion a producer wants to create. `status` is [`Unconfirmed`]: no producer can ask for `confirmed`.
///
/// ```compile_fail
/// use know_core::{model::*, epistemic::*};
/// fn f(a: &mut NewAssertion) { a.status = Status::Confirmed; }
/// ```
#[derive(Clone, Debug)]
pub struct NewAssertion {
    pub subject_id: String,
    pub predicate: Predicate,
    pub label: Option<String>,
    pub object: Object,
    pub text: String,
    pub status: Unconfirmed,
    pub kind: AssertionKind,
    pub validity: Validity,
    pub scope: Scope,
    pub sensitivity: Sensitivity,
    pub taint: Taint,
}
