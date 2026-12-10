//! The Explorador page: the state bodies of the design ("Estado · vazio / motor desligado / erro") from the
//! foundation slice and, with data, the results list, the inspector (`browse`) and the full-page detail (`detail`).
//! The engine banner above them is the shell's (`ui/mod.rs`), the same for every page. The graph is a later slice.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::browse::Browse;
use super::clamp::Clamp;
use super::detail::Detail;
use super::widgets::{self, button, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::explore::{NodeView, SearchAnswer};
use crate::i18n::tr;
use crate::vm::{self, EngineState, StateText, Tone};
use crate::worker::Slot;

pub struct Explorer {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    clamp: Clamp,
    body: gtk::Box,
    stack: gtk::Stack,
    browse: Rc<Browse>,
    detail: Rc<Detail>,
    detail_open: Cell<bool>,
    layout: Cell<Layout>,
    shown: RefCell<Option<(EngineState, String)>>,
}

impl Explorer {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Explorer> {
        let root = vbox(10);
        root.set_hexpand(true);
        root.set_vexpand(true);

        // the area of the state (sunken, radius 8): the body is centred and at most 520 px wide
        let area = vbox(0);
        area.add_css_class("state-area");
        area.set_widget_name("state-area");
        area.set_hexpand(true);
        area.set_vexpand(true);
        let body = vbox(12);
        body.set_widget_name("state");
        let clamp = Clamp::new(520, &body);
        clamp.set_hexpand(true);
        clamp.set_valign(gtk::Align::Center);
        clamp.set_vexpand(true);
        area.append(&clamp);
        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        // only the page on screen counts for the width (a detail page opened once never holds the results wider)
        stack.set_hhomogeneous(false);
        stack.add_named(&area, Some("state"));
        // the pages with data call back into the explorer through a weak slot (no reference cycle)
        let me_slot: Rc<RefCell<std::rc::Weak<Explorer>>> =
            Rc::new(RefCell::new(std::rc::Weak::new()));
        let slot = me_slot.clone();
        let browse = Browse::new(
            ctx.clone(),
            Rc::new(move |target, trail| {
                if let Some(me) = slot.borrow().upgrade() {
                    me.open_detail(&target, trail);
                }
            }),
        );
        stack.add_named(&browse.root, Some("browse"));
        let slot = me_slot.clone();
        let detail = Detail::new(
            ctx.clone(),
            Rc::new(move || {
                if let Some(me) = slot.borrow().upgrade() {
                    me.close_detail();
                }
            }),
        );
        stack.add_named(&detail.root, Some("detail"));
        root.append(&stack);

        let me = Rc::new(Explorer {
            root,
            ctx,
            clamp,
            body,
            stack,
            browse,
            detail,
            detail_open: Cell::new(false),
            layout: Cell::new(Layout::Wide),
            shown: RefCell::new(None),
        });
        *me_slot.borrow_mut() = Rc::downgrade(&me);
        me
    }

    /// The window's width, for the list column that gives way when the page is short of room.
    pub fn set_width(&self, width: i32) {
        self.browse.set_width(width);
    }

    /// The header field (debounced): searches, and leaves the detail page for the results.
    pub fn search(self: &Rc<Self>, text: &str) {
        if self.detail_open.get() {
            self.close_detail();
        }
        self.browse.search(text);
    }

    pub fn on_searched(
        self: &Rc<Self>,
        generation: u64,
        query: &str,
        result: Result<SearchAnswer, ApiError>,
    ) {
        self.browse.on_searched(generation, query, result);
    }

    pub fn on_shown(
        self: &Rc<Self>,
        generation: u64,
        slot: Slot,
        result: Result<NodeView, ApiError>,
    ) {
        match slot {
            Slot::Inspector => self.browse.on_shown(generation, result),
            Slot::Detail => self.detail.on_shown(generation, result),
        }
    }

    pub fn open_detail(self: &Rc<Self>, target: &str, trail: Vec<(String, String)>) {
        self.detail_open.set(true);
        self.detail.open(target, trail);
        self.stack.set_visible_child_name("detail");
    }

    fn close_detail(self: &Rc<Self>) {
        self.detail_open.set(false);
        if self.shown_ready() {
            self.stack.set_visible_child_name("browse");
        }
    }

    /// Whether the results are on screen (not a detail page, not a state body): the only page whose narrow design
    /// has the search row.
    pub fn shows_results(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("browse")
    }

    /// Leaves a detail page for the results (Ctrl K on a narrow window, where only the results have the field).
    pub fn back_to_results(self: &Rc<Self>) {
        if self.detail_open.get() {
            self.close_detail();
        }
    }

    /// Calls `f` whenever the page on screen changes (results, detail, state).
    pub fn connect_page_changed(&self, f: impl Fn() + 'static) {
        self.stack.connect_visible_child_name_notify(move |_| f());
    }

    fn shown_ready(&self) -> bool {
        matches!(
            &*self.ctx.state.borrow(),
            EngineState::Ready { empty: false }
        )
    }

    pub fn set_layout(self: &Rc<Self>, l: Layout) {
        self.layout.set(l);
        self.browse.set_layout(l);
        self.detail.set_layout(l);
        // 520 px in the wide design, 380 in the narrow one
        self.clamp
            .set_max(if l == Layout::Wide { 520 } else { 386 });
    }

    /// Shows what the engine state asks for. Called with every probe: it only rebuilds when something changed.
    pub fn set_state(self: &Rc<Self>, state: &EngineState) {
        let db = self
            .ctx
            .probe
            .borrow()
            .as_ref()
            .map(|p| p.status.db.clone())
            .unwrap_or_default();
        let summary = self
            .ctx
            .probe
            .borrow()
            .as_ref()
            .map(|p| vm::summary_line(&p.stats))
            .unwrap_or_default();
        let key = (state.clone(), format!("{db}|{summary}"));
        if self.shown.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.shown.borrow_mut() = Some(key);
        match state {
            EngineState::Starting => {}
            EngineState::Ready { empty: false } => {
                let page = if self.detail_open.get() {
                    "detail"
                } else {
                    "browse"
                };
                if self.stack.visible_child_name().as_deref() != Some(page) {
                    self.stack.set_visible_child_name(page);
                }
            }
            other => {
                self.detail_open.set(false);
                self.stack.set_visible_child_name("state");
                widgets::clear(&self.body);
                if let Some(t) = vm::state_text(other, &db) {
                    self.build_state(other, &t);
                }
            }
        }
    }

    fn state_icon(name: &'static str, tone: Tone) -> gtk::Box {
        let b = hbox(0);
        b.add_css_class("state-icon");
        b.set_halign(gtk::Align::Center);
        b.set_widget_name("state-icon");
        b.append(&icon(name, 64, &[&format!("{}-fg", tone.class())]));
        b
    }

    fn texts(&self, t: &StateText) {
        let title = label(&t.title, &["state-title"]);
        title.set_widget_name("state-title");
        widgets::line_height(&title, 24);
        title.set_halign(gtk::Align::Fill);
        title.set_xalign(0.5);
        title.set_justify(gtk::Justification::Center);
        title.set_wrap(true);
        self.body.append(&title);
        let text = widgets::wrapping(&t.text, &["state-text"]);
        text.set_widget_name("state-text");
        widgets::line_height(&text, 16);
        text.set_justify(gtk::Justification::Center);
        text.set_xalign(0.5);
        text.set_halign(gtk::Align::Fill);
        self.body.append(&text);
    }

    fn buttons(&self, items: Vec<gtk::Button>) -> gtk::Box {
        let row = hbox(8);
        row.set_halign(gtk::Align::Center);
        row.set_widget_name("state-buttons");
        for b in items {
            row.append(&b);
        }
        row
    }

    fn build_state(self: &Rc<Self>, state: &EngineState, t: &StateText) {
        self.body.append(&Self::state_icon(t.icon, t.tone));
        self.texts(t);
        match state {
            EngineState::Ready { empty: true } => {
                let vault = button(tr("Choose the vault…"), Kind::Primary);
                vault.set_widget_name("btn-vault");
                let memory = button(tr("Import the current Memory"), Kind::Secondary);
                memory.set_widget_name("btn-memory");
                for b in [&vault, &memory] {
                    let me = Rc::downgrade(self);
                    b.connect_clicked(move |_| {
                        if let Some(me) = me.upgrade() {
                            me.ctx.go_first_use();
                        }
                    });
                }
                self.body.append(&self.buttons(vec![vault, memory]));
                let note = label(tr("Nothing leaves this machine."), &["t11", "muted"]);
                note.set_widget_name("state-note");
                widgets::line_height(&note, 13);
                note.set_halign(gtk::Align::Center);
                self.body.append(&note);
            }
            EngineState::Error { detail, .. } => {
                let retry = button(tr("Try again"), Kind::Primary);
                retry.set_widget_name("btn-retry");
                let me = Rc::downgrade(self);
                retry.connect_clicked(move |_| {
                    if let Some(me) = me.upgrade() {
                        me.ctx.refresh();
                    }
                });
                let folder = button(tr("Open the folder"), Kind::Secondary);
                folder.set_widget_name("btn-folder");
                let me = Rc::downgrade(self);
                folder.connect_clicked(move |_| {
                    if let Some(me) = me.upgrade() {
                        me.open_data_folder();
                    }
                });
                let copy = button(tr("Copy the error"), Kind::Flat);
                copy.set_widget_name("btn-copy");
                let me = Rc::downgrade(self);
                let text = t.detail.clone().unwrap_or_else(|| detail.clone());
                copy.connect_clicked(move |b| {
                    b.clipboard().set_text(&text);
                    if let Some(me) = me.upgrade() {
                        me.ctx.toast(tr("Error copied."), Tone::Ok);
                    }
                });
                self.body.append(&self.buttons(vec![retry, folder, copy]));
                if let Some(d) = &t.detail {
                    let l = widgets::wrapping(d, &["mono", "error-detail"]);
                    l.set_selectable(true);
                    l.set_xalign(0.0);
                    widgets::line_height(&l, 15);
                    l.set_widget_name("error-detail");
                    self.body.append(&l);
                }
            }
            _ => {}
        }
    }

    fn open_data_folder(&self) {
        let dir = crate::daemon::data_dir();
        let file = gtk::gio::File::for_path(dir);
        gtk::FileLauncher::new(Some(&file)).open_containing_folder(
            Some(&self.ctx.window),
            gtk::gio::Cancellable::NONE,
            |_| {},
        );
    }
}
