//! "Sincronização do cofre" (design: page "39 · Kalango Mind", frames "Sincronização do cofre"). Left card: the folder,
//! the state, the four numbers, how the engine uses the vault and the actions; right column: the conflicts and the
//! last read. Everything shown is what the service answered (`stats`, `vault sync`); what it does not offer yet
//! (the folder, the state, the conflicts, which files changed, progress) is said as "not available yet" and is a
//! request in docs/TELAS-PEDIDOS-SERVICO.md. The calls go through the worker with a generation.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::extra::{self, Page};
use super::kit;
use super::widgets::{self, button, chip, hbox, icon, label, line_height, vbox, Kind};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::i18n::{tr, trf};
use crate::service::{self, StatsFull, SyncReport, VaultInfo};
use crate::vault_view::{self as view, Last, Model};
use crate::vm::EngineState;

pub const KEY: &str = "vault";

pub const CSS: &str = r#"
.vault-folder { background: @k_surface2; border-radius: 6px; min-width: 40px; min-height: 40px; }
.vault-folder-name { font-size: 15px; font-weight: 600; }
.vault-row { padding: 0; }
.vault-change { padding: 7px 8px; }
.vault-change-tag { min-width: 0; }
"#;

/// What a worker call brings back.
enum Answer {
    Refreshed(Result<(StatsFull, Option<Vec<VaultInfo>>), ApiError>),
    Synced(Result<SyncReport, ApiError>),
}

pub struct VaultPage {
    root: gtk::Box,
    ctx: Rc<Ctx>,
    model: RefCell<Model>,
    refresh_gen: Cell<u64>,
    sync_gen: Cell<u64>,
    wide: Cell<bool>,
    ready: Cell<bool>,
    // the pieces that change
    columns: gtk::Box,
    left: gtk::Box,
    right: gtk::Box,
    folder_title: gtk::Label,
    folder_sub: gtk::Label,
    state_row: gtk::Box,
    tiles: gtk::FlowBox,
    /// "Como o motor usa o cofre": the three switches (read only, they follow the vault's mode) and the line that
    /// says when the mode is not known.
    policy: Vec<gtk::Switch>,
    policy_note: gtk::Label,
    sync: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    changes: gtk::Box,
    empty: gtk::Box,
}

