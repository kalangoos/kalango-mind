//! Texts for people: `tr("English")` returns the pt-BR translation from `locales/pt_BR.json` (pt-BR first: it is
//! the default whenever the locale is not English). Placeholders are `{name}` and filled by [`trf`].

use std::collections::HashMap;
use std::sync::OnceLock;

static CATALOG_PT_BR: &str = include_str!("../locales/pt_BR.json");

fn catalog() -> &'static HashMap<String, String> {
    static C: OnceLock<HashMap<String, String>> = OnceLock::new();
    C.get_or_init(|| serde_json::from_str(CATALOG_PT_BR).expect("locales/pt_BR.json is valid JSON"))
}

/// `true` when the person's locale asks for English (`KALANGO_LANG`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
fn english() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(|| {
        ["KALANGO_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .is_some_and(|v| v.starts_with("en"))
    })
}

/// Translation of `msgid` (pt-BR unless the locale is English). A msgid missing from the catalog is a bug caught
/// by the catalog test; at runtime it falls back to the English text.
pub fn tr(msgid: &'static str) -> &'static str {
    if english() {
        return msgid;
    }
    catalog().get(msgid).map(String::as_str).unwrap_or(msgid)
}

/// [`tr`] with `{name}` placeholders.
pub fn trf(msgid: &'static str, args: &[(&str, String)]) -> String {
    let mut s = tr(msgid).to_owned();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// Every msgid of the catalog (for the test that scans the sources).
pub fn catalog_ids() -> Vec<&'static str> {
    catalog().keys().map(String::as_str).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_parses_and_has_no_empty_translation() {
        for (k, v) in super::catalog() {
            assert!(!v.trim().is_empty(), "{k}");
            // placeholders survive translation
            for p in k
                .split('{')
                .skip(1)
                .filter_map(|x| x.split_once('}'))
                .map(|x| x.0)
            {
                assert!(
                    v.contains(&format!("{{{p}}}")),
                    "{k}: {{{p}}} missing in translation"
                );
            }
        }
    }
}
