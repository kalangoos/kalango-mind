//! The honest shells (design: "Permissões por agente", "Inspetor de contexto"): the design's header, panels and rhythm,
//! navigable from the rail, with the TRUE state inside. The service does not read or write grants nor list the context
//! log yet (docs/TELAS-PEDIDOS-SERVICO.md G and X): each list is an honest empty state, each control that needs the
//! service is locked and says why, and the card "What the service is missing" lists the requests. No item, name or
//! number is made up.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use super::extra::Page;
use super::kit;
use super::widgets::{self, button, chip, hbox, label, line_height, vbox, Kind as Btn};
use super::{Ctx, Layout};
use crate::i18n::tr;
use crate::shells_view::{self as view, Kind};
use crate::vm::{Chip, EngineState, Tone};

pub const CSS: &str = r#"
.sh-panel-title { font-size: 14px; font-weight: 600; }
.sh-count { background: @k_surface2; border: 1px solid @k_border; border-radius: 4px; padding: 0 6px; font-size: 11px; font-weight: 500; color: @k_text2; }
.sh-count.warn { border-color: @k_gold; color: @k_gold; background: none; }
.sh-count.error { border-color: @k_coral; color: @k_coral; background: none; }
.sh-need-id { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 11px; color: @k_accent_text; }
.sh-need-cmd { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 11px; color: @k_text2; }
.sh-th { font-size: 11px; font-weight: 500; color: @k_muted; }
.sh-lane { font-size: 10px; font-weight: 600; color: @k_muted; letter-spacing: 0.4px; }
.sh-canvas { background: @k_sunken; border: 1px solid @k_border; border-radius: 6px; padding: 16px; }
.sh-bar { background: @k_surface; border: 1px solid @k_border; border-radius: 8px; padding: 14px; }
.sh-budget trough { min-height: 6px; }
.sh-q { background: @k_surface2; border-radius: 6px; min-width: 40px; min-height: 40px; }
"#;

pub struct ShellPage {
    kind: Kind,
    root: gtk::Box,
    ctx: Rc<Ctx>,
    columns: gtk::Box,
    left: Option<gtk::Box>,
    side: Option<gtk::Box>,
    left_width: i32,
    side_width: i32,
    engine: gtk::Box,
    state: RefCell<EngineState>,
}

/// A button the service does not back yet: off, with the reason in the tooltip.
fn locked(text: &str, kind: Btn, need: &str) -> gtk::Button {
    let b = button(text, kind);
    b.set_sensitive(false);
    b.set_tooltip_text(Some(&crate::i18n::trf(
        "Not available yet: it needs {need} from the service.",
        &[("need", need.to_owned())],
    )));
    b
}

/// The left panel: title, the real count, optional filter row and the list body.
fn list_panel(name: &str, title: &str, count: Option<&gtk::Label>) -> (gtk::Box, gtk::Box) {
    let p = vbox(0);
    p.add_css_class("xcard");
    p.set_widget_name(name);
    let head = hbox(8);
    let t = label(title, &["sh-panel-title"]);
    line_height(&t, 18);
    head.append(&t);
    if let Some(c) = count {
        c.set_valign(gtk::Align::Center);
        head.append(c);
    }
    head.append(&widgets::spacer());
    p.append(&head);
    let body = vbox(10);
    body.set_margin_top(12);
    p.append(&body);
    (p, body)
}

fn needs_card(kind: Kind) -> gtk::Box {
    let (card, body) = kit::section_card(
        "needs",
        tr("What the service is missing"),
        Some(kit::soon_chip(tr(
            "Listed in docs/TELAS-PEDIDOS-SERVICO.md",
        ))),
    );
    for n in view::needs(kind) {
        let r = hbox(10);
        let id = label(n.id, &["sh-need-id"]);
        id.set_valign(gtk::Align::Start);
        r.append(&id);
        let col = vbox(1);
        col.set_hexpand(true);
        let c = widgets::wrapping(n.command, &["sh-need-cmd"]);
        c.set_selectable(true);
        col.append(&c);
        col.append(&widgets::wrapping(n.what, &["xnote"]));
        r.append(&col);
        body.append(&r);
    }
    card
}

