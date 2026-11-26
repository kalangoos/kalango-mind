//! Generated notes (docs/OBSIDIAN.md §4.2, §4.3, §7): names that never collide with the person's, the rendering
//! of an entity note, and range edits of `kalango-*` properties that change only that key's lines.

use crate::frontmatter::{self, FmState};
use know_core::Status;
use unicode_normalization::UnicodeNormalization;

pub const SUFFIX: &str = " (Kalango)";
const MAX_NAME_BYTES: usize = 120;

/// Removes `# ^ [ ] | \ / : * ? " < >`, normalizes to NFC and cuts at 120 bytes.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .nfc()
        .filter(|c| !"#^[]|\\/:*?\"<>".contains(*c) && !c.is_control())
        .collect();
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.len() > MAX_NAME_BYTES {
        let mut cut = MAX_NAME_BYTES;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s = s.trim_end().to_owned();
    }
    if s.is_empty() || s.starts_with('.') {
        s = format!("Sem nome{s}");
    }
    s
}

/// A name for a generated note that no note of the vault already has (case-insensitive, NFC): otherwise the
/// person's links would change target. `Orla` → `Orla (Kalango)` when `Orla.md` exists.
pub fn note_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = clean_name(name);
    if !taken(&base) {
        return base;
    }
    let first = format!("{base}{SUFFIX}");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|n| format!("{base} (Kalango {n})"))
        .find(|c| !taken(c))
        .unwrap_or(first)
}

/// `kalango-estado` text (a mirror).
pub fn status_label(s: Status) -> &'static str {
    match s {
        Status::Record => "registro",
        Status::Fact => "fato",
        Status::Hypothesis => "hipótese",
        Status::Confirmed => "confirmado",
    }
}

#[derive(Clone, Debug)]
pub struct Claim {
    /// Block id (`c-…`), stable per assertion.
    pub id: String,
    pub text: String,
    pub status: Status,
    pub confidence: f64,
    /// Link to the source block (`Projetos/Orla#^prazo-final`).
    pub source: Option<String>,
}

#[derive(Clone, Debug)]
pub struct EntityNote {
    pub kalango_id: String,
    pub kind: String,
    pub title: String,
    pub status: Status,
    pub confidence: f64,
    pub sources: Vec<String>,
    pub aliases: Vec<String>,
    pub confirmed_on: Option<String>,
    pub claims: Vec<Claim>,
}

fn yaml_text(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with([
            ' ', '-', '[', '{', '!', '&', '*', '#', '|', '>', '\'', '"', '%', '@', '`',
        ])
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.ends_with([' ', ':'])
        && !matches!(s, "true" | "false" | "null" | "~");
    if plain {
        s.to_owned()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// The body as the engine writes it (its SHA-256 is `kalango-hash`).
pub fn render_body(n: &EntityNote) -> String {
    let mut b = format!("# {}\n\n", n.title);
    if let Some(d) = &n.confirmed_on {
        b.push_str(&format!(
            "> [!kalango-confirmado] Confirmado por você em {d}\n\n"
        ));
    }
    for c in &n.claims {
        let state = match c.status {
            Status::Hypothesis => format!(
                "hipótese {}",
                format!("{:.2}", c.confidence).replace('.', ",")
            ),
            s => status_label(s).to_owned(),
        };
        let src = c
            .source
            .as_ref()
            .map(|s| format!(" · de [[{s}]]"))
            .unwrap_or_default();
        b.push_str(&format!(
            "- {} ({state}{src}) ^{}\n",
            c.text.replace('\n', " "),
            c.id
        ));
    }
    b
}

/// The whole generated note.
pub fn render(n: &EntityNote, instance: &str) -> String {
    let body = render_body(n);
    let mut f = String::from("---\n");
    f.push_str(&format!("kalango-id: {}\n", n.kalango_id));
    f.push_str(&format!("kalango-tipo: {}\n", yaml_text(&n.kind)));
    f.push_str(&format!("kalango-estado: {}\n", status_label(n.status)));
    f.push_str(&format!("kalango-confianca: {:.2}\n", n.confidence));
    if !n.sources.is_empty() {
        f.push_str("kalango-fontes:\n");
        for s in &n.sources {
            f.push_str(&format!("  - \"[[{s}]]\"\n"));
        }
    }
    f.push_str("kalango-gerado: true\n");
    f.push_str(&format!(
        "kalango-hash: {}\n",
        know_core::sha256_hex(body.as_bytes())
    ));
    f.push_str(&format!("kalango-instancia: {instance}\n"));
    if !n.aliases.is_empty() {
        f.push_str("aliases:\n");
        for a in &n.aliases {
            f.push_str(&format!("  - {}\n", yaml_text(a)));
        }
    }
    f.push_str(&format!(
        "tags:\n  - kalango/{}\n",
        n.kind.to_lowercase().replace(' ', "-")
    ));
    f.push_str("---\n");
    f + &body
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("only kalango-* keys are written by the engine")]
    NotOurs,
    #[error(
        "the properties block cannot be edited safely ({0}): the engine does not edit it and warns"
    )]
    NotEditable(&'static str),
}

