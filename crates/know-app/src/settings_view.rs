//! View model of "Ajustes": what is real (the engine's state, the database's size and counts from `stats`) and what
//! the engine does not have yet (models, indexing rules, learning, context budget, retention). Pure functions, tested
//! without GTK. A setting the service cannot read or change shows "—" (never on or off), with a marker in people words
//! and what is missing in its tooltip; nothing here pretends a value (docs/TELAS-PEDIDOS-SERVICO.md, "Ajustes").

use crate::api::Status;
use crate::i18n::tr;
use crate::service::StatsFull;
use crate::vault_view::group;
use crate::vm::{EngineState, Tone};

/// The blocks of "Ajustes" whose controls the engine does not back yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locked {
    Models,
    Budget,
    Indexing,
    Learning,
    /// Only the retention lines of the storage card: the size and the counts above them are real.
    Retention,
}

impl Locked {
    #[cfg(test)]
    pub const ALL: [Locked; 5] = [
        Locked::Models,
        Locked::Budget,
        Locked::Indexing,
        Locked::Learning,
        Locked::Retention,
    ];

    /// The marker's words and what the engine is missing (its tooltip). Planned work says "in a later version";
    /// retention, which no plan brings yet, says "not available yet". Never the plan's phase names.
    pub fn marker(self) -> (&'static str, &'static str) {
        let later = tr("in a later version");
        match self {
            Locked::Models => (
                later,
                tr("No model is loaded in this version: the search is text only."),
            ),
            Locked::Budget => (
                later,
                tr("The engine does not build the context the agents receive yet."),
            ),
            Locked::Indexing => (
                later,
                tr("The background indexing and its rules come with the vector models."),
            ),
            Locked::Learning => (
                later,
                tr("The engine does not learn from conversations and episodes yet."),
            ),
            Locked::Retention => (
                tr("not available yet"),
                tr("The service does not have retention settings yet."),
            ),
        }
    }
}

/// One of the four model slots of the design ("Modelos (GPU primeiro)"). The name is what the plan foresees, not a
/// loaded model: P1 has no model at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRow {
    pub role: String,
    pub name: &'static str,
    pub detail: String,
}

pub fn model_rows() -> [ModelRow; 4] {
    [
        ModelRow {
            role: tr("Vectors").to_owned(),
            name: "LFM2.5-Embedding-350M",
            detail: tr("search by meaning, on the GPU").to_owned(),
        },
        ModelRow {
            role: tr("Reranking (optional)").to_owned(),
            name: "LFM2.5-ColBERT-350M",
            detail: tr("turns on when the search needs it").to_owned(),
        },
        ModelRow {
            role: tr("Extraction and reflection").to_owned(),
            name: "LFM3",
            detail: tr("low priority · only with no agent active").to_owned(),
        },
        ModelRow {
            role: tr("Closed decisions").to_owned(),
            name: "d1",
            detail: tr("same entity? contradicts?").to_owned(),
        },
    ]
}

/// One on/off setting: its label and its value as the service gives it. `None`: the service does not have the setting
/// yet, so the screen shows "—" in the switch's place, never on or off (docs/TELAS-PEDIDOS-SERVICO.md A2–A5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingRow {
    pub label: &'static str,
    pub value: Option<bool>,
}

fn unknown(label: &'static str) -> SettingRow {
    SettingRow { label, value: None }
}

/// "Indexação que cede a você" (A2): the service has no indexing rules yet.
pub fn indexing_rows() -> [SettingRow; 4] {
    [
        unknown(tr("Only with no input for 60 s")),
        unknown(tr("Pause with a full screen (game, video)")),
        unknown(tr("On battery: read only the vault and the text")),
        unknown(tr("Wait if the GPU is busy (Cast, Train, game)")),
    ]
}

/// "Aprender" (A5): the service learns from none of these yet.
pub fn learning_rows() -> [SettingRow; 4] {
    [
        unknown(tr("From conversations (becomes a review item)")),
        unknown(tr("From Kalango Train episodes")),
        unknown(tr("Nightly reflection (lessons)")),
        unknown(tr("From e-mail and web (always as outside content)")),
    ]
}

