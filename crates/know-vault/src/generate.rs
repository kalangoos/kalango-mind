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
    /// Written with what is sensitive (`--include-sensitive`): the note says so (`kalango-sensivel`), so another
    /// installation that reads it, or this one once she moves it, never reads it as its words alone say.
    pub sensitive: bool,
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
    if n.sensitive {
        f.push_str("kalango-sensivel: true\n");
    }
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
    #[error(
        "the person removed a kalango marker: the engine stops writing in this note and warns"
    )]
    MarkerRemoved,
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
    set_kalango_property(text, know_store::GENERATED_HASH, &h)
}

/// Opening marker of the delimited section (an Obsidian comment, hidden in reading view).
pub const SECTION_START: &str =
    "%% kalango:inicio — gerado pelo Kalango Mind; edições aqui viram pedidos na fila %%";
pub const SECTION_END: &str = "%% kalango:fim %%";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Absent,
    /// Byte range of the lines between the markers (after the start line's break, up to the end line).
    Present {
        inner: (usize, usize),
    },
    /// Only one marker is there, or they are out of order.
    Broken,
}

/// Finds the delimited section (docs/OBSIDIAN.md §4.3) outside code, code read as the note's reader reads it
/// (`know_core::markdown::mask`, after the properties): a ``` inside a `~~~~` block, or a ``` with text after it,
/// closes nothing.
pub fn find_section(text: &str) -> Section {
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let from = frontmatter::parse(text, bom, &Default::default()).body_start;
    let masked = know_core::markdown::mask(text, from);
    let mut start = None;
    let mut end = None;
    for &(s, e, br, kind) in &masked.line_kinds {
        if kind == know_core::markdown::LineKind::Code {
            continue;
        }
        let l = text[s..e].trim_end();
        if l.starts_with("%% kalango:inicio") && l.ends_with("%%") {
            if start.is_some() {
                return Section::Broken;
            }
            start = Some(br);
        } else if l == SECTION_END {
            if end.is_some() || start.is_none() {
                return Section::Broken;
            }
            end = Some(s);
        }
    }
    match (start, end) {
        (None, None) => Section::Absent,
        (Some(a), Some(b)) => Section::Present { inner: (a, b) },
        _ => Section::Broken,
    }
}

/// The text between the markers.
pub fn section_text(text: &str) -> Option<&str> {
    match find_section(text) {
        Section::Present { inner } => Some(&text[inner.0..inner.1]),
        _ => None,
    }
}

/// Writes `lines` as the delimited section of a person's note: only the bytes between the markers change. A note
/// without the section gets it at the end, once: if the person removed a marker (or both, after the engine had
/// written it, `had_section`), the engine refuses and never recreates it on its own.
pub fn set_kalango_section(
    text: &str,
    lines: &[String],
    had_section: bool,
) -> Result<String, EditError> {
    let nl = if text.contains("\r\n")
        && text.matches("\r\n").count() * 2 >= text.matches('\n').count()
    {
        "\r\n"
    } else {
        "\n"
    };
    let body: String = lines
        .iter()
        .map(|l| format!("{}{nl}", l.replace(['\r', '\n'], " ")))
        .collect();
    match find_section(text) {
        Section::Present { inner } => Ok(format!("{}{body}{}", &text[..inner.0], &text[inner.1..])),
        Section::Broken => Err(EditError::MarkerRemoved),
        Section::Absent if had_section => Err(EditError::MarkerRemoved),
        Section::Absent => {
            let mut out = text.to_owned();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(nl);
            }
            if !out.is_empty() && !out.ends_with(&format!("{nl}{nl}")) {
                out.push_str(nl);
            }
            Ok(format!("{out}{SECTION_START}{nl}{body}{SECTION_END}{nl}"))
        }
    }
}

