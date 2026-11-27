//! The Explorador page. This slice (F0) owns the part every screen shares with it: the engine-state banner and
//! the state bodies of the design ("Estado · vazio / motor desligado / erro"). The list, the graph and the
//! inspector come with the Explorador slice; until then, with data, the page says what the engine holds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::clamp::Clamp;
use super::widgets::{self, button, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout};
use crate::i18n::tr;
use crate::vm::{self, EngineState, StateText, Tone};
use crate::worker::Req;

pub struct Explorer {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    banner: gtk::Box,
    banner_top: gtk::Box,
    banner_actions: gtk::Box,
    banner_icon: gtk::Box,
    banner_title: gtk::Label,
    banner_text: gtk::Label,
    clamp: Clamp,
    body: gtk::Box,
    layout: Cell<Layout>,
    shown: RefCell<Option<(EngineState, String)>>,
}

impl Explorer {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Explorer> {
        let root = vbox(10);
        root.set_hexpand(true);
        root.set_vexpand(true);

        // the banner above the area: icon, words, actions (stacked when narrow)
        let banner = vbox(10);
        banner.add_css_class("banner");
        banner.add_css_class("warn");
        banner.set_widget_name("banner");
        banner.set_visible(false);
        let banner_top = hbox(12);
        let banner_icon = hbox(0);
        banner_icon.add_css_class("banner-icon");
        banner_icon.set_valign(gtk::Align::Center);
        banner_icon.set_widget_name("banner-icon");
        banner_top.append(&banner_icon);
        let col = vbox(2);
        col.set_hexpand(true);
        col.set_valign(gtk::Align::Center);
        let banner_title = label("", &["banner-title"]);
        let banner_text = widgets::wrapping("", &["banner-text"]);
        col.append(&banner_title);
        col.append(&banner_text);
        banner_top.append(&col);
        let banner_actions = hbox(8);
        banner_actions.set_valign(gtk::Align::Center);
        banner_actions.set_halign(gtk::Align::Start);
        banner_top.append(&banner_actions);
        banner.append(&banner_top);
        root.append(&banner);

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
        root.append(&area);

        Rc::new(Explorer {
            root,
            ctx,
            banner,
            banner_top,
            banner_actions,
            banner_icon,
            banner_title,
            banner_text,
            clamp,
            body,
            layout: Cell::new(Layout::Wide),
            shown: RefCell::new(None),
        })
    }

    pub fn set_layout(self: &Rc<Self>, l: Layout) {
        self.layout.set(l);
        // 520 px in the wide design, 380 in the narrow one
        self.clamp.set_max(if l == Layout::Wide { 520 } else { 380 });
        let narrow = l == Layout::Narrow;
        self.banner_top
            .set_orientation(gtk::Orientation::Horizontal);
        // narrow: the actions go under the words, aligned with the icon
        if narrow {
            if self.banner_actions.parent().as_ref() == Some(self.banner_top.upcast_ref()) {
                self.banner_top.remove(&self.banner_actions);
                self.banner.append(&self.banner_actions);
            }
        } else if self.banner_actions.parent().as_ref() == Some(self.banner.upcast_ref()) {
            self.banner.remove(&self.banner_actions);
            self.banner_top.append(&self.banner_actions);
        }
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
        self.set_banner(state);
        widgets::clear(&self.body);
        match state {
            EngineState::Starting => {}
            EngineState::Ready { empty: false } => self.build_with_data(&summary),
            other => {
                if let Some(t) = vm::state_text(other, &db) {
                    self.build_state(other, &t);
                }
            }
        }
    }

    fn set_banner(self: &Rc<Self>, state: &EngineState) {
        widgets::clear(&self.banner_actions);
        let Some((tone, icon_name, title, text)) = vm::banner_text(state) else {
            self.banner.set_visible(false);
            return;
        };
        for c in ["ok", "warn", "error", "info", "accent"] {
            self.banner.remove_css_class(c);
        }
        self.banner.add_css_class(tone.class());
        widgets::clear(&self.banner_icon);
        self.banner_icon
            .append(&icon(icon_name, 32, &[&format!("{}-fg", tone.class())]));
        self.banner_title.set_text(&title);
        self.banner_text.set_text(&text);
        if matches!(state, EngineState::Off { .. }) {
            let start = button(tr("Start the engine"), Kind::Primary);
            start.set_widget_name("btn-start");
            let me = Rc::downgrade(self);
            start.connect_clicked(move |b| {
                if let Some(me) = me.upgrade() {
                    b.set_sensitive(false);
                    me.ctx.worker.send(Req::StartEngine);
                }
            });
            self.banner_actions.append(&start);
            let log = button(tr("See the log"), Kind::Flat);
            log.set_widget_name("btn-log");
            let me = Rc::downgrade(self);
            log.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.open_log();
                }
            });
            self.banner_actions.append(&log);
        }
        self.banner.set_visible(true);
    }

    /// The engine's log (where `kalango-knowd` writes when this window starts it); said plainly when there is none.
    fn open_log(&self) {
        let path = crate::daemon::log_path();
        if path.as_deref().is_some_and(std::path::Path::exists) {
            let file = gtk::gio::File::for_path(path.unwrap());
            gtk::FileLauncher::new(Some(&file)).launch(
                Some(&self.ctx.window),
                gtk::gio::Cancellable::NONE,
                |_| {},
            );
        } else {
            self.ctx
                .toast(tr("There is no log yet: the engine was not started from this window."), Tone::Info);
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
        title.set_halign(gtk::Align::Center);
        title.set_justify(gtk::Justification::Center);
        title.set_wrap(true);
        self.body.append(&title);
        let text = widgets::wrapping(&t.text, &["state-text"]);
        text.set_justify(gtk::Justification::Center);
        text.set_xalign(0.5);
        text.set_halign(gtk::Align::Center);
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
                    l.set_widget_name("error-detail");
                    self.body.append(&l);
                }
            }
            _ => {}
        }
    }

    fn build_with_data(&self, summary: &str) {
        let t = StateText {
            icon: "graph-big",
            tone: Tone::Accent,
            title: tr("Your knowledge is here").into(),
            text: summary.to_owned(),
            detail: None,
        };
        self.body.append(&Self::state_icon(t.icon, t.tone));
        self.texts(&t);
        let note = label(tr("The list and the graph come in the next screens."), &["t11", "muted"]);
        note.set_halign(gtk::Align::Center);
        self.body.append(&note);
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
