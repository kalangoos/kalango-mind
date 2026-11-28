//! View model of the honest shells (review queue, quarantine, fact timeline, "why do you believe this?", permissions,
//! context inspector): the numbers the service really has (`stats`), the engine's state, and the list of what each
//! screen still needs from the service. Pure functions, tested without GTK. A shell never shows made-up items: where
//! the design has a list, the screen has the true empty state and says what is missing
//! (docs/TELAS-PEDIDOS-SERVICO.md).

use crate::i18n::{tr, trf};
use crate::service::StatsFull;
use crate::vault_view::group;
use crate::vm::{EngineState, Tone};

/// The screens that are shells (their destinations in the rail, plus the hidden "Por quê").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Review,
    Timeline,
    Context,
    Permissions,
    Quarantine,
    Why,
}

impl Kind {
    pub const ALL: [Kind; 6] =
        [Kind::Review, Kind::Timeline, Kind::Context, Kind::Permissions, Kind::Quarantine, Kind::Why];

    /// The name of the page in the stack (and the `--section` argument).
    pub fn key(self) -> &'static str {
        match self {
            Kind::Review => "review",
            Kind::Timeline => "timeline",
            Kind::Context => "context",
            Kind::Permissions => "permissions",
            Kind::Quarantine => "quarantine",
            Kind::Why => "why",
        }
    }

    /// The page's title (22 px).
    pub fn title(self) -> &'static str {
        match self {
            Kind::Review => tr("Review queue"),
            Kind::Timeline => tr("Timeline of a fact"),
            Kind::Context => tr("What the agent received"),
            Kind::Permissions => tr("Permissions"),
            Kind::Quarantine => tr("Quarantine"),
            Kind::Why => tr("Why do you believe this?"),
        }
    }

    /// The line under the title: what the screen is for (true today and tomorrow).
    pub fn subtitle(self) -> &'static str {
        match self {
            Kind::Review => tr("What the agents proposed waits here. Nothing becomes memory without you."),
            Kind::Timeline => tr("Changing a fact does not erase the old one: it ends and stays in the history."),
            Kind::Context => tr("The context each agent task received: what was fixed, what was cut and why."),
            Kind::Permissions => tr("Which scopes an agent reads and in which it proposes. This is the only place for grants."),
            Kind::Quarantine => tr("Text that gives orders or imitates the system waits here, before being indexed."),
            Kind::Why => tr("The path the engine followed to this belief, one step at a time."),
        }
    }
}

/// One thing a screen needs from the service: the command (or field) and what it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Need {
    pub id: &'static str,
    pub command: &'static str,
    pub what: &'static str,
}

/// What each shell still needs, in the words of docs/TELAS-PEDIDOS-SERVICO.md (the ids are that file's).
pub fn needs(kind: Kind) -> Vec<Need> {
    let n = |id, command, what| Need { id, command, what };
    match kind {
        Kind::Review => vec![
            n("R1", "reviews --json", tr("the queue: items, type, source, confidence")),
            n("R2", "review <id> --json", tr("one item with its sources and the text to edit")),
            n("R3", "approve · reject · keep-hypothesis", tr("the person's decisions, with the token")),
        ],
        Kind::Timeline => vec![
            n("T1", "timeline <claim> --json", tr("the versions with world time and record time")),
            n("T2", "versions[].why", tr("who changed it and why")),
        ],
        Kind::Context => vec![
            n("X1", "context list --json", tr("the tasks that received context")),
            n("X2", "context show <task> --json", tr("fixed block, task block, cut items, budget and the agent's answer")),
        ],
        Kind::Permissions => vec![
            n("G1", "grants list --json", tr("scopes read and proposed per agent")),
            n("G2", "grants set", tr("only the person writes grants")),
            n("G3", "agents (from kalangod)", tr("the roster of agents and flows")),
        ],
        Kind::Quarantine => vec![
            n("Q1", "quarantine list --json", tr("the held excerpts, with source and reason")),
            n("Q2", "quarantine drop · block-source", tr("delete the excerpt, block the source")),
        ],
        Kind::Why => vec![
            n("W1", "why <claim> --json", tr("the derivation tree with the evidence of each step")),
            n("W2", "confidence_account", tr("what weighed on the confidence")),
        ],
    }
}

