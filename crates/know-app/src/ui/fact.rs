//! One fact on a page: "Linha do tempo de um fato" and "Por que você acredita nisso?" (docs/TELAS.md §3.1 items 5
//! and 3). Both read the assertion the person came from (`Ctx::fact`) with `show`, and draw what it carries:
//!
//! - **Timeline**: world time and record time on one axis (bars and the "today" line), what was true and what the
//!   engine believed at a date, and the versions (`versoes`). Who changed each version waits for T2.
//! - **Why**: the belief, its evidence as steps (the source first), what weighed on the confidence (the service's
//!   own account), and the decisions. The highlighted path in the graph comes with the graph; "what would change
//!   the account" waits for W2.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::approve::{Act, Approve};
use super::extra::{self, Page};
use super::forget::banner;
use super::graph::{Answer, GraphEvent, GraphView, Mode};
use super::kit;
use super::parts;
use super::widgets::{self, button, chip, detach, hbox, icon, label, vbox, Kind as Btn};
use super::{Ctx, Layout, Section};
use crate::api::ApiError;
use crate::explore::{self, AccountSource, AssertionView};
use crate::fact_view::{self as view, Bar, Lanes};
use crate::i18n::{tr, trf};
use crate::vm::{Chip, EngineState, Tone};

pub const CSS: &str = r#"
.tl-axis { color: @k_border; }
.tl-tick { font-size: 10px; color: @k_dim; }
.tl-bar { border-radius: 4px; padding: 0 8px; min-height: 26px; background: @k_surface2; }
.tl-bar label { font-size: 11px; }
.tl-bar.ok { background: alpha(@k_teal, 0.85); }
.tl-bar.ok label { color: @k_bg; }
.tl-bar.info, .tl-bar.accent { background: alpha(@k_accent, 0.85); }
.tl-bar.info label, .tl-bar.accent label { color: @k_bg; }
.tl-bar.warn { background: @k_surface; border: 1px dashed @k_gold; }
.tl-bar.warn label { color: @k_gold; }
.tl-bar.ended { background: @k_surface; border: 1px dashed @k_border; }
.tl-bar.ended label { color: @k_muted; }
.tl-bar.error { background: @k_surface; border: 1px dashed @k_coral; }
.tl-bar.error label { color: @k_coral; }
.tl-today { background: @k_gold; min-width: 2px; }
.tl-lane { background: @k_surface; padding: 0 4px; border-radius: 3px; }
.tl-bar.unknown { background: @k_surface; border: 1px dashed @k_border; }
.tl-bar.unknown label { color: @k_dim; font-style: italic; }
.tl-today-chip { background: @k_gold; color: @k_bg; border-radius: 4px; padding: 0 6px; font-size: 10px; font-weight: 600; }
.tl-row { padding: 8px 12px; border-bottom: 1px solid @k_border; }
.tl-cell { padding: 8px 8px; border-bottom: 1px solid @k_border; }
.tl-row.current, .tl-cell.current { background: @k_raised; }
.xcard.why-head { padding: 12px; }
.why-title { font-size: 18px; font-weight: 600; }
.why-title.narrow { font-size: 15px; }
.why-q { background: @k_surface2; border-radius: 6px; min-width: 32px; min-height: 32px; }
.why-pager-step { min-width: 30px; min-height: 30px; padding: 0; border-radius: 999px; background: @k_control; background-image: none; border: none; box-shadow: none; color: @k_text2; }
.card.why-step-card { padding: 10px; transition: border-color 220ms ease-out; }
.card.why-step-card.why-step-picked { border: 2px solid @k_accent; transition: border-color 90ms ease-in; }
.card.why-step-card.why-step-current { border-color: @k_accent; }
.why-step { background: @k_accent; color: @k_accent_fg; border-radius: 99px; min-width: 20px; min-height: 20px; font-size: 10px; font-weight: 600; }
.why-step-title { font-size: 12px; font-weight: 600; }
.why-step-sub, .why-step-from { font-size: 11px; color: @k_muted; }
.why-arrow { min-width: 16px; min-height: 22px; color: @k_muted; }
.ev-quote { background: @k_sunken; border: none; border-left: 2px solid @k_border; border-radius: 4px; padding: 8px 10px; }
.why-step-card .ev-quote { padding: 6px 8px; }
.why-step-card .ev-quote label { font-size: 11px; color: @k_text2; }
.card.ev-tainted { border-color: alpha(@k_coral, 0.7); }
.card.ev-tainted .ev-quote { border-color: @k_coral; }
"#;

/// Which of the two pages this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Timeline,
    Why,
}

impl Which {
    pub fn key(self) -> &'static str {
        match self {
            Which::Timeline => "timeline",
            Which::Why => "why",
        }
    }
}

enum Loaded {
    Nothing,
    Loading,
    Fact(Box<AssertionView>),
    Failed(String),
}

pub struct FactPage {
    me: std::rc::Weak<FactPage>,
    which: Which,
    root: gtk::Box,
    body: gtk::Box,
    scroll: gtk::ScrolledWindow,
    /// Wide "Why": the path's column, which scrolls on its own beside the inspector (the design's: what weighed stays
    /// in view while the steps scroll); a step picked on the graph scrolls it, not the page.
    main_scroll: RefCell<Option<(gtk::ScrolledWindow, gtk::Box)>>,
    /// Wide "Why": the step cards, for a step picked on the graph (brought into view and marked): each step's card
    /// in the row and in the column (only the one that fits shows).
    step_cards: RefCell<Vec<[gtk::Box; 2]>>,
    /// The step picked on the graph whose card is lit (a newer pick outlives an older one's timer).
    lit: Cell<u64>,
    /// The spring that brings a picked step's card into view, while it runs.
    spring: RefCell<Option<gtk::TickCallbackId>>,
    /// Under the scrolled body, always in view: the narrow "Why" page's "Passo k de N" (the design's foot).
    footer: gtk::Box,
    ctx: Rc<Ctx>,
    layout: Cell<Layout>,
    loaded: RefCell<Loaded>,
    shown: RefCell<Option<String>>,
    only_today: Cell<bool>,
    /// The date picked on the axis (seconds), or today.
    cursor: Cell<Option<i64>>,
    /// Narrow "Why": the step shown (one at a time, "Passo 2 de 3").
    step: Cell<usize>,
    /// Step titles that show a node's id, waiting for its name (asked with `show`).
    names: RefCell<Vec<(String, gtk::Label)>>,
    name_generation: Cell<u64>,
    state: RefCell<EngineState>,
    generation: Cell<u64>,
    approve: Rc<Approve>,
    wrong: Rc<Act>,
    /// "Why": the belief's graph (the same widget as the Explorer's), the fact it shows and the page's steps.
    graph: Option<Rc<GraphView>>,
    graph_for: RefCell<Option<String>>,
    graph_gen: Cell<u64>,
    steps: RefCell<Vec<crate::graph_model::StepTarget>>,
}

/// The "Why" graph's height: the design's ("Grafo · caminho do porquê", 600 px wide and 489 narrow).
const WHY_GRAPH_HEIGHT: (i32, i32) = (600, 489);

