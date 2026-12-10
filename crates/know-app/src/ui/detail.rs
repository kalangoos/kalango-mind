//! "Detalhe do fato" (docs/TELAS.md §3.1 item 2): one node on a full page. For an assertion: its epistemic state
//! (Registro › Hipótese › Fato › Confirmado) with the confidence meter, the evidences as cards and the actions.
//! For an entity or a note: what it is and the assertions about it (each opens its own detail).
//! The service's `show` carries the validity, the versions, the account of the confidence, the relations and each
//! evidence whole; what it does not carry yet (who reads the fact, "Corrigir") is said as such and requested in
//! docs/TELAS-PEDIDOS-SERVICO.md. "Confirmar" appears only when the service says the token flow can confirm the
//! item (`pode_confirmar`), and runs the protected click of `confirm.rs`; outside content is never offered it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::approve::{Act, Approve};
use super::forget::banner;
use super::kit;
use super::parts;
use super::widgets::{self, button, detach, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::explore::{self, NodeKind, NodeView};
use crate::i18n::{tr, trf};
use crate::vm::Tone;
use crate::worker::{Req, Slot};

enum Loaded {
    Nothing,
    Loading,
    Node(Box<NodeView>),
    Failed(String),
}

pub struct Detail {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    back: Rc<dyn Fn()>,
    layout: Cell<Layout>,
    crumbs: gtk::Box,
    content: gtk::Box,
    loaded: RefCell<Loaded>,
    /// The nodes the person came through (an entity before its assertion), oldest first.
    trail: RefCell<Vec<(String, String)>>,
    generation: Cell<u64>,
    approve: Rc<Approve>,
    wrong: Rc<Act>,
    /// What was asked last (to show it again after a decision).
    current: RefCell<Option<String>>,
    /// The relation rows that show an id, waiting for the node's name (asked with `show`).
    names: RefCell<Vec<(String, gtk::Label)>>,
    name_generation: Cell<u64>,
    /// Narrow: the design keeps Confirmar, Está errado and Esquecer in a bar at the foot, out of the scroll.
    foot: gtk::Box,
    /// The bar that holds `foot`, with the reason of an off "Confirmar" written above the buttons.
    foot_bar: gtk::Box,
    foot_note: gtk::Label,
}

impl Detail {
    pub fn new(ctx: Rc<Ctx>, back: Rc<dyn Fn()>) -> Rc<Detail> {
        let root = vbox(10);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name("detail");
        let crumbs = hbox(6);
        crumbs.set_widget_name("detail-crumbs");
        root.append(&crumbs);
        let content = vbox(12);
        content.set_widget_name("detail-content");
        content.set_margin_end(2);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.set_child(Some(&content));
        root.append(&scroll);
        let foot_bar = vbox(6);
        foot_bar.add_css_class("sh-bar");
        foot_bar.set_widget_name("detail-foot");
        foot_bar.set_visible(false);
        let foot_note = widgets::wrapping("", &["t11", "muted"]);
        foot_note.set_widget_name("detail-foot-note");
        foot_note.set_visible(false);
        foot_bar.append(&foot_note);
        let foot = hbox(8);
        foot.set_homogeneous(true);
        foot_bar.append(&foot);
        root.append(&foot_bar);
        let approve = Approve::new(ctx.clone(), "detail-approve", tr("Confirm"));
        let wrong = Act::new(
            ctx.clone(),
            "detail-wrong",
            tr("It is wrong"),
            tr("Reject for good?"),
            Kind::Secondary,
            crate::queue::reject,
        );
        wrong.button.set_widget_name("btn-wrong");
        let d = Rc::new(Detail {
            root,
            ctx,
            back,
            layout: Cell::new(Layout::Wide),
            crumbs,
            content,
            loaded: RefCell::new(Loaded::Nothing),
            trail: RefCell::new(Vec::new()),
            generation: Cell::new(0),
            approve,
            wrong,
            current: RefCell::new(None),
            names: RefCell::new(Vec::new()),
            name_generation: Cell::new(0),
            foot,
            foot_bar,
            foot_note,
        });
        let w = Rc::downgrade(&d);
        d.ctx.on_answer(
            "detail-names",
            Rc::new(move |generation, payload| {
                let Some(d) = w.upgrade() else { return };
                if generation != d.name_generation.get() {
                    return;
                }
                if let Some(Ok(found)) = crate::ui::extra::take::<Vec<(String, String)>>(payload) {
                    for (target, name) in found {
                        for (t, l) in d.names.borrow().iter() {
                            if *t == target {
                                l.set_text(&name);
                                l.set_tooltip_text(Some(&name));
                            }
                        }
                    }
                }
            }),
        );
        let w = Rc::downgrade(&d);
        d.approve.on_confirmed(move |_, _| {
            if let Some(d) = w.upgrade() {
                d.reopen();
            }
        });
        let w = Rc::downgrade(&d);
        d.wrong.on_done(move |_, r| {
            if let Some(d) = w.upgrade() {
                match r {
                    Ok(()) => {
                        d.ctx
                            .toast(tr("Rejected: nothing was confirmed."), Tone::Ok);
                        d.reopen();
                    }
                    Err(e) => d.ctx.toast(&explore::error_text(&e), Tone::Error),
                }
            }
        });
        d
    }

    /// Asks for the same node again (after a decision changed it).
    fn reopen(self: &Rc<Self>) {
        let target = self.current.borrow().clone();
        if let Some(t) = target {
            let trail = self.trail.borrow().clone();
            self.open(&t, trail);
        }
        self.ctx.refresh();
    }

    pub fn set_layout(self: &Rc<Self>, l: Layout) {
        if self.layout.get() != l {
            self.layout.set(l);
            self.render();
        }
    }

    /// Opens `target`; `trail` are the nodes the person came through.
    pub fn open(self: &Rc<Self>, target: &str, trail: Vec<(String, String)>) {
        *self.trail.borrow_mut() = trail;
        *self.current.borrow_mut() = Some(target.to_owned());
        let g = self.generation.get() + 1;
        self.generation.set(g);
        *self.loaded.borrow_mut() = Loaded::Loading;
        self.render();
        self.ctx.worker.send(Req::Show {
            generation: g,
            slot: Slot::Detail,
            target: target.to_owned(),
        });
    }

    pub fn on_shown(self: &Rc<Self>, generation: u64, result: Result<NodeView, ApiError>) {
        if generation != self.generation.get() {
            return;
        }
        *self.loaded.borrow_mut() = match result {
            Ok(n) => Loaded::Node(Box::new(n)),
            Err(e) => Loaded::Failed(explore::error_text(&e)),
        };
        self.render();
    }

    /// "Back": one step up the trail, or out of the page.
    fn go_back(self: &Rc<Self>) {
        let last = self.trail.borrow_mut().pop();
        match last {
            Some((target, _)) => {
                let rest = self.trail.borrow().clone();
                self.open(&target, rest);
            }
            None => (self.back)(),
        }
    }

    fn render(self: &Rc<Self>) {
        self.render_crumbs();
        // the crumbs head the page; a node's page takes them into its head (the left column when wide)
        detach(&self.crumbs);
        self.root.prepend(&self.crumbs);
        let narrow = self.layout.get() == Layout::Narrow;
        // the design's page sits 2 px in from the content (4 on the right, with the scrollbar's 2) when narrow; when
        // wide the left column keeps its own 4 px and the side column meets the content's right edge
        self.content.set_margin_start(if narrow { 2 } else { 0 });
        self.content.set_margin_end(if narrow { 4 } else { 2 });
        widgets::clear(&self.content);
        widgets::clear(&self.foot);
        self.foot_bar.set_visible(false);
        match &*self.loaded.borrow() {
            Loaded::Nothing => {}
            Loaded::Loading => {
                let (sk, _) = widgets::skeleton(4);
                sk.set_widget_name("detail-loading");
                self.content.append(&sk);
            }
            Loaded::Failed(m) => {
                let b = banner(Tone::Error, "alert", tr("Could not open this item"), m);
                b.set_widget_name("detail-error");
                self.content.append(&b);
            }
            Loaded::Node(n) => self.build(n),
        }
    }

    fn render_crumbs(self: &Rc<Self>) {
        widgets::clear(&self.crumbs);
        let home = gtk::Button::with_label(tr("Explorer"));
        home.add_css_class("link");
        home.set_widget_name("btn-crumb-home");
        let me = Rc::downgrade(self);
        home.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                (me.back)();
            }
        });
        self.crumbs.append(&home);
        for (i, (target, title)) in self.trail.borrow().iter().enumerate() {
            self.crumbs.append(&label("›", &["muted", "t11"]));
            let b = gtk::Button::with_label(&clip(title));
            b.add_css_class("link");
            if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            }
            b.set_widget_name(&format!("btn-crumb-{i}"));
            let me = Rc::downgrade(self);
            let target = target.clone();
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    let rest: Vec<_> = me.trail.borrow().iter().take(i).cloned().collect();
                    me.open(&target, rest);
                }
            });
            self.crumbs.append(&b);
        }
        if let Loaded::Node(n) = &*self.loaded.borrow() {
            self.crumbs.append(&label("›", &["muted", "t11"]));
            self.crumbs
                .append(&widgets::ellipsized(&clip(&n.title), &["t11", "muted"]));
        }
    }

    fn build(self: &Rc<Self>, n: &NodeView) {
        let narrow = self.layout.get() == Layout::Narrow;
        // the head (title, what it says, chips): in the left column when wide, so "Ações" starts at the top right
        let head = vbox(8);
        head.set_widget_name("detail-head");
        // the crumbs over the title, as the design draws them (8 px under the header when narrow; 12 when wide, while
        // "Ações" starts at the top)
        detach(&self.crumbs);
        head.append(&self.crumbs);
        head.set_margin_top(if narrow { 8 } else { 0 });
        let title = widgets::wrapping(&n.title, &["title22"]);
        title.set_widget_name("detail-title");
        title.set_selectable(true);
        head.append(&title);
        let sub = hbox(6);
        sub.set_widget_name("detail-subtitle");
        sub.append(&icon(n.kind.icon(), 13, &["accent-fg"]));
        // an assertion reads "subject — predicate → object" (names arrive with the relations' names)
        let mut named: Vec<(String, gtk::Label)> = Vec::new();
        let subject = n
            .assertion
            .as_ref()
            .and_then(|a| a.relations.iter().find(|r| r.kind == "sujeito"));
        match (subject, n.assertion.as_ref()) {
            (Some(subj), Some(a)) => {
                let sl = shrinking(
                    &crate::fact_view::node_name(a, &subj.target),
                    &["t12", "semibold"],
                );
                if let Some(id) = crate::fact_view::openable(&subj.target) {
                    named.push((id.to_owned(), sl.clone()));
                }
                sub.append(&sl);
                let object = a.relations.iter().find(|r| r.kind == "objeto");
                if let Some(p) = &a.predicate {
                    // the arrow only when there is something for it to point at
                    let words = crate::fact_view::predicate_label(p);
                    sub.append(&shrinking(
                        &if object.is_some() {
                            format!("— {words} →")
                        } else {
                            format!("— {words}")
                        },
                        &["t12", "muted", "mono"],
                    ));
                }
                if let Some(obj) = object {
                    let ol = shrinking(
                        &crate::fact_view::node_name(a, &obj.target),
                        &["t12", "semibold"],
                    );
                    if let Some(id) = crate::fact_view::openable(&obj.target) {
                        named.push((id.to_owned(), ol.clone()));
                    }
                    sub.append(&ol);
                }
            }
            _ => sub.append(&shrinking(&n.subtitle(), &["t12", "muted"])),
        }
        head.append(&sub);
        let chips = explore::chips(n);
        if !chips.is_empty() {
            // packed 6 px apart, as the design's "selos" (a FlowBox would spread them over columns)
            let row = super::browse::wrap_row(6, 6);
            row.set_widget_name("detail-chips");
            for c in &chips {
                row.append(&widgets::chip(c));
            }
            head.append(&row);
        }
        if n.tainted() {
            let (t, x) = explore::taint_notice(&n.taint_kinds());
            let b = banner(Tone::Error, "alert", &t, &x);
            b.set_widget_name("taint-notice");
            head.append(&b);
        }

        let main = vbox(12);
        widgets::clear(&self.foot);
        self.foot_bar.set_visible(narrow && n.assertion.is_some());
        self.foot_note.set_visible(false);
        main.set_hexpand(true);
        if !narrow {
            main.set_margin_start(4);
            main.set_margin_top(12);
        }
        if narrow {
            self.content.append(&head);
        } else {
            main.append(&head);
        }
        let side = vbox(12);
        side.set_hexpand(narrow);
        side.append(&self.actions_card(n));
        if let Some(a) = &n.assertion {
            if narrow {
                // one under the other, each its own height (a FlowBox measures them at a narrower width)
                main.append(&self.state_card(a));
                main.append(&self.validity_card(a));
            } else {
                // two cards side by side, sharing the width, 10 px apart as in the design
                let top = widgets::flow(320, 10);
                top.set_max_children_per_line(2);
                widgets::flow_add(&top, &self.state_card(a), 320);
                widgets::flow_add(&top, &self.validity_card(a), 320);
                main.append(&top);
            }
            main.append(&self.evidence_section(a));
            main.append(&self.relations_card(a));
            // after the relations card (it starts the list of names over)
            self.names.borrow_mut().extend(named);
            self.ask_names();
            side.append(&account_card(a));
            side.append(&readers_card());
        } else {
            main.append(&self.about_card(n));
            main.append(&self.assertions_section(n));
        }
        // wide: "Ações" beside the facts at the design's 360 px, narrower when the page is short of room, and under
        // them when even that does not fit
        let columns = if narrow {
            let c = vbox(12);
            c.append(&main);
            c.append(&side);
            c
        } else {
            parts::side_by_side(&main, &side, SIDE_WIDTH, SIDE_FLOOR, 16)
        };
        self.content.append(&columns);
        self.ctx.anims.fade_in(&columns);
    }

    fn card(title: &str) -> (gtk::Box, gtk::Box) {
        let card = vbox(10);
        card.add_css_class("card");
        card.append(&kit::caps(title));
        let body = vbox(8);
        card.append(&body);
        (card, body)
    }

    /// "Estado epistêmico": the big label, what it means, the chain and the meter.
    fn state_card(&self, a: &explore::AssertionView) -> gtk::Box {
        let (card, body) = Self::card(tr("Epistemic state"));
        card.set_widget_name("state-card");
        card.set_hexpand(true);
        // the design's box: the state's icon in a 36 px ring, its name (15 px) and what it means
        let tone = a.status.tone().class();
        let head = hbox(10);
        head.add_css_class("state-box");
        head.add_css_class("state-hero");
        head.add_css_class(tone);
        let ring = hbox(0);
        ring.add_css_class("state-ring");
        ring.add_css_class(&format!("{tone}-fg"));
        ring.set_homogeneous(true);
        ring.set_valign(gtk::Align::Center);
        ring.append(&widgets::centered(icon(a.status.icon(), 13, &[])));
        head.append(&ring);
        let words = vbox(2);
        words.set_valign(gtk::Align::Center);
        words.set_hexpand(true);
        let l = label(&a.status.label(), &["t15", "semibold"]);
        l.set_widget_name("state-label");
        words.append(&l);
        words.append(&widgets::wrapping(
            &a.status.explanation(),
            &["t12", "muted"],
        ));
        head.append(&words);
        body.append(&head);
        body.append(&parts::chain(&a.status));
        // a line between the ladder and the meter, 10 px from each (the card's 8 and 2 of margin)
        let line = hbox(0);
        line.add_css_class("xdivider");
        line.set_margin_top(2);
        line.set_margin_bottom(2);
        body.append(&line);
        let meter = parts::meter(&a.status, a.confidence);
        body.append(&meter);
        let note = match (&a.confirmed_by, &a.confirmed_at) {
            (Some(who), Some(at)) => trf(
                "Confirmed by {who} on {date}.",
                &[("who", confirmer(who)), ("date", crate::dates::short(at))],
            ),
            _ => tr(
                "Calculated by the service; the account is in “How the confidence was calculated”.",
            )
            .to_owned(),
        };
        // the design's meter holds its note: 5 px under the marks
        meter.append(&widgets::wrapping(&note, &["t11", "muted"]));
        card
    }

    /// "Validade no tempo": world time and record time, and the way to the timeline.
    fn validity_card(self: &Rc<Self>, a: &explore::AssertionView) -> gtk::Box {
        let (card, body) = Self::card(tr("Validity in time"));
        card.set_widget_name("validity-card");
        card.set_hexpand(true);
        let v = a.validity.clone().unwrap_or_default();
        let spans = vbox(4);
        for (name, text) in [
            (
                tr("World time"),
                crate::fact_view::span(v.world_from.as_deref(), v.world_to.as_deref()),
            ),
            (
                tr("Record time"),
                crate::fact_view::span(v.record_from.as_deref(), v.record_to.as_deref()),
            ),
        ] {
            let p = hbox(6);
            p.append(&label(name, &["xnote"]));
            p.append(&label(&text, &["t12", "tnum"]));
            spans.append(&p);
        }
        body.append(&spans);
        // the same two lanes as the timeline, with today marked
        let now = gtk::glib::DateTime::now_utc()
            .map(|d| d.to_unix())
            .unwrap_or_default();
        let lanes = crate::fact_view::lanes(a, now);
        body.append(&super::fact::lanes_widget(
            &lanes,
            false,
            lanes.at(now),
            tr("today"),
            None,
        ));
        let open = button(tr("Open the timeline"), Kind::Secondary);
        open.set_widget_name("btn-timeline");
        open.set_halign(gtk::Align::Start);
        let ctx = self.ctx.clone();
        let id = a.id.clone();
        open.connect_clicked(move |_| ctx.open_fact(super::Section::Timeline, &id));
        body.append(&open);
        card
    }

    /// "Evidências": the design's bare section (a title over the evidence cards, no frame of its own).
    fn evidence_section(&self, a: &explore::AssertionView) -> gtk::Box {
        let n = a.evidence_detail.len().max(a.evidence.len());
        let card = vbox(8);
        card.append(&kit::caps(&trf("Evidence · {n}", &[("n", n.to_string())])));
        let body = vbox(8);
        card.append(&body);
        card.set_widget_name("evidence-section");
        if n == 0 {
            body.append(&widgets::wrapping(
                tr("This assertion lists no evidence."),
                &["t12", "muted"],
            ));
        } else {
            // the design's three across at full width, fewer as the page narrows
            let flow = widgets::flow(EVIDENCE_MIN, 10);
            flow.set_max_children_per_line(3);
            if a.evidence_detail.is_empty() {
                for (i, e) in a.evidence.iter().enumerate() {
                    widgets::flow_add(&flow, &parts::evidence_card(i, e), EVIDENCE_MIN);
                }
            } else {
                for (i, e) in a.evidence_detail.iter().enumerate() {
                    widgets::flow_add(&flow, &parts::evidence_detail_card(i, e), EVIDENCE_MIN);
                }
            }
            body.append(&flow);
        }
        card
    }

    /// "Relações": subject, what it replaced, what replaced it, what it derives from and what it gave rise to.
    /// Asks the names of the nodes the relations point to (entities and assertions `show` opens); until the answer
    /// comes the rows say what kind of node it is, never its id.
    fn ask_names(&self) {
        let targets: Vec<String> = self
            .names
            .borrow()
            .iter()
            .map(|(t, _)| t.clone())
            .filter(|t| t.starts_with("ent-") || t.starts_with("asr-"))
            .collect::<std::collections::BTreeSet<String>>()
            .into_iter()
            .collect();
        if targets.is_empty() {
            return;
        }
        let g = self.name_generation.get() + 1;
        self.name_generation.set(g);
        crate::ui::extra::submit(&self.ctx, "detail-names", g, move |sock| {
            let mut found = Vec::new();
            for t in targets {
                if let Ok(n) = crate::api::show(sock, &t) {
                    found.push((t, n.title));
                }
            }
            Ok(found)
        });
    }

    fn relations_card(self: &Rc<Self>, a: &explore::AssertionView) -> gtk::Box {
        self.names.borrow_mut().clear();
        let (card, body) = Self::card(&trf(
            "Relations · {n}",
            &[("n", a.relations.len().to_string())],
        ));
        card.set_widget_name("relations-card");
        if a.relations.is_empty() {
            body.append(&widgets::wrapping(tr("No relation."), &["t12", "muted"]));
        }
        let trail: Vec<(String, String)> = self
            .trail
            .borrow()
            .iter()
            .cloned()
            .chain(std::iter::once((a.id.clone(), a.text.clone())))
            .collect();
        for (i, r) in a.relations.iter().enumerate() {
            let b = gtk::Button::new();
            b.add_css_class("arow");
            b.set_widget_name(&format!("relation-{i}"));
            let row = hbox(12);
            let k = label(&crate::fact_view::relation_label(&r.kind), &["kv-key"]);
            k.set_size_request(110, -1);
            row.append(&k);
            let col = vbox(4);
            col.set_hexpand(true);
            let shown = r
                .text
                .clone()
                .unwrap_or_else(|| crate::fact_view::node_name(a, &r.target));
            let name = widgets::wrapping(&shown, &["t12", "medium"]);
            if let (None, Some(id)) = (&r.text, crate::fact_view::openable(&r.target)) {
                self.names.borrow_mut().push((id.to_owned(), name.clone()));
            }
            col.append(&name);
            let meta = hbox(6);
            if let Some(s) = &r.status {
                meta.append(&widgets::chip(&crate::vm::Chip::new(s.label(), s.tone())));
            }
            if let (Some(c), false) = (r.confidence, r.status == Some(explore::Status::Confirmed)) {
                meta.append(&label(&explore::meter(c).1, &["tnum", "t11", "warn-fg"]));
            }
            for k in &r.taint {
                meta.append(&widgets::chip(&crate::vm::Chip::new(
                    trf(
                        "taint: {kind}",
                        &[("kind", crate::explore::taint_kind_label(k))],
                    ),
                    Tone::Error,
                )));
            }
            if meta.first_child().is_some() {
                col.append(&meta);
            }
            row.append(&col);
            let openable = crate::fact_view::openable(&r.target);
            let target = openable.unwrap_or(&r.target).to_owned();
            if openable.is_some() {
                row.append(&icon("right", 12, &["muted"]));
            } else {
                // `document:N` does not open with `show` yet (request N3): readable, not clickable
                b.set_can_target(false);
                b.set_focusable(false);
            }
            b.set_child(Some(&row));
            let me = Rc::downgrade(self);
            let trail = trail.clone();
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.open(&target, trail.clone());
                }
            });
            body.append(&b);
        }
        card
    }

    fn about_card(&self, n: &NodeView) -> gtk::Box {
        let (card, body) = Self::card(match n.kind {
            NodeKind::Note => tr("The note"),
            NodeKind::Excerpt => tr("The excerpt"),
            _ => tr("The entity"),
        });
        card.set_widget_name("about-card");
        if let Some((text, origin)) = &n.summary {
            let t = widgets::wrapping(text, &["t12"]);
            t.set_selectable(true);
            body.append(&t);
            if origin == "modelo" {
                body.append(&widgets::chip(&crate::vm::Chip::new(
                    tr("written by the model · hypothesis"),
                    Tone::Warn,
                )));
            }
        }
        if let Some(p) = &n.provenance {
            body.append(&parts::kv(tr("Provenance"), &explore::provenance_label(p)));
        }
        if !n.type_word.is_empty() {
            body.append(&parts::kv(
                tr("Type"),
                &crate::explore::kind_label(&n.type_word),
            ));
        }
        if !n.aliases.is_empty() {
            body.append(&parts::kv(tr("Also called"), &n.aliases.join(" · ")));
        }
        if n.kind == NodeKind::Note {
            body.append(&parts::kv(tr("Path"), &n.target));
        }
        card
    }

    fn assertions_section(self: &Rc<Self>, n: &NodeView) -> gtk::Box {
        let (card, body) = Self::card(&n.assertions_heading());
        card.set_widget_name("assertions-section");
        if n.assertions.is_empty() {
            body.append(&widgets::wrapping(
                tr("Nothing is asserted about this yet."),
                &["t12", "muted"],
            ));
        }
        let trail: Vec<(String, String)> = self
            .trail
            .borrow()
            .iter()
            .cloned()
            .chain(std::iter::once((n.target.clone(), n.title.clone())))
            .collect();
        for (i, a) in n.assertions.iter().enumerate() {
            let me = Rc::downgrade(self);
            let trail = trail.clone();
            body.append(&parts::assertion_row(
                i,
                a,
                Rc::new(move |id| {
                    if let Some(me) = me.upgrade() {
                        me.open(&id, trail.clone());
                    }
                }),
            ));
        }
        card
    }

    fn actions_card(self: &Rc<Self>, n: &NodeView) -> gtk::Box {
        let (card, body) = Self::card(tr("Actions"));
        card.set_widget_name("actions-card");
        // narrow: the three main buttons go to the foot bar; their reasons stay written here
        let narrow = self.layout.get() == Layout::Narrow && n.assertion.is_some();
        let forget = button(tr("Forget…"), Kind::Danger);
        forget.set_widget_name("btn-forget-node");
        let (target, name) = (n.target.clone(), n.title.clone());
        let ctx = self.ctx.clone();
        forget.connect_clicked(move |_| ctx.forget_target(&target, &name));
        if let Some(a) = &n.assertion {
            // only what the service allows: a pending fact the person typed, without outside content
            let allowed = crate::queue::fact_approval(a);
            // always there, as in the design: off with the reason written under it when it cannot be used
            self.approve.button.set_hexpand(true);
            detach(&self.approve.button);
            detach(&self.approve.status);
            if narrow {
                self.foot.append(&self.approve.button);
            } else {
                body.append(&self.approve.button);
            }
            body.append(&widgets::wrapping(
                match &allowed {
                    Ok(()) => tr("It becomes “confirmed by you”. The key is read at the click and used once."),
                    Err(why) => why,
                },
                &["t11", "muted"],
            ));
            // narrow: the reason of an off "Confirmar" stays next to it in the bar, not only far down the scroll
            if narrow {
                if let Err(why) = &allowed {
                    self.foot_note.set_text(why);
                    self.foot_note.set_visible(true);
                }
            }
            // the answer of "Confirmar" ("Sem chave…", "Pedir uma chave nova", "Uma chave nova está pronta") sits by
            // the button: in the foot bar when narrow (above the buttons, never down the scroll out of sight)
            if narrow {
                self.foot_bar
                    .insert_child_after(&self.approve.status, Some(&self.foot_note));
            } else {
                body.append(&self.approve.status);
            }
            self.approve.set_review(a.review.as_deref(), allowed);
            let two = hbox(8);
            two.set_homogeneous(true);
            let fix = button(tr("Correct…"), Kind::Secondary);
            fix.set_sensitive(false);
            fix.set_tooltip_text(Some(tr(
                "Not available yet: the service does not take a correction.",
            )));
            two.append(&fix);
            detach(&self.wrong.button);
            if narrow {
                self.foot.append(&self.wrong.button);
            } else {
                two.append(&self.wrong.button);
            }
            let wrong_ok = match &a.review {
                Some(_) if a.status != explore::Status::Confirmed => Ok(()),
                _ => Err(tr(
                    "Not available yet: the service rejects only what waits in the queue.",
                )
                .to_owned()),
            };
            let wrong_off = wrong_ok.clone().err();
            self.wrong.set_target(a.review.as_deref(), wrong_ok);
            body.append(&two);
            // the reasons of the buttons that are off, written (not only in a tooltip)
            let mut off =
                tr("“Correct…” is not available yet: the service does not take a correction.")
                    .to_owned();
            off.push(' ');
            off.push_str(&match wrong_off {
                Some(why) => trf("“It is wrong”: {why}", &[("why", crate::vm::lower_first(&why))]),
                None => tr("“It is wrong” rejects the pending item: it leaves what holds today and stays in the history.").to_owned(),
            });
            body.append(&widgets::wrapping(&off, &["t11", "muted"]));
        }
        let why = button(
            tr("Why do you believe this?"),
            if n.assertion.is_some() {
                Kind::Secondary
            } else {
                Kind::Primary
            },
        );
        why.set_widget_name("btn-why");
        let fact = n
            .assertion
            .as_ref()
            .map(|a| a.id.clone())
            .or_else(|| n.assertions.first().map(|a| a.id.clone()));
        why.set_sensitive(fact.is_some());
        let ctx_why = self.ctx.clone();
        why.connect_clicked(move |_| {
            if let Some(f) = &fact {
                ctx_why.open_fact(super::Section::Why, f);
            }
        });
        body.append(&why);
        if narrow {
            self.foot.append(&forget);
        } else {
            body.append(&forget);
        }
        body.append(&widgets::wrapping(
            tr("Erases from the disk this item, its evidence and what derived only from it. You see the list before anything goes."),
            &["t11", "muted"],
        ));
        let back = button(tr("Back"), Kind::Flat);
        back.set_widget_name("btn-back");
        let me = Rc::downgrade(self);
        back.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.go_back();
            }
        });
        body.append(&back);
        card
    }
}

