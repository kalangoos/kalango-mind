//! "Ajustes" (design: page "39 · Kalango Mind", frames "Ajustes"): models, indexing that yields to the person, the
//! context budget, storage and retention, and learning. Three columns that fit the width (a flow box, one column when
//! narrow). Only what has real data is alive: the engine's state (indexing card) and the database's size and counts
//! (`stats`, storage card). The rest is the design's layout with locked controls and a marker that says, in people
//! words, that it is not there yet (docs/TELAS-PEDIDOS-SERVICO.md, section "Ajustes"). A marker sits only over what it
//! is about: the storage card's size and counts are real, so its marker goes on the retention lines, not on the title.
//! Nothing here pretends a loaded model or a saved setting.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::extra::{self, Page};
use super::kit;
use super::widgets::{self, hbox, icon, label, line_height, vbox};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::i18n::tr;
use crate::service::{self, StatsFull};
use crate::settings_view::{self as view, Locked};
use crate::vm::EngineState;

pub const KEY: &str = "settings";

/// The least width of a column of cards: as many columns as fit side by side, at most three.
const COLUMN_MIN: i32 = 360;

pub const CSS: &str = r#"
.set-model { padding: 14px 10px; }
.set-chip { background: @k_surface2; border-radius: 6px; min-width: 32px; min-height: 32px; }
.set-notice { background: @k_surface; border: 1px solid @k_border; border-radius: 6px; padding: 12px; }
.set-notice.ok { border-color: @k_teal; }
.set-notice.warn { border-color: @k_gold; }
.set-notice.error { border-color: @k_coral; }
.set-kv { padding: 3px 0; }
"#;

pub struct SettingsPage {
    root: gtk::Box,
    ctx: Rc<Ctx>,
    generation: Cell<u64>,
    state: RefCell<EngineState>,
    stats: RefCell<Option<StatsFull>>,
    notice: gtk::Box,
    db_line: gtk::Label,
    db_size: gtk::Label,
    counts: gtk::Box,
    path: gtk::Label,
    subtitle: gtk::Label,
    /// The first two columns and the indexing card, which goes first when narrow (the design's 480 px frame).
    models_col: gtk::Box,
    indexing_col: gtk::Box,
    indexing: gtk::Box,
}

/// A setting row: the switch with the service's value (off the person's reach: nothing is saved from here yet), or
/// "—" when the service does not have the setting.
fn setting_row(r: &view::SettingRow) -> gtk::Box {
    let why = tr("The engine does not have this setting yet.");
    match r.value {
        Some(on) => {
            let (row, _) = kit::switch_row(r.label, on, false);
            row
        }
        None => kit::unknown_row(r.label, why),
    }
}

/// The marker of a block the engine does not back yet: its words, and what is missing in the tooltip.
fn locked_marker(l: Locked) -> gtk::Box {
    let (text, reason) = l.marker();
    kit::marker(text, reason)
}

fn model_row(m: &view::ModelRow) -> gtk::Box {
    let row = hbox(10);
    row.add_css_class("set-model");
    let chip_box = hbox(0);
    chip_box.add_css_class("set-chip");
    chip_box.set_valign(gtk::Align::Center);
    chip_box.append(&icon("cpu", 16, &["accent-fg"]));
    chip_box.set_halign(gtk::Align::Center);
    row.append(&chip_box);
    let col = vbox(1);
    col.set_hexpand(true);
    let role = label(&m.role, &["xnote"]);
    line_height(&role, 13);
    let name = label(m.name, &["xmono", "semibold"]);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line_height(&name, 16);
    let detail = widgets::ellipsized(&m.detail, &["xnote"]);
    line_height(&detail, 13);
    col.append(&role);
    col.append(&name);
    col.append(&detail);
    row.append(&col);
    row.append(&locked_marker(Locked::Models));
    row
}

