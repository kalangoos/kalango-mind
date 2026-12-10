//! View models: state → text, tone, icon. Pure functions, tested without GTK (the screens only draw what these say).

use crate::api::{ApiError, Stats, Status};
use crate::i18n::{tr, trf};

/// The colour family of a chip, banner or value (CSS class `ok`, `warn`, ...).
// Neutral and Muted are the design's other tones: the later screens use them.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Ok,
    Warn,
    Error,
    Info,
    Accent,
    Muted,
}

impl Tone {
    pub fn class(self) -> &'static str {
        match self {
            Tone::Neutral => "neutral",
            Tone::Ok => "ok",
            Tone::Warn => "warn",
            Tone::Error => "error",
            Tone::Info => "info",
            Tone::Accent => "accent",
            Tone::Muted => "muted",
        }
    }
}

/// A small label with a border (Design System "Chips de estado").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub text: String,
    pub tone: Tone,
    pub icon: Option<&'static str>,
    pub tooltip: Option<String>,
}

#[allow(dead_code)]
impl Chip {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Chip {
            text: text.into(),
            tone,
            icon: None,
            tooltip: None,
        }
    }
}

/// The one engine state every screen reads (docs/TELAS.md §5.2): no screen invents its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineState {
    /// Before the first answer.
    Starting,
    /// The engine answered; `empty` when nothing was ever imported or remembered.
    Ready { empty: bool },
    /// Nobody listens, or no answer in time (`timed_out`).
    Off { timed_out: bool },
    /// The engine answered with an error (`code` such as `SQLITE_BUSY` when we can tell).
    Error {
        code: Option<String>,
        detail: String,
    },
    /// Reading and indexing (only when the service reports progress; it does not yet).
    #[allow(dead_code)]
    Indexing { done: u64, total: u64 },
    /// Vector model missing (P2; it does not exist yet).
    #[allow(dead_code)]
    ModelMissing { name: String },
}

impl EngineState {
    /// The state a probe (`status` + `stats`) leads to.
    pub fn from_probe(r: &Result<Probe, ApiError>) -> EngineState {
        match r {
            Ok(p) => EngineState::Ready {
                empty: p.stats.is_empty(),
            },
            Err(ApiError::Off) => EngineState::Off { timed_out: false },
            Err(ApiError::TimedOut) => EngineState::Off { timed_out: true },
            Err(ApiError::Service(m)) => EngineState::Error {
                code: error_code(m),
                detail: m.clone(),
            },
            Err(ApiError::Broken(m)) => EngineState::Error {
                code: None,
                detail: m.clone(),
            },
        }
    }

    /// Whether the engine can answer reads.
    #[allow(dead_code)]
    pub fn is_ready(&self) -> bool {
        matches!(self, EngineState::Ready { .. })
    }
}

/// What a probe brings back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub status: Status,
    pub stats: Stats,
}

/// A code the screen can show before the message: the database being in use is `SQLITE_BUSY`; a service message
/// that starts with an `UPPER_CASE` word keeps it.
pub fn error_code(message: &str) -> Option<String> {
    let low = message.to_lowercase();
    if low.contains("in use by another process")
        || low.contains("em uso por outro processo")
        || low.contains("sqlite_busy")
        || low.contains("database is locked")
    {
        return Some("SQLITE_BUSY".into());
    }
    let first = message
        .split(|c: char| !(c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()))
        .next()?;
    (first.len() >= 4 && first.contains('_')).then(|| first.to_owned())
}

/// The file name inside the first path-like word of `detail` (`.../mind.db`), if any.
pub fn db_file_name(detail: &str) -> Option<String> {
    detail
        .split_whitespace()
        .find(|w| w.contains('/') && (w.ends_with(".db") || w.contains(".db")))
        .and_then(|w| {
            w.trim_matches(|c: char| c == '`' || c == '.' || c == ',' || c == ';')
                .rsplit('/')
                .next()
        })
        .map(str::to_owned)
}

/// The words of a state screen (title, text, buttons), already in the person's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateText {
    pub icon: &'static str,
    pub tone: Tone,
    pub title: String,
    pub text: String,
    /// The mono box (error details), when there is one.
    pub detail: Option<String>,
}

