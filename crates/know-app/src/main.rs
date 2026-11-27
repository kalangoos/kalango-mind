//! Kalango Mind's window: a thin client of the `kalango-knowd` service (it never opens the database; closing the
//! window stops nothing). See docs/TELAS.md.
//!
//! `kalango-mind-app`. For development and the screenshots: `KALANGO_MIND_TAMANHO=1400x790` (window size),
//! `KALANGO_MIND_TEMA=claro|escuro`, `KALANGO_MIND_SOCKET` (the service socket; tests use their own),
//! `KALANGO_MIND_KNOWD` (the `kalango-knowd` to start), `KALANGO_MIND_DEBUG_WIDTH=1`.

mod i18n;
#[rustfmt::skip]
mod icon_data;
mod motion;
mod style;

fn main() {}
