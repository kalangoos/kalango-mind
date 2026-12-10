//! View model of the honest shells (permissions, context inspector): the engine's state and the list of what each
//! screen still needs from the service. Pure functions, tested without GTK. A shell never shows made-up items: where
//! the design has a list, the screen has the true empty state and says what is missing
//! (docs/TELAS-PEDIDOS-SERVICO.md).

use crate::i18n::tr;
use crate::vm::{EngineState, Tone};

/// The screens that are still shells (their destinations in the rail).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Context,
    Permissions,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Context, Kind::Permissions];

    /// The name of the page in the stack (and the `--section` argument).
    pub fn key(self) -> &'static str {
        match self {
            Kind::Context => "context",
            Kind::Permissions => "permissions",
        }
    }

    /// The page's title (22 px).
    pub fn title(self) -> &'static str {
        match self {
            Kind::Context => tr("What the agent received"),
            Kind::Permissions => tr("Permissions"),
        }
    }

    /// The line under the title: what the screen is for (true today and tomorrow).
    pub fn subtitle(self) -> &'static str {
        match self {
            Kind::Context => tr("The context each agent task received: what was fixed, what was cut and why."),
            Kind::Permissions => tr("Which scopes an agent reads and in which it proposes. This is the only place for grants."),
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
        Kind::Context => vec![
            n(
                "X1",
                "context list --json",
                tr("the tasks that received context"),
            ),
            n(
                "X2",
                "context show <task> --json",
                tr("fixed block, task block, cut items, budget and the agent's answer"),
            ),
        ],
        Kind::Permissions => vec![
            n(
                "G1",
                "grants list --json",
                tr("scopes read and proposed per agent"),
            ),
            n("G2", "grants set", tr("only the person writes grants")),
            n(
                "G3",
                "agents (from kalangod)",
                tr("the roster of agents and flows"),
            ),
        ],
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
        (
            tr("Vectors").to_owned(),
            tr("none yet (text search only)").to_owned(),
            Tone::Muted,
        ),
        (
            tr("Reranking").to_owned(),
            tr("off").to_owned(),
            Tone::Muted,
        ),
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
    fn the_engine_block_has_no_model_the_plan_has_not_delivered() {
        let rows = engine_rows(&EngineState::Ready { empty: false });
        assert_eq!(rows[0].1, "on");
        assert_eq!(rows[1].1, "none yet (text search only)");
        assert_eq!(
            engine_rows(&EngineState::Off { timed_out: true })[0].2,
            Tone::Warn
        );
    }
}