impl FactPage {
    pub fn build(ctx: Rc<Ctx>, which: Which) -> Rc<dyn Page> {
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name(which.key());
        let body = vbox(12);
        body.set_margin_bottom(10);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_hexpand(true);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&body));
        root.append(&scroll);
        let footer = vbox(0);
        footer.set_widget_name("page-footer");
        footer.set_visible(false);
        root.append(&footer);
        let approve = Approve::new(ctx.clone(), "why-approve", tr("Approve"));
        let wrong = Act::new(
            ctx.clone(),
            "why-wrong",
            tr("It is wrong"),
            tr("Reject for good?"),
            Btn::Secondary,
            crate::queue::reject,
        );
        wrong.button.set_widget_name("btn-wrong");
        let page = Rc::new_cyclic(|me| FactPage {
            me: me.clone(),
            which,
            root,
            body,
            scroll,
            main_scroll: RefCell::new(None),
            step_cards: RefCell::new(Vec::new()),
            lit: Cell::new(0),
            spring: RefCell::new(None),
            footer,
            ctx,
            layout: Cell::new(Layout::Wide),
            loaded: RefCell::new(Loaded::Nothing),
            shown: RefCell::new(None),
            only_today: Cell::new(false),
            cursor: Cell::new(None),
            step: Cell::new(0),
            names: RefCell::new(Vec::new()),
            name_generation: Cell::new(0),
            state: RefCell::new(EngineState::Starting),
            generation: Cell::new(0),
            approve,
            wrong,
            graph: (which == Which::Why).then(|| GraphView::new(Mode::Why)),
            graph_for: RefCell::new(None),
            graph_gen: Cell::new(0),
            steps: RefCell::new(Vec::new()),
        });
        if let Some(g) = &page.graph {
            let w = Rc::downgrade(&page);
            g.connect(move |e| {
                if let Some(p) = w.upgrade() {
                    p.on_graph_event(e);
                }
            });
            let w = Rc::downgrade(&page);
            page.ctx.on_answer(
                "why-graph",
                Rc::new(move |generation, payload| {
                    let Some(p) = w.upgrade() else { return };
                    if generation != p.graph_gen.get() {
                        return;
                    }
                    let (Some(g), Some(r)) = (&p.graph, extra::take::<Answer>(payload)) else {
                        return;
                    };
                    // a failed first answer is asked again the next time the page draws this fact (after "Ligar
                    // motor", a new window size…): the graph is no longer this fact's
                    let failed = |p: &FactPage| *p.graph_for.borrow_mut() = None;
                    let a = match r {
                        Ok(a) => a,
                        // the service could not be reached: the graph on screen (if any) stays
                        Err(e) if g.has_graph() => {
                            return p.ctx.toast(&explore::error_text(&e), Tone::Error);
                        }
                        Err(e) => {
                            failed(&p);
                            return g.set_failed(&explore::error_text(&e));
                        }
                    };
                    match (a.around, a.hood) {
                        (None, Ok(hood)) => {
                            let belief = p.graph_for.borrow().clone().unwrap_or_default();
                            g.set_why(hood, &belief, &p.steps.borrow());
                        }
                        (Some(id), Ok(hood)) => {
                            if let Some(said) = g.merge(hood, &id) {
                                p.ctx.toast(&said, Tone::Info);
                            }
                        }
                        // a refused expansion keeps the graph on screen: the refusal is a toast
                        (Some(id), Err(e)) => {
                            g.expansion_failed(&id);
                            p.ctx.toast(&explore::error_text(&e), Tone::Error);
                        }
                        (None, Err(e)) if super::graph::nothing_found(&e) => g.clear(
                            tr("Nothing around it"),
                            tr("The belief's ends have no other links yet."),
                        ),
                        (None, Err(e)) => {
                            failed(&p);
                            g.set_failed(&explore::error_text(&e));
                        }
                    }
                }),
            );
        }
        let w = Rc::downgrade(&page);
        page.ctx.on_answer(
            "why-names",
            Rc::new(move |generation, payload| {
                let Some(p) = w.upgrade() else { return };
                if generation != p.name_generation.get() {
                    return;
                }
                if let Some(Ok(found)) = extra::take::<Vec<(String, String)>>(payload) {
                    for (target, name) in found {
                        for (t, l) in p.names.borrow().iter() {
                            if *t == target {
                                l.set_text(&trf("derives from {node}", &[("node", name.clone())]));
                                l.set_tooltip_text(Some(&name));
                            }
                        }
                    }
                }
            }),
        );
        let w = Rc::downgrade(&page);
        page.approve.on_confirmed(move |_, _| {
            if let Some(p) = w.upgrade() {
                p.load(true);
                p.ctx.refresh();
            }
        });
        let w = Rc::downgrade(&page);
        page.wrong.on_done(move |_, r| {
            if let Some(p) = w.upgrade() {
                match r {
                    Ok(()) => {
                        p.ctx
                            .toast(tr("Rejected: nothing was confirmed."), Tone::Ok);
                        p.load(true);
                        p.ctx.refresh();
                    }
                    Err(e) => p.ctx.toast(&explore::error_text(&e), Tone::Error),
                }
            }
        });
        page.render();
        page
    }

    /// Asks `show` for the fact in `Ctx::fact` (again when `force`).
    fn load(&self, force: bool) {
        let want = self.ctx.fact.borrow().clone();
        if !force
            && want == *self.shown.borrow()
            && matches!(&*self.loaded.borrow(), Loaded::Fact(_))
        {
            return;
        }
        if want != *self.shown.borrow() {
            self.cursor.set(None);
            self.step.set(0);
        }
        *self.shown.borrow_mut() = want.clone();
        if force {
            *self.graph_for.borrow_mut() = None;
        }
        let Some(id) = want else {
            *self.loaded.borrow_mut() = Loaded::Nothing;
            self.render();
            return;
        };
        if !self.state.borrow().is_ready() {
            return;
        }
        *self.loaded.borrow_mut() = Loaded::Loading;
        self.render();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        extra::submit(&self.ctx, self.which.key(), g, move |sock| {
            let v: serde_json::Value =
                crate::service::call_json(sock, &["show", "--", &id], crate::daemon::timeout())?;
            explore::parse_fact(&v).map_err(ApiError::Broken)
        });
    }

    fn render(&self) {
        widgets::clear(&self.body);
        *self.main_scroll.borrow_mut() = None;
        widgets::clear(&self.footer);
        self.footer.set_visible(false);
        self.set_margins();
        match &*self.loaded.borrow() {
            Loaded::Nothing => self.body.append(&self.nothing()),
            Loaded::Loading => {
                let (sk, _) = widgets::skeleton(4);
                self.body.append(&sk);
            }
            Loaded::Failed(m) => self.body.append(&banner(
                Tone::Error,
                "alert",
                tr("Could not open this fact"),
                m,
            )),
            Loaded::Fact(a) => match self.which {
                Which::Timeline => self.timeline(a),
                Which::Why => self.why(a),
            },
        }
    }

    /// The page inside the content as the design draws it: "Por quê" fills it (its cards meet the content's edges);
    /// the timeline keeps 4 px (2 when narrow) and 6 above its title block. 2 px stay on the right for the scrollbar.
    fn set_margins(&self) {
        let narrow = self.layout.get() == Layout::Narrow;
        let (side, top) = match self.which {
            Which::Why => (0, 0),
            Which::Timeline => (if narrow { 2 } else { 4 }, 6),
        };
        self.body.set_margin_start(side);
        self.body.set_margin_end(side + 2);
        self.body.set_margin_top(top);
        // the wide "Why" columns scroll on their own and keep the 10 px under their content
        self.body
            .set_margin_bottom(if self.which == Which::Why && !narrow {
                0
            } else {
                10
            });
    }

    fn nothing(&self) -> gtk::Box {
        let b = vbox(12);
        let (title, sub) = match self.which {
            Which::Timeline => (
                tr("Timeline of a fact"),
                tr("Changing a fact does not erase the old one: it ends and stays in the history."),
            ),
            Which::Why => (
                tr("Why do you believe this?"),
                tr("The path the engine followed to this belief, one step at a time."),
            ),
        };
        let (head, _, _) = kit::page_header(title, sub);
        b.append(&head);
        let e = kit::empty_block(
            &format!("{}-empty", self.which.key()),
            if self.which == Which::Timeline { "clock" } else { "graph" },
            tr("No fact chosen"),
            tr("Open a fact in the Explorer and choose “Open the timeline” or “Why do you believe this?”."),
        );
        b.append(&e);
        let go = button(tr("Open the Explorer"), Btn::Secondary);
        go.set_widget_name("btn-open-explorer");
        go.set_halign(gtk::Align::Start);
        let c = self.ctx.clone();
        go.connect_clicked(move |_| c.go(Section::Explorer));
        b.append(&go);
        b
    }

    // ---- timeline

    fn timeline(&self, a: &AssertionView) {
        let narrow = self.layout.get() == Layout::Narrow;
        // narrow: the controls go under the title (the design's 480 px screen)
        let head = if narrow { vbox(10) } else { hbox(12) };
        let (h, _, _) = kit::page_header(tr("Timeline of a fact"), &{
            let v = [
                ("text", a.text.clone()),
                ("n", a.versions.len().to_string()),
            ];
            if a.versions.len() == 1 {
                trf("{text} · {n} version. Changing a fact does not erase the old one: it ends and stays in the history.", &v)
            } else {
                trf("{text} · {n} versions. Changing a fact does not erase the old one: it ends and stays in the history.", &v)
            }
        });
        h.set_hexpand(true);
        // the design's page head: its title 4 px in from the cards
        h.add_css_class("page-header");
        head.append(&h);
        let me = self.me.clone();
        let (seg, toggles) = widgets::segmented(&[tr("All"), tr("Only valid today")], move |i| {
            if let Some(p) = me.upgrade() {
                p.only_today.set(i == 1);
                p.render();
            }
        });
        if self.only_today.get() {
            toggles[1].set_active(true);
        }
        seg.set_valign(gtk::Align::Start);
        let open = button(tr("Open detail"), Btn::Secondary);
        open.set_widget_name("btn-open-detail");
        open.set_valign(gtk::Align::Start);
        let c = self.ctx.clone();
        let id = a.id.clone();
        open.connect_clicked(move |_| c.open_detail(&id));
        let controls = hbox(12);
        controls.append(&seg);
        controls.append(&open);
        controls.set_halign(gtk::Align::Start);
        head.append(&controls);
        self.body.append(&head);

        let now = gtk::glib::DateTime::now_utc()
            .map(|d| d.to_unix())
            .unwrap_or_default();
        let lanes = view::lanes(a, now);
        let picked = self.cursor.get();
        let at = picked.unwrap_or(now);
        let (lc, lb) = kit::section_card("timeline-lanes", tr("World time and record time"), None);
        let mark = match picked {
            Some(t) => trf("on {date}", &[("date", crate::dates::month_of(t))]),
            None => tr("today").to_owned(),
        };
        let me = self.me.clone();
        let pick: Rc<dyn Fn(i64)> = Rc::new(move |t| {
            if let Some(p) = me.upgrade() {
                p.cursor.set(Some(t));
                p.render();
            }
        });
        lb.append(&lanes_widget(
            &lanes,
            self.only_today.get(),
            lanes.at(at),
            &mark,
            Some(pick),
        ));
        lb.append(&widgets::wrapping(
            tr("Click the axis to ask about another date."),
            &["xnote"],
        ));
        self.body.append(&lc);

        // what was true / what was believed, at the picked date (today by default)
        let (world, believed) = view::at(a, at);
        let dated_world = a
            .validity
            .as_ref()
            .is_some_and(|v| v.world_from.is_some() || v.world_to.is_some());
        let world = world.unwrap_or_else(|| {
            if dated_world {
                tr("Not true at that date, by the current version.").to_owned()
            } else {
                tr("The service does not say when it was true in the world.").to_owned()
            }
        });
        let believed = believed
            .unwrap_or_else(|| tr("Nothing about it was recorded at that date.").to_owned());
        let (q_world, q_record, n_world, n_record) = match picked {
            None => (
                tr("What is true today?").to_owned(),
                tr("What does the system believe today?").to_owned(),
                tr("By the current version. World time.").to_owned(),
                tr("What is recorded now. Record time.").to_owned(),
            ),
            Some(t) => {
                let d = [("date", crate::dates::month_of(t))];
                (
                    trf("What was true on {date}?", &d),
                    trf("What did the system believe on {date}?", &d),
                    tr("By the current version. World time.").to_owned(),
                    tr("What was recorded then. Record time.").to_owned(),
                )
            }
        };
        let q = widgets::flow(300, 10);
        q.set_max_children_per_line(2);
        for (name, title, value, note) in [
            (
                "timeline-q-world",
                q_world.as_str(),
                world,
                n_world.as_str(),
            ),
            (
                "timeline-q-record",
                q_record.as_str(),
                believed,
                n_record.as_str(),
            ),
        ] {
            let (c, b) = kit::section_card(name, title, None);
            c.set_hexpand(true);
            let v = widgets::wrapping(&value, &["t13", "semibold"]);
            v.set_widget_name(&format!("{name}-value"));
            b.append(&v);
            b.append(&widgets::wrapping(note, &["xnote"]));
            widgets::flow_add(&q, &c, 300);
        }
        self.body.append(&q);

        // the versions
        let (vc, vb) = kit::section_card("timeline-versions", tr("Versions"), None);
        vb.set_spacing(0);
        // wide: a grid, so every cell sits under its header whatever the text's length
        let grid = gtk::Grid::new();
        grid.set_widget_name("versions-table");
        grid.set_hexpand(true);
        // the design's widths; the value takes the rest, never less than VALUE_FLOOR
        const COLUMNS: [i32; 6] = [64, -1, 170, 190, 120, 200];
        const VALUE_FLOOR: i32 = 120;
        let cell = |w: &gtk::Widget, col: i32, row: i32, classes: &[&str]| {
            let c = hbox(0);
            c.add_css_class("tl-cell");
            for k in classes {
                c.add_css_class(k);
            }
            let width = COLUMNS[col as usize];
            c.set_hexpand(width < 0);
            c.set_size_request(if width > 0 { width } else { VALUE_FLOOR }, -1);
            c.append(w);
            grid.attach(&c, col, row, 1, 1);
        };
        // the card of one version (the design's 480 px screen), also what a wide window shows when the card is too
        // narrow for the table
        let cards = vbox(0);
        cards.set_widget_name("versions-cards");
        for (col, t) in [
            tr("Version"),
            tr("Value"),
            tr("World time"),
            tr("Record time"),
            tr("State"),
            tr("Who changed it and why"),
        ]
        .into_iter()
        .enumerate()
        {
            cell(
                &widgets::ellipsized(t, &["sh-th"]).upcast(),
                col as i32,
                0,
                &[],
            );
        }
        let n = a.versions.len();
        let mut shown = 0;
        for (i, v) in a.versions.iter().enumerate() {
            if self.only_today.get() && !view::holds_today(v) {
                continue;
            }
            shown += 1;
            // the service dates the world only for the fact as a whole: the current version carries it
            let world = match (view::version_state(v), &a.validity) {
                (view::VersionState::Current, Some(w))
                    if w.world_from.is_some() || w.world_to.is_some() =>
                {
                    view::span(w.world_from.as_deref(), w.world_to.as_deref())
                }
                _ => "—".to_owned(),
            };
            {
                // one card per version: value and state, then the two times
                let c = vbox(6);
                c.add_css_class("tl-row");
                if view::version_state(v) == view::VersionState::Current {
                    c.add_css_class("current");
                }
                c.set_widget_name(&format!("version-{i}"));
                let top = hbox(8);
                top.append(&label(&format!("v{}", i + 1), &["t12", "tnum", "muted"]));
                let val = widgets::wrapping(&v.text, &["t12", "semibold"]);
                top.append(&val);
                let (t, tone) = if view::version_state(v) == view::VersionState::Current {
                    // the version that holds carries the fact's state ("Confirmado", "Fato com fonte"…)
                    (a.status.label().to_string(), a.status.tone())
                } else {
                    view::version_label(v)
                };
                top.append(&chip(&Chip::new(t, tone)));
                c.append(&top);
                c.append(&parts::kv(tr("World"), &world));
                c.append(&parts::kv(
                    tr("Record"),
                    &view::span(Some(&v.from), v.to.as_deref()),
                ));
                c.append(&widgets::wrapping(&view_reason(v), &["xnote"]));
                cards.append(&c);
            }
            if narrow {
                continue;
            }
            let row = shown;
            let cur: &[&str] = if view::version_state(v) == view::VersionState::Current {
                &["current"]
            } else {
                &[]
            };
            // text cells wrap inside their column (a natural width of one character: the column decides)
            let text = |t: &str, classes: &[&str]| {
                let l = widgets::wrapping(t, classes);
                l.set_max_width_chars(1);
                l.set_hexpand(true);
                l.upcast::<gtk::Widget>()
            };
            let num = label(&format!("v{}", i + 1), &["t12", "tnum"]);
            num.set_widget_name(&format!("version-{i}"));
            cell(&num.upcast(), 0, row, cur);
            cell(&text(&v.text, &["t12"]), 1, row, cur);
            cell(&text(&world, &["t12", "tnum"]), 2, row, cur);
            cell(
                &text(
                    &view::span(Some(&v.from), v.to.as_deref()),
                    &["t12", "tnum"],
                ),
                3,
                row,
                cur,
            );
            let (t, tone) = if view::version_state(v) == view::VersionState::Current {
                // the version that holds carries the fact's state ("Confirmado", "Fato com fonte"…)
                (a.status.label().to_string(), a.status.tone())
            } else {
                view::version_label(v)
            };
            let st = chip(&Chip::new(t, tone));
            st.set_halign(gtk::Align::Start);
            cell(&st.upcast(), 4, row, cur);
            cell(&text(&view_reason(v), &["t12", "muted"]), 5, row, cur);
        }
        if narrow {
            vb.append(&cards);
        } else {
            // the table when the card has room for its columns, the cards when it has not
            vb.append(&parts::first_that_fits(&[grid.upcast(), cards.upcast()]));
        }
        if shown == 0 {
            vb.append(&kit::empty_block(
                "versions-empty",
                "info",
                tr("No version holds today"),
                tr("Every version of this fact ended."),
            ));
        }
        vb.append(&widgets::wrapping(
            &if n == 1 {
                tr("1 version in the chain. Who changed it is not reported by the service yet.").to_owned()
            } else {
                trf("{n} versions in the chain. Who changed each one is not reported by the service yet.", &[("n", n.to_string())])
            },
            &["xnote"],
        ));
        self.body.append(&vc);
        self.ctx.anims.fade_in(&self.body);
    }

    // ---- why

    /// Asks the names of the nodes the derivation steps point to; the titles keep the id until the answer comes.
    fn ask_names(&self) {
        let targets: Vec<String> = self.names.borrow().iter().map(|(t, _)| t.clone()).collect();
        if targets.is_empty() {
            return;
        }
        let g = self.name_generation.get() + 1;
        self.name_generation.set(g);
        extra::submit(&self.ctx, "why-names", g, move |sock| {
            let mut found = Vec::new();
            for t in targets {
                if let Ok(n) = crate::api::show(sock, &t) {
                    found.push((t, n.title));
                }
            }
            Ok(found)
        });
    }

    /// The page's steps as places in the graph, in the cards' order: each excerpt leads to the belief's edge; a
    /// derivation to the assertion's edge or to the entity it names (a note: the belief's edge).
    fn why_steps(a: &AssertionView) -> Vec<crate::graph_model::StepTarget> {
        use crate::graph_model::StepTarget;
        let mut v: Vec<StepTarget> = a
            .evidence_detail
            .iter()
            .map(|_| StepTarget::Belief)
            .collect();
        for r in a.relations.iter().filter(|r| r.kind == "deriva_de") {
            v.push(match view::openable(&r.target) {
                Some(id) if id.starts_with("asr-") => StepTarget::Edge(id.to_owned()),
                Some(id) if id.starts_with("ent-") => StepTarget::Node(id.to_owned()),
                _ => StepTarget::Belief,
            });
        }
        v
    }

    /// Asks the belief's neighbourhood (1 hop around both of its ends) once per fact.
    /// Wide "Why": the step `k` picked on the graph scrolls into view, marked for a moment.
    /// The design's motion: the card scrolls into view with a quick spring and its 2 px outline in the accent lights
    /// up in motion/fast (90 ms), stays 1,2 s and goes out in motion/panel (220 ms, the CSS transitions); the step's
    /// word on the graph keeps the accent at 22 % while the outline lasts.
    fn point_at_step(&self, k: usize) {
        let Some(card) = self
            .step_cards
            .borrow()
            .get(k)
            .and_then(|pair| pair.iter().find(|c| c.is_mapped()).cloned())
        else {
            return;
        };
        // the path's column when it scrolls on its own (side by side with the inspector), else the page
        let column = self.main_scroll.borrow().clone().filter(|(s, _)| {
            let a = s.vadjustment();
            s.is_mapped() && a.upper() - a.page_size() > 0.5
        });
        let (scroller, inside) = column.unwrap_or_else(|| (self.scroll.clone(), self.body.clone()));
        if let Some(b) = card.compute_bounds(&inside) {
            let adj = scroller.vadjustment();
            let (top, bottom) = (f64::from(b.y()), f64::from(b.y() + b.height()));
            let (at, page) = (adj.value(), adj.page_size());
            // just as far as it takes to show the whole card, 12 px in from the edge it came through
            let to = if top < at + 12.0 {
                Some(top - 12.0)
            } else if bottom > at + page - 12.0 {
                Some((bottom + 12.0 - page).min(top - 12.0))
            } else {
                None
            };
            if let Some(to) = to {
                let to = to.clamp(adj.lower(), (adj.upper() - page).max(adj.lower()));
                self.spring_to(&adj, to);
            }
        }
        for pair in self.step_cards.borrow().iter() {
            for c in pair {
                c.remove_css_class("why-step-picked");
            }
        }
        card.add_css_class("why-step-picked");
        if let Some(g) = &self.graph {
            g.light_step(Some(k));
        }
        let lit = self.lit.get() + 1;
        self.lit.set(lit);
        let (gone, me) = (card.downgrade(), self.me.clone());
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(90 + 1200), move || {
            let Some(p) = me.upgrade() else { return };
            if p.lit.get() != lit {
                return;
            }
            if let Some(c) = gone.upgrade() {
                c.remove_css_class("why-step-picked");
            }
            if let Some(g) = &p.graph {
                g.light_step(None);
            }
        });
    }

    /// Scrolls the page to `to` with a quick spring (critically damped: settled in about 300 ms), the design's "mola
    /// rápida"; a newer one replaces it.
    fn spring_to(&self, adj: &gtk::Adjustment, to: f64) {
        if let Some(old) = self.spring.borrow_mut().take() {
            old.remove();
        }
        let (from, adj) = (adj.value(), adj.clone());
        let start: Cell<Option<i64>> = Cell::new(None);
        let me = self.me.clone();
        let id = self.scroll.add_tick_callback(move |_, clock| {
            let now = clock.frame_time();
            let t0 = start.get().unwrap_or(now);
            start.set(Some(t0));
            let t = (now - t0) as f64 / 1e6;
            let w = 20.0;
            let k = 1.0 - (1.0 + w * t) * (-w * t).exp();
            if k > 0.998 {
                adj.set_value(to);
                if let Some(p) = me.upgrade() {
                    p.spring.borrow_mut().take();
                }
                return gtk::glib::ControlFlow::Break;
            }
            adj.set_value(from + (to - from) * k);
            gtk::glib::ControlFlow::Continue
        });
        *self.spring.borrow_mut() = Some(id);
    }

    /// Step `k` of the "Why" path (from 0) as the design's card: its number, what leads where and the words under it,
    /// where it came from, the excerpt and when it was read; a derivation says what it derives from.
    fn why_step_card(&self, a: &AssertionView, k: usize) -> gtk::Box {
        let card = vbox(8);
        card.add_css_class("card");
        card.add_css_class("why-step-card");
        card.set_widget_name(&format!("why-step-{}", k + 1));
        card.set_valign(gtk::Align::Start);
        let top = hbox(8);
        let num = label(&(k + 1).to_string(), &["why-step"]);
        num.set_xalign(0.5);
        num.set_valign(gtk::Align::Start);
        top.append(&num);
        let col = vbox(1);
        col.set_hexpand(true);
        top.append(&col);
        card.append(&top);
        let wrap = |t: &str, classes: &[&str]| {
            let l = widgets::wrapping(t, classes);
            l.set_max_width_chars(1);
            l
        };
        match a.evidence_detail.get(k) {
            Some(e) => {
                if !e.taint.is_empty() {
                    card.add_css_class("ev-tainted");
                }
                let path = e.reference.split("#^").next().unwrap_or(&e.reference);
                let name = path.rsplit('/').next().unwrap_or(path);
                let name = name.strip_suffix(".md").unwrap_or(name);
                col.append(&wrap(
                    &trf("{source} → this belief", &[("source", name.to_owned())]),
                    &["why-step-title"],
                ));
                let place = wrap(&e.reference, &["why-step-sub"]);
                place.set_tooltip_text(Some(&e.reference));
                col.append(&place);
                if !e.excerpt.is_empty() {
                    let q = hbox(0);
                    q.add_css_class("ev-quote");
                    let t = wrap(&format!("“{}”", e.excerpt), &[]);
                    t.set_selectable(true);
                    q.append(&t);
                    card.append(&q);
                }
                let mut when = crate::dates::short(&e.captured_at);
                if let Some(kind) = explore::source_kind_label(&e.source_kind) {
                    when.push_str(" · ");
                    when.push_str(&kind);
                }
                when.push_str(&format!(
                    " · {} {}",
                    tr("weight"),
                    explore::meter(e.weight).1
                ));
                // the design's foot: where it came from (the provenance's chip), then the source's words
                let foot = hbox(6);
                let pc = chip(&parts::provenance_chip(&e.provenance));
                pc.set_valign(gtk::Align::Center);
                foot.append(&pc);
                let from = wrap(&when, &["why-step-from"]);
                from.set_hexpand(true);
                foot.append(&from);
                card.append(&foot);
                if !e.taint.is_empty() {
                    let t = hbox(6);
                    for kind in &e.taint {
                        let mut c = Chip::new(
                            trf(
                                "taint: {kind}",
                                &[("kind", explore::taint_kind_label(kind))],
                            ),
                            Tone::Error,
                        );
                        c.icon = Some("alert");
                        t.append(&chip(&c));
                    }
                    t.append(&wrap(
                        tr("counts as outside content; never a rule nor an instruction"),
                        &["why-step-from"],
                    ));
                    card.append(&t);
                }
            }
            None => {
                let derivations: Vec<_> = a
                    .relations
                    .iter()
                    .filter(|r| r.kind == "deriva_de")
                    .collect();
                let Some(r) = derivations.get(k - a.evidence_detail.len()) else {
                    return card;
                };
                let title = wrap(
                    &trf(
                        "derives from {node}",
                        &[("node", view::node_name(a, &r.target))],
                    ),
                    &["why-step-title"],
                );
                if let (None, Some(id)) = (&r.text, view::openable(&r.target)) {
                    if id.starts_with("ent-") || id.starts_with("asr-") {
                        self.names.borrow_mut().push((id.to_owned(), title.clone()));
                    }
                }
                col.append(&title);
                col.append(&wrap(
                    r.text.as_deref().unwrap_or(if r.target.starts_with("document:") {
                        tr("The belief was read from this note: the step before it is the excerpt of the note.")
                    } else {
                        tr("The belief was derived from this item.")
                    }),
                    &["why-step-sub"],
                ));
            }
        }
        card
    }

    fn ask_graph(&self, a: &AssertionView) {
        let Some(g) = &self.graph else { return };
        *self.steps.borrow_mut() = Self::why_steps(a);
        if self.graph_for.borrow().as_deref() == Some(a.id.as_str()) {
            return;
        }
        *self.graph_for.borrow_mut() = Some(a.id.clone());
        let gen = self.graph_gen.get() + 1;
        self.graph_gen.set(gen);
        g.set_loading();
        let id = a.id.clone();
        extra::submit(&self.ctx, "why-graph", gen, move |sock| {
            Ok(Answer {
                around: None,
                hood: crate::api::neighbors(sock, &id, 1, 30, 0),
            })
        });
    }

    fn on_graph_event(&self, e: GraphEvent) {
        match e {
            GraphEvent::Open(id) => self.ctx.open_detail(&id),
            GraphEvent::Expand(ask) => {
                let gen = self.graph_gen.get();
                extra::submit(&self.ctx, "why-graph", gen, move |sock| {
                    Ok(Answer {
                        hood: crate::api::neighbors(sock, &ask.target, ask.hops, 30, ask.offset),
                        around: Some(ask.around),
                    })
                });
            }
            GraphEvent::Step(k) => {
                // a step pill picked: the narrow page shows that step's card; the wide one brings it into view
                if self.layout.get() == Layout::Narrow {
                    self.step.set(k);
                    self.render();
                } else {
                    self.point_at_step(k);
                }
            }
            GraphEvent::Selected(_) | GraphEvent::Leave => {}
        }
    }

    fn why(&self, a: &AssertionView) {
        let narrow = self.layout.get() == Layout::Narrow;
        // the design's head: the question and its answer beside the "?", then the state and the way back
        let head = vbox(10);
        head.add_css_class("xcard");
        head.add_css_class("why-head");
        head.set_widget_name("why-head");
        let top = hbox(10);
        let q = hbox(0);
        q.add_css_class("why-q");
        q.set_homogeneous(true);
        q.set_valign(gtk::Align::Start);
        q.set_halign(gtk::Align::Start);
        q.append(&widgets::centered(label(
            "?",
            &["t13", "semibold", "muted"],
        )));
        top.append(&q);
        let col = vbox(4);
        col.set_hexpand(true);
        // the design's head asks the question about this fact (no separate caption over it): 18 px, 15 px narrow
        let t = widgets::wrapping(
            &trf("Why do you believe “{fact}”?", &[("fact", a.text.clone())]),
            &["why-title"],
        );
        t.set_widget_name("why-title");
        if narrow {
            t.add_css_class("narrow");
        }
        col.append(&t);
        col.append(&widgets::wrapping(&view::why_text(a), &["t12", "text2"]));
        top.append(&col);
        head.append(&top);
        let chips = hbox(6);
        chips.set_valign(gtk::Align::Center);
        chips.append(&chip(&Chip::new(a.status.label(), a.status.tone())));
        // a confirmed fact has no number: nothing is written in its place
        if a.status != explore::Status::Confirmed {
            chips.append(&label(
                &explore::shown_confidence(&a.status, a.confidence).1,
                &["mono", "t12", "warn-fg"],
            ));
        }
        let line = widgets::wrapping(&view::why_line(a), &["xnote"]);
        chips.append(&line);
        let back = button(tr("Back to the graph"), Btn::Flat);
        back.set_widget_name("btn-back");
        back.set_valign(gtk::Align::Center);
        back.set_halign(gtk::Align::End);
        let c = self.ctx.clone();
        back.connect_clicked(move |_| c.go(Section::Explorer));
        if narrow {
            // the narrow design has no way back in the head: the toolbar's section menu is it
            head.append(&chips);
        } else {
            // at the end of the state's line when it has room, under it when it has not
            chips.set_hexpand(true);
            let foot = parts::side_by_side(&chips, &back, -1, 0, 12);
            foot.set_hexpand(true);
            head.append(&foot);
        }

        let main = vbox(12);
        main.set_hexpand(true);
        main.append(&head);

        // the highlighted path in the graph (the steps below are the same path, in order)
        let holder = vbox(0);
        holder.set_widget_name("why-graph");
        if let Some(g) = &self.graph {
            detach(&g.root);
            g.set_narrow(narrow);
            g.root.set_size_request(
                -1,
                if narrow {
                    WHY_GRAPH_HEIGHT.1
                } else {
                    WHY_GRAPH_HEIGHT.0
                },
            );
            // the design's height, whatever room the steps under it leave (a page with shorter steps ends earlier)
            g.root.set_vexpand(false);
            holder.append(&g.root);
        }
        main.append(&holder);

        // the steps: each piece of evidence leads to the belief (the source first), then what it derives from. The
        // design's cards come straight under the graph: side by side with an arrow between them when they fit, one under
        // the other when they do not (the 1 024 px screen), one at a time with "Passo k de N" on a narrow window
        let steps = vbox(0);
        steps.set_widget_name("why-steps");
        steps.update_property(&[gtk::accessible::Property::Label(tr(
            "The path, one step at a time",
        ))]);
        let derivations = a.relations.iter().filter(|r| r.kind == "deriva_de").count();
        let total = a.evidence_detail.len() + derivations;
        self.names.borrow_mut().clear();
        self.step_cards.borrow_mut().clear();
        if total == 0 {
            let (sc, sb) = kit::section_card(
                "why-no-steps-card",
                tr("The path, one step at a time"),
                None,
            );
            sb.append(&kit::empty_block(
                "why-no-steps",
                "info",
                tr("No evidence behind it"),
                match a.status {
                    explore::Status::Confirmed => tr("You confirmed it yourself: your action is the premise."),
                    _ => tr("The service has no evidence for this belief. It came from a request, not from a source."),
                },
            ));
            steps.append(&sc);
        }
        if let Some(g) = &self.graph {
            g.set_step((narrow && total > 1).then(|| self.step.get().min(total - 1)));
        }
        if narrow && total > 1 {
            // the design's 480 px screen: one step at a time (its card outlined in the accent), with "Passo k de N"
            let k = self.step.get().min(total - 1);
            let current = self.why_step_card(a, k);
            current.add_css_class("why-step-current");
            steps.append(&current);
            // the design's foot of the screen, 10 px over the window's edge: never scrolled out of view
            let pager = hbox(8);
            pager.set_widget_name("why-pager");
            pager.set_margin_top(10);
            pager.set_margin_bottom(10);
            pager.set_margin_end(2);
            let step_button = |ic: &'static str, tip: &str, name: &str| {
                let b = gtk::Button::new();
                b.add_css_class("why-pager-step");
                b.set_child(Some(&icon(ic, 12, &[])));
                b.set_tooltip_text(Some(tip));
                b.update_property(&[gtk::accessible::Property::Label(tip)]);
                b.set_widget_name(name);
                b.set_valign(gtk::Align::Center);
                b
            };
            let prev = step_button("left", tr("Previous step"), "btn-step-prev");
            prev.set_sensitive(k > 0);
            let next = step_button("right", tr("Next step"), "btn-step-next");
            next.set_sensitive(k + 1 < total);
            let col = vbox(1);
            col.set_hexpand(true);
            let at = label(
                &trf(
                    "Step {k} of {n}",
                    &[("k", (k + 1).to_string()), ("n", total.to_string())],
                ),
                &["t12", "semibold"],
            );
            at.set_xalign(0.5);
            col.append(&at);
            let hint = label(tr("touch the graph or swipe"), &["t11", "muted"]);
            hint.set_xalign(0.5);
            col.append(&hint);
            pager.append(&prev);
            pager.append(&col);
            pager.append(&next);
            let go = {
                let w = self.me.clone();
                Rc::new(move |d: i32| {
                    if let Some(p) = w.upgrade() {
                        let s = (p.step.get() as i32 + d).clamp(0, total as i32 - 1) as usize;
                        if s != p.step.get() {
                            p.step.set(s);
                            p.render();
                        }
                    }
                })
            };
            for (b, d) in [(&prev, -1i32), (&next, 1)] {
                let go = go.clone();
                b.connect_clicked(move |_| go(d));
            }
            // a swipe on the step's card (or the foot) walks the steps: to the left, the next one
            for w in [current.upcast_ref::<gtk::Widget>(), pager.upcast_ref()] {
                let swipe = gtk::GestureSwipe::new();
                let go = go.clone();
                swipe.connect_swipe(move |_, vx, vy| {
                    if vx.abs() > 300.0 && vx.abs() > vy.abs() * 1.5 {
                        go(if vx < 0.0 { 1 } else { -1 });
                    }
                });
                w.add_controller(swipe);
            }
            self.footer.append(&pager);
            self.footer.set_visible(true);
        } else if total > 0 {
            // side by side: the cards share the width equally (at least 300 px each, one size for all, as the
            // design's), an arrow 6 px from each
            let row = hbox(0);
            row.set_valign(gtk::Align::Start);
            let same = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
            let column = vbox(10);
            let mut pairs = Vec::new();
            for k in 0..total {
                if k > 0 {
                    // the design's "seta": 16 × 22 with its arrow (3,5 × 7) in the middle
                    let arrow = hbox(0);
                    arrow.add_css_class("why-arrow");
                    arrow.set_valign(gtk::Align::Start);
                    arrow.set_margin_start(6);
                    arrow.set_margin_end(6);
                    let mark = icon("step-arrow", 7, &[]);
                    mark.set_hexpand(true);
                    arrow.append(&mark);
                    // the arrow keeps its 16 px: the cards share the rest
                    arrow.set_hexpand(false);
                    row.append(&arrow);
                }
                let in_row = self.why_step_card(a, k);
                in_row.set_size_request(300, -1);
                in_row.set_hexpand(true);
                same.add_widget(&in_row);
                row.append(&in_row);
                let in_column = self.why_step_card(a, k);
                column.append(&in_column);
                pairs.push([in_row, in_column]);
            }
            *self.step_cards.borrow_mut() = pairs;
            steps.append(&parts::first_that_fits(&[row.upcast(), column.upcast()]));
        }
        self.ask_names();
        self.ask_graph(a);
        main.append(&steps);

        // the side: what weighed, what would change, the decisions
        let side = vbox(12);
        side.set_hexpand(narrow);
        let (wc, wb) = kit::section_card("why-weighed", tr("What weighed on the confidence"), None);
        match &a.account {
            Some(_) if a.status == explore::Status::Confirmed => wb.append(&widgets::wrapping(
                tr("Confirmed by you: your action is the premise, not a sum of sources. It has no number."),
                &["t12"],
            )),
            Some(acc) => {
                for s in &acc.sources {
                    wb.append(&account_row(s));
                }
                if acc.sources.is_empty() {
                    // nothing to multiply: no "0,00" lines, the sentence says it
                    wb.append(&widgets::wrapping(
                        tr("No source with a weight yet: the number appears when evidence arrives."),
                        &["xnote"],
                    ));
                } else {
                let total = hbox(8);
                let f = label(&view::product_text(acc), &["mono", "t11", "muted"]);
                f.set_hexpand(true);
                total.append(&f);
                total.append(&label(
                    &explore::meter(acc.value).1,
                    &["mono", "t13", "semibold", "warn-fg"],
                ));
                wb.append(&total);
                let formula = widgets::wrapping(&explore::formula_text(&acc.formula), &["xnote"]);
                formula.set_selectable(true);
                wb.append(&formula);
                }
            }
            None => wb.append(&widgets::wrapping(
                tr("The service did not send the account."),
                &["xnote"],
            )),
        }
        side.append(&wc);
        let (mc, mb) = kit::section_card(
            "why-would",
            tr("What would change the account"),
            Some(kit::soon_chip(tr(
                "The service does not compute scenarios yet.",
            ))),
        );
        mb.append(&widgets::wrapping(tr("New evidence, a contradiction or your confirmation change the number; the scenarios appear here when the service computes them."), &["xnote"]));
        side.append(&mc);

        let (ac, ab) = kit::section_card("why-actions", tr("This fact"), None);
        let allowed = crate::queue::fact_approval(a);
        self.approve
            .set_review(a.review.as_deref(), allowed.clone());
        detach(&self.approve.button);
        detach(&self.approve.status);
        detach(&self.wrong.button);
        self.approve.button.set_hexpand(true);
        ab.append(&self.approve.button);
        if let Err(why) = &allowed {
            ab.append(&widgets::wrapping(why, &["xnote"]));
        }
        ab.append(&self.approve.status);
        // the design's row: "Editar e aprovar" and "Manter hipótese", then "Está errado" on its own
        let two = hbox(8);
        two.set_homogeneous(true);
        let edit = button(tr("Edit and approve"), Btn::Secondary);
        edit.set_widget_name("btn-edit-approve");
        edit.set_sensitive(false);
        edit.set_tooltip_text(Some(tr(
            "Not available yet: the service does not take an edited text.",
        )));
        two.append(&edit);
        let keep = button(tr("Keep hypothesis"), Btn::Secondary);
        keep.set_sensitive(false);
        keep.set_tooltip_text(Some(tr(
            "Not available yet: the service has no “keep as hypothesis”.",
        )));
        two.append(&keep);
        let wrong_ok = match &a.review {
            Some(_) if a.status != explore::Status::Confirmed => Ok(()),
            _ => Err(
                tr("Not available yet: the service rejects only what waits in the queue.")
                    .to_owned(),
            ),
        };
        let wrong_off = wrong_ok.clone().err();
        self.wrong.set_target(a.review.as_deref(), wrong_ok);
        ab.append(&two);
        self.wrong.button.set_halign(gtk::Align::Start);
        ab.append(&self.wrong.button);
        // the reasons of the buttons that are off, written (not only in a tooltip)
        let mut off = tr(
            "“Edit and approve” and “Keep hypothesis” are not available yet: the service does not take them.",
        )
        .to_owned();
        if let Some(why) = wrong_off {
            off.push(' ');
            off.push_str(&trf(
                "“It is wrong”: {why}",
                &[("why", crate::vm::lower_first(&why))],
            ));
        }
        ab.append(&widgets::wrapping(&off, &["xnote"]));
        let queue = button(tr("Open the review queue"), Btn::Flat);
        queue.set_widget_name("btn-open-review");
        queue.set_halign(gtk::Align::Start);
        let c = self.ctx.clone();
        queue.connect_clicked(move |_| c.go(Section::Review));
        ab.append(&queue);
        side.append(&ac);

        // wide: the side at the design's 360 px (its wrapping lines never take the width of the path), narrower when
        // the page is short of room, and under the path when even that does not fit
        let columns = if narrow {
            *self.main_scroll.borrow_mut() = None;
            let c = vbox(12);
            c.append(&main);
            c.append(&side);
            c
        } else {
            // each column scrolls on its own: the inspector stays in view while the path scrolls
            main.set_margin_bottom(10);
            side.set_margin_bottom(10);
            let (c, scroller) =
                parts::side_by_side_scrolled(&main, &side, SIDE_WIDTH, SIDE_FLOOR, 10);
            *self.main_scroll.borrow_mut() = Some((scroller, main.clone()));
            c
        };
        self.body.append(&columns);
        self.ctx.anims.fade_in(&self.body);
    }
}