/// The switch of "Orçamento de contexto" (A3).
pub fn budget_rows() -> [SettingRow; 1] {
    [unknown(tr(
        "Hypotheses come in as “maybe” when there is room",
    ))]
}

/// The switch of "Armazenamento e retenção" (A4).
pub fn retention_rows() -> [SettingRow; 1] {
    [unknown(tr("Own backup (expires and rewrites)"))]
}

/// The box at the top of the indexing card: what the engine is doing, from the state the shell already knows. In
/// people words: never the process's name nor its pid.
pub fn engine_notice(
    state: &EngineState,
    status: Option<&Status>,
) -> (Tone, &'static str, String, String) {
    match state {
        EngineState::Ready { .. } => {
            let (title, text) = match status {
                Some(s) if s.via == "kalango-knowd" => (
                    tr("The engine is on").to_owned(),
                    tr("It is answering, and stops by itself after 10 minutes without use; closing this window stops nothing.").to_owned(),
                ),
                Some(_) => (
                    tr("The engine answered directly").to_owned(),
                    tr("The command line opened the database itself: the service is not running.").to_owned(),
                ),
                None => (tr("The engine is on").to_owned(), String::new()),
            };
            (Tone::Ok, "check", title, text)
        }
        EngineState::Off { .. } => (
            Tone::Warn,
            "alert",
            tr("The engine is stopped").to_owned(),
            tr("It starts by itself when something asks for it; the “Start the engine” banner on every page starts it too.").to_owned(),
        ),
        EngineState::Error { detail, .. } => {
            (Tone::Error, "alert", tr("The engine answered with an error").to_owned(), detail.clone())
        }
        _ => (Tone::Info, "info", tr("Waiting for the engine").to_owned(), String::new()),
    }
}

/// `412 MB`, `380 KB`: the way the design writes a size (units of 1024, a decimal comma in pt-BR).
pub fn size_text(bytes: u64) -> String {
    size_text_in(bytes, crate::i18n::system_locale() == Some("pt_BR"))
}

fn size_text_in(bytes: u64, comma: bool) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let n = if u == 0 || v >= 10.0 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.1}");
        if comma {
            s.replace('.', ",")
        } else {
            s
        }
    };
    format!("{n} {}", UNITS[u])
}

