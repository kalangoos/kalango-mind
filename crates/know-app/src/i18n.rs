//! Copied from kalango-train (crates/kalango-train-app/src/i18n.rs); the catalog is split by screen (locales/pt_BR/<screen>.json).
//! UI translations, following the KalangoOS pattern (crates/kalango-i18n, as Kalango Audio and Kalango Cast do):
//! source strings are English and double as message ids (`tr("…")`); each locale has a catalog (English →
//! translation) embedded in the binary; the language is the one chosen in the system (`LANGUAGE`, `LC_ALL`,
//! `LC_MESSAGES`, `LANG`); a missing language or string falls back to English.
//!
//! Only pt_BR exists today. The other seven KalangoOS languages come later (each is one more JSON file here and one
//! more entry in [`LOCALES`]); until then those people see English.
//!
//! Placeholders are named: `trf("{n} items", ...)`.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The pt_BR catalog (`locales/pt_BR/app.json`).
const PT_BR: &[(&str, &str)] = &[
    ("app", include_str!("../locales/pt_BR/app.json")),
    ("engine", include_str!("../locales/pt_BR/engine.json")),
    ("first_use", include_str!("../locales/pt_BR/first_use.json")),
    ("forget", include_str!("../locales/pt_BR/forget.json")),
    ("explorer", include_str!("../locales/pt_BR/explorer.json")),
    ("kit", include_str!("../locales/pt_BR/kit.json")),
    ("vault", include_str!("../locales/pt_BR/vault.json")),
    ("settings", include_str!("../locales/pt_BR/settings.json")),
    ("shells", include_str!("../locales/pt_BR/shells.json")),
    ("queue", include_str!("../locales/pt_BR/queue.json")),
    ("graph", include_str!("../locales/pt_BR/graph.json")),
];

const LOCALES: &[&str] = &["pt_BR"];

static ACTIVE: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Normalizes a POSIX locale (`pt_BR.UTF-8@euro`) to a catalog name; `pt` alone maps to `pt_BR`.
pub fn normalize(locale: &str) -> Option<&'static str> {
    let base = locale.split(['.', '@']).next().unwrap_or("");
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    LOCALES.iter().copied().find(|n| *n == base).or_else(|| {
        let lang = base.split('_').next().unwrap_or("");
        LOCALES
            .iter()
            .copied()
            .find(|n| n.split('_').next() == Some(lang))
    })
}

/// The catalog chosen by the system environment (or None for English).
pub fn system_locale() -> Option<&'static str> {
    if let Ok(list) = std::env::var("LANGUAGE") {
        if let Some(l) = list.split(':').find_map(normalize) {
            return Some(l);
        }
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() {
                return normalize(&v);
            }
        }
    }
    None
}

pub fn catalog(locale: Option<&str>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if locale == Some("pt_BR") {
        for (_, json) in PT_BR {
            if let Ok(m) = serde_json::from_str::<HashMap<String, String>>(json) {
                out.extend(m);
            }
        }
    }
    out
}

fn active() -> &'static HashMap<String, String> {
    // unit tests read the English source strings, whatever the machine's language
    ACTIVE.get_or_init(|| {
        if cfg!(test) {
            HashMap::new()
        } else {
            catalog(system_locale())
        }
    })
}

/// Translates a UI string (English in the source).
pub fn tr(msgid: &str) -> &str {
    match active().get(msgid) {
        Some(t) => t.as_str(),
        None => msgid,
    }
}

/// Translates and fills named placeholders (`{name}`).
pub fn trf(msgid: &str, args: &[(&str, String)]) -> String {
    let mut s = tr(msgid).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_detection() {
        assert_eq!(normalize("pt_BR.UTF-8"), Some("pt_BR"));
        assert_eq!(normalize("pt_PT.UTF-8"), Some("pt_BR"));
        assert_eq!(normalize("en_US.UTF-8"), None);
        assert_eq!(normalize("C.UTF-8"), None);
    }
}