impl VaultPage {
    pub fn build(ctx: Rc<Ctx>) -> Rc<dyn Page> {
        let (root, body, _clamp) = kit::page_frame(2000);
        root.set_widget_name("vault");
        body.set_margin_start(0);
        body.set_margin_end(0);

        // ---- left card
        let left = vbox(0);
        left.add_css_class("xcard");
        left.set_widget_name("vault-card");
        left.set_size_request(420, -1);
        left.set_hexpand(false);
        left.set_valign(gtk::Align::Start);

        let line = hbox(10);
        let folder = hbox(0);
        folder.add_css_class("vault-folder");
        folder.append(&icon("folder", 20, &["accent-fg"]));
        folder.set_valign(gtk::Align::Center);
        let col = vbox(2);
        col.set_valign(gtk::Align::Center);
        col.set_hexpand(true);
        let folder_title = label("", &["vault-folder-name"]);
        folder_title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        line_height(&folder_title, 18);
        let folder_sub = widgets::ellipsized("", &["xnote"]);
        folder_title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        line_height(&folder_sub, 13);
        col.append(&folder_title);
        col.append(&folder_sub);
        line.append(&folder);
        line.append(&col);
        left.append(&line);

        let state_row = hbox(6);
        state_row.set_margin_top(12);
        state_row.set_widget_name("vault-state");
        left.append(&state_row);

        let tiles = widgets::flow(150, 8);
        tiles.set_margin_top(12);
        tiles.set_max_children_per_line(2);
        tiles.set_widget_name("vault-tiles");
        left.append(&tiles);

        let div = hbox(0);
        div.add_css_class("xdivider");
        div.set_margin_top(12);
        left.append(&div);

        let usage = vbox(8);
        usage.set_margin_top(12);
        usage.append(&kit::caps(tr("How the engine uses the vault")));
        let rows = vbox(8);
        let mut policy = Vec::new();
        for text in [
            tr("Your notes: read only"),
            tr("Write in Kalango/ (generated notes)"),
            tr("kalango-* properties in your notes"),
        ] {
            // the vault's mode decides them; changing the mode is not offered by the service here
            let (r, sw) = kit::switch_row(text, false, false);
            r.set_tooltip_text(Some(tr(
                "Follows the vault's mode; the app cannot change the mode yet.",
            )));
            rows.append(&r);
            policy.push(sw);
        }
        usage.append(&rows);
        let policy_note = widgets::wrapping("", &["xnote"]);
        policy_note.set_widget_name("vault-policy-note");
        usage.append(&policy_note);
        let foot = widgets::wrapping(
            tr("The vault is a mirror, not the authority: state, confidence and taint live in the database."),
            &["xnote"],
        );
        usage.append(&foot);
        left.append(&usage);

        let sync = button(tr("Sync now"), Kind::Primary);
        sync.set_widget_name("btn-sync");
        let pause = button(tr("Pause reading"), Kind::Secondary);
        pause.set_widget_name("btn-pause");
        pause.set_sensitive(false);
        pause.set_tooltip_text(Some(tr("The service has no pause yet.")));
        let folder_btn = button(tr("Change folder…"), Kind::Flat);
        folder_btn.set_widget_name("btn-folder");
        // the card keeps the two actions of the design; "Sincronizar agora" sits by the page title
        let actions = kit::button_row(&[&pause, &folder_btn]);
        actions.set_margin_top(12);
        left.append(&actions);
        let pause_why = widgets::wrapping(
            tr("“Pause reading” is not available yet: the service has no pause."),
            &["xnote"],
        );
        pause_why.set_margin_top(6);
        left.append(&pause_why);

        // ---- right column
        let right = vbox(12);
        right.set_hexpand(true);
        right.set_margin_start(4);
        right.set_margin_end(4);
        right.set_margin_top(4);
        let head_row = hbox(12);
        head_row.set_margin_start(4);
        head_row.set_margin_end(4);
        head_row.set_margin_top(4);
        head_row.set_valign(gtk::Align::Start);
        let (head, title, subtitle) = kit::page_header(tr("Vault synchronization"), "");
        head.set_hexpand(true);
        head_row.append(&head);
        let head_chip = hbox(0);
        head_chip.set_valign(gtk::Align::Center);
        head_chip.set_widget_name("vault-chip");
        head_chip.append(&sync);
        head_row.append(&head_chip);
        right.append(&head_row);

        let conflicts = vbox(10);
        conflicts.add_css_class("xcard");
        conflicts.set_widget_name("vault-conflicts");
        let ct = hbox(8);
        ct.append(&kit::caps(tr("Conflicts")));
        ct.append(&kit::soon_chip(tr(
            "The service does not list conflicts yet",
        )));
        conflicts.append(&ct);
        conflicts.append(&widgets::wrapping(
            tr("we never write <<<<<<< in your notes"),
            &["xnote"],
        ));
        conflicts.append(&kit::empty_block(
            "conflicts-empty",
            "info",
            tr("The service does not list conflicts yet"),
            tr("When it does, each one shows here with your version and the engine's side by side. Until then your notes are never touched: yours always wins."),
        ));
        right.append(&conflicts);

        let last = vbox(6);
        last.add_css_class("xcard");
        last.set_widget_name("vault-last");
        let lt = hbox(8);
        lt.append(&kit::caps(tr("Last read")));
        lt.append(&widgets::spacer());
        let total = label("", &["xnote"]);
        total.set_widget_name("vault-total");
        lt.append(&total);
        last.append(&lt);
        let changes = vbox(0);
        changes.set_widget_name("vault-changes");
        last.append(&changes);
        let empty = kit::empty_block(
            "last-empty",
            "clock",
            tr("No read in this session"),
            tr("The service does not keep the history of reads yet, and it lists which notes changed only as counts. Press “Sync now” to read the vault and see what it did."),
        );
        last.append(&empty);
        right.append(&last);

        let columns = hbox(10);
        columns.append(&left);
        columns.append(&right);
        body.append(&columns);

        let page = Rc::new(VaultPage {
            root,
            ctx,
            model: RefCell::new(Model::default()),
            refresh_gen: Cell::new(0),
            sync_gen: Cell::new(0),
            wide: Cell::new(true),
            ready: Cell::new(false),
            columns,
            left,
            right,
            folder_title,
            folder_sub,
            state_row,
            tiles,
            policy,
            policy_note,
            sync: sync.clone(),
            title,
            subtitle,
            changes,
            empty,
        });
        // keep the count label reachable from `render`
        total.set_widget_name("vault-total");
        {
            let w = Rc::downgrade(&page);
            sync.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.sync_now();
                }
            });
            let w = Rc::downgrade(&page);
            folder_btn.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.ctx.go_first_use();
                }
            });
        }
        page.render();
        page
    }

    fn refresh(&self) {
        let g = self.refresh_gen.get() + 1;
        self.refresh_gen.set(g);
        extra::submit(&self.ctx, KEY, g, |sock| {
            Ok(Answer::Refreshed(service::stats(sock).map(|stats| {
                // `vaults` is a request to the service (docs/TELAS-PEDIDOS-SERVICO.md): any error means "not available"
                (stats, service::vaults(sock).ok())
            })))
        });
    }

    fn sync_now(&self) {
        if self.model.borrow().reading {
            return;
        }
        {
            let mut m = self.model.borrow_mut();
            m.reading = true;
            m.failure = None;
        }
        self.render();
        let g = self.sync_gen.get() + 1;
        self.sync_gen.set(g);
        // the sync generation is odd-tagged so it never meets a refresh's number
        extra::submit(&self.ctx, KEY, g * 2 + 1, |sock| {
            Ok(Answer::Synced(service::vault_sync(sock)))
        });
    }

    /// Redraws every piece that depends on the model.
    fn render(&self) {
        let m = self.model.borrow();
        let n = m.vault_count();
        let known = n > 0;
        self.title.set_text(if self.wide.get() {
            tr("Vault synchronization")
        } else {
            tr("Vault")
        });
        self.subtitle.set_text(&if self.wide.get() {
            view::subtitle(&m)
        } else {
            view::short_line(&m)
        });

        // one vault: its folder is the title (the design's "~/Notas") and how the engine uses it below
        let home = std::env::var("HOME").ok();
        let list = m.vaults.clone().unwrap_or_default();
        // the switches show the first vault's mode; with no vault, or a mode the app does not know, they stay off
        // and the line says why (never a made-up setting)
        let modes: Vec<&str> = list.iter().map(|v| v.mode.as_str()).collect();
        let known_policy = modes.first().and_then(|m| view::policy(m));
        for (sw, on) in self.policy.iter().zip(known_policy.unwrap_or([false; 3])) {
            sw.set_active(on);
            sw.set_opacity(if known_policy.is_some() { 1.0 } else { 0.4 });
        }
        let note = match (known_policy, modes.len()) {
            (_, 0) => tr("No vault yet: nothing is read or written.").to_owned(),
            (None, _) => tr("The service did not say this vault's mode.").to_owned(),
            (Some(_), 1) => String::new(),
            (Some(_), _) => {
                tr("These are the first vault's settings; each vault has its own mode.").to_owned()
            }
        };
        self.policy_note.set_visible(!note.is_empty());
        self.policy_note.set_text(&note);
        let (title, sub, tip) = match (n, list.as_slice()) {
            (0, _) => (tr("No vault yet").to_owned(), "—".to_owned(), None),
            (1, [v]) if !v.root.is_empty() => (
                view::tilde(&v.root, home.as_deref()),
                view::mode_text(&v.mode, v.watched),
                Some(v.root.clone()),
            ),
            (1, _) => (tr("Vault imported").to_owned(), "—".to_owned(), None),
            (n, l) => (
                trf("{n} vaults imported", &[("n", n.to_string())]),
                l.iter()
                    .map(|x| view::tilde(&x.root, home.as_deref()))
                    .collect::<Vec<_>>()
                    .join(" · "),
                None,
            ),
        };
        self.folder_title.set_text(&title);
        self.folder_title.set_tooltip_text(tip.as_deref());
        if tip.is_some() {
            self.folder_title.add_css_class("mono");
        } else {
            self.folder_title.remove_css_class("mono");
        }
        self.folder_sub.set_text(&sub);

        widgets::clear(&self.state_row);
        if let Some(c) = view::status_chip(&m) {
            let big = chip(&c);
            big.set_widget_name("status-chip");
            self.state_row.append(&big);
        }
        if known {
            let scanned = m
                .vaults
                .as_ref()
                .and_then(|v| v.iter().filter_map(|x| x.last_scan.clone()).max());
            let when = match (&m.last, scanned) {
                (Some(l), _) => trf("last read at {time}", &[("time", l.at.clone())]),
                (None, Some(ts)) => {
                    trf("last read on {date}", &[("date", crate::dates::short(&ts))])
                }
                (None, None) => tr("never read").to_owned(),
            };
            self.state_row.append(&widgets::wrapping(&when, &["xnote"]));
        }

        // the four numbers
        while let Some(c) = self.tiles.first_child() {
            self.tiles.remove(&c);
        }
        for t in view::tiles(&m) {
            widgets::flow_add(
                &self.tiles,
                &kit::tile(t.name, &t.title, &t.value, &t.note, t.tone),
                150,
            );
        }

        // what the last read did
        widgets::clear(&self.changes);
        match &m.last {
            Some(l) => {
                self.empty.set_visible(false);
                for r in view::change_rows(&l.report) {
                    self.changes.append(&change_row(&r));
                }
                self.changes
                    .set_visible(self.changes.first_child().is_some());
                if let Some(total) = find_label(&self.right, "vault-total") {
                    total.set_text(&view::changes_total(&l.report));
                    total.set_visible(true);
                }
            }
            None => {
                self.empty.set_visible(true);
                // nothing to count: no zero-size pieces in the layout
                self.changes.set_visible(false);
                if let Some(total) = find_label(&self.right, "vault-total") {
                    total.set_text("");
                    total.set_visible(false);
                }
            }
        }

        self.sync
            .set_sensitive(self.ready.get() && known && !m.reading);
        self.sync.set_label(if m.reading {
            tr("Reading…")
        } else {
            tr("Sync now")
        });
        if !known && self.ready.get() {
            self.sync
                .set_tooltip_text(Some(tr("Import a vault first (Change folder…).")));
        } else {
            self.sync.set_tooltip_text(None);
        }
    }

    fn on_refreshed(&self, r: Result<(StatsFull, Option<Vec<VaultInfo>>), ApiError>) {
        {
            let mut m = self.model.borrow_mut();
            match r {
                Ok((stats, vaults)) => {
                    m.stats = Some(stats);
                    m.vaults = vaults;
                    if !m.reading {
                        m.failure = None;
                    }
                }
                Err(e) => m.failure = Some(describe(e)),
            }
        }
        self.render();
    }

    fn on_synced(&self, r: Result<SyncReport, ApiError>) {
        {
            let mut m = self.model.borrow_mut();
            m.reading = false;
            match r {
                Ok(report) => {
                    m.failure = None;
                    let at = glib::DateTime::now_local()
                        .ok()
                        .and_then(|d| d.format("%H:%M").ok())
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    m.last = Some(Last { report, at });
                }
                Err(e) => m.failure = Some(describe(e)),
            }
        }
        self.render();
        // the counts changed: ask again (the numbers come from the service, never from this screen's arithmetic)
        self.refresh();
    }
}

