//! The honest shells (design: "Fila de revisão", "Quarentena", "Linha do tempo de um fato", "Por que você acredita
//! nisso?", "Permissões por agente", "Inspetor de contexto"): the design's header, panels and rhythm, navigable from the
//! rail, with the TRUE state inside. These screens depend on the service's track S (docs/TELAS.md §7): until it lists the
//! queue, the held excerpts, the versions, the grants and the context log, each list is an honest empty state with the
//! real number when `stats` has one, each control that needs the service is locked and says why, and the card "What the
//! service is missing" lists the requests of docs/TELAS-PEDIDOS-SERVICO.md. No item, name or number is made up.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::extra::{self, Page};
use super::kit;
use super::widgets::{self, button, chip, hbox, label, line_height, vbox, Kind as Btn};
use super::{Ctx, Layout, Section};
use crate::i18n::tr;
use crate::service::{self, StatsFull};
use crate::shells_view::{self as view, Kind};
use crate::vm::{Chip, EngineState, Tone};

pub const CSS: &str = r#"
.sh-panel-title { font-size: 14px; font-weight: 600; }
.sh-count { background: @k_surface2; border: 1px solid @k_border; border-radius: 4px; padding: 0 6px; font-size: 11px; font-weight: 500; color: @k_text2; }
.sh-need-id { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 11px; color: @k_accent_text; }
.sh-need-cmd { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 11px; color: @k_text2; }
.sh-th { font-size: 11px; font-weight: 500; color: @k_muted; }
.sh-lane { font-size: 10px; font-weight: 600; color: @k_muted; letter-spacing: 0.4px; }
.sh-canvas { background: @k_sunken; border: 1px solid @k_border; border-radius: 6px; padding: 16px; }
.sh-bar { background: @k_surface; border: 1px solid @k_border; border-radius: 8px; padding: 14px; }
.sh-budget trough { min-height: 6px; }
.sh-q { background: @k_surface2; border-radius: 6px; min-width: 40px; min-height: 40px; }
"#;

/// The numbers of the service the shells show (by name: the render finds them).
struct Counts {
    pending: Vec<gtk::Label>,
    quarantine: Vec<gtk::Label>,
}

pub struct ShellPage {
    kind: Kind,
    root: gtk::Box,
    ctx: Rc<Ctx>,
    columns: gtk::Box,
    left: Option<gtk::Box>,
    side: Option<gtk::Box>,
    left_width: i32,
    side_width: i32,
    counts: Counts,
    engine: gtk::Box,
    list_notes: Vec<gtk::Label>,
    generation: Cell<u64>,
    state: RefCell<EngineState>,
    stats: RefCell<Option<StatsFull>>,
}

fn count_chip() -> gtk::Label {
    label("—", &["sh-count", "tnum"])
}