impl SettingsPage {
    pub fn build(ctx: Rc<Ctx>) -> Rc<dyn Page> {
        let (root, body, _clamp) = kit::page_frame(2200);
        root.set_widget_name("settings");

        let head_row = hbox(0);
        head_row.set_margin_start(8);
        head_row.set_margin_end(8);
        head_row.set_margin_top(8);
        head_row.set_margin_bottom(12);
        let (head, _t, subtitle) = kit::page_header(
            tr("Settings"),
            tr("All local. The service exits after 10 minutes without use; closing the window stops nothing."),
        );
        head.set_hexpand(true);
        head_row.append(&head);
        body.append(&head_row);

        // three columns at 1640, two from about 860 px, one below
        let cols = widgets::flow(COLUMN_MIN, 10);
        cols.set_max_children_per_line(3);
        cols.set_margin_start(4);
        cols.set_margin_end(4);
        cols.set_widget_name("settings-columns");

        // ---- column 1: models, context budget
        let c1 = vbox(10);
        let (models, mb) = kit::section_card("set-models", tr("Models (GPU first)"), None);
        let rows = vbox(4);
        for m in view::model_rows() {
            rows.append(&model_row(&m));
        }
        mb.append(&rows);
        mb.append(&widgets::wrapping(
            tr("Never two big models at once in the GPU's memory."),
            &["xnote"],
        ));
        c1.append(&models);
        let (budget, bb) = kit::section_card(
            "set-budget",
            tr("Context budget"),
            Some(locked_marker(Locked::Budget)),
        );
        bb.append(&kit::locked_field(
            "budget-tokens",
            tr("Tokens per task"),
            "—",
            tr("How much of the agent's context memory may take."),
        ));
        bb.append(&kit::locked_field(
            "budget-source",
            tr("Maximum per source"),
            "—",
            tr("How many items of one source go in at most."),
        ));
        for r in view::budget_rows() {
            bb.append(&setting_row(&r));
        }
        c1.append(&budget);

        // ---- column 2: indexing, learning
        let c2 = vbox(10);
        let (indexing, ib) = kit::section_card(
            "set-indexing",
            tr("Indexing that yields to you"),
            Some(locked_marker(Locked::Indexing)),
        );
        let notice = hbox(12);
        notice.add_css_class("set-notice");
        notice.set_widget_name("engine-notice");
        ib.append(&notice);
        let sw = vbox(8);
        for r in view::indexing_rows() {
            sw.append(&setting_row(&r));
        }
        ib.append(&sw);
        ib.append(&widgets::wrapping(
            tr("With these rules, background work will yield to you: it will stop while you use the machine or the GPU. They come with the models."),
            &["xnote"],
        ));
        c2.append(&indexing);
        let (learn, lb) = kit::section_card(
            "set-learn",
            tr("Learn"),
            Some(locked_marker(Locked::Learning)),
        );
        let sw = vbox(8);
        for r in view::learning_rows() {
            sw.append(&setting_row(&r));
        }
        lb.append(&sw);
        c2.append(&learn);

        // ---- column 3: storage and retention. The size, the counts and the path are real (`stats`, `status`), so
        // the title has no marker: it goes on the retention lines, the only part the service does not have.
        let c3 = vbox(10);
        let (storage, sb) = kit::section_card("set-storage", tr("Storage and retention"), None);
        let top = hbox(8);
        let db_line = label(tr("Database (a single file)"), &["t12"]);
        db_line.set_hexpand(true);
        let db_size = label("—", &["xsub", "tnum"]);
        db_size.set_widget_name("db-size");
        top.append(&db_line);
        top.append(&db_size);
        sb.append(&top);
        let counts = vbox(0);
        counts.set_widget_name("storage-counts");
        sb.append(&counts);
        let path = widgets::wrapping("", &["xmono", "dim", "t11"]);
        path.set_selectable(true);
        path.set_widget_name("db-path");
        sb.append(&path);
        let div = hbox(0);
        div.add_css_class("xdivider");
        sb.append(&div);
        let retention = vbox(10);
        retention.set_widget_name("retention");
        let head = hbox(8);
        let rt = label(tr("Retention"), &["t12", "semibold"]);
        line_height(&rt, 15);
        head.append(&rt);
        head.append(&widgets::spacer());
        head.append(&locked_marker(Locked::Retention));
        retention.append(&head);
        // the reason is said once, by the marker; each locked field repeats it in its tooltip
        let field = |name: &str, title: &str| {
            let f = kit::locked_field(name, title, "—", "");
            f.set_tooltip_text(Some(Locked::Retention.marker().1));
            f
        };
        retention.append(&field(
            "retention-hyp",
            tr("Hypotheses with no new evidence expire in"),
        ));
        retention.append(&field("retention-ctx", tr("Context log kept for")));
        for r in view::retention_rows() {
            retention.append(&setting_row(&r));
        }
        sb.append(&retention);
        c3.append(&storage);
        c3.append(&widgets::spacer());

        for c in [&c1, &c2, &c3] {
            c.set_valign(gtk::Align::Start);
            widgets::flow_add(&cols, c, COLUMN_MIN);
        }
        body.append(&cols);

        let page = Rc::new(SettingsPage {
            root,
            ctx,
            generation: Cell::new(0),
            state: RefCell::new(EngineState::Starting),
            stats: RefCell::new(None),
            notice,
            db_line,
            db_size,
            counts,
            path,
            subtitle,
            models_col: c1,
            indexing_col: c2,
            indexing,
        });
        page.render();
        page
    }

