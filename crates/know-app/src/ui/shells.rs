//! The honest shells (design: "Permissões por agente", "Inspetor de contexto"): the design's header, panels and rhythm,
//! navigable from the rail, with the TRUE state inside. The service does not read or write grants nor list the context
//! log yet (docs/TELAS-PEDIDOS-SERVICO.md G and X): each list is an honest empty state, and each control or value that
//! needs the service is locked or shows "—", with its own short reason. No item, name or number is made up.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::extra::Page;
use super::kit;
use super::widgets::{self, button, hbox, label, line_height, vbox, Kind as Btn};
use super::{Ctx, Layout};
use crate::i18n::tr;
use crate::shells_view::{self as view, Kind};
use crate::vm::{EngineState, Tone};

pub const CSS: &str = r#"
.sh-panel-title { font-size: 14px; font-weight: 600; }
.sh-count { background: @k_surface2; border: 1px solid @k_border; border-radius: 4px; padding: 0 6px; font-size: 11px; font-weight: 500; color: @k_text2; }
.sh-count.warn { border-color: @k_gold; color: @k_gold; background: none; }
.sh-count.error { border-color: @k_coral; color: @k_coral; background: none; }
.sh-th { font-size: 11px; font-weight: 500; color: @k_muted; }
.sh-lane { font-size: 10px; font-weight: 600; color: @k_muted; letter-spacing: 0.4px; }
.sh-canvas { background: @k_sunken; border: 1px solid @k_border; border-radius: 6px; padding: 16px; }
.sh-bar { background: @k_surface; border: 1px solid @k_border; border-radius: 8px; padding: 14px; }
.sh-budget trough { min-height: 6px; }
.sh-q { background: @k_surface2; border-radius: 6px; min-width: 40px; min-height: 40px; }
"#;

/// The design's widths of the wide window: the list on the left and the inspector's column on the right.
const LEFT_WIDTH: i32 = 300;
const SIDE_WIDTH: i32 = 340;
/// The least the main column keeps beside them; with less, the inspector goes under it, then the list too.
const MAIN_FLOOR: i32 = 440;
/// The space between the columns.
const GAP: i32 = 10;

pub struct ShellPage {
    kind: Kind,
    root: gtk::Box,
    ctx: Rc<Ctx>,
    columns: gtk::Box,
    /// The scrolled main column (narrow: everything goes in it).
    main: gtk::Box,
    left: gtk::Box,
    side: Option<gtk::Box>,
    title: gtk::Label,
    /// The action by the title ("Ver o que ele leu", "Abrir no Train"): wide only, as in the design.
    action: gtk::Button,
    /// Permissions, narrow: the "Agente" field that stands for the list of agents (the design's 480 px frame).
    agent_field: Option<gtk::Box>,
    /// Permissions: the scopes as a table (wide) and as stacked rows (narrow).
    scope_table: Option<gtk::Box>,
    scope_stack: Option<gtk::Box>,
    engine: gtk::Box,
    state: RefCell<EngineState>,
    /// The page's arrangement follows the shell's layout and the width the page gets.
    fit: kit::Fit,
    layout: Cell<Layout>,
    /// The columns shown now: the list beside the main column, and the inspector beside it too.
    shown: Cell<(bool, bool)>,
}

/// A button the service does not back yet: off, with the reason in the tooltip.
fn locked(text: &str, kind: Btn, reason: &str) -> gtk::Button {
    let b = button(text, kind);
    b.set_sensitive(false);
    b.set_tooltip_text(Some(reason));
    b
}

/// The left panel: title and the list body.
fn list_panel(name: &str, title: &str) -> (gtk::Box, gtk::Box) {
    let p = vbox(0);
    p.add_css_class("xcard");
    p.set_widget_name(name);
    let head = hbox(8);
    let t = label(title, &["sh-panel-title"]);
    line_height(&t, 18);
    head.append(&t);
    p.append(&head);
    let body = vbox(10);
    body.set_margin_top(12);
    p.append(&body);
    (p, body)
}

/// The honest empty state of the left list, held to the panel's width (its labels wrap instead of widening it).
fn list_empty(body: &gtk::Box, name: &str, ic: &'static str, title: &str, text: &str) {
    let block = kit::empty_block(name, ic, title, text);
    kit::hold_width(&block);
    body.append(&block);
}

/// The page's title row: the title (and line under it) with an optional action at the far end.
fn page_head(kind: Kind, action: Option<&gtk::Button>) -> (gtk::Box, gtk::Label) {
    let (head, title, _s) = kit::page_header(kind.title(), kind.subtitle());
    head.set_hexpand(true);
    head.set_margin_start(8);
    head.set_margin_top(8);
    head.set_margin_bottom(4);
    head.set_margin_end(8);
    if let Some(a) = action {
        a.set_valign(gtk::Align::Start);
        head.append(a);
    }
    (head, title)
}

