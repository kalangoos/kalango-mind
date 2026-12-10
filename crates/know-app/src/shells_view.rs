//! View model of the honest shells (permissions, context inspector): their titles and the engine's state. Pure
//! functions, tested without GTK. A shell never shows made-up items: where the design has a list, the screen has the
//! true empty state and says what is missing (the requests live in docs/TELAS-PEDIDOS-SERVICO.md).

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

    /// The title of the narrow window (the design's 480 px frames).
    pub fn short_title(self) -> &'static str {
        match self {
            Kind::Context => tr("Context"),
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

/// One row of the engine block: its name and its value, `None` when the service does not give it (shown as "—").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineRow {
    pub key: String,
    pub value: Option<(String, Tone)>,
}

/// The engine block of the context inspector: the state in words, from what the shell knows. Which models are loaded
/// is not said by the service (docs/TELAS-PEDIDOS-SERVICO.md A1): vectors and reranking stay unknown.
pub fn engine_rows(state: &EngineState) -> Vec<EngineRow> {
    let (status, tone) = match state {
        EngineState::Ready { .. } => (tr("on"), Tone::Ok),
        EngineState::Off { .. } => (tr("stopped"), Tone::Warn),
        EngineState::Error { .. } => (tr("error"), Tone::Error),
        _ => (tr("starting"), Tone::Muted),
    };
    vec![
        EngineRow {
            key: tr("State").to_owned(),
            value: Some((status.to_owned(), tone)),
        },
        EngineRow {
            key: tr("Vectors").to_owned(),
            value: None,
        },
        EngineRow {
            key: tr("Reranking").to_owned(),
            value: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_has_its_titles_and_a_unique_key() {
        for k in Kind::ALL {
            assert!(!k.title().is_empty() && !k.subtitle().is_empty());
            assert!(!k.short_title().is_empty());
        }
        assert_eq!(Kind::Context.short_title(), "Context");
        let keys: Vec<_> = Kind::ALL.iter().map(|k| k.key()).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len(), "page keys are unique");
    }

    #[test]
    fn the_engine_block_says_only_what_the_service_gives() {
        let rows = engine_rows(&EngineState::Ready { empty: false });
        assert_eq!(rows[0].value, Some(("on".to_owned(), Tone::Ok)));
        // the service does not say which models are loaded: never "none" nor "off" from the app
        assert_eq!(rows[1].key, "Vectors");
        assert_eq!(rows[1].value, None);
        assert_eq!(rows[2].value, None);
        assert_eq!(
            engine_rows(&EngineState::Off { timed_out: true })[0].value,
            Some(("stopped".to_owned(), Tone::Warn))
        );
    }
}