fn describe(e: ApiError) -> String {
    match e {
        ApiError::Off => tr("The engine is stopped.").to_owned(),
        ApiError::TimedOut => tr("The engine took too long to answer.").to_owned(),
        ApiError::Service(s) => s,
        ApiError::Broken(_) => crate::explore::broken_text().to_owned(),
    }
}

/// The label named `name` somewhere under `root` (the few that the render keeps current by name).
fn find_label(root: &impl IsA<gtk::Widget>, name: &str) -> Option<gtk::Label> {
    fn walk(w: &gtk::Widget, name: &str) -> Option<gtk::Label> {
        if w.widget_name() == name {
            return w.clone().downcast::<gtk::Label>().ok();
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            if let Some(l) = walk(&ch, name) {
                return Some(l);
            }
            c = ch.next_sibling();
        }
        None
    }
    walk(root.upcast_ref(), name)
}

/// One row of "Última leitura": tag, title (mono, set as text), what happened.
fn change_row(r: &view::ChangeRow) -> gtk::Box {
    let row = hbox(8);
    row.add_css_class("vault-change");
    let tag = chip(&r.tag);
    tag.set_valign(gtk::Align::Start);
    tag.set_margin_top(2);
    row.append(&tag);
    let col = vbox(2);
    col.set_hexpand(true);
    let t = widgets::wrapping(&r.title, &["xmono"]);
    t.set_selectable(true);
    col.append(&t);
    col.append(&widgets::wrapping(&r.detail, &["xnote"]));
    row.append(&col);
    row
}