/// `9 pending` style text for the queue's count chip: the service's own number.
pub fn pending_text(stats: Option<&StatsFull>) -> String {
    match stats {
        Some(s) => group(s.reviews_pending),
        None => "—".to_owned(),
    }
}

/// The quarantine's count.
pub fn quarantine_text(stats: Option<&StatsFull>) -> String {
    match stats {
        Some(s) => group(s.quarantine),
        None => "—".to_owned(),
    }
}

/// The sentence of the list's empty state, with the real number when the service has one.
pub fn list_note(kind: Kind, stats: Option<&StatsFull>) -> String {
    match (kind, stats) {
        (Kind::Review, Some(s)) if s.reviews_pending > 0 => trf(
            "The service counts {n} items waiting, but cannot list them yet.",
            &[("n", group(s.reviews_pending))],
        ),
        (Kind::Review, Some(_)) => tr("The service counts no item waiting.").to_owned(),
        (Kind::Quarantine, Some(s)) if s.quarantine > 0 => trf(
            "The service counts {n} held excerpts, but only you may read them and it cannot list them yet.",
            &[("n", group(s.quarantine))],
        ),
        (Kind::Quarantine, Some(_)) => tr("The service counts no held excerpt.").to_owned(),
        (_, _) => tr("The service cannot list this yet.").to_owned(),
    }
}

/// The engine block of the context inspector: the state in words, from what the shell knows.
pub fn engine_rows(state: &EngineState) -> Vec<(String, String, Tone)> {
    let (status, tone) = match state {
        EngineState::Ready { .. } => (tr("on"), Tone::Ok),
        EngineState::Off { .. } => (tr("stopped"), Tone::Warn),
        EngineState::Error { .. } => (tr("error"), Tone::Error),
        _ => (tr("starting"), Tone::Muted),
    };
    vec![
        (tr("State").to_owned(), status.to_owned(), tone),
        (tr("Vectors").to_owned(), tr("none yet (text search only)").to_owned(), Tone::Muted),
        (tr("Reranking").to_owned(), tr("off").to_owned(), Tone::Muted),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_says_what_it_needs() {
        for k in Kind::ALL {
            assert!(!needs(k).is_empty(), "{k:?}");
            assert!(!k.title().is_empty() && !k.subtitle().is_empty());
        }
        let keys: Vec<_> = Kind::ALL.iter().map(|k| k.key()).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len(), "page keys are unique");
    }

    #[test]
    fn the_counts_are_the_service_s_and_never_invented() {
        assert_eq!(pending_text(None), "—");
        let s = StatsFull { reviews_pending: 5, quarantine: 1, ..StatsFull::default() };
        assert_eq!(pending_text(Some(&s)), "5");
        assert_eq!(quarantine_text(Some(&s)), "1");
        assert!(list_note(Kind::Review, Some(&s)).contains("5 items waiting"));
        assert_eq!(list_note(Kind::Review, Some(&StatsFull::default())), "The service counts no item waiting.");
        assert!(list_note(Kind::Quarantine, Some(&s)).contains("only you may read"));
        assert_eq!(list_note(Kind::Timeline, None), "The service cannot list this yet.");
    }

    #[test]
    fn the_engine_block_has_no_model_the_plan_has_not_delivered() {
        let rows = engine_rows(&EngineState::Ready { empty: false });
        assert_eq!(rows[0].1, "on");
        assert_eq!(rows[1].1, "none yet (text search only)");
        assert_eq!(engine_rows(&EngineState::Off { timed_out: true })[0].2, Tone::Warn);
    }
}
