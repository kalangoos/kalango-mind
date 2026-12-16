//! The Explorador with data (docs/TELAS.md §3.1 item 1): results list on the left, the Grafo / Lista tabs with the
//! filter bar in the middle and the node inspector on the right (stacked on a narrow window: one line of filters on
//! top, the graph or the list, the inspector below). The graph (`ui/graph.rs`) is focused on the result picked:
//! its neighbourhood of 2 hops (the second faded), more around a node on demand. Every call goes through the worker
//! with a generation, so an old answer never replaces a newer one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::forget::banner;
use super::graph::{Answer, GraphEvent, GraphView, Mode};
use super::widgets::{self, button, chip, hbox, icon, label, vbox, Kind};
use super::{kit, parts};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::explore::{
    self, Facet, Filters, NodeKind, NodeView, Recorded, ResultRow, RowKind, SearchAnswer,
    SearchPhase, SEARCH_LIMIT,
};
use crate::i18n::{tr, trf};
use crate::vm::{Chip, Tone};
use crate::worker::{Req, Slot};

/// The filter bar (the design's "filtro · Tipo": 28 px, the control colour, an accent border when it narrows).
pub const CSS: &str = r#"
menubutton.filter > button { min-height: 26px; padding: 0 8px 0 10px; border-radius: 4px; background: @k_control; background-image: none; border: 1px solid transparent; box-shadow: none; color: @k_text; font-size: 12px; font-weight: 400; }
menubutton.filter > button:hover, menubutton.filter > button:checked { background: @k_raised; }
menubutton.filter.on > button { border-color: @k_accent; }
/* narrow: the inspector of a node with outside content is framed in coral, as the design's card */
.panel.tainted-node { border: 1px solid @k_coral; }
.filter-menu { min-width: 248px; }
.inspector-tile { min-width: 32px; min-height: 32px; border-radius: 8px; }
.inspector-name { font-size: 16px; }
/* the design's taint mark: filled coral, never only an outline */
.chip.taint-mark { background: @k_coral; border-color: @k_coral; color: @k_base; }
"#;

/// The nodes a person came through to reach a detail page (id, title), oldest first.
pub type Trail = Vec<(String, String)>;
/// Opens the detail page of a target.
pub type OpenDetail = Rc<dyn Fn(String, Trail)>;

/// The inspector's width in the wide design, and how far it narrows when the middle is short of room.
const INSPECTOR_WIDTH: i32 = 360;
const INSPECTOR_FLOOR: i32 = 280;

/// The inspector's height on a narrow window (the design's sheet under the list).
const NARROW_INSPECTOR_HEIGHT: i32 = 240;

/// The inspector's height under the graph on a window between the narrow design and [`INSPECTOR_UNDER_BELOW`]: the
/// window is as tall as a wide one, so the node's facts get more than the narrow sheet's few lines; the graph keeps
/// the rest (about 400 px on a 930 px window).
const UNDER_INSPECTOR_HEIGHT: i32 = 380;

/// The graph's first answer around a result: 2 hops (the second is the faded context), up to 50 nodes. An expansion
/// asks 1 hop around the node. `KALANGO_MIND_GRAFO_SALTOS` and `KALANGO_MIND_GRAFO_LIMITE` raise them for the
/// performance measurement (docs/DESEMPENHO.md), within the service's limits.
fn graph_request() -> (u32, usize) {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
    (
        env("KALANGO_MIND_GRAFO_SALTOS").map_or(2, |h| h.clamp(1, 3) as u32),
        env("KALANGO_MIND_GRAFO_LIMITE").map_or(50, |l| l.clamp(1, 500)),
    )
}

/// The focus's first answer. `KALANGO_MIND_GRAFO_NOS=<n>` (the measurement of a graph larger than one walk brings,
/// docs/DESEMPENHO.md; only with `KALANGO_MIND_GRAFO_MEDIR`, never in the real app) keeps asking the service, the
/// walk's next pages and then the same walk around its farthest nodes, until the graph has n nodes (up to 5 000);
/// `KALANGO_MIND_GRAFO_ESTADOS` marks states on it ([`crate::graph_model::mark_states`]).
fn first_hood(
    sock: &std::path::Path,
    target: &str,
    (hops, limit): (u32, usize),
    states: &[String],
) -> Result<crate::graph_model::Hood, ApiError> {
    let mut hood = more_hood(
        sock,
        target,
        (hops, limit),
        states,
        crate::api::neighbors_in(sock, target, hops, limit, 0, states)?,
    )?;
    // `KALANGO_MIND_GRAFO_ESTADOS=<h>,<r>`: h % of it hypotheses and r % records (measurement, as above: only with
    // `KALANGO_MIND_GRAFO_MEDIR`, so a fact never shows as a hypothesis or a record in the real app)
    if let Some((h, r)) = std::env::var("KALANGO_MIND_GRAFO_ESTADOS")
        .ok()
        .filter(|_| super::graph::measuring())
        .and_then(|v| {
            let (h, r) = v.split_once(',')?;
            Some((h.trim().parse::<u32>().ok()?, r.trim().parse::<u32>().ok()?))
        })
    {
        crate::graph_model::mark_states(&mut hood, h.min(100), r.min(100));
    }
    Ok(hood)
}

/// `KALANGO_MIND_GRAFO_NOS`: the graph grown from the focus's answer `hood` to that many nodes (else `hood` as it is).
fn more_hood(
    sock: &std::path::Path,
    target: &str,
    (hops, limit): (u32, usize),
    states: &[String],
    mut hood: crate::graph_model::Hood,
) -> Result<crate::graph_model::Hood, ApiError> {
    let Some(want) = std::env::var("KALANGO_MIND_GRAFO_NOS")
        .ok()
        .filter(|_| super::graph::measuring())
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.min(5000))
    else {
        return Ok(hood);
    };
    let mut walked: std::collections::HashSet<String> = hood.start.iter().cloned().collect();
    let (mut around, mut base, mut next) = (target.to_owned(), 0, hood.next);
    for _ in 0..200 {
        if hood.nodes.len() >= want {
            break;
        }
        let page = match next {
            Some(offset) => crate::api::neighbors_in(sock, &around, hops, limit, offset, states)?,
            None => {
                let Some(far) = hood.nodes.iter().rev().find(|n| !walked.contains(&n.id)) else {
                    break;
                };
                (around, base) = (far.id.clone(), far.hop);
                walked.insert(around.clone());
                crate::api::neighbors_in(sock, &around, hops, limit, 0, states)?
            }
        };
        next = page.next;
        crate::graph_model::absorb(&mut hood, page, base, want);
    }
    // no "Mostrar mais": the graph is the n nodes asked for (what the cap left out of the walks stays out)
    hood.next = None;
    Ok(hood)
}

/// Below this window width the list column gives way (the cards of the "Lista" tab carry the same rows): beside it
/// the graph would be narrower than the wide design's controls need (560 px; the column takes 282 and the
/// inspector 370, so the graph keeps them from 1 340 px up).
const COMPACT_BELOW: i32 = 1340;

/// What the Explorer's filters leave of the graph on screen: "Tipo" and "Escopo" hide the nodes they leave out (a kind
/// or a scope the menus do not list, a place or a space, stays). "Estado" is the service's: the walk only follows
/// the edges in those states ([`graph_states`]). "Fonte" and "Registro" are about the results' notes and excerpts;
/// the graph's nodes carry neither, so they do not narrow it.
fn graph_filter(f: &Filters) -> Option<super::graph::Keep> {
    let words = |facet: Facet| f.narrowed(facet).then(|| f.on_words(facet));
    let (kinds, scopes) = (words(Facet::Kind), words(Facet::Scope));
    if kinds.is_none() && scopes.is_none() {
        return None;
    }
    let takes = |on: &Option<Vec<&'static str>>, facet: Facet, word: &str| match on {
        Some(on) => !facet.words().contains(&word) || on.contains(&word),
        None => true,
    };
    Some(Rc::new(move |n: &crate::graph_model::Node| {
        takes(&kinds, Facet::Kind, &n.kind) && takes(&scopes, Facet::Scope, &n.scope)
    }))
}