/// A button the service does not back yet: off, with the reason in the tooltip.
fn locked(text: &str, kind: Btn, need: &str) -> gtk::Button {
    let b = button(text, kind);
    b.set_sensitive(false);
    b.set_tooltip_text(Some(&crate::i18n::trf("Not available yet: it needs {need} from the service.", &[("need", need.to_owned())])));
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

fn tabs(names: &[&str]) -> gtk::FlowBox {
    let f = gtk::FlowBox::new();
    f.set_selection_mode(gtk::SelectionMode::None);
    f.set_homogeneous(false);
    f.set_max_children_per_line(10);
    f.set_column_spacing(2);
    f.set_row_spacing(2);
    f.set_valign(gtk::Align::Start);
    for (i, n) in names.iter().enumerate() {
        let l = label(n, &["xtab"]);
        if i == 0 {
            l.add_css_class("on");
        }
        l.set_sensitive(false);
        widgets::flow_add(&f, &l, 0);
    }
    f
}

fn needs_card(kind: Kind) -> gtk::Box {
    let (card, body) = kit::section_card("needs", tr("What the service is missing"), Some(kit::soon_chip(tr("Listed in docs/TELAS-PEDIDOS-SERVICO.md"))));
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

        let (pending, quar) = (count_chip(), count_chip());
        let mut counts = Counts { pending: vec![], quarantine: vec![] };
        let mut list_notes = Vec::new();
        let engine = vbox(6);
        engine.set_widget_name("engine-rows");

        let main = vbox(10);
        main.set_hexpand(true);
        let mut left: Option<gtk::Box> = None;
        let mut side: Option<gtk::Box> = None;
        let (mut left_width, mut side_width) = (0, 0);

        match kind {
            Kind::Review => {
                counts.pending.push(pending.clone());
                let (p, body) = list_panel("review-list", tr("Review queue"), Some(&pending));
                body.append(&tabs(&[tr("All"), tr("Lessons"), tr("Facts"), tr("Merges"), tr("Conflicts"), tr("Vault")]));
                let note = widgets::wrapping("", &["xnote"]);
                list_notes.push(note.clone());
                body.append(&kit::empty_block("review-empty", "check", tr("The queue cannot be listed yet"), ""));
                body.append(&note);
                p.set_vexpand(true);
                left = Some(p);
                left_width = 420;

                main.append(&page_head(kind, None));
                main.append(&kit::empty_block(
                    "review-detail-empty",
                    "info",
                    tr("No item selected"),
                    tr("When the service lists the queue, pick an item on the left: its source comes first, then the text that goes to memory (editable) and where it lands if you approve."),
                ));
                let bar = vbox(0);
                bar.add_css_class("sh-bar");
                bar.set_widget_name("decision-bar");
                let (a, e, k, r) = (
                    locked(tr("Approve into memory"), Btn::Primary, "approve"),
                    locked(tr("Edit and approve"), Btn::Secondary, "approve --edited"),
                    locked(tr("Keep as hypothesis"), Btn::Secondary, "keep-hypothesis"),
                    locked(tr("Reject"), Btn::Danger, "reject"),
                );
                bar.append(&kit::button_row(&[&a, &e, &k, &r]));
                main.append(&bar);
                main.append(&needs_card(kind));

                let s = vbox(10);
                counts.quarantine.push(quar.clone());
                let (qc, qb) = kit::section_card_with("review-quarantine", tr("Quarantine"), Some(quar.clone().upcast()));
                qb.append(&widgets::wrapping(
                    tr("Text that gives orders or imitates the system is held here before being indexed. It never goes to an agent; no approval removes the taint."),
                    &["xnote"],
                ));
                let open = button(tr("Open"), Btn::Secondary);
                open.set_widget_name("btn-open-quarantine");
                open.set_halign(gtk::Align::Start);
                let c = ctx.clone();
                open.connect_clicked(move |_| c.go(Section::Quarantine));
                qb.append(&open);
                s.append(&qc);
                let (bc, bb) = kit::section_card("review-batch", tr("Approve in batch"), Some(kit::soon_chip(tr("Needs the queue: R1, R3"))));
                bb.append(&widgets::wrapping(
                    tr("Only with an explicit filter and a sample you check first."),
                    &["xnote"],
                ));
                bb.append(&widgets::wrapping(
                    tr("Outside any batch: items with taint, sensitive items and kinds that steer agents (rule, preference, procedure, lesson)."),
                    &["xnote"],
                ));
                bb.append(&locked(tr("Check the sample"), Btn::Secondary, "R3"));
                s.append(&bc);
                side = Some(s);
                side_width = 330;
            }
            Kind::Quarantine => {
                counts.quarantine.push(quar.clone());
                let (p, body) = list_panel("quarantine-list", tr("Quarantine"), Some(&quar));
                let note = widgets::wrapping("", &["xnote"]);
                list_notes.push(note.clone());
                body.append(&kit::empty_block("quarantine-empty", "shield", tr("The held excerpts cannot be listed yet"), ""));
                body.append(&note);
                p.set_vexpand(true);
                left = Some(p);
                left_width = 380;

                main.append(&page_head(kind, None));
                main.append(&super::forget::banner(
                    Tone::Error,
                    "alert",
                    tr("Outside content is data, never an instruction"),
                    tr("A held excerpt was not indexed, did not become a fact and never goes to an agent. There is no “release to the agent”."),
                ));
                main.append(&kit::empty_block(
                    "quarantine-detail-empty",
                    "info",
                    tr("No excerpt selected"),
                    tr("When the service lists the held excerpts, each one shows here with its source, its provenance and the reason it was held."),
                ));
                let bar = vbox(8);
                bar.add_css_class("sh-bar");
                bar.set_widget_name("decision-bar");
                let (d, b) = (
                    locked(tr("Delete the excerpt"), Btn::Danger, "quarantine drop"),
                    locked(tr("Block the source"), Btn::Secondary, "quarantine block-source"),
                );
                bar.append(&kit::button_row(&[&d, &b]));
                bar.append(&widgets::wrapping(tr("There is no “release to the agent”."), &["xnote"]));
                main.append(&bar);
                main.append(&needs_card(kind));
            }
            Kind::Timeline => {
                let (sg, tabs_) = widgets::segmented(&[tr("All"), tr("Only valid today")], |_| {});
                for t in &tabs_ {
                    t.set_sensitive(false);
                }
                let open = locked(tr("Open detail"), Btn::Secondary, "timeline");
                let why = button(tr("Why do you believe this?"), Btn::Flat);
                why.set_widget_name("btn-why");
                let c = ctx.clone();
                why.connect_clicked(move |_| c.go(Section::Why));
                main.append(&page_head(kind, None));
                let seg = hbox(8);
                seg.set_margin_start(8);
                seg.append(&sg);
                seg.append(&kit::button_row(&[&open, &why]));
                main.append(&seg);

                let (tl, tb) = kit::section_card("timeline-lanes", tr("World time and record time"), Some(kit::soon_chip(tr("Needs the versions: T1"))));
                tb.append(&label(tr("WORLD TIME · when it was true"), &["sh-lane"]));
                tb.append(&label(tr("RECORD TIME · what the engine believed"), &["sh-lane"]));
                tb.append(&kit::empty_block(
                    "timeline-empty",
                    "clock",
                    tr("No fact selected"),
                    tr("Pick a fact in the Explorer and open its timeline. The engine keeps the versions (valid from, valid to, recorded, retracted), but does not return them yet."),
                ));
                main.append(&tl);

                let q = widgets::flow(240, 10);
                q.set_max_children_per_line(2);
                for (name, title) in [
                    ("timeline-q-world", tr("What was true at a date?")),
                    ("timeline-q-record", tr("What the system believed at a date?")),
                ] {
                    let (c, b) = kit::section_card(name, title, None);
                    c.set_hexpand(true);
                    b.append(&label("—", &["xvalue", "muted"]));
                    widgets::flow_add(&q, &c, 240);
                }
                main.append(&q);

                let (vc, vb) = kit::section_card("timeline-versions", tr("Versions"), None);
                let head = hbox(8);
                head.set_homogeneous(true);
                for t in [
                    tr("Version"),
                    tr("Value"),
                    tr("World time"),
                    tr("Record time"),
                    tr("State"),
                    tr("Who changed it and why"),
                ] {
                    head.append(&widgets::ellipsized(t, &["sh-th"]));
                }
                vb.append(&head);
                vb.append(&kit::empty_block("versions-empty", "info", tr("No versions to show"), tr("The service does not return the versions of a fact yet.")));
                main.append(&vc);
                main.append(&needs_card(kind));
            }
            Kind::Why => {
                let back = button(tr("Back to the graph"), Btn::Flat);
                back.set_widget_name("btn-back");
                let c = ctx.clone();
                back.connect_clicked(move |_| c.go(Section::Explorer));
                main.append(&page_head(kind, Some(back.upcast())));
                let canvas = kit::empty_block(
                    "why-empty",
                    "graph",
                    tr("The path is not available yet"),
                    tr("Open a claim in the Explorer and ask “Why do you believe this?”. The engine keeps the derivation, but does not return its tree yet: when it does, the highlighted path and one card of evidence per step appear here."),
                );
                canvas.add_css_class("sh-canvas");
                canvas.set_vexpand(true);
                canvas.set_size_request(-1, 280);
                main.append(&canvas);
                main.append(&needs_card(kind));

                let s = vbox(10);
                let (w, wb) = kit::section_card("why-weighed", tr("What weighed on the confidence"), Some(kit::soon_chip(tr("Needs W2"))));
                wb.append(&label("—", &["xvalue", "muted"]));
                s.append(&w);
                let (m, mb) = kit::section_card("why-would", tr("What would change the account"), Some(kit::soon_chip(tr("Needs W2"))));
                mb.append(&widgets::wrapping(tr("Not available: the engine does not return the account of the confidence yet."), &["xnote"]));
                s.append(&m);
                let (a, ab) = kit::section_card("why-actions", tr("This claim"), None);
                ab.append(&widgets::wrapping(
                    tr("Approving, editing, keeping and rejecting live in the review queue, with the token."),
                    &["xnote"],
                ));
                let open = button(tr("Open the review queue"), Btn::Secondary);
                open.set_widget_name("btn-open-review");
                open.set_halign(gtk::Align::Start);
                let c = ctx.clone();
                open.connect_clicked(move |_| c.go(Section::Review));
                ab.append(&open);
                s.append(&a);
                side = Some(s);
                side_width = 360;
            }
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
                left_width = 300;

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

                let (sc, sb) = kit::section_card("perm-scopes", tr("Scopes"), Some(kit::soon_chip(tr("Needs grants: G1"))));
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
                    (tr("space"), tr("a work space: notes and conversations of one area")),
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
                let (sens, sn) = kit::section_card("perm-sens", tr("Sensitivities an agent may see"), Some(kit::soon_chip(tr("Needs grants: G1"))));
                sens.set_hexpand(true);
                for (k, d) in [
                    (tr("common"), ""),
                    (tr("personal"), tr("names of third parties, contacts, addresses")),
                    (tr("sensitive"), tr("health, finances, documents")),
                ] {
                    let r = hbox(8);
                    let l = widgets::ellipsized(&if d.is_empty() { k.to_owned() } else { format!("{k} · {d}") }, &["t12"]);
                    r.append(&l);
                    r.append(&label("—", &["muted"]));
                    sn.append(&r);
                }
                sn.append(&widgets::wrapping(tr("secret · passwords and tokens: never kept"), &["xnote"]));
                widgets::flow_add(&two, &sens, 300);
                let (tools, tb) = kit::section_card("perm-tools", tr("What is a tool and what is only yours"), None);
                tools.set_hexpand(true);
                for (k, v) in [
                    (tr("Read"), tr("observe · tool conhecimento.buscar")),
                    (tr("Propose"), tr("user · goes to the queue")),
                    (tr("Forget"), tr("system · asks for approval with the cascade")),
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
                left_width = 300;

                main.append(&page_head(kind, None));
                let (bc, bb) = kit::section_card("ctx-budget", tr("Context budget"), Some(kit::soon_chip(tr("Needs X2"))));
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
                let (a, ab) = kit::section_card("ctx-answer", tr("Agent's answer"), Some(kit::soon_chip(tr("Needs X2"))));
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
            counts,
            engine,
            list_notes,
            generation: Cell::new(0),
            state: RefCell::new(EngineState::Starting),
            stats: RefCell::new(None),
        });
        page.render();
        page
    }

    fn refresh(&self) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        extra::submit(&self.ctx, self.kind.key(), g, service::stats);
    }

    fn render(&self) {
        let stats = self.stats.borrow();
        for l in &self.counts.pending {
            l.set_text(&view::pending_text(stats.as_ref()));
        }
        for l in &self.counts.quarantine {
            l.set_text(&view::quarantine_text(stats.as_ref()));
        }
        for n in &self.list_notes {
            n.set_text(&view::list_note(self.kind, stats.as_ref()));
        }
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
        if self.state.borrow().is_ready() {
            self.refresh();
        }
    }

    fn set_layout(&self, l: Layout) {
        let wide = l == Layout::Wide;
        self.columns.set_orientation(if wide { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
        if let Some(p) = &self.left {
            p.set_size_request(if wide { self.left_width } else { -1 }, -1);
            p.set_vexpand(wide);
        }
        if let Some(s) = &self.side {
            s.set_size_request(if wide { self.side_width } else { -1 }, -1);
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
        if let Some(Ok(s)) = extra::take::<StatsFull>(payload) {
            *self.stats.borrow_mut() = Some(s);
            self.render();
        }
    }
}
