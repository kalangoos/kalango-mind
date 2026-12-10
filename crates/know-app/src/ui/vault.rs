//! "Sincronização do cofre" (design: page "39 · Kalango Mind", frames "Sincronização do cofre"). Left card: the folder,
//! the state, the four numbers, how the engine uses the vault and the actions; right column: the conflicts and the
//! last read. Everything shown is what the service answered (`stats`, `vaults`, `vault sync`, and `reviews` for the
//! conflicts the import put in the review queue); what it does not offer yet (the two versions of a conflict side by
//! side, which files changed, progress, pausing) is said as "not available yet" and is a request in
//! docs/TELAS-PEDIDOS-SERVICO.md. The calls go through the worker with a generation.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::clamp::Clamp;
use super::extra::{self, Page};
use super::kit;
use super::widgets::{self, button, chip, hbox, icon, label, line_height, vbox, Kind};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::i18n::{tr, trf};
use crate::queue::Tab;
use crate::service::{self, StatsFull, SyncReport, VaultInfo};
use crate::vault_view::{self as view, Conflicts, Last, Model};
use crate::vm::{EngineState, Tone};

pub const KEY: &str = "vault";

pub const CSS: &str = r#"
.vault-folder { background: @k_surface2; border-radius: 6px; min-width: 40px; min-height: 40px; }
.vault-folder-name { font-size: 15px; font-weight: 600; }
.vault-row { padding: 0; }
.vault-change { padding: 7px 8px; }
.vault-change-tag { min-width: 0; }
.vault-conflict { padding: 7px 8px; border-radius: 6px; }
"#;

/// The conflicts the card lists; the rest wait in the review queue ("N more in the review queue").
const CONFLICTS_SHOWN: usize = 5;

/// The left card's width in the design, and the least it narrows to while it still stands beside the lists.
const CARD_WIDTH: i32 = 420;
const CARD_MIN: i32 = 320;
/// The least the right column (conflicts, last read) keeps beside the card; with less the card goes under it.
const LISTS_FLOOR: i32 = 400;
/// The space between the two columns.
const GAP: i32 = 10;
/// The card's width when it stands under the lists: all there is.
const UNBOUNDED: i32 = 100_000;

/// What one refresh reads: the counts, the vaults (`None`: an older service) and the conflicts.
type Refreshed = (
    StatsFull,
    Option<Vec<VaultInfo>>,
    Result<Conflicts, ApiError>,
);

/// What a worker call brings back.
enum Answer {
    Refreshed(Result<Refreshed, ApiError>),
    Synced(Result<SyncReport, ApiError>),
}

