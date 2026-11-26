//! Evidence (docs/PLANO.md §6.4).

use crate::provenance::{Provenance, Taint};
use crate::time::Nanos;

/// Maximum characters of the literal quote kept with an evidence.
pub const MAX_QUOTE_CHARS: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SourceKind {
    VaultBlock,
    ConversationTurn,
    PersonStatement,
    TraceSpan,
    Episode,
    FileRange,
    WebPage,
    Mail,
    SystemObservation,
    DerivedFrom,
}

impl SourceKind {
    pub const ALL: [SourceKind; 10] = [
        Self::VaultBlock,
        Self::ConversationTurn,
        Self::PersonStatement,
        Self::TraceSpan,
        Self::Episode,
        Self::FileRange,
        Self::WebPage,
        Self::Mail,
        Self::SystemObservation,
        Self::DerivedFrom,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VaultBlock => "vault_block",
            Self::ConversationTurn => "conversation_turn",
            Self::PersonStatement => "person_statement",
            Self::TraceSpan => "trace_span",
            Self::Episode => "episode",
            Self::FileRange => "file_range",
            Self::WebPage => "web_page",
            Self::Mail => "mail",
            Self::SystemObservation => "system_observation",
            Self::DerivedFrom => "derived_from",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Clone, Debug)]
pub struct NewEvidence {
    pub source_kind: SourceKind,
    /// Path + `^block`, `trace_id` + `span_id`, URL + hash…
    pub source_ref: String,
    pub quote: String,
    pub source_sha256: String,
    pub provenance: Provenance,
    pub taint: Taint,
    pub captured_ns: Nanos,
    pub expires_ns: Option<Nanos>,
    /// `suporte` of §6.4: 1 for a literal statement.
    pub support: f64,
}

/// Cuts a quote to [`MAX_QUOTE_CHARS`] characters (on a char boundary).
pub fn clip_quote(q: &str) -> String {
    match q.char_indices().nth(MAX_QUOTE_CHARS) {
        Some((i, _)) => q[..i].to_owned(),
        None => q.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clip() {
        let s = "é".repeat(500);
        assert_eq!(super::clip_quote(&s).chars().count(), 400);
        assert_eq!(super::clip_quote("abc"), "abc");
    }
}