/// A section card of a block the service does not fill yet: its title, the "not available yet" chip with the reason,
/// and "—" inside.
fn unknown_card(name: &str, title: &str, reason: &str) -> gtk::Box {
    let (c, b) = kit::section_card(name, title, Some(kit::soon_chip(reason)));
    let dash = label("—", &["muted"]);
    dash.set_tooltip_text(Some(reason));
    b.append(&dash);
    c
}

/// Takes a widget out of the box that holds it (the layouts move the panels between the columns and the scroll).
fn detach(w: &impl IsA<gtk::Widget>) {
    if let Some(p) = w.parent().and_downcast::<gtk::Box>() {
        p.remove(w);
    }
}

impl ShellPage {
    pub fn build(ctx: Rc<Ctx>, kind: Kind) -> Rc<dyn Page> {
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name(kind.key());
        let columns = hbox(10);
        columns.set_hexpand(true);
        columns.set_vexpand(true);

        let engine = vbox(6);
        engine.set_widget_name("engine-rows");

        let main = vbox(10);
        main.set_hexpand(true);
        let left: gtk::Box;
        let title: gtk::Label;
        let action: gtk::Button;
        let mut side: Option<gtk::Box> = None;
        let mut agent_field = None;
        let mut scope_table = None;
        let mut scope_stack = None;
        let grants = tr("The service does not list grants yet.");
        let context_log = tr("The service does not list the context the tasks received yet.");

        match kind {
            Kind::Permissions => {
                let (p, body) = list_panel("agents-list", tr("Agents and Flows"));
                list_empty(
                    &body,
                    "agents-empty",
                    "shield",
                    tr("The agents cannot be listed yet"),
                    tr("The list of agents and flows comes from the system, and the service does not read or write grants yet."),
                );
                left = p;

                let see = locked(tr("See what it read"), Btn::Flat, context_log);
                let (head, t) = page_head(kind, Some(&see));
                title = t;
                action = see;
                main.append(&head);

                // narrow: the list of agents becomes the design's "Agente" field
                let field = kit::locked_field(
                    "agent-pick",
                    tr("Agent"),
                    "—",
                    tr("The agents cannot be listed yet: their list comes from the system, and the service does not read grants yet."),
                );
                field.set_margin_start(4);
                field.set_margin_end(4);
                field.set_visible(false);
                main.append(&field);
                agent_field = Some(field);

                let (sc, sb) =
                    kit::section_card("perm-scopes", tr("Scopes"), Some(kit::soon_chip(grants)));
                let scopes = [
                    (tr("personal"), tr("you")),
                    (
                        tr("space"),
                        tr("a work space: notes and conversations of one area"),
                    ),
                    (tr("agent"), tr("the private memory of one agent")),
                    (tr("shared"), tr("between agents")),
                ];
                // wide: a table with the two columns of the design
                let table = vbox(10);
                table.set_widget_name("scope-table");
                let th = hbox(8);
                let l = label(tr("Scope"), &["sh-th"]);
                l.set_hexpand(true);
                th.append(&l);
                for t in [tr("Reads"), tr("Proposes")] {
                    let c = label(t, &["sh-th"]);
                    c.set_size_request(80, -1);
                    th.append(&c);
                }
                table.append(&th);
                for (name, what) in scopes {
                    let r = hbox(8);
                    let col = vbox(0);
                    col.set_hexpand(true);
                    col.append(&label(name, &["t12"]));
                    col.append(&widgets::wrapping(what, &["xnote"]));
                    r.append(&col);
                    for _ in 0..2 {
                        let c = kit::unknown_mark(grants);
                        c.set_size_request(80, -1);
                        c.set_xalign(0.0);
                        r.append(&c);
                    }
                    table.append(&r);
                }
                sb.append(&table);
                // narrow: each scope with its two rows (the design's 480 px cards)
                let stack = vbox(14);
                stack.set_widget_name("scope-stack");
                stack.set_visible(false);
                for (name, what) in scopes {
                    let s = vbox(6);
                    let n = label(name, &["t12", "semibold"]);
                    line_height(&n, 15);
                    s.append(&n);
                    s.append(&widgets::wrapping(what, &["xnote"]));
                    s.append(&kit::unknown_row(tr("Reads"), grants));
                    s.append(&kit::unknown_row(tr("Proposes"), grants));
                    stack.append(&s);
                }
                sb.append(&stack);
                main.append(&sc);
                scope_table = Some(table);
                scope_stack = Some(stack);

                let two = widgets::flow(300, 10);
                two.set_max_children_per_line(2);
                let (sens, sn) = kit::section_card(
                    "perm-sens",
                    tr("Sensitivities an agent may see"),
                    Some(kit::soon_chip(grants)),
                );
                sens.set_hexpand(true);
                for (k, d) in [
                    (tr("common"), ""),
                    (
                        tr("personal"),
                        tr("names of third parties, contacts, addresses"),
                    ),
                    (tr("sensitive"), tr("health, finances, documents")),
                ] {
                    let r = hbox(8);
                    let l = widgets::ellipsized(
                        &if d.is_empty() {
                            k.to_owned()
                        } else {
                            format!("{k} · {d}")
                        },
                        &["t12"],
                    );
                    r.append(&l);
                    r.append(&kit::unknown_mark(grants));
                    sn.append(&r);
                }
                sn.append(&widgets::wrapping(
                    tr("secret · passwords and tokens: never kept"),
                    &["xnote"],
                ));
                widgets::flow_add(&two, &sens, 300);
                // the system does not give the agents these tools yet: planned, with a neutral marker
                let (tools, tb) = kit::section_card(
                    "perm-tools",
                    tr("What is a tool and what is only yours"),
                    Some(kit::later_chip(tr(
                        "The system does not give the agents tools to read, propose or forget knowledge yet.",
                    ))),
                );
                tools.set_hexpand(true);
                for (k, v) in [
                    (
                        tr("Read"),
                        tr("only looks · within what the agent may read"),
                    ),
                    (tr("Propose"), tr("goes to your review queue")),
                    (
                        tr("Forget"),
                        tr("asks for your approval, showing everything that goes with it"),
                    ),
                ] {
                    let r = hbox(10);
                    let kl = label(k, &["xnote"]);
                    kl.set_size_request(70, -1);
                    r.append(&kl);
                    r.append(&widgets::wrapping(v, &["t12"]));
                    tb.append(&r);
                }
                tb.append(&widgets::wrapping(
                    tr("Confirming, changing grants, exporting and viewing the quarantine are not tools: only you, here."),
                    &["xnote"],
                ));
                widgets::flow_add(&two, &tools, 300);
                main.append(&two);
                // what holds today, checked in the service: every connection must be this user and come from outside
                // the agents' slice (know-daemon `peer::check`), so no agent reaches the database through the engine.
                // Per-agent scopes in each query do not exist yet, and the banner says so instead of promising them.
                main.append(&super::forget::banner(
                    Tone::Ok,
                    "check",
                    tr("Applied in the engine, not on the screen"),
                    tr("The engine answers only you: anything running in the agents' isolated area is refused. Scopes per agent do not exist yet."),
                ));
            }
            Kind::Context => {
                let (p, body) = list_panel("tasks-list", tr("Tasks"));
                list_empty(
                    &body,
                    "tasks-empty",
                    "eye",
                    tr("No context record"),
                    tr("The service does not list the tasks that received context yet."),
                );
                left = p;

                let train = locked(tr("Open in Train"), Btn::Flat, context_log);
                let (head, t) = page_head(kind, Some(&train));
                title = t;
                action = train;
                main.append(&head);
                // the budget sits on the page, not in a card (the design's line with the bar under it)
                let budget = vbox(6);
                budget.set_widget_name("ctx-budget");
                budget.set_margin_start(4);
                budget.set_margin_end(4);
                let line = hbox(8);
                let bt = label(tr("Context budget"), &["t12", "semibold"]);
                line_height(&bt, 15);
                line.append(&bt);
                line.append(&kit::soon_chip(tr(
                    "The service does not show the context budget yet.",
                )));
                line.append(&widgets::spacer());
                line.append(&label(tr("— / — tokens"), &["xmono", "dim"]));
                budget.append(&line);
                let bar = gtk::ProgressBar::new();
                bar.add_css_class("meter");
                bar.add_css_class("sh-budget");
                bar.set_fraction(0.0);
                budget.append(&bar);
                main.append(&budget);
                for (name, title) in [
                    ("ctx-fixed", tr("Fixed block · central memory")),
                    ("ctx-task", tr("Task block · with citation")),
                    ("ctx-cut", tr("Cut")),
                ] {
                    main.append(&unknown_card(name, title, context_log));
                }

                let s = vbox(10);
                s.append(&unknown_card(
                    "ctx-answer",
                    tr("Agent's answer"),
                    tr("The service does not show the agent's answer yet."),
                ));
                let (m, mb) = kit::section_card("ctx-engine", tr("Engine"), None);
                mb.append(&engine);
                s.append(&m);
                s.set_valign(gtk::Align::Start);
                side = Some(s);
            }
        }

        // the list never widens past the design's column (a child's hexpand stops here)
        left.set_hexpand(false);
        if let Some(s) = &side {
            s.set_hexpand(false);
        }

        // the scroller around the main column
        let main_scroll = gtk::ScrolledWindow::new();
        main_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        main_scroll.set_hexpand(true);
        main_scroll.set_vexpand(true);
        main_scroll.set_child(Some(&main));
        columns.append(&left);
        columns.append(&main_scroll);
        if let Some(s) = &side {
            columns.append(s);
        }
        let fit = kit::Fit::new(&columns, 0);
        fit.set_vexpand(true);
        root.append(&fit);

        let page = Rc::new(ShellPage {
            kind,
            root,
            ctx,
            columns,
            main,
            left,
            side,
            title,
            action,
            agent_field,
            scope_table,
            scope_stack,
            engine,
            state: RefCell::new(EngineState::Starting),
            fit,
            layout: Cell::new(Layout::Wide),
            // never an arrangement (the inspector only stands beside with the list), so the first one places every
            // panel
            shown: Cell::new((false, true)),
        });
        {
            let w = Rc::downgrade(&page);
            page.fit.connect_width(move |_| {
                if let Some(p) = w.upgrade() {
                    p.arrange();
                }
            });
        }
        page.render();
        page
    }