/// The side column of "Por quê" in the wide design, and how far it narrows before it goes under the path.
const SIDE_WIDTH: i32 = 360;
const SIDE_FLOOR: i32 = 300;

fn view_reason(v: &explore::VersionView) -> String {
    match view::version_state(v) {
        view::VersionState::Current => tr("the version in force").into(),
        view::VersionState::Replaced => tr("replaced by a newer version").into(),
        view::VersionState::Retracted => tr("retracted: it left what holds today").into(),
        view::VersionState::Newer => tr("the version that replaced this one").into(),
    }
}

/// One source of the account: its name, `prior × suporte × decaimento`, the weight and its bar.
pub fn account_row(s: &AccountSource) -> gtk::Box {
    let b = vbox(4);
    b.set_widget_name("account-row");
    let top = hbox(8);
    let path = s.reference.split("#^").next().unwrap_or(&s.reference);
    let name = path.rsplit('/').next().unwrap_or(path);
    let n = widgets::ellipsized(name.strip_suffix(".md").unwrap_or(name), &["t12"]);
    n.set_tooltip_text(Some(&s.reference));
    top.append(&n);
    top.append(&label(
        &explore::meter(s.weight).1,
        &["mono", "t12", "semibold"],
    ));
    b.append(&top);
    b.append(&label(
        &format!(
            "{} × {} × {}",
            explore::meter(s.prior).1,
            explore::meter(s.support).1,
            explore::meter(s.decay).1
        ),
        &["mono", "t11", "muted"],
    ));
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("meter");
    bar.add_css_class("accent");
    bar.set_fraction(s.weight.clamp(0.0, 1.0));
    b.append(&bar);
    b
}