/// After a search answer, whether the page keeps what is on screen (the graph's focus, its expansions, the node
/// picked in it). It keeps it on a page appended by "Mostrar mais", while the result in focus is still listed, or
/// while the picked result is. Otherwise the first result is opened. A node picked in the graph is seldom a result
/// of the list, so the pick alone does not decide.
fn keeps_screen(
    appended: bool,
    focused: Option<&str>,
    selected: Option<&str>,
    targets: &[&str],
) -> bool {
    appended
        || focused.is_some_and(|f| targets.contains(&f))
        || selected.is_some_and(|s| targets.contains(&s))
}

/// The edge states the graph's walk follows ("Estado" narrowed); empty: every state.
fn graph_states(f: &Filters) -> Vec<String> {
    if f.narrowed(Facet::State) {
        f.on_words(Facet::State)
            .into_iter()
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    }
}

/// Below this window width the inspector beside the graph would leave the graph under ~540 px, too narrow for a
/// neighbourhood to read: it goes under the graph, as the narrow design's sheet.
const INSPECTOR_UNDER_BELOW: i32 = 1000;

/// The inspector under the graph (a sheet) rather than beside it: a narrow window, or the graph tab on a window too
/// narrow for both side by side.
fn inspector_under(layout: Layout, width: i32, graph_tab: bool) -> bool {
    layout == Layout::Narrow || (graph_tab && width > 0 && width < INSPECTOR_UNDER_BELOW)
}

/// The results column shows beside the graph only: with the "Lista" tab on, its cards are the same rows with more
/// detail (the line under them keeps the count and the order), and on a narrow or short window it gives way.
fn results_column_visible(layout: Layout, width: i32, graph_tab: bool) -> bool {
    layout == Layout::Wide && width >= COMPACT_BELOW && graph_tab
}

/// A title of the inspector's blocks, in capitals as the design writes them ("AFIRMAÇÕES · 9", "PROCEDÊNCIA").
fn section_label(text: &str) -> gtk::Label {
    label(&text.to_uppercase(), &["block-label"])
}

/// Keys and values in two aligned columns (the design's "Validade": "Tempo do mundo  desde …").
fn kv_grid(name: &str, rows: &[(String, String)]) -> gtk::Grid {
    let g = gtk::Grid::new();
    g.set_widget_name(name);
    g.set_column_spacing(14);
    g.set_row_spacing(4);
    for (i, (k, v)) in rows.iter().enumerate() {
        let key = label(k, &["kv-key"]);
        key.set_valign(gtk::Align::Start);
        g.attach(&key, 0, i as i32, 1, 1);
        let value = widgets::wrapping(v, &["kv-value"]);
        value.set_selectable(true);
        value.set_hexpand(true);
        value.set_max_width_chars(1);
        g.attach(&value, 1, i as i32, 1, 1);
    }
    g
}

enum Inspected {
    Nothing,
    Loading,
    Node(Box<NodeView>),
    Failed(String),
}

/// What one button of the filter bar sets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterSlot {
    Facet(Facet),
    Recorded,
}

