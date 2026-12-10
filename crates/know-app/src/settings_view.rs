//! View model of "Ajustes": what is real (the engine's state, the database's size and counts from `stats`) and what the
//! plan puts in later phases (models P2, indexing rules P2, learning P4, context budget P5, retention). Pure
//! functions, tested without GTK. A setting the service cannot read or change shows "—" (never on or off), with the
//! phase that brings it; nothing here pretends a value (docs/TELAS-PEDIDOS-SERVICO.md, section "Ajustes").

use crate::api::Status;
use crate::i18n::{tr, trf};
use crate::service::StatsFull;
use crate::vault_view::group;
use crate::vm::{EngineState, Tone};

/// The phase that brings a setting, as the marker says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    P2,
    P4,
    P5,
    /// No phase is planned yet: a request to the service.
    Request,
}

impl Phase {
    pub fn text(self) -> &'static str {
        match self {
            Phase::P2 => tr("arrives with P2"),
            Phase::P4 => tr("arrives with P4"),
            Phase::P5 => tr("arrives with P5"),
            Phase::Request => tr("not available yet"),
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
            detail: tr("low-priority slot · only when no agent turn is active").to_owned(),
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
        unknown(tr("From e-mail and web (always with taint)")),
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

/// The box at the top of the indexing card: what the engine is doing, from the state the shell already knows.
pub fn engine_notice(
    state: &EngineState,
    status: Option<&Status>,
) -> (Tone, &'static str, String, String) {
    match state {
        EngineState::Ready { .. } => {
            let (title, text) = match status {
                Some(s) if s.via == "kalango-knowd" => (
                    tr("The engine is running").to_owned(),
                    trf(
                        "Answering through kalango-knowd (pid {pid}). It exits by itself after 10 minutes without use; closing this window stops nothing.",
                        &[("pid", s.pid.to_string())],
                    ),
                ),
                Some(_) => (
                    tr("The engine answered directly").to_owned(),
                    tr("The command line opened the database itself: the service is not running.").to_owned(),
                ),
                None => (tr("The engine is running").to_owned(), String::new()),
            };
            (Tone::Ok, "check", title, text)
        }
        EngineState::Off { .. } => (
            Tone::Warn,
            "alert",
            tr("The engine is stopped").to_owned(),
            tr("The service starts by the socket when something asks; the “Start the engine” banner on every page starts it.").to_owned(),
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
            tr("Excerpts with outside content (taint)").to_owned(),
            group(s.tainted_units),
        ),
        (tr("Forgotten (tombstones)").to_owned(), group(s.tombstones)),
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
        assert_eq!((tone, title.as_str()), (Tone::Ok, "The engine is running"));
        assert!(text.contains("pid 42"), "{text}");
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
        assert!(rows.iter().any(|(k, v)| k.contains("taint") && v == "1"));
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
        assert_eq!(Phase::P2.text(), "arrives with P2");
    }
}