/// The Explorador's body for a state that is not "ready with data" (the design's pages "Estado · …").
pub fn state_text(s: &EngineState, db_hint: &str) -> Option<StateText> {
    match s {
        EngineState::Starting => None,
        EngineState::Ready { empty: true } => Some(StateText {
            icon: "graph-big",
            tone: Tone::Accent,
            title: tr("Nothing here yet").into(),
            text: tr("Kalango Mind keeps what your agents learn, with the source of each thing. Start with your notes vault or with the Memory that already exists.").into(),
            detail: None,
        }),
        EngineState::Ready { empty: false } => None,
        EngineState::Off { timed_out } => Some(StateText {
            icon: "bolt",
            tone: Tone::Warn,
            title: tr("Without the engine, the graph does not load").into(),
            text: if *timed_out {
                tr("The kalango-know service is started by the socket and exits after 10 minutes without use. This time it did not answer in 5 s.").into()
            } else {
                tr("The kalango-know service is started by the socket and exits after 10 minutes without use. This time nobody was listening.").into()
            },
            detail: None,
        }),
        EngineState::Error { code, detail } => {
            let file = db_file_name(detail).unwrap_or_else(|| db_file_name(db_hint).unwrap_or_else(|| "mind.db".into()));
            let busy = code.as_deref() == Some("SQLITE_BUSY");
            Some(StateText {
                icon: "alert-big",
                tone: Tone::Error,
                title: tr("Could not open the database").into(),
                text: if busy {
                    trf(
                        "The file {file} is locked by another process. Nothing was erased; the vault and the Train traces are intact.",
                        &[("file", file)],
                    )
                } else {
                    tr("The engine answered with an error. Nothing was erased; the vault and the Train traces are intact.").into()
                },
                detail: Some(match code {
                    Some(c) if !detail.starts_with(c.as_str()) => format!("{c} · {detail}"),
                    _ => detail.clone(),
                }),
            })
        }
        EngineState::Indexing { done, total } => Some(StateText {
            icon: "spark",
            tone: Tone::Accent,
            title: tr("Reading your notes").into(),
            text: trf("{done} of {total} notes", &[("done", done.to_string()), ("total", total.to_string())]),
            detail: None,
        }),
        EngineState::ModelMissing { name } => Some(StateText {
            icon: "cpu",
            tone: Tone::Info,
            title: tr("The search is text only for now").into(),
            text: trf("The vector model {name} is missing.", &[("name", name.clone())]),
            detail: None,
        }),
    }
}

/// The banner above the page ("O motor de conhecimento está parado"), when the state calls for one.
pub fn banner_text(s: &EngineState) -> Option<(Tone, &'static str, String, String)> {
    match s {
        EngineState::Off { .. } => Some((
            Tone::Warn,
            "alert",
            tr("The knowledge engine is stopped").into(),
            tr("Agents go on without it and say so in the context inspector. Nothing was lost.")
                .into(),
        )),
        _ => None,
    }
}

/// One line of the Explorador until its list and graph arrive: what the engine holds, in numbers.
pub fn summary_line(st: &Stats) -> String {
    trf(
        "{docs} notes · {assertions} claims · {entities} entities",
        &[
            ("docs", st.documents.to_string()),
            ("assertions", st.assertions.to_string()),
            ("entities", st.entities.to_string()),
        ],
    )
}

/// A sentence that goes after a colon inside another one: its first letter in lower case ("“Está errado”: ainda não
/// disponível…").
pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_after_a_colon_starts_in_lower_case() {
        assert_eq!(
            lower_first("Ainda não disponível."),
            "ainda não disponível."
        );
        assert_eq!(lower_first(""), "");
    }

    #[test]
    fn the_probe_decides_the_state() {
        let ok = Ok(Probe {
            status: Status::default(),
            stats: Stats::default(),
        });
        assert_eq!(
            EngineState::from_probe(&ok),
            EngineState::Ready { empty: true }
        );
        let full = Ok(Probe {
            status: Status::default(),
            stats: Stats {
                documents: 2,
                ..Stats::default()
            },
        });
        assert_eq!(
            EngineState::from_probe(&full),
            EngineState::Ready { empty: false }
        );
        assert_eq!(
            EngineState::from_probe(&Err(ApiError::Off)),
            EngineState::Off { timed_out: false }
        );
        assert_eq!(
            EngineState::from_probe(&Err(ApiError::TimedOut)),
            EngineState::Off { timed_out: true }
        );
    }

    #[test]
    fn a_busy_database_is_sqlite_busy_in_both_languages() {
        for m in [
            "The database is in use by another process (kalango-knowd or kalango-mind)",
            "O banco está em uso por outro processo (kalango-knowd ou kalango-mind)",
            "database is locked",
        ] {
            assert_eq!(error_code(m).as_deref(), Some("SQLITE_BUSY"), "{m}");
        }
        assert_eq!(
            error_code("SQLITE_CORRUPT: x").as_deref(),
            Some("SQLITE_CORRUPT")
        );
        assert_eq!(error_code("algo deu errado"), None);
    }

    #[test]
    fn the_error_state_names_the_file_from_the_detail() {
        let s = EngineState::Error {
            code: Some("SQLITE_BUSY".into()),
            detail: "SQLITE_BUSY · ~/.local/share/kalango/conhecimento/conhecimento.db · pid 48211"
                .into(),
        };
        let t = state_text(&s, "").unwrap();
        assert!(t.text.contains("conhecimento.db"), "{}", t.text);
        assert_eq!(
            t.detail.as_deref(),
            Some("SQLITE_BUSY · ~/.local/share/kalango/conhecimento/conhecimento.db · pid 48211")
        );
    }

    #[test]
    fn only_the_stopped_engine_gets_a_banner() {
        assert!(banner_text(&EngineState::Off { timed_out: true }).is_some());
        assert!(banner_text(&EngineState::Ready { empty: true }).is_none());
        assert!(banner_text(&EngineState::Error {
            code: None,
            detail: String::new()
        })
        .is_none());
    }
}