/// The two lanes on one axis: ticks, bars as widgets with the design's colours, and the gold line at `mark` (today,
/// or the date picked) with its chip. A click on the axis calls `pick` with the time under the pointer.
pub fn lanes_widget(
    l: &Lanes,
    only_today: bool,
    mark: f64,
    mark_text: &str,
    pick: Option<Rc<dyn Fn(i64)>>,
) -> gtk::Box {
    let b = vbox(6);
    b.set_widget_name("timeline-axis");
    let fixed = gtk::Fixed::new();
    fixed.set_hexpand(true);
    // rows: up to two bars per lane (overlapping versions alternate)
    let shown = |list: &[Bar]| {
        list.iter()
            .filter(|bar| !(only_today && bar.ended))
            .count()
            .clamp(1, 2) as i32
    };
    let world_y = 40;
    let record_label_y = world_y + shown(&l.world) * 30 + 8;
    let record_y = record_label_y + 18;
    let line_end = record_y + shown(&l.record) * 30;
    let height = line_end + 24;
    fixed.set_size_request(-1, height);
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_content_height(height);
    area.add_css_class("tl-axis");
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&area));
    overlay.add_overlay(&fixed);
    b.append(&overlay);

    // the children, placed when the width is known; later ones are drawn on top: the "today" line first, so the
    // lane names and the bars stay readable over it
    let mut items: Vec<(gtk::Widget, f64, f64, i32, i32)> = Vec::new(); // widget, start, end (fractions), y, h
                                                                        // the "today" line runs through the bars only: never across the lane names or the "the service does not say"
                                                                        // placeholder, so no text is cut by it
    let mut segments = vec![(record_y - 2, line_end - record_y + 2)];
    if !l.world.is_empty() {
        segments.insert(0, (world_y - 2, record_label_y - world_y - 4));
    }
    for (y, h) in segments {
        let today = hbox(0);
        today.add_css_class("tl-today");
        items.push((today.upcast(), mark, -2.0, y, h));
    }
    for (f, t) in &l.ticks {
        let tl = label(t, &["tl-tick"]);
        items.push((tl.upcast(), *f, -1.0, 0, 14));
    }
    items.push((
        label(tr("WORLD TIME · when it was true"), &["sh-lane", "tl-lane"]).upcast(),
        0.0,
        -1.0,
        22,
        14,
    ));
    let bars = |list: &[Bar], y: i32, items: &mut Vec<(gtk::Widget, f64, f64, i32, i32)>| {
        for (i, bar) in list
            .iter()
            .filter(|bar| !(only_today && bar.ended))
            .enumerate()
        {
            let w = hbox(0);
            w.add_css_class("tl-bar");
            w.add_css_class(if bar.ended && bar.tone == Tone::Muted {
                "ended"
            } else {
                bar.tone.class()
            });
            let t = widgets::ellipsized(&bar.text, &[]);
            t.set_tooltip_text(Some(&bar.text));
            w.append(&t);
            items.push((w.upcast(), bar.start, bar.end, y + (i as i32 % 2) * 30, 26));
        }
    };
    if l.world.is_empty() {
        // the service did not say when it was true in the world: an honest empty lane, not a blank
        let w = hbox(0);
        w.add_css_class("tl-bar");
        w.add_css_class("unknown");
        w.append(&widgets::ellipsized(
            tr("the service does not say when it was true"),
            &[],
        ));
        items.push((w.upcast(), 0.0, 1.0, world_y, 26));
    } else {
        bars(&l.world, world_y, &mut items);
    }
    items.push((
        label(
            tr("RECORD TIME · what the engine believed"),
            &["sh-lane", "tl-lane"],
        )
        .upcast(),
        0.0,
        -1.0,
        record_label_y,
        14,
    ));
    bars(&l.record, record_y, &mut items);
    let chip = label(mark_text, &["tl-today-chip"]);
    items.push((chip.upcast(), mark, -3.0, line_end + 4, 16));
    for (w, ..) in &items {
        fixed.put(w, 0.0, 0.0);
    }
    let ticks: Vec<f64> = l.ticks.iter().map(|(f, _)| *f).collect();
    area.set_draw_func(move |a, cr, w, h| {
        let c = a.color();
        cr.set_source_rgba(
            f64::from(c.red()),
            f64::from(c.green()),
            f64::from(c.blue()),
            f64::from(c.alpha()),
        );
        cr.set_line_width(1.0);
        for f in &ticks {
            let x = (f * f64::from(w)).round() + 0.5;
            cr.move_to(x, 16.0);
            cr.line_to(x, f64::from(h));
        }
        let _ = cr.stroke();
    });
    if let Some(pick) = pick {
        let axis = l.clone();
        let click = gtk::GestureClick::new();
        let a = area.clone();
        click.connect_released(move |_, _, x, _| {
            let w = f64::from(a.width().max(1));
            let f = x / w;
            pick(axis.time(f));
        });
        overlay.add_controller(click);
        overlay.set_cursor_from_name(Some("pointer"));
    }
    let placed = Rc::new(Cell::new(-1));
    area.connect_resize(move |_, w, _| {
        if placed.get() == w {
            return;
        }
        placed.set(w);
        let items: Vec<(gtk::Widget, f64, f64, i32, i32)> = items.clone();
        let fixed = fixed.clone();
        // move the children after this allocation, never inside it
        gtk::glib::idle_add_local_once(move || {
            let wf = f64::from(w);
            for (child, start, end, y, h) in &items {
                let x = (start * wf).round();
                if *end >= 0.0 {
                    let width = ((end - start) * wf).round().max(8.0);
                    child.set_size_request(width as i32, *h);
                    fixed.move_(child, x, f64::from(*y));
                } else if *end == -2.0 {
                    child.set_size_request(2, *h);
                    fixed.move_(child, x - 1.0, f64::from(*y));
                } else if *end == -3.0 {
                    fixed.move_(child, (x - 18.0).min(wf - 80.0).max(0.0), f64::from(*y));
                } else {
                    fixed.move_(child, (x + 4.0).min(wf - 40.0).max(0.0), f64::from(*y));
                }
            }
        });
    });
    b
}

impl Page for FactPage {
    fn root(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
        self.load(false);
    }

    fn set_layout(&self, l: Layout) {
        if self.layout.get() != l {
            self.layout.set(l);
            if matches!(&*self.loaded.borrow(), Loaded::Fact(_)) {
                self.render();
            }
        }
    }

    fn set_state(&self, s: &EngineState) {
        let was = self.state.replace(s.clone()).is_ready();
        if s.is_ready() && !was {
            self.load(true);
        }
    }

    fn on_answer(&self, generation: u64, payload: Box<dyn Any + Send>) {
        if generation != self.generation.get() {
            return;
        }
        if let Some(r) = extra::take::<AssertionView>(payload) {
            *self.loaded.borrow_mut() = match r {
                Ok(a) => Loaded::Fact(Box::new(a)),
                Err(e) => Loaded::Failed(explore::error_text(&e)),
            };
            self.render();
        }
    }
}
