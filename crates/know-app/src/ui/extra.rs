//! The pages of the second slice (vault, settings and the honest shells), registered in ONE place so the shell
//! (`ui/mod.rs`) only knows the [`Page`] trait: it adds the pages to its stack, forwards the layout, the engine state
//! and the worker answers, and shows a page when its section is picked. A new screen is one line in [`build`] and one
//! in [`css`].

use std::any::Any;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::{Ctx, Layout, Section};
use crate::api::ApiError;
use crate::shells_view::Kind;
use crate::vm::EngineState;
use crate::worker::{Job, Req};

/// What the shell needs from a page.
pub trait Page {
    fn root(&self) -> gtk::Widget;
    /// The section was picked (fade in, ask the service for fresh data).
    fn show(&self) {}
    fn set_layout(&self, _l: Layout) {}
    fn set_state(&self, _s: &EngineState) {}
    /// A worker answer for this page (see [`submit`] and [`take`]).
    fn on_answer(&self, _generation: u64, _payload: Box<dyn Any + Send>) {}
}

/// The pages and the section each one fills.
pub fn build(ctx: &Rc<Ctx>) -> Vec<(Section, &'static str, Rc<dyn Page>)> {
    let mut pages: Vec<(Section, &'static str, Rc<dyn Page>)> = vec![
        (
            Section::Vault,
            super::vault::KEY,
            super::vault::VaultPage::build(ctx.clone()),
        ),
        (
            Section::Settings,
            super::settings::KEY,
            super::settings::SettingsPage::build(ctx.clone()),
        ),
    ];
    pages.push((
        Section::Review,
        super::review::KEY,
        super::review::ReviewPage::build(ctx.clone()),
    ));
    pages.push((
        Section::Quarantine,
        super::quarantine::KEY,
        super::quarantine::QuarantinePage::build(ctx.clone()),
    ));
    for which in [super::fact::Which::Timeline, super::fact::Which::Why] {
        let section = match which {
            super::fact::Which::Timeline => Section::Timeline,
            super::fact::Which::Why => Section::Why,
        };
        pages.push((
            section,
            which.key(),
            super::fact::FactPage::build(ctx.clone(), which),
        ));
    }
    for kind in crate::shells_view::Kind::ALL {
        let section = match kind {
            Kind::Context => Section::Context,
            Kind::Permissions => Section::Permissions,
        };
        pages.push((
            section,
            kind.key(),
            super::shells::ShellPage::build(ctx.clone(), kind),
        ));
    }
    pages
}

/// The CSS of the pages of this slice (appended to the shared rules).
pub fn css() -> String {
    [
        super::kit::CSS,
        super::vault::CSS,
        super::settings::CSS,
        super::shells::CSS,
        super::review::CSS,
        super::quarantine::CSS,
        super::fact::CSS,
        super::browse::CSS,
        super::graph::CSS,
    ]
    .concat()
}

/// Runs `f` on the worker thread (never on the GTK thread) against the service socket and hands the typed result
/// back to the page `page` with `generation`. Nobody listening is `ApiError::Off`.
pub fn submit<T: Send + 'static>(
    ctx: &Ctx,
    page: &'static str,
    generation: u64,
    f: impl FnOnce(&Path) -> Result<T, ApiError> + Send + 'static,
) {
    let job = Job::new(move |sock: Option<PathBuf>| -> Box<dyn Any + Send> {
        let r: Result<T, ApiError> = match sock {
            Some(s) => f(&s),
            None => Err(ApiError::Off),
        };
        Box::new(r)
    });
    ctx.worker.send(Req::Page {
        page,
        generation,
        job,
    });
}

/// The typed result of a [`submit`], or the payload back when it is of another type (a page that asks for several
/// kinds of answer tries them in turn).
pub fn take_or<T: 'static>(
    payload: Box<dyn Any + Send>,
) -> Result<Result<T, ApiError>, Box<dyn Any + Send>> {
    payload.downcast::<Result<T, ApiError>>().map(|b| *b)
}

/// The typed result of a [`submit`] (None when the payload is of another type).
pub fn take<T: 'static>(payload: Box<dyn Any + Send>) -> Option<Result<T, ApiError>> {
    payload.downcast::<Result<T, ApiError>>().ok().map(|b| *b)
}
