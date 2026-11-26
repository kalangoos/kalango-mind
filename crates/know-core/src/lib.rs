//! Kalango Mind: the knowledge model (docs/PLANO.md §6).
//!
//! - [`epistemic`]: record / fact / hypothesis / confirmed, with `Confirmed` buildable only from a person's action.
//! - [`provenance`]: provenance and taint with the same values as Kalango Train (`train-core::provenance`), plus
//!   the two vault kinds (`vault:own`, `vault:agent`).
//! - [`time`]: bitemporal validity; [`evidence`] and [`confidence`] (a pure, explainable function);
//!   [`scope`] and [`sensitivity`]; [`privacy`] (secret redaction and personal-data detectors) and
//!   [`defense`] (orders hidden in external content); [`i18n`] (`tr`).

pub mod confidence;
pub mod defense;
pub mod epistemic;
pub mod evidence;
pub mod i18n;
pub mod ids;
pub mod model;
pub mod privacy;
pub mod provenance;
pub mod scope;
pub mod sensitivity;
pub mod time;

pub use epistemic::{
    ActionKind, ActionOrigin, Approval, ApprovalProof, AssertionKind, Candidate, ConfirmError, Confirmation,
    PersonAction, RestoreError, Status, Unconfirmed,
};
pub use provenance::{ExternalKind, Provenance, Taint};
pub use scope::{Scope, ScopeFilter};
pub use sensitivity::Sensitivity;
pub use time::{Nanos, Validity};

/// SHA-256 as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Normalized form used for comparisons (names, aliases, tags, paths): NFC + lowercase. The disk keeps what the
/// person wrote (docs/OBSIDIAN.md §1.6).
pub fn norm(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfc().collect::<String>().to_lowercase()
}

/// Lowercase without accents (aliases table `norm`, §6.7).
pub fn fold(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect::<String>()
        .to_lowercase()
}
