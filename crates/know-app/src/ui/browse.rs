//! The Explorador with data (docs/TELAS.md §3.1 item 1): results list on the left, the Lista / Grafo tabs in the
//! middle and the node inspector on the right (stacked on a narrow window: tabs on top, inspector below).
//! The graph is another slice: its tab says so. Every call goes through the worker with a generation, so an old
//! answer never replaces a newer one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::forget::banner;
use super::parts;
use super::widgets::{self, button, chip, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::explore::{self, NodeView, ResultRow, RowKind, SearchPhase, SEARCH_LIMIT};
use crate::i18n::tr;
use crate::vm::{Chip, Tone};
use crate::worker::{Req, Slot};

/// Below this window width the list column gives way (the cards of the middle tab carry the same rows).
/// The nodes a person came through to reach a detail page (id, title), oldest first.
pub type Trail = Vec<(String, String)>;
/// Opens the detail page of a target.
pub type OpenDetail = Rc<dyn Fn(String, Trail)>;

const COMPACT_BELOW: i32 = 1000;

enum Inspected {
    Nothing,
    Loading,
    Node(Box<NodeView>),
    Failed(String),
}

pub struct Browse {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    open_detail: OpenDetail,
    layout: Cell<Layout>,
    width: Cell<i32>,
    list_col: gtk::Box,
    list_count: gtk::Label,
    list_order: gtk::Label,
    list: gtk::Box,
    center: gtk::Box,
    cards: gtk::Box,
    footer: gtk::Label,
    inspector_col: gtk::Box,
    inspector: gtk::Box,
    /// The actions stay under the scroll (the design's "rodapé"), so they are always in reach.
    inspector_foot: gtk::Box,
    phase: RefCell<SearchPhase>,
    rows: RefCell<Vec<ResultRow>>,
    selected: RefCell<Option<String>>,
    inspected: RefCell<Inspected>,
    search_gen: Cell<u64>,
    show_gen: Cell<u64>,
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::new();
    s.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    s.set_hexpand(true);
    s.set_vexpand(true);
    s.set_child(Some(child));
    s
}

/// A centred message block (icon, title, text), the shape of the design's state pages at panel size.
fn state_block(ic: &'static str, tone: Tone, title: &str, text: &str) -> gtk::Box {
    let b = vbox(8);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    b.set_margin_top(24);
    b.set_margin_bottom(24);
    b.set_margin_start(16);
    b.set_margin_end(16);
    b.set_widget_name("panel-state");
    let i = icon(ic, 40, &[&format!("{}-fg", tone.class())]);
    i.set_halign(gtk::Align::Center);
    b.append(&i);
    let t = widgets::wrapping(title, &["state-title"]);
    t.set_justify(gtk::Justification::Center);
    t.set_xalign(0.5);
    b.append(&t);
    let x = widgets::wrapping(text, &["state-text"]);
    x.set_justify(gtk::Justification::Center);
    x.set_xalign(0.5);
    b.append(&x);
    b
}

impl Browse {
    pub fn new(ctx: Rc<Ctx>, open_detail: OpenDetail) -> Rc<Browse> {
        let root = hbox(10);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name("browse");

        // left: "Resultados"
        let list_col = vbox(0);
        list_col.add_css_class("panel");
        list_col.set_widget_name("results-panel");
        list_col.set_size_request(272, -1);
        list_col.set_hexpand(false);
        let head = hbox(8);
        head.add_css_class("panel-header");
        head.append(&label(tr("Results"), &["panel-title"]));
        let list_count = label("", &["num-pill"]);
        list_count.set_widget_name("results-count");
        head.append(&list_count);
        head.append(&widgets::spacer());
        let list_order = label("", &["t11", "muted"]);
        head.append(&list_order);
        list_col.append(&head);
        let list = vbox(0);
        list.set_widget_name("results-list");
        list_col.append(&scrolled(&list));

        // middle: Lista / Grafo
        let center = vbox(8);
        center.set_hexpand(true);
        center.set_widget_name("center");
        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        let cards = vbox(8);
        cards.set_widget_name("result-cards");
        cards.set_margin_end(2);
        let footer = widgets::wrapping("", &["t11", "muted"]);
        footer.set_widget_name("results-footer");
        let list_page = vbox(8);
        list_page.append(&cards);
        list_page.append(&footer);
        stack.add_named(&scrolled(&list_page), Some("list"));
        let graph = vbox(0);
        graph.add_css_class("state-area");
        graph.set_widget_name("graph-tab");
        graph.set_vexpand(true);
        graph.append(&state_block(
            "graph-big",
            Tone::Accent,
            tr("The graph arrives in the next version of this screen"),
            tr("For now the list and the inspector show what the graph will: the nodes, their assertions and where each one came from."),
        ));
        stack.add_named(&graph, Some("graph"));

        let stack_for_tabs = stack.clone();
        let (tabs_box, tabs) = widgets::segmented(&[tr("List"), tr("Graph")], move |i| {
            stack_for_tabs.set_visible_child_name(if i == 0 { "list" } else { "graph" });
        });
        tabs[0].set_widget_name("tab-list");
        tabs[1].set_widget_name("tab-graph");
        tabs_box.set_halign(gtk::Align::Start);
        center.append(&tabs_box);
        center.append(&stack);

        // right: the inspector
        let inspector_col = vbox(0);
        inspector_col.add_css_class("panel");
        inspector_col.set_widget_name("inspector-panel");
        inspector_col.set_size_request(360, -1);
        inspector_col.set_hexpand(false);
        let inspector = vbox(12);
        inspector.add_css_class("panel-body");
        inspector.set_widget_name("inspector");
        inspector_col.append(&scrolled(&inspector));
        let inspector_foot = vbox(8);
        inspector_foot.add_css_class("inspector-foot");
        inspector_foot.set_widget_name("inspector-foot");
        inspector_col.append(&inspector_foot);

        root.append(&list_col);
        root.append(&center);
        root.append(&inspector_col);

        let me = Rc::new(Browse {
            root,
            ctx,
            open_detail,
            layout: Cell::new(Layout::Wide),
            width: Cell::new(i32::MAX),
            list_col,
            list_count,
            list_order,
            list,
            center,
            cards,
            footer,
            inspector_col,
            inspector,
            inspector_foot,
            phase: RefCell::new(SearchPhase::Idle),
            rows: RefCell::new(Vec::new()),
            selected: RefCell::new(None),
            inspected: RefCell::new(Inspected::Nothing),
            search_gen: Cell::new(0),
            show_gen: Cell::new(0),
        });
        me.render_results();
        me.render_inspector();
        me.set_layout(Layout::Wide);
        me
    }

    pub fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        let narrow = l == Layout::Narrow;
        self.root.set_orientation(if narrow {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        });
        self.list_col
            .set_visible(!narrow && self.width.get() >= COMPACT_BELOW);
        self.inspector_col.set_hexpand(narrow);
        self.list_col.set_hexpand(false);
        self.inspector_col.set_vexpand(narrow);
        self.inspector_col
            .set_size_request(if narrow { -1 } else { 360 }, -1);
        self.center.set_vexpand(true);
        self.center
            .set_size_request(-1, if narrow { 190 } else { -1 });
    }

    pub fn set_width(&self, width: i32) {
        self.width.set(width);
        self.set_layout(self.layout.get());
    }

    // ---- search

    /// The header field changed (already debounced): a new generation, and the old answer is dropped on arrival.
    pub fn search(self: &Rc<Self>, text: &str) {
        let query = text.trim().to_owned();
        let g = self.search_gen.get() + 1;
        self.search_gen.set(g);
        if query.is_empty() {
            *self.phase.borrow_mut() = SearchPhase::Idle;
            self.rows.borrow_mut().clear();
            self.render_results();
            return;
        }
        *self.phase.borrow_mut() = SearchPhase::Loading {
            query: query.clone(),
        };
        self.render_results();
        self.ctx.worker.send(Req::Search {
            generation: g,
            query,
            limit: SEARCH_LIMIT,
        });
    }

    pub fn on_searched(
        self: &Rc<Self>,
        generation: u64,
        query: &str,
        result: Result<explore::SearchAnswer, ApiError>,
    ) {
        if generation != self.search_gen.get() {
            return;
        }
        let phase = SearchPhase::from_answer(query, result);
        if let SearchPhase::Done { rows, .. } = &phase {
            *self.rows.borrow_mut() = rows.clone();
        } else {
            self.rows.borrow_mut().clear();
        }
        *self.phase.borrow_mut() = phase;
        // keep the selection when its row is still there; otherwise open the first row that can be opened
        let keep = self.selected.borrow().as_ref().is_some_and(|t| {
            self.rows
                .borrow()
                .iter()
                .any(|r| r.target.as_ref() == Some(t))
        });
        let first = self.rows.borrow().iter().find_map(|r| r.target.clone());
        self.render_results();
        if !keep {
            match first {
                Some(t) => self.select(&t),
                None => self.clear_selection(),
            }
        }
    }

    fn clear_selection(self: &Rc<Self>) {
        *self.selected.borrow_mut() = None;
        // an answer for the old selection must not come back
        self.show_gen.set(self.show_gen.get() + 1);
        *self.inspected.borrow_mut() = Inspected::Nothing;
        self.render_inspector();
    }

    // ---- selection and inspector

    pub fn select(self: &Rc<Self>, target: &str) {
        *self.selected.borrow_mut() = Some(target.to_owned());
        let g = self.show_gen.get() + 1;
        self.show_gen.set(g);
        *self.inspected.borrow_mut() = Inspected::Loading;
        self.render_results();
        self.render_inspector();
        self.ctx.worker.send(Req::Show {
            generation: g,
            slot: Slot::Inspector,
            target: target.to_owned(),
        });
    }

    pub fn on_shown(self: &Rc<Self>, generation: u64, result: Result<NodeView, ApiError>) {
        if generation != self.show_gen.get() {
            return;
        }
        *self.inspected.borrow_mut() = match result {
            Ok(n) => Inspected::Node(Box::new(n)),
            Err(e) => Inspected::Failed(explore::error_text(&e)),
        };
        self.render_inspector();
    }

    fn render_inspector(self: &Rc<Self>) {
        widgets::clear(&self.inspector);
        widgets::clear(&self.inspector_foot);
        match &*self.inspected.borrow() {
            Inspected::Nothing => self.inspector.append(&state_block(
                "graph-big",
                Tone::Muted,
                tr("Select a result"),
                tr("The summary, the assertions and where each one came from show here."),
            )),
            Inspected::Loading => {
                let (sk, _) = widgets::skeleton(3);
                sk.set_widget_name("inspector-loading");
                self.inspector.append(&sk);
            }
            Inspected::Failed(m) => self.inspector.append(&state_block(
                "alert-big",
                Tone::Error,
                tr("Could not open this item"),
                m,
            )),
            Inspected::Node(n) => self.build_node(n),
        }
    }

    fn build_node(self: &Rc<Self>, n: &NodeView) {
        let head = hbox(10);
        let tile = hbox(0);
        tile.add_css_class("kind-tile");
        tile.set_homogeneous(true);
        tile.set_valign(gtk::Align::Start);
        tile.append(&widgets::centered(icon(n.kind.icon(), 16, &["accent-fg"])));
        head.append(&tile);
        let col = vbox(2);
        col.set_hexpand(true);
        let title = widgets::wrapping(&n.title, &["t13", "semibold"]);
        title.set_widget_name("inspector-title");
        title.set_selectable(true);
        col.append(&title);
        col.append(&widgets::wrapping(&n.subtitle(), &["t11", "muted"]));
        head.append(&col);
        self.inspector.append(&head);

        let chips = explore::chips(n);
        if !chips.is_empty() {
            self.inspector.append(&parts::chips_row(&chips));
        }
        if n.tainted() {
            let (t, x) = explore::taint_notice(&n.taint_kinds());
            let b = banner(Tone::Error, "alert", &t, &x);
            b.set_widget_name("taint-notice");
            self.inspector.append(&b);
        }
        if let Some(a) = &n.assertion {
            self.inspector
                .append(&label(tr("Summary"), &["block-label"]));
            self.inspector.append(&widgets::wrapping(&a.text, &["t12"]));
            self.inspector.append(&parts::chain(&a.status));
            self.inspector
                .append(&parts::meter(&a.status, a.confidence));
        }
        if !n.aliases.is_empty() {
            self.inspector
                .append(&label(tr("Also called"), &["block-label"]));
            self.inspector
                .append(&widgets::wrapping(&n.aliases.join(" · "), &["t12"]));
        }
        if n.assertion.is_none() {
            self.inspector
                .append(&label(&n.assertions_heading(), &["block-label"]));
            if n.assertions.is_empty() {
                self.inspector.append(&widgets::wrapping(
                    tr("Nothing is asserted about this yet."),
                    &["t11", "muted"],
                ));
            }
            let trail = vec![(n.target.clone(), n.title.clone())];
            for (i, a) in n.assertions.iter().enumerate() {
                let open = self.open_detail.clone();
                let trail = trail.clone();
                let row = parts::assertion_row(i, a, Rc::new(move |id| open(id, trail.clone())));
                self.inspector.append(&row);
            }
        }
        if let Some(a) = &n.assertion {
            self.inspector.append(&label(
                &crate::i18n::trf("Evidence · {n}", &[("n", a.evidence.len().to_string())]),
                &["block-label"],
            ));
            if a.evidence_detail.is_empty() {
                for (i, e) in a.evidence.iter().enumerate() {
                    self.inspector.append(&parts::evidence_card(i, e));
                }
            } else {
                for (i, e) in a.evidence_detail.iter().enumerate() {
                    self.inspector.append(&parts::evidence_detail_card(i, e));
                }
            }
        }
        let actions = hbox(8);
        actions.set_widget_name("inspector-actions");
        let detail = button(tr("Open detail"), Kind::Secondary);
        detail.set_widget_name("btn-detail");
        detail.set_hexpand(true);
        let target = n.target.clone();
        let open = self.open_detail.clone();
        detail.connect_clicked(move |_| open(target.clone(), Vec::new()));
        let forget = button(tr("Forget…"), Kind::Danger);
        forget.set_widget_name("btn-forget-node");
        forget.set_hexpand(true);
        let target = n.target.clone();
        let ctx = self.ctx.clone();
        forget.connect_clicked(move |_| ctx.forget_target(&target));
        for a in explore::actions(n) {
            match a {
                explore::Action::OpenDetail => actions.append(&detail),
                explore::Action::Forget => actions.append(&forget),
            }
        }
        let why = button(tr("Why do you believe this?"), Kind::Primary);
        why.set_widget_name("btn-why");
        let ctx = self.ctx.clone();
        let fact = n
            .assertion
            .as_ref()
            .map(|a| a.id.clone())
            .or_else(|| n.assertions.first().map(|a| a.id.clone()));
        why.set_sensitive(fact.is_some());
        if fact.is_none() {
            why.set_tooltip_text(Some(tr("Nothing is asserted about this yet.")));
        }
        why.connect_clicked(move |_| {
            if let Some(f) = &fact {
                ctx.open_fact(super::Section::Why, f);
            }
        });
        self.inspector_foot.append(&why);
        self.inspector_foot.append(&actions);
    }

    // ---- results

    fn render_results(self: &Rc<Self>) {
        widgets::clear(&self.list);
        widgets::clear(&self.cards);
        let phase = self.phase.borrow().clone();
        let rows = self.rows.borrow().clone();
        let loading = matches!(phase, SearchPhase::Loading { .. });
        self.list_count.set_text(&rows.len().to_string());
        self.list_count.set_visible(!rows.is_empty());
        self.list_order.set_text(match &phase {
            SearchPhase::Done { ranking, .. } if ranking == "recentes" => tr("recent"),
            SearchPhase::Done { rows, .. } if !rows.is_empty() => tr("relevance"),
            _ => "",
        });
        if loading && rows.is_empty() {
            let (sk, _) = widgets::skeleton(4);
            sk.set_widget_name("results-loading");
            self.cards.append(&sk);
        }
        self.cards.set_opacity(if loading { 0.6 } else { 1.0 });
        if let Some((title, text)) = explore::results_empty_text(&phase) {
            let tone = if matches!(phase, SearchPhase::Failed { .. }) {
                Tone::Error
            } else {
                Tone::Accent
            };
            let b = state_block(
                if tone == Tone::Error {
                    "alert-big"
                } else {
                    "graph-big"
                },
                tone,
                &title,
                &text,
            );
            b.set_widget_name("results-state");
            self.cards.append(&b);
        }
        let selected = self.selected.borrow().clone();
        for (i, r) in rows.iter().enumerate() {
            let on = selected.is_some() && selected == r.target;
            self.list.append(&self.list_row(i, r, on));
            self.cards.append(&self.card(i, r, on));
        }
        let footer = match &phase {
            SearchPhase::Done {
                rows,
                ranking,
                total,
                ..
            } if !rows.is_empty() => {
                let mut s = explore::results_footer(rows.len(), *total, ranking);
                s.push(' ');
                s.push_str(tr("Filters by type, state, source, time and scope come in a later version of this window."));
                s
            }
            _ => String::new(),
        };
        self.footer.set_text(&footer);
        self.footer.set_visible(!footer.is_empty());
    }

    fn pick(self: &Rc<Self>, r: &ResultRow) {
        if let Some(t) = &r.target {
            self.select(t);
        }
    }

    fn list_row(self: &Rc<Self>, i: usize, r: &ResultRow, on: bool) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("litem");
        if on {
            b.add_css_class("selected");
        }
        b.set_widget_name(&format!("result-{i}"));
        b.set_sensitive(r.target.is_some());
        let row = hbox(8);
        let tile = hbox(0);
        tile.add_css_class("kind-tile");
        tile.set_homogeneous(true);
        tile.set_valign(gtk::Align::Center);
        tile.append(&widgets::centered(icon(
            if r.kind == RowKind::Entity {
                "graph"
            } else {
                "doc"
            },
            13,
            &["accent-fg"],
        )));
        row.append(&tile);
        let col = vbox(1);
        col.set_hexpand(true);
        col.append(&widgets::ellipsized(&r.title, &["t12", "medium"]));
        col.append(&widgets::ellipsized(&r.subtitle, &["t11", "muted"]));
        row.append(&col);
        if let Some(k) = r.taint.first() {
            row.append(&chip(&Chip::new(k.clone(), Tone::Error)));
        }
        b.set_child(Some(&row));
        let me = Rc::downgrade(self);
        let r = r.clone();
        b.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.pick(&r);
            }
        });
        b
    }

    fn card(self: &Rc<Self>, i: usize, r: &ResultRow, on: bool) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("card");
        b.add_css_class("result-card");
        if on {
            b.add_css_class("selected");
        }
        if r.tainted() {
            b.add_css_class("tainted");
        }
        b.set_widget_name(&format!("card-{i}"));
        b.set_sensitive(r.target.is_some());
        let col = vbox(4);
        let head = hbox(8);
        head.append(&icon(
            if r.kind == RowKind::Entity {
                "graph"
            } else {
                "doc"
            },
            13,
            &["accent-fg"],
        ));
        head.append(&widgets::ellipsized(&r.title, &["card-title"]));
        for k in &r.taint {
            head.append(&chip(&Chip::new(
                crate::i18n::trf(
                    "taint: {kind}",
                    &[("kind", crate::explore::taint_kind_label(k))],
                ),
                Tone::Error,
            )));
        }
        col.append(&head);
        col.append(&widgets::ellipsized(&r.subtitle, &["t11", "muted"]));
        if let Some(s) = &r.snippet {
            let l = widgets::wrapping(s, &["t12", "text2"]);
            l.set_lines(3);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            col.append(&l);
        }
        if let Some(p) = &r.place {
            col.append(&widgets::ellipsized(p, &["mono", "t11", "muted"]));
        }
        if r.more > 0 {
            col.append(&label(
                &crate::i18n::trf(
                    "+{n} more excerpts of this note",
                    &[("n", r.more.to_string())],
                ),
                &["t11", "muted"],
            ));
        }
        b.set_child(Some(&col));
        let me = Rc::downgrade(self);
        let r = r.clone();
        b.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.pick(&r);
            }
        });
        b
    }
}