/// One button of the filter bar: its value and the rows of its menu (rebuilt when the filters change).
struct FilterUi {
    slot: FilterSlot,
    button: gtk::MenuButton,
    value: gtk::Label,
    menu: gtk::Box,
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
    /// "Mostrando 8 de 14 · …" at the foot of the results column (the design's place for it).
    list_footer: gtk::Label,
    center: gtk::Box,
    stack: gtk::Stack,
    cards: gtk::Box,
    /// The same line under the cards, for when the results column gives way.
    footer: gtk::Label,
    filter_ui: Vec<FilterUi>,
    /// The filter bar and what changes in it on a narrow window: the tabs step aside, "Escopo" and "Com taint" go
    /// behind "Mais" (the narrow design keeps one line: Tipo, Estado, Tempo, Fonte).
    bar: gtk::Box,
    tabs_box: gtk::Box,
    tab_graph: gtk::ToggleButton,
    tab_list: gtk::ToggleButton,
    /// The graph tab was on when the window narrowed (the narrow page shows the graph only while a node is in
    /// focus, the list otherwise): back on when it widens.
    graph_before_narrow: Cell<bool>,
    graph: Rc<GraphView>,
    /// The result the graph is focused on.
    focused: RefCell<Option<String>>,
    /// The edge states the graph on screen was asked with ("Estado"); a change asks for the focus again.
    graph_asked: RefCell<Vec<String>>,
    graph_gen: Cell<u64>,
    taint: gtk::Box,
    more: gtk::MenuButton,
    /// The scope filter's rows inside "Mais" (the same rows as its own menu).
    more_scope: gtk::Box,
    inspector_col: gtk::Box,
    /// The inspector's holder: the design's 360 px when there is room, down to [`INSPECTOR_FLOOR`] when there is not.
    inspector_holder: gtk::Box,
    inspector: gtk::Box,
    /// The actions stay under the scroll (the design's "rodapé"), so they are always in reach.
    inspector_foot: gtk::Box,
    /// The inspector's buttons ("Por quê?" first), laid out again when the window changes width.
    foot: RefCell<Vec<gtk::Button>>,
    /// Why "Por que você acredita nisso?" is off for the node in the inspector (written, not only a tooltip).
    why_note: gtk::Label,
    /// The node in the inspector carries outside content.
    node_tainted: Cell<bool>,
    phase: RefCell<SearchPhase>,
    rows: RefCell<Vec<ResultRow>>,
    selected: RefCell<Option<String>>,
    inspected: RefCell<Inspected>,
    search_gen: Cell<u64>,
    show_gen: Cell<u64>,
    /// What the header field asked for (trimmed) and the filters it is searched with.
    query: RefCell<String>,
    filters: RefCell<Filters>,
    /// Every page loaded for the newest search (the next one appends to it).
    answer: RefCell<Option<SearchAnswer>>,
    /// The page the newest request asked for: 0 replaces the results, more appends to them.
    pending_offset: Cell<usize>,
    loading_more: Cell<bool>,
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

/// A chip; a taint chip (error tone, alert icon) is the design's filled coral mark.
fn badge(c: &Chip) -> gtk::Box {
    let b = chip(c);
    if c.icon == Some("alert") && c.tone == Tone::Error {
        b.add_css_class("taint-mark");
    }
    b
}

use parts::laid_out;

/// The lines `kids` take in `width`: each child at its natural width (never under its minimum), a new line when the
/// next one does not fit.
fn wrap_lines(kids: &[gtk::Widget], width: i32, gap: i32) -> Vec<Vec<(gtk::Widget, i32)>> {
    let mut lines = Vec::new();
    let mut line: Vec<(gtk::Widget, i32)> = Vec::new();
    let mut used = 0;
    for k in kids {
        let (min, nat, _, _) = k.measure(gtk::Orientation::Horizontal, -1);
        let w = nat.min(width).max(min);
        let need = if line.is_empty() { w } else { used + gap + w };
        if !line.is_empty() && need > width {
            lines.push(std::mem::take(&mut line));
            used = w;
        } else {
            used = need;
        }
        line.push((k.clone(), w));
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn wrap_line_height(line: &[(gtk::Widget, i32)]) -> i32 {
    line.iter()
        .map(|(k, w)| k.measure(gtk::Orientation::Vertical, *w).1)
        .max()
        .unwrap_or(0)
}

/// A box whose children keep their natural width and wrap onto more lines when they do not fit (a FlowBox would
/// line them up in columns and stretch them).
pub(super) fn wrap_row(gap_x: i32, gap_y: i32) -> gtk::Box {
    let b = hbox(0);
    b.set_layout_manager(Some(wrap::WrapLayout::new(gap_x, gap_y)));
    b
}

mod wrap {
    use gtk::glib;
    use gtk::subclass::prelude::*;

    mod imp {
        use super::*;
        use gtk::prelude::*;
        use std::cell::Cell;

        #[derive(Default)]
        pub struct WrapLayout {
            pub gap_x: Cell<i32>,
            pub gap_y: Cell<i32>,
        }

        #[glib::object_subclass]
        impl ObjectSubclass for WrapLayout {
            const NAME: &'static str = "MindWrapLayout";
            type Type = super::WrapLayout;
            type ParentType = gtk::LayoutManager;
        }

        impl ObjectImpl for WrapLayout {}

        impl LayoutManagerImpl for WrapLayout {
            fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
                gtk::SizeRequestMode::HeightForWidth
            }

            fn measure(
                &self,
                widget: &gtk::Widget,
                orientation: gtk::Orientation,
                for_size: i32,
            ) -> (i32, i32, i32, i32) {
                let kids = super::super::laid_out(widget);
                let (gx, gy) = (self.gap_x.get(), self.gap_y.get());
                if orientation == gtk::Orientation::Horizontal {
                    let min = kids
                        .iter()
                        .map(|k| k.measure(orientation, -1).0)
                        .max()
                        .unwrap_or(0);
                    let nat = kids
                        .iter()
                        .map(|k| k.measure(orientation, -1).1)
                        .sum::<i32>()
                        + gx * (kids.len() as i32 - 1).max(0);
                    (min, nat.max(min), -1, -1)
                } else {
                    let width = if for_size < 0 { i32::MAX } else { for_size };
                    let lines = super::super::wrap_lines(&kids, width, gx);
                    let h = lines
                        .iter()
                        .map(|l| super::super::wrap_line_height(l))
                        .sum::<i32>()
                        + gy * (lines.len() as i32 - 1).max(0);
                    (h, h, -1, -1)
                }
            }

            fn allocate(&self, widget: &gtk::Widget, width: i32, _height: i32, _baseline: i32) {
                let (gx, gy) = (self.gap_x.get(), self.gap_y.get());
                let mut y = 0;
                for line in super::super::wrap_lines(&super::super::laid_out(widget), width, gx) {
                    let lh = super::super::wrap_line_height(&line);
                    let mut x = 0;
                    for (k, cw) in line {
                        let ch = k.measure(gtk::Orientation::Vertical, cw).1.min(lh);
                        k.size_allocate(&gtk::Allocation::new(x, y + (lh - ch) / 2, cw, ch), -1);
                        x += cw + gx;
                    }
                    y += lh + gy;
                }
            }
        }
    }

    glib::wrapper! {
        pub struct WrapLayout(ObjectSubclass<imp::WrapLayout>) @extends gtk::LayoutManager;
    }

    impl WrapLayout {
        pub fn new(gap_x: i32, gap_y: i32) -> Self {
            let l: WrapLayout = glib::Object::new();
            l.imp().gap_x.set(gap_x);
            l.imp().gap_y.set(gap_y);
            l
        }
    }
}

/// A button of the filter bar: icon, the filter's name (muted), its value and a chevron; the menu is a popover.
fn filter_button(
    name: &str,
    ic: Option<&'static str>,
    title: &str,
) -> (gtk::MenuButton, gtk::Label, gtk::Box) {
    let mb = gtk::MenuButton::new();
    mb.add_css_class("filter");
    mb.set_widget_name(name);
    mb.set_valign(gtk::Align::Center);
    mb.set_always_show_arrow(false);
    let row = hbox(5);
    if let Some(i) = ic {
        let i = icon(i, 12, &["muted-fg"]);
        i.set_valign(gtk::Align::Center);
        row.append(&i);
    }
    row.append(&label(title, &["t12", "muted"]));
    let value = label("", &["t12"]);
    row.append(&value);
    let chev = icon("chevdown", 8, &["muted-fg"]);
    chev.set_valign(gtk::Align::Center);
    row.append(&chev);
    mb.set_child(Some(&row));
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    let menu = vbox(2);
    menu.add_css_class("filter-menu");
    menu.set_widget_name(&format!("{name}-menu"));
    pop.set_child(Some(&menu));
    mb.set_popover(Some(&pop));
    (mb, value, menu)
}

/// "Mais" (narrow only): the scope filter's rows and the "Com taint" switch, which do not fit the narrow design's one
/// line of filters. Returns the button and the box the scope rows go in.
fn more_button(taint_why: &str) -> (gtk::MenuButton, gtk::Box) {
    let mb = gtk::MenuButton::new();
    mb.add_css_class("filter");
    mb.set_widget_name("filter-more");
    mb.set_valign(gtk::Align::Center);
    mb.set_always_show_arrow(false);
    mb.set_tooltip_text(Some(tr("Scope and outside content")));
    let row = hbox(5);
    row.append(&label(tr("More"), &["t12", "muted"]));
    let chev = icon("chevdown", 8, &["muted-fg"]);
    chev.set_valign(gtk::Align::Center);
    row.append(&chev);
    mb.set_child(Some(&row));
    let menu = vbox(2);
    menu.add_css_class("filter-menu");
    menu.set_widget_name("filter-more-menu");
    menu.append(&label(&Facet::Scope.title(), &["menu-section"]));
    let scope = vbox(2);
    menu.append(&scope);
    let line = hbox(0);
    line.add_css_class("xdivider");
    line.set_margin_top(4);
    line.set_margin_bottom(4);
    menu.append(&line);
    let taint = hbox(8);
    taint.set_margin_start(10);
    taint.set_margin_end(10);
    let sw = gtk::Switch::new();
    sw.set_active(true);
    sw.set_sensitive(false);
    sw.set_valign(gtk::Align::Center);
    taint.append(&sw);
    taint.append(&label(tr("With taint"), &["t12", "text2"]));
    taint.append(&widgets::spacer());
    taint.append(&kit::soon_chip(taint_why));
    menu.append(&taint);
    let note = widgets::wrapping(taint_why, &["t11", "muted"]);
    note.set_max_width_chars(1);
    note.set_margin_start(10);
    note.set_margin_end(10);
    note.set_margin_top(4);
    note.set_margin_bottom(6);
    menu.append(&note);
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.set_child(Some(&menu));
    mb.set_popover(Some(&pop));
    mb.set_visible(false);
    (mb, scope)
}

/// A row of a filter's menu: a check mark (or its empty place) and the words.
fn menu_row(text: &str, checked: bool) -> gtk::Button {
    let item = gtk::Button::new();
    item.add_css_class("menuitem");
    item.add_css_class("flat");
    let row = hbox(8);
    let mark = hbox(0);
    mark.set_size_request(12, 12);
    mark.set_valign(gtk::Align::Center);
    if checked {
        mark.append(&icon("check", 12, &["accent-fg"]));
    }
    row.append(&mark);
    let l = label(text, &[]);
    l.set_halign(gtk::Align::Start);
    row.append(&l);
    item.set_child(Some(&row));
    item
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
        // the pill keeps its own height in the 44 px header (it would stretch to the row otherwise)
        list_count.set_valign(gtk::Align::Center);
        head.append(&list_count);
        head.append(&widgets::spacer());
        let list_order = label("", &["t11", "muted"]);
        head.append(&list_order);
        list_col.append(&head);
        let list = vbox(0);
        list.set_widget_name("results-list");
        list_col.append(&scrolled(&list));
        let list_footer = widgets::wrapping("", &["t11", "muted"]);
        list_footer.set_widget_name("results-footer");
        // a long line wraps inside the 272 px column instead of widening it
        list_footer.set_max_width_chars(1);
        list_footer.set_margin_start(14);
        list_footer.set_margin_end(12);
        list_footer.set_margin_top(8);
        list_footer.set_margin_bottom(8);
        list_col.append(&list_footer);

        // middle: Grafo / Lista and the filters
        let center = vbox(8);
        center.set_hexpand(true);
        center.set_widget_name("center");
        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        // sized by the tab on screen: the other one (the graph's notice on a narrow window, where its tab steps
        // aside) must not hold the window taller than its content
        stack.set_vhomogeneous(false);
        stack.set_hhomogeneous(false);
        let cards = vbox(8);
        cards.set_widget_name("result-cards");
        cards.set_margin_end(2);
        let footer = widgets::wrapping("", &["t11", "muted"]);
        footer.set_widget_name("cards-footer");
        let list_page = vbox(8);
        list_page.append(&cards);
        list_page.append(&footer);
        stack.add_named(&scrolled(&list_page), Some("list"));
        let graph = GraphView::new(Mode::Explorer);
        graph.root.set_vexpand(true);
        stack.add_named(&graph.root, Some("graph"));

        // the design's order is Grafo, Lista, the graph on
        let stack_for_tabs = stack.clone();
        let (tabs_box, tabs) = widgets::segmented(&[tr("Graph"), tr("List")], move |i| {
            stack_for_tabs.set_visible_child_name(if i == 0 { "graph" } else { "list" });
        });
        tabs[0].set_widget_name("tab-graph");
        tabs[1].set_widget_name("tab-list");
        tabs[0].set_active(true);
        stack.set_visible_child_name("graph");
        tabs_box.set_halign(gtk::Align::Start);

        // the filter bar wraps onto more lines when the middle is narrow (never a fixed row), 8 px apart as on the
        // design's 1 024 px screen
        let bar = wrap_row(8, 8);
        bar.set_widget_name("filter-bar");
        bar.append(&tabs_box);
        let mut filter_ui = Vec::new();
        for slot in [
            FilterSlot::Facet(Facet::Kind),
            FilterSlot::Facet(Facet::State),
            FilterSlot::Facet(Facet::Source),
            FilterSlot::Recorded,
            FilterSlot::Facet(Facet::Scope),
        ] {
            let (name, ic, title) = match slot {
                FilterSlot::Facet(f) => (format!("filter-{}", f.key()), f.icon(), f.title()),
                FilterSlot::Recorded => (
                    "filter-recorded".to_owned(),
                    Some("clock"),
                    Recorded::title(),
                ),
            };
            let (button, value, menu) = filter_button(&name, ic, &title);
            bar.append(&button);
            filter_ui.push(FilterUi {
                slot,
                button,
                value,
                menu,
            });
        }
        // the design's "Com taint": the service has no such filter; items with taint always show, marked
        let taint = hbox(6);
        taint.set_widget_name("filter-taint");
        taint.set_valign(gtk::Align::Center);
        let sw = gtk::Switch::new();
        sw.set_active(true);
        sw.set_sensitive(false);
        sw.set_valign(gtk::Align::Center);
        taint.append(&sw);
        taint.append(&label(tr("With taint"), &["t12", "text2"]));
        // why it is off is the tooltip's: a chip beside it pushed the bar onto a second line on the wide window
        let why = tr("Not available yet: the service has no filter by outside content, so items with taint always show, marked.");
        taint.set_tooltip_text(Some(why));
        bar.append(&taint);
        let (more, more_scope) = more_button(why);
        bar.append(&more);
        center.append(&bar);
        center.append(&stack);

        // right: the inspector
        let inspector_col = vbox(0);
        inspector_col.add_css_class("panel");
        inspector_col.set_widget_name("inspector-panel");
        inspector_col.set_hexpand(false);
        let inspector_holder = parts::give_way(&inspector_col, INSPECTOR_FLOOR, INSPECTOR_WIDTH);
        let inspector = vbox(12);
        inspector.add_css_class("panel-body");
        inspector.set_widget_name("inspector");
        inspector_col.append(&scrolled(&inspector));
        let inspector_foot = vbox(8);
        inspector_foot.add_css_class("inspector-foot");
        inspector_foot.set_widget_name("inspector-foot");
        inspector_col.append(&inspector_foot);
        let why_note = widgets::wrapping("", &["t11", "muted"]);
        why_note.set_widget_name("why-note");
        // a long reason wraps inside the column instead of widening it
        why_note.set_max_width_chars(1);
        why_note.set_visible(false);

        root.append(&list_col);
        root.append(&center);
        root.append(&inspector_holder);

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
            list_footer,
            center,
            stack,
            cards,
            footer,
            filter_ui,
            bar,
            tabs_box,
            tab_graph: tabs[0].clone(),
            tab_list: tabs[1].clone(),
            graph_before_narrow: Cell::new(false),
            graph,
            focused: RefCell::new(None),
            graph_asked: RefCell::new(Vec::new()),
            graph_gen: Cell::new(0),
            taint,
            more,
            more_scope,
            inspector_col,
            inspector_holder,
            inspector,
            inspector_foot,
            foot: RefCell::new(Vec::new()),
            why_note,
            node_tainted: Cell::new(false),
            phase: RefCell::new(SearchPhase::Idle),
            rows: RefCell::new(Vec::new()),
            selected: RefCell::new(None),
            inspected: RefCell::new(Inspected::Nothing),
            search_gen: Cell::new(0),
            show_gen: Cell::new(0),
            query: RefCell::new(String::new()),
            filters: RefCell::new(Filters::default()),
            answer: RefCell::new(None),
            pending_offset: Cell::new(0),
            loading_more: Cell::new(false),
        });
        me.render_results();
        me.render_inspector();
        me.set_layout(Layout::Wide);
        me.render_filters();
        {
            let w = Rc::downgrade(&me);
            me.graph.connect(move |e| {
                if let Some(me) = w.upgrade() {
                    me.on_graph_event(e);
                }
            });
            let w = Rc::downgrade(&me);
            me.ctx.on_answer(
                "explorer-graph",
                Rc::new(move |generation, payload| {
                    if let Some(me) = w.upgrade() {
                        if let Some(r) = super::extra::take::<Answer>(payload) {
                            me.on_graph(generation, r);
                        }
                    }
                }),
            );
        }
        {
            // the results column follows the tab: beside the graph, never twice beside the cards of the list
            let w = Rc::downgrade(&me);
            me.stack.connect_visible_child_name_notify(move |_| {
                if let Some(me) = w.upgrade() {
                    me.set_layout(me.layout.get());
                }
            });
        }
        me
    }

    fn graph_tab(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("graph")
    }

    pub fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        let narrow = l == Layout::Narrow;
        // the inspector goes under the graph as the narrow design's sheet when beside it the graph would be too narrow
        // for its neighbourhood; the rest of the page stays wide
        let under = inspector_under(l, self.width.get(), self.graph_tab());
        self.graph.set_narrow(narrow);
        self.root.set_orientation(if under {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        });
        self.list_col.set_visible(results_column_visible(
            l,
            self.width.get(),
            self.graph_tab(),
        ));
        self.inspector_col.set_hexpand(under);
        self.inspector_holder.set_hexpand(under);
        // narrow: the design's inspector sheet is 240 px tall under the list, which takes the rest; under the graph on
        // a wider window, taller
        self.inspector_holder.set_vexpand(false);
        self.list_col.set_hexpand(false);
        self.inspector_col.set_vexpand(false);
        parts::set_give_way_height(
            &self.inspector_holder,
            under.then_some(if narrow {
                NARROW_INSPECTOR_HEIGHT
            } else {
                UNDER_INSPECTOR_HEIGHT
            }),
        );
        self.center.set_spacing(if under { 10 } else { 8 });
        if under {
            parts::set_give_way(&self.inspector_holder, 0, -1);
        } else {
            parts::set_give_way(&self.inspector_holder, INSPECTOR_FLOOR, INSPECTOR_WIDTH);
        }
        self.center.set_vexpand(true);
        self.arrange_filters(narrow);
        // narrow: the cards keep some room under the filters, the inspector takes the rest
        self.stack
            .set_size_request(-1, if narrow { 150 } else { -1 });
        self.sync_footers();
        self.sync_filter_values();
        self.arrange_foot();
        self.sync_inspector_frame();
    }

    /// The narrow design's one line of filters (never two lines, never a sideways scroll): no tabs, since the list is
    /// the page; Tipo, Estado, Tempo, Fonte in its order; "Mais" with the scope and "Com taint". Wide: the tabs, the
    /// five filters in the wide design's order and the switch.
    fn arrange_filters(&self, narrow: bool) {
        self.tabs_box.set_visible(!narrow);
        let focused = self.focused.borrow().is_some();
        if narrow {
            // the narrow design: the graph of the node in focus, the list when nothing is
            if self.tab_graph.is_active() {
                self.graph_before_narrow.set(true);
            }
            let want = if focused {
                &self.tab_graph
            } else {
                &self.tab_list
            };
            if !want.is_active() {
                want.set_active(true);
            }
        } else if self.graph_before_narrow.replace(false) && !self.tab_graph.is_active() {
            self.tab_graph.set_active(true);
        }
        self.taint.set_visible(!narrow);
        self.more.set_visible(narrow);
        let button = |slot: FilterSlot| {
            self.filter_ui
                .iter()
                .find(|u| u.slot == slot)
                .map(|u| u.button.clone())
        };
        if let Some(scope) = button(FilterSlot::Facet(Facet::Scope)) {
            scope.set_visible(!narrow);
        }
        let before = if narrow {
            FilterSlot::Facet(Facet::State)
        } else {
            FilterSlot::Facet(Facet::Source)
        };
        if let (Some(time), Some(prev)) = (button(FilterSlot::Recorded), button(before)) {
            if time.prev_sibling().as_ref() != Some(prev.upcast_ref()) {
                self.bar.reorder_child_after(&time, Some(&prev));
            }
        }
    }

    /// Narrow: the inspector is a card under the list, framed in coral when its node has outside content.
    fn sync_inspector_frame(&self) {
        if self.layout.get() == Layout::Narrow && self.node_tainted.get() {
            self.inspector_col.add_css_class("tainted-node");
        } else {
            self.inspector_col.remove_css_class("tainted-node");
        }
    }

    pub fn set_width(&self, width: i32) {
        self.width.set(width);
        self.set_layout(self.layout.get());
        // an empty graph's words say where the results are, and that moves with the width
        self.graph
            .retell(tr("Nothing in focus"), self.nothing_in_focus_text());
    }

    /// The words over a graph with nothing in focus: where to pick a result (the column beside it, or the "Lista"
    /// tab, which holds the results on a window too narrow for the column).
    fn nothing_in_focus_text(&self) -> &'static str {
        if results_column_visible(self.layout.get(), self.width.get(), true) {
            tr("Pick a result in the list to see what is around it.")
        } else {
            tr("Pick a result in the List tab to see what is around it.")
        }
    }

    // ---- search

    /// The header field changed (already debounced): a new generation, and the old answer is dropped on arrival.
    pub fn search(self: &Rc<Self>, text: &str) {
        *self.query.borrow_mut() = text.trim().to_owned();
        self.run_search(0);
    }

    /// Asks for one page of the current query with the current filters. Page 0 replaces the results (the old rows
    /// stay, dimmed, until the answer comes); a later page is appended when it arrives.
    fn run_search(self: &Rc<Self>, offset: usize) {
        let query = self.query.borrow().clone();
        let g = self.search_gen.get() + 1;
        self.search_gen.set(g);
        self.pending_offset.set(offset);
        self.loading_more.set(offset > 0);
        if query.is_empty() {
            *self.phase.borrow_mut() = SearchPhase::Idle;
            self.rows.borrow_mut().clear();
            *self.answer.borrow_mut() = None;
            self.render_results();
            return;
        }
        if offset == 0 {
            *self.phase.borrow_mut() = SearchPhase::Loading {
                query: query.clone(),
            };
        }
        self.render_results();
        let filters = self.filters.borrow().args(explore::today());
        self.ctx.worker.send(Req::Search {
            generation: g,
            query,
            limit: SEARCH_LIMIT,
            offset,
            filters,
        });
    }

    fn show_more(self: &Rc<Self>) {
        let next = self.answer.borrow().as_ref().map(SearchAnswer::next_offset);
        if let Some(next) = next {
            if !self.loading_more.get() {
                self.run_search(next);
            }
        }
    }

    pub fn on_searched(
        self: &Rc<Self>,
        generation: u64,
        query: &str,
        result: Result<SearchAnswer, ApiError>,
    ) {
        if generation != self.search_gen.get() {
            return;
        }
        let appended = self.pending_offset.get() > 0;
        self.loading_more.set(false);
        let result = match result {
            Ok(page) if appended => {
                let mut all = self.answer.borrow().clone().unwrap_or_default();
                all.append(page);
                Ok(all)
            }
            Err(e) if appended => {
                // the rows already shown stay; only the next page failed
                self.ctx.toast(&explore::error_text(&e), Tone::Error);
                self.render_results();
                return;
            }
            r => r,
        };
        *self.answer.borrow_mut() = result.as_ref().ok().cloned();
        let phase = SearchPhase::from_answer(query, result);
        if let SearchPhase::Done { rows, .. } = &phase {
            *self.rows.borrow_mut() = rows.clone();
        } else {
            self.rows.borrow_mut().clear();
        }
        *self.phase.borrow_mut() = phase;
        // keep the graph and the pick while their result is still there; otherwise open the first row that can be
        // opened
        let keep = {
            let rows = self.rows.borrow();
            let targets: Vec<&str> = rows.iter().filter_map(|r| r.target.as_deref()).collect();
            keeps_screen(
                appended,
                self.focused.borrow().as_deref(),
                self.selected.borrow().as_deref(),
                &targets,
            )
        };
        let first = self.rows.borrow().iter().find_map(|r| r.target.clone());
        self.render_results();
        if !keep {
            match first {
                Some(t) => {
                    self.select(&t);
                    self.focus_graph(&t);
                }
                None => {
                    self.clear_selection();
                    self.leave_focus();
                    // nothing to pick: the graph says why, as the results do
                    if let Some((title, text)) = self.empty_text() {
                        self.graph.clear(&title, &text);
                    }
                }
            }
        }
    }

    // ---- filters

    /// A filter changed: the buttons and menus say so and the search runs again from its first page.
    fn filters_changed(self: &Rc<Self>) {
        self.render_filters();
        self.graph.set_filter(graph_filter(&self.filters.borrow()));
        // "Estado" is the walk's own: the focus is asked again with the new states
        let focused = self.focused.borrow().clone();
        if let Some(t) = focused {
            if graph_states(&self.filters.borrow()) != *self.graph_asked.borrow() {
                self.focus_graph(&t);
            }
        }
        if !self.query.borrow().is_empty() {
            self.run_search(0);
        }
    }

    /// The values on the buttons ("todos", "3 de 4"; only the number on a narrow window) and the accent border of
    /// the ones that narrow.
    fn sync_filter_values(&self) {
        let compact = self.layout.get() == Layout::Narrow;
        let f = self.filters.borrow();
        for ui in &self.filter_ui {
            let (value, narrowed) = match ui.slot {
                FilterSlot::Facet(facet) => (f.summary(facet, compact), f.narrowed(facet)),
                FilterSlot::Recorded => {
                    (f.recorded_summary(compact), f.recorded() != Recorded::Any)
                }
            };
            ui.value.set_visible(!value.is_empty());
            ui.value.set_text(&value);
            if narrowed {
                ui.button.add_css_class("on");
            } else {
                ui.button.remove_css_class("on");
            }
        }
        // "Mais" says when the scope it holds narrows
        if f.narrowed(Facet::Scope) {
            self.more.add_css_class("on");
        } else {
            self.more.remove_css_class("on");
        }
    }

    fn render_filters(self: &Rc<Self>) {
        self.sync_filter_values();
        for i in 0..self.filter_ui.len() {
            self.fill_menu(i, &self.filter_ui[i].menu);
            if self.filter_ui[i].slot == FilterSlot::Facet(Facet::Scope) {
                self.fill_menu(i, &self.more_scope);
            }
        }
    }

    /// The rows of one filter's menu: what narrowing means, a check row per word (the last word on cannot be
    /// switched off), and "clear" when it narrows.
    fn fill_menu(self: &Rc<Self>, i: usize, menu: &gtk::Box) {
        let ui = &self.filter_ui[i];
        widgets::clear(menu);
        let note = |text: &str| {
            let l = widgets::wrapping(text, &["t11", "muted"]);
            l.set_max_width_chars(1);
            l.set_margin_start(10);
            l.set_margin_end(10);
            l.set_margin_top(4);
            l.set_margin_bottom(6);
            l
        };
        match ui.slot {
            FilterSlot::Facet(facet) => {
                menu.append(&note(&facet.note()));
                let f = self.filters.borrow().clone();
                let last = f.on_words(facet).len() == 1;
                for w in facet.words() {
                    let on = f.is_on(facet, w);
                    let item = menu_row(&facet.word_label(w), on);
                    item.set_widget_name(&format!("filter-{}-{w}", facet.key()));
                    if on && last {
                        item.set_sensitive(false);
                        item.set_tooltip_text(Some(tr("At least one stays checked.")));
                    }
                    let me = Rc::downgrade(self);
                    let w = *w;
                    item.connect_clicked(move |_| {
                        if let Some(me) = me.upgrade() {
                            let changed = me.filters.borrow_mut().set(facet, w, !on);
                            if changed {
                                me.filters_changed();
                            }
                        }
                    });
                    menu.append(&item);
                }
                if facet == Facet::Scope {
                    // the spaces a person may see: no call of the service lists them
                    let r = hbox(8);
                    r.set_margin_start(10);
                    r.set_margin_end(10);
                    r.set_margin_top(4);
                    r.append(&label(tr("Spaces"), &["t12", "muted"]));
                    r.append(&widgets::spacer());
                    r.append(&kit::soon_chip(tr(
                        "Not available yet: the service has no call that lists the spaces you may see.",
                    )));
                    menu.append(&r);
                }
                if f.narrowed(facet) {
                    let line = hbox(0);
                    line.add_css_class("xdivider");
                    line.set_margin_top(4);
                    line.set_margin_bottom(2);
                    menu.append(&line);
                    let clear = menu_row(tr("Clear this filter"), false);
                    clear.set_widget_name(&format!("filter-{}-clear", facet.key()));
                    let me = Rc::downgrade(self);
                    clear.connect_clicked(move |_| {
                        if let Some(me) = me.upgrade() {
                            let changed = me.filters.borrow_mut().clear(facet);
                            if changed {
                                me.filters_changed();
                            }
                        }
                    });
                    menu.append(&clear);
                }
            }
            FilterSlot::Recorded => {
                menu.append(&note(&Recorded::note()));
                let now = self.filters.borrow().recorded();
                for r in Recorded::ALL {
                    let item = menu_row(&r.label(), r == now);
                    if r == now {
                        item.add_css_class("on");
                    }
                    let me = Rc::downgrade(self);
                    let pop = ui.button.popover();
                    item.connect_clicked(move |_| {
                        if let Some(p) = &pop {
                            p.popdown();
                        }
                        if let Some(me) = me.upgrade() {
                            let changed = me.filters.borrow_mut().set_recorded(r);
                            if changed {
                                me.filters_changed();
                            }
                        }
                    });
                    menu.append(&item);
                }
            }
        }
    }

    fn clear_filters(self: &Rc<Self>) {
        self.filters.borrow_mut().clear_all();
        self.filters_changed();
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
        self.node_tainted
            .set(matches!(&*self.inspected.borrow(), Inspected::Node(n) if n.tainted()));
        self.sync_inspector_frame();
        widgets::clear(&self.inspector);
        self.foot.borrow_mut().clear();
        self.why_note.set_visible(false);
        self.arrange_foot();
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
        tile.add_css_class("inspector-tile");
        tile.set_homogeneous(true);
        tile.set_valign(gtk::Align::Start);
        tile.append(&widgets::centered(icon(n.kind.icon(), 16, &["accent-fg"])));
        head.append(&tile);
        let col = vbox(2);
        col.set_hexpand(true);
        col.set_valign(gtk::Align::Center);
        let title = widgets::wrapping(&n.title, &["inspector-name", "semibold"]);
        title.set_widget_name("inspector-title");
        title.set_selectable(true);
        col.append(&title);
        col.append(&widgets::wrapping(&n.subtitle(), &["t11", "muted"]));
        head.append(&col);
        self.inspector.append(&head);

        let chips = explore::inspector_chips(n);
        if !chips.is_empty() {
            // chips keep their own width and wrap (a FlowBox would spread them over columns)
            let row = wrap_row(6, 6);
            row.set_widget_name("inspector-chips");
            for c in &chips {
                row.append(&badge(c));
            }
            self.inspector.append(&row);
        }
        if n.tainted() {
            let (t, x) = explore::taint_notice(&n.taint_kinds());
            let b = banner(Tone::Error, "alert", &t, &x);
            b.set_widget_name("taint-notice");
            self.inspector.append(&b);
        }
        if n.kind == NodeKind::Excerpt {
            self.excerpt_blocks(n);
        } else if let Some((text, origin)) = &n.summary {
            // an entity's summary (the design's "Resumo" box) and who wrote it
            self.inspector.append(&section_label(tr("Summary")));
            let b = vbox(8);
            b.add_css_class("state-box");
            b.set_widget_name("inspector-summary");
            let t = widgets::wrapping(text, &["t12"]);
            t.set_selectable(true);
            b.append(&t);
            if origin == "modelo" {
                b.append(&chip(&Chip::new(
                    tr("written by the model · hypothesis"),
                    Tone::Warn,
                )));
            }
            self.inspector.append(&b);
        }
        if let Some(a) = &n.assertion {
            self.inspector.append(&section_label(tr("Summary")));
            self.inspector.append(&widgets::wrapping(&a.text, &["t12"]));
            self.inspector.append(&parts::chain(&a.status));
            self.inspector
                .append(&parts::meter(&a.status, a.confidence));
        }
        if !n.aliases.is_empty() {
            self.inspector.append(&section_label(tr("Also called")));
            self.inspector
                .append(&widgets::wrapping(&n.aliases.join(" · "), &["t12"]));
        }
        // an excerpt has no assertions of its own (`show unit:` lists none): no empty "Afirmações · 0" for it
        if n.assertion.is_none() && n.kind != NodeKind::Excerpt {
            self.inspector
                .append(&section_label(&n.assertions_heading()));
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
            self.inspector.append(&section_label(&trf(
                "Evidence · {n}",
                &[("n", a.evidence.len().to_string())],
            )));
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
        if let Some(line) = explore::quarantine_line(n) {
            // the design's "1 trecho foi para a quarentena": the count the service gives, and the way there
            let q = gtk::Button::new();
            q.add_css_class("arow");
            q.set_widget_name("inspector-quarantine");
            let row = hbox(8);
            row.append(&icon("shield", 13, &["error-fg"]));
            let l = widgets::wrapping(&line, &["t12"]);
            l.set_hexpand(true);
            l.set_max_width_chars(1);
            row.append(&l);
            row.append(&icon("right", 12, &["muted"]));
            q.set_child(Some(&row));
            let ctx = self.ctx.clone();
            q.connect_clicked(move |_| ctx.go(super::Section::Quarantine));
            self.inspector.append(&q);
        }
        self.validity_block(n);
        self.provenance_block(n);
        let detail = button(tr("Open detail"), Kind::Secondary);
        detail.set_widget_name("btn-detail");
        let target = n.target.clone();
        let open = self.open_detail.clone();
        detail.connect_clicked(move |_| open(target.clone(), Vec::new()));
        // the design's "Esquecer…" is a plain text button; the confirmation is the forget screen's
        let forget = button(tr("Forget…"), Kind::Flat);
        forget.set_widget_name("btn-forget-node");
        let (target, name) = (n.target.clone(), n.title.clone());
        let ctx = self.ctx.clone();
        forget.connect_clicked(move |_| ctx.forget_target(&target, &name));
        let mut foot = Vec::new();
        let why = button(tr("Why do you believe this?"), Kind::Primary);
        why.set_widget_name("btn-why");
        // the "why" page is one assertion's: only an assertion opens it (its rows above open their own)
        match explore::why_target(n) {
            explore::WhyTarget::Fact(fact) => {
                let ctx = self.ctx.clone();
                why.connect_clicked(move |_| ctx.open_fact(super::Section::Why, &fact));
            }
            explore::WhyTarget::Off(reason) => {
                why.set_sensitive(false);
                why.set_tooltip_text(Some(&reason));
                self.why_note.set_text(&reason);
                self.why_note.set_visible(true);
            }
        }
        foot.push(why);
        for a in explore::actions(n) {
            foot.push(match a {
                explore::Action::OpenDetail => detail.clone(),
                explore::Action::Forget => forget.clone(),
            });
        }
        *self.foot.borrow_mut() = foot;
        self.arrange_foot();
    }

    /// The inspector's buttons: wide, "Por que você acredita nisso?" on its own line and the actions under it;
    /// narrow, the three side by side with short words (the design's "Por quê? · Detalhe · Esquecer…").
    fn arrange_foot(&self) {
        let foot = self.foot.borrow();
        for b in foot.iter() {
            widgets::detach(b);
        }
        widgets::detach(&self.why_note);
        widgets::clear(&self.inspector_foot);
        let Some((why, actions)) = foot.split_first() else {
            return;
        };
        let narrow = self.layout.get() == Layout::Narrow;
        why.set_label(if narrow {
            tr("Why?")
        } else {
            tr("Why do you believe this?")
        });
        for b in actions {
            if b.widget_name() == "btn-detail" {
                b.set_label(if narrow {
                    tr("Detail")
                } else {
                    tr("Open detail")
                });
            }
        }
        let row = hbox(8);
        row.set_widget_name("inspector-actions");
        row.set_homogeneous(true);
        // the reason a disabled "Por quê?" is off sits right by it: under it when wide, over the row when narrow
        if narrow {
            self.inspector_foot.append(&self.why_note);
            row.append(why);
        } else {
            self.inspector_foot.append(why);
            self.inspector_foot.append(&self.why_note);
        }
        for b in actions {
            row.append(b);
        }
        self.inspector_foot.append(&row);
    }

    /// "Validade": world time and record time of an assertion. An entity, a note or an excerpt has none in the
    /// service: the block says so and why, instead of vanishing.
    fn validity_block(&self, n: &NodeView) {
        let head = hbox(8);
        head.set_widget_name("inspector-validity");
        head.append(&section_label(tr("Validity")));
        match explore::validity_rows(n) {
            Ok(rows) => {
                self.inspector.append(&head);
                self.inspector
                    .append(&kv_grid("inspector-validity-rows", &rows));
            }
            Err(reason) => {
                let soon = kit::soon_chip(&reason);
                soon.set_valign(gtk::Align::Center);
                head.append(&soon);
                self.inspector.append(&head);
                let why = widgets::wrapping(&reason, &["t11", "muted"]);
                why.set_widget_name("inspector-validity-why");
                why.set_max_width_chars(1);
                self.inspector.append(&why);
            }
        }
    }

    /// "Procedência": where the node's content came from, one chip per provenance the service gives (the person's
    /// vault, an agent, a tool, outside content in coral).
    fn provenance_block(&self, n: &NodeView) {
        self.inspector.append(&section_label(tr("Provenance")));
        let words = n.provenance_shown();
        if words.is_empty() {
            let l = widgets::wrapping(
                tr("The service does not say where this came from."),
                &["t11", "muted"],
            );
            l.set_max_width_chars(1);
            self.inspector.append(&l);
            return;
        }
        let row = wrap_row(6, 6);
        row.set_widget_name("inspector-provenance");
        for w in &words {
            let mut c = parts::provenance_chip(w);
            c.text = explore::provenance_label(w);
            row.append(&chip(&c));
        }
        self.inspector.append(&row);
    }

    /// The body of an excerpt (`unit:<id>`): its text, where it lives, when the engine indexed it and whether facts
    /// come from it.
    fn excerpt_blocks(&self, n: &NodeView) {
        let info = n.excerpt.clone().unwrap_or_default();
        self.inspector.append(&section_label(tr("Excerpt")));
        let b = vbox(6);
        b.add_css_class("state-box");
        b.set_widget_name("inspector-excerpt");
        let text = n
            .summary
            .as_ref()
            .map(|(t, _)| t.as_str())
            .unwrap_or_default();
        if text.is_empty() {
            b.append(&widgets::wrapping(
                tr("The service sent no text for this excerpt."),
                &["t12", "muted"],
            ));
        } else {
            let t = widgets::wrapping(text, &["t12", "text2"]);
            t.set_selectable(true);
            b.append(&t);
        }
        if info.cut {
            b.append(&widgets::wrapping(
                tr("The service cut a long text here."),
                &["t11", "muted"],
            ));
        }
        self.inspector.append(&b);
        let kv = vbox(6);
        kv.set_widget_name("inspector-excerpt-facts");
        let place = info
            .place
            .clone()
            .unwrap_or_else(|| tr("In no note of the vault.").to_owned());
        kv.append(&parts::kv(tr("Where"), &place));
        if let Some(at) = &info.recorded_at {
            kv.append(&parts::kv(tr("Indexed"), &crate::dates::short(at)));
        }
        if let Some(f) = info.in_facts {
            kv.append(&parts::kv(
                tr("Facts"),
                if f {
                    tr("facts may be drawn from it")
                } else {
                    tr("no fact comes from it")
                },
            ));
        }
        self.inspector.append(&kv);
    }

    // ---- results

    fn render_results(self: &Rc<Self>) {
        widgets::clear(&self.list);
        widgets::clear(&self.cards);
        let phase = self.phase.borrow().clone();
        let rows = self.rows.borrow().clone();
        let loading = matches!(phase, SearchPhase::Loading { .. });
        self.list_count.set_text(&match &phase {
            SearchPhase::Done { total, capped, .. } => {
                explore::results_count(*total, *capped, rows.len())
            }
            _ => rows.len().to_string(),
        });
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
        let filtered = !self.filters.borrow().is_default();
        let empty = self.empty_text();
        if let Some((title, text)) = empty {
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
            if filtered && matches!(phase, SearchPhase::Done { .. }) {
                let clear = button(tr("Clear the filters"), Kind::Secondary);
                clear.set_widget_name("btn-clear-filters");
                clear.set_halign(gtk::Align::Center);
                let me = Rc::downgrade(self);
                clear.connect_clicked(move |_| {
                    if let Some(me) = me.upgrade() {
                        me.clear_filters();
                    }
                });
                b.append(&clear);
            }
            self.cards.append(&b);
            // the column beside the graph says it too (it was blank on the "Grafo" tab)
            let col = vbox(6);
            col.set_widget_name("results-column-state");
            col.set_margin_top(16);
            col.set_margin_start(12);
            col.set_margin_end(12);
            col.append(&widgets::wrapping(&title, &["t12", "semibold"]));
            col.append(&widgets::wrapping(&text, &["t11", "muted"]));
            if filtered && matches!(phase, SearchPhase::Done { .. }) {
                let clear = button(tr("Clear the filters"), Kind::Secondary);
                clear.add_css_class("small");
                clear.set_halign(gtk::Align::Start);
                let me = Rc::downgrade(self);
                clear.connect_clicked(move |_| {
                    if let Some(me) = me.upgrade() {
                        me.clear_filters();
                    }
                });
                col.append(&clear);
            }
            self.list.append(&col);
        }
        let selected = self.selected.borrow().clone();
        for (i, r) in rows.iter().enumerate() {
            let on = selected.is_some() && selected == r.target;
            self.list.append(&self.list_row(i, r, on));
            self.cards.append(&self.card(i, r, on));
        }
        if matches!(phase, SearchPhase::Done { more: true, .. }) {
            self.list.append(&self.more_button("results-more"));
            self.cards.append(&self.more_button("cards-more"));
        }
        let footer = match &phase {
            SearchPhase::Done {
                rows,
                ranking,
                total,
                loaded,
                capped,
                ..
            } if !rows.is_empty() => explore::results_footer(*loaded, *total, *capped, ranking),
            _ => String::new(),
        };
        self.list_footer.set_text(&footer);
        self.footer.set_text(&footer);
        self.sync_footers();
    }

    /// The line under the results shows once: at the foot of the results column, or under the cards when the
    /// column gives way.
    fn sync_footers(&self) {
        let has = !self.footer.text().is_empty();
        let column = self.list_col.is_visible();
        self.list_footer.set_visible(has && column);
        self.footer.set_visible(has && !column);
    }

    /// "Mostrar mais": the next page of the same search, appended.
    fn more_button(self: &Rc<Self>, name: &str) -> gtk::Button {
        let busy = self.loading_more.get();
        let b = button(
            if busy {
                tr("Loading…")
            } else {
                tr("Show more")
            },
            Kind::Secondary,
        );
        b.add_css_class("small");
        b.set_widget_name(name);
        b.set_halign(gtk::Align::Center);
        b.set_margin_top(8);
        b.set_margin_bottom(8);
        b.set_sensitive(!busy);
        let me = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.show_more();
            }
        });
        b
    }

    fn pick(self: &Rc<Self>, r: &ResultRow) {
        if let Some(t) = &r.target {
            self.select(t);
            self.focus_graph(t);
        }
    }

    // ---- the graph

    /// Focuses the graph on a result: its neighbourhood replaces the graph on screen.
    fn focus_graph(self: &Rc<Self>, target: &str) {
        *self.focused.borrow_mut() = Some(target.to_owned());
        let g = self.graph_gen.get() + 1;
        self.graph_gen.set(g);
        self.graph.set_loading();
        if self.layout.get() == Layout::Narrow {
            self.arrange_filters(true);
        }
        let asked = graph_request();
        let target = target.to_owned();
        let states = graph_states(&self.filters.borrow());
        *self.graph_asked.borrow_mut() = states.clone();
        super::extra::submit(&self.ctx, "explorer-graph", g, move |sock| {
            Ok(Answer {
                around: None,
                hood: first_hood(sock, &target, asked, &states),
            })
        });
    }

    /// What the results say when there are none (the search, or the filters, found nothing; or it failed).
    fn empty_text(&self) -> Option<(String, String)> {
        let filtered = !self.filters.borrow().is_default();
        match &*self.phase.borrow() {
            SearchPhase::Done { rows, query, .. } if rows.is_empty() && filtered => {
                Some(explore::filtered_empty_text(query))
            }
            p => explore::results_empty_text(p),
        }
    }

    /// "Sair do foco": the graph empties (on a narrow window the list comes back).
    fn leave_focus(self: &Rc<Self>) {
        let from = self.focused.borrow_mut().take();
        self.graph_gen.set(self.graph_gen.get() + 1);
        self.graph
            .clear(tr("Nothing in focus"), self.nothing_in_focus_text());
        if self.layout.get() == Layout::Narrow {
            self.arrange_filters(true);
        }
        // the inspector goes back to the result the focus came from, the one marked in the list (it showed the
        // last node picked in the graph)
        if let Some(t) = from {
            let listed = self
                .rows
                .borrow()
                .iter()
                .any(|r| r.target.as_deref() == Some(t.as_str()));
            if listed && self.selected.borrow().as_deref() != Some(t.as_str()) {
                self.select(&t);
            }
        }
    }

    fn on_graph(self: &Rc<Self>, generation: u64, r: Result<Answer, ApiError>) {
        if generation != self.graph_gen.get() {
            return;
        }
        let a = match r {
            Ok(a) => a,
            // the service could not be reached: the graph on screen (if any) stays, the refusal is a toast
            Err(e) if self.graph.has_graph() => {
                return self.ctx.toast(&explore::error_text(&e), Tone::Error);
            }
            Err(e) => return self.graph.set_failed(&explore::error_text(&e)),
        };
        match (a.around, a.hood) {
            (None, Ok(hood)) => {
                self.graph.set_graph(hood);
                if let Some(s) = self.selected.borrow().clone() {
                    self.graph.select_id(&s);
                }
            }
            (Some(id), Ok(hood)) => {
                if let Some(said) = self.graph.merge(hood, &id) {
                    self.ctx.toast(&said, Tone::Info);
                }
            }
            // a refused expansion keeps the graph on screen: the refusal is a toast
            (Some(id), Err(e)) => {
                self.graph.expansion_failed(&id);
                self.ctx.toast(&explore::error_text(&e), Tone::Error);
            }
            (None, Err(e)) if super::graph::nothing_found(&e) => self.graph.clear(
                tr("Nothing around it"),
                tr("This item is not linked to other nodes in the graph."),
            ),
            (None, Err(e)) => self.graph.set_failed(&explore::error_text(&e)),
        }
    }

    fn on_graph_event(self: &Rc<Self>, e: GraphEvent) {
        match e {
            GraphEvent::Selected(id) => self.select(&id),
            GraphEvent::Open(id) => (self.open_detail)(id, Vec::new()),
            GraphEvent::Expand(ask) => {
                let g = self.graph_gen.get();
                // the focus's next page keeps the first answer's size; a node's own neighbours come 50 at a time
                let limit = if ask.target == ask.around && ask.hops == 1 {
                    50
                } else {
                    graph_request().1
                };
                // the same states as the graph on screen
                let states = self.graph_asked.borrow().clone();
                super::extra::submit(&self.ctx, "explorer-graph", g, move |sock| {
                    Ok(Answer {
                        hood: crate::api::neighbors_in(
                            sock,
                            &ask.target,
                            ask.hops,
                            limit,
                            ask.offset,
                            &states,
                        ),
                        around: Some(ask.around),
                    })
                });
            }
            GraphEvent::Leave => self.leave_focus(),
            GraphEvent::Step(_) => {}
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
            let mut c = Chip::new(explore::taint_kind_label(k), Tone::Error);
            c.icon = Some("alert");
            row.append(&badge(&c));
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
            let mut c = Chip::new(
                trf("taint: {kind}", &[("kind", explore::taint_kind_label(k))]),
                Tone::Error,
            );
            c.icon = Some("alert");
            head.append(&badge(&c));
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
                &trf(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_answer_keeps_the_graph_while_its_result_is_listed() {
        let rows = ["nota-a.md", "nota-b.md", "ent-c"];
        // a node picked in the graph (not a row): the focus decides, and the graph stays
        assert!(keeps_screen(false, Some("nota-a.md"), Some("ent-x"), &rows));
        // "Mostrar mais" never moves the focus, whatever it is
        assert!(keeps_screen(true, Some("nota-z.md"), Some("ent-x"), &[]));
        // the focused result is gone (a filter left it out) and the pick is not a row: the first result opens
        assert!(!keeps_screen(
            false,
            Some("nota-z.md"),
            Some("ent-x"),
            &rows
        ));
        // nothing in focus, a row picked: it stays
        assert!(keeps_screen(false, None, Some("ent-c"), &rows));
        assert!(!keeps_screen(false, None, None, &rows));
    }

    #[test]
    fn the_filters_hide_graph_nodes_by_kind_and_scope_and_the_walk_takes_the_states() {
        use crate::explore::Status;
        use crate::graph_model::{Group, Node};
        let node = |kind: &str, state: Option<Status>, scope: &str| Node {
            id: kind.into(),
            name: kind.into(),
            kind: kind.into(),
            group: Group::of(kind),
            hop: 1,
            state,
            confidence: None,
            taint: Vec::new(),
            degree: 1,
            scope: scope.into(),
        };
        let mut f = Filters::default();
        assert!(graph_filter(&f).is_none(), "no filter, the whole graph");
        assert!(graph_states(&f).is_empty());
        // "Estado" is the walk's (the service follows only those edges), not a filter of the nodes on screen
        f.set(Facet::State, "hypothesis", false);
        assert!(graph_filter(&f).is_none());
        assert_eq!(graph_states(&f), ["record", "fact", "confirmed"]);
        f.set(Facet::Kind, "nota", false);
        f.set(Facet::Scope, "compartilhado", false);
        let keep = graph_filter(&f).unwrap();
        assert!(keep(&node("pessoa", Some(Status::Fact), "pessoal")));
        assert!(keep(&node("pessoa", Some(Status::Hypothesis), "pessoal")));
        assert!(!keep(&node("nota", Some(Status::Fact), "pessoal")));
        assert!(!keep(&node("pessoa", Some(Status::Fact), "compartilhado")));
        // what the menus do not name stays: an unknown kind, a space
        assert!(keep(&node("lugar", Some(Status::Fact), "pessoal")));
        assert!(keep(&node("pessoa", None, "espaco:casa")));
    }

    #[test]
    fn the_results_column_never_repeats_the_list_cards() {
        // beside the graph, on a wide window with room for it
        assert!(results_column_visible(Layout::Wide, 1640, true));
        // the "Lista" tab: its cards are the same rows, so the column gives way
        assert!(!results_column_visible(Layout::Wide, 1640, false));
        // short of room or narrow: never
        assert!(!results_column_visible(Layout::Wide, 900, true));
        assert!(!results_column_visible(Layout::Wide, 1280, true));
        // the inspector goes under the graph short of room, never under the list's cards on a wide window
        assert!(inspector_under(Layout::Wide, 860, true));
        assert!(!inspector_under(Layout::Wide, 860, false));
        assert!(!inspector_under(Layout::Wide, 1024, true));
        assert!(inspector_under(Layout::Narrow, 480, false));
        assert!(results_column_visible(Layout::Wide, 1340, true));
        assert!(!results_column_visible(Layout::Narrow, 480, true));
        assert!(!results_column_visible(Layout::Narrow, 480, false));
    }
}