/// "Como a confiança foi calculada": the service's own account, source by source.
fn account_card(a: &explore::AssertionView) -> gtk::Box {
    let (card, body) = Detail::card(tr("How the confidence was calculated"));
    card.set_widget_name("account-card");
    let Some(acc) = &a.account else {
        body.append(&widgets::wrapping(
            tr("The service did not send the account."),
            &["t12", "muted"],
        ));
        return card;
    };
    if a.status == explore::Status::Confirmed {
        body.append(&widgets::wrapping(
            tr("Confirmed by you: your action is the premise, not a sum of sources. It has no number."),
            &["t12"],
        ));
        return card;
    }
    body.append(&label(
        tr("weight = prior(provenance) × support × decay"),
        &["mono", "t11", "muted"],
    ));
    for s in &acc.sources {
        body.append(&crate::ui::fact::account_row(s));
    }
    if acc.sources.is_empty() {
        // nothing to multiply: no "0,00" lines, the sentence says it
        body.append(&widgets::wrapping(
            tr("No source with a weight yet: the number appears when evidence arrives."),
            &["t12", "muted"],
        ));
        return card;
    }
    let total = hbox(8);
    let l = widgets::wrapping(tr("independent sources"), &["t12"]);
    total.append(&l);
    total.append(&label(
        &crate::fact_view::product_text(acc),
        &["mono", "t11", "muted"],
    ));
    total.append(&label(
        &explore::meter(acc.independent).1,
        &["mono", "t12", "semibold"],
    ));
    body.append(&total);
    if acc.contradiction > 0.0 {
        body.append(&parts::kv(
            tr("Contradiction"),
            &explore::meter(acc.contradiction).1,
        ));
    }
    let v = hbox(8);
    v.append(&widgets::wrapping(tr("confidence"), &["t12"]));
    v.append(&label(
        &explore::meter(acc.value).1,
        &["mono", "t13", "semibold", "warn-fg"],
    ));
    body.append(&v);
    if !acc.matches {
        body.append(&widgets::wrapping(
            tr("The stored number differs from the account: the service will recalculate it."),
            &["t11", "warn-fg"],
        ));
    }
    let f = widgets::wrapping(&explore::formula_text(&acc.formula), &["t11", "muted"]);
    f.set_selectable(true);
    body.append(&f);
    card
}