fn page_head(kind: Kind, actions: Option<gtk::Widget>) -> gtk::Box {
    let (head, _t, _s) = kit::page_header(kind.title(), kind.subtitle());
    head.set_hexpand(true);
    head.set_margin_start(8);
    head.set_margin_top(8);
    head.set_margin_bottom(4);
    head.set_margin_end(8);
    if let Some(a) = actions {
        a.set_valign(gtk::Align::Start);
        head.append(&a);
    }
    head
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
        let left: Option<gtk::Box>;
        let mut side: Option<gtk::Box> = None;
        let left_width = 300;
        let mut side_width = 0;

        match kind {
            Kind::Permissions => {
                let (p, body) = list_panel("agents-list", tr("Agents and Flows"), None);
                body.append(&kit::empty_block(
                    "agents-empty",
                    "shield",
                    tr("The agents cannot be listed yet"),
                    tr("The roster of agents and flows comes from kalangod, and the service does not read or write grants yet."),
                ));
                p.set_vexpand(true);
                left = Some(p);

                let see = locked(tr("See what it read"), Btn::Flat, "context list");
                let head = hbox(8);
                let (h, _t, _s) = kit::page_header(tr("Permissions"), tr("Which scopes an agent reads and in which it proposes. This is the only place for grants."));
                h.set_hexpand(true);
                head.append(&h);
                head.append(&see);
                head.set_margin_start(8);
                head.set_margin_top(8);
                head.set_margin_end(8);
                main.append(&head);

                let (sc, sb) = kit::section_card(
                    "perm-scopes",
                    tr("Scopes"),
                    Some(kit::soon_chip(tr("The service does not list grants yet."))),
                );
                let th = hbox(8);
                let l = label(tr("Scope"), &["sh-th"]);
                l.set_hexpand(true);
                th.append(&l);
                for t in [tr("Reads"), tr("Proposes")] {
                    let c = label(t, &["sh-th"]);
                    c.set_size_request(80, -1);
                    th.append(&c);
                }
                sb.append(&th);
                for (name, what) in [
                    (tr("personal"), tr("you")),
                    (
                        tr("space"),
                        tr("a work space: notes and conversations of one area"),
                    ),
                    (tr("agent"), tr("the private memory of one agent")),
                    (tr("shared"), tr("between agents")),
                ] {
                    let r = hbox(8);
                    let col = vbox(0);
                    col.set_hexpand(true);
                    col.append(&label(name, &["t12"]));
                    col.append(&widgets::wrapping(what, &["xnote"]));
                    r.append(&col);
                    for _ in 0..2 {
                        let c = label("—", &["muted"]);
                        c.set_size_request(80, -1);
                        r.append(&c);
                    }
                    sb.append(&r);
                }
                main.append(&sc);

                let two = widgets::flow(300, 10);
                two.set_max_children_per_line(2);
                let (sens, sn) = kit::section_card(
                    "perm-sens",
                    tr("Sensitivities an agent may see"),
                    Some(kit::soon_chip(tr("The service does not list grants yet."))),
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
                    r.append(&label("—", &["muted"]));
                    sn.append(&r);
                }
                sn.append(&widgets::wrapping(
                    tr("secret · passwords and tokens: never kept"),
                    &["xnote"],
                ));
                widgets::flow_add(&two, &sens, 300);
                let (tools, tb) = kit::section_card(
                    "perm-tools",
                    tr("What is a tool and what is only yours"),
                    None,
                );
                tools.set_hexpand(true);
                for (k, v) in [
                    (tr("Read"), tr("observe · tool conhecimento.buscar")),
                    (tr("Propose"), tr("user · goes to the queue")),
                    (
                        tr("Forget"),
                        tr("system · asks for approval with the cascade"),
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
                main.append(&super::forget::banner(
                    Tone::Ok,
                    "check",
                    tr("Applied in the database, not on the screen"),
                    tr("The scope goes in every query (SQL and vector partitions): an agent does not find what is only another agent's."),
                ));
                main.append(&needs_card(kind));
            }
            Kind::Context => {
                let (p, body) = list_panel("tasks-list", tr("Tasks"), None);
                body.append(&kit::empty_block(
                    "tasks-empty",
                    "eye",
                    tr("No context record"),
                    tr("The service does not list the tasks that received context yet. The record is kept 30 days once it exists."),
                ));
                p.set_vexpand(true);
                left = Some(p);

                main.append(&page_head(kind, None));
                let (bc, bb) = kit::section_card(
                    "ctx-budget",
                    tr("Context budget"),
                    Some(kit::soon_chip(tr(
                        "The service does not show the context budget yet.",
                    ))),
                );
                let bar = gtk::ProgressBar::new();
                bar.add_css_class("meter");
                bar.add_css_class("sh-budget");
                bar.set_fraction(0.0);
                bb.append(&bar);
                bb.append(&label(tr("— / — tokens"), &["xnote", "tnum"]));
                main.append(&bc);
                for (name, title) in [
                    ("ctx-fixed", tr("Fixed block · central memory")),
                    ("ctx-task", tr("Task block · with citation")),
                    ("ctx-cut", tr("Cut")),
                ] {
                    let (c, b) = kit::section_card(name, title, None);
                    b.append(&label("—", &["muted"]));
                    main.append(&c);
                }
                main.append(&needs_card(kind));

                let s = vbox(10);
                let (a, ab) = kit::section_card(
                    "ctx-answer",
                    tr("Agent's answer"),
                    Some(kit::soon_chip(tr(
                        "The service does not show the context budget yet.",
                    ))),
                );
                ab.append(&label("—", &["muted"]));
                s.append(&a);
                let (m, mb) = kit::section_card("ctx-engine", tr("Engine"), None);
                mb.append(&engine);
                s.append(&m);
                side = Some(s);
                side_width = 340;
            }
        }

        // the scroller around the main column
        let main_scroll = gtk::ScrolledWindow::new();
        main_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        main_scroll.set_hexpand(true);
        main_scroll.set_vexpand(true);
        main_scroll.set_child(Some(&main));
        if let Some(l) = &left {
            columns.append(l);
        }
        columns.append(&main_scroll);
        if let Some(s) = &side {
            s.set_valign(gtk::Align::Start);
            columns.append(s);
        }
        root.append(&columns);

        let page = Rc::new(ShellPage {
            kind,
            root,
            ctx,
            columns,
            left,
            side,
            left_width,
            side_width,
            engine,
            state: RefCell::new(EngineState::Starting),
        });
        page.render();
        page
    }

    fn render(&self) {
        if self.kind == Kind::Context {
            widgets::clear(&self.engine);
            for (k, v, tone) in view::engine_rows(&self.state.borrow()) {
                let r = hbox(10);
                let kl = label(&k, &["xnote"]);
                kl.set_size_request(80, -1);
                r.append(&kl);
                r.append(&chip(&Chip::new(v, tone)));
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
        let wide = l == Layout::Wide;
        self.columns.set_orientation(if wide {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        if let Some(p) = &self.left {
            p.set_size_request(if wide { self.left_width } else { -1 }, -1);
            p.set_vexpand(wide);
        }
        if let Some(s) = &self.side {
            s.set_size_request(if wide { self.side_width } else { -1 }, -1);
        }
    }

    fn set_state(&self, s: &EngineState) {
        self.state.replace(s.clone());
        self.render();
    }
}