/// The rows of "Armazenamento": what is in the database, straight from `stats`.
pub fn storage_rows(s: &StatsFull) -> Vec<(String, String)> {
    vec![
        (tr("Notes").to_owned(), group(s.documents)),
        (tr("Indexed excerpts").to_owned(), group(s.units)),
        (tr("Entities").to_owned(), group(s.entities)),
        (tr("Claims").to_owned(), group(s.assertions)),
        (tr("Pieces of evidence").to_owned(), group(s.evidence)),
        (tr("Links").to_owned(), group(s.links)),
        (tr("Tags").to_owned(), group(s.tags)),
        (tr("Episode records").to_owned(), group(s.records)),
        (
            tr("Excerpts with outside content").to_owned(),
            group(s.tainted_units),
        ),
        (tr("Forgotten items").to_owned(), group(s.tombstones)),
        (
            tr("Secrets discarded before saving").to_owned(),
            group(s.secrets_discarded),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_the_design() {
        assert_eq!(size_text_in(0, true), "0 B");
        assert_eq!(size_text_in(380_928, true), "372 KB");
        assert_eq!(size_text_in(412 * 1024 * 1024, true), "412 MB");
        assert_eq!(size_text_in(1536 * 1024, false), "1.5 MB");
        assert_eq!(size_text_in(1536 * 1024, true), "1,5 MB");
        assert_eq!(size_text_in(3 * 1024 * 1024 * 1024, false), "3.0 GB");
    }

    #[test]
    fn the_engine_notice_follows_the_state() {
        let st = Status {
            via: "kalango-knowd".into(),
            pid: 42,
            db: "/x/mind.db".into(),
        };
        let (tone, _, title, text) = engine_notice(&EngineState::Ready { empty: false }, Some(&st));
        assert_eq!((tone, title.as_str()), (Tone::Ok, "The engine is on"));
        assert!(text.contains("10 minutes"), "{text}");
        // people words: neither the process's name nor its pid
        assert!(
            !text.contains("kalango") && !text.contains("pid") && !text.contains("42"),
            "{text}"
        );
        let (tone, _, _, _) = engine_notice(&EngineState::Off { timed_out: false }, None);
        assert_eq!(tone, Tone::Warn);
        let direct = Status {
            via: "direto".into(),
            ..Status::default()
        };
        let (_, _, title, _) = engine_notice(&EngineState::Ready { empty: true }, Some(&direct));
        assert_eq!(title, "The engine answered directly");
    }

    #[test]
    fn storage_rows_are_the_counts_of_the_service() {
        let s = StatsFull {
            documents: 1284,
            units: 9,
            tainted_units: 1,
            ..StatsFull::default()
        };
        let rows = storage_rows(&s);
        assert_eq!(rows[0], ("Notes".to_owned(), "1\u{202f}284".to_owned()));
        assert!(rows.iter().any(|(k, v)| k.contains("outside") && v == "1"));
        assert_eq!(rows.len(), 11);
    }

    #[test]
    fn no_setting_the_service_lacks_is_shown_on_or_off() {
        let all: Vec<SettingRow> = indexing_rows()
            .into_iter()
            .chain(learning_rows())
            .chain(budget_rows())
            .chain(retention_rows())
            .collect();
        assert_eq!(all.len(), 10);
        // the service has no `settings` command yet: every value is unknown, none copied from the design
        assert!(all.iter().all(|r| r.value.is_none()), "{all:?}");
        assert!(all.iter().all(|r| !r.label.is_empty()));
    }

    #[test]
    fn the_four_model_slots_name_what_the_plan_foresees() {
        let m = model_rows();
        assert_eq!(
            m.map(|r| r.name),
            ["LFM2.5-Embedding-350M", "LFM2.5-ColBERT-350M", "LFM3", "d1"]
        );
    }

    /// A plan phase written as people read it on screen ("P2", "a P4"): a `P` and digits standing alone.
    fn names_a_phase(text: &str) -> bool {
        text.split(|c: char| !c.is_alphanumeric()).any(|w| {
            w.len() > 1 && w.starts_with('P') && w[1..].chars().all(|c| c.is_ascii_digit())
        })
    }

    /// Process, command or query-language names people do not know.
    fn names_a_program(text: &str) -> bool {
        let words: Vec<&str> = text
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .collect();
        ["kalangod", "knowd", "SQL", "--json"]
            .iter()
            .any(|n| text.contains(n))
            || words.contains(&"pid")
    }

    #[test]
    fn the_markers_say_what_is_missing_without_the_plan_s_phases() {
        for l in Locked::ALL {
            let (text, reason) = l.marker();
            assert!(!text.is_empty() && !reason.is_empty(), "{l:?}");
            assert!(!names_a_phase(text) && !names_a_phase(reason), "{l:?}");
        }
        assert_eq!(Locked::Models.marker().0, "in a later version");
        assert_eq!(Locked::Retention.marker().0, "not available yet");
        assert!(names_a_phase("arrives with P2") && names_a_phase("chega com a P4"));
        assert!(!names_a_phase("LFM2.5-Embedding-350M · GPU"));
    }

    /// The catalogs of these screens (settings, permissions and context, vault, first use) speak in people words:
    /// no process or command name, no plan phase, in the English key or in its translation.
    #[test]
    fn the_screens_catalogs_have_no_program_names_nor_phases() {
        for (file, text) in [
            ("settings", include_str!("../locales/pt_BR/settings.json")),
            ("shells", include_str!("../locales/pt_BR/shells.json")),
            ("vault", include_str!("../locales/pt_BR/vault.json")),
            ("first_use", include_str!("../locales/pt_BR/first_use.json")),
        ] {
            let map: std::collections::BTreeMap<String, String> =
                serde_json::from_str(text).expect(file);
            for (k, v) in &map {
                for s in [k, v] {
                    assert!(!names_a_program(s) && !names_a_phase(s), "{file}: {s}");
                }
            }
        }
        assert!(names_a_program("Respondendo pelo kalango-knowd (pid 7)"));
        assert!(!names_a_program(
            "O motor está ligado e respondendo; rápido"
        ));
    }
}