/// Requests from the person's edits inside the section (`base` = what the engine wrote there last).
pub fn section_requests(base_inner: &str, disk: &str) -> Result<Vec<String>, EditError> {
    let now = section_text(disk).ok_or(EditError::MarkerRemoved)?;
    Ok(crate::merge::person_requests(base_inner, now))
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
            sensitive: false,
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

#[cfg(test)]
mod section_tests {
    use super::*;

    fn lines() -> Vec<String> {
        vec!["- Ligado a [[Ana Tavares]] (confirmado) ^c-1a2b3c".into()]
    }

    #[test]
    fn section_is_added_once_and_replaced_in_place() {
        let t = "# Nota\n\nTexto da pessoa.   \n";
        let a = set_kalango_section(t, &lines(), false).unwrap();
        assert!(a.starts_with(t), "the person's bytes stay as they are");
        assert!(a.ends_with(&format!(
            "\n{SECTION_START}\n- Ligado a [[Ana Tavares]] (confirmado) ^c-1a2b3c\n{SECTION_END}\n"
        )));
        let b = set_kalango_section(&a, &["- outra linha ^c-000001".into()], true).unwrap();
        assert_eq!(
            b,
            a.replace(
                "- Ligado a [[Ana Tavares]] (confirmado) ^c-1a2b3c",
                "- outra linha ^c-000001"
            )
        );
        // a person's text after the section keeps its bytes
        let c = format!("{a}\nEscrevi depois.\n");
        let d = set_kalango_section(&c, &[], true).unwrap();
        assert!(d.ends_with(&format!(
            "{SECTION_START}\n{SECTION_END}\n\nEscrevi depois.\n"
        )));
        // CRLF notes get CRLF lines; no final newline is handled
        let crlf = set_kalango_section("# A\r\n\r\nx", &lines(), false).unwrap();
        assert!(
            crlf.starts_with("# A\r\n\r\nx\r\n\r\n%% kalango:inicio")
                && !crlf.replace("\r\n", "").contains('\n')
        );
    }

    #[test]
    fn removed_markers_stop_the_engine() {
        let a = set_kalango_section("# N\n", &lines(), false).unwrap();
        let no_end = a.replace(&format!("{SECTION_END}\n"), "");
        assert_eq!(
            set_kalango_section(&no_end, &lines(), true),
            Err(EditError::MarkerRemoved)
        );
        let no_start = a.replace(&format!("{SECTION_START}\n"), "");
        assert_eq!(
            set_kalango_section(&no_start, &lines(), true),
            Err(EditError::MarkerRemoved)
        );
        let none = no_start.replace(&format!("{SECTION_END}\n"), "");
        assert_eq!(
            set_kalango_section(&none, &lines(), true),
            Err(EditError::MarkerRemoved),
            "never recreated"
        );
        // markers inside code do not count
        assert_eq!(
            find_section(&format!("```\n{SECTION_START}\n```\n")),
            Section::Absent
        );
        // code as the note's reader reads it: a ``` inside a `~~~~` block closes nothing, nor does one with text after it
        assert!(matches!(
            find_section(&format!(
                "~~~~\n```\n~~~~\n{SECTION_START}\nx\n{SECTION_END}\n"
            )),
            Section::Present { .. }
        ));
        assert_eq!(
            find_section(&format!(
                "```\n``` texto\n{SECTION_START}\nx\n{SECTION_END}\n```\n"
            )),
            Section::Absent
        );
    }

    #[test]
    fn edits_inside_the_section_become_requests() {
        let a = set_kalango_section("# N\n", &lines(), false).unwrap();
        let base = section_text(&a).unwrap().to_owned();
        let edited = a.replace("(confirmado)", "(errado!)");
        assert_eq!(
            section_requests(&base, &edited).unwrap(),
            vec!["correcao_da_pessoa:c-1a2b3c"]
        );
        let deleted = a.replace("- Ligado a [[Ana Tavares]] (confirmado) ^c-1a2b3c\n", "");
        assert_eq!(
            section_requests(&base, &deleted).unwrap(),
            vec!["esquecer_tambem:c-1a2b3c"]
        );
        // the section's links are visible text (the markers close their comments on their own lines)
        let b = crate::body::parse(&a, 0);
        assert_eq!(b.links.len(), 1);
    }
}