    /// Which columns stand side by side, from the layout and the width the page really has: the list (300 px) and
    /// the inspector (340 px) only while the main column keeps [`MAIN_FLOOR`] (or its own minimum, if larger). The
    /// rest goes in the main column's scroll, after its content (the design's 480 px frames): the inspector's cards,
    /// then the tasks; the list of agents becomes the "Agente" field.
    fn arrange(&self) {
        let width = self.fit.given();
        let wide = self.layout.get() == Layout::Wide;
        let mut skip: Vec<&gtk::Widget> = vec![self.left.upcast_ref()];
        if let Some(s) = &self.side {
            skip.push(s.upcast_ref());
        }
        let main = kit::children_min(&self.main, &skip).max(MAIN_FLOOR);
        let left = wide && width >= LEFT_WIDTH + GAP + main;
        let side = left && width >= LEFT_WIDTH + GAP + main + GAP + SIDE_WIDTH;
        if self.shown.replace((left, side)) == (left, side) {
            return;
        }
        detach(&self.left);
        if let Some(s) = &self.side {
            detach(s);
        }
        self.left
            .set_size_request(if left { LEFT_WIDTH } else { -1 }, -1);
        self.left.set_vexpand(left);
        if left {
            self.columns.prepend(&self.left);
        }
        if let Some(s) = &self.side {
            s.set_size_request(if side { SIDE_WIDTH } else { -1 }, -1);
            if side {
                self.columns.append(s);
            } else {
                self.main.append(s);
            }
        }
        if !left && self.kind == Kind::Context {
            self.main.append(&self.left);
        }
        if let Some(f) = &self.agent_field {
            f.set_visible(!left);
        }
        // alone in the page (as at 480 px), every block under the title keeps the design's edge, 3 px in from the
        // column (13 px from the window), clear of the scrollbar; beside the list the field and the budget keep 4 px
        let mut next = self.main.first_child().and_then(|head| head.next_sibling());
        while let Some(w) = next {
            let inset = match (left, w.widget_name().as_str()) {
                (false, _) => 3,
                (true, "agent-pick" | "ctx-budget") => 4,
                (true, _) => 0,
            };
            w.set_margin_start(inset);
            w.set_margin_end(inset);
            next = w.next_sibling();
        }
    }