/// Sets `key` (a `kalango-*` key) to `value` (one YAML value, already formatted) by swapping only that key's lines;
/// a new key goes right before the closing `---`; a note without properties gets a block at the top (after the
/// BOM). Everything else keeps its bytes.
pub fn set_kalango_property(text: &str, key: &str, value: &str) -> Result<String, EditError> {
    if !key.starts_with("kalango-") {
        return Err(EditError::NotOurs);
    }
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let fm = frontmatter::parse(text, bom, &Default::default());
    let nl = if text.contains("\r\n")
        && text.matches("\r\n").count() * 2 >= text.matches('\n').count()
    {
        "\r\n"
    } else {
        "\n"
    };
    let line = format!("{key}: {value}{nl}")
        .replace('\n', nl)
        .replace("\r\r\n", "\r\n");
    match fm.state {
        FmState::Open => Err(EditError::NotEditable("frontmatter_aberto")),
        FmState::NotEditable => Err(EditError::NotEditable("frontmatter_nao_editavel")),
        FmState::Absent => Ok(format!(
            "{}---{nl}{line}---{nl}{}",
            &text[..bom],
            &text[bom..]
        )),
        FmState::Ok => {
            let (a, b) = match fm.get(key) {
                Some(p) => p.span,
                None => (fm.closing_start, fm.closing_start),
            };
            Ok(format!("{}{line}{}", &text[..a], &text[b..]))
        }
    }
}

/// Recomputes `kalango-hash` for a generated note whose body changed (after a merge).
pub fn rehash(text: &str) -> Result<String, EditError> {
    let fm = frontmatter::parse(text, 0, &Default::default());
    let h = know_core::sha256_hex(&text.as_bytes()[fm.body_start..]);
    set_kalango_property(text, "kalango-hash", &h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_collide() {
        let taken = |s: &str| ["orla", "orla (kalango)"].contains(&know_core::norm(s).as_str());
        assert_eq!(note_name("Farol", taken), "Farol");
        assert_eq!(
            note_name("ORLA", |s: &str| know_core::norm(s) == "orla"),
            "ORLA (Kalango)"
        );
        assert_eq!(note_name("Orla", taken), "Orla (Kalango 2)");
        assert_eq!(clean_name("a/b: c#d?"), "ab cd");
        assert!(clean_name(&"é".repeat(100)).len() <= 120);
    }

    #[test]
    fn rendered_note_hash_matches_body() {
        let n = EntityNote {
            kalango_id: "ent-1".into(),
            kind: "projeto".into(),
            title: "Orla".into(),
            status: Status::Confirmed,
            confidence: 0.93,
            sources: vec!["Projetos/Orla".into()],
            aliases: vec!["Projeto Orla".into()],
            confirmed_on: Some("12/11/2026".into()),
            claims: vec![Claim {
                id: "c-7f3a9b".into(),
                text: "Talvez use a biblioteca [[Tecido]]".into(),
                status: Status::Hypothesis,
                confidence: 0.62,
                source: None,
            }],
        };
        let t = render(&n, "inst-81d0");
        assert!(t.contains("(hipótese 0,62) ^c-7f3a9b\n"));
        let fm = crate::frontmatter::parse(&t, 0, &Default::default());
        assert_eq!(fm.state, FmState::Ok);
        assert_eq!(
            fm.text("kalango-hash").unwrap(),
            know_core::sha256_hex(&t.as_bytes()[fm.body_start..])
        );
    }

    #[test]
    fn property_edit_changes_only_its_lines() {
        let t =
            "---\ntitulo: \"x\"   # comentário\nkalango-estado: fato\nlista:\n  - a\n---\ncorpo\n";
        let e = set_kalango_property(t, "kalango-estado", "hipótese").unwrap();
        assert_eq!(
            e,
            t.replace("kalango-estado: fato", "kalango-estado: hipótese")
        );
        let n = set_kalango_property(t, "kalango-id", "ent-1").unwrap();
        assert_eq!(n, t.replace("  - a\n---", "  - a\nkalango-id: ent-1\n---"));
        let crlf = "---\r\na: 1\r\n---\r\nx\r\n";
        assert_eq!(
            set_kalango_property(crlf, "kalango-id", "e").unwrap(),
            "---\r\na: 1\r\nkalango-id: e\r\n---\r\nx\r\n"
        );
        assert_eq!(
            set_kalango_property("\u{feff}# t\n", "kalango-id", "e").unwrap(),
            "\u{feff}---\nkalango-id: e\n---\n# t\n"
        );
        assert_eq!(
            set_kalango_property(t, "titulo", "y"),
            Err(EditError::NotOurs)
        );
        assert!(set_kalango_property("---\na: &x 1\n---\n", "kalango-id", "e").is_err());
        assert!(set_kalango_property("---\na: 1\n", "kalango-id", "e").is_err());
    }
}