    fn refresh(&self) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        extra::submit(&self.ctx, KEY, g, service::stats);
    }

    fn render(&self) {
        // the engine's state
        widgets::clear(&self.notice);
        let probe = self.ctx.probe.borrow().clone();
        let (tone, ic, title, text) =
            view::engine_notice(&self.state.borrow(), probe.as_ref().map(|p| &p.status));
        for c in ["ok", "warn", "error"] {
            self.notice.remove_css_class(c);
        }
        self.notice.add_css_class(tone.class());
        let i = hbox(0);
        i.add_css_class("set-chip");
        i.set_valign(gtk::Align::Start);
        i.set_halign(gtk::Align::Center);
        i.append(&icon(
            ic,
            16,
            &[match tone {
                crate::vm::Tone::Ok => "ok-fg",
                crate::vm::Tone::Warn => "warn-fg",
                _ => "error-fg",
            }],
        ));
        self.notice.append(&i);
        let col = vbox(2);
        col.set_hexpand(true);
        col.append(&widgets::wrapping(&title, &["t12", "semibold"]));
        if !text.is_empty() {
            col.append(&widgets::wrapping(&text, &["xnote"]));
        }
        self.notice.append(&col);

        // the database
        self.db_line.set_text(tr("Database (a single file)"));
        widgets::clear(&self.counts);
        match &*self.stats.borrow() {
            Some(s) => {
                self.db_size.set_text(&view::size_text(s.db_bytes));
                for (k, v) in view::storage_rows(s) {
                    let r = hbox(8);
                    r.add_css_class("set-kv");
                    let kl = widgets::ellipsized(&k, &["xsub"]);
                    line_height(&kl, 15);
                    r.append(&kl);
                    let vl = label(&v, &["t12", "tnum"]);
                    line_height(&vl, 15);
                    r.append(&vl);
                    self.counts.append(&r);
                }
            }
            None => self.db_size.set_text("—"),
        }
        let db = probe.map(|p| p.status.db).unwrap_or_default();
        self.path.set_text(&db);
        self.path.set_visible(!db.is_empty());
    }
}

impl Page for SettingsPage {
    fn root(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
        if self.state.borrow().is_ready() {
            self.refresh();
        }
        self.render();
    }

    fn set_layout(&self, l: Layout) {
        let wide = l == Layout::Wide;
        // narrow: the short line and the indexing card first, the models after it (the design's 480 px frame)
        self.subtitle.set_text(if wide {
            tr("All local. The service exits after 10 minutes without use; closing the window stops nothing.")
        } else {
            tr("All local")
        });
        let home = if wide {
            &self.indexing_col
        } else {
            &self.models_col
        };
        if self.indexing.parent().as_ref() != Some(home.upcast_ref()) {
            if let Some(p) = self.indexing.parent().and_downcast::<gtk::Box>() {
                p.remove(&self.indexing);
            }
            home.prepend(&self.indexing);
        }
    }

    fn set_state(&self, s: &EngineState) {
        let was = self.state.replace(s.clone()).is_ready();
        self.render();
        if s.is_ready() && !was {
            self.refresh();
        }
    }

    fn on_answer(&self, generation: u64, payload: Box<dyn Any + Send>) {
        if generation != self.generation.get() {
            return;
        }
        if let Some(r) = extra::take::<StatsFull>(payload) {
            match r {
                Ok(s) => *self.stats.borrow_mut() = Some(s),
                // a failed read keeps what was there: the engine state card already says what is wrong
                Err(
                    ApiError::Off | ApiError::TimedOut | ApiError::Service(_) | ApiError::Broken(_),
                ) => {}
            }
            self.render();
        }
    }
}