pub struct VaultPage {
    root: gtk::Box,
    ctx: Rc<Ctx>,
    model: RefCell<Model>,
    refresh_gen: Cell<u64>,
    sync_gen: Cell<u64>,
    wide: Cell<bool>,
    /// The width the columns get (the arrangement follows it, see `arrange`).
    fit: kit::Fit,
    ready: Cell<bool>,
    /// The capture aid ran (see `test_aid`).
    aid_done: Cell<bool>,
    // the pieces that change
    columns: gtk::Box,
    left: gtk::Box,
    /// Holds the card at its width beside the lists: a long name in it never takes their room.
    card_width: Clamp,
    right: gtk::Box,
    folder_title: gtk::Label,
    folder_sub: gtk::Label,
    state_row: gtk::Box,
    tiles: gtk::FlowBox,
    /// "Como o motor usa o cofre": the three switches (read only, they follow the vault's mode), each with the "—"
    /// that takes its place when the mode is not known, and the line that says why.
    policy: Vec<(gtk::Switch, gtk::Label)>,
    policy_note: gtk::Label,
    sync: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    changes: gtk::Box,
    empty: gtk::Box,
    // the conflicts card
    conflicts_title: gtk::Label,
    conflict_list: gtk::Box,
    conflict_more: gtk::Box,
    conflict_more_text: gtk::Label,
    /// The queue's tab "N more" opens.
    more_tab: Cell<Tab>,
    /// Reading, none, or the error (rebuilt on each render).
    conflict_state: gtk::Box,
    diff: gtk::Box,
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
        left.set_size_request(CARD_WIDTH, -1);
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
            // with no mode from the service the switch gives way to "—": never a made-up on or off
            let unknown = kit::unknown_mark(tr("The service did not say this vault's mode."));
            unknown.set_visible(false);
            r.append(&unknown);
            rows.append(&r);
            policy.push((sw, unknown));
        }
        usage.append(&rows);
        let policy_note = widgets::wrapping("", &["xnote"]);
        policy_note.set_widget_name("vault-policy-note");
        usage.append(&policy_note);
        let foot = widgets::wrapping(
            tr("The vault is a mirror, not the authority: state, confidence and the outside-content mark live in the database."),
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

        // the conflicts the import put in the review queue: conflict copies and git merge markers
        let conflicts = vbox(10);
        conflicts.add_css_class("xcard");
        conflicts.set_widget_name("vault-conflicts");
        let ct = hbox(8);
        let conflicts_title = kit::caps(tr("Conflicts"));
        conflicts_title.set_widget_name("conflicts-title");
        ct.append(&conflicts_title);
        let never = widgets::ellipsized(tr("we never write <<<<<<< in your notes"), &["xnote"]);
        never.set_xalign(1.0);
        ct.append(&never);
        conflicts.append(&ct);
        let conflict_list = vbox(2);
        conflict_list.set_widget_name("conflict-list");
        conflicts.append(&conflict_list);
        let conflict_more = hbox(8);
        conflict_more.set_widget_name("conflict-more");
        let conflict_more_text = widgets::ellipsized("", &["xnote"]);
        conflict_more.append(&conflict_more_text);
        let open_queue = button(tr("Open the review queue"), Kind::Flat);
        open_queue.set_widget_name("btn-conflicts-queue");
        conflict_more.append(&open_queue);
        conflicts.append(&conflict_more);
        let conflict_state = vbox(0);
        conflict_state.set_widget_name("conflict-state");
        conflicts.append(&conflict_state);
        // the two versions side by side and "keep yours / take the engine's" need the service (C2)
        let diff = kit::empty_block(
            "conflicts-diff",
            "info",
            tr("Side by side not available yet"),
            tr("The service does not give your version and the engine's side by side yet, nor a way to keep one of them. Open a conflict in the review queue to see it; your note is never touched."),
        );
        conflicts.append(&diff);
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
        let card_width = Clamp::new(CARD_WIDTH, &left);
        card_width.set_hexpand(false);
        card_width.set_valign(gtk::Align::Start);
        columns.append(&card_width);
        columns.append(&right);
        let fit = kit::Fit::new(&columns, 0);
        body.append(&fit);

        let page = Rc::new(VaultPage {
            root,
            ctx,
            model: RefCell::new(Model::default()),
            refresh_gen: Cell::new(0),
            sync_gen: Cell::new(0),
            wide: Cell::new(true),
            fit,
            ready: Cell::new(false),
            aid_done: Cell::new(false),
            columns,
            left,
            card_width,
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
            conflicts_title,
            conflict_list,
            conflict_more,
            conflict_more_text,
            more_tab: Cell::new(Tab::Conflicts),
            conflict_state,
            diff,
        });
        // keep the count label reachable from `render`
        total.set_widget_name("vault-total");
        {
            let w = Rc::downgrade(&page);
            page.fit.connect_width(move |_| {
                if let Some(p) = w.upgrade() {
                    p.arrange();
                }
            });
            let w = Rc::downgrade(&page);
            sync.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.sync_now();
                }
            });
            let w = Rc::downgrade(&page);
            open_queue.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.ctx.open_review(p.more_tab.get(), None);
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

    /// The card beside the lists while both keep their least width (the card narrows from 420 to 320 px first);
    /// otherwise, as at 480 px, the title and the lists first and the card under them.
    fn arrange(&self) {
        let width = self.fit.given();
        let lists = self.right.measure(gtk::Orientation::Horizontal, -1).0;
        let card = (width - GAP - lists.max(LISTS_FLOOR)).min(CARD_WIDTH);
        let row = self.wide.get() && card >= CARD_MIN;
        self.columns.set_orientation(if row {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        self.left.set_size_request(if row { card } else { -1 }, -1);
        self.left.set_hexpand(!row);
        self.card_width.set_max(if row { card } else { UNBOUNDED });
        self.card_width.set_hexpand(!row);
        // stacked under the lists, the card keeps their 4 px inset so every card shares one edge
        let inset = if row { 0 } else { 4 };
        self.card_width.set_margin_start(inset);
        self.card_width.set_margin_end(inset);
        if row {
            self.columns
                .reorder_child_after(&self.right, Some(&self.card_width));
        } else {
            self.columns
                .reorder_child_after(&self.card_width, Some(&self.right));
        }
    }

    fn refresh(&self) {
        let g = self.refresh_gen.get() + 1;
        self.refresh_gen.set(g);
        extra::submit(&self.ctx, KEY, g, |sock| {
            Ok(Answer::Refreshed(service::stats(sock).map(|stats| {
                // `vaults` is a request to the service (docs/TELAS-PEDIDOS-SERVICO.md): any error means "not available"
                (stats, service::vaults(sock).ok(), view::conflicts(sock))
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
        // the switches show the first vault's mode; with no vault, or a mode the app does not know, each gives way to
        // "—" and the line says why (never a made-up setting)
        let modes: Vec<&str> = list.iter().map(|v| v.mode.as_str()).collect();
        let known_policy = modes.first().and_then(|m| view::policy(m));
        let note = match (known_policy, modes.len()) {
            (_, 0) if n == 0 => tr("No vault yet: nothing is read or written.").to_owned(),
            (None, _) => tr("The service did not say this vault's mode.").to_owned(),
            (Some(_), 1) => String::new(),
            (Some(_), _) => {
                tr("These are the first vault's settings; each vault has its own mode.").to_owned()
            }
        };
        self.policy_note.set_visible(!note.is_empty());
        self.policy_note.set_text(&note);
        for ((sw, unknown), on) in self.policy.iter().zip(known_policy.unwrap_or([false; 3])) {
            sw.set_active(on);
            sw.set_visible(known_policy.is_some());
            unknown.set_visible(known_policy.is_none());
            unknown.set_tooltip_text(Some(&note));
        }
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

        self.render_conflicts(&m);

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
        drop(m);
        // new content can need more room than the arrangement chosen for this width
        self.arrange();
    }

    /// The "Conflitos" card: the count in the title, a row per conflict (it opens the item in the review queue), how
    /// many more the queue has, and the side-by-side block that waits for the service.
    fn render_conflicts(&self, m: &Model) {
        widgets::clear(&self.conflict_list);
        widgets::clear(&self.conflict_state);
        let state_block = |name: &str, ic: &'static str, title: &str, text: &str| {
            self.conflict_state
                .append(&kit::empty_block(name, ic, title, text));
            self.conflict_state.set_visible(true);
        };
        self.conflict_state.set_visible(false);
        self.conflict_more.set_visible(false);
        self.diff.set_visible(false);
        self.conflict_list.set_visible(false);
        match &m.conflicts {
            None => {
                self.conflicts_title
                    .set_text(&tr("Conflicts").to_uppercase());
                if let (false, Some(f)) = (self.ready.get(), &m.failure) {
                    state_block(
                        "conflicts-error",
                        "alert",
                        tr("Could not read the conflicts"),
                        f,
                    );
                } else {
                    self.conflict_state
                        .append(&widgets::wrapping(tr("Reading…"), &["xnote"]));
                    self.conflict_state.set_visible(true);
                }
            }
            Some(Err(why)) => {
                self.conflicts_title
                    .set_text(&tr("Conflicts").to_uppercase());
                state_block(
                    "conflicts-error",
                    "alert",
                    tr("Could not read the conflicts"),
                    why,
                );
            }
            Some(Ok(c)) => {
                self.conflicts_title.set_text(
                    &trf("Conflicts · {n}", &[("n", view::conflicts_count(c))]).to_uppercase(),
                );
                if c.total == 0 {
                    state_block(
                        "conflicts-none",
                        "check",
                        tr("No conflicts"),
                        tr("No conflict copy and no note with conflict marks is waiting in the review queue."),
                    );
                    return;
                }
                let all = view::conflict_rows(c, usize::MAX);
                for r in all.iter().take(CONFLICTS_SHOWN) {
                    self.conflict_list.append(&self.conflict_row(r));
                }
                self.conflict_list
                    .set_visible(self.conflict_list.first_child().is_some());
                let shown = all.len().min(CONFLICTS_SHOWN);
                if let Some(more) = view::more_conflicts(c, shown) {
                    self.conflict_more_text.set_text(&more);
                    self.more_tab
                        .set(all.get(shown).map_or(Tab::Conflicts, |r| r.tab));
                    self.conflict_more.set_visible(true);
                }
                self.diff.set_visible(true);
            }
        }
    }

    /// One conflict: the warning (gold for a conflict copy, coral for merge markers), the note's path, the reason and
    /// the day; a click opens it in the review queue.
    fn conflict_row(&self, r: &view::ConflictRow) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("flat");
        b.add_css_class("vault-conflict");
        b.set_widget_name(&format!("conflict-{}", r.id));
        b.set_tooltip_text(Some(tr("Open in the review queue")));
        let row = hbox(8);
        let warn = icon(
            "alert",
            14,
            &[if r.tone == Tone::Warn {
                "warn-fg"
            } else {
                "error-fg"
            }],
        );
        warn.set_valign(gtk::Align::Start);
        warn.set_margin_top(1);
        row.append(&warn);
        let col = vbox(2);
        col.set_hexpand(true);
        let t = widgets::wrapping(&r.title, &["xmono"]);
        t.set_max_width_chars(1);
        line_height(&t, 16);
        col.append(&t);
        let d = widgets::ellipsized(&r.detail, &["xnote"]);
        line_height(&d, 13);
        col.append(&d);
        row.append(&col);
        let chev = icon("right", 12, &["muted-fg"]);
        chev.set_valign(gtk::Align::Start);
        chev.set_margin_top(2);
        row.append(&chev);
        b.set_child(Some(&row));
        let ctx = self.ctx.clone();
        let (tab, id) = (r.tab, r.id.clone());
        b.connect_clicked(move |_| ctx.open_review(tab, Some(&id)));
        b
    }

    fn on_refreshed(&self, r: Result<Refreshed, ApiError>) {
        {
            let mut m = self.model.borrow_mut();
            match r {
                Ok((stats, vaults, conflicts)) => {
                    m.stats = Some(stats);
                    m.vaults = vaults;
                    m.conflicts = Some(conflicts.map_err(describe));
                    if !m.reading {
                        m.failure = None;
                    }
                }
                Err(e) => m.failure = Some(describe(e)),
            }
        }
        self.render();
        self.test_aid();
    }

    /// Test aid for the captures, never set in the real app: `KALANGO_MIND_CONFLITO=1` clicks the first conflict once
    /// the service answered (the queue opens on it).
    fn test_aid(&self) {
        if std::env::var("KALANGO_MIND_CONFLITO").as_deref() != Ok("1")
            || self.aid_done.replace(true)
        {
            return;
        }
        if let Some(b) = self
            .conflict_list
            .first_child()
            .and_downcast::<gtk::Button>()
        {
            b.emit_clicked();
        }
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
        self.wide.set(l == Layout::Wide);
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