/// "Quem lê este fato": the service does not say yet (request 12).
fn readers_card() -> gtk::Box {
    let (card, body) = kit::section_card(
        "readers-card",
        tr("Who reads this fact"),
        Some(kit::soon_chip(tr(
            "The service does not say yet which agents read a fact (request 12).",
        ))),
    );
    body.append(&widgets::wrapping(tr("Which agents read this fact appears here when the service says it. Change it in Permissions."), &["t11", "muted"]));
    card
}

/// The side column's width in the wide design, and how far it narrows before it goes under the main one.
const SIDE_WIDTH: i32 = 360;
/// The narrowest evidence card (the design's three across at full width).
const EVIDENCE_MIN: i32 = 340;
const SIDE_FLOOR: i32 = 300;

/// A one-line label that ellipsizes instead of widening its row (its natural width is still the whole text).
fn shrinking(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_tooltip_text(Some(text));
    l
}

/// A long title in a breadcrumb.
fn clip(s: &str) -> String {
    if s.chars().count() > 40 {
        let cut: String = s.chars().take(40).collect();
        format!("{cut}…")
    } else {
        s.to_owned()
    }
}

/// Who confirmed, in words: the service records the person as `pessoa`, which on screen is “you”.
fn confirmer(who: &str) -> String {
    match who {
        "pessoa" => tr("you").to_owned(),
        other => crate::explore::shown(other),
    }
}
