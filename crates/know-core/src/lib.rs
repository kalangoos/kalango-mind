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
pub mod markdown;
pub mod model;
pub mod privacy;
pub mod provenance;
pub mod scope;
pub mod sensitivity;
pub mod time;

pub use epistemic::{
    ActionKind, ActionOrigin, Approval, ApprovalProof, AssertionKind, Candidate, ConfirmError,
    Confirmation, PersonAction, RestoreError, Status, Unconfirmed,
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

/// HMAC-SHA-256 (RFC 2104) as lowercase hex.
pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |b: u8| k.iter().map(|x| x ^ b).collect::<Vec<u8>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(msg)
        .finalize();
    let outer = Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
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
    // (ASCII has no marks to take off: lowercase is all of it, without decomposing)
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect::<String>()
        .to_lowercase()
}

/// A text as it is seen, for looking up what she forgot or turned down: without invisible characters, NFKC-folded and
/// its look-alike letters as the Latin ones ([`defense::visible`]: `Jos\u{E0100}é` and `Јosé`, a Cyrillic `Ј`, show
/// `José`), folded ([`fold`]), and its look-alike letters mapped again once folded.
pub fn seen_form(s: &str) -> String {
    // (ASCII is seen as it is written: no invisible, wide or look-alike letter in it)
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    defense::latin_skeleton(&fold(&defense::visible(s)))
}

/// A text as search reads it, and as it is seen: its words only (split at any sign, one space between), as
/// [`seen_form`] reads it: `Trabalha na Fundação de Saúde.` and `trabalha na fundacao de saude` read the same. What a
/// forgotten text and a proposal she turned down are also kept and looked up by.
pub fn words_form(s: &str) -> String {
    seen_form(s)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod words_form_tests {
    /// ASCII takes a short way through `fold`, `seen_form` and `defense::visible`; it reads as the long way reads it
    /// (an `é` after it sends the text the long way, and its `e` is cut off again).
    #[test]
    fn ascii_reads_the_same_the_short_way() {
        for c in (0u8..128).map(char::from) {
            for s in [c.to_string(), format!("Ab{c}Z9 {c}")] {
                let long = |f: fn(&str) -> String| {
                    let mut out = f(&format!("{s}é"));
                    out.pop();
                    out
                };
                assert_eq!(super::fold(&s), long(super::fold), "{s:?}");
                assert_eq!(super::seen_form(&s), long(super::seen_form), "{s:?}");
                assert_eq!(
                    super::defense::visible(&s),
                    long(super::defense::visible),
                    "{s:?}"
                );
            }
        }
    }

    #[test]
    fn a_text_reads_as_its_words() {
        for s in [
            "Trabalha na Fundação de Saúde.",
            "trabalha na fundacao de saude",
            "  TRABALHA   na Fundação\u{200b} de Saúde!! ",
            "Trabalha, na (Fundação) de Saúde",
            // (as it is seen: a variation selector, a Hangul filler, look-alike letters, full-width ones)
            "Trab\u{E0100}alha na Fundação de Sa\u{3164}úde",
            "\u{0422}rabalha na Fundaçã\u{043E} de Saúde",
            "Ｔｒａｂａｌｈａ na Fundação de Saúde",
        ] {
            assert_eq!(
                super::words_form(s),
                "trabalha na fundacao de saude",
                "{s:?}"
            );
        }
        assert_ne!(
            super::words_form("Trabalha na Fundação de Saúde"),
            super::words_form("Trabalha na Fundação da Saúde")
        );
        assert_eq!(super::words_form("--- ***"), "");
    }
}

#[cfg(test)]
mod hmac_tests {
    #[test]
    fn rfc4231_case_2() {
        assert_eq!(
            super::hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