    fn render(&self) {
        if self.kind == Kind::Context {
            widgets::clear(&self.engine);
            for row in view::engine_rows(&self.state.borrow()) {
                let r = hbox(10);
                let kl = label(&row.key, &["xnote"]);
                kl.set_size_request(108, -1);
                r.append(&kl);
                let v = match &row.value {
                    Some((text, tone)) => {
                        let v = label(text, &["t12"]);
                        match tone {
                            Tone::Warn => v.add_css_class("warn-fg"),
                            Tone::Error => v.add_css_class("error-fg"),
                            _ => {}
                        }
                        v
                    }
                    None => {
                        let d = label("—", &["dim", "t12"]);
                        d.set_tooltip_text(Some(tr(
                            "The service does not say which models are loaded yet.",
                        )));
                        d
                    }
                };
                v.set_hexpand(true);
                r.append(&v);
                self.engine.append(&r);
            }
        }
    }
}

impl Page for ShellPage {
    fn root(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
    }

    fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        let wide = l == Layout::Wide;
        self.title.set_text(if wide {
            self.kind.title()
        } else {
            self.kind.short_title()
        });
        self.action.set_visible(wide);
        if let (Some(t), Some(s)) = (&self.scope_table, &self.scope_stack) {
            t.set_visible(wide);
            s.set_visible(!wide);
        }
        self.arrange();
    }

    fn set_state(&self, s: &EngineState) {
        self.state.replace(s.clone());
        self.render();
    }
}
