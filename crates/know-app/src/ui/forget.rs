//! "Esquecer e exportar": forget an item with the cascade in view, and take knowledge out. Left column: the four
//! scopes, the target, the cascade, the buttons; right column (below it when the page has no room for both): the
//! export. Forgetting happens only on the person's click on "Esquecer de verdade", after the service's own preview
//! was shown; the calls go through the worker with a generation, so an old answer never repaints a newer screen.
//! Measures: the design's page "39 · Kalango Mind · Esquecer e exportar" (wide, light, narrow) and the three
//! frames of "Fluxo 3 · Esquecer" (confirm, fades away, forgotten).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::clamp::Clamp;
use super::widgets::{self, button, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::forget::{
    self, can_confirm, Cascade, ExportFormat, ExportOptions, ForgetDone, Phase, PreviewAnswer,
    Previewed, Scope, TargetKind,
};
use crate::i18n::{tr, trf};
use crate::vm::{EngineState, Tone};
use crate::worker::Req;

pub struct Forget {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    columns: gtk::Box,
    left_clamp: Clamp,
    header_row: gtk::Box,
    export_panel: gtk::Box,
    layout: Cell<Layout>,
    /// The page's width (0 until it is first allocated: the compact arrangement until then).
    width: Cell<i32>,
    tabs: Vec<gtk::ToggleButton>,
    scope: Cell<Scope>,
    target_box: gtk::Box,
    entry: gtk::Entry,
    /// A target handed over by another screen and the name shown for it in the field: `(target, name)`.
    picked: RefCell<Option<(String, String)>>,
    see: gtk::Button,
    hint: gtk::Label,
    result: gtk::Box,
    unavailable: gtk::Box,
    phase: RefCell<Phase>,
    /// The rows of the cascade on the screen (they fade away once it is forgotten).
    cascade_rows: RefCell<Vec<gtk::Widget>>,
    generation: Cell<u64>,
    pulse: Cell<u64>,
    ready: Cell<bool>,
    // export
    export_options: RefCell<ExportOptions>,
    export_tainted: gtk::Switch,
    export_sensitive: gtk::Switch,
    export_note: gtk::Label,
    export_warning: gtk::Label,
    export_button: gtk::Button,
    export_result: gtk::Label,
    export_generation: Cell<u64>,
    export_busy: Cell<bool>,
    /// The "JSON" choice of the format.
    format_json: gtk::ToggleButton,
    /// An export asked for ([`Forget::export_json`]) while the engine was not ready or another export ran, and when:
    /// it starts when they are, if that is within [`EXPORT_WAIT`].
    export_wanted: Cell<Option<std::time::Instant>>,
    /// The save dialog is open (a second request does not open another).
    choosing: Cell<bool>,
}

/// How long an export asked for before the engine was ready still starts by itself once it is (the engine coming back
/// much later must not open a save dialog nobody is waiting for).
const EXPORT_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The export panel beside the forget column (the design's 360 px) and the gap between them.
const EXPORT_WIDE: i32 = 360;
const GAP: i32 = 16;
/// The columns' side margins (8 + 4).
const INSETS: i32 = 12;
/// The least width of the forget column beside the export panel: with less, the panel goes under it.
const LEFT_MIN: i32 = 420;
/// From this width of the forget column, the scopes sit on the right of the title, as in the design.
const HEADER_ROW: i32 = 600;

fn caps(text: &str) -> gtk::Label {
    label(&text.to_uppercase(), &["muted", "t10", "semibold"])
}

fn card() -> gtk::Box {
    let c = vbox(10);
    c.add_css_class("card");
    c
}

/// A banner card (the design's "Fora do nosso alcance"): icon, title, text.
pub(super) fn banner(tone: Tone, ic: &'static str, title: &str, text: &str) -> gtk::Box {
    let b = hbox(12);
    b.add_css_class("banner");
    b.add_css_class(tone.class());
    let i = hbox(0);
    i.add_css_class("banner-icon");
    i.set_valign(gtk::Align::Start);
    i.append(&icon(
        ic,
        16,
        &[match tone {
            Tone::Error => "error-fg",
            Tone::Ok => "ok-fg",
            Tone::Warn => "warn-fg",
            _ => "text2",
        }],
    ));
    b.append(&i);
    let col = vbox(2);
    col.set_hexpand(true);
    col.append(&widgets::wrapping(title, &["banner-title"]));
    col.append(&widgets::wrapping(text, &["banner-text"]));
    b.append(&col);
    b
}

fn out_of_reach() -> gtk::Box {
    let b = banner(
        Tone::Warn,
        "alert",
        tr("Out of our reach"),
        tr("Copies outside the database are not reached: the vault's git history, Syncthing, backups and SSD blocks. Erase them there if you need to."),
    );
    b.set_widget_name("out-of-reach");
    b
}

fn switch_row(title: &str) -> (gtk::Box, gtk::Switch) {
    let row = hbox(10);
    let l = widgets::wrapping(title, &["t12"]);
    row.append(&l);
    let sw = gtk::Switch::new();
    sw.set_valign(gtk::Align::Center);
    sw.set_halign(gtk::Align::End);
    row.append(&sw);
    (row, sw)
}

impl Forget {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Forget> {
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name("forget");

        // ---- left column
        let left = vbox(12);
        let head = vbox(4);
        head.append(&widgets::wrapping(tr("Forget"), &["title22"]));
        head.append(&widgets::wrapping(
            tr("Forgetting erases from the disk of truth: database, WAL, indexed text and the generated note."),
            &["muted", "t13"],
        ));

        let (seg, tabs) = widgets::segmented(&Scope::ALL.map(Scope::title), |_| {});
        seg.set_halign(gtk::Align::Start);
        seg.set_widget_name("scopes");
        for (t, s) in tabs.iter().zip(Scope::ALL) {
            t.set_widget_name(match s {
                Scope::Item => "tab-item",
                Scope::Source => "tab-source",
                Scope::Person => "tab-person",
                Scope::Everything => "tab-everything",
            });
        }
        let header_row = hbox(10);
        header_row.set_widget_name("forget-header");
        head.set_hexpand(true);
        seg.set_valign(gtk::Align::Center);
        header_row.append(&head);
        header_row.append(&seg);
        left.append(&header_row);

        // the target: a field, and the button that asks the service what would go
        let target_box = vbox(8);
        let field_row = hbox(8);
        let field = hbox(8);
        field.add_css_class("searchbox");
        field.set_hexpand(true);
        field.append(&icon("search", 13, &["muted-fg"]));
        let entry = gtk::Entry::new();
        entry.set_widget_name("forget-entry");
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some(tr("Path of a note in the vault")));
        field.append(&entry);
        field_row.append(&field);
        let see = button(tr("See what goes"), Kind::Secondary);
        see.set_widget_name("btn-preview");
        field_row.append(&see);
        target_box.append(&field_row);
        let hint = widgets::wrapping("", &["muted", "t11"]);
        hint.set_widget_name("target-hint");
        hint.set_visible(false);
        target_box.append(&hint);
        left.append(&target_box);

        let result = vbox(12);
        result.set_widget_name("forget-result");
        left.append(&result);

        let unavailable = vbox(0);
        unavailable.set_visible(false);
        left.append(&unavailable);

        // ---- right column: export
        let export_panel = card();
        export_panel.set_widget_name("export-panel");
        export_panel.set_valign(gtk::Align::Start);
        export_panel.append(&caps(tr("Export")));
        let (fmt, fmt_buttons) = widgets::segmented(&[tr("Markdown vault"), tr("JSON")], |_| {});
        fmt.set_halign(gtk::Align::Fill);
        fmt.set_widget_name("export-format");
        fmt_buttons[0].set_widget_name("format-vault");
        fmt_buttons[1].set_widget_name("format-json");
        export_panel.append(&fmt);
        let (tainted_row, export_tainted) =
            switch_row(tr("Include items with external content (taint)"));
        export_tainted.set_widget_name("switch-tainted");
        let (sensitive_row, export_sensitive) = switch_row(tr("Include sensitive items"));
        export_sensitive.set_widget_name("switch-sensitive");
        // the design's scope, hypotheses and estimate: the service does not take them yet (said, not hidden)
        let scope_row = hbox(10);
        scope_row.append(&widgets::wrapping(tr("Scope"), &["t12"]));
        scope_row.append(&widgets::spacer());
        scope_row.append(&super::kit::soon_chip(tr(
            "The service exports everything you may see; it does not take a scope yet.",
        )));
        export_panel.append(&scope_row);
        export_panel.append(&tainted_row);
        export_panel.append(&sensitive_row);
        let (hyp_row, hyp) = switch_row(tr("Include hypotheses"));
        hyp.set_active(true);
        hyp.set_sensitive(false);
        hyp_row.set_tooltip_text(Some(tr(
            "The service always exports the hypotheses; it does not take this choice yet.",
        )));
        export_panel.append(&hyp_row);
        export_panel.append(&widgets::wrapping(
            tr("Hypotheses always go in: the service does not take this choice yet. The estimate (how many items, how many MB) is not available yet."),
            &["muted", "t11"],
        ));
        let export_warning = widgets::wrapping("", &["warn-fg", "t11"]);
        export_warning.set_visible(false);
        export_panel.append(&export_warning);
        let export_note = widgets::wrapping("", &["muted", "t11"]);
        export_panel.append(&export_note);
        let export_button = button(tr("Export…"), Kind::Primary);
        export_button.set_widget_name("btn-export");
        export_panel.append(&export_button);
        let export_result = widgets::wrapping("", &["t11"]);
        export_result.set_widget_name("export-result");
        export_result.set_visible(false);
        export_panel.append(&export_result);

        // ---- the columns: side by side when wide, stacked when narrow
        let columns = hbox(16);
        columns.set_margin_top(8);
        columns.set_margin_bottom(4);
        columns.set_margin_start(8);
        columns.set_margin_end(4);
        left.set_hexpand(true);
        columns.append(&left);
        columns.append(&export_panel);
        let left_clamp = Clamp::new(1240, &columns);
        left_clamp.set_hexpand(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_child(Some(&left_clamp));

        let me = Rc::new(Forget {
            root,
            ctx,
            columns,
            left_clamp,
            header_row,
            export_panel,
            layout: Cell::new(Layout::Wide),
            width: Cell::new(0),
            tabs,
            scope: Cell::new(Scope::Item),
            target_box,
            entry,
            picked: RefCell::new(None),
            see,
            hint,
            result,
            unavailable,
            phase: RefCell::new(Phase::Idle),
            cascade_rows: RefCell::new(Vec::new()),
            generation: Cell::new(0),
            pulse: Cell::new(0),
            ready: Cell::new(false),
            export_options: RefCell::new(ExportOptions::default()),
            export_tainted,
            export_sensitive,
            export_note,
            export_warning,
            export_button,
            export_result,
            export_generation: Cell::new(0),
            export_busy: Cell::new(false),
            format_json: fmt_buttons[1].clone(),
            export_wanted: Cell::new(None),
            choosing: Cell::new(false),
        });
        let w = Rc::downgrade(&me);
        me.root
            .append(&super::approve::watch_width(&scroller, move |width| {
                if let Some(me) = w.upgrade() {
                    me.width.set(width);
                    me.place();
                }
            }));
        me.wire(&fmt_buttons);
        me.render();
        me.sync_export();
        me.set_layout(Layout::of(me.ctx.window.default_width()));
        me
    }

    fn wire(self: &Rc<Self>, fmt_buttons: &[gtk::ToggleButton]) {
        for (t, s) in self.tabs.iter().zip(Scope::ALL) {
            let w = Rc::downgrade(self);
            t.connect_toggled(move |t| {
                if t.is_active() {
                    if let Some(me) = w.upgrade() {
                        me.pick_scope(s);
                    }
                }
            });
        }
        let w = Rc::downgrade(self);
        self.see.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.ask_preview();
            }
        });
        let w = Rc::downgrade(self);
        self.entry.connect_activate(move |_| {
            if let Some(me) = w.upgrade() {
                me.ask_preview();
            }
        });
        let w = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(me) = w.upgrade() {
                me.target_edited();
            }
        });
        for (b, f) in fmt_buttons
            .iter()
            .zip([ExportFormat::Vault, ExportFormat::Json])
        {
            let w = Rc::downgrade(self);
            b.connect_toggled(move |b| {
                if b.is_active() {
                    if let Some(me) = w.upgrade() {
                        me.export_options.borrow_mut().format = f;
                        me.sync_export();
                    }
                }
            });
        }
        for sw in [&self.export_tainted, &self.export_sensitive] {
            let w = Rc::downgrade(self);
            sw.connect_active_notify(move |_| {
                if let Some(me) = w.upgrade() {
                    {
                        let mut o = me.export_options.borrow_mut();
                        o.include_tainted = me.export_tainted.is_active();
                        o.include_sensitive = me.export_sensitive.is_active();
                    }
                    me.sync_export();
                }
            });
        }
        let w = Rc::downgrade(self);
        self.export_button.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.begin_export();
            }
        });
    }

    pub fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        self.left_clamp.set_max(4000);
        self.place();
    }

    /// Fits the columns to the page's width: the export panel on the right (the design's 360 px) while the forget
    /// column keeps [`LEFT_MIN`] beside it, otherwise under it at the whole width (always under it at 480 px); the
    /// scopes on the right of the title while the column keeps [`HEADER_ROW`], otherwise under it.
    fn place(&self) {
        let wide = self.layout.get() == Layout::Wide;
        let room = self.width.get() - INSETS;
        let beside = wide && room >= LEFT_MIN + GAP + EXPORT_WIDE;
        let left = if beside {
            room - GAP - EXPORT_WIDE
        } else {
            room
        };
        self.columns.set_orientation(if beside {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        self.export_panel
            .set_size_request(if beside { EXPORT_WIDE } else { -1 }, -1);
        self.export_panel.set_hexpand(!beside);
        let row = wide && left >= HEADER_ROW;
        self.header_row.set_orientation(if row {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        self.header_row.set_spacing(if row { 10 } else { 8 });
    }

    /// The engine state changed: the buttons that need the engine follow it.
    pub fn set_state(self: &Rc<Self>, state: &EngineState) {
        self.ready.set(state.is_ready());
        self.sync_buttons();
        self.sync_export();
        self.export_if_wanted();
    }

    /// The page opens: fade in (and a target handed over by another screen keeps its place).
    pub fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
        if self.scope.get().available() {
            self.entry.grab_focus();
        }
    }

    /// Another screen hands a target over ("Esquecer…" in the explorer): the field shows its name (the target stays
    /// behind it) and the preview is asked.
    pub fn open_target(self: &Rc<Self>, target: &str, name: &str) {
        self.tabs[0].set_active(true);
        *self.picked.borrow_mut() = Some((target.to_owned(), name.to_owned()));
        self.entry
            .set_text(if name.is_empty() { target } else { name });
        self.ask_preview();
    }

    /// The target of the field: the handed-over one while the field still shows its name, else what was typed.
    fn field_target(&self) -> Result<String, forget::TargetProblem> {
        let text = self.entry.text();
        let picked = self.picked.borrow();
        forget::field_target(
            text.as_str(),
            picked.as_ref().map(|(t, n)| (t.as_str(), n.as_str())),
        )
    }

    /// How a target is shown: by the name it was handed over with, else as typed (a note's path).
    fn shown(&self, target: &str) -> (String, bool) {
        let picked = self.picked.borrow();
        forget::shown_target(
            target,
            picked.as_ref().map(|(t, n)| (t.as_str(), n.as_str())),
        )
    }

    fn pick_scope(self: &Rc<Self>, s: Scope) {
        self.scope.set(s);
        let item = s.available();
        self.target_box.set_visible(item);
        self.result.set_visible(item);
        widgets::clear(&self.unavailable);
        self.unavailable.set_visible(!item);
        if let Some(text) = s.unavailable_text() {
            let b = banner(Tone::Info, "info", tr("Not available yet"), text);
            b.set_widget_name("scope-unavailable");
            self.unavailable.append(&b);
            self.ctx.anims.fade_in(&b);
        }
    }

    // ---- the flow

    fn target_edited(self: &Rc<Self>) {
        // typing something else lets go of the handed-over target
        let keep = self
            .picked
            .borrow()
            .as_ref()
            .is_some_and(|(_, n)| n.as_str() == self.entry.text().as_str());
        if !keep {
            *self.picked.borrow_mut() = None;
        }
        // a new text makes the old preview stale: nothing may be confirmed for a target that is not the one shown
        let stale = !matches!(*self.phase.borrow(), Phase::Idle);
        if stale && !matches!(*self.phase.borrow(), Phase::Confirming(_)) {
            self.set_phase(Phase::Idle);
        }
        self.sync_buttons();
    }

    fn ask_preview(self: &Rc<Self>) {
        if !self.ready.get() || matches!(*self.phase.borrow(), Phase::Confirming(_)) {
            return;
        }
        let target = match self.field_target() {
            Ok(t) => t,
            Err(p) => {
                self.hint.set_text(p.text());
                self.hint.set_visible(true);
                return;
            }
        };
        self.hint.set_text("");
        self.hint.set_visible(false);
        let g = self.generation.get() + 1;
        self.generation.set(g);
        self.set_phase(Phase::Previewing {
            target: target.clone(),
        });
        self.ctx.worker.send(Req::ForgetPreview {
            generation: g,
            target,
        });
    }

    /// The worker's preview answer.
    pub fn on_preview(
        self: &Rc<Self>,
        generation: u64,
        target: &str,
        result: Result<PreviewAnswer, ApiError>,
    ) {
        if generation != self.generation.get() {
            return;
        }
        self.set_phase(forget::after_preview(target, result));
    }

    /// "Esquecer de verdade": only reachable from a preview that has something in it, only by the click.
    fn confirm(self: &Rc<Self>) {
        let current = self.phase.borrow().clone();
        let Phase::Preview(previewed) = current.clone() else {
            return;
        };
        if !can_confirm(&current) {
            return;
        }
        let g = self.generation.get() + 1;
        self.generation.set(g);
        self.set_phase(Phase::Confirming(previewed.clone()));
        self.ctx.worker.send(Req::ForgetConfirm {
            generation: g,
            previewed,
        });
    }

    /// The worker's answer to the confirmed call.
    pub fn on_forgotten(self: &Rc<Self>, generation: u64, result: Result<ForgetDone, ApiError>) {
        if generation != self.generation.get() {
            return;
        }
        let previewed = match &*self.phase.borrow() {
            Phase::Confirming(p) => p.clone(),
            _ => return,
        };
        let phase = forget::after_confirm(previewed, result);
        let gone = matches!(phase, Phase::Forgotten { .. });
        self.set_phase(phase);
        if gone {
            // an export made before this forget no longer matches the data: its result goes away
            self.export_result.set_visible(false);
            self.ctx.toast(
                tr("Forgotten · erased from the disk, with what derived from it."),
                Tone::Ok,
            );
            self.ctx.refresh();
        }
    }

    fn cancel(self: &Rc<Self>) {
        self.generation.set(self.generation.get() + 1);
        self.set_phase(Phase::Idle);
    }

    fn set_phase(self: &Rc<Self>, p: Phase) {
        let was_confirming = matches!(*self.phase.borrow(), Phase::Confirming(_));
        let now_forgotten = matches!(p, Phase::Forgotten { .. });
        *self.phase.borrow_mut() = p;
        if was_confirming && now_forgotten {
            self.render_forgotten();
        } else {
            self.render();
        }
        self.sync_buttons();
    }

    fn sync_buttons(&self) {
        let busy = matches!(
            *self.phase.borrow(),
            Phase::Previewing { .. } | Phase::Confirming(_)
        );
        let has_text = !self.entry.text().trim().is_empty();
        self.see
            .set_sensitive(self.ready.get() && has_text && !busy);
        self.entry
            .set_sensitive(!matches!(*self.phase.borrow(), Phase::Confirming(_)));
    }

    // ---- drawing

    fn render(self: &Rc<Self>) {
        self.stop_pulse();
        widgets::clear(&self.result);
        self.cascade_rows.borrow_mut().clear();
        let phase = self.phase.borrow().clone();
        match phase {
            Phase::Idle => {
                self.result.append(&widgets::wrapping(
                    tr("Pick what to forget: the engine shows everything that goes before it deletes anything."),
                    &["muted", "t12"],
                ));
            }
            Phase::Previewing { target } => {
                self.result.append(&self.target_card(&target, None));
                let (sk, blocks) = widgets::skeleton(3);
                sk.set_widget_name("preview-loading");
                self.result.append(&sk);
                let alive = Rc::new(Cell::new(true));
                self.ctx.anims.shimmer(blocks, alive.clone());
                let a2 = alive.clone();
                sk.connect_unmap(move |_| a2.set(false));
            }
            Phase::Preview(p) => self.render_cascade(&p, false),
            Phase::Confirming(p) => self.render_cascade(&p, true),
            Phase::Forgotten { previewed, done } => self.render_done(&previewed, &done),
            Phase::Failed { target, message } => {
                let b = banner(
                    Tone::Error,
                    "alert",
                    &trf("Could not forget {target}", &[("target", target)]),
                    &message,
                );
                b.set_widget_name("forget-failed");
                self.result.append(&b);
            }
        }
    }

    fn target_card(&self, target: &str, total: Option<usize>) -> gtk::Box {
        let kind = TargetKind::of(target);
        let c = card();
        c.set_widget_name("target-card");
        let row = hbox(10);
        row.append(&icon(kind.icon(), 18, &["accent-fg"]));
        let col = vbox(2);
        col.set_hexpand(true);
        let (shown, typed) = self.shown(target);
        col.append(&widgets::ellipsized(
            &shown,
            if typed {
                &["mono", "medium"][..]
            } else {
                &["medium"][..]
            },
        ));
        let sub = match total {
            Some(n) => trf(
                "{kind} · {n} items go with it",
                &[("kind", kind.label().to_owned()), ("n", n.to_string())],
            ),
            None => kind.label().to_owned(),
        };
        col.append(&widgets::wrapping(&sub, &["muted", "t11"]));
        row.append(&col);
        c.append(&row);
        c
    }

    /// The cascade (preview and confirming): the target, the rows, the warning and the buttons.
    fn render_cascade(self: &Rc<Self>, p: &Previewed, confirming: bool) {
        let cascade: &Cascade = &p.cascade;
        self.result
            .append(&self.target_card(p.target(), Some(cascade.total())));
        if cascade.is_empty() {
            self.result.append(&widgets::wrapping(
                tr("There is nothing to forget for this target."),
                &["muted", "t12"],
            ));
            let cancel = button(tr("Close"), Kind::Flat);
            cancel.set_widget_name("btn-cancel");
            cancel.set_halign(gtk::Align::Start);
            let w = Rc::downgrade(self);
            cancel.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.cancel();
                }
            });
            self.result.append(&cancel);
            return;
        }
        let head = hbox(8);
        head.append(&caps(tr("What will be erased")));
        head.append(&widgets::spacer());
        head.append(&label(tr("in one transaction"), &["muted", "t11"]));
        self.result.append(&head);

        let list = vbox(0);
        list.add_css_class("card");
        list.add_css_class("flush");
        list.set_widget_name("cascade");
        let mut rows = Vec::new();
        for (i, r) in cascade.rows.iter().enumerate() {
            let row = hbox(10);
            row.add_css_class("cascade-row");
            if i > 0 {
                row.add_css_class("sep");
            }
            row.set_widget_name(&format!("cascade-{i}"));
            row.append(&icon(r.kind.icon(), 14, &["text2"]));
            row.append(&label(r.kind.label(), &["t12", "medium"]));
            let hint = widgets::ellipsized(r.kind.hint(), &["muted", "t11"]);
            hint.set_xalign(1.0);
            hint.set_hexpand(true);
            row.append(&hint);
            let n = label(&r.count.to_string(), &["count-pill", "tnum"]);
            n.set_valign(gtk::Align::Center);
            row.append(&n);
            list.append(&row);
            rows.push(row.upcast::<gtk::Widget>());
        }
        if cascade.unknown > 0 {
            let row = hbox(10);
            row.add_css_class("cascade-row");
            row.add_css_class("sep");
            row.append(&label(tr("Other items"), &["t12", "medium"]));
            row.append(&widgets::spacer());
            row.append(&label(
                &cascade.unknown.to_string(),
                &["count-pill", "tnum"],
            ));
            list.append(&row);
            rows.push(row.upcast::<gtk::Widget>());
        }
        self.result.append(&list);
        // the design also lists what derived only from it, the tombstone and "erase what derived too": the
        // service's preview does not count them yet
        let more = vbox(6);
        more.add_css_class("card");
        more.set_widget_name("cascade-unavailable");
        for (t, why) in [
            (
                tr("Derived only from it"),
                tr("The preview does not count the hypotheses, summaries and lessons that exist only because of it."),
            ),
            (
                tr("Tombstone without content"),
                tr("The service keeps a tombstone so as not to learn it again; the preview does not list it yet."),
            ),
        ] {
            let r = hbox(8);
            r.append(&label(t, &["t12", "medium"]));
            r.append(&widgets::spacer());
            r.append(&super::kit::soon_chip(why));
            more.append(&r);
        }
        let (derived_row, derived) = switch_row(tr("Also erase what derived from it"));
        derived.set_sensitive(false);
        derived_row.set_tooltip_text(Some(tr(
            "The service decides this by itself today; the choice is not available yet.",
        )));
        more.append(&derived_row);
        more.append(&widgets::wrapping(
            tr("Not available yet: the service decides by itself what derived goes with it."),
            &["muted", "t11"],
        ));
        self.result.append(&more);
        *self.cascade_rows.borrow_mut() = rows;
        self.ctx.anims.enter_rows(&self.cascade_rows.borrow());

        if confirming {
            let bar = gtk::ProgressBar::new();
            bar.set_widget_name("forget-progress");
            self.result.append(&label(
                tr("erasing in one transaction…"),
                &["error-fg", "t12"],
            ));
            self.result.append(&bar);
            self.start_pulse(&bar);
        }
        self.result.append(&out_of_reach());

        let actions = hbox(8);
        let go = button(
            if confirming {
                tr("Forgetting…")
            } else {
                tr("Forget for real")
            },
            Kind::Danger,
        );
        go.set_widget_name("btn-forget");
        go.set_sensitive(!confirming);
        let w = Rc::downgrade(self);
        go.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.confirm();
            }
        });
        let cancel = button(tr("Cancel"), Kind::Flat);
        cancel.set_widget_name("btn-cancel");
        cancel.set_sensitive(!confirming);
        let w = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.cancel();
            }
        });
        actions.append(&go);
        actions.append(&cancel);
        self.result.append(&actions);
        self.result.append(&widgets::wrapping(
            tr("Asks for your approval: an agent never forgets by itself."),
            &["muted", "t11"],
        ));
    }

    fn start_pulse(self: &Rc<Self>, bar: &gtk::ProgressBar) {
        let id = self.pulse.get() + 1;
        self.pulse.set(id);
        let bar = bar.clone();
        let w = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(90), move || {
            match w.upgrade() {
                Some(me) if me.pulse.get() == id => {
                    bar.pulse();
                    glib::ControlFlow::Continue
                }
                _ => glib::ControlFlow::Break,
            }
        });
    }

    fn stop_pulse(&self) {
        self.pulse.set(self.pulse.get() + 1);
    }

    /// The deletion is done: the rows of the cascade go away one after the other, then the summary fades in.
    fn render_forgotten(self: &Rc<Self>) {
        self.stop_pulse();
        let rows: Vec<gtk::Widget> = self.cascade_rows.borrow().clone();
        // the answer card replaces the buttons and the progress; the rows already on the screen stay until they fade
        let Phase::Forgotten { previewed, done } = self.phase.borrow().clone() else {
            return;
        };
        let mut list = None;
        let mut c = self.result.first_child();
        while let Some(w) = c {
            if w.widget_name() == "cascade" {
                list = Some(w);
                break;
            }
            c = w.next_sibling();
        }
        // remove everything but the cascade (it fades below); the target card comes back in the past tense, without
        // the "N items go with it" of the preview
        let mut c = self.result.first_child();
        while let Some(w) = c {
            c = w.next_sibling();
            if w.widget_name() != "cascade" {
                self.result.remove(&w);
            }
        }
        self.result
            .prepend(&self.target_card(previewed.target(), None));
        for (i, r) in rows.iter().enumerate() {
            let r = r.clone();
            let anims = self.ctx.anims.clone();
            let delay = crate::motion::cascade_delay_ms(i) as u64 + 40;
            glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
                anims.reveal(&r, false)
            });
        }
        if let Some(list) = list {
            let anims = self.ctx.anims.clone();
            let delay = (crate::motion::cascade_delay_ms(rows.len()) as u64) + 420;
            glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
                anims.reveal(&list, false)
            });
        }
        let _ = &previewed;
        let summary = self.done_card(&done);
        self.result.append(&summary);
        self.ctx.anims.fade_in(&summary);
    }

    fn done_card(self: &Rc<Self>, done: &ForgetDone) -> gtk::Box {
        let c = vbox(10);
        c.set_widget_name("forgotten");
        let head = hbox(8);
        head.append(&icon("check", 16, &["ok-fg"]));
        head.append(&label(tr("Forgotten"), &["t13", "semibold"]));
        c.append(&head);
        c.append(&widgets::wrapping(&done.removed_text(), &["t12", "text2"]));
        for n in done.notes() {
            c.append(&widgets::wrapping(&n, &["muted", "t11"]));
        }
        c.append(&out_of_reach());
        let again = button(tr("Forget another"), Kind::Secondary);
        again.set_widget_name("btn-another");
        again.set_halign(gtk::Align::Start);
        let w = Rc::downgrade(self);
        again.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.entry.set_text("");
                me.entry.grab_focus();
            }
        });
        c.append(&again);
        c
    }

    fn render_done(self: &Rc<Self>, previewed: &Previewed, done: &ForgetDone) {
        self.result
            .append(&self.target_card(previewed.target(), None));
        self.result.append(&self.done_card(done));
    }

    // ---- export

    fn sync_export(&self) {
        let o = self.export_options.borrow();
        self.export_warning.set_visible(o.warning().is_some());
        self.export_warning.set_text(o.warning().unwrap_or(""));
        self.export_note.set_text(match o.format {
            ExportFormat::Vault => tr("Writes the notes in Kalango/ of the default vault. Your own notes are not touched."),
            ExportFormat::Json => tr("Pick the file next. The engine also refreshes Kalango/ in the default vault."),
        });
        let tail = if o.include_tainted || o.include_sensitive {
            tr("Items you switched on go in; the others stay out.")
        } else {
            tr("By default, items with external content and sensitive items stay out.")
        };
        self.export_note
            .set_text(&format!("{} {tail}", self.export_note.text()));
        let busy = self.export_busy.get();
        self.export_button.set_sensitive(self.ready.get() && !busy);
        // "…" only when a dialog follows (JSON asks for the file; the vault is written in place)
        self.export_button.set_label(if busy {
            tr("Exporting…")
        } else if o.format == ExportFormat::Json {
            tr("Export…")
        } else {
            tr("Export")
        });
    }

    /// "JSON", then "Export…": the two clicks of the export panel, for the app's action `export-json`.
    pub fn export_json(self: &Rc<Self>) {
        self.format_json.set_active(true);
        if self.choosing.get() {
            return;
        }
        if self.export_busy.get() || !self.ready.get() {
            let first = self.export_wanted.get().is_none();
            self.export_wanted.set(Some(std::time::Instant::now()));
            if first {
                self.ask_for_the_engine_meanwhile();
            }
            return;
        }
        self.begin_export();
    }

    /// While an export waits, the engine is asked every 2 s whatever the window's focus (the regular poll runs only
    /// while the window is active, and `export-json` may come over the bus with the window behind others); after
    /// [`EXPORT_WAIT`] the export is given up and said.
    fn ask_for_the_engine_meanwhile(self: &Rc<Self>) {
        if !self.ready.get() {
            self.ctx.refresh();
        }
        let me = Rc::downgrade(self);
        glib::timeout_add_seconds_local(2, move || {
            let Some(me) = me.upgrade() else {
                return glib::ControlFlow::Break;
            };
            match me.export_wanted.get() {
                None => glib::ControlFlow::Break,
                Some(asked) if asked.elapsed() > EXPORT_WAIT => {
                    me.export_wanted.set(None);
                    me.ctx.toast(
                        tr("The export asked for earlier did not start: the engine took too long. Ask for it again."),
                        Tone::Info,
                    );
                    glib::ControlFlow::Break
                }
                Some(_) => {
                    if !me.ready.get() {
                        me.ctx.refresh();
                    }
                    glib::ControlFlow::Continue
                }
            }
        });
    }

    /// The export asked for while it could not start, once it can: only within [`EXPORT_WAIT`], else said.
    fn export_if_wanted(self: &Rc<Self>) {
        let Some(asked) = self.export_wanted.get() else {
            return;
        };
        if !self.ready.get() || self.export_busy.get() || self.choosing.get() {
            return;
        }
        self.export_wanted.set(None);
        if asked.elapsed() > EXPORT_WAIT {
            self.ctx.toast(
                tr("The export asked for earlier did not start: the engine took too long. Ask for it again."),
                Tone::Info,
            );
            return;
        }
        // the request was for JSON: a format picked meanwhile does not change it
        self.format_json.set_active(true);
        self.begin_export();
    }

    fn begin_export(self: &Rc<Self>) {
        if self.export_busy.get() || !self.ready.get() || self.choosing.get() {
            return;
        }
        if self.export_options.borrow().format == ExportFormat::Json {
            // On KalangoOS this is the system's own chooser, not GTK's: the session sets GDK_DEBUG=portals and its portal
            // config sends FileChooser to kalango-shell (docs/TELAS.md §5.4)
            let dialog = gtk::FileDialog::new();
            dialog.set_title(tr("Save the JSON export"));
            dialog.set_initial_name(Some("kalango-mind.json"));
            let w = Rc::downgrade(self);
            self.choosing.set(true);
            dialog.save(
                Some(&self.ctx.window),
                gtk::gio::Cancellable::NONE,
                move |r| {
                    let Some(me) = w.upgrade() else { return };
                    me.choosing.set(false);
                    let Ok(file) = r else { return };
                    let Some(path) = file.path() else { return };
                    me.export_options.borrow_mut().json_file = Some(path);
                    me.send_export();
                },
            );
        } else {
            self.send_export();
        }
    }

    fn send_export(self: &Rc<Self>) {
        let options = self.export_options.borrow().clone();
        if !options.ready() {
            return;
        }
        let g = self.export_generation.get() + 1;
        self.export_generation.set(g);
        self.export_busy.set(true);
        self.export_result.set_visible(false);
        self.sync_export();
        self.ctx.worker.send(Req::Export {
            generation: g,
            options,
        });
    }

    /// The worker's export answer.
    pub fn on_exported(
        self: &Rc<Self>,
        generation: u64,
        result: Result<forget::ExportDone, ApiError>,
    ) {
        if generation != self.export_generation.get() {
            return;
        }
        self.export_busy.set(false);
        for c in ["ok-fg", "error-fg"] {
            self.export_result.remove_css_class(c);
        }
        match result {
            Ok(done) => {
                self.export_result.set_text(&done.text());
                self.export_result.add_css_class("ok-fg");
                self.ctx.toast(tr("Export finished."), Tone::Ok);
            }
            Err(e) => {
                self.export_result.set_text(&forget::error_text(&e));
                self.export_result.add_css_class("error-fg");
            }
        }
        self.export_result.set_visible(true);
        self.ctx.anims.fade_in(&self.export_result);
        self.sync_export();
        self.export_if_wanted();
    }
}