impl Page for VaultPage {
    fn root(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
        // the first use's import is this session's first reading
        if let Some(report) = self.ctx.imported.borrow_mut().take() {
            let at = glib::DateTime::now_local()
                .ok()
                .and_then(|d| d.format("%H:%M").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            self.model.borrow_mut().last = Some(Last { report, at });
            self.render();
        }
        if self.ready.get() {
            self.refresh();
        }
    }

    fn set_layout(&self, l: Layout) {
        let wide = l == Layout::Wide;
        self.wide.set(wide);
        self.columns.set_orientation(if wide {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        self.left.set_size_request(if wide { 420 } else { -1 }, -1);
        self.left.set_hexpand(!wide);
        // narrow: the title first, the card with the numbers and actions below it (the design shows the lists first)
        if !wide {
            self.columns
                .reorder_child_after(&self.left, Some(&self.right));
        } else {
            self.columns
                .reorder_child_after(&self.right, Some(&self.left));
        }
        self.render();
    }

    fn set_state(&self, s: &EngineState) {
        let was = self.ready.replace(s.is_ready());
        {
            let mut m = self.model.borrow_mut();
            if matches!(s, EngineState::Off { .. }) {
                m.failure = Some(tr("The engine is stopped.").to_owned());
            } else if s.is_ready() && !m.reading {
                m.failure = None;
            }
        }
        self.render();
        if s.is_ready() && !was {
            self.refresh();
        }
    }

    fn on_answer(&self, generation: u64, payload: Box<dyn Any + Send>) {
        // only the newest answer of each kind repaints: an old one never overwrites a newer screen
        match extra::take::<Answer>(payload) {
            Some(Ok(Answer::Refreshed(r))) if generation == self.refresh_gen.get() => {
                self.on_refreshed(r)
            }
            Some(Ok(Answer::Synced(r))) if generation == self.sync_gen.get() * 2 + 1 => {
                self.on_synced(r)
            }
            _ => {}
        }
    }
}
