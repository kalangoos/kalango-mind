//! The graph (docs/TELAS.md §3.2 and §8.4): a native widget drawn with the snapshot — only what the GPU draws by itself
//! (rounded rectangles, borders, linear gradients for the edges, textures for the dashed rings and the icons; see
//! "drawing on the GPU" below), Pango layouts kept in a cache for the words — never a web view, a script library or one
//! picture of the whole graph. The force layout runs on its own thread with an iteration cap and sends the positions
//! back by channel; the interface thread only draws them. Drag a node or the background, scroll or pinch to zoom, click
//! to select, double-click (or Space) to bring a node's neighbours, Enter to open it; the arrows move between the
//! nodes, and a list of the neighbours stands in for the canvas (keyboard and screen readers). The Explorer and the
//! "Why" page use this same widget. The data, the layout and the camera are plain functions in [`crate::graph_model`].
//!
//! Development and measurement aids (never on in the real app): `KALANGO_MIND_GRAFO_MEDIR=<file.json>` writes the
//! layout time and, by stretch (the layout's animation, then the exercise's), the frame intervals, the canvas's
//! snapshot, the whole frame and what was drawn, with the renderer GTK picked. The others only work along with it,
//! once the layout ends: `KALANGO_MIND_GRAFO_EXERCICIO=<s>` drags and zooms by itself for that long (the frames of a
//! person moving around, measured the same way; see [`exercise_camera`]); `KALANGO_MIND_GRAFO_BANCO=<n>` draws an
//! exercise of `n / 60` s as `n` frames off the screen with the window's renderer, and
//! `KALANGO_MIND_GRAFO_FOTO=<prefix>` keeps a picture of each stretch. `KALANGO_MIND_GRAFO_NOS=<n>` and
//! `KALANGO_MIND_GRAFO_ESTADOS=<h>,<r>` (in `browse`) bring a graph of `n` nodes and mark `h` % of its nodes and edges
//! as hypotheses and `r` % as records. docs/DESEMPENHO.md has the numbers.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, graphene, gsk, pango};

use super::widgets::{self, hbox, icon, label, vbox};
use crate::explore::{self, Status};
use crate::graph_model::{
    self as gm, Ask, Camera, Graph, Group, Hood, Rect, StepTarget, WhyPath, P,
};
use crate::i18n::{tr, trf};
use crate::icon_data::ICONS;

pub const CSS: &str = r#"
.graph-canvas { background: @k_sunken; border: 1px solid @k_border; border-radius: 6px; }
.graph-canvas:focus-visible { outline: 2px solid alpha(@k_accent, 0.7); outline-offset: -3px; }
.graph-float { background: @k_surface; border: 1px solid @k_border; border-radius: 6px; }
.graph-focus-bar { min-height: 34px; padding: 0 6px 0 10px; }
.graph-focus-bar label { font-size: 12px; }
.graph-leave { min-height: 24px; padding: 0 8px; border-radius: 4px; background: @k_control; background-image: none; border: none; box-shadow: none; color: @k_text2; font-size: 11px; font-weight: 500; }
.graph-leave:hover { background: @k_raised; }
.graph-divider { background: @k_border; min-width: 1px; min-height: 16px; }
.graph-zoom { padding: 2px; }
.graph-zoom button, .graph-tool { min-width: 30px; min-height: 30px; padding: 0; border-radius: 4px; background: none; background-image: none; border: none; box-shadow: none; color: @k_text2; }
.graph-zoom button:hover, .graph-tool:hover, .graph-tool:checked { background: @k_control; }
.graph-zoom .graph-divider { min-width: 22px; min-height: 1px; margin: 0 4px; }
.graph-tools { padding: 2px; }
.graph-legend { padding: 7px 9px 9px 9px; }
.graph-legend-title { font-size: 10px; font-weight: 600; color: @k_muted; }
.graph-legend-item { font-size: 11px; color: @k_text2; }
.chip.graph-legend-chip { min-height: 14px; border-width: 0; padding: 0 6px 0 5px; font-size: 10px; font-weight: 600; border-radius: 99px; }
.graph-legend-button { min-height: 24px; padding: 0 8px; border-radius: 4px; background: @k_surface; background-image: none; border: 1px solid @k_border; box-shadow: none; color: @k_text2; font-size: 11px; font-weight: 400; }
.graph-legend-button:checked { border-color: @k_accent; }
.graph-tools.on { background: alpha(@k_accent, 0.18); border-color: @k_accent; }
.graph-tools.on .graph-tool, .graph-tools.on .graph-tool:hover, .graph-tools.on .graph-tool:checked { background: none; color: @k_accent_text; }
.graph-list { padding: 12px; }
.graph-list-title { font-size: 13px; font-weight: 600; }
.graph-list-count, .graph-list-note, .graph-list-keys, .graph-list-sub { font-size: 11px; color: @k_muted; }
button.graph-action { min-height: 28px; padding: 0 10px; border-radius: 4px; background: @k_control; background-image: none; border: none; box-shadow: none; color: @k_text; font-size: 12px; font-weight: 500; }
button.graph-action:hover { background: @k_raised; }
.graph-list-divider { background: @k_border; min-height: 1px; }
.graph-list list { background: none; color: @k_text; }
.graph-list row { border-radius: 4px; padding: 6px 8px; margin-bottom: 2px; background: none; outline: none; }
.graph-list row:selected, .graph-list row:hover, .graph-list row:focus { background: @k_surface2; }
.graph-list-name { font-size: 12px; font-weight: 500; }
.graph-type { min-width: 20px; min-height: 20px; border-radius: 99px; color: @k_accent_fg; }
.graph-type.person { background: @k_blue; }
.graph-type.project { background: @k_accent; }
.graph-type.note { background: @k_cream; }
.graph-type.concept { background: @k_purple; }
.graph-type.place { background: @k_text2; }
.graph-type.episode { background: @k_dim; }
.graph-pick { padding: 6px 6px 6px 8px; }
.graph-pick-name { font-size: 12px; font-weight: 600; }
.graph-pick-sub { font-size: 11px; color: @k_muted; }
.graph-status-icon { min-width: 48px; min-height: 48px; border-radius: 8px; background: @k_surface2; color: @k_accent_text; }
.graph-status-title { font-size: 15px; font-weight: 600; }
.graph-status-text { font-size: 12px; color: @k_text2; }
"#;

/// Below this zoom the faded context is drawn without names (a sea of dots); the nodes drawn in full keep theirs
/// ([`NEAR_SCALE`]). A narrow canvas lays the nodes out closer (`graph_model::spread_for`), so a neighbourhood the
/// size of the design's opens near 1.
const NAMES_FROM: f64 = 0.45;

/// The smallest scale the nodes drawn in full (the neighbourhood, the "Why" path) show at on screen: below this
/// zoom their names stay at 9 px (12 px × 0.75), while the faded context shrinks with the zoom (to dots under
/// [`NAMES_FROM`]). Hundreds of nodes push the neighbours out, and the opening view zooms out to show them all.
const NEAR_SCALE: f64 = 0.75;

/// How far the opening view zooms out to show the nodes drawn in full ([`NEAR_SCALE`] keeps them readable).
const FRAME_FLOOR: f64 = 0.2;

/// The opening view takes the faded context in too when the whole graph fits at this zoom or more (the canvas is
/// filled, the nodes about the design's size).
const WHOLE_FROM: f64 = 0.85;

/// Below this zoom the dashed edges (hypotheses, records) are drawn as solid lines, with the same colour, alpha and
/// width: a level of detail the person approved on 2026-12-11. At the dense far view (zoom 0,5, 2 000 nodes) the
/// dashes' pieces were most of a frame's render nodes (docs/DESEMPENHO.md, "O grafo do app"); from here up, where the
/// edges' words show too, the dashes come back. The design's frames are at the normal zoom, dashed.
const DASHES_FROM: f64 = 0.6;

/// The dashes an edge whose state draws `dash` is drawn with at `zoom`: none below [`DASHES_FROM`].
fn edge_dash(dash: &'static [f32], zoom: f64) -> &'static [f32] {
    if zoom < DASHES_FROM {
        &[]
    } else {
        dash
    }
}

/// What the person did in the graph, for the page around it.
#[derive(Clone, Debug, PartialEq)]
pub enum GraphEvent {
    /// A node was selected (the inspector shows it).
    Selected(String),
    /// Open the node's detail (Enter, the list's "Abrir detalhe", the "Why" page's picked node).
    Open(String),
    /// Bring the node's neighbours (double click, Space, the list's button): its own first hop the first time, then
    /// the next page of the same walk.
    Expand(Ask),
    /// "Sair do foco".
    Leave,
    /// A step of the "Why" path was picked (from 0).
    Step(usize),
}

/// Which page the graph is on: the Explorer focuses on a node; "Why" highlights a belief's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Explorer,
    Why,
}

/// The colours, from the Design System's tokens (the same file the CSS uses).
#[derive(Clone)]
struct Palette {
    border: gdk::RGBA,
    surface: gdk::RGBA,
    base: gdk::RGBA,
    /// The canvas's own fill (a step's dot on its edge is ringed with it).
    sunken: gdk::RGBA,
    text: gdk::RGBA,
    text2: gdk::RGBA,
    muted: gdk::RGBA,
    dim: gdk::RGBA,
    accent: gdk::RGBA,
    accent_fg: gdk::RGBA,
    teal: gdk::RGBA,
    gold: gdk::RGBA,
    coral: gdk::RGBA,
    blue: gdk::RGBA,
    cream: gdk::RGBA,
    purple: gdk::RGBA,
}

impl Palette {
    fn load() -> Palette {
        let css = if crate::style::wants_light() {
            crate::style::LIGHT
        } else {
            crate::style::DARK
        };
        let get = |name: &str| -> gdk::RGBA {
            css.lines()
                .find_map(|l| {
                    let rest = l.trim().strip_prefix("@define-color ")?;
                    let (n, v) = rest.split_once(' ')?;
                    if n != name {
                        return None;
                    }
                    gdk::RGBA::parse(v.trim().trim_end_matches(';')).ok()
                })
                .unwrap_or(gdk::RGBA::new(1.0, 0.0, 1.0, 1.0))
        };
        Palette {
            border: get("k_border"),
            surface: get("k_surface"),
            base: get("k_base"),
            sunken: get("k_sunken"),
            text: get("k_text"),
            text2: get("k_text2"),
            muted: get("k_muted"),
            dim: get("k_dim"),
            accent: get("k_accent"),
            accent_fg: get("k_accent_fg"),
            teal: get("k_teal"),
            gold: get("k_gold"),
            coral: get("k_coral"),
            blue: get("k_blue"),
            cream: get("k_cream"),
            purple: get("k_purple"),
        }
    }

    fn group(&self, g: Group) -> &gdk::RGBA {
        match g {
            Group::Person => &self.blue,
            Group::Project => &self.accent,
            Group::Note => &self.cream,
            Group::Concept => &self.purple,
            Group::Place => &self.text2,
            Group::Episode => &self.dim,
        }
    }
}

/// How a node's border is drawn, by its state (the design's "Estado"): colour, width, dashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ring {
    Fact,
    Confirmed,
    Hypothesis,
    Record,
}

impl Ring {
    fn of(s: Option<&Status>) -> Ring {
        match s {
            Some(Status::Confirmed) => Ring::Confirmed,
            Some(Status::Hypothesis) => Ring::Hypothesis,
            Some(Status::Record) => Ring::Record,
            _ => Ring::Fact,
        }
    }
    fn width(self) -> f64 {
        match self {
            Ring::Confirmed => 2.0,
            Ring::Record => 1.0,
            _ => 1.5,
        }
    }
    fn dash(self) -> &'static [f32] {
        match self {
            Ring::Hypothesis => &[4.0, 3.0],
            Ring::Record => &[1.5, 2.5],
            _ => &[],
        }
    }
    fn color(self, p: &Palette) -> gdk::RGBA {
        match self {
            Ring::Fact => p.text2,
            Ring::Confirmed => p.teal,
            Ring::Hypothesis => p.gold,
            Ring::Record => p.dim,
        }
    }
}

fn font(family: &str, weight: pango::Weight, px: f64) -> pango::FontDescription {
    let mut f = pango::FontDescription::new();
    f.set_family(family);
    f.set_weight(weight);
    f.set_absolute_size(px * f64::from(pango::SCALE));
    f
}

fn text_layout(
    w: &impl IsA<gtk::Widget>,
    text: &str,
    f: &pango::FontDescription,
    max: Option<f64>,
) -> (pango::Layout, P) {
    let l = w.create_pango_layout(Some(text));
    l.set_font_description(Some(f));
    if let Some(m) = max {
        l.set_width((m * f64::from(pango::SCALE)) as i32);
        l.set_ellipsize(pango::EllipsizeMode::End);
    }
    let (_, logical) = l.extents();
    let size = (
        f64::from(logical.width()) / f64::from(pango::SCALE),
        f64::from(logical.height()) / f64::from(pango::SCALE),
    );
    (l, size)
}

/// One node's drawing, measured once: its words, its marks and its size (the design's "nó": 33 px tall, the type
/// circle, the name, the number or the check, the taint mark; the focus is a size up).
struct Look {
    name: pango::Layout,
    name_size: P,
    number: Option<(pango::Layout, P)>,
    check: bool,
    chip: Option<(pango::Layout, P)>,
    ring: Ring,
    /// The type circle's diameter (20, 22 for the focus).
    d: f64,
    /// top, right, bottom, left
    pad: (f64, f64, f64, f64),
    size: P,
}

/// The longest a node's name may be drawn (it is cut with "…").
const NAME_MAX: f64 = 240.0;
const GAP: f64 = 7.0;
const CHECK: P = (8.0, 6.0);
const CHIP_H: f64 = 14.0;

fn look(w: &impl IsA<gtk::Widget>, n: &gm::Node, big: bool) -> Look {
    let ring = Ring::of(n.state.as_ref());
    let (name, name_size) = text_layout(
        w,
        &n.name,
        &if big {
            font("Inter", pango::Weight::Semibold, 13.0)
        } else {
            font("Inter", pango::Weight::Medium, 12.0)
        },
        Some(NAME_MAX),
    );
    let number = n.number().map(|t| {
        text_layout(
            w,
            &t,
            &font("JetBrains Mono", pango::Weight::Normal, 11.0),
            None,
        )
    });
    let check = ring == Ring::Confirmed;
    let chip = n.taint.first().map(|k| {
        text_layout(
            w,
            &explore::taint_kind_label(k),
            &font("Inter", pango::Weight::Semibold, 10.0),
            None,
        )
    });
    let (d, pad) = if big {
        (22.0, (6.0, 14.0, 6.0, 7.0))
    } else {
        (20.0, (5.0, 12.0, 5.0, 6.0))
    };
    let sw = ring.width();
    let mut width = sw + pad.3 + d + GAP + name_size.0.ceil();
    if let Some((_, s)) = &number {
        width += GAP + s.0.ceil();
    }
    if check {
        width += GAP + CHECK.0;
    }
    if let Some((_, s)) = &chip {
        width += GAP + chip_width(s.0);
    }
    width += pad.1 + sw;
    Look {
        name,
        name_size,
        number,
        check,
        chip,
        ring,
        d,
        pad,
        size: (width, sw + pad.0 + d + pad.2 + sw),
    }
}

/// The taint mark: padding 1/6/1/5, the alert icon (7,5 px), 3 px, the word.
fn chip_width(text: f64) -> f64 {
    5.0 + 7.5 + 3.0 + text.ceil() + 6.0
}

/// An edge's words, measured once: the pill (Inter 10 Medium, padding 2/7, 1 px border) or, on the "Why" path,
/// the step pill (Inter 11 SemiBold, the step's number in an 18 px circle).
struct Tag {
    text: pango::Layout,
    text_size: P,
    number: Option<(pango::Layout, P)>,
    size: P,
}

fn tag(w: &impl IsA<gtk::Widget>, words: &str, steps: Option<&str>) -> Tag {
    match steps {
        None => {
            let (text, s) = text_layout(
                w,
                words,
                &font("Inter", pango::Weight::Medium, 10.0),
                Some(180.0),
            );
            Tag {
                size: (1.0 + 7.0 + s.0.ceil() + 7.0 + 1.0, 18.0),
                text,
                text_size: s,
                number: None,
            }
        }
        Some(numbers) => {
            let (text, s) = text_layout(
                w,
                words,
                &font("Inter", pango::Weight::Semibold, 11.0),
                Some(200.0),
            );
            let (nl, ns) = text_layout(w, numbers, &font("Inter", pango::Weight::Bold, 10.0), None);
            let circle = (ns.0.ceil() + 8.0).max(18.0);
            let width = if numbers.is_empty() {
                1.5 + 9.0 + s.0.ceil() + 9.0 + 1.5
            } else {
                1.5 + 4.0 + circle + 6.0 + s.0.ceil() + 9.0 + 1.5
            };
            Tag {
                size: (width, 27.0),
                text,
                text_size: s,
                number: (!numbers.is_empty()).then_some((nl, ns)),
            }
        }
    }
}

/// What one frame of the canvas drew (the size of its snapshot), for `KALANGO_MIND_GRAFO_MEDIR`.
#[derive(Clone, Copy, Default)]
struct Drawn {
    /// Nodes drawn in full (pill, circle, icon, name).
    full: usize,
    /// Nodes drawn as a dot (far out).
    dots: usize,
    edges: usize,
    /// The edges' words.
    words: usize,
    /// Pango layouts appended (each a text node).
    texts: usize,
    /// The time the edges and their words took in the snapshot, and the nodes (microseconds).
    edges_us: usize,
    nodes_us: usize,
    /// The render nodes of the whole frame (counted in `KALANGO_MIND_GRAFO_BANCO` only).
    nodes: NodeCount,
}

/// A frame's render nodes: all of them, and of those the gradients, textures, colours and texts.
#[derive(Clone, Copy, Default)]
struct NodeCount {
    all: usize,
    gradients: usize,
    textures: usize,
    colors: usize,
    texts: usize,
}

/// Counts `n` and the nodes under it into `c`.
fn count_nodes(n: &gsk::RenderNode, c: &mut NodeCount) {
    use gsk::RenderNodeType as T;
    c.all += 1;
    match n.node_type() {
        T::LinearGradientNode | T::RepeatingLinearGradientNode => c.gradients += 1,
        T::TextureNode | T::TextureScaleNode => c.textures += 1,
        T::ColorNode => c.colors += 1,
        T::TextNode => c.texts += 1,
        _ => {}
    }
    if let Some(n) = n.downcast_ref::<gsk::ContainerNode>() {
        for i in 0..n.n_children() {
            count_nodes(&n.child(i), c);
        }
    } else if let Some(n) = n.downcast_ref::<gsk::OpacityNode>() {
        count_nodes(&n.child(), c);
    } else if let Some(n) = n.downcast_ref::<gsk::ClipNode>() {
        count_nodes(&n.child(), c);
    } else if let Some(n) = n.downcast_ref::<gsk::RoundedClipNode>() {
        count_nodes(&n.child(), c);
    } else if let Some(n) = n.downcast_ref::<gsk::TransformNode>() {
        count_nodes(&n.child(), c);
    } else if let Some(n) = n.downcast_ref::<gsk::DebugNode>() {
        count_nodes(&n.child(), c);
    }
}

/// The frames of one stretch (the layout's animation, a drag, a zoom), for `KALANGO_MIND_GRAFO_MEDIR`.
#[derive(Default)]
struct Stretch {
    /// The canvas's `snapshot` (ms).
    snapshots: Vec<f64>,
    /// The whole frame on the interface thread, from the frame clock's "before-paint" to its "after-paint": the
    /// tick, the size allocation, every widget's snapshot and the renderer's work (ms).
    frames: Vec<f64>,
    /// From one frame to the next, by the frame clock (ms). GTK smooths its frame time onto the display's refresh,
    /// so these are whole refreshes (16,7 ms, 33,3 ms…).
    intervals: Vec<f64>,
    /// From one frame's end to the next one's, by the wall clock (ms): with `GDK_DEBUG=no-vsync` (frames as fast as
    /// they can be drawn) the frame clock's intervals say nothing, these say how fast.
    walls: Vec<f64>,
    drawn: Vec<Drawn>,
}

/// The frame times, for `KALANGO_MIND_GRAFO_MEDIR`: by stretch, in the order they came.
#[derive(Default)]
struct Stats {
    stretches: Vec<(&'static str, Stretch)>,
    /// The stretch the frames go to now (none: they are not kept).
    phase: Option<&'static str>,
    last_frame: Option<i64>,
    frame_start: Option<Instant>,
    /// When the last frame the canvas drew in ended (none: the next one starts a run).
    last_paint: Option<Instant>,
    /// The canvas drew in the frame under way.
    drew: bool,
    /// The display's refresh interval, as the frame clock last said (ms).
    refresh_ms: f64,
    renderer: String,
    layout_ms: f64,
    layout_steps: usize,
    looks_ms: f64,
}

impl Stats {
    /// The frames go to stretch `phase` from now on (none: they are not kept). A new stretch starts its intervals
    /// afresh: the time between two stretches (the wait after the layout, say) is no frame's.
    fn enter(&mut self, phase: Option<&'static str>) {
        if self.phase != phase {
            self.last_frame = None;
            self.last_paint = None;
        }
        self.phase = phase;
    }

    /// The stretch under way, when one is.
    fn now(&mut self) -> Option<&mut Stretch> {
        let name = self.phase?;
        match self.stretches.iter().position(|(n, _)| *n == name) {
            Some(i) => Some(&mut self.stretches[i].1),
            None => {
                self.stretches.push((name, Stretch::default()));
                self.stretches.last_mut().map(|s| &mut s.1)
            }
        }
    }
}

fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() as f64 - 1.0) * p).round() as usize]
}

/// p50, p95, p99 and the largest, for the measurement's JSON.
fn spread_of(v: &[f64]) -> serde_json::Value {
    serde_json::json!({
        "p50": percentile(v, 0.5),
        "p95": percentile(v, 0.95),
        "p99": percentile(v, 0.99),
        "max": v.iter().copied().fold(0.0, f64::max),
    })
}

/// Everything the canvas draws.
struct Scene {
    mode: Mode,
    graph: Graph,
    pos: Vec<P>,
    looks: Vec<Look>,
    tags: Vec<Option<Tag>>,
    /// Each edge's bend ([`gm::pair_bends`]): the edges between two nodes, either way, on different curves.
    bends: Vec<f64>,
    /// The nodes whose expansion was asked and has not come back: a second ask is not sent (a double click twice,
    /// Space held down).
    expanding: HashSet<String>,
    /// The narrow "Why": the graph alone, without the zoom over it.
    bare: bool,
    /// What floats over the canvas (focus bar, zoom, legend, list…), in canvas coordinates: the edges' words keep
    /// out from under it.
    covers: Vec<Rect>,
    /// Nodes drawn faded (the context: farther than the focus's neighbours, or off the "Why" path).
    faded: Vec<bool>,
    /// Nodes drawn a size up (the focus).
    big: HashSet<usize>,
    pinned: Vec<bool>,
    camera: Camera,
    /// An eased move of the camera (from, to, start).
    easing: Option<(Camera, Camera, Instant)>,
    /// The person moved the camera: the layout stops refitting it.
    moved: bool,
    /// The person asked for the whole graph (the fit button): a resize keeps it whole.
    whole: bool,
    selected: Option<usize>,
    path: WhyPath,
    /// The "Why" page's current step on a narrow window (from 0): earlier steps are done, later ones faded.
    step: Option<usize>,
    /// The step whose word was just clicked (from 0): its word is lit (the accent at 22 %) while its card's outline
    /// lasts.
    lit: Option<usize>,
    /// The list of neighbours covers the canvas (the design's 1 024 and 480 px screens): no minimap under it.
    covered: bool,
    narrow: bool,
    palette: Palette,
    /// The steps' words as last drawn (world units, for a click on one), their step, and how far each sits from its
    /// edge.
    step_hits: Vec<(Rect, usize, f64)>,
    /// Where each step's trace meets its edge (the step from 0, the point in world coordinates): the dot of a word
    /// set beside its edge.
    step_dots: Vec<(usize, P)>,
    layout_running: bool,
    /// What the last frame drew (for the measurement).
    drawn: Drawn,
    /// Device pixels per canvas pixel (the surface's scale, fractional under a fractional monitor scale).
    device_scale: f64,
    /// Where the canvas's corner sits on its surface (canvas pixels): with the scale, where a point falls on the
    /// device's pixels.
    device_origin: P,
    /// The icons as pictures, by size, colour and offset (see [`IconCache`]).
    icons: RefCell<IconCache>,
    /// The dashed rings as pictures (see [`RingCache`]).
    rings: RefCell<RingCache>,
    /// The zoom and the device's scale the last frame was drawn at: when they move, the icons' stand-ins.
    drawn_zoom: Option<(f64, f64)>,
    /// The camera and the canvas's place on the surface the last frame was drawn at: when they move (or the layout
    /// runs), the rings are not put on whole pixels ([`RingCache`]).
    drawn_view: Option<(Camera, P)>,
}

impl Scene {
    fn new(mode: Mode) -> Scene {
        Scene {
            mode,
            graph: Graph::default(),
            pos: Vec::new(),
            looks: Vec::new(),
            tags: Vec::new(),
            bends: Vec::new(),
            expanding: HashSet::new(),
            bare: false,
            covers: Vec::new(),
            faded: Vec::new(),
            big: HashSet::new(),
            pinned: Vec::new(),
            camera: Camera::default(),
            easing: None,
            moved: false,
            whole: false,
            selected: None,
            path: WhyPath::default(),
            step: None,
            lit: None,
            covered: false,
            narrow: false,
            palette: Palette::load(),
            step_hits: Vec::new(),
            step_dots: Vec::new(),
            layout_running: false,
            drawn: Drawn::default(),
            device_scale: 1.0,
            device_origin: (0.0, 0.0),
            icons: RefCell::new(IconCache::default()),
            rings: RefCell::new(RingCache::default()),
            drawn_zoom: None,
            drawn_view: None,
        }
    }

    fn sizes(&self) -> Vec<P> {
        self.looks.iter().map(|l| l.size).collect()
    }

    /// How much node `i` is drawn larger than its world size: a node drawn in full keeps [`NEAR_SCALE`] on screen
    /// when the camera is farther out; the faded ones 1.
    fn node_scale(&self, i: usize) -> f64 {
        let z = self.camera.zoom;
        if z > 0.0 && z < NEAR_SCALE && !self.faded.get(i).copied().unwrap_or(true) {
            NEAR_SCALE / z
        } else {
            1.0
        }
    }

    /// How far out of the selected node its ring is drawn (local units): 5,5 round the Explorer's, 4 round the node
    /// picked on the "Why" page (the design's "anel").
    fn ring_out(&self) -> f64 {
        if self.mode == Mode::Why {
            4.0
        } else {
            5.5
        }
    }

    /// What the selected node's ring covers (world units), 1 px more: a step's trace dot keeps clear of it.
    fn ring_rect(&self) -> Option<Rect> {
        let i = self.selected?;
        Some(
            self.node_rect(i)
                .grown((self.ring_out() + 1.0) * self.node_scale(i)),
        )
    }

    /// Node `i` as drawn (world units): its world size, larger by [`Self::node_scale`].
    fn node_rect(&self, i: usize) -> Rect {
        let k = self.node_scale(i);
        let (w, h) = self.looks[i].size;
        Rect::around(self.pos[i], (w * k, h * k))
    }

    /// The node under the canvas point `at`, as drawn: the selected one on top, then the nodes drawn in full,
    /// then the faded context (its dot only, when far out). Nothing over the minimap, which is drawn over them.
    fn node_at(&self, at: P, (w, h): (f64, f64)) -> Option<usize> {
        if self.minimap_area(w, h).is_some_and(|m| m.contains(at)) {
            return None;
        }
        let far = |i: usize| self.faded.get(i).copied().unwrap_or(false);
        let dots = self.camera.zoom < NAMES_FROM;
        let rects: Vec<Rect> = (0..self.pos.len())
            .map(|i| {
                if far(i) && dots {
                    let r = self.looks[i].d / 2.0 + 3.0;
                    Rect::around(self.pos[i], (2.0 * r, 2.0 * r))
                } else {
                    self.node_rect(i)
                }
            })
            .collect();
        // `draw_nodes`' layers: the faded ones, the rest, the ones drawn larger than the zoom, the selection
        let layer = |i: usize| match (far(i), self.node_scale(i) > 1.0) {
            (true, _) => 0,
            (false, false) => 1,
            (false, true) => 2,
        };
        let order = gm::top_down(self.pos.len(), self.selected, layer)
            .into_iter()
            .filter(|&i| !self.tucked(i));
        gm::hit_first(&rects, order, self.camera.to_world(at))
    }

    fn recompute_faded(&mut self) {
        let n = self.graph.nodes.len();
        self.faded = match self.mode {
            Mode::Explorer => (0..n).map(|i| !self.graph.is_near(i)).collect(),
            Mode::Why => (0..n)
                .map(|i| !self.path.nodes.contains(&i) && !self.graph.focus.contains(&i))
                .collect(),
        };
    }

    /// The part of the canvas the graph is fitted into (clear of the focus bar, the legend and the zoom).
    fn fit_area(&self, w: f64, h: f64) -> Rect {
        let (left, top, right, bottom) = match (self.mode, self.narrow) {
            (Mode::Explorer, false) => (24.0, 60.0, 64.0, 150.0),
            // under the focus bar; clear of the zoom (bottom right) and of "Legenda" (bottom left)
            (Mode::Explorer, true) => (14.0, 58.0, 58.0, 48.0),
            (Mode::Why, false) => (28.0, 28.0, 64.0, 28.0),
            // the narrow "Why" has only the list's button over it (bottom right); a narrow canvas on a wider window,
            // the zoom and the list's button (bottom right)
            (Mode::Why, true) if self.bare => (14.0, 14.0, 14.0, 56.0),
            (Mode::Why, true) => (14.0, 14.0, 58.0, 14.0),
        };
        Rect {
            x: left,
            y: top,
            w: (w - left - right).max(40.0),
            h: (h - top - bottom).max(40.0),
        }
    }

    /// The camera a graph opens with: the whole graph when it fits at [`WHOLE_FROM`]; else the nodes drawn in full
    /// (the focus's neighbourhood, the "Why" path) in view, the faded context running past the edges as in the
    /// design. A neighbourhood that only fits farther out (hundreds of nodes pushing the neighbours out) is still
    /// framed, down to [`FRAME_FLOOR`]: its nodes keep [`NEAR_SCALE`] on screen, and the context shrinks. Past that,
    /// centred on the focus (or the path) at [`FRAME_FLOOR`]; the list of neighbours names them all.
    fn fitted(&self, w: f64, h: f64) -> Camera {
        let whole = self.fitted_whole(w, h);
        if whole.zoom >= WHOLE_FROM {
            return whole;
        }
        let main: Vec<usize> = (0..self.pos.len())
            .filter(|&i| !self.faded.get(i).copied().unwrap_or(false))
            .collect();
        let pick: Vec<usize> = if main.is_empty() {
            (0..self.pos.len()).collect()
        } else {
            main
        };
        let pos: Vec<P> = pick.iter().map(|&i| self.pos[i]).collect();
        let sizes: Vec<P> = pick.iter().map(|&i| self.looks[i].size).collect();
        let Some(b) = gm::bounds(&pos, &sizes) else {
            return Camera::default();
        };
        let area = self.fit_area(w, h);
        let mut cam = Camera::fit(&b, &area);
        if (FRAME_FLOOR..NEAR_SCALE).contains(&cam.zoom) {
            // the nodes drawn in full show larger than this zoom (`node_scale`): the area gives them that room
            let grow = NEAR_SCALE - cam.zoom;
            let (mw, mh) = sizes
                .iter()
                .fold((0.0_f64, 0.0_f64), |(a, b), s| (a.max(s.0), b.max(s.1)));
            let (dx, dy) = (grow * mw / 2.0, grow * mh / 2.0);
            let inner = Rect {
                x: area.x + dx,
                y: area.y + dy,
                w: (area.w - 2.0 * dx).max(40.0),
                h: (area.h - 2.0 * dy).max(40.0),
            };
            cam = Camera::fit(&b, &inner);
        }
        if cam.zoom >= FRAME_FLOOR {
            return cam;
        }
        let centre = match self.mode {
            Mode::Explorer => self
                .selected
                .or_else(|| self.graph.focus.first().copied())
                .map(|i| Rect::around(self.pos[i], self.looks[i].size)),
            Mode::Why => {
                let on: Vec<usize> = self.path.nodes.iter().copied().collect();
                let pos: Vec<P> = on.iter().map(|&i| self.pos[i]).collect();
                let sizes: Vec<P> = on.iter().map(|&i| self.looks[i].size).collect();
                gm::bounds(&pos, &sizes)
            }
        }
        .unwrap_or(b);
        let mut c = Camera::fit(&centre, &area);
        if c.zoom > FRAME_FLOOR {
            c.zoom_at(
                FRAME_FLOOR / c.zoom,
                (area.x + area.w / 2.0, area.y + area.h / 2.0),
            );
        }
        c
    }

    /// The camera when the person has not moved it: the opening one, or the whole graph after the fit button.
    fn resting(&self, w: f64, h: f64) -> Camera {
        if self.whole {
            self.fitted_whole(w, h)
        } else {
            self.fitted(w, h)
        }
    }

    /// The whole graph in view, the faded context too (the "fit" button, the 0 key).
    fn fitted_whole(&self, w: f64, h: f64) -> Camera {
        match gm::bounds(&self.pos, &self.sizes()) {
            Some(b) => Camera::fit(&b, &self.fit_area(w, h)),
            None => Camera::default(),
        }
    }

    /// A node's place on the screen (relative to the canvas).
    fn screen_rect(&self, i: usize) -> Rect {
        self.camera.rect_to_screen(&self.node_rect(i))
    }

    /// A faded context node mostly under what floats over the canvas (focus bar, zoom, list, minimap): not drawn
    /// and not clicked, so no cut end of it shows past the float's edge. The selection is always drawn.
    fn tucked(&self, i: usize) -> bool {
        self.faded.get(i).copied().unwrap_or(false)
            && self.selected != Some(i)
            && gm::covered_share(&self.screen_rect(i), &self.covers) > 0.5
    }

    fn edge_style(&self, e: usize) -> (gdk::RGBA, f64, &'static [f32], f64) {
        let p = &self.palette;
        let ed = &self.graph.edges[e];
        let tainted = !ed.taint.is_empty();
        let dash: &'static [f32] = match ed.state {
            Status::Hypothesis => &[5.0, 4.0],
            Status::Record => &[2.0, 3.0],
            _ => &[],
        };
        let far = self.faded[ed.from] || self.faded[ed.to];
        match self.mode {
            Mode::Why => match self.path.edges.get(&e) {
                Some(steps) => {
                    let (color, alpha) = match self.step {
                        Some(k) if !steps.is_empty() && steps.iter().all(|s| s - 1 < k) => {
                            (p.teal, 1.0)
                        }
                        Some(k) if !steps.is_empty() && steps.iter().all(|s| s - 1 > k) => {
                            (p.accent, 0.35)
                        }
                        _ => (if tainted { p.coral } else { p.accent }, 1.0),
                    };
                    (color, 2.0, dash, alpha)
                }
                None => (if tainted { p.coral } else { p.dim }, 1.25, dash, 0.35),
            },
            Mode::Explorer => {
                if self.graph.emphasized(e, self.selected) && !far {
                    (if tainted { p.coral } else { p.accent }, 1.75, dash, 1.0)
                } else {
                    (
                        if tainted { p.coral } else { p.dim },
                        1.25,
                        dash,
                        if far { 0.35 } else { 0.45 },
                    )
                }
            }
        }
    }

    // ---- drawing

    fn draw(&mut self, s: &gtk::Snapshot, w: f64, h: f64) {
        let view = Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(
            graphene::Rect::new(
                1.0,
                1.0,
                (w - 2.0).max(0.0) as f32,
                (h - 2.0).max(0.0) as f32,
            ),
            5.0,
        ));
        self.drawn = Drawn::default();
        if !self.pos.is_empty() {
            // the minimap is drawn, not a widget: the words keep out from under it too
            if let Some(m) = self.minimap_area(w, h) {
                self.covers.push(m);
            }
            let cam = self.camera;
            let zoom = (cam.zoom, self.device_scale);
            let loose = self.drawn_zoom.is_some_and(|z| z != zoom);
            self.icons.get_mut().loose = loose;
            let view_now = (cam, self.device_origin);
            let rings = self.rings.get_mut();
            rings.loose = loose;
            rings.moving = self.layout_running || self.drawn_view != Some(view_now);
            self.drawn_zoom = Some(zoom);
            self.drawn_view = Some(view_now);
            let vis = cam.visible(&view);
            let vis = Rect {
                x: vis.x - 60.0,
                y: vis.y - 60.0,
                w: vis.w + 120.0,
                h: vis.h + 120.0,
            };
            s.save();
            s.translate(&graphene::Point::new(cam.ox as f32, cam.oy as f32));
            s.scale(cam.zoom as f32, cam.zoom as f32);
            let detail = cam.zoom >= NAMES_FROM;
            let t0 = Instant::now();
            let steps = self.draw_edges(s, &vis, cam.zoom >= DASHES_FROM);
            let t1 = Instant::now();
            let (dots, full, texts) = self.draw_nodes(s, &vis, detail);
            self.drawn.edges_us += (t1 - t0).as_micros() as usize;
            self.drawn.nodes_us += t1.elapsed().as_micros() as usize;
            self.drawn.dots += dots;
            self.drawn.full += full;
            self.drawn.texts += texts;
            // the "Why" path's numbers over everything: a step never hides under a node
            for (e, at, on_edge) in steps {
                let gap = self.draw_leader(s, on_edge, at, e);
                self.draw_tag(s, e, at, gap);
            }
            s.restore();
            if let Some(area) = self.minimap_area(w, h) {
                self.draw_minimap(s, area, (w, h));
            }
        }
        s.pop();
    }

    /// The edges and their words; the path's steps come back, with the point of their edge they belong to, to be
    /// drawn over the nodes.
    fn draw_edges(&mut self, s: &gtk::Snapshot, vis: &Rect, labels: bool) -> Vec<(usize, P, P)> {
        // the faded ones first, the ones drawn in full over them
        let mut lines: Vec<EdgeLine> = Vec::new();
        let mut label_list: Vec<(usize, (P, P, P))> = Vec::new();
        for e in 0..self.graph.edges.len() {
            let ed = &self.graph.edges[e];
            let (a, b) = (self.pos[ed.from], self.pos[ed.to]);
            let c = gm::curve(a, b, self.bends.get(e).copied().unwrap_or(1.0));
            let bx = Rect {
                x: a.0.min(b.0).min(c.1 .0),
                y: a.1.min(b.1).min(c.1 .1),
                w: (a.0.max(b.0).max(c.1 .0) - a.0.min(b.0).min(c.1 .0)).max(1.0),
                h: (a.1.max(b.1).max(c.1 .1) - a.1.min(b.1).min(c.1 .1)).max(1.0),
            };
            if !bx.intersects(vis) {
                continue;
            }
            let (color, width, dash, alpha) = self.edge_style(e);
            // the edges drawn in full stay a pixel wide on screen however far out the camera is
            let width = if alpha >= 1.0 {
                width.max(1.0 / self.camera.zoom.max(0.01))
            } else {
                width
            };
            lines.push(EdgeLine {
                alpha: alpha.min(1.0),
                curve: c,
                color,
                width,
                dash: edge_dash(dash, self.camera.zoom),
            });
            let on_path = self.mode == Mode::Why && self.path.edges.contains_key(&e);
            // "Why": only the path's words and those of the edges that touch it (the context stays quiet)
            let worded = match self.mode {
                Mode::Explorer => labels,
                Mode::Why => {
                    labels
                        && (self.path.nodes.contains(&ed.from) || self.path.nodes.contains(&ed.to))
                }
            };
            if worded || on_path {
                label_list.push((e, c));
            }
        }
        self.drawn.edges += lines.len();
        let px = self.camera.zoom * self.device_scale;
        // the faded ones first, under the rest, each fade in one group (as the drawing with paths faded them): inside
        // it the colours are opaque, so where lines a pixel wide or more cross or crowd under a far dot they do not add
        // up; a line under a pixel is drawn a pixel wide and as much fainter, and those add up where they cross, as a
        // stroke's antialiasing does
        lines.sort_by(|a, b| a.alpha.total_cmp(&b.alpha));
        let mut k = 0;
        while k < lines.len() {
            let alpha = lines[k].alpha;
            // by the bits: a NaN is a run of its own too, and the loop always moves on
            let run = lines[k..]
                .iter()
                .take_while(|l| l.alpha.to_bits() == alpha.to_bits())
                .count()
                .max(1);
            if alpha < 1.0 {
                s.push_opacity(alpha);
            }
            for l in &lines[k..k + run] {
                draw_curve(s, &l.curve, l.width, &l.color, l.dash, px, vis);
            }
            if alpha < 1.0 {
                s.pop();
            }
            k += run;
        }
        self.step_hits.clear();
        self.step_dots.clear();
        // the path's and the accent edges' words first; a label that would cover another label or a node is left
        // out (zooming in brings it back)
        label_list.sort_by_key(|(e, _)| {
            let on_path = self.mode == Mode::Why && self.path.edges.contains_key(e);
            (!on_path, self.edge_style(*e).3 < 1.0)
        });
        // what floats over the canvas counts as taken: no word hides under the focus bar or the list
        let cam = self.camera;
        let taken: Vec<Rect> = self
            .covers
            .iter()
            .map(|r| {
                let (x, y) = cam.to_world((r.x, r.y));
                Rect {
                    x,
                    y,
                    w: r.w / cam.zoom,
                    h: r.h / cam.zoom,
                }
            })
            .collect();
        let crowded = label_list.len() > 600;
        // one word for the edges between the same two nodes that say the same thing (A → B and B → A): the first in
        // the order above keeps it; the path's steps always keep theirs
        let twins = if crowded {
            HashSet::new()
        } else {
            let order: Vec<usize> = label_list
                .iter()
                .map(|(e, _)| *e)
                .filter(|e| !(self.mode == Mode::Why && self.path.edges.contains_key(e)))
                .collect();
            gm::twin_words(&self.graph.edges, &order)
        };
        // every node a word could cover (a word's place does not hang on the view), looked up by area
        let boxes = if label_list.is_empty() {
            RectGrid::default()
        } else {
            RectGrid::new((0..self.pos.len()).map(|i| self.node_rect(i)))
        };
        let (placed, steps) = place_words(
            &label_list,
            &boxes,
            self.ring_rect(),
            taken,
            |e| self.tags.get(e).and_then(|t| t.as_ref()).map(|t| t.size),
            |e| {
                if self.mode == Mode::Why && self.path.edges.contains_key(&e) {
                    Word::Step
                } else if crowded || twins.contains(&e) {
                    Word::Left
                } else if self.edge_style(e).3 >= 1.0 {
                    Word::Full
                } else {
                    Word::Faded
                }
            },
        );
        for (e, mid) in placed {
            let size = self.tags.get(e).and_then(|t| t.as_ref()).map(|t| t.size);
            if size.is_some_and(|size| Rect::around(mid, size).intersects(vis)) {
                self.draw_tag(s, e, mid, 0.0);
            }
        }
        steps
    }

    /// A step's word set beside its edge is tied to it by a short line, so it reads as that edge's; how long that
    /// line is (0 on the edge).
    fn draw_leader(&mut self, s: &gtk::Snapshot, from: P, to: P, e: usize) -> f64 {
        let Some(size) = self.tags.get(e).and_then(|t| t.as_ref()).map(|t| t.size) else {
            return 0.0;
        };
        // up to the label's border: the point of its rectangle nearest the edge
        let r = Rect::around(to, size);
        let end = (from.0.clamp(r.x, r.x + r.w), from.1.clamp(r.y, r.y + r.h));
        let gap = ((end.0 - from.0).powi(2) + (end.1 - from.1).powi(2)).sqrt();
        if gap < 0.5 {
            return 0.0;
        }
        line(
            s,
            from,
            end,
            1.25,
            &self.palette.accent,
            self.camera.zoom * self.device_scale,
        );
        // the design's point on the edge: 7 px of the accent, ringed 1,5 px with the canvas's fill
        let (x, y) = from;
        rounded_fill(
            s,
            &rrect(x - 5.0, y - 5.0, 10.0, 10.0, 5.0),
            &self.palette.sunken,
        );
        rounded_fill(
            s,
            &rrect(x - 3.5, y - 3.5, 7.0, 7.0, 3.5),
            &self.palette.accent,
        );
        if let Some(&k) = self.path.edges.get(&e).and_then(|st| st.first()) {
            self.step_dots.push((k.saturating_sub(1), from));
        }
        gap
    }

    fn draw_tag(&mut self, s: &gtk::Snapshot, e: usize, mid: P, gap: f64) {
        let steps = (self.mode == Mode::Why)
            .then(|| self.path.edges.get(&e).cloned())
            .flatten();
        if self.tags.len() < self.graph.edges.len() {
            self.tags.resize_with(self.graph.edges.len(), || None);
        }
        let Some(t) = &self.tags[e] else { return };
        self.drawn.words += 1;
        self.drawn.texts += 1 + usize::from(t.number.is_some());
        let p = &self.palette;
        let r = Rect::around(mid, t.size);
        let (alpha, stroke_color, text_color, stroke_w, radius) = match &steps {
            Some(st) => {
                let alpha = match self.step {
                    Some(k) if !st.is_empty() && st.iter().all(|x| x - 1 > k) => 0.35,
                    _ => 1.0,
                };
                let done =
                    matches!(self.step, Some(k) if !st.is_empty() && st.iter().all(|x| x - 1 < k));
                (
                    alpha,
                    if done { p.teal } else { p.accent },
                    p.text,
                    1.5,
                    r.h / 2.0,
                )
            }
            None => {
                let (_, _, _, a) = self.edge_style(e);
                let near = a >= 1.0;
                (
                    if near { 1.0 } else { a.max(0.45) },
                    if near { p.accent } else { p.border },
                    if near { p.text2 } else { p.muted },
                    1.0,
                    4.0,
                )
            }
        };
        if alpha < 1.0 {
            s.push_opacity(alpha);
        }
        let outer = rrect(r.x, r.y, r.w, r.h, radius);
        rounded_fill(s, &outer, &p.base);
        // the step just clicked: its word lit with the accent at 22 % while its card's outline lasts
        if let (Some(k), Some(st)) = (self.lit, &steps) {
            if st.iter().any(|x| x - 1 == k) {
                let mut lit = p.accent;
                lit.set_alpha(0.22);
                rounded_fill(s, &outer, &lit);
            }
        }
        rounded_ring(s, &outer, stroke_w as f32, &stroke_color);
        let mut x = r.x
            + if steps.is_some() {
                1.5 + 4.0
            } else {
                1.0 + 7.0
            };
        if let Some((nl, ns)) = &t.number {
            let circle = (ns.0.ceil() + 8.0).max(18.0);
            rounded_fill(
                s,
                &rrect(x, r.y + (r.h - 18.0) / 2.0, circle, 18.0, 9.0),
                &stroke_color,
            );
            place_text(
                s,
                nl,
                x + (circle - ns.0) / 2.0,
                r.y + (r.h - ns.1) / 2.0,
                &p.accent_fg,
            );
            x += circle + 6.0;
        } else if steps.is_some() {
            x = r.x + 1.5 + 9.0;
        }
        place_text(
            s,
            &t.text,
            x,
            r.y + (r.h - t.text_size.1) / 2.0,
            &text_color,
        );
        if alpha < 1.0 {
            s.pop();
        }
        if let Some(st) = steps {
            if let Some(&first) = st.first() {
                self.step_hits.push((r, first - 1, gap));
            }
        }
    }

    /// Returns what it drew: (dots, nodes in full, words).
    fn draw_nodes(&self, s: &gtk::Snapshot, vis: &Rect, detail: bool) -> (usize, usize, usize) {
        let n = self.pos.len();
        let mut drawn = (0, 0, 0);
        let mut count = |b: &NodeBatch| {
            drawn.0 += b.counts.0;
            drawn.1 += b.counts.1;
            drawn.2 += b.texts.len();
        };
        let top: Vec<usize> = self.selected.into_iter().collect();
        // the faded ones first, under the rest; the selected one last, on top
        let mut far = NodeBatch::default();
        let mut near = NodeBatch::default();
        // the nodes drawn larger than the zoom (`node_scale`), each in its own scale about its centre, over the rest
        let mut larger = Vec::new();
        let world = self.to_device(None);
        for i in 0..n {
            if top.contains(&i) {
                continue;
            }
            if !self.node_rect(i).intersects(vis) || self.tucked(i) {
                continue;
            }
            if self.node_scale(i) > 1.0 {
                larger.push(i);
                continue;
            }
            let b = if self.faded[i] { &mut far } else { &mut near };
            self.add_node(b, i, detail, world);
        }
        count(&far);
        count(&near);
        far.flush(s, &self.palette, 0.32);
        near.flush(s, &self.palette, 1.0);
        // drawn at a readable scale, they keep their names however far out the camera is
        for i in larger {
            self.scaled(s, i, |s| {
                let mut one = NodeBatch::default();
                self.add_node(&mut one, i, true, self.to_device(Some(i)));
                count(&one);
                one.flush(s, &self.palette, 1.0);
            });
        }
        for &i in &top {
            let full = detail || self.node_scale(i) > 1.0;
            self.scaled(s, i, |s| {
                let mut one = NodeBatch::default();
                self.add_node(&mut one, i, full, self.to_device(Some(i)));
                count(&one);
                let alpha = if self.faded[i] { 0.32 } else { 1.0 };
                one.flush(s, &self.palette, alpha);
                // the selection ring, 1,5 px of the accent: 5,5 px out round the Explorer's node (its focus is
                // drawn a size up), 4 px out round the node picked on the "Why" page (the design's "anel")
                let r = Rect::around(self.pos[i], self.looks[i].size);
                let out = self.ring_out();
                let (x, y, w, h) = (r.x - out, r.y - out, r.w + 2.0 * out, r.h + 2.0 * out);
                rounded_ring(s, &rrect(x, y, w, h, h / 2.0), 1.5, &self.palette.accent);
            });
        }
        drawn
    }

    /// Draws with `f` in node `i`'s own scale ([`Self::node_scale`]) about its centre.
    fn scaled(&self, s: &gtk::Snapshot, i: usize, f: impl FnOnce(&gtk::Snapshot)) {
        let k = self.node_scale(i);
        if k == 1.0 {
            return f(s);
        }
        let (x, y) = self.pos[i];
        s.save();
        s.translate(&graphene::Point::new(x as f32, y as f32));
        s.scale(k as f32, k as f32);
        s.translate(&graphene::Point::new(-x as f32, -y as f32));
        f(s);
        s.restore();
    }

    /// From the units node `i` is drawn in (its own scale, [`Self::scaled`]; the world's for `None`) to the device's
    /// pixels: the icons' pictures sit on whole pixels.
    fn to_device(&self, i: Option<usize>) -> ToDevice {
        let (cam, sf, (gx, gy)) = (self.camera, self.device_scale, self.device_origin);
        match i {
            Some(i) if self.node_scale(i) != 1.0 => {
                let (k, (x, y)) = (self.node_scale(i), self.pos[i]);
                ToDevice {
                    a: sf * cam.zoom * k,
                    b: (
                        sf * (gx + cam.ox + cam.zoom * x * (1.0 - k)),
                        sf * (gy + cam.oy + cam.zoom * y * (1.0 - k)),
                    ),
                }
            }
            _ => ToDevice {
                a: sf * cam.zoom,
                b: (sf * (gx + cam.ox), sf * (gy + cam.oy)),
            },
        }
    }

    fn add_node(&self, b: &mut NodeBatch, i: usize, detail: bool, dev: ToDevice) {
        let l = &self.looks[i];
        let node = &self.graph.nodes[i];
        let r = Rect::around(self.pos[i], l.size);
        let sw = l.ring.width();
        let cy = r.y + r.h / 2.0;
        let g = group_index(node.group);
        if !detail {
            // far out: a dot of the type's colour
            let (x, y) = self.pos[i];
            let rad = l.d / 2.0 + 3.0;
            b.circles
                .push((rrect(x - rad, y - rad, 2.0 * rad, 2.0 * rad, rad), g));
            b.counts.0 += 1;
            return;
        }
        let pill = rrect(r.x, r.y, r.w, r.h, r.h / 2.0);
        b.pills.push(pill);
        match l.ring {
            Ring::Hypothesis | Ring::Record => {
                // a stroke of the pill inset by half the width, with dashes: a picture ([`RingCache`])
                let inset = sw / 2.0;
                let outline = Rect {
                    x: r.x + inset,
                    y: r.y + inset,
                    w: r.w - sw,
                    h: r.h - sw,
                };
                b.dashed.extend(self.rings.borrow_mut().place(
                    i,
                    l.ring,
                    outline,
                    &l.ring.color(&self.palette),
                    dev,
                ));
            }
            _ => b.rings.push((pill, sw as f32, l.ring)),
        }
        let cx = r.x + sw + l.pad.3 + l.d / 2.0;
        b.circles.push((
            rrect(cx - l.d / 2.0, cy - l.d / 2.0, l.d, l.d, l.d / 2.0),
            g,
        ));
        let (iw, ih) = node.group.icon_size();
        let k = l.d / 20.0;
        let icons = &mut self.icons.borrow_mut();
        b.marks.extend(icons.place(
            node.group.icon(),
            Rect {
                x: cx - iw * k / 2.0,
                y: cy - ih * k / 2.0,
                w: iw * k,
                h: ih * k,
            },
            &self.palette.accent_fg,
            dev,
        ));
        let mut x = r.x + sw + l.pad.3 + l.d + GAP;
        b.texts
            .push((l.name.clone(), x, cy - l.name_size.1 / 2.0, Ink::Text));
        x += l.name_size.0.ceil() + GAP;
        if let Some((nl, ns)) = &l.number {
            let ink = if l.ring == Ring::Hypothesis {
                Ink::Gold
            } else {
                Ink::Muted
            };
            b.texts.push((nl.clone(), x, cy - ns.1 / 2.0, ink));
            x += ns.0.ceil() + GAP;
        }
        if l.check {
            let at = Rect {
                x,
                y: cy - CHECK.1 / 2.0,
                w: CHECK.0,
                h: CHECK.1,
            };
            b.marks
                .extend(icons.place("check", at, &self.palette.teal, dev));
            x += CHECK.0 + GAP;
        }
        if let Some((cl, cs)) = &l.chip {
            let w = chip_width(cs.0);
            b.chips
                .push(rrect(x, cy - CHIP_H / 2.0, w, CHIP_H, CHIP_H / 2.0));
            let at = Rect {
                x: x + 5.0,
                y: cy - 3.33,
                w: 7.5,
                h: 6.66,
            };
            b.chip_marks
                .extend(icons.place("alert", at, &self.palette.accent_fg, dev));
            b.texts.push((
                cl.clone(),
                x + 5.0 + 7.5 + 3.0,
                cy - cs.1 / 2.0,
                Ink::OnCoral,
            ));
        }
        b.counts.1 += 1;
    }

    /// The minimap's place (the wide Explorer's bottom right, 12 px in), when it is drawn.
    fn minimap_area(&self, w: f64, h: f64) -> Option<Rect> {
        (self.mode == Mode::Explorer
            && !self.narrow
            && !self.covered
            && w >= 520.0
            && !self.pos.is_empty())
        .then_some(Rect {
            x: w - 11.0 - 150.0,
            y: h - 11.0 - 96.0,
            w: 150.0,
            h: 96.0,
        })
    }

    fn draw_minimap(&self, s: &gtk::Snapshot, area: Rect, (w, h): (f64, f64)) {
        let p = &self.palette;
        let Some(world) = gm::bounds(&self.pos, &self.sizes()) else {
            return;
        };
        let rr = rrect(area.x, area.y, area.w, area.h, 6.0);
        rounded_fill(s, &rr, &p.surface);
        rounded_ring(s, &rr, 1.0, &p.border);
        let mm = gm::minimap(&world, &area);
        // the context's dots small and dim, the nodes drawn in full over them: the neighbourhood stands out
        let (a, b) = (
            mm.to_screen((world.x, world.y)),
            mm.to_screen((world.x + world.w, world.y + world.h)),
        );
        let used = Rect {
            x: 0.0,
            y: 0.0,
            w: (b.0 - a.0).abs().max(1.0),
            h: (b.1 - a.1).abs().max(1.0),
        };
        let r = gm::minimap_dot(self.pos.len(), &used) as f32;
        for near in [false, true] {
            if !near {
                s.push_opacity(0.5);
            }
            let rad = f64::from(if near { r.max(1.5) } else { r });
            for (i, pos) in self.pos.iter().enumerate() {
                if self.faded.get(i).copied().unwrap_or(false) == near {
                    continue;
                }
                let (x, y) = mm.to_screen(*pos);
                let dot = rrect(x - rad, y - rad, 2.0 * rad, 2.0 * rad, rad);
                rounded_fill(s, &dot, p.group(self.graph.nodes[i].group));
            }
            if !near {
                s.pop();
            }
        }
        // what the canvas shows, as a frame in the minimap
        let seen = self.camera.visible(&Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
        });
        let (x0, y0) = mm.to_screen((seen.x, seen.y));
        let (x1, y1) = mm.to_screen((seen.x + seen.w, seen.y + seen.h));
        // held 3 px inside the minimap's rounded edge, with rounded corners of its own, so where the view runs past
        // the graph the frame never meets the minimap's border
        const INSET: f64 = 3.5;
        let (cx0, cy0) = (x0.max(area.x + INSET), y0.max(area.y + INSET));
        let (cx1, cy1) = (
            x1.min(area.x + area.w - INSET),
            y1.min(area.y + area.h - INSET),
        );
        if cx1 - cx0 > 2.0 && cy1 - cy0 > 2.0 {
            // a 1 px line centred on the frame: a border on the frame half a pixel out
            let radius = 4.0f64.min((cx1 - cx0).min(cy1 - cy0) / 2.0) + 0.5;
            let frame = rrect(
                cx0 - 0.5,
                cy0 - 0.5,
                cx1 - cx0 + 1.0,
                cy1 - cy0 + 1.0,
                radius,
            );
            rounded_ring(s, &frame, 1.0, &p.accent);
        }
    }
}

/// The words [`place_words`] placed (edge, centre) and the path's steps (edge, centre, the point on its edge it is
/// tied to).
type Words = (Vec<(usize, P)>, Vec<(usize, P, P)>);

/// How an edge's word is placed ([`place_words`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Word {
    /// A step's number of the "Why": always shown.
    Step,
    /// A word of the neighbourhood drawn in full: along its edge or right beside it, where it is clear.
    Full,
    /// A word of the faded context: halfway, where it is clear.
    Faded,
    /// None (too many words in view, or the twin of one before it).
    Left,
}

/// Where the edges' words go, in the order of `list` (each edge and its curve; [`Word`] says how). A word is clear
/// where it covers no node (`nodes`) and nothing in `taken` (what floats over the canvas, then every word placed before
/// it); a word with no clear place is left out, and zooming in brings it back. A step's number always shows: off the
/// nodes and the other words when there is room, else where it covers least (it is drawn over the nodes). Nothing
/// here hangs on the view but the list and the floats: a word goes where it would in any view with the same edges
/// before it, and one placed off the view takes its room all the same.
fn place_words(
    list: &[(usize, (P, P, P))],
    nodes: &RectGrid,
    ring: Option<Rect>,
    mut taken: Vec<Rect>,
    size_of: impl Fn(usize) -> Option<P>,
    word: impl Fn(usize) -> Word,
) -> Words {
    let mut placed: Vec<(usize, P)> = Vec::new();
    let mut steps: Vec<(usize, P, P)> = Vec::new();
    for &(e, c) in list {
        let Some(size) = size_of(e) else {
            continue;
        };
        let how = word(e);
        if how == Word::Step {
            // the word keeps clear of the picked node's ring where it can (a ring counts less than a node or a word:
            // short of room, the word may touch it rather than cover a node), and its dot always does
            let ringed = |r: &Rect| u32::from(ring.is_some_and(|g| g.intersects(r)));
            let covers = |r: &Rect| {
                2 * u32::from(nodes.hits(r))
                    + 4 * taken.iter().filter(|t| t.intersects(r)).count() as u32
                    + ringed(r)
            };
            let (at, on_edge, _) =
                gm::label_place_apart(&c, size, true, covers, |r| covers(r) + 2 * ringed(r));
            taken.push(Rect::around(at, size));
            steps.push((e, at, on_edge));
            continue;
        }
        let blocked = |r: &Rect| taken.iter().any(|t| t.intersects(r)) || nodes.hits(r);
        let mid = match how {
            Word::Full => match gm::label_place(&c, size, false, |r| u32::from(blocked(r))) {
                (at, _, 0) => at,
                _ => continue,
            },
            Word::Faded => {
                let mid = gm::curve_mid(&c);
                if blocked(&Rect::around(mid, size)) {
                    continue;
                }
                mid
            }
            Word::Step | Word::Left => continue,
        };
        taken.push(Rect::around(mid, size));
        placed.push((e, mid));
    }
    (placed, steps)
}

/// Rectangles looked up by area: each is kept in the cells of a square grid it meets, so a question about a small
/// rectangle looks at the few rectangles near it, not at all of them.
#[derive(Default)]
struct RectGrid {
    cells: HashMap<(i64, i64), Vec<Rect>>,
    /// Those too large for the cells (or not finite), looked at every time.
    big: Vec<Rect>,
}

impl RectGrid {
    /// The grid's cell (local units): about a node's width.
    const CELL: f64 = 160.0;

    fn new(rects: impl Iterator<Item = Rect>) -> Self {
        let mut g = Self::default();
        for r in rects {
            match Self::span(&r) {
                Some((x0, y0, x1, y1)) => {
                    for i in x0..=x1 {
                        for j in y0..=y1 {
                            g.cells.entry((i, j)).or_default().push(r);
                        }
                    }
                }
                None => g.big.push(r),
            }
        }
        g
    }

    /// The cells `r` meets (none for a rectangle that is not finite or spans too many of them to keep).
    fn span(r: &Rect) -> Option<(i64, i64, i64, i64)> {
        let c = |v: f64| (v / Self::CELL).floor();
        let (x0, y0, x1, y1) = (c(r.x), c(r.y), c(r.x + r.w), c(r.y + r.h));
        let ok = [x0, y0, x1, y1]
            .iter()
            .all(|v| v.is_finite() && v.abs() < 1e12);
        (ok && x1 - x0 <= 64.0 && y1 - y0 <= 64.0)
            .then_some((x0 as i64, y0 as i64, x1 as i64, y1 as i64))
    }

    /// Whether `r` meets any rectangle kept.
    fn hits(&self, r: &Rect) -> bool {
        if self.big.iter().any(|b| b.intersects(r)) {
            return true;
        }
        let Some((x0, y0, x1, y1)) = Self::span(r) else {
            return self.cells.values().flatten().any(|b| b.intersects(r));
        };
        (x0..=x1).any(|i| {
            (y0..=y1).any(|j| {
                self.cells
                    .get(&(i, j))
                    .is_some_and(|v| v.iter().any(|b| b.intersects(r)))
            })
        })
    }
}

/// An edge to draw: its fade (1: drawn in full), curve, colour, width and dash.
struct EdgeLine {
    alpha: f64,
    curve: (P, P, P),
    color: gdk::RGBA,
    width: f64,
    dash: &'static [f32],
}

#[derive(Clone, Copy)]
enum Ink {
    Text,
    Muted,
    Gold,
    OnCoral,
}

/// One layer of nodes, drawn kind by kind (every pill, then every ring, every circle…): the GPU renderers draw a run of
/// one kind in one go. The pills, the solid rings, the circles and the taint marks are GSK's rounded rectangles, the
/// dashed rings and the icons textures ([`RingCache`], [`IconCache`]), the words glyphs.
#[derive(Default)]
struct NodeBatch {
    pills: Vec<gsk::RoundedRect>,
    /// The solid rings (a border on the pill): width and state.
    rings: Vec<(gsk::RoundedRect, f32, Ring)>,
    /// The dashed rings (hypothesis, record): their pictures ([`RingCache`]) and where they go.
    dashed: Vec<(gdk::Texture, graphene::Rect)>,
    /// The type circles and the far dots, with their type's index.
    circles: Vec<(gsk::RoundedRect, usize)>,
    /// The icons and the checks, then the taint marks and their icons.
    marks: Vec<(gdk::Texture, graphene::Rect)>,
    chips: Vec<gsk::RoundedRect>,
    chip_marks: Vec<(gdk::Texture, graphene::Rect)>,
    texts: Vec<(pango::Layout, f64, f64, Ink)>,
    /// (dots, full nodes)
    counts: (usize, usize),
}

impl NodeBatch {
    /// Draws the layer, faded to `alpha`.
    fn flush(self, s: &gtk::Snapshot, p: &Palette, alpha: f64) {
        if self.counts == (0, 0) {
            return;
        }
        // the pill's ground stays opaque (the edges behind a faded node do not show through it, as in the
        // design); only what is drawn on it fades
        for r in &self.pills {
            rounded_fill(s, r, &p.surface);
        }
        if alpha < 1.0 {
            s.push_opacity(alpha);
        }
        for (r, w, ring) in &self.rings {
            rounded_ring(s, r, *w, &ring.color(p));
        }
        for (t, r) in &self.dashed {
            s.append_texture(t, r);
        }
        for (r, g) in &self.circles {
            rounded_fill(s, r, p.group(Group::ALL[*g]));
        }
        for (t, r) in &self.marks {
            s.append_texture(t, r);
        }
        for r in &self.chips {
            rounded_fill(s, r, &p.coral);
        }
        for (t, r) in &self.chip_marks {
            s.append_texture(t, r);
        }
        for (l, x, y, ink) in &self.texts {
            let c = match ink {
                Ink::Text => &p.text,
                Ink::Muted => &p.muted,
                Ink::Gold => &p.gold,
                Ink::OnCoral => &p.accent_fg,
            };
            place_text(s, l, *x, *y, c);
        }
        if alpha < 1.0 {
            s.pop();
        }
    }
}

/// A widget's surface scale (device pixels per widget pixel, fractional under a fractional monitor scale) and where its
/// corner sits on the surface (widget pixels).
fn device_frame(w: &impl IsA<gtk::Widget>) -> (f64, P) {
    let fallback = f64::from(w.scale_factor().max(1));
    let Some(native) = w.native() else {
        return (fallback, (0.0, 0.0));
    };
    let scale = native
        .surface()
        .map(|s| s.scale())
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(fallback);
    let (nx, ny) = native.surface_transform();
    let corner = w
        .compute_point(&native, &graphene::Point::new(0.0, 0.0))
        .map(|p| (f64::from(p.x()), f64::from(p.y())))
        .unwrap_or((0.0, 0.0));
    (scale, (nx + corner.0, ny + corner.1))
}

/// From local units to the device's pixels: `a·p + b`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ToDevice {
    a: f64,
    b: P,
}

/// The icons as pictures: a texture is drawn by the GPU (and GSK keeps it uploaded), where the same icon as a path
/// would go to the renderer as a path again in every frame. Each icon is drawn once per size, line width, colour and
/// offset within a pixel (to a quarter of a pixel), and placed on whole pixels, so it lands where the path would have.
///
/// A zoom asks for new sizes in every frame. While it moves (`loose`), a size not drawn yet is not drawn: the icon's
/// last picture in that colour stands in, scaled to the box (a little soft for those frames), and the canvas is drawn
/// again sharp once the zoom stands still. The pictures are kept in two generations of at most [`ICON_BYTES`] each:
/// when the newer fills up it becomes the older one and the older one is dropped; a picture used again from the older
/// one moves back to the newer. What a still view uses stays, as long as it fits in one generation (past that, some
/// pictures are drawn again in every frame); the memory stays under twice the budget, plus one picture per icon and
/// colour (`last`).
#[derive(Default)]
struct IconCache {
    now: HashMap<IconKey, gdk::Texture>,
    before: HashMap<IconKey, gdk::Texture>,
    /// The bytes of the pictures in `now`.
    bytes: usize,
    /// The last picture placed of each icon in each colour: its key, margin and picture.
    last: HashMap<(&'static str, [u8; 4]), (IconKey, f64, gdk::Texture)>,
    /// The zoom is moving: stand-ins instead of new pictures.
    loose: bool,
    /// How many pictures stood in since this was last taken.
    stood_in: usize,
}

/// The dashed rings (hypothesis, record) as pictures, as the icons are ([`IconCache`]): cairo strokes the outline with
/// the ring's dashes and ends once per size, kind, colour, scale and place within the pixel (what the drawing with
/// paths asked of the renderer in every frame), and the GPU puts the picture on whole pixels where the ring goes. Drawn
/// as render nodes of their own, a ring would take one per dash: 39 to 68 on a 120 × 28 pill at zoom 1. While the view
/// moves (`moving`: the camera, the layout), the picture drawn at the start of a pixel goes where the ring is, within
/// the pixel by the GPU's linear filtering, so a ring is not drawn again for every new place; while the zoom moves
/// (`loose`), a size not drawn yet is not drawn: the node's last ring stands in, scaled. Both count in `stood_in`, and
/// the canvas is drawn again sharp once the view stands still ([`SHARP_AFTER`]). Two generations of at most
/// [`RING_BYTES`] each, as the icons'; `last` holds one picture per node, at most [`RING_LAST`] of them and
/// [`RING_BYTES`] of their own, and forgets them when the graph is swapped for another ([`RingCache::forget_nodes`]; a
/// graph that only grows keeps its nodes' indices, and their pictures).
#[derive(Default)]
struct RingCache {
    now: HashMap<RingKey, gdk::Texture>,
    before: HashMap<RingKey, gdk::Texture>,
    /// The bytes of the pictures in `now`.
    bytes: usize,
    /// Each node's last ring: its key and picture.
    last: HashMap<usize, (RingKey, gdk::Texture)>,
    /// The bytes of the pictures in `last`.
    last_bytes: usize,
    /// The zoom is moving: stand-ins instead of new pictures.
    loose: bool,
    /// The view is moving: pictures off whole pixels instead of new ones.
    moving: bool,
    /// How many pictures stood in since this was last taken.
    stood_in: usize,
}

/// The ring pictures' memory per generation of [`RingCache`].
const RING_BYTES: usize = 8 << 20;

/// How many nodes' last rings [`RingCache`] keeps (it forgets them all past that).
const RING_LAST: usize = 4096;

/// The clear margin about a ring's picture (whole device pixels).
const RING_MARGIN: f64 = 1.0;

/// A ring's picture: its kind; its outline's width and height in sixteenths of a device pixel; the device pixels a
/// local unit, in 1/1024 (the line's width and the dashes scale with it); its colour; where the line's outer edge
/// starts within the picture's first whole pixel past the margin, in quarters of a pixel.
type RingKey = (Ring, u32, u32, u32, [u8; 4], (u8, u8));

/// A picture's memory.
fn texture_bytes(t: &gdk::Texture) -> usize {
    4 * t.width().max(0) as usize * t.height().max(0) as usize
}

impl RingCache {
    /// The picture of node `i`'s ring `ring` along `outline` (the pill inset by half the ring's width, local units),
    /// and where it goes (local units). None for an outline under a pixel or too large to draw.
    fn place(
        &mut self,
        i: usize,
        ring: Ring,
        outline: Rect,
        c: &gdk::RGBA,
        dev: ToDevice,
    ) -> Option<(gdk::Texture, graphene::Rect)> {
        let (exact, at) = ring_key(ring, outline, c, dev)?;
        let key = if self.moving {
            (exact.0, exact.1, exact.2, exact.3, exact.4, (0, 0))
        } else {
            exact
        };
        let tex = match self.now.get(&key) {
            Some(t) => t.clone(),
            None => {
                let t = match self.before.remove(&key) {
                    Some(t) => t,
                    None => {
                        if self.loose {
                            if let Some((k, t)) = self.last.get(&i) {
                                if (k.0, k.4) == (key.0, key.4) {
                                    self.stood_in += 1;
                                    return Some((t.clone(), ring_rect(*k, t, outline, dev, None)));
                                }
                            }
                        }
                        ring_picture(key)?
                    }
                };
                self.keep(key, t.clone());
                t
            }
        };
        if self.last.get(&i).is_none_or(|(k, _)| *k != key) {
            // full: start over, unless the node only gets a new ring in its own place
            let new_node = !self.last.contains_key(&i);
            if (new_node && self.last.len() >= RING_LAST) || self.last_bytes > RING_BYTES {
                self.last.clear();
                self.last_bytes = 0;
            }
            self.last_bytes += texture_bytes(&tex);
            if let Some((_, old)) = self.last.insert(i, (key, tex.clone())) {
                self.last_bytes = self.last_bytes.saturating_sub(texture_bytes(&old));
            }
        }
        let whole = key == exact;
        if !whole {
            self.stood_in += 1;
        }
        let at = ring_rect(key, &tex, outline, dev, whole.then_some(at));
        Some((tex, at))
    }

    /// The graph changed: an index may be another node's now, so no node's last ring stands in for it.
    fn forget_nodes(&mut self) {
        self.last.clear();
        self.last_bytes = 0;
    }

    fn keep(&mut self, key: RingKey, t: gdk::Texture) {
        self.bytes += texture_bytes(&t);
        self.now.insert(key, t);
        if self.bytes > RING_BYTES {
            self.before = std::mem::take(&mut self.now);
            self.bytes = 0;
        }
    }
}

/// The key of ring `ring`'s picture along `outline` (local units) on the device ([`ToDevice`]), and the device pixel
/// the picture starts at ([`on_pixels`]); None for an outline under a pixel or over 4 096 pixels.
fn ring_key(ring: Ring, outline: Rect, c: &gdk::RGBA, dev: ToDevice) -> Option<(RingKey, P)> {
    let (w, h) = (outline.w * dev.a, outline.h * dev.a);
    let fits = |v: f64| v.is_finite() && (1.0..=4096.0).contains(&v);
    if !(dev.a.is_finite() && dev.a > 0.0 && dev.a < 1024.0 && fits(w) && fits(h)) {
        return None;
    }
    let a = (dev.a * 1024.0).round() as u32;
    // the line's outer edge, where the picture's content starts
    let half = ring.width() * f64::from(a) / 1024.0 / 2.0;
    let (x, y) = (
        dev.a * outline.x + dev.b.0 - half,
        dev.a * outline.y + dev.b.1 - half,
    );
    if !(x.is_finite() && y.is_finite()) {
        return None;
    }
    let ((ox, fx), (oy, fy)) = (on_pixels(x, RING_MARGIN), on_pixels(y, RING_MARGIN));
    let rgba = [c.red(), c.green(), c.blue(), c.alpha()]
        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let q = |v: f64| (v * 16.0).round() as u32;
    Some(((ring, q(w), q(h), a, rgba, (fx, fy)), (ox, oy)))
}

/// Where picture `t`, drawn for `key`, goes for a ring along `outline` (local units): at the device pixel `whole` as it
/// is, when it is the ring's own picture; else scaled and moved so that the outline it was drawn along covers
/// `outline` on the device (a stand-in from another zoom, or a picture for the start of a pixel off it).
fn ring_rect(
    (ring, w, h, a, _, (fx, fy)): RingKey,
    t: &gdk::Texture,
    outline: Rect,
    dev: ToDevice,
    whole: Option<P>,
) -> graphene::Rect {
    let (tw, th) = (f64::from(t.width()), f64::from(t.height()));
    let (x, y, dw, dh) = match whole {
        Some((x, y)) => (x, y, tw, th),
        None => {
            let (pw, ph) = (f64::from(w) / 16.0, f64::from(h) / 16.0);
            let half = ring.width() * f64::from(a) / 1024.0 / 2.0;
            // where the outline starts in the picture, and the device pixels per picture pixel
            let start = (
                RING_MARGIN + f64::from(fx) / 4.0 + half,
                RING_MARGIN + f64::from(fy) / 4.0 + half,
            );
            let (sx, sy) = (outline.w * dev.a / pw, outline.h * dev.a / ph);
            (
                dev.a * outline.x + dev.b.0 - start.0 * sx,
                dev.a * outline.y + dev.b.1 - start.1 * sy,
                tw * sx,
                th * sy,
            )
        }
    };
    graphene::Rect::new(
        ((x - dev.b.0) / dev.a) as f32,
        ((y - dev.b.1) / dev.a) as f32,
        (dw / dev.a) as f32,
        (dh / dev.a) as f32,
    )
}

/// Draws a ring's picture with cairo: the pill's outline (`key`'s size, a half circle at each end) [`RING_MARGIN`] plus
/// the quarter-pixel offset plus half the line in, stroked with the ring's width and dashes from the top side's left
/// end, clockwise (as GSK's rounded rectangle path starts), with round ends for the record's dots and square ones for
/// the hypothesis's dashes (as the design draws them).
fn ring_picture((ring, w, h, a, rgba, (fx, fy)): RingKey) -> Option<gdk::Texture> {
    use gtk::cairo;
    use std::f64::consts::{FRAC_PI_2, PI};
    let (w, h, a) = (
        f64::from(w) / 16.0,
        f64::from(h) / 16.0,
        f64::from(a) / 1024.0,
    );
    let line = ring.width() * a;
    let (x, y) = (
        RING_MARGIN + f64::from(fx) / 4.0 + line / 2.0,
        RING_MARGIN + f64::from(fy) / 4.0 + line / 2.0,
    );
    let tw = (x + w + line / 2.0 + RING_MARGIN).ceil() as i32;
    let th = (y + h + line / 2.0 + RING_MARGIN).ceil() as i32;
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, tw, th).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let r = w.min(h) / 2.0;
        cr.move_to(x + r, y);
        cr.line_to(x + w - r, y);
        cr.arc(x + w - r, y + r, r, -FRAC_PI_2, FRAC_PI_2);
        cr.line_to(x + r, y + h);
        cr.arc(x + r, y + r, r, FRAC_PI_2, PI + FRAC_PI_2);
        cr.close_path();
        let [red, green, blue, alpha] = rgba.map(|v| f64::from(v) / 255.0);
        cr.set_source_rgba(red, green, blue, alpha);
        cr.set_line_width(line);
        let dash: Vec<f64> = ring.dash().iter().map(|d| f64::from(*d) * a).collect();
        cr.set_dash(&dash, 0.0);
        cr.set_line_cap(if ring == Ring::Record {
            cairo::LineCap::Round
        } else {
            cairo::LineCap::Butt
        });
        cr.stroke().ok()?;
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from(&*surface.data().ok()?);
    Some(
        gdk::MemoryTexture::new(
            tw,
            th,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &bytes,
            stride,
        )
        .upcast(),
    )
}

/// How long after the last frame with a stand-in picture the canvas is drawn again sharp ([`IconCache`]).
const SHARP_AFTER: std::time::Duration = std::time::Duration::from_millis(150);

/// The pictures' memory per generation of [`IconCache`].
const ICON_BYTES: usize = 4 << 20;

/// An icon's picture: its name; its box's width, height and line width in sixteenths of a device pixel; its offset
/// within the pixel in quarters; its colour.
type IconKey = (&'static str, u32, u32, u32, (u8, u8), [u8; 4]);

/// The icons' line width (local units, as the Design System draws them).
const ICON_LINE: f64 = 1.5;

impl IconCache {
    /// The picture of icon `name` drawn into `at` (local units), and where to put it (local units, on whole device
    /// pixels). None for an unknown icon or a box under a pixel.
    fn place(
        &mut self,
        name: &'static str,
        at: Rect,
        c: &gdk::RGBA,
        dev: ToDevice,
    ) -> Option<(gdk::Texture, graphene::Rect)> {
        let ic = ICONS.iter().find(|i| i.name == name)?;
        let (key, margin, (ox, oy)) = icon_spot(name, at, c, dev)?;
        let look = (name, key.5);
        let tex = match self.now.get(&key) {
            Some(t) => t.clone(),
            None => {
                let t = match self.before.remove(&key) {
                    Some(t) => t,
                    None => {
                        if self.loose {
                            if let Some((k, m, t)) = self.last.get(&look) {
                                self.stood_in += 1;
                                return Some((t.clone(), stand_in_rect(*k, *m, t, at, dev)));
                            }
                        }
                        icon_picture(ic, key, margin, c)?
                    }
                };
                self.keep(key, t.clone());
                t
            }
        };
        if self.last.get(&look).is_none_or(|(k, ..)| *k != key) {
            self.last.insert(look, (key, margin, tex.clone()));
        }
        let (tw, th) = (f64::from(tex.width()), f64::from(tex.height()));
        let r = graphene::Rect::new(
            ((ox - dev.b.0) / dev.a) as f32,
            ((oy - dev.b.1) / dev.a) as f32,
            (tw / dev.a) as f32,
            (th / dev.a) as f32,
        );
        Some((tex, r))
    }

    fn keep(&mut self, key: IconKey, t: gdk::Texture) {
        self.bytes += 4 * t.width().max(0) as usize * t.height().max(0) as usize;
        self.now.insert(key, t);
        if self.bytes > ICON_BYTES {
            self.before = std::mem::take(&mut self.now);
            self.bytes = 0;
        }
    }
}

/// Where picture `t`, drawn for `key` with `margin` pixels about its box, goes to stand in for an icon drawn into `at`
/// (local units): scaled so that its box covers `at` on the device ([`ToDevice`]).
fn stand_in_rect(
    (_, w, h, _, (fx, fy), _): IconKey,
    margin: f64,
    t: &gdk::Texture,
    at: Rect,
    dev: ToDevice,
) -> graphene::Rect {
    let (bw, bh) = (f64::from(w) / 16.0, f64::from(h) / 16.0);
    // device pixels per picture pixel
    let (sx, sy) = (at.w * dev.a / bw, at.h * dev.a / bh);
    let x = dev.a * at.x + dev.b.0 - (margin + f64::from(fx) / 4.0) * sx;
    let y = dev.a * at.y + dev.b.1 - (margin + f64::from(fy) / 4.0) * sy;
    graphene::Rect::new(
        ((x - dev.b.0) / dev.a) as f32,
        ((y - dev.b.1) / dev.a) as f32,
        (f64::from(t.width()) * sx / dev.a) as f32,
        (f64::from(t.height()) * sy / dev.a) as f32,
    )
}

/// Where icon `name`, drawn into `at` (local units), goes on the device ([`ToDevice`]): its picture's key (the box and
/// the line width in sixteenths of a device pixel, the offset within the pixel in quarters, the colour), the margin
/// around the box (whole pixels: the line's round ends need it) and the picture's corner (whole device pixels). None
/// for a box under a pixel.
fn icon_spot(
    name: &'static str,
    at: Rect,
    c: &gdk::RGBA,
    dev: ToDevice,
) -> Option<(IconKey, f64, P)> {
    let (bw, bh) = (at.w * dev.a, at.h * dev.a);
    if !(dev.a.is_finite() && bw.is_finite() && bh.is_finite())
        || dev.a <= 0.0
        || bw < 1.0
        || bh <= 0.0
    {
        return None;
    }
    let q = |v: f64| (v * 16.0).round().clamp(1.0, 65_536.0) as u32;
    let (w, h, line) = (q(at.w * dev.a), q(at.h * dev.a), q(ICON_LINE * dev.a));
    let margin = (f64::from(line) / 32.0).ceil() + 1.0;
    let (x, y) = (dev.a * at.x + dev.b.0, dev.a * at.y + dev.b.1);
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let ((ox, fx), (oy, fy)) = (on_pixels(x, margin), on_pixels(y, margin));
    let rgba = [c.red(), c.green(), c.blue(), c.alpha()]
        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Some(((name, w, h, line, (fx, fy), rgba), margin, (ox, oy)))
}

/// Where a picture goes whose content starts at device coordinate `v`, with `margin` whole pixels around the content:
/// its first whole pixel, and the content's offset within it in quarters of a pixel.
fn on_pixels(v: f64, margin: f64) -> (f64, u8) {
    let o = (v - margin).floor();
    let f = ((v - margin - o) * 4.0).round();
    if f >= 4.0 {
        (o + 1.0, 0)
    } else {
        (o, f as u8)
    }
}

/// Draws an icon's picture with cairo: its box (`key`'s size, sixteenths of a pixel) `margin` pixels in plus the
/// quarter-pixel offset, the icon scaled into it (its proportions kept) and centred, stroked round.
fn icon_picture(
    ic: &crate::icon_data::IconData,
    (_, w, h, line, (fx, fy), _): IconKey,
    margin: f64,
    c: &gdk::RGBA,
) -> Option<gdk::Texture> {
    use gtk::cairo;
    let (bw, bh) = (f64::from(w) / 16.0, f64::from(h) / 16.0);
    let (ox, oy) = (margin + f64::from(fx) / 4.0, margin + f64::from(fy) / 4.0);
    let tw = (ox + bw + margin).ceil() as i32;
    let th = (oy + bh + margin).ceil() as i32;
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, tw, th).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let k = if ic.height > 0.0 {
            (bw / ic.width).min(bh / ic.height)
        } else {
            bw / ic.width
        };
        let x = ox + (bw - ic.width * k) / 2.0;
        let y = oy + (bh - ic.height * k) / 2.0;
        let mut last: Option<(f64, f64)> = None;
        for sg in ic.segments {
            if last != Some((sg[0], sg[1])) {
                cr.move_to(x + sg[0] * k, y + sg[1] * k);
            }
            cr.curve_to(
                x + sg[2] * k,
                y + sg[3] * k,
                x + sg[4] * k,
                y + sg[5] * k,
                x + sg[6] * k,
                y + sg[7] * k,
            );
            last = Some((sg[6], sg[7]));
        }
        cr.set_source_rgba(
            f64::from(c.red()),
            f64::from(c.green()),
            f64::from(c.blue()),
            f64::from(c.alpha()),
        );
        cr.set_line_width(f64::from(line) / 16.0);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        cr.stroke().ok()?;
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from(&*surface.data().ok()?);
    Some(
        gdk::MemoryTexture::new(
            tw,
            th,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &bytes,
            stride,
        )
        .upcast(),
    )
}

fn group_index(g: Group) -> usize {
    Group::ALL.iter().position(|x| *x == g).unwrap_or(0)
}

// ---- drawing on the GPU
//
// With 2 000 nodes, the edges, rings, circles and icons as paths (`append_fill`, `append_stroke`) made the median frame
// 5 to 35 times longer than now on the screen in GTK 4.14's default renderer, ngl, nearly all of it in the renderer,
// not in the snapshot (docs/DESEMPENHO.md; why the renderer takes so long with paths was not looked into). So the graph
// draws with what the GPU draws itself: rounded rectangles (a rounded clip over a colour, a border), linear gradients
// for the lines (a stretch of the line over a box cut across an axis, [`polyline_strips`]), textures for the dashed
// rings and the icons (cairo draws each once, [`RingCache`], [`IconCache`]), glyphs for the words. No path is drawn in
// a frame.

/// A rounded rectangle filled with `c` (the GPU's rounded colour).
fn rounded_fill(s: &gtk::Snapshot, r: &gsk::RoundedRect, c: &gdk::RGBA) {
    s.push_rounded_clip(r);
    s.append_color(c, r.bounds());
    s.pop();
}

/// A rounded rectangle's outline, `width` wide inside its edge (the same as a stroke of the rectangle inset by half
/// the width).
fn rounded_ring(s: &gtk::Snapshot, r: &gsk::RoundedRect, width: f32, c: &gdk::RGBA) {
    s.append_border(r, &[width; 4], &[*c; 4]);
}

fn rrect(x: f64, y: f64, w: f64, h: f64, radius: f64) -> gsk::RoundedRect {
    gsk::RoundedRect::from_rect(
        graphene::Rect::new(x as f32, y as f32, w as f32, h as f32),
        radius.max(0.0) as f32,
    )
}

/// How a line `wide` pixels wide is drawn across: its colour's share (a line under a pixel is drawn a pixel wide and as
/// much fainter), how far the band reaches from the middle (pixels) and where its ramps end (`edge`, a share of the
/// band). The band is clear at its ends and full from `edge` to `1 - edge`: a pixel of antialiasing about each side,
/// so the ink across it is `wide` pixels of colour, as a stroke's.
fn band(wide: f64) -> (f64, f64, f64) {
    let share = wide.min(1.0);
    let half = wide.max(1.0) / 2.0;
    let reach = half + 0.5;
    (share, reach, 1.0 / (2.0 * reach))
}

/// [`band`]'s gradient stops: clear at the band's ends, `c` times `share` from `edge` to `1 - edge`.
fn band_stops(c: &gdk::RGBA, share: f64, edge: f64) -> [gsk::ColorStop; 4] {
    let on = gdk::RGBA::new(c.red(), c.green(), c.blue(), c.alpha() * share as f32);
    let off = gdk::RGBA::new(c.red(), c.green(), c.blue(), 0.0);
    let edge = edge as f32;
    [
        gsk::ColorStop::new(0.0, off),
        gsk::ColorStop::new(edge, on),
        gsk::ColorStop::new(1.0 - edge, on),
        gsk::ColorStop::new(1.0, off),
    ]
}

/// A straight line from `a` to `b`, `width` wide (local units, `px` pixels each), with round ends as the drawing with
/// paths had them: cut square to its axis, as far out as a round end's ink ([`polyline_strips`]).
fn line(s: &gtk::Snapshot, a: P, b: P, width: f64, c: &gdk::RGBA, px: f64) {
    stroke_polyline(s, &[a, b], width, c, (&[], true), px, None);
}

/// A cut across a line, square to an axis: `X(x)` the vertical line at x, `Y(y)` the horizontal one at y. A band cut
/// so is a linear gradient over a box, with no turned frame: an experiment that turned one per piece drew the zoom
/// and the close-up drag about 3 ms slower a frame (an earlier bench, without the read-back, 2 000 nodes on ngl; why
/// was not looked into).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    X(f64),
    Y(f64),
}

impl Cut {
    /// Square to the axis the unit `u` runs closer to, through `p`: at most 45° off square to the line.
    fn across(p: P, u: P) -> Cut {
        if u.0.abs() >= u.1.abs() {
            Cut::X(p.0)
        } else {
            Cut::Y(p.1)
        }
    }
}

/// The least sine of the angle between a piece and a cut it shares at a joint (20°): flatter, the band's box would
/// reach far along the piece.
const MIN_CROSS: f64 = 0.342;

/// Where two pieces of a polyline meet at `c`, from the unit `u` to the unit `v`: the one cut both share, square to the
/// axis their mean direction runs closer to. The band of the one ends where the other's starts, so nothing is drawn
/// twice and nothing is left out across the band. None where the turn is too sharp to share one ([`MIN_CROSS`]).
fn joint_cut(c: P, u: P, v: P) -> Option<Cut> {
    let d = (u.0 + v.0, u.1 + v.1);
    if d.0.abs() >= d.1.abs() {
        (u.0.abs().min(v.0.abs()) >= MIN_CROSS).then_some(Cut::X(c.0))
    } else {
        (u.1.abs().min(v.1.abs()) >= MIN_CROSS).then_some(Cut::Y(c.1))
    }
}

/// Where the piece along `w` is cut at a joint `c` its neighbour cannot share a cut at (a turn too sharp, from the
/// unit `u` to the unit `v`): square to its own axis, past `c` (on along `w` for the piece that ends there, `ahead`;
/// back for the one that starts there) by as much as closes the corner's outer side, `reach·tan(turn/2)` (at most
/// `reach·√3`), and the cut's slant across the band. The two pieces overlap a little there.
fn sharp_cut(c: P, (u, v): (P, P), reach: f64, ahead: bool) -> Cut {
    let w = if ahead { u } else { v };
    let cos = (u.0 * v.0 + u.1 * v.1).clamp(-1.0, 1.0);
    // tan(θ/2) = √((1 − cos θ) / (1 + cos θ))
    let corner = ((1.0 - cos) / (1.0 + cos).max(1e-12))
        .sqrt()
        .min(3f64.sqrt());
    let (major, minor) = (w.0.abs().max(w.1.abs()), w.0.abs().min(w.1.abs()));
    let reach_on = reach * (corner + if major > 0.0 { minor / major } else { 0.0 });
    let k = if ahead { reach_on } else { -reach_on };
    Cut::across((c.0 + w.0 * k, c.1 + w.1 * k), w)
}

/// A stretch of a line's band ([`band`]) between two cuts: the box it is drawn over (the band between the cuts is all
/// of the band inside it) and the gradient's ends, across the line at the band's two edges.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Strip {
    bounds: Rect,
    from: P,
    to: P,
}

/// The strip of the line through `a` along the unit `u`, its band reaching `reach` from the middle, from cut `start` to
/// cut `end` (in the order of `u`). None where nothing is left between them or a cut runs along the line.
fn strip(a: P, u: P, reach: f64, start: Cut, end: Cut) -> Option<Strip> {
    let n = (-u.1, u.0);
    // the band's two edges meet each cut: the four corners of the stretch
    let mut corners = [(0.0, 0.0); 4];
    for (k, cut) in [start, end].into_iter().enumerate() {
        for (m, side) in [-1.0, 1.0].into_iter().enumerate() {
            let o = (a.0 + n.0 * reach * side, a.1 + n.1 * reach * side);
            let t = match cut {
                Cut::X(x) => (x - o.0) / u.0,
                Cut::Y(y) => (y - o.1) / u.1,
            };
            if !t.is_finite() {
                return None;
            }
            corners[2 * k + m] = (o.0 + u.0 * t, o.1 + u.1 * t);
        }
    }
    let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
    let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (x, y) in corners {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    // the cuts are sides of the box: what lies past one is never drawn (where they cross inside the band, the box is
    // the corner left between them)
    for (cut, ahead) in [(start, 1.0), (end, -1.0)] {
        match cut {
            Cut::X(x) if u.0 * ahead > 0.0 => x0 = x0.max(x),
            Cut::X(x) => x1 = x1.min(x),
            Cut::Y(y) if u.1 * ahead > 0.0 => y0 = y0.max(y),
            Cut::Y(y) => y1 = y1.min(y),
        }
    }
    let bounds = Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    };
    (bounds.w > 0.0 && bounds.h > 0.0 && bounds.w.is_finite() && bounds.h.is_finite()).then_some(
        Strip {
            bounds,
            from: (a.0 - n.0 * reach, a.1 - n.1 * reach),
            to: (a.0 + n.0 * reach, a.1 + n.1 * reach),
        },
    )
}

/// How many straight pieces keep a quadratic within a third of a pixel of the curve (`px` pixels a local unit): the
/// curve strays from its chord by half the control point's distance from the chord's middle, and `n` pieces bring
/// that down by `n²`.
fn curve_pieces(c: &(P, P, P), px: f64) -> usize {
    let (a, ctl, b) = *c;
    let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let stray = ((ctl.0 - mid.0).powi(2) + (ctl.1 - mid.1).powi(2)).sqrt() / 2.0 * px;
    if !stray.is_finite() {
        return 1;
    }
    ((stray / 0.33).sqrt().ceil() as usize).clamp(1, 24)
}

/// An edge's curve (a quadratic) as straight pieces ([`curve_pieces`]), stroked by [`stroke_polyline`] with round
/// ends (as the stroke of the drawing with paths had them).
#[allow(clippy::too_many_arguments)]
fn draw_curve(
    s: &gtk::Snapshot,
    c: &(P, P, P),
    width: f64,
    color: &gdk::RGBA,
    dash: &[f32],
    px: f64,
    vis: &Rect,
) {
    let pieces = curve_pieces(c, px);
    let points: Vec<P> = (0..=pieces)
        .map(|k| gm::curve_at(c, k as f64 / pieces as f64))
        .collect();
    stroke_polyline(s, &points, width, color, (dash, true), px, Some(vis));
}

/// How a line is put down ([`pen`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pen {
    /// Solid, its colour's alpha times this share (1; or, for dashes too close to tell apart, their share of ink).
    Solid(f64),
    /// Dashes `on` long, one every `on + off` (local units), each grown by `cap` at its own two ends.
    Dashed { on: f64, off: f64, cap: f64 },
}

/// How a line `width` wide (local units) with the dash pattern `dash` (on, off; none: solid) is put down at `px`
/// pixels a local unit. A round end (`round`, as a stroke's round cap) is half a disc of the width: drawn square, the
/// same ink is π·width/8 long, and at most half the gap, so two ends that meet join (as a stroke's caps do) and, on a
/// straight piece, nothing is inked twice. Where the dashes would come under three pixels apart, they are drawn solid
/// and as much fainter as their share of the length (with their ends).
fn pen(dash: &[f32], width: f64, round: bool, px: f64) -> Pen {
    let [on, off, ..] = dash else {
        return Pen::Solid(1.0);
    };
    let (on, off) = (f64::from(*on), f64::from(*off));
    if !(on.is_finite() && off.is_finite()) || on <= 0.0 || off <= 0.0 {
        return Pen::Solid(1.0);
    }
    let cap = if round && width.is_finite() && width > 0.0 {
        (std::f64::consts::PI * width / 8.0).min(off / 2.0)
    } else {
        0.0
    };
    if (on + off) * px >= 3.0 {
        Pen::Dashed { on, off, cap }
    } else {
        Pen::Solid(((on + 2.0 * cap) / (on + off)).min(1.0))
    }
}

/// A polyline `width` wide (local units, `px` pixels each), as [`pen`] says: [`band`]'s gradient across each of its
/// [`polyline_strips`] about `vis` (local units).
fn stroke_polyline(
    s: &gtk::Snapshot,
    points: &[P],
    width: f64,
    color: &gdk::RGBA,
    (dash, round): (&[f32], bool),
    px: f64,
    vis: Option<&Rect>,
) {
    let (share, strips) = polyline_strips(points, width, (dash, round), px);
    if strips.is_empty() {
        return;
    }
    let stops = band_stops(color, share, band(width * px).2);
    for st in strips {
        if vis.is_none_or(|v| st.bounds.intersects(v)) {
            let b = st.bounds;
            s.append_linear_gradient(
                &graphene::Rect::new(b.x as f32, b.y as f32, b.w as f32, b.h as f32),
                &graphene::Point::new(st.from.0 as f32, st.from.1 as f32),
                &graphene::Point::new(st.to.0 as f32, st.to.1 as f32),
                &stops,
            );
        }
    }
}

/// A polyline's band `width` wide (local units, `px` pixels each) as strips ([`Strip`]), with the share of the colour
/// they are drawn in ([`band`]'s, times [`pen`]'s). Solid: a strip a piece; dashed: a strip a dash's run on a piece
/// ([`dash_runs`]), each dash grown by its round ends (`round`, π·width/8, at most half the gap: [`pen`]). Where two
/// pieces meet, both are cut at the one cut they share ([`joint_cut`]; a turn too sharp for one, [`sharp_cut`]); a
/// dash's own ends and the polyline's are cut square to their piece's axis, so the gaps keep their length along the
/// line at any slant.
fn polyline_strips(
    points: &[P],
    width: f64,
    (dash, round): (&[f32], bool),
    px: f64,
) -> (f64, Vec<Strip>) {
    if !(width.is_finite() && px.is_finite()) || width <= 0.0 || px <= 0.0 {
        return (0.0, Vec::new());
    }
    let (share, reach, _) = band(width * px);
    let reach = reach / px;
    // the points that start a piece with a length
    let mut pts: Vec<P> = Vec::with_capacity(points.len());
    for &p in points {
        if !(p.0.is_finite() && p.1.is_finite()) {
            return (0.0, Vec::new());
        }
        if pts
            .last()
            .is_none_or(|q: &P| (p.0 - q.0).hypot(p.1 - q.1) > 1e-9)
        {
            pts.push(p);
        }
    }
    if pts.len() < 2 {
        return (0.0, Vec::new());
    }
    let units: Vec<P> = pts
        .windows(2)
        .map(|w| {
            let len = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            ((w[1].0 - w[0].0) / len, (w[1].1 - w[0].1) / len)
        })
        .collect();
    let last = units.len() - 1;
    // the cut at the joint where piece i starts (i > 0), and where it ends (i < last)
    let joint = |j: usize| joint_cut(pts[j], units[j - 1], units[j]);
    let starts = |i: usize| {
        joint(i).unwrap_or_else(|| sharp_cut(pts[i], (units[i - 1], units[i]), reach, false))
    };
    let ends = |i: usize| {
        joint(i + 1).unwrap_or_else(|| sharp_cut(pts[i + 1], (units[i], units[i + 1]), reach, true))
    };
    let on_piece = |i: usize, d: f64| (pts[i].0 + units[i].0 * d, pts[i].1 + units[i].1 * d);
    let mut out = Vec::new();
    match pen(dash, width, round, px) {
        Pen::Solid(k) => {
            let cap = if round {
                std::f64::consts::PI * width / 8.0
            } else {
                0.0
            };
            for (i, &u) in units.iter().enumerate() {
                let start = if i == 0 {
                    Cut::across(on_piece(0, -cap), u)
                } else {
                    starts(i)
                };
                let len = (pts[i + 1].0 - pts[i].0).hypot(pts[i + 1].1 - pts[i].1);
                let end = if i == last {
                    Cut::across(on_piece(i, len + cap), u)
                } else {
                    ends(i)
                };
                out.extend(strip(pts[i], u, reach, start, end));
            }
            (share * k, out)
        }
        Pen::Dashed { on, off, cap } => {
            for r in dash_runs(&pts, on, off) {
                let (i, u) = (r.piece, units[r.piece]);
                let start = if r.open.0 {
                    starts(i)
                } else {
                    Cut::across(on_piece(i, r.from - cap), u)
                };
                let end = if r.open.1 {
                    ends(i)
                } else {
                    Cut::across(on_piece(i, r.to + cap), u)
                };
                out.extend(strip(pts[i], u, reach, start, end));
            }
            (share, out)
        }
    }
}

/// One dash's run along one piece of a polyline (from `points[piece]` to `points[piece + 1]`): from `from` to `to`,
/// lengths along the piece. `open`: the dash goes on before the run (from the piece before) / after it (into the piece
/// after); a dash across a corner is two runs.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DashRun {
    piece: usize,
    from: f64,
    to: f64,
    open: (bool, bool),
}

/// The dashes along a polyline as runs on its pieces ([`DashRun`]): dashes `on` long, `on + off` from the start of one
/// to the next, from the polyline's start. Counted by length along the polyline, so it always ends: one dash per
/// period, the last one cut at the end; a piece with no length has no run.
fn dash_runs(points: &[P], on: f64, off: f64) -> Vec<DashRun> {
    let period = on + off;
    if points.len() < 2 || !period.is_finite() || on <= 0.0 || off < 0.0 {
        return Vec::new();
    }
    // the length along the polyline at each point
    let mut along = Vec::with_capacity(points.len());
    let mut total = 0.0;
    along.push(0.0);
    for w in points.windows(2) {
        total += ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
        along.push(total);
    }
    if !total.is_finite() || total <= 1e-9 {
        return Vec::new();
    }
    let last = points.len() - 2;
    let count = (total / period).ceil().min(1e6) as usize;
    let mut out = Vec::new();
    let mut i = 0;
    for k in 0..count {
        let d0 = k as f64 * period;
        let d1 = (d0 + on).min(total);
        if d1 <= d0 {
            break;
        }
        while i < last && along[i + 1] <= d0 {
            i += 1;
        }
        // from the dash's start, piece by piece to its end
        let (mut j, mut start) = (i, d0);
        loop {
            let corner = j < last && along[j + 1] < d1;
            let end = if corner { along[j + 1] } else { d1 };
            if end > start {
                out.push(DashRun {
                    piece: j,
                    from: start - along[j],
                    to: end - along[j],
                    open: (start > d0, corner),
                });
            }
            if !corner {
                break;
            }
            start = end;
            j += 1;
        }
    }
    out
}

fn place_text(s: &gtk::Snapshot, l: &pango::Layout, x: f64, y: f64, c: &gdk::RGBA) {
    s.save();
    s.translate(&graphene::Point::new(x as f32, y as f32));
    s.append_layout(l, c);
    s.restore();
}

// ---- the canvas widget

mod imp {
    use super::*;

    /// A drag: the node held (or none: the background), where it started, the camera then.
    pub(super) type Drag = (Option<usize>, P, Camera);
    /// `KALANGO_MIND_GRAFO_EXERCICIO`: when it started, for how many seconds, the camera then.
    pub(super) type Exercise = (Instant, f64, Camera);
    /// Where the graph's events go (the page around it).
    pub(super) type OnEvent = Rc<dyn Fn(GraphEvent)>;
    /// Told the canvas's size after each allocation.
    pub(super) type OnResize = Box<dyn Fn(i32, i32)>;

    pub struct Canvas {
        pub(super) scene: RefCell<Scene>,
        pub(super) on_event: RefCell<Option<OnEvent>>,
        pub(super) layout_gen: Arc<AtomicU64>,
        pub(super) stats: RefCell<Stats>,
        pub(super) ticking: RefCell<Option<gtk::TickCallbackId>>,
        /// The drag in progress: a node (its start in world units) or the background (the camera at the start).
        pub(super) drag: RefCell<Option<Drag>>,
        /// The nodes the person dragged while the layout runs, for its worker (it holds them there).
        pub(super) held: RefCell<Held>,
        pub(super) pointer: Cell<P>,
        pub(super) pinch: Cell<Option<Camera>>,
        pub(super) exercise: RefCell<Option<Exercise>>,
        /// Told the canvas's width after each allocation (the view arranges its controls by it).
        pub(super) resized: RefCell<Option<OnResize>>,
        /// The spread the last layout used (see `graph_model::spread_for`).
        pub(super) spread: Cell<f64>,
        /// `KALANGO_MIND_GRAFO_MEDIR`: the frame clock's signals are connected (once).
        pub(super) clock_hooked: Cell<bool>,
        /// A sharp redraw is due (pictures stood in while the zoom moved): when the last frame with a stand-in was
        /// drawn.
        pub(super) sharp_due: Cell<Option<Instant>>,
        /// The list of neighbours floats over the canvas's left up to here (0: no list beside the graph): a layout
        /// that ends moves the neighbourhood right of it.
        pub(super) room: Cell<f64>,
    }

    impl Default for Canvas {
        fn default() -> Self {
            Canvas {
                scene: RefCell::new(Scene::new(Mode::Explorer)),
                on_event: RefCell::new(None),
                layout_gen: Arc::new(AtomicU64::new(0)),
                stats: RefCell::new(Stats::default()),
                ticking: RefCell::new(None),
                drag: RefCell::new(None),
                held: RefCell::new(Arc::default()),
                pointer: Cell::new((0.0, 0.0)),
                pinch: Cell::new(None),
                room: Cell::new(0.0),
                exercise: RefCell::new(None),
                resized: RefCell::new(None),
                spread: Cell::new(1.0),
                clock_hooked: Cell::new(false),
                sharp_due: Cell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "MindGraphCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            // a group the reader names and describes (its label says the graph and the selection), not an
            // "application" that would take the reader's own keys away
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for Canvas {
        fn dispose(&self) {
            // a layout still running stops at its next frame
            self.layout_gen.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl WidgetImpl for Canvas {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let _ = orientation;
            (160, 400, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let mut sc = self.scene.borrow_mut();
            if !sc.moved && !sc.pos.is_empty() {
                sc.camera = sc.resting(f64::from(width), f64::from(height));
            }
            drop(sc);
            if let Some(f) = &*self.resized.borrow() {
                f(width, height);
            }
        }

        fn snapshot(&self, s: &gtk::Snapshot) {
            let t = Instant::now();
            let w = self.obj();
            let (width, height) = (f64::from(w.width()), f64::from(w.height()));
            let covers = w.covers();
            let mut sc = self.scene.borrow_mut();
            sc.covers = covers;
            (sc.device_scale, sc.device_origin) = device_frame(&*w);
            sc.draw(s, width, height);
            let drawn = sc.drawn;
            let stood_in = std::mem::take(&mut sc.icons.get_mut().stood_in)
                + std::mem::take(&mut sc.rings.get_mut().stood_in);
            drop(sc);
            if stood_in > 0 {
                w.redraw_sharp();
            }
            if measuring() {
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                let mut st = self.stats.borrow_mut();
                st.drew = true;
                if let Some(now) = st.now() {
                    now.snapshots.push(ms);
                    now.drawn.push(drawn);
                }
            }
        }

        fn realize(&self) {
            self.parent_realize();
            if !measuring() || self.clock_hooked.replace(true) {
                return;
            }
            // the whole frame (every widget's snapshot and the renderer's work), from the frame clock
            let w = self.obj();
            let Some(clock) = w.frame_clock() else { return };
            let me = w.downgrade();
            clock.connect_before_paint(move |_| {
                if let Some(me) = me.upgrade() {
                    me.imp().stats.borrow_mut().frame_start = Some(Instant::now());
                }
            });
            let me = w.downgrade();
            clock.connect_after_paint(move |clock| {
                let Some(me) = me.upgrade() else { return };
                let mut st = me.imp().stats.borrow_mut();
                let start = st.frame_start.take();
                let (refresh, _) = clock.refresh_info(clock.frame_time());
                if refresh > 0 {
                    st.refresh_ms = refresh as f64 / 1000.0;
                }
                if st.renderer.is_empty() {
                    if let Some(r) = me.native().and_then(|n| n.renderer()) {
                        st.renderer = r.type_().name().to_owned();
                    }
                }
                if !std::mem::take(&mut st.drew) {
                    return;
                }
                let end = Instant::now();
                let last = st.last_paint.replace(end);
                if let Some(now) = st.now() {
                    if let Some(start) = start {
                        now.frames.push((end - start).as_secs_f64() * 1000.0);
                    }
                    if let Some(last) = last {
                        now.walls.push((end - last).as_secs_f64() * 1000.0);
                    }
                }
            });
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// The reader's words for the selected node: its name, kind, state and edges.
fn selected_words(sc: &Scene) -> Option<String> {
    let i = sc.selected?;
    let n = sc.graph.nodes.get(i)?;
    Some(trf(
        "Selected: {name} ({kind}, {state}), {edges} edges.",
        &[
            ("name", n.name.clone()),
            ("kind", n.group.label().to_owned()),
            (
                "state",
                n.state
                    .as_ref()
                    .map_or_else(|| tr("no state").to_owned(), Status::label),
            ),
            ("edges", sc.graph.edges_of(i).len().to_string()),
        ],
    ))
}

impl Canvas {
    /// What floats over the canvas now (the overlay's other children that show), in its coordinates.
    fn covers(&self) -> Vec<Rect> {
        let mut out = Vec::new();
        let Some(parent) = self.parent() else {
            return out;
        };
        let me = self.upcast_ref::<gtk::Widget>();
        let mut child = parent.first_child();
        while let Some(c) = child {
            if &c != me && c.is_visible() && c.is_mapped() {
                if let Some(b) = c.compute_bounds(me) {
                    out.push(Rect {
                        x: f64::from(b.x()),
                        y: f64::from(b.y()),
                        w: f64::from(b.width()),
                        h: f64::from(b.height()),
                    });
                }
            }
            child = c.next_sibling();
        }
        out
    }

    fn new(mode: Mode) -> Canvas {
        let c: Canvas = glib::Object::new();
        c.imp().scene.borrow_mut().mode = mode;
        c.set_focusable(true);
        c.set_can_focus(true);
        c.set_hexpand(true);
        c.set_vexpand(true);
        c.add_css_class("graph-canvas");
        c.set_widget_name("graph-area");
        c.gestures();
        c
    }

    fn emit(&self, e: GraphEvent) {
        if let GraphEvent::Expand(a) = &e {
            // one ask at a time around a node: the answer (or its failure) frees it
            if !self
                .imp()
                .scene
                .borrow_mut()
                .expanding
                .insert(a.around.clone())
            {
                return;
            }
        }
        let f = self.imp().on_event.borrow().clone();
        if let Some(f) = f {
            f(e);
        }
    }

    fn size(&self) -> (f64, f64) {
        (f64::from(self.width()), f64::from(self.height()))
    }

    /// What the canvas draws, named as the design names it, for the captures' geometry and for scripts that click a
    /// node: each node (`nó · Orla`; `nó de contexto · Recife` when faded) and the minimap.
    pub fn node_rects(&self) -> Vec<(String, Rect)> {
        let sc = self.imp().scene.borrow();
        let (w, h) = self.size();
        let mut v: Vec<(String, Rect)> = (0..sc.pos.len())
            .map(|i| {
                let kind = if sc.faded.get(i).copied().unwrap_or(false) {
                    "nó de contexto"
                } else {
                    "nó"
                };
                (
                    format!("{kind} · {}", sc.graph.nodes[i].name),
                    sc.screen_rect(i),
                )
            })
            .collect();
        v.extend(sc.minimap_area(w, h).map(|r| ("minimapa".to_owned(), r)));
        v
    }

    /// Where the traces of the steps' words meet their edges, on screen (`traço do passo 2`), for the captures.
    pub fn step_dots(&self) -> Vec<(String, P)> {
        let sc = self.imp().scene.borrow();
        sc.step_dots
            .iter()
            .map(|(k, p)| (format!("traço do passo {}", k + 1), sc.camera.to_screen(*p)))
            .collect()
    }

    /// The "Why" path's step words as drawn, for the screen tests: "passo k", where (canvas coordinates) and how far
    /// from its edge (px).
    pub fn step_rects(&self) -> Vec<(String, Rect, f64)> {
        let sc = self.imp().scene.borrow();
        sc.step_hits
            .iter()
            .map(|(r, k, gap)| {
                (
                    format!("passo {}", k + 1),
                    sc.camera.rect_to_screen(r),
                    gap * sc.camera.zoom,
                )
            })
            .collect()
    }

    fn gestures(&self) {
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let me = self.downgrade();
        click.connect_pressed(move |_, n, x, y| {
            let Some(me) = me.upgrade() else { return };
            me.grab_focus();
            me.pressed(n, (x, y));
        });
        self.add_controller(click);

        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let me = self.downgrade();
        drag.connect_drag_begin(move |_, x, y| {
            let Some(me) = me.upgrade() else { return };
            let sc = me.imp().scene.borrow();
            let node = sc.node_at((x, y), me.size());
            let start = node.map_or((x, y), |i| sc.pos[i]);
            let cam = sc.camera;
            drop(sc);
            *me.imp().drag.borrow_mut() = Some((node, start, cam));
        });
        let me = self.downgrade();
        drag.connect_drag_update(move |_, dx, dy| {
            let Some(me) = me.upgrade() else { return };
            let Some((node, start, cam)) = *me.imp().drag.borrow() else {
                return;
            };
            if dx.abs() + dy.abs() < 3.0 {
                return;
            }
            let mut sc = me.imp().scene.borrow_mut();
            sc.moved = true;
            sc.easing = None;
            match node {
                Some(i) if i < sc.pos.len() => {
                    let at = (start.0 + dx / cam.zoom, start.1 + dy / cam.zoom);
                    sc.pos[i] = at;
                    if i < sc.pinned.len() {
                        sc.pinned[i] = true;
                    }
                    // the layout still running settles the rest around where the node is now
                    if sc.layout_running {
                        if let Ok(mut held) = me.imp().held.borrow().lock() {
                            held.retain(|h| h.0 != i);
                            held.push((i, at));
                        }
                    }
                }
                _ => {
                    sc.camera = Camera {
                        ox: cam.ox + dx,
                        oy: cam.oy + dy,
                        ..cam
                    };
                }
            }
            drop(sc);
            me.queue_draw();
        });
        let me = self.downgrade();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(me) = me.upgrade() {
                *me.imp().drag.borrow_mut() = None;
            }
        });
        self.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        let me = self.downgrade();
        motion.connect_motion(move |_, x, y| {
            let Some(me) = me.upgrade() else { return };
            me.imp().pointer.set((x, y));
            let sc = me.imp().scene.borrow();
            let w = sc.camera.to_world((x, y));
            let over = sc
                .step_hits
                .iter()
                .find(|(r, _, _)| r.contains(w))
                .map(|_| usize::MAX)
                .or_else(|| sc.node_at((x, y), me.size()));
            drop(sc);
            me.set_cursor_from_name(Some(if over.is_some() { "pointer" } else { "default" }));
        });
        self.add_controller(motion);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let me = self.downgrade();
        scroll.connect_scroll(move |c, _dx, dy| {
            let Some(me) = me.upgrade() else {
                return glib::Propagation::Proceed;
            };
            // on the "Why" page the page scrolls; Ctrl zooms the graph (the Explorer's canvas zooms always)
            let ctrl = c
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK);
            if me.imp().scene.borrow().mode == Mode::Why && !ctrl {
                return glib::Propagation::Proceed;
            }
            let factor = 1.15f64.powf(-dy);
            let at = me.imp().pointer.get();
            me.zoom_by(factor, Some(at), false);
            glib::Propagation::Stop
        });
        self.add_controller(scroll);

        let pinch = gtk::GestureZoom::new();
        let me = self.downgrade();
        pinch.connect_begin(move |_, _| {
            if let Some(me) = me.upgrade() {
                let cam = me.imp().scene.borrow().camera;
                me.imp().pinch.set(Some(cam));
            }
        });
        let me = self.downgrade();
        pinch.connect_scale_changed(move |g, scale| {
            let Some(me) = me.upgrade() else { return };
            let Some(start) = me.imp().pinch.get() else {
                return;
            };
            let at = g.bounding_box_center().unwrap_or(me.imp().pointer.get());
            let mut cam = start;
            cam.zoom_at(scale, at);
            let mut sc = me.imp().scene.borrow_mut();
            sc.camera = cam;
            sc.moved = true;
            drop(sc);
            me.queue_draw();
        });
        self.add_controller(pinch);

        let keys = gtk::EventControllerKey::new();
        let me = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(me) = me.upgrade() else {
                return glib::Propagation::Proceed;
            };
            me.key(key)
        });
        self.add_controller(keys);
    }

    fn pressed(&self, n: i32, at: P) {
        let sc = self.imp().scene.borrow();
        let w = sc.camera.to_world(at);
        // a step's word is drawn over the nodes, so it takes the click first
        let step = sc
            .step_hits
            .iter()
            .find(|(r, _, _)| r.contains(w))
            .map(|(_, k, _)| *k);
        let node = step
            .is_none()
            .then(|| sc.node_at(at, self.size()))
            .flatten();
        let ask = node.and_then(|i| sc.graph.ask(i));
        drop(sc);
        match (node, step) {
            (_, Some(k)) => self.emit(GraphEvent::Step(k)),
            (Some(i), None) => {
                self.select(Some(i), true);
                if let (2, Some(a)) = (n, ask) {
                    self.emit(GraphEvent::Expand(a));
                }
            }
            (None, None) => {}
        }
    }

    fn key(&self, key: gdk::Key) -> glib::Propagation {
        let dir = match key {
            gdk::Key::Left | gdk::Key::KP_Left => Some((-1.0, 0.0)),
            gdk::Key::Right | gdk::Key::KP_Right => Some((1.0, 0.0)),
            gdk::Key::Up | gdk::Key::KP_Up => Some((0.0, -1.0)),
            gdk::Key::Down | gdk::Key::KP_Down => Some((0.0, 1.0)),
            _ => None,
        };
        let sc = self.imp().scene.borrow();
        if sc.pos.is_empty() {
            return glib::Propagation::Proceed;
        }
        let from = sc.selected.or_else(|| sc.graph.focus.first().copied());
        if let Some(d) = dir {
            let next = match (from, sc.selected) {
                (Some(f), Some(_)) => gm::step_towards(&sc.pos, f, d, &|_| true),
                (Some(f), None) => Some(f),
                _ => Some(0),
            };
            drop(sc);
            if let Some(i) = next {
                self.select(Some(i), true);
                self.reveal(i);
            }
            return glib::Propagation::Stop;
        }
        let target = from.map(|i| (sc.graph.nodes[i].id.clone(), sc.graph.ask(i)));
        let focus = sc.graph.focus.first().copied();
        drop(sc);
        match key {
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                if let Some((id, _)) = target {
                    self.emit(GraphEvent::Open(id));
                }
                glib::Propagation::Stop
            }
            gdk::Key::space | gdk::Key::KP_Space => {
                if let Some((_, Some(a))) = target {
                    self.emit(GraphEvent::Expand(a));
                }
                glib::Propagation::Stop
            }
            // the keyboard's zoom keeps the chosen node where it is (the buttons zoom about the centre)
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                self.zoom_by(Camera::STEP, self.selected_on_screen(), true);
                glib::Propagation::Stop
            }
            gdk::Key::minus | gdk::Key::KP_Subtract => {
                self.zoom_by(1.0 / Camera::STEP, self.selected_on_screen(), true);
                glib::Propagation::Stop
            }
            gdk::Key::_0 | gdk::Key::KP_0 => {
                self.fit(true);
                glib::Propagation::Stop
            }
            gdk::Key::Escape => {
                if focus.is_some() && self.imp().scene.borrow().selected != focus {
                    self.select(focus, true);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
            _ => glib::Propagation::Proceed,
        }
    }

    /// Selects a node (`user`: say so to the page, which opens it in the inspector).
    fn select(&self, i: Option<usize>, user: bool) {
        let id = {
            let mut sc = self.imp().scene.borrow_mut();
            if sc.selected == i {
                None
            } else {
                sc.selected = i;
                if sc.mode == Mode::Explorer {
                    sc.recompute_faded();
                }
                i.map(|i| sc.graph.nodes[i].id.clone())
            }
        };
        self.queue_draw();
        self.announce();
        if let (true, Some(id)) = (user, id) {
            // the label changed, but a reader only says it on focus: the new selection is said now
            if let Some(words) = selected_words(&self.imp().scene.borrow()) {
                self.upcast_ref::<gtk::Accessible>()
                    .announce(&words, gtk::AccessibleAnnouncementPriority::Medium);
            }
            self.emit(GraphEvent::Selected(id));
        }
    }

    /// Brings a node into view when the keyboard moved to it off screen.
    fn reveal(&self, i: usize) {
        let (w, h) = self.size();
        let mut sc = self.imp().scene.borrow_mut();
        let r = sc.screen_rect(i);
        let covers = self.covers();
        let area = gm::free_area(sc.fit_area(w, h), &covers);
        let hidden = covers.iter().any(|c| c.intersects(&r));
        if !hidden
            && r.x >= area.x
            && r.y >= area.y
            && r.x + r.w <= area.x + area.w
            && r.y + r.h <= area.y + area.h
        {
            return;
        }
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let mut to = sc.camera;
        to.pan(area.x + area.w / 2.0 - cx, area.y + area.h / 2.0 - cy);
        sc.moved = true;
        let from = sc.camera;
        drop(sc);
        self.ease(from, to);
    }

    /// The screen reader's words for the canvas: what is around the focus and what is selected.
    fn announce(&self) {
        let sc = self.imp().scene.borrow();
        let around = sc
            .graph
            .focus
            .first()
            .map(|&f| sc.graph.nodes[f].name.clone())
            .unwrap_or_default();
        let mut text = trf(
            "Graph: {n} nodes around {name}.",
            &[("n", sc.graph.nodes.len().to_string()), ("name", around)],
        );
        text.push(' ');
        text.push_str(&walk_words(&sc.graph));
        if let Some(words) = selected_words(&sc) {
            text.push(' ');
            text.push_str(&words);
        }
        drop(sc);
        self.update_property(&[
            gtk::accessible::Property::Label(&text),
            gtk::accessible::Property::Description(tr(
                "Arrows move between the nodes, Enter opens the node, Space brings its neighbours, plus and minus zoom, 0 fits the graph.",
            )),
        ]);
    }

    /// Where the chosen node is on the canvas, once the camera's easing ends (`None` without a choice).
    fn selected_on_screen(&self) -> Option<P> {
        let sc = self.imp().scene.borrow();
        let i = sc.selected?;
        let cam = sc.easing.map_or(sc.camera, |(_, to, _)| to);
        sc.pos.get(i).map(|&p| cam.to_screen(p))
    }

    fn zoom_by(&self, factor: f64, at: Option<P>, eased: bool) {
        let (w, h) = self.size();
        let mut sc = self.imp().scene.borrow_mut();
        let at = at.unwrap_or((w / 2.0, h / 2.0));
        let from = sc.easing.map_or(sc.camera, |(_, to, _)| to);
        let mut to = from;
        to.zoom_at(factor, at);
        sc.moved = true;
        if eased && !crate::motion::reduced() {
            let now = sc.camera;
            drop(sc);
            self.ease(now, to);
        } else {
            sc.camera = to;
            sc.easing = None;
            drop(sc);
            self.queue_draw();
        }
    }

    /// Fits the whole graph in view (the zoom group's last button, the 0 key).
    fn fit(&self, eased: bool) {
        let (w, h) = self.size();
        let mut sc = self.imp().scene.borrow_mut();
        let to = sc.fitted_whole(w, h);
        sc.moved = false;
        sc.whole = true;
        let from = sc.camera;
        if eased && !crate::motion::reduced() {
            drop(sc);
            self.ease(from, to);
        } else {
            sc.camera = to;
            drop(sc);
            self.queue_draw();
        }
    }

    /// The list of neighbours opened over the canvas's left, up to `left`: the nodes drawn in full move into the
    /// room right of it (zooming out when they must), so the list hides none of them.
    fn make_room(&self, left: f64) {
        let (w, h) = self.size();
        let mut sc = self.imp().scene.borrow_mut();
        let main: Vec<usize> = (0..sc.pos.len())
            .filter(|&i| !sc.faded.get(i).copied().unwrap_or(false))
            .collect();
        if !main.iter().any(|&i| sc.screen_rect(i).x < left + 8.0) {
            return;
        }
        let pos: Vec<P> = main.iter().map(|&i| sc.pos[i]).collect();
        let sizes: Vec<P> = main.iter().map(|&i| sc.looks[i].size).collect();
        let Some(b) = gm::bounds(&pos, &sizes) else {
            return;
        };
        let mut area = sc.fit_area(w, h);
        let x0 = area.x.max(left + 16.0);
        area.w = (area.x + area.w - x0).max(40.0);
        area.x = x0;
        let from = sc.camera;
        let mut to = Camera::fit(&b, &area);
        if to.zoom > from.zoom {
            // it fits at this zoom: only move it
            to.zoom = from.zoom;
            to.ox = area.x + area.w / 2.0 - (b.x + b.w / 2.0) * from.zoom;
            to.oy = area.y + area.h / 2.0 - (b.y + b.h / 2.0) * from.zoom;
        }
        sc.moved = true;
        if crate::motion::reduced() {
            sc.camera = to;
            drop(sc);
            self.queue_draw();
        } else {
            drop(sc);
            self.ease(from, to);
        }
    }

    fn ease(&self, from: Camera, to: Camera) {
        self.imp().scene.borrow_mut().easing = Some((from, to, Instant::now()));
        self.tick();
    }

    /// Runs the frame clock while something moves (the layout, an eased camera, the exercise) and measures it.
    fn tick(&self) {
        if self.imp().ticking.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|w, clock| {
            let imp = w.imp();
            let now = clock.frame_time();
            // the exercise's stretch for this frame first, so the frame's interval goes to the stretch it is in
            let ex = *imp.exercise.borrow();
            let step = ex.map(|(start, seconds, base)| {
                let t = start.elapsed().as_secs_f64();
                let (cw, ch) = (f64::from(w.width()), f64::from(w.height()));
                (t < seconds).then(|| exercise_camera(base, t, seconds, (cw / 2.0, ch / 2.0)))
            });
            if let Some(Some((name, _))) = step {
                imp.stats.borrow_mut().enter(Some(name));
            }
            if measuring() {
                let mut st = imp.stats.borrow_mut();
                if let Some(last) = st.last_frame {
                    if let Some(s) = st.now() {
                        s.intervals.push((now - last) as f64 / 1000.0);
                    }
                }
                st.last_frame = Some(now);
            }
            let mut moving = false;
            {
                let mut sc = imp.scene.borrow_mut();
                if let Some((from, to, start)) = sc.easing {
                    let t = start.elapsed().as_secs_f64() / 0.24;
                    sc.camera = from.lerp(&to, crate::motion::ease_out(t.min(1.0)));
                    if t >= 1.0 {
                        sc.easing = None;
                    } else {
                        moving = true;
                    }
                }
                moving |= sc.layout_running;
            }
            match step {
                Some(Some((_, cam))) => {
                    imp.scene.borrow_mut().camera = cam;
                    moving = true;
                }
                Some(None) => {
                    *imp.exercise.borrow_mut() = None;
                    imp.stats.borrow_mut().enter(None);
                    w.write_stats();
                }
                None => {}
            }
            w.queue_draw();
            if moving {
                glib::ControlFlow::Continue
            } else {
                let mut st = imp.stats.borrow_mut();
                st.last_frame = None;
                st.last_paint = None;
                drop(st);
                *imp.ticking.borrow_mut() = None;
                glib::ControlFlow::Break
            }
        });
        *self.imp().ticking.borrow_mut() = Some(id);
    }

    /// The canvas changed size a lot: the nodes are laid out again for it from where they are (the ones the person
    /// dropped stay).
    fn respread(&self) {
        let kept: HashMap<String, P> = {
            let sc = self.imp().scene.borrow();
            sc.graph
                .nodes
                .iter()
                .zip(&sc.pos)
                .map(|(n, p)| (n.id.clone(), *p))
                .collect()
        };
        let apart = spread(f64::from(self.width()), f64::from(self.height()));
        if kept.is_empty() || (apart - self.imp().spread.get()).abs() <= 0.1 {
            return;
        }
        self.relayout(&kept, &HashSet::new());
    }

    /// Measures the nodes' words (Pango, on this thread), then starts the layout on its own thread. `kept` places
    /// stay where they are and `hold` nodes do not move (an expansion moves only the new nodes).
    fn relayout(&self, kept: &HashMap<String, P>, hold: &HashSet<usize>) {
        let t = Instant::now();
        let (sizes, edges, start, pinned, n) = {
            let mut sc = self.imp().scene.borrow_mut();
            let big = sc.big.clone();
            // the words are measured once: an expansion appends nodes and edges, the old ones keep theirs
            let mut looks = std::mem::take(&mut sc.looks);
            for i in looks.len()..sc.graph.nodes.len() {
                looks.push(look(self, &sc.graph.nodes[i], big.contains(&i)));
            }
            sc.looks = looks;
            let mut tags = std::mem::take(&mut sc.tags);
            for e in tags.len()..sc.graph.edges.len() {
                let words = sc.graph.edges[e].words();
                let steps = (sc.mode == Mode::Why)
                    .then(|| sc.path.edges.get(&e).map(|s| gm::step_numbers(s)))
                    .flatten();
                tags.push(Some(tag(self, &words, steps.as_deref())));
            }
            sc.tags = tags;
            sc.bends = gm::pair_bends(&sc.graph.edges);
            let sizes = sc.sizes();
            let (w, h) = (f64::from(self.width()), f64::from(self.height()));
            let start = gm::seed(&sc.graph, &sizes, kept, spread(w, h));
            let mut pinned: Vec<bool> = (0..sc.graph.nodes.len())
                .map(|i| sc.pinned.get(i).copied().unwrap_or(false) || hold.contains(&i))
                .collect();
            for &f in &sc.graph.focus {
                if sc.graph.focus.len() == 1 && !kept.contains_key(&sc.graph.nodes[f].id) {
                    pinned[f] = true;
                }
            }
            sc.pinned = (0..sc.graph.nodes.len())
                .map(|i| sc.pinned.get(i).copied().unwrap_or(false))
                .collect();
            sc.pos = start.clone();
            sc.recompute_faded();
            let edges: Vec<(usize, usize)> =
                sc.graph.edges.iter().map(|e| (e.from, e.to)).collect();
            let n = sc.graph.nodes.len();
            (sizes, edges, start, pinned, n)
        };
        self.imp().stats.borrow_mut().looks_ms = t.elapsed().as_secs_f64() * 1000.0;
        if !self.imp().scene.borrow().moved {
            let (w, h) = self.size();
            if w > 0.0 {
                let mut sc = self.imp().scene.borrow_mut();
                sc.camera = sc.resting(w, h);
            }
        }
        self.queue_draw();
        self.announce();
        let generation = self.imp().layout_gen.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 0 {
            return;
        }
        // a capture, a test or reduced motion: only the end; otherwise a frame every few steps
        let instant =
            std::env::var_os("KALANGO_MIND_CAPTURA").is_some() || crate::motion::reduced();
        let every = if instant { usize::MAX } else { 6 };
        let cap = if hold.is_empty() {
            gm::MAX_ITERATIONS
        } else {
            gm::MAX_ITERATIONS / 2
        };
        let current = self.imp().layout_gen.clone();
        let apart = spread(f64::from(self.width()), f64::from(self.height()));
        self.imp().spread.set(apart);
        let held: Held = Arc::default();
        *self.imp().held.borrow_mut() = held.clone();
        let (tx, rx) = async_channel::bounded::<(Vec<P>, bool, usize)>(2);
        let started = Instant::now();
        let spawned = std::thread::Builder::new()
            .name("mind-graph-layout".into())
            .spawn(move || {
                let mut l = gm::Layout::new(start, sizes, &edges, pinned, cap).with_spread(apart);
                let alive = || current.load(Ordering::SeqCst) == generation;
                let take = |l: &mut gm::Layout| {
                    if let Ok(mut h) = held.lock() {
                        for (i, at) in h.drain(..) {
                            l.hold(i, at);
                        }
                    }
                };
                gm::run(&mut l, every, alive, take, |pos, last, steps| {
                    alive() && tx.send_blocking((pos.to_vec(), last, steps)).is_ok()
                });
            });
        if spawned.is_err() {
            return;
        }
        if measuring() {
            self.imp().stats.borrow_mut().enter(Some("layout"));
        }
        self.imp().scene.borrow_mut().layout_running = true;
        self.tick();
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let mut ended = false;
            while let Ok((pos, last, steps)) = rx.recv().await {
                let Some(me) = weak.upgrade() else { break };
                if me.imp().layout_gen.load(Ordering::SeqCst) != generation {
                    // a newer layout owns the frames now
                    ended = true;
                    break;
                }
                me.apply(pos, last);
                if last {
                    ended = true;
                    let mut st = me.imp().stats.borrow_mut();
                    st.layout_ms = started.elapsed().as_secs_f64() * 1000.0;
                    st.layout_steps = steps;
                    drop(st);
                    me.layout_ended();
                    break;
                }
            }
            // the layout's thread ended without its last frame (it died): the canvas stops waiting for it, or the
            // tick would draw at 60 frames a second for ever
            if !ended {
                if let Some(me) = weak.upgrade() {
                    if me.imp().layout_gen.load(Ordering::SeqCst) == generation {
                        me.imp().scene.borrow_mut().layout_running = false;
                        me.queue_draw();
                    }
                }
            }
        });
    }

    fn apply(&self, pos: Vec<P>, last: bool) {
        let (w, h) = self.size();
        let dragging = (*self.imp().drag.borrow()).and_then(|d| d.0);
        let mut sc = self.imp().scene.borrow_mut();
        if pos.len() != sc.pos.len() {
            return;
        }
        for (i, p) in pos.into_iter().enumerate() {
            // a node the person holds or dropped stays where the person put it
            if Some(i) == dragging || sc.pinned.get(i).copied().unwrap_or(false) {
                continue;
            }
            sc.pos[i] = p;
        }
        if !sc.moved && w > 0.0 {
            sc.camera = sc.resting(w, h);
        }
        if last {
            sc.layout_running = false;
        }
        drop(sc);
        self.queue_draw();
    }

    /// `KALANGO_MIND_GRAFO_BANCO=<n>`: an exercise of `n / 60` s ([`exercise_camera`]) as `n` frames drawn back to
    /// back off the screen with the window's own renderer, each its snapshot and then the renderer's whole work (the
    /// GPU's included: the picture is read back into memory, which waits for it), by stretch (`banco_arrasto`, …),
    /// with the render nodes each frame asked for. Unlike the frames on the screen, this does not wait for the display
    /// or the compositor. `KALANGO_MIND_GRAFO_FOTO=<prefix>` keeps the middle picture of each stretch.
    fn bench(&self, frames: usize) {
        let Some(renderer) = self.native().and_then(|n| n.renderer()) else {
            return;
        };
        let (w, h) = self.size();
        let base = self.imp().scene.borrow().camera;
        // at the device's scale and on its pixels, as the window draws it: the picture starts where a device pixel
        // starts, as the drawing snaps to them from the canvas's place on the window
        let (scale, (gx, gy)) = device_frame(self);
        let sf = scale as f32;
        let within = |g: f64| ((g * scale).floor() - g * scale) as f32;
        let viewport = graphene::Rect::new(within(gx), within(gy), w as f32 * sf, h as f32 * sf);
        let seconds = frames as f64 / 60.0;
        let at = |k: usize| exercise_camera(base, k as f64 / 60.0, seconds, (w / 2.0, h / 2.0));
        // the picture read back, the same memory every frame
        let mut back: Vec<u8> = Vec::new();
        // the middle frame of each stretch (its picture: the zoom moving, the drags at their zoom)
        let names: Vec<&str> = (0..frames).map(|k| at(k).0).collect();
        let middles: Vec<usize> = names
            .chunk_by(|a, b| a == b)
            .scan(0, |from, run| {
                let mid = *from + run.len() / 2;
                *from += run.len();
                Some(mid)
            })
            .collect();
        for k in 0..frames {
            let (name, cam) = at(k);
            self.imp().scene.borrow_mut().camera = cam;
            self.imp().stats.borrow_mut().enter(Some(match name {
                "arrasto" => "banco_arrasto",
                "zoom" => "banco_zoom",
                "arrasto_perto" => "banco_arrasto_perto",
                _ => "banco_denso",
            }));
            let t = Instant::now();
            let snap = gtk::Snapshot::new();
            snap.scale(sf, sf);
            self.imp().snapshot(&snap);
            let node = snap.to_node();
            let picture = node
                .as_ref()
                .map(|node| renderer.render_texture(node, Some(&viewport)));
            if let Some(p) = &picture {
                let stride = 4 * p.width().max(0) as usize;
                back.resize(stride * p.height().max(0) as usize, 0);
                p.download(&mut back, stride);
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            // `KALANGO_MIND_GRAFO_FOTO=<prefix>`: the middle frame of each stretch as `<prefix>-<stretch>.png`
            if let (Some(prefix), Some(p), true) = (
                std::env::var_os("KALANGO_MIND_GRAFO_FOTO"),
                &picture,
                middles.contains(&k),
            ) {
                let mut path = std::path::PathBuf::from(prefix).into_os_string();
                path.push(format!("-{name}.png"));
                let _ = p.save_to_png(path);
            }
            // what the frame asked of the renderer (counted after the time is taken)
            let mut count = NodeCount::default();
            if let Some(node) = &node {
                count_nodes(node, &mut count);
            }
            let mut st = self.imp().stats.borrow_mut();
            st.drew = false;
            if let Some(now) = st.now() {
                now.frames.push(ms);
                if let Some(d) = now.drawn.last_mut() {
                    d.nodes = count;
                }
            }
        }
        self.imp().stats.borrow_mut().enter(None);
        self.imp().scene.borrow_mut().camera = base;
        self.queue_draw();
    }

    /// Pictures stood in for their size while the zoom moved ([`IconCache`]): 150 ms after the last frame that had
    /// one, the canvas is drawn again with their own pictures.
    fn redraw_sharp(&self) {
        if self.imp().sharp_due.replace(Some(Instant::now())).is_none() {
            self.wait_sharp(SHARP_AFTER);
        }
    }

    fn wait_sharp(&self, wait: std::time::Duration) {
        let me = self.downgrade();
        glib::timeout_add_local_once(wait, move || {
            let Some(me) = me.upgrade() else { return };
            let Some(last) = me.imp().sharp_due.get() else {
                return;
            };
            // another frame stood in since: wait on from it
            let since = last.elapsed();
            if since < SHARP_AFTER {
                me.wait_sharp(SHARP_AFTER - since);
            } else {
                me.imp().sharp_due.set(None);
                me.queue_draw();
            }
        });
    }

    fn layout_ended(&self) {
        // the list beside the graph: what the layout laid out under it moves into the room right of it
        let room = self.imp().room.get();
        if room > 0.0 {
            self.make_room(room);
        }
        if !measuring() {
            return;
        }
        // a small graph's layout can end before the window's first frame: the measurement waits for it (the canvas
        // at its size, the camera at rest), 10 s at most
        let me = self.downgrade();
        let mut waited = 0;
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(me) = me.upgrade() else {
                return glib::ControlFlow::Break;
            };
            waited += 1;
            let shown = !me.imp().stats.borrow().renderer.is_empty() && me.width() > 0;
            if !shown && waited < 100 {
                return glib::ControlFlow::Continue;
            }
            me.measure_after_layout();
            glib::ControlFlow::Break
        });
    }

    /// `KALANGO_MIND_GRAFO_BANCO` and `KALANGO_MIND_GRAFO_EXERCICIO` once a layout ended (else the numbers so far).
    fn measure_after_layout(&self) {
        if let Some(n) = std::env::var("KALANGO_MIND_GRAFO_BANCO")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        {
            self.bench(n);
        }
        if let Some(s) = std::env::var("KALANGO_MIND_GRAFO_EXERCICIO")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
        {
            let cam = self.imp().scene.borrow().camera;
            *self.imp().exercise.borrow_mut() = Some((Instant::now(), s, cam));
            self.tick();
        } else {
            self.imp().stats.borrow_mut().enter(None);
            self.write_stats();
        }
    }

    /// `KALANGO_MIND_GRAFO_MEDIR`: the numbers of the last layout and of the frames since.
    fn write_stats(&self) {
        let Some(path) = std::env::var_os("KALANGO_MIND_GRAFO_MEDIR") else {
            return;
        };
        let st = self.imp().stats.borrow();
        let sc = self.imp().scene.borrow();
        let mut stretches = serde_json::Map::new();
        for (name, s) in &st.stretches {
            let over = |ms: f64| s.intervals.iter().filter(|&&v| v > ms).count();
            let share = |k: usize| 100.0 * k as f64 / s.intervals.len().max(1) as f64;
            let drawn = |f: fn(&Drawn) -> usize| {
                let v: Vec<f64> = s.drawn.iter().map(|d| f(d) as f64).collect();
                serde_json::json!({"p50": percentile(&v, 0.5), "max": v.iter().copied().fold(0.0, f64::max)})
            };
            stretches.insert(
                (*name).to_owned(),
                serde_json::json!({
                    // the frame clock's ticks (a tick may draw nothing: the canvas not shown yet) and the frames
                    // the canvas drew
                    "ticks": s.intervals.len(),
                    "quadros_desenhados": s.snapshots.len(),
                    "intervalo_ms": spread_of(&s.intervals),
                    "acima_de_16_7ms": over(16.7),
                    "acima_de_16_7ms_pct": share(over(16.7)),
                    "acima_de_25ms": over(25.0),
                    "intervalo_relogio_ms": spread_of(&s.walls),
                    "relogio_acima_de_16_7ms_pct":
                        100.0 * s.walls.iter().filter(|&&v| v > 16.7).count() as f64 / s.walls.len().max(1) as f64,
                    "snapshot_ms": spread_of(&s.snapshots),
                    "quadro_ms": spread_of(&s.frames),
                    "desenhado": {
                        "nos_inteiros": drawn(|d| d.full),
                        "pontos": drawn(|d| d.dots),
                        "arestas": drawn(|d| d.edges),
                        "rotulos": drawn(|d| d.words),
                        "textos": drawn(|d| d.texts),
                        "nos_de_render": drawn(|d| d.nodes.all),
                        "gradientes": drawn(|d| d.nodes.gradients),
                        "texturas": drawn(|d| d.nodes.textures),
                        "cores": drawn(|d| d.nodes.colors),
                        "nos_de_texto": drawn(|d| d.nodes.texts),
                        "arestas_us": drawn(|d| d.edges_us),
                        "nos_us": drawn(|d| d.nodes_us),
                    },
                }),
            );
        }
        // a window hidden under others (or minimized) draws a frame every 2 s: the numbers say so
        let surface = self.native().and_then(|n| n.surface());
        let window = surface
            .clone()
            .and_then(|s| s.downcast::<gdk::Toplevel>().ok())
            .map(|t| format!("{:?}", t.state()))
            .unwrap_or_default();
        let monitor = surface
            .and_then(|s| s.display().monitor_at_surface(&s))
            .map(|m| {
                let g = m.geometry();
                format!(
                    "{} {}×{}+{}+{} {} mHz",
                    m.connector().unwrap_or_default(),
                    g.width(),
                    g.height(),
                    g.x(),
                    g.y(),
                    m.refresh_rate()
                )
            })
            .unwrap_or_default();
        let v = serde_json::json!({
            "renderizador": st.renderer,
            "janela": window,
            "monitor": monitor,
            "atualizacao_da_tela_ms": st.refresh_ms,
            "nos": sc.graph.nodes.len(),
            "arestas": sc.graph.edges.len(),
            "medir_textos_ms": st.looks_ms,
            "layout_ms": st.layout_ms,
            "layout_passos": st.layout_steps,
            "canvas": [self.width(), self.height()],
            "escala": self.scale_factor(),
            "trechos": stretches,
        });
        let _ = std::fs::write(path, serde_json::to_string_pretty(&v).unwrap_or_default());
    }
}

// ---- the view: the canvas and what floats over it

/// The graph with its focus bar, zoom, legend, minimap and the list of neighbours.
pub struct GraphView {
    pub root: gtk::Overlay,
    canvas: Canvas,
    mode: Mode,
    status: gtk::Box,
    status_title: gtk::Label,
    status_text: gtk::Label,
    focus_bar: gtk::Box,
    focus_name: gtk::Label,
    focus_hops: gtk::Label,
    focus_count: gtk::Label,
    focus_divider: gtk::Box,
    zoom: gtk::Box,
    tools: gtk::Box,
    list_toggle: gtk::ToggleButton,
    legend: gtk::Box,
    legend_button: gtk::ToggleButton,
    list_panel: gtk::Box,
    list_title: gtk::Label,
    list_count: gtk::Label,
    /// What the list may miss (links not in the graph, the service's reading ceiling).
    list_note: gtk::Label,
    list_keys: gtk::Label,
    list: gtk::ListBox,
    list_expand: gtk::Button,
    list_open: gtk::Button,
    /// "Why" (a page with no inspector): the node the person picked, with its way to the detail.
    pick: gtk::Box,
    pick_type: gtk::Box,
    pick_name: gtk::Label,
    pick_sub: gtk::Label,
    /// The controls in their compact places (the narrow design's): see [`compact_for`].
    narrow: Cell<bool>,
    window_narrow: Cell<bool>,
    /// Everything the service sent (the canvas draws it through `keep`, the page's filters).
    full: RefCell<Graph>,
    keep: RefCell<Option<Keep>>,
    /// Where hidden nodes were, for when a filter shows them again.
    places: RefCell<HashMap<String, P>>,
    me: std::rc::Weak<GraphView>,
}

/// The nodes the person dragged while a layout runs, and where to: the UI thread puts them, the layout's thread takes
/// them before its next step.
type Held = Arc<Mutex<Vec<(usize, P)>>>;

/// The list of neighbours' width (wide: it floats at the canvas's left).
const LIST_WIDTH: i32 = 300;

/// Below this canvas width the list of neighbours does not float beside the graph (the room right of it would be too
/// narrow for a neighbourhood): it takes the canvas, up to the controls on the right (the design's 1 024 px screen).
const LIST_BESIDE_FROM: i32 = 760;

/// The nodes a page's filters let through (the focus always shows).
pub type Keep = Rc<dyn Fn(&gm::Node) -> bool>;

/// Below this canvas width the wide design's controls do not fit (the focus bar and the zoom side by side, the legend
/// beside the minimap): the narrow design's take their place.
const COMPACT_BELOW: i32 = 560;

/// Below this canvas height the wide Explorer's legend and minimap (150 px at the bottom) would leave the
/// neighbourhood too little room, and its words would shrink past reading: the narrow design's controls instead.
const COMPACT_SHORT_BELOW: i32 = 640;

/// The narrow design's controls: a narrow window, a narrow canvas, or a short Explorer canvas.
fn compact_for(mode: Mode, window_narrow: bool, width: i32, height: i32) -> bool {
    window_narrow
        || (width > 0 && width < COMPACT_BELOW)
        || (mode == Mode::Explorer && height > 0 && height < COMPACT_SHORT_BELOW)
}

impl GraphView {
    pub fn new(mode: Mode) -> Rc<GraphView> {
        let canvas = Canvas::new(mode);
        let root = gtk::Overlay::new();
        root.set_child(Some(&canvas));
        root.set_widget_name("graph-canvas");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_overflow(gtk::Overflow::Hidden);

        // the state over an empty canvas (loading, nothing around, failed): the design's "Nada em foco", the graph's
        // icon in its 48 px tile, 20 px over the title, the words 8 px under it, all centred in the canvas
        let status = vbox(8);
        status.add_css_class("graph-status");
        status.set_halign(gtk::Align::Center);
        status.set_valign(gtk::Align::Center);
        status.set_margin_start(12);
        status.set_margin_end(12);
        status.set_widget_name("graph-status");
        let tile = hbox(0);
        tile.add_css_class("graph-status-icon");
        tile.set_halign(gtk::Align::Center);
        tile.set_homogeneous(true);
        tile.append(&icon("graph-big", 20, &[]));
        tile.set_margin_bottom(12);
        status.append(&tile);
        let status_title = label("", &["graph-status-title"]);
        status_title.set_widget_name("graph-status-title");
        status_title.set_xalign(0.5);
        let status_text = widgets::wrapping("", &["graph-status-text"]);
        status_text.set_widget_name("graph-status-text");
        status_text.set_max_width_chars(70);
        status_text.set_xalign(0.5);
        status_text.set_justify(gtk::Justification::Center);
        status.append(&status_title);
        status.append(&status_text);
        status.set_visible(false);
        status.set_can_target(false);
        root.add_overlay(&status);

        // "Foco em Orla · vizinhança de 1 salto | 8 de 1 284 nós | Sair do foco"
        let focus_bar = hbox(8);
        focus_bar.add_css_class("graph-float");
        focus_bar.add_css_class("graph-focus-bar");
        focus_bar.set_widget_name("graph-focus-bar");
        focus_bar.set_halign(gtk::Align::Start);
        focus_bar.set_valign(gtk::Align::Start);
        focus_bar.set_margin_start(12);
        focus_bar.set_margin_top(12);
        focus_bar.set_margin_end(60);
        // the design's small graph (9,34 × 8,75), 11 px in from the bar's edge
        focus_bar.append(&icon("graph-small", 10, &["accent-fg"]));
        focus_bar.append(&label(tr("Focus on"), &["muted"]));
        let focus_name = widgets::ellipsized("", &["semibold"]);
        focus_name.set_max_width_chars(24);
        focus_bar.append(&focus_name);
        let focus_hops = label("", &["muted"]);
        focus_bar.append(&focus_hops);
        let divider = gtk::Box::new(gtk::Orientation::Vertical, 0);
        divider.add_css_class("graph-divider");
        divider.set_valign(gtk::Align::Center);
        focus_bar.append(&divider);
        let focus_count = label("", &["muted"]);
        focus_count.set_widget_name("graph-count");
        focus_bar.append(&focus_count);
        let leave = gtk::Button::new();
        leave.add_css_class("graph-leave");
        leave.set_widget_name("btn-leave-focus");
        leave.set_valign(gtk::Align::Center);
        let lb = hbox(4);
        lb.append(&icon("x", 8, &[]));
        lb.append(&label(tr("Leave the focus"), &[]));
        leave.set_child(Some(&lb));
        focus_bar.append(&leave);
        focus_bar.set_visible(false);
        root.add_overlay(&focus_bar);

        // zoom: +, −, a line, fit
        let zoom = vbox(0);
        zoom.add_css_class("graph-float");
        zoom.add_css_class("graph-zoom");
        zoom.set_widget_name("zoom");
        zoom.set_halign(gtk::Align::End);
        let zoom_in = tool_button("plus", tr("Zoom in"), "graph-zoom-in");
        let zoom_out = tool_button("minus", tr("Zoom out"), "graph-zoom-out");
        let fit = tool_button("fit", tr("Fit the graph in view"), "graph-fit");
        let zline = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        zline.add_css_class("graph-divider");
        zoom.append(&zoom_in);
        zoom.append(&zoom_out);
        zoom.append(&zline);
        zoom.append(&fit);
        root.add_overlay(&zoom);

        // the list that stands in for the canvas
        let tools = vbox(0);
        tools.add_css_class("graph-float");
        tools.add_css_class("graph-tools");
        tools.set_widget_name("graph-tools");
        tools.set_halign(gtk::Align::End);
        let list_toggle = gtk::ToggleButton::new();
        list_toggle.add_css_class("graph-tool");
        list_toggle.set_widget_name("graph-list-toggle");
        // the design's wide list (12 × 8), centred in the 36 px button
        list_toggle.set_child(Some(&icon("list-wide", 14, &[])));
        list_toggle.set_tooltip_text(Some(tr("The neighbours as a list")));
        list_toggle.update_property(&[gtk::accessible::Property::Label(tr(
            "The neighbours as a list",
        ))]);
        tools.append(&list_toggle);
        root.add_overlay(&tools);

        // "Why": the picked node and "Abrir detalhe" (bottom left; the Explorer's inspector does this there)
        // the design's card: the type's circle, the name over "Pessoa · confirmado · 3 ligações", the button
        let pick = hbox(10);
        pick.add_css_class("graph-float");
        pick.add_css_class("graph-pick");
        pick.set_widget_name("graph-pick");
        pick.set_halign(gtk::Align::Start);
        pick.set_valign(gtk::Align::End);
        pick.set_margin_start(12);
        pick.set_margin_bottom(9);
        pick.set_margin_end(58);
        let pick_type = hbox(0);
        pick_type.set_valign(gtk::Align::Center);
        pick.append(&pick_type);
        // the design's column hugs its words (170 px for "Pessoa · confirmado · 3 ligações"); on a narrow canvas
        // they shorten with "…" and the card stays clear of the controls on the right
        let pick_col = vbox(1);
        pick_col.set_valign(gtk::Align::Center);
        pick_col.set_hexpand(true);
        let pick_name = widgets::ellipsized("", &["graph-pick-name"]);
        pick_name.set_widget_name("graph-pick-name");
        pick_name.set_max_width_chars(28);
        pick_col.append(&pick_name);
        let pick_sub = widgets::ellipsized("", &["graph-pick-sub"]);
        pick_sub.set_max_width_chars(28);
        pick_col.append(&pick_sub);
        pick.append(&pick_col);
        let pick_open = action_button(tr("Open detail"), "btn-graph-pick-open");
        pick.append(&pick_open);
        pick.set_visible(false);
        root.add_overlay(&pick);

        let list_panel = vbox(8);
        list_panel.add_css_class("graph-float");
        list_panel.add_css_class("graph-list");
        list_panel.set_widget_name("graph-list");
        list_panel.set_halign(gtk::Align::Start);
        list_panel.set_valign(gtk::Align::Fill);
        list_panel.set_margin_start(12);
        list_panel.set_margin_top(12);
        list_panel.set_margin_bottom(12);
        list_panel.set_size_request(LIST_WIDTH, -1);
        // "Vizinhos de Orla 7", the actions, a line, the rows, the keys
        let list_head = hbox(8);
        let list_title = widgets::ellipsized("", &["graph-list-title"]);
        list_title.set_widget_name("graph-list-title");
        list_title.set_hexpand(false);
        list_title.set_max_width_chars(30);
        list_head.append(&list_title);
        let list_count = label("", &["graph-list-count"]);
        list_count.set_widget_name("graph-list-count");
        list_count.set_valign(gtk::Align::Baseline);
        list_title.set_valign(gtk::Align::Baseline);
        list_head.append(&list_count);
        list_panel.append(&list_head);
        let list_note = widgets::wrapping("", &["graph-list-note"]);
        list_note.set_max_width_chars(1);
        list_note.set_visible(false);
        list_panel.append(&list_note);
        let list_expand = action_button(tr("Bring its neighbours"), "btn-graph-expand");
        let list_open = action_button(tr("Open detail"), "btn-graph-open");
        let list_actions = hbox(6);
        list_actions.append(&list_expand);
        list_actions.append(&list_open);
        list_panel.append(&list_actions);
        let list_line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        list_line.add_css_class("graph-list-divider");
        list_panel.append(&list_line);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.set_activate_on_single_click(true);
        list.update_property(&[gtk::accessible::Property::Label(tr("Neighbours"))]);
        let sw = gtk::ScrolledWindow::new();
        sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        sw.set_vexpand(true);
        sw.set_child(Some(&list));
        list_panel.append(&sw);
        // the keys, under the rows (not on a narrow window: fingers, not keys)
        let list_keys = widgets::wrapping(
            tr("↑ ↓ pick · Enter opens the detail · Space brings the neighbours"),
            &["graph-list-keys"],
        );
        list_keys.set_max_width_chars(1);
        list_keys.set_widget_name("graph-list-keys");
        list_panel.append(&list_keys);
        list_panel.set_visible(false);
        root.add_overlay(&list_panel);

        // the legend: "Tipo" and "Estado" (wide), behind a "Legenda" button (narrow)
        let legend = legend_panel();
        legend.set_halign(gtk::Align::Start);
        legend.set_valign(gtk::Align::End);
        legend.set_margin_start(12);
        legend.set_margin_bottom(12);
        root.add_overlay(&legend);
        let legend_button = gtk::ToggleButton::new();
        legend_button.add_css_class("graph-legend-button");
        legend_button.set_widget_name("graph-legend-button");
        let lbb = hbox(5);
        lbb.append(&icon("info", 11, &[]));
        lbb.append(&label(tr("Legend"), &[]));
        legend_button.set_child(Some(&lbb));
        legend_button.set_halign(gtk::Align::Start);
        legend_button.set_valign(gtk::Align::End);
        legend_button.set_margin_start(10);
        legend_button.set_margin_bottom(10);
        legend_button.set_visible(false);
        root.add_overlay(&legend_button);

        let view = Rc::new_cyclic(|me| GraphView {
            root,
            canvas,
            mode,
            status,
            status_title,
            status_text,
            focus_bar,
            focus_name,
            focus_hops,
            focus_count,
            focus_divider: divider,
            zoom,
            tools,
            list_toggle,
            legend,
            legend_button,
            list_panel,
            list_title,
            list_count,
            list_note,
            list_keys,
            list,
            list_expand,
            list_open,
            pick,
            pick_type,
            pick_name,
            pick_sub,
            narrow: Cell::new(false),
            window_narrow: Cell::new(false),
            full: RefCell::new(Graph::default()),
            keep: RefCell::new(None),
            places: RefCell::new(HashMap::new()),
            me: me.clone(),
        });
        let w = view.me.clone();
        *view.canvas.imp().resized.borrow_mut() = Some(Box::new(move |width, height| {
            let Some(v) = w.upgrade() else { return };
            // a canvas much narrower or wider than the one the nodes were laid out for: lay them out again for it
            let laid = v.canvas.imp().spread.get();
            let fits = gm::spread_for(f64::from(width), f64::from(height));
            if (fits - laid).abs() > 0.1 && v.has_graph() {
                let c = v.canvas.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(c) = c.upgrade() {
                        c.respread();
                    }
                });
            }
            let compact = compact_for(v.mode, v.window_narrow.get(), width, height);
            // an open list beside the graph on a canvas that got too narrow for both (or the other way round)
            let fills = compact || (width > 0 && width < LIST_BESIDE_FROM);
            if v.list_panel.is_visible()
                && compact == v.narrow.get()
                && fills != (v.list_panel.halign() == gtk::Align::Fill)
            {
                let w = v.me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(v) = w.upgrade() {
                        v.place_overlays();
                    }
                });
            }
            if compact != v.narrow.get() {
                // after this allocation: the controls change their size requests
                let w = v.me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(v) = w.upgrade() {
                        v.arrange();
                    }
                });
            }
        }));
        let c = view.canvas.clone();
        zoom_in.connect_clicked(move |_| c.zoom_by(Camera::STEP, None, true));
        let c = view.canvas.clone();
        zoom_out.connect_clicked(move |_| c.zoom_by(1.0 / Camera::STEP, None, true));
        let c = view.canvas.clone();
        fit.connect_clicked(move |_| c.fit(true));
        let c = view.canvas.clone();
        leave.connect_clicked(move |_| c.emit(GraphEvent::Leave));
        let w = view.me.clone();
        view.list_toggle.connect_toggled(move |t| {
            if let Some(v) = w.upgrade() {
                v.list_panel.set_visible(t.is_active());
                // the open list's button is lit (the design's "aberta": the accent at 18 %, its border)
                if t.is_active() {
                    v.tools.add_css_class("on");
                } else {
                    v.tools.remove_css_class("on");
                }
                v.place_overlays();
                if t.is_active() {
                    v.render_list();
                    v.focus_row(None);
                }
                v.keep_room();
            }
        });
        let w = view.me.clone();
        view.legend_button.connect_toggled(move |t| {
            if let Some(v) = w.upgrade() {
                v.legend.set_visible(t.is_active() && v.narrow.get());
                v.place_overlays();
            }
        });
        let w = view.me.clone();
        view.list.connect_row_activated(move |_, row| {
            let Some(v) = w.upgrade() else { return };
            let i = row.index();
            let target = row.widget_name().to_string();
            if i < 0 || target.is_empty() {
                return;
            }
            let (idx, came_from) = {
                let sc = v.canvas.imp().scene.borrow();
                let from = sc
                    .selected
                    .or_else(|| sc.graph.focus.first().copied())
                    .map(|i| sc.graph.nodes[i].id.clone());
                (sc.graph.index(&target), from)
            };
            if let Some(idx) = idx {
                // the list follows the selection (it is drawn again for the node picked): the keyboard stays in it,
                // on the row of the node it came from, so going back is one Enter
                v.canvas.select(Some(idx), true);
                v.canvas.reveal(idx);
                v.focus_row(came_from.as_deref());
            }
        });
        // the list's and the pick's "Abrir detalhe": the node picked (the focus when none is)
        for b in [&view.list_open, &pick_open] {
            let c = view.canvas.clone();
            b.connect_clicked(move |_| {
                let sc = c.imp().scene.borrow();
                let Some(i) = sc.selected.or_else(|| sc.graph.focus.first().copied()) else {
                    return;
                };
                let id = sc.graph.nodes[i].id.clone();
                drop(sc);
                c.emit(GraphEvent::Open(id));
            });
        }
        let c = view.canvas.clone();
        view.list_expand.connect_clicked(move |_| {
            let sc = c.imp().scene.borrow();
            let Some(i) = sc.selected.or_else(|| sc.graph.focus.first().copied()) else {
                return;
            };
            let ask = sc.graph.ask(i);
            drop(sc);
            if let Some(a) = ask {
                c.emit(GraphEvent::Expand(a));
            }
        });
        view.place_overlays();
        view.show_status(Some((
            tr("Nothing in focus"),
            tr("Pick a result in the list to see what is around it."),
        )));
        view
    }

    /// A graph is on screen (an error then is a toast, not the canvas's state).
    pub fn has_graph(&self) -> bool {
        !self.canvas.imp().scene.borrow().pos.is_empty()
    }

    /// What the page does when the person acts in the graph. The list of neighbours follows the selection.
    pub fn connect(&self, f: impl Fn(GraphEvent) + 'static) {
        let w = self.me.clone();
        let f = Rc::new(f);
        *self.canvas.imp().on_event.borrow_mut() = Some(Rc::new(move |e: GraphEvent| {
            if let (GraphEvent::Selected(id), Some(v)) = (&e, w.upgrade()) {
                if v.list_panel.is_visible() {
                    v.render_list();
                }
                v.show_pick(Some(id));
            }
            f(e);
        }));
    }

    pub fn set_narrow(&self, narrow: bool) {
        self.window_narrow.set(narrow);
        self.arrange();
    }

    /// Compact or wide controls, by the window and the canvas's size.
    fn arrange(&self) {
        let compact = compact_for(
            self.mode,
            self.window_narrow.get(),
            self.canvas.width(),
            self.canvas.height(),
        );
        self.narrow.set(compact);
        {
            let mut sc = self.canvas.imp().scene.borrow_mut();
            sc.narrow = compact;
            sc.bare = self.window_narrow.get() && self.mode == Mode::Why;
        }
        self.place_overlays();
        self.canvas.queue_resize();
    }

    /// The floating parts where the design puts them: wide, the focus bar top left, the zoom top right, the legend
    /// bottom left and the minimap bottom right; narrow, the zoom bottom right and "Legenda" bottom left.
    fn place_overlays(&self) {
        // the words under what floats move out at the next frame
        self.canvas.queue_draw();
        let narrow = self.narrow.get();
        let has = !self.canvas.imp().scene.borrow().pos.is_empty();
        self.zoom.set_valign(if narrow {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        // the design's places: 10 px from the right and 12 from the top (wide), 8 from the right and 23 from the
        // bottom (narrow, over the inspector sheet's edge)
        self.zoom.set_margin_end(if narrow { 8 } else { 10 });
        self.zoom.set_margin_top(12);
        self.zoom.set_margin_bottom(if narrow { 23 } else { 12 });
        self.tools.set_valign(if narrow {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        // the narrow "Why" (the list's button alone, at the bottom right) has it 10 px in, as the design
        let narrow_why = self.window_narrow.get() && self.mode == Mode::Why;
        self.tools
            .set_margin_end(if narrow && !narrow_why { 8 } else { 10 });
        // under the zoom (wide), above it (narrow)
        self.tools.set_margin_top(12 + 97 + 8);
        // the narrow "Why" is the graph alone (the design): the pager under it walks the steps, and the keys and the
        // fingers still zoom. A "Why" canvas only narrow (a 700 to 1000 px window, the steps beside it) keeps the zoom,
        // in the narrow design's place
        self.zoom.set_visible(has && !narrow_why);
        // the list of neighbours stays (the graph's other way in, for the keyboard and a screen reader): alone at
        // the bottom right of the narrow "Why"
        self.tools.set_visible(has);
        self.tools
            .set_margin_bottom(if narrow_why { 10 } else { 23 + 97 + 8 });
        // the focus bar everywhere in the Explorer (its "Sair do foco" is the way back to the results on a narrow
        // window); compact, only the name and the button
        self.focus_bar
            .set_visible(has && self.mode == Mode::Explorer);
        self.focus_bar.set_margin_end(if narrow { 12 } else { 60 });
        for w in [
            self.focus_hops.upcast_ref::<gtk::Widget>(),
            self.focus_divider.upcast_ref(),
            self.focus_count.upcast_ref(),
        ] {
            w.set_visible(!narrow);
        }
        self.legend_button
            .set_visible(has && narrow && self.mode == Mode::Explorer);
        if narrow {
            self.legend
                .set_visible(has && self.legend_button.is_active());
            self.legend.set_margin_bottom(10 + 26 + 8);
            self.legend.set_margin_start(10);
        } else {
            self.legend.set_visible(has && self.mode == Mode::Explorer);
            // the design's legend sits 2 px over the canvas's bottom edge
            self.legend.set_margin_bottom(2);
            self.legend.set_margin_start(12);
        }
        // the list: beside the graph (wide), or taking the canvas up to the controls on the right (narrow, and a
        // canvas too narrow for both, the design's 1 024 px screen); in the Explorer always under the focus bar, and
        // beside the graph over the legend too
        // the empty canvas's words in the design's 420 px block, when the canvas has room for it
        let cw = self.canvas.width();
        self.status
            .set_size_request(if cw > 0 && cw < 420 + 24 { -1 } else { 420 }, -1);
        let fills = self.list_fills();
        let open = self.list_panel.is_visible();
        self.canvas.imp().room.set(if open && !fills {
            f64::from(self.list_panel.margin_start() + LIST_WIDTH)
        } else {
            0.0
        });
        self.list_panel.set_halign(if fills {
            gtk::Align::Fill
        } else {
            gtk::Align::Start
        });
        let explorer = self.mode == Mode::Explorer;
        self.list_panel
            .set_margin_top(if explorer { 12 + 36 + 8 } else { 12 });
        self.list_panel
            .set_margin_bottom(if explorer && !fills { 2 + 130 + 8 } else { 12 });
        // 8 px short of the zoom and the list's button (36 px, 8 or 10 from the edge)
        self.list_panel.set_margin_end(match (fills, narrow) {
            (false, _) => 0,
            (true, true) => 8 + 36 + 8,
            (true, false) => 10 + 36 + 8,
        });
        self.list_keys.set_visible(!narrow);
        // a list over the whole canvas covers the legend (and its button) and the minimap too
        if open && fills {
            self.legend.set_visible(false);
            self.legend_button.set_visible(false);
        }
        let covered = open && fills;
        let was = std::mem::replace(&mut self.canvas.imp().scene.borrow_mut().covered, covered);
        if was != covered {
            self.canvas.queue_draw();
        }
    }

    /// Beside the open list (wide), the neighbourhood moves into the room right of it, now and after each layout.
    fn keep_room(&self) {
        let room = if self.list_panel.is_visible() && !self.list_fills() {
            f64::from(self.list_panel.margin_start() + LIST_WIDTH)
        } else {
            0.0
        };
        self.canvas.imp().room.set(room);
        if room > 0.0 {
            self.canvas.make_room(room);
        }
    }

    /// The list of neighbours takes the canvas: a narrow one, or one too narrow for the list beside the graph.
    fn list_fills(&self) -> bool {
        let w = self.canvas.width();
        self.narrow.get() || (w > 0 && w < LIST_BESIDE_FROM)
    }

    fn show_status(&self, what: Option<(&str, &str)>) {
        match what {
            Some((title, text)) => {
                self.status_title.set_text(title);
                self.status_text.set_text(text);
                self.status_text.set_visible(!text.is_empty());
                self.status.set_visible(true);
            }
            None => self.status.set_visible(false),
        }
    }

    /// The words over the empty canvas change (`title` still showing, nothing drawn): `text` in their place.
    pub fn retell(&self, title: &str, text: &str) {
        if self.status.is_visible() && !self.has_graph() && self.status_title.text() == title {
            self.status_text.set_text(text);
        }
    }

    /// Nothing in focus: the canvas empties and says why.
    pub fn clear(&self, title: &str, text: &str) {
        self.show_pick(None);
        self.canvas.imp().layout_gen.fetch_add(1, Ordering::SeqCst);
        *self.full.borrow_mut() = Graph::default();
        {
            let mut sc = self.canvas.imp().scene.borrow_mut();
            let mode = sc.mode;
            let narrow = sc.narrow;
            let bare = sc.bare;
            *sc = Scene::new(mode);
            sc.narrow = narrow;
            sc.bare = bare;
        }
        self.canvas.queue_draw();
        self.list_toggle.set_active(false);
        self.place_overlays();
        self.show_status(Some((title, text)));
    }

    pub fn set_loading(&self) {
        self.show_pick(None);
        if self.canvas.imp().scene.borrow().pos.is_empty() {
            self.show_status(Some((tr("Looking around…"), "")));
        }
    }

    pub fn set_failed(&self, text: &str) {
        self.show_pick(None);
        self.clear(tr("Could not draw the graph"), text);
    }

    /// What the canvas draws of the whole graph: the nodes the filters let through.
    fn shown(&self) -> Graph {
        let full = self.full.borrow();
        match &*self.keep.borrow() {
            Some(keep) => full.filtered(|n| keep(n)),
            None => full.clone(),
        }
    }

    /// The page's filters changed: the graph hides (or shows again) the nodes they leave out; the rest stay put.
    pub fn set_filter(&self, keep: Option<Keep>) {
        *self.keep.borrow_mut() = keep;
        if !self.has_graph() {
            return;
        }
        let graph = self.shown();
        let (kept, moved) = {
            let mut sc = self.canvas.imp().scene.borrow_mut();
            let mut places = self.places.borrow_mut();
            for (n, p) in sc.graph.nodes.iter().zip(&sc.pos) {
                places.insert(n.id.clone(), *p);
            }
            let id = |i: usize| sc.graph.nodes[i].id.clone();
            let selected = sc.selected.map(id);
            let pinned: HashSet<String> = (0..sc.graph.nodes.len())
                .filter(|&i| sc.pinned.get(i).copied().unwrap_or(false))
                .map(id)
                .collect();
            sc.selected = selected
                .as_ref()
                .and_then(|s| graph.index(s))
                .or_else(|| graph.focus.first().copied());
            // a selected node the filter hid: the selection goes back to the focus, and the page hears it
            let now = sc.selected.map(|i| graph.nodes[i].id.clone());
            let moved = now.filter(|n| selected.as_ref().is_some_and(|s| s != n));
            sc.pinned = graph.nodes.iter().map(|n| pinned.contains(&n.id)).collect();
            sc.big = graph.focus.iter().copied().collect();
            sc.looks.clear();
            sc.tags.clear();
            sc.rings.get_mut().forget_nodes();
            sc.graph = graph;
            (places.clone(), moved)
        };
        // the nodes on screen stay put; while the layout still runs their places are halfway, so they only seed the
        // new one (the nodes the person dragged stay anyway)
        let hold: HashSet<usize> = {
            let sc = self.canvas.imp().scene.borrow();
            if sc.layout_running {
                HashSet::new()
            } else {
                (0..sc.graph.nodes.len())
                    .filter(|&i| kept.contains_key(&sc.graph.nodes[i].id))
                    .collect()
            }
        };
        self.canvas.relayout(&kept, &hold);
        self.sync_focus_bar();
        match moved {
            // the page's handler draws the list again with the selection
            Some(id) => self.canvas.emit(GraphEvent::Selected(id)),
            None if self.list_panel.is_visible() => self.render_list(),
            None => {}
        }
    }

    /// "Why": the node the person picked (its name and "Abrir detalhe"), or nothing.
    fn show_pick(&self, id: Option<&str>) {
        let node = id.filter(|_| self.mode == Mode::Why).and_then(|id| {
            let sc = self.canvas.imp().scene.borrow();
            sc.graph.index(id).map(|i| sc.graph.nodes[i].clone())
        });
        match node {
            Some(n) => {
                while let Some(c) = self.pick_type.first_child() {
                    self.pick_type.remove(&c);
                }
                self.pick_type.append(&type_badge(n.group));
                self.pick_name.set_text(&n.name);
                self.pick_name.set_tooltip_text(Some(&n.name));
                self.pick_sub.set_text(&node_line(&n));
                self.pick.set_visible(true);
            }
            None => self.pick.set_visible(false),
        }
    }

    /// A new focus: the graph of `hood` replaces what was on screen.
    pub fn set_graph(&self, hood: Hood) {
        self.show_pick(None);
        let full = Graph::new(hood);
        let empty = full.nodes.is_empty();
        *self.full.borrow_mut() = full;
        self.places.borrow_mut().clear();
        let graph = self.shown();
        let focus = graph.focus.first().copied();
        {
            let mut sc = self.canvas.imp().scene.borrow_mut();
            let (mode, narrow) = (sc.mode, sc.narrow);
            let bare = sc.bare;
            *sc = Scene::new(mode);
            sc.narrow = narrow;
            sc.bare = bare;
            sc.big = if mode == Mode::Explorer {
                graph.focus.iter().copied().collect()
            } else {
                HashSet::new()
            };
            sc.selected = if mode == Mode::Explorer { focus } else { None };
            sc.graph = graph;
        }
        if empty {
            self.clear(
                tr("Nothing around it"),
                tr("This item has no links to other nodes yet."),
            );
            return;
        }
        self.show_status(None);
        self.canvas.relayout(&HashMap::new(), &HashSet::new());
        self.sync_focus_bar();
        self.place_overlays();
        if self.list_panel.is_visible() {
            self.render_list();
        }
    }

    /// More of the graph around `around` (an expansion or its next page): the nodes on screen stay put.
    /// An expansion's answer: the nodes and edges it brings join the graph around `around`. When none shows (all
    /// were on screen already, or the filters hide them), the words that say so, for a toast.
    pub fn merge(&self, hood: Hood, around: &str) -> Option<String> {
        let (kept, hold, said) = {
            let mut sc = self.canvas.imp().scene.borrow_mut();
            sc.expanding.remove(around);
            let i = self.full.borrow().index(around)?;
            let count = |g: &Graph| (g.nodes.len(), g.edges.len());
            let name = self.full.borrow().nodes[i].name.clone();
            let whole = count(&self.full.borrow());
            let kept: HashMap<String, P> = sc
                .graph
                .nodes
                .iter()
                .zip(&sc.pos)
                .map(|(n, p)| (n.id.clone(), *p))
                .collect();
            // as in `set_filter`: a layout still running is not frozen halfway
            let hold: HashSet<usize> = if sc.layout_running {
                HashSet::new()
            } else {
                (0..sc.graph.nodes.len()).collect()
            };
            self.full.borrow_mut().merge(hood, i);
            // the filtered graph keeps its order: the page only appends to it, so the old nodes keep their words
            let before = std::mem::replace(&mut sc.graph, self.shown());
            let grew = count(&self.full.borrow()) != whole;
            let said = match gm::brought(&before, &sc.graph, grew) {
                gm::Brought::Something => None,
                gm::Brought::Hidden => Some(trf(
                    "The filters hide what is new around {name}.",
                    &[("name", name)],
                )),
                gm::Brought::Nothing => Some(trf(
                    "Nothing new around {name}: its neighbours are already on screen.",
                    &[("name", name)],
                )),
            };
            (kept, hold, said)
        };
        self.canvas.relayout(&kept, &hold);
        self.sync_focus_bar();
        if self.list_panel.is_visible() {
            self.render_list();
        }
        said
    }

    /// The expansion around `around` failed (the page says why): it can be asked again.
    pub fn expansion_failed(&self, around: &str) {
        self.canvas
            .imp()
            .scene
            .borrow_mut()
            .expanding
            .remove(around);
    }

    /// Selects a node by id without telling the page (it already knows).
    pub fn select_id(&self, id: &str) {
        let i = self.canvas.imp().scene.borrow().graph.index(id);
        if i.is_some() {
            self.canvas.select(i, false);
        }
    }

    /// The "Why" page: the graph around a belief, its path highlighted (the belief's edge and the steps, in the
    /// page's order).
    pub fn set_why(&self, hood: Hood, belief: &str, steps: &[StepTarget]) {
        self.show_pick(None);
        *self.full.borrow_mut() = Graph::new(hood);
        self.places.borrow_mut().clear();
        let graph = self.shown();
        let empty = graph.nodes.is_empty();
        {
            let mut sc = self.canvas.imp().scene.borrow_mut();
            let (mode, narrow, step) = (sc.mode, sc.narrow, sc.step);
            let bare = sc.bare;
            *sc = Scene::new(mode);
            sc.narrow = narrow;
            sc.bare = bare;
            sc.step = step;
            sc.path = gm::why_path(&graph, belief, steps);
            sc.graph = graph;
        }
        if empty {
            self.clear(
                tr("Nothing around it"),
                tr("The belief's ends have no other links yet."),
            );
            return;
        }
        self.show_status(None);
        self.canvas.relayout(&HashMap::new(), &HashSet::new());
        self.place_overlays();
        // the page moved to another belief: an open list names the new graph's nodes
        if self.list_panel.is_visible() {
            self.render_list();
        }
    }

    /// The "Why" page's step `k` (from 0) lit on the graph, its word in the accent at 22 % (while its card's outline
    /// lasts), or none.
    pub fn light_step(&self, k: Option<usize>) {
        self.canvas.imp().scene.borrow_mut().lit = k;
        self.canvas.queue_draw();
    }

    /// The narrow "Why" page's current step (from 0); `None` shows the whole path alike.
    pub fn set_step(&self, k: Option<usize>) {
        self.canvas.imp().scene.borrow_mut().step = k;
        self.canvas.queue_draw();
    }

    fn sync_focus_bar(&self) {
        let sc = self.canvas.imp().scene.borrow();
        let name = sc
            .graph
            .focus
            .iter()
            .map(|&f| sc.graph.nodes[f].name.clone())
            .collect::<Vec<_>>()
            .join(" → ");
        self.focus_name.set_text(&name);
        self.focus_name.set_tooltip_text(Some(&name));
        // the design's words: the nodes drawn in full are the direct neighbours (the farther hops of the walk are
        // the faded context, said in the tooltip); after an expansion, they reach as far as the nodes drawn in full
        let reach = (0..sc.graph.nodes.len())
            .filter(|&i| sc.graph.is_near(i))
            .map(|i| sc.graph.nodes[i].hop)
            .max()
            .unwrap_or(1)
            .max(1);
        if reach == 1 {
            self.focus_hops.set_text(tr("· neighbourhood of 1 hop"));
            self.focus_hops.set_tooltip_text(Some(&trf(
                "In full, the direct neighbours; faded, the context up to {n} hops.",
                &[("n", sc.graph.hops.to_string())],
            )));
        } else {
            self.focus_hops.set_text(&trf(
                "· neighbourhood of {n} hops",
                &[("n", reach.to_string())],
            ));
            self.focus_hops.set_tooltip_text(Some(&trf(
                "In full, the neighbours up to {n} hops, through the nodes you expanded; faded, the rest of the walk.",
                &[("n", reach.to_string())],
            )));
        }
        let total = sc.graph.graph_total.max(sc.graph.nodes.len() as u64);
        self.focus_count.set_text(&trf(
            "{shown} of {total} nodes",
            &[
                ("shown", sc.graph.near_count().to_string()),
                ("total", gm::thousands(total)),
            ],
        ));
        self.focus_count
            .set_tooltip_text(Some(&walk_words(&sc.graph)));
    }

    /// Puts the keyboard on the list's row for node `id` (the first row when it is not there).
    fn focus_row(&self, id: Option<&str>) {
        let mut row = self.list.first_child();
        let mut first: Option<gtk::Widget> = None;
        while let Some(r) = row {
            if first.is_none() {
                first = Some(r.clone());
            }
            if id.is_some_and(|id| r.widget_name() == id) {
                r.grab_focus();
                return;
            }
            row = r.next_sibling();
        }
        match first {
            Some(r) => {
                r.grab_focus();
            }
            None => {
                self.list.grab_focus();
            }
        }
    }

    /// The list of the selected node's neighbours (the focus's when nothing is selected).
    fn render_list(&self) {
        while let Some(r) = self.list.first_child() {
            self.list.remove(&r);
        }
        let sc = self.canvas.imp().scene.borrow();
        let Some(i) = sc.selected.or_else(|| sc.graph.focus.first().copied()) else {
            self.list_title.set_text("");
            self.list_count.set_text("");
            self.list_note.set_visible(false);
            self.list_expand.set_visible(false);
            return;
        };
        let node = &sc.graph.nodes[i];
        let title = trf("Neighbours of {name}", &[("name", node.name.clone())]);
        self.list_title.set_text(&title);
        self.list_title.set_tooltip_text(Some(&title));
        let mut note: Vec<String> = Vec::new();
        let shown = sc.graph.edges_of(i).len();
        if node.degree as usize > shown {
            // the walk saw more links than the graph holds: the button below brings them
            note.push(trf(
                "{shown} of its {n} links are in the graph.",
                &[("shown", shown.to_string()), ("n", node.degree.to_string())],
            ));
        }
        if sc.graph.edges_unread {
            // the service's read ceiling stopped the walk: the list may miss links too, and says so
            note.push(
                tr("Some links among these nodes were not read (the service's reading ceiling).")
                    .to_owned(),
            );
        }
        self.list_note.set_text(&note.join("\n"));
        self.list_note.set_visible(!note.is_empty());
        let can_expand = sc.graph.ask(i).is_some();
        self.list_expand.set_visible(can_expand);
        // one row a neighbour, its links to the node together (A → B and B → A, or two words between them)
        let mut order: Vec<usize> = Vec::new();
        let mut links: HashMap<usize, Vec<usize>> = HashMap::new();
        for (e, o) in sc.graph.neighbours(i) {
            let l = links.entry(o).or_default();
            if l.is_empty() {
                order.push(o);
            }
            l.push(e);
        }
        self.list_count.set_text(&order.len().to_string());
        for o in order {
            let other = &sc.graph.nodes[o];
            let mut said: Vec<String> = Vec::new();
            let mut spoken: Vec<String> = Vec::new();
            let mut states: Vec<String> = Vec::new();
            for &e in &links[&o] {
                let edge = &sc.graph.edges[e];
                let arrow = if edge.from == i { "→" } else { "←" };
                let w = format!("{arrow} {}", edge.words());
                if !said.contains(&w) {
                    said.push(w);
                }
                // the screen reader hears the words, not the arrows
                if !spoken.contains(&edge.words()) {
                    spoken.push(edge.words());
                }
                let st = edge.state.label().to_lowercase();
                if !states.contains(&st) {
                    states.push(st);
                }
            }
            let (said, spoken, state) = (said.join(", "), spoken.join(", "), states.join(", "));
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&other.id);
            // the design's row: the type's circle (20 px, its icon), the name over the link's words, the type, the
            // state and the links, in as many lines as they take
            let b = hbox(8);
            b.append(&type_badge(other.group));
            let col = vbox(2);
            col.set_valign(gtk::Align::Center);
            col.append(&widgets::ellipsized(&other.name, &["graph-list-name"]));
            let mut line = format!("{said} · {} · {state}", other.group.label());
            if other.degree > 0 {
                line.push_str(" · ");
                if other.degree == 1 {
                    line.push_str(tr("1 link"));
                } else {
                    line.push_str(&trf("{n} links", &[("n", other.degree.to_string())]));
                }
            }
            let sub = widgets::wrapping(&line, &["graph-list-sub"]);
            sub.set_max_width_chars(1);
            col.append(&sub);
            b.append(&col);
            row.set_child(Some(&b));
            row.update_property(&[gtk::accessible::Property::Label(&format!(
                "{} {}, {}, {}",
                spoken,
                other.name,
                other.group.label(),
                state
            ))]);
            self.list.append(&row);
        }
    }
}

/// How far apart `perto:` leaves the two ends of the first step's edge (local units): less than a step's word is
/// wide, so the word no longer fits between them.
#[cfg(any(test, feature = "test-hooks"))]
const NEAR_GAP: f64 = 40.0;

#[cfg(any(test, feature = "test-hooks"))]
impl Scene {
    /// Node `i`, an end of the first step's edge, moved level with the other end, [`NEAR_GAP`] from it on the side
    /// it was on (the other side when that one has a node in the way or is out of the canvas, `w` × `h`), and
    /// pinned there, as a drag leaves it. False when `i` is no such end.
    fn bring_near(&mut self, i: usize, (w, h): (f64, f64)) -> bool {
        let first = self
            .path
            .edges
            .iter()
            .filter_map(|(e, st)| st.iter().min().map(|k| (*k, *e)))
            .min();
        let Some(j) = first.and_then(|(_, e)| {
            let edge = self.graph.edges.get(e)?;
            if edge.from == i {
                Some(edge.to)
            } else if edge.to == i {
                Some(edge.from)
            } else {
                None
            }
        }) else {
            return false;
        };
        let (a, b) = (self.node_rect(i), self.node_rect(j));
        let pj = self.pos[j];
        let side = if self.pos[i].0 < pj.0 { -1.0 } else { 1.0 };
        let dx = (a.w + b.w) / 2.0 + NEAR_GAP;
        let clear = |at: P| {
            let r = Rect::around(at, (a.w, a.h));
            let s = self.camera.rect_to_screen(&r);
            s.x >= 0.0
                && s.y >= 0.0
                && s.x + s.w <= w
                && s.y + s.h <= h
                && (0..self.pos.len()).all(|k| k == i || !self.node_rect(k).intersects(&r))
        };
        let near = (pj.0 + side * dx, pj.1);
        let at = if clear(near) {
            near
        } else {
            (pj.0 - side * dx, pj.1)
        };
        self.pos[i] = at;
        if i < self.pinned.len() {
            self.pinned[i] = true;
        }
        self.moved = true;
        true
    }
}

/// Only in a test build (`--features test-hooks`, never the released binary: a pick here acts for the person; the
/// display tests reach the graph's states with it): `KALANGO_MIND_TEST_GRAFO` holds commands split by `;`, run in
/// order on the graph on screen once its layout ended. `no:<name>` picks that node, as a click does; `perto:<name>`
/// drags that node, an end of the first step's edge, level with the other end and [`NEAR_GAP`] from it, as a
/// person can: the step's word no longer fits on the short edge, moves beside it and is tied to it by its trace; `passo:<k>` clicks the word of step `k` (from 1) 500 ms before the capture (`KALANGO_MIND_CAPTURA_MS`), so
/// the capture shows its card lit.
#[cfg(any(test, feature = "test-hooks"))]
pub fn test_hook(window: &gtk::ApplicationWindow) {
    let Ok(all) = std::env::var("KALANGO_MIND_TEST_GRAFO") else {
        return;
    };
    let mut todo: std::collections::VecDeque<String> = all
        .split(';')
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    if todo.is_empty() {
        return;
    }
    let capture = std::env::var("KALANGO_MIND_CAPTURA_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1500);
    let started = Instant::now();
    let win: gtk::Widget = window.clone().upcast();
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        let Some(c) = laid_out_canvas(&win) else {
            return glib::ControlFlow::Continue;
        };
        while let Some(what) = todo.front() {
            if what.starts_with("passo:")
                && started.elapsed().as_millis() < u128::from(capture.saturating_sub(500))
            {
                return glib::ControlFlow::Continue;
            }
            let what = todo.pop_front().unwrap_or_default();
            let node = |name: &str| {
                let i = c
                    .imp()
                    .scene
                    .borrow()
                    .graph
                    .nodes
                    .iter()
                    .position(|n| n.name == name);
                if i.is_none() {
                    eprintln!("kalango-mind-app: KALANGO_MIND_TEST_GRAFO: nenhum nó {name}");
                }
                i
            };
            if let Some(name) = what.strip_prefix("no:") {
                if let Some(i) = node(name) {
                    c.select(Some(i), true);
                }
            } else if let Some(name) = what.strip_prefix("perto:") {
                if let Some(i) = node(name) {
                    let size = c.size();
                    if !c.imp().scene.borrow_mut().bring_near(i, size) {
                        eprintln!(
                            "kalango-mind-app: KALANGO_MIND_TEST_GRAFO: {name} não é ponta da aresta do primeiro passo"
                        );
                    }
                    c.queue_draw();
                }
            } else if let Some(k) = what
                .strip_prefix("passo:")
                .and_then(|k| k.parse::<usize>().ok())
            {
                c.emit(GraphEvent::Step(k.saturating_sub(1)));
            }
        }
        glib::ControlFlow::Break
    });
}

/// The canvas on screen whose layout ended (the test hook's).
#[cfg(any(test, feature = "test-hooks"))]
fn laid_out_canvas(w: &gtk::Widget) -> Option<Canvas> {
    if let Some(c) = w.downcast_ref::<Canvas>() {
        let ready = {
            let sc = c.imp().scene.borrow();
            !sc.pos.is_empty() && !sc.layout_running
        };
        if ready && c.is_mapped() {
            return Some(c.clone());
        }
    }
    let mut child = w.first_child();
    while let Some(x) = child {
        if let Some(c) = laid_out_canvas(&x) {
            return Some(c);
        }
        child = x.next_sibling();
    }
    None
}

/// A button of the list and of the "Why" pick (28 px, the control's fill, Medium 12).
fn action_button(text: &str, name: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("graph-action");
    b.set_widget_name(name);
    b.set_valign(gtk::Align::Center);
    b
}

/// The CSS class of a type's circle (`.graph-type.<class>`: the colour the canvas gives the type).
fn group_class(g: Group) -> &'static str {
    match g {
        Group::Person => "person",
        Group::Project => "project",
        Group::Note => "note",
        Group::Concept => "concept",
        Group::Place => "place",
        Group::Episode => "episode",
    }
}

/// A type's circle with its icon, as the canvas draws it in a node (the list's rows, the "Why" pick): the icon scaled
/// into the type's size ([`Group::icon_size`]), centred, stroked 1,5 px round in the CSS colour.
fn type_badge(g: Group) -> gtk::Box {
    let b = hbox(0);
    b.add_css_class("graph-type");
    b.add_css_class(group_class(g));
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    let d = gtk::DrawingArea::new();
    d.set_content_width(20);
    d.set_content_height(20);
    d.set_can_target(false);
    d.set_draw_func(move |w, cr, width, height| {
        let Some(ic) = ICONS.iter().find(|i| i.name == g.icon()) else {
            return;
        };
        let (iw, ih) = g.icon_size();
        let k = (iw / ic.width).min(ih / ic.height);
        let x = (f64::from(width) - ic.width * k) / 2.0;
        let y = (f64::from(height) - ic.height * k) / 2.0;
        let mut last: Option<(f64, f64)> = None;
        for sg in ic.segments {
            if last != Some((sg[0], sg[1])) {
                cr.move_to(x + sg[0] * k, y + sg[1] * k);
            }
            cr.curve_to(
                x + sg[2] * k,
                y + sg[3] * k,
                x + sg[4] * k,
                y + sg[5] * k,
                x + sg[6] * k,
                y + sg[7] * k,
            );
            last = Some((sg[6], sg[7]));
        }
        let c = w.color();
        cr.set_source_rgba(
            f64::from(c.red()),
            f64::from(c.green()),
            f64::from(c.blue()),
            f64::from(c.alpha()),
        );
        cr.set_line_width(ICON_LINE);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let _ = cr.stroke();
    });
    b.append(&d);
    b
}

/// "Pessoa · confirmado · 3 ligações": a node's type, its state and its links.
fn node_line(n: &gm::Node) -> String {
    let mut line = n.group.label().to_owned();
    if let Some(st) = &n.state {
        line.push_str(" · ");
        line.push_str(&st.label().to_lowercase());
    }
    if n.degree > 0 {
        line.push_str(" · ");
        if n.degree == 1 {
            line.push_str(tr("1 link"));
        } else {
            line.push_str(&trf("{n} links", &[("n", n.degree.to_string())]));
        }
    }
    line
}

fn tool_button(ic: &'static str, tip: &str, name: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&icon(ic, 14, &[])));
    b.set_tooltip_text(Some(tip));
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b.set_widget_name(name);
    b
}

/// The design's legend: "Tipo" (the six types) and "Estado" (the rings and the taint mark).
fn legend_panel() -> gtk::Box {
    let p = Palette::load();
    let panel = vbox(6);
    panel.add_css_class("graph-float");
    panel.add_css_class("graph-legend");
    panel.set_widget_name("legenda");
    panel.set_size_request(300, -1);
    // the design's heights: 13 px a title or a line of text, 14 an item (its mark)
    let text = |t: &str, class: &str| {
        let l = label(t, &[class]);
        widgets::line_height(&l, 13);
        l
    };
    panel.append(&text(tr("Type"), "graph-legend-title"));
    // the design's lines: four types and then two; three states and then the taint mark
    let mut types: Vec<gtk::Widget> = Vec::new();
    for g in Group::ALL {
        let row = hbox(6);
        let color = *p.group(g);
        let fg = p.accent_fg;
        let dot = gtk::DrawingArea::new();
        dot.set_content_width(14);
        dot.set_content_height(14);
        dot.set_draw_func(move |_, cr, _, _| {
            rgba(cr, &color);
            cr.arc(7.0, 7.0, 7.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            let (iw, ih) = g.icon_size();
            let k = 14.0 / 20.0;
            cairo_icon(
                cr,
                g.icon(),
                7.0 - iw * k / 2.0,
                7.0 - ih * k / 2.0,
                iw * k,
                ih * k,
                &fg,
            );
        });
        row.append(&dot);
        row.append(&text(g.label(), "graph-legend-item"));
        types.push(row.upcast());
    }
    panel.append(&legend_lines(types, 4));
    panel.append(&text(tr("State"), "graph-legend-title"));
    let mut states: Vec<gtk::Widget> = Vec::new();
    for (ring, name) in [
        (Ring::Fact, tr("Fact")),
        (Ring::Hypothesis, tr("Hypothesis")),
        (Ring::Confirmed, tr("Confirmed")),
    ] {
        let row = hbox(6);
        let color = ring.color(&p);
        let surface = p.surface;
        let shape = gtk::DrawingArea::new();
        shape.set_content_width(26);
        shape.set_content_height(14);
        shape.set_draw_func(move |_, cr, _, _| {
            let sw = ring.width();
            rounded(
                cr,
                sw / 2.0,
                sw / 2.0,
                26.0 - sw,
                14.0 - sw,
                (14.0 - sw) / 2.0,
            );
            rgba(cr, &surface);
            let _ = cr.fill_preserve();
            rgba(cr, &color);
            cr.set_line_width(sw);
            let dash: Vec<f64> = ring.dash().iter().map(|&d| f64::from(d)).collect();
            cr.set_dash(&dash, 0.0);
            let _ = cr.stroke();
        });
        row.append(&shape);
        row.append(&text(name, "graph-legend-item"));
        states.push(row.upcast());
    }
    let row = hbox(6);
    let chip = hbox(3);
    chip.add_css_class("chip");
    chip.add_css_class("taint-mark");
    chip.add_css_class("graph-legend-chip");
    chip.set_valign(gtk::Align::Center);
    chip.append(&icon("alert", 8, &[]));
    let web = label(tr("web"), &[]);
    widgets::line_height(&web, 12);
    chip.append(&web);
    row.append(&chip);
    row.append(&text(tr("With taint (from outside)"), "graph-legend-item"));
    states.push(row.upcast());
    panel.append(&legend_lines(states, 3));
    panel
}

/// The legend's items in two lines: the first `split`, then the rest.
fn legend_lines(items: Vec<gtk::Widget>, split: usize) -> gtk::Box {
    let lines = vbox(6);
    for chunk in [
        &items[..split.min(items.len())],
        &items[split.min(items.len())..],
    ] {
        let line = hbox(10);
        for w in chunk {
            line.append(w);
        }
        lines.append(&line);
    }
    lines
}

fn rgba(cr: &gtk::cairo::Context, c: &gdk::RGBA) {
    cr.set_source_rgba(
        f64::from(c.red()),
        f64::from(c.green()),
        f64::from(c.blue()),
        f64::from(c.alpha()),
    );
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn cairo_icon(cr: &gtk::cairo::Context, name: &str, x: f64, y: f64, w: f64, h: f64, c: &gdk::RGBA) {
    let Some(ic) = ICONS.iter().find(|i| i.name == name) else {
        return;
    };
    let k = (w / ic.width).min(if ic.height > 0.0 {
        h / ic.height
    } else {
        f64::MAX
    });
    let mut last: Option<(f64, f64)> = None;
    for s in ic.segments {
        if last != Some((s[0], s[1])) {
            cr.move_to(x + s[0] * k, y + s[1] * k);
        }
        cr.curve_to(
            x + s[2] * k,
            y + s[3] * k,
            x + s[4] * k,
            y + s[5] * k,
            x + s[6] * k,
            y + s[7] * k,
        );
        last = Some((s[6], s[7]));
    }
    rgba(cr, c);
    cr.set_line_width(1.5);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let _ = cr.stroke();
}

/// The walk in words: how many nodes are around the focus (at least, when the service's ceilings cut the count), how
/// many the whole graph has, and the links the pages left out.
fn walk_words(g: &Graph) -> String {
    let total = gm::thousands(g.graph_total.max(g.nodes.len() as u64));
    let around = gm::thousands(g.around_total.max(g.nodes.len() as u64));
    let mut text = if g.around_approx {
        trf(
            "At least {n} nodes around it; {total} in the whole graph.",
            &[("n", around), ("total", total)],
        )
    } else {
        trf(
            "{n} nodes around it; {total} in the whole graph.",
            &[("n", around), ("total", total)],
        )
    };
    if g.edges_cut > 0 {
        text.push(' ');
        text.push_str(&trf(
            "{n} links did not come (the page's ceiling).",
            &[("n", g.edges_cut.to_string())],
        ));
    }
    if g.edges_unread {
        text.push(' ');
        text.push_str(tr(
            "Some links among these nodes were not read (the service's reading ceiling).",
        ));
    }
    text
}

/// The layout's spread for a canvas of `w` × `h` (1 before the canvas has a size).
fn spread(w: f64, h: f64) -> f64 {
    gm::spread_for(w, h)
}

/// A graph answer: the page's own walk (`around` None: a new focus) or more around node `around`, with what the
/// service said. The error stays with what was asked: a new focus that fails replaces the graph, an expansion that
/// fails leaves it as it was.
pub struct Answer {
    pub around: Option<String>,
    pub hood: Result<Hood, crate::api::ApiError>,
}

/// The service found nothing at the target (it says so in the catalogue's words, or in English when untranslated).
pub fn nothing_found(e: &crate::api::ApiError) -> bool {
    matches!(e, crate::api::ApiError::Service(m)
        if m.contains("Nothing found") || m.contains(tr("Nothing found")))
}

/// `KALANGO_MIND_GRAFO_EXERCICIO`'s camera `t` seconds into an exercise of `seconds`, from the opening camera
/// `base`, about the canvas's centre `c`, in four quarters: dragged about the opening view; zooming in to 150% and out
/// again (twice); dragged close up at zoom 1, where the edges' words are drawn; dragged at the farthest zoom every
/// node is still drawn in full at ([`NAMES_FROM`]), the view with the most of them.
fn exercise_camera(base: Camera, t: f64, seconds: f64, c: P) -> (&'static str, Camera) {
    let quarter = seconds / 4.0;
    let mut cam = base;
    let drag = |cam: &mut Camera| cam.pan(160.0 * (t * 2.0).sin(), 100.0 * (t * 2.6).sin());
    if t < quarter || base.zoom <= 0.0 {
        drag(&mut cam);
        ("arrasto", cam)
    } else if t < 2.0 * quarter {
        let u = (t - quarter) / quarter;
        let f = (1.0 - (4.0 * std::f64::consts::PI * u).cos()) / 2.0;
        cam.zoom_at((1.5 / base.zoom).powf(f), c);
        ("zoom", cam)
    } else if t < 3.0 * quarter {
        cam.zoom_at(1.0 / base.zoom, c);
        drag(&mut cam);
        ("arrasto_perto", cam)
    } else {
        // the densest view with every node drawn in full: just over the zoom the faded context keeps its names at
        cam.zoom_at((NAMES_FROM + 0.05) / base.zoom, c);
        drag(&mut cam);
        ("denso", cam)
    }
}

/// `KALANGO_MIND_GRAFO_MEDIR` is on: only then are the frame times kept (they would grow for as long as the app runs),
/// and only then do the other measurement aids work (`KALANGO_MIND_GRAFO_NOS` and `KALANGO_MIND_GRAFO_ESTADOS` in
/// `browse` too).
pub(crate) fn measuring() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("KALANGO_MIND_GRAFO_MEDIR").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashed_edges_are_solid_below_the_dense_views_zoom_and_dashed_above_it() {
        let hypothesis: &'static [f32] = &[5.0, 4.0];
        let record: &'static [f32] = &[2.0, 3.0];
        for dash in [hypothesis, record] {
            // the normal zoom and the threshold itself: dashed, as the design draws them
            for zoom in [1.0, 0.75, DASHES_FROM] {
                assert_eq!(edge_dash(dash, zoom), dash, "zoom {zoom}");
                assert!(
                    matches!(
                        pen(edge_dash(dash, zoom), 1.25, true, zoom),
                        Pen::Dashed { .. }
                    ),
                    "zoom {zoom}"
                );
            }
            // the dense view (0,5) and farther: one solid stroke, at the line's full ink (its colour, alpha and
            // width are the edge's own)
            for zoom in [0.59, 0.5, 0.2] {
                assert!(edge_dash(dash, zoom).is_empty(), "zoom {zoom}");
                assert_eq!(
                    pen(edge_dash(dash, zoom), 1.25, true, zoom),
                    Pen::Solid(1.0)
                );
            }
        }
        // a fact's edge is solid at every zoom
        assert!(edge_dash(&[], 1.0).is_empty());
    }

    #[test]
    fn a_short_explorer_canvas_takes_the_narrow_controls() {
        // the wide window's graph (904×799), a 616×543 one under a sheet, a narrow canvas, a narrow window
        assert!(!compact_for(Mode::Explorer, false, 904, 799));
        assert!(compact_for(Mode::Explorer, false, 616, 543));
        assert!(compact_for(Mode::Explorer, false, 540, 800));
        assert!(compact_for(Mode::Why, true, 1200, 800));
        // the wide "Why" keeps its zoom on a short canvas (its narrow form has no controls at all)
        assert!(!compact_for(Mode::Why, false, 616, 543));
        // not yet allocated: as wide
        assert!(!compact_for(Mode::Explorer, false, 0, 0));
    }

    #[test]
    fn percentiles_of_frame_times() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&v, 0.5), 51.0);
        assert_eq!(percentile(&v, 0.95), 95.0);
        assert_eq!(percentile(&[], 0.5), 0.0);
        assert_eq!(percentile(&[3.0], 0.95), 3.0);
    }

    fn run(piece: usize, from: f64, to: f64, open: (bool, bool)) -> DashRun {
        DashRun {
            piece,
            from,
            to,
            open,
        }
    }

    #[test]
    fn dashes_keep_the_pattern_across_a_bend() {
        // 10 along x, then 10 down; 3 on, 1 off: the third dash runs over the corner, in two runs
        let d = dash_runs(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], 3.0, 1.0);
        assert_eq!(
            d,
            [
                run(0, 0.0, 3.0, (false, false)),
                run(0, 4.0, 7.0, (false, false)),
                run(0, 8.0, 10.0, (false, true)),
                run(1, 0.0, 1.0, (true, false)),
                run(1, 2.0, 5.0, (false, false)),
                run(1, 6.0, 9.0, (false, false)),
            ]
        );
        // a piece with no length has no run, and the dash still goes on across it
        let d = dash_runs(&[(0.0, 0.0), (2.0, 0.0), (2.0, 0.0), (5.0, 0.0)], 3.0, 1.0);
        assert_eq!(
            d,
            [
                run(0, 0.0, 2.0, (false, true)),
                run(2, 0.0, 1.0, (true, false)),
                run(2, 2.0, 3.0, (false, false)),
            ]
        );
        // a point (no length) has no dashes
        assert!(dash_runs(&[(1.0, 1.0), (1.0, 1.0)], 3.0, 1.0).is_empty());
    }

    #[test]
    fn dashes_end_and_cover_their_share_on_any_curve() {
        // the patterns the graph draws (edges with their round ends grown, rings), on curves with no round numbers
        let patterns = [
            (7.0, 2.0),
            (4.0, 1.0),
            (6.25, 2.75),
            (3.25, 1.75),
            (4.0, 3.0),
            (2.5, 1.5),
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1_000_000) as f64 / 997.0 - 400.0
        };
        for _ in 0..400 {
            let c = ((next(), next()), (next(), next()), (next(), next()));
            let points: Vec<P> = (0..=17)
                .map(|k| gm::curve_at(&c, k as f64 / 17.0))
                .collect();
            let total: f64 = points
                .windows(2)
                .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
                .sum();
            for (on, off) in patterns {
                let d = dash_runs(&points, on, off);
                let drawn: f64 = d.iter().map(|r| r.to - r.from).sum();
                // every whole period has `on` of dash; the last one what is left of it
                let period = on + off;
                let whole = (total / period).floor();
                let want = whole * on + (total - whole * period).min(on);
                assert!(
                    (drawn - want).abs() < 1e-6,
                    "{drawn} vs {want} ({on}, {off}, {total})"
                );
                assert!(d.len() <= (total / period).ceil() as usize * points.len());
            }
        }
        // the stuck case a walk by phase met: an end that lands within an ulp of a period
        let d = dash_runs(&[(0.0, 0.0), (16.28, 0.0)], 7.0, 2.0);
        assert_eq!(d.len(), 2);
        assert!(dash_runs(&[(0.0, 0.0), (f64::NAN, 1.0)], 7.0, 2.0).is_empty());
        assert!(dash_runs(&[(0.0, 0.0), (1.0, 1.0)], 0.0, 2.0).is_empty());
    }

    /// How many of `strips` put ink at `q`: inside a strip's box and within its band's reach of its line.
    fn inked(strips: &[Strip], q: P) -> usize {
        strips
            .iter()
            .filter(|st| {
                let b = st.bounds;
                let mid = ((st.from.0 + st.to.0) / 2.0, (st.from.1 + st.to.1) / 2.0);
                let (nx, ny) = (st.to.0 - mid.0, st.to.1 - mid.1);
                let reach = nx.hypot(ny);
                let across = ((q.0 - mid.0) * nx + (q.1 - mid.1) * ny) / reach;
                across.abs() < reach && q.0 > b.x && q.0 < b.x + b.w && q.1 > b.y && q.1 < b.y + b.h
            })
            .count()
    }

    #[test]
    fn a_dash_keeps_its_gap_at_any_slant() {
        // a record's edge drawn in full (2 on, 3 off, 1,75 wide, round ends) at zoom 1: cut across an axis, its
        // dashes leave the same gap along the line, across the whole band, at 0°, 20°, 45° and 70°: the 3 off less
        // the two round ends' ink (π·1,75/4), where boxes grown along the line closed it at 45°
        let Pen::Dashed { off, cap, .. } = pen(&[2.0, 3.0], 1.75, true, 1.0) else {
            panic!("a record's dashes at zoom 1 are dashes");
        };
        let reach = band(1.75).1;
        let want = off - 2.0 * cap;
        assert!((want - 1.6256).abs() < 1e-3, "{want}");
        for deg in [0.0f64, 20.0, 45.0, 70.0] {
            let (c, s) = (deg.to_radians().cos(), deg.to_radians().sin());
            let points = [(3.0, 4.0), (3.0 + 100.0 * c, 4.0 + 100.0 * s)];
            let (share, strips) = polyline_strips(&points, 1.75, (&[2.0, 3.0], true), 1.0);
            assert_eq!(share, 1.0);
            for side in [-0.99, 0.0, 0.99] {
                // walk along the line, `side` of the reach off its middle: the stretches with no ink between dashes
                let (mut gaps, mut clear, mut seen_ink) = (Vec::new(), 0.0, false);
                let step = 0.001;
                for k in 0..(100.0 / step) as usize {
                    let t = k as f64 * step;
                    let q = (
                        points[0].0 + t * c - side * reach * s,
                        points[0].1 + t * s + side * reach * c,
                    );
                    let n = inked(&strips, q);
                    assert!(n <= 1, "{deg}°: two dashes at {q:?}");
                    if n == 1 {
                        if seen_ink && clear > 0.0 {
                            gaps.push(clear);
                        }
                        (seen_ink, clear) = (true, 0.0);
                    } else {
                        clear += step;
                    }
                }
                assert!(gaps.len() >= 18, "{deg}°: {} gaps", gaps.len());
                for g in &gaps {
                    assert!(
                        (g - want).abs() < 0.01,
                        "{deg}°, {side}: a gap of {g}, not {want}"
                    );
                }
            }
        }
    }

    /// Over a fine grid about the joint of a polyline turning from `a1` to `a2` degrees (10 units each way), `reach`
    /// from the middle: the share of the points within the reach of either piece that no strip inks, and of all the
    /// points those two strips ink.
    fn bend_ink(a1: f64, a2: f64, dash: &[f32]) -> (f64, usize) {
        let (r1, r2) = (a1.to_radians(), a2.to_radians());
        // 1,75 wide at zoom 1: the band reaches 1,375 from the middle
        let points = [
            (-10.0 * r1.cos(), -10.0 * r1.sin()),
            (0.0, 0.0),
            (10.0 * r2.cos(), 10.0 * r2.sin()),
        ];
        let (_, strips) = polyline_strips(&points, 1.75, (dash, false), 1.0);
        let reach = band(1.75).1;
        let near = |q: P, a: P, b: P| {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let t = (((q.0 - a.0) * dx + (q.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (q.0 - a.0 - t * dx).hypot(q.1 - a.1 - t * dy) < reach
        };
        let (mut inside, mut missed, mut twice) = (0, 0, 0);
        // an offset no cut or edge falls on
        let k = 300;
        for i in -k..=k {
            for j in -k..=k {
                let q = (i as f64 * 0.01 + 0.000_37, j as f64 * 0.01 + 0.000_29);
                let n = inked(&strips, q);
                if near(q, points[0], points[1]) || near(q, points[1], points[2]) {
                    inside += 1;
                    missed += usize::from(n == 0);
                }
                twice += usize::from(n > 1);
            }
        }
        (missed as f64 / inside as f64, twice)
    }

    #[test]
    fn a_line_round_a_bend_is_inked_once_with_no_hole() {
        // both pieces are cut at the one cut they share at the joint: nothing twice, and little missed (against a round
        // join: the outer corner's wedge, more the farther the cut is from square to the turn's middle, most at 45°
        // off it), for turns either way, across 45° (where a piece's own cut changes axis) and off the axes
        for (a1, a2, most) in [
            (0.0, 3.0, 0.001),
            (44.0, 47.0, 0.003),
            (-40.0, -50.0, 0.01),
            (80.0, 100.0, 0.001),
            (135.0, 140.0, 0.005),
            (10.0, -10.0, 0.002),
            (0.0, 20.0, 0.002),
            (0.0, 40.0, 0.01),
            (30.0, 60.0, 0.035),
            (60.0, 30.0, 0.035),
        ] {
            let (missed, twice) = bend_ink(a1, a2, &[]);
            assert_eq!(twice, 0, "{a1}° to {a2}°: inked twice");
            assert!(missed <= most, "{a1}° to {a2}°: {missed} missed");
            // a dash over the joint, on from 10 units before it to 6 after (past the 3 units looked at, even where its
            // end is cut 45° off square): its pieces share the line's cut, so it is inked as the line is
            let (missed_dash, twice) = bend_ink(a1, a2, &[16.0, 3.0]);
            assert_eq!(twice, 0, "{a1}° to {a2}°, dashed: inked twice");
            assert!(
                (missed_dash - missed).abs() < 1e-12,
                "{a1}° to {a2}°: the dash missed {missed_dash}, the line {missed}"
            );
        }
        // too sharp a turn to share a cut: each piece goes on past the joint and they overlap, with no hole
        let (missed, twice) = bend_ink(0.0, 120.0, &[]);
        assert!(missed < 1e-3 && twice > 0, "{missed}, {twice}");
        // the shared cut: square to the axis of the mean direction; none when a piece would run within 20° of it
        let c = (1.0, 2.0);
        let deg = |a: f64| (a.to_radians().cos(), a.to_radians().sin());
        assert_eq!(joint_cut(c, deg(44.0), deg(47.0)), Some(Cut::Y(2.0)));
        assert_eq!(joint_cut(c, deg(10.0), deg(30.0)), Some(Cut::X(1.0)));
        assert_eq!(joint_cut(c, deg(0.0), deg(80.0)), None);
    }

    #[test]
    fn a_line_is_one_strip_its_band_wide_between_cuts_square_to_its_axis() {
        // a solid line 2 wide at zoom 1,5 (3 px: the band reaches 2 px, 4/3 units), square ends
        for deg in [0.0f64, 30.0, 45.0, 60.0, 90.0, 200.0] {
            let u = (deg.to_radians().cos(), deg.to_radians().sin());
            let (a, b) = ((5.0, 7.0), (5.0 + 40.0 * u.0, 7.0 + 40.0 * u.1));
            let (share, strips) = polyline_strips(&[a, b], 2.0, (&[], false), 1.5);
            assert_eq!((share, strips.len()), (1.0, 1), "{deg}°");
            let st = strips[0];
            let reach = 2.0 / 1.5;
            // the gradient runs across the line, from one edge of the band to the other
            let mid = ((st.from.0 + st.to.0) / 2.0, (st.from.1 + st.to.1) / 2.0);
            let g = (st.to.0 - st.from.0, st.to.1 - st.from.1);
            assert!((g.0 * u.0 + g.1 * u.1).abs() < 1e-9, "{deg}°: not across");
            assert!((g.0.hypot(g.1) - 2.0 * reach).abs() < 1e-9, "{deg}°");
            let off = (mid.0 - a.0) * -u.1 + (mid.1 - a.1) * u.0;
            assert!(off.abs() < 1e-9, "{deg}°: off the line");
            // the box: the band between the two cuts, the cuts square to the axis the line runs closer to
            let bx = st.bounds;
            if u.0.abs() >= u.1.abs() {
                assert!(
                    (bx.x - a.0.min(b.0)).abs() < 1e-9 && (bx.w - (a.0 - b.0).abs()).abs() < 1e-9
                );
                assert!((bx.h - ((a.1 - b.1).abs() + 2.0 * reach / u.0.abs())).abs() < 1e-9);
            } else {
                assert!(
                    (bx.y - a.1.min(b.1)).abs() < 1e-9 && (bx.h - (a.1 - b.1).abs()).abs() < 1e-9
                );
                assert!((bx.w - ((a.0 - b.0).abs() + 2.0 * reach / u.1.abs())).abs() < 1e-9);
            }
        }
        // round ends grow it by π·width/8 each; nothing for a point or a broken one
        let (_, st) = polyline_strips(&[(0.0, 0.0), (10.0, 0.0)], 2.0, (&[], true), 1.0);
        let cap = std::f64::consts::PI * 2.0 / 8.0;
        assert!(
            (st[0].bounds.x + cap).abs() < 1e-9 && (st[0].bounds.w - 10.0 - 2.0 * cap).abs() < 1e-9
        );
        assert!(
            polyline_strips(&[(1.0, 1.0), (1.0, 1.0)], 2.0, (&[], false), 1.0)
                .1
                .is_empty()
        );
        assert!(
            polyline_strips(&[(0.0, 0.0), (f64::NAN, 1.0)], 2.0, (&[], false), 1.0)
                .1
                .is_empty()
        );
        assert!(
            polyline_strips(&[(0.0, 0.0), (1.0, 1.0)], 2.0, (&[], false), 0.0)
                .1
                .is_empty()
        );
        // a line under a pixel: a pixel wide and as much fainter; dashes too close: solid and fainter by their share
        assert_eq!(
            polyline_strips(&[(0.0, 0.0), (9.0, 0.0)], 0.5, (&[], false), 1.0).0,
            0.5
        );
        let (share, st) =
            polyline_strips(&[(0.0, 0.0), (9.0, 0.0)], 2.0, (&[4.0, 3.0], false), 0.1);
        assert!(
            (share - 0.2 * 4.0 / 7.0).abs() < 1e-12 && st.len() == 1,
            "{share}"
        );
    }

    #[test]
    fn the_pen_takes_dashes_round_ends_and_close_dashes_as_faint_lines() {
        let cap = std::f64::consts::PI * 1.75 / 8.0;
        assert_eq!(pen(&[], 1.75, true, 1.0), Pen::Solid(1.0));
        assert_eq!(
            pen(&[2.0, 3.0], 1.75, true, 1.0),
            Pen::Dashed {
                on: 2.0,
                off: 3.0,
                cap
            }
        );
        // a wide line's round ends grow into the gap no further than halfway: the dashes meet, and do not overlap
        assert_eq!(
            pen(&[4.0, 4.0], 12.0, true, 1.0),
            Pen::Dashed {
                on: 4.0,
                off: 4.0,
                cap: 2.0
            }
        );
        // a ring's square ends grow nothing
        assert_eq!(
            pen(&[4.0, 3.0], 2.0, false, 1.0),
            Pen::Dashed {
                on: 4.0,
                off: 3.0,
                cap: 0.0
            }
        );
        // dashes 3 px apart are still dashes; closer, a solid line with their share of ink (the ends' too)
        assert!(matches!(
            pen(&[2.0, 3.0], 1.75, true, 0.6),
            Pen::Dashed { .. }
        ));
        let Pen::Solid(share) = pen(&[2.0, 3.0], 1.75, true, 0.59) else {
            panic!("dashes under 3 px apart are drawn solid");
        };
        assert!((share - (2.0 + 2.0 * cap) / 5.0).abs() < 1e-12, "{share}");
        assert_eq!(pen(&[4.0, 3.0], 2.0, false, 0.1), Pen::Solid(4.0 / 7.0));
        // a broken zoom draws faint, a broken pattern solid
        assert!(matches!(
            pen(&[2.0, 3.0], 1.75, true, f64::NAN),
            Pen::Solid(_)
        ));
        assert_eq!(pen(&[0.0, 3.0], 1.75, true, 1.0), Pen::Solid(1.0));
        assert_eq!(pen(&[2.0, f32::NAN], 1.75, true, 1.0), Pen::Solid(1.0));
    }

    #[test]
    fn the_minimap_is_not_drawn_under_a_list_that_covers_the_canvas() {
        // the 1 024 px Explorer's canvas (570 × 793): the minimap at its bottom right, 11 px in
        let mut sc = Scene::new(Mode::Explorer);
        sc.pos = vec![(0.0, 0.0), (40.0, 10.0)];
        let (w, h) = (570.0, 793.0);
        assert_eq!(
            sc.minimap_area(w, h),
            Some(Rect {
                x: w - 161.0,
                y: h - 107.0,
                w: 150.0,
                h: 96.0
            })
        );
        // the list over the whole canvas stops 54 px short of its right side: a minimap drawn under it would
        // show a strip beside it, so it is not drawn at all (nor hit, nor in the geometry)
        sc.covered = true;
        assert_eq!(sc.minimap_area(w, h), None);
        // the "Why" graph and the narrow one have none either
        sc.covered = false;
        sc.narrow = true;
        assert_eq!(sc.minimap_area(w, h), None);
        sc.narrow = false;
        sc.mode = Mode::Why;
        assert_eq!(sc.minimap_area(w, h), None);
    }

    #[test]
    fn a_node_drawn_larger_maps_to_the_device_as_it_is_drawn() {
        // zoom 0,5 under the near scale (0,75): a node drawn in full is drawn 1,5 times about its centre
        let mut sc = Scene::new(Mode::Explorer);
        sc.pos = vec![(100.0, 50.0), (10.0, 20.0)];
        sc.faded = vec![false, true];
        sc.camera = Camera {
            zoom: 0.5,
            ox: 30.0,
            oy: 40.0,
        };
        (sc.device_scale, sc.device_origin) = (2.0, (10.5, 5.0));
        assert_eq!(sc.node_scale(0), 1.5);
        assert_eq!(sc.node_scale(1), 1.0);
        let (sf, g, cam) = (2.0, (10.5, 5.0), sc.camera);
        for (i, p) in [
            (Some(0), (90.0, 47.0)),
            (None, (90.0, 47.0)),
            (Some(1), (3.0, -4.0)),
        ] {
            let dev = sc.to_device(i);
            // the snapshot's own steps: the canvas on the surface, the camera, the node's scale about its centre
            let k = i.map_or(1.0, |i| sc.node_scale(i));
            let (x, y) = i.map_or((0.0, 0.0), |i| sc.pos[i]);
            let local = (x + k * (p.0 - x), y + k * (p.1 - y));
            let want = (
                sf * (g.0 + cam.ox + cam.zoom * local.0),
                sf * (g.1 + cam.oy + cam.zoom * local.1),
            );
            let got = (dev.a * p.0 + dev.b.0, dev.a * p.1 + dev.b.1);
            assert!(
                (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9,
                "{i:?}: {got:?} vs {want:?}"
            );
        }
    }

    #[test]
    fn a_line_puts_down_its_width_of_ink() {
        // across the band: clear at its ends, full from `edge` to `1 - edge`; the ink is the width (in pixels), and a
        // line under a pixel is a pixel wide and as much fainter
        for wide in [0.1, 0.35, 0.5, 1.0, 1.5, 2.0, 3.25, 10.0] {
            let (share, reach, edge) = band(wide);
            let steps = 100_000;
            let ink: f64 = (0..steps)
                .map(|k| {
                    let u = (k as f64 + 0.5) / steps as f64;
                    let ramp = if u < edge {
                        u / edge
                    } else if u > 1.0 - edge {
                        (1.0 - u) / edge
                    } else {
                        1.0
                    };
                    share * ramp * 2.0 * reach / steps as f64
                })
                .sum();
            assert!((ink - wide).abs() < 1e-3, "{wide}: {ink}");
            // a pixel of ramp each side
            assert!((edge * 2.0 * reach - 1.0).abs() < 1e-12);
        }
    }

    /// A picture's alpha, row by row (0 to 1).
    fn alpha_of(t: &gdk::Texture) -> Vec<Vec<f64>> {
        let (w, h) = (t.width() as usize, t.height() as usize);
        let mut px = vec![0u8; 4 * w * h];
        t.download(&mut px, 4 * w);
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| f64::from(px[4 * (y * w + x) + 3]) / 255.0)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_ring_picture_lands_on_whole_pixels_where_its_outline_is() {
        let c = gdk::RGBA::new(0.2, 0.4, 0.8, 1.0);
        // zoom 1,5, the canvas 10,3 and 4,6 px in; a pill 80 × 20 (120 × 30 px)
        let dev = ToDevice {
            a: 1.5,
            b: (10.3, 4.6),
        };
        let outline = Rect {
            x: 20.1,
            y: 7.7,
            w: 80.0,
            h: 20.0,
        };
        let (key, at) = ring_key(Ring::Hypothesis, outline, &c, dev).expect("a ring");
        assert_eq!((key.1, key.2, key.3), (120 * 16, 30 * 16, 1536));
        // the line's outer edge on the device, half of 2,25 px out of the outline
        let edge = (1.5 * 20.1 + 10.3 - 1.125, 1.5 * 7.7 + 4.6 - 1.125);
        assert_eq!((at.0.fract(), at.1.fract()), (0.0, 0.0));
        let starts = (
            at.0 + RING_MARGIN + f64::from(key.5 .0) / 4.0,
            at.1 + RING_MARGIN + f64::from(key.5 .1) / 4.0,
        );
        assert!(
            (starts.0 - edge.0).abs() <= 0.125 + 1e-9,
            "{starts:?} {edge:?}"
        );
        assert!(
            (starts.1 - edge.1).abs() <= 0.125 + 1e-9,
            "{starts:?} {edge:?}"
        );
        let t = ring_picture(key).expect("a picture");
        let alpha = alpha_of(&t);
        // the margin is clear, and the ink is the dashes' share of the line along the outline (4 on, 3 off)
        assert!(alpha[0].iter().all(|a| *a == 0.0));
        assert!(alpha.iter().all(|row| row[0] == 0.0));
        let ink: f64 = alpha.iter().flatten().sum();
        let around = 2.0 * (120.0 - 30.0) + std::f64::consts::PI * 30.0;
        let want = around * 2.25 * 4.0 / 7.0;
        assert!((ink / want - 1.0).abs() < 0.03, "{ink} vs {want}");
        // its own picture goes on the whole pixel, as large as it is
        let r = ring_rect(key, &t, outline, dev, Some(at));
        let x = f64::from(r.x()) * dev.a + dev.b.0;
        assert!((x - at.0).abs() < 1e-3, "{x}");
        assert!((f64::from(r.width()) * dev.a - f64::from(t.width())).abs() < 1e-3);
        // at zoom 3 it stands in twice as large, its outline over the outline
        let dev2 = ToDevice { a: 3.0, ..dev };
        let r2 = ring_rect(key, &t, outline, dev2, None);
        assert!((f64::from(r2.width()) / f64::from(r.width()) - 1.0).abs() < 1e-3);
        let x2 = f64::from(r2.x()) * dev2.a + dev2.b.0;
        let start2 = x2 + 2.0 * (RING_MARGIN + f64::from(key.5 .0) / 4.0 + 1.125);
        assert!((start2 - (3.0 * 20.1 + 10.3)).abs() < 1e-3, "{start2}");
        // nothing for a broken camera, a pill under a pixel or one too large
        assert!(ring_key(
            Ring::Hypothesis,
            outline,
            &c,
            ToDevice { a: f64::NAN, ..dev }
        )
        .is_none());
        assert!(ring_key(Ring::Record, Rect { w: 0.5, ..outline }, &c, dev).is_none());
        assert!(ring_key(
            Ring::Record,
            Rect {
                w: 5000.0,
                ..outline
            },
            &c,
            dev
        )
        .is_none());
    }

    #[test]
    fn a_ring_is_drawn_once_and_stands_in_while_the_view_moves() {
        let c = gdk::RGBA::new(0.9, 0.5, 0.1, 1.0);
        let outline = Rect {
            x: 3.0,
            y: 4.0,
            w: 60.0,
            h: 18.0,
        };
        let dev = ToDevice {
            a: 2.0,
            b: (0.0, 0.0),
        };
        let mut cache = RingCache::default();
        let (t1, _) = cache
            .place(7, Ring::Record, outline, &c, dev)
            .expect("a ring");
        let (t2, _) = cache
            .place(7, Ring::Record, outline, &c, dev)
            .expect("a ring");
        assert!(t1 == t2, "drawn again");
        assert_eq!((cache.now.len(), cache.stood_in), (1, 0));
        // dragged a third of a pixel: while moving, the picture for the start of a pixel (here the one drawn), off the
        // whole pixels: the outline (6,33 px in) less the margin and half the 2 px line
        cache.moving = true;
        let moved = ToDevice {
            b: (0.33, 0.0),
            ..dev
        };
        let (t3, r3) = cache
            .place(7, Ring::Record, outline, &c, moved)
            .expect("a ring");
        assert_eq!(cache.stood_in, 1);
        let key = ring_key(Ring::Record, outline, &c, moved).expect("a key").0;
        assert_eq!(key.5, (1, 0));
        assert!(t3 == t1 && cache.now.len() == 1);
        assert!(
            (f64::from(r3.x()) * 2.0 + 0.33 - 4.33).abs() < 1e-3,
            "{}",
            r3.x()
        );
        // zooming: the node's last ring stands in, scaled, and nothing new is drawn
        cache.loose = true;
        let zoomed = ToDevice { a: 2.5, ..moved };
        let (t4, r4) = cache
            .place(7, Ring::Record, outline, &c, zoomed)
            .expect("a ring");
        assert!(t4 == t3 && cache.stood_in == 2 && cache.now.len() == 1);
        assert!((f64::from(r4.width()) - f64::from(r3.width())).abs() < 0.05);
        // standing still: its own picture
        (cache.loose, cache.moving) = (false, false);
        let (t5, _) = cache
            .place(7, Ring::Record, outline, &c, zoomed)
            .expect("a ring");
        assert!(t5 != t4 && cache.stood_in == 2 && cache.now.len() == 2);
        // another colour does not stand in for it
        cache.loose = true;
        let other = gdk::RGBA::new(0.1, 0.5, 0.9, 1.0);
        let _ = cache
            .place(7, Ring::Record, outline, &other, dev)
            .expect("a ring");
        assert_eq!(cache.stood_in, 2);
    }

    #[test]
    fn a_ring_cache_stays_within_its_memory_and_forgets_nodes_when_the_graph_changes() {
        let c = gdk::RGBA::new(0.9, 0.5, 0.1, 1.0);
        let dev = ToDevice {
            a: 1.0,
            b: (0.0, 0.0),
        };
        // pictures of about 4 MB each: a generation of 8 MiB fills with the third
        let large = |k: usize| Rect {
            x: 0.0,
            y: 0.0,
            w: 1000.0 + k as f64,
            h: 1000.0,
        };
        let mut cache = RingCache::default();
        let mut most = 0;
        for i in 0..7 {
            let (t, _) = cache
                .place(i, Ring::Hypothesis, large(i), &c, dev)
                .expect("a ring");
            most = most.max(texture_bytes(&t));
            let kept: usize = cache
                .now
                .values()
                .chain(cache.before.values())
                .map(texture_bytes)
                .sum();
            assert!(
                cache.bytes <= RING_BYTES && kept <= 2 * RING_BYTES + most,
                "{kept}"
            );
            let last: usize = cache.last.values().map(|(_, t)| texture_bytes(t)).sum();
            assert!(
                last == cache.last_bytes && last <= RING_BYTES + most,
                "{last}"
            );
        }
        assert!(!cache.before.is_empty(), "a generation was handed down");
        // one small ring for many nodes: the nodes' last rings stop at their count
        let small = Rect {
            x: 0.0,
            y: 0.0,
            w: 6.0,
            h: 3.0,
        };
        for i in 0..RING_LAST + 10 {
            let _ = cache
                .place(i, Ring::Record, small, &c, dev)
                .expect("a ring");
            assert!(cache.last.len() <= RING_LAST);
        }
        // full: a node that only gets a new ring keeps the other nodes' last rings, and a new node starts over
        cache.forget_nodes();
        for i in 0..RING_LAST {
            let _ = cache
                .place(i, Ring::Record, small, &c, dev)
                .expect("a ring");
        }
        assert_eq!(cache.last.len(), RING_LAST);
        let _ = cache
            .place(0, Ring::Record, Rect { w: 9.0, ..small }, &c, dev)
            .expect("a ring");
        assert_eq!(cache.last.len(), RING_LAST);
        let _ = cache
            .place(RING_LAST, Ring::Record, small, &c, dev)
            .expect("a ring");
        assert_eq!(cache.last.len(), 1);
        // the graph changed: node 0's index is another node's now, so no last ring stands in for it while zooming
        let _ = cache
            .place(0, Ring::Record, small, &c, dev)
            .expect("a ring");
        cache.forget_nodes();
        assert!(cache.last.is_empty() && cache.last_bytes == 0);
        cache.loose = true;
        let stood = cache.stood_in;
        // a size not drawn yet: node 0's last ring would stand in for it, had it not been forgotten
        let _ = cache
            .place(0, Ring::Record, Rect { w: 11.0, ..small }, &c, dev)
            .expect("a ring");
        assert_eq!((cache.stood_in, cache.last.len()), (stood, 1));
    }

    #[test]
    fn a_rect_grid_meets_what_every_rectangle_would() {
        // the same rectangles every run (a small linear congruential generator)
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |span: f64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 11) as f64 / (1u64 << 53) as f64 * span
        };
        let mut kept: Vec<Rect> = (0..300)
            .map(|_| Rect {
                x: next(4000.0) - 2000.0,
                y: next(4000.0) - 2000.0,
                w: next(200.0),
                h: next(60.0),
            })
            .collect();
        // one too wide for the cells, one on a cell's corner, one not finite
        kept.push(Rect {
            x: -20_000.0,
            y: 500.0,
            w: 40_000.0,
            h: 2.0,
        });
        kept.push(Rect {
            x: 160.0,
            y: 320.0,
            w: 5.0,
            h: 5.0,
        });
        kept.push(Rect {
            x: f64::NAN,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        });
        let grid = RectGrid::new(kept.iter().copied());
        for _ in 0..3000 {
            let q = Rect {
                x: next(4400.0) - 2200.0,
                y: next(4400.0) - 2200.0,
                w: next(300.0),
                h: next(80.0),
            };
            assert_eq!(
                grid.hits(&q),
                kept.iter().any(|b| b.intersects(&q)),
                "{q:?}"
            );
        }
        // a question too large for the cells looks at every rectangle
        let all = Rect {
            x: -1e5,
            y: -1e5,
            w: 2e5,
            h: 2e5,
        };
        assert!(grid.hits(&all));
        let corner = Rect {
            x: 150.0,
            y: 310.0,
            w: 10.5,
            h: 10.5,
        };
        assert!(grid.hits(&corner));
    }

    #[test]
    fn a_word_stays_put_while_the_view_moves() {
        // faded edges along a row, their words 40 × 12 halfway; a node where edge 2's word would go
        let along = |x: f64| ((x, 0.0), (x + 50.0, 0.0), (x + 100.0, 0.0));
        let nodes = RectGrid::new(std::iter::once(Rect {
            x: 290.0,
            y: -10.0,
            w: 20.0,
            h: 20.0,
        }));
        let size = |_| Some((40.0, 12.0));
        let words = |list: &[(usize, (P, P, P))], taken: Vec<Rect>| {
            place_words(list, &nodes, None, taken, size, |_| Word::Faded).0
        };
        let (e0, e1, e2, e3) = (
            (0, along(0.0)),
            (1, along(20.0)),
            (2, along(250.0)),
            (3, along(400.0)),
        );
        // edge 0's word takes the room of edge 1's (their middles 20 apart), the node that of edge 2's
        assert_eq!(
            words(&[e0, e1, e2, e3], vec![]),
            vec![(0, (50.0, 0.0)), (3, (450.0, 0.0))]
        );
        // the view moved and edge 0 left it: edge 1's word shows, and edge 3's stays where it was
        assert_eq!(
            words(&[e1, e2, e3], vec![]),
            vec![(1, (70.0, 0.0)), (3, (450.0, 0.0))]
        );
        // under the focus bar, a word is left out
        let bar = Rect {
            x: 400.0,
            y: -20.0,
            w: 100.0,
            h: 40.0,
        };
        assert_eq!(words(&[e1, e2, e3], vec![bar]), vec![(1, (70.0, 0.0))]);
        // a step's number shows even where it covers the node; a word left out never does
        let (none, steps) = place_words(&[e2], &nodes, None, vec![], size, |_| Word::Step);
        assert!(none.is_empty() && steps.len() == 1 && steps[0].0 == 2);
        let (none, steps) = place_words(&[e3], &nodes, None, vec![], size, |_| Word::Left);
        assert!(none.is_empty() && steps.is_empty());
        // a word drawn in full goes along its edge where it is clear
        let (full, _) = place_words(&[e3], &nodes, None, vec![], size, |_| Word::Full);
        assert_eq!(full.len(), 1);
        assert!(full[0].1 .1.abs() < 1e-9 && (400.0..=500.0).contains(&full[0].1 .0));
    }

    #[test]
    fn a_steps_trace_dot_keeps_clear_of_the_picked_nodes_ring() {
        // a step along a short edge: its word 40 × 12 cannot sit on the line (a band over it is taken) nor right
        // beside it (the picked node, x 45–100, comes up to it), nor one word's depth away at its middle (another
        // word there), so it goes one word's depth away at t 0,38, tied by a trace
        let edge = (2, ((0.0, 0.0), (50.0, 0.0), (100.0, 0.0)));
        let node = Rect {
            x: 45.0,
            y: -10.0,
            w: 55.0,
            h: 20.0,
        };
        let nodes = RectGrid::new(std::iter::once(node));
        let band = Rect {
            x: -100.0,
            y: -6.0,
            w: 300.0,
            h: 1.0,
        };
        let word = Rect {
            x: 60.0,
            y: 18.0,
            w: 15.0,
            h: 12.0,
        };
        let size = |_| Some((40.0, 12.0));
        let dot = |ring: Option<Rect>| {
            let (_, steps) = place_words(&[edge], &nodes, ring, vec![band, word], size, |_| {
                Word::Step
            });
            Rect::around(steps[0].2, (7.0, 7.0))
        };
        // the ring, 4 px out of the node (the design's "anel") and 1 px more
        let ring = node.grown(4.0 + 1.0);
        // measured against the node alone, the dot (t 0,38) clears the node but touches its ring
        let near = dot(None);
        assert!(
            !near.intersects(&node) && near.intersects(&ring),
            "{near:?}"
        );
        // with the ring, the dot slides along the edge, clear of it
        let clear = dot(Some(ring));
        assert!(!clear.intersects(&ring), "{clear:?}");
    }

    #[test]
    fn a_curve_takes_more_pieces_the_more_it_bends_on_screen() {
        let straight = ((0.0, 0.0), (50.0, 0.0), (100.0, 0.0));
        assert_eq!(curve_pieces(&straight, 1.0), 1);
        let bent = ((0.0, 0.0), (50.0, 40.0), (100.0, 0.0));
        // 20 units off the chord: 20 px at zoom 1, 50 at 2,5 (each piece within a third of a pixel)
        assert_eq!(curve_pieces(&bent, 1.0), 8);
        assert_eq!(curve_pieces(&bent, 2.5), 13);
        assert_eq!(curve_pieces(&bent, 0.15), 4);
        assert_eq!(curve_pieces(&((0.0, 0.0), (1e9, 1e9), (1.0, 0.0)), 1.0), 24);
        assert_eq!(
            curve_pieces(&((0.0, 0.0), (f64::NAN, 0.0), (1.0, 0.0)), 1.0),
            1
        );
    }

    #[test]
    fn an_icon_lands_on_whole_pixels_where_its_box_is() {
        let c = gdk::RGBA::new(1.0, 0.5, 0.25, 1.0);
        // zoom 1,5 on a scale-2 surface, the canvas 282,5 px in: 3 device pixels a unit
        let dev = ToDevice {
            a: 3.0,
            b: (2.0 * 282.5 + 3.0 * 7.1, 2.0 * 60.0),
        };
        let at = Rect {
            x: 10.3,
            y: 4.9,
            w: 16.0,
            h: 13.0,
        };
        let (key, margin, (ox, oy)) = icon_spot("note", at, &c, dev).unwrap();
        // the box and the line in sixteenths of a device pixel, the colour in bytes
        assert_eq!((key.1, key.2, key.3), (768, 624, 72));
        assert_eq!(key.5, [255, 128, 64, 255]);
        // the line's round ends need 3 px (4,5 px wide), a pixel more for the antialiasing
        assert_eq!(margin, 4.0);
        // the picture's corner is a whole pixel; with its quarter offset and the margin, the box's corner
        let (x, y) = (dev.a * at.x + dev.b.0, dev.a * at.y + dev.b.1);
        assert_eq!((ox.fract(), oy.fract()), (0.0, 0.0));
        assert!((ox + margin + f64::from(key.4 .0) / 4.0 - x).abs() <= 0.125);
        assert!((oy + margin + f64::from(key.4 .1) / 4.0 - y).abs() <= 0.125);
        // under a pixel, or a broken transform: nothing
        assert!(icon_spot("note", Rect { w: 0.2, ..at }, &c, dev).is_none());
        assert!(icon_spot("note", at, &c, ToDevice { a: f64::NAN, ..dev }).is_none());
    }

    #[test]
    fn the_icon_cache_stays_under_its_budget() {
        let mut cache = IconCache::default();
        let picture = |n: i32| -> gdk::Texture {
            let bytes = glib::Bytes::from(&vec![0u8; (n * n * 4) as usize][..]);
            gdk::MemoryTexture::new(
                n,
                n,
                gdk::MemoryFormat::B8g8r8a8Premultiplied,
                &bytes,
                (n * 4) as usize,
            )
            .upcast()
        };
        let c = [0u8; 4];
        for k in 0..2000u32 {
            cache.keep(("note", k, k, 24, (0, 0), c), picture(64));
            let held: usize = cache
                .now
                .values()
                .chain(cache.before.values())
                .map(|t| 4 * t.width() as usize * t.height() as usize)
                .sum();
            assert!(held <= 2 * ICON_BYTES + 4 * 64 * 64, "{held}");
        }
        assert!(cache.bytes <= ICON_BYTES);
    }

    #[test]
    fn an_icon_from_the_older_generation_comes_back_without_being_drawn_again() {
        let mut cache = IconCache::default();
        let c = gdk::RGBA::new(0.1, 0.6, 0.5, 1.0);
        let dev = ToDevice {
            a: 2.0,
            b: (3.0, 7.0),
        };
        let at = Rect {
            x: 10.0,
            y: 4.0,
            w: 8.0,
            h: 6.0,
        };
        let (first, r1) = cache.place("check", at, &c, dev).unwrap();
        let key = icon_spot("check", at, &c, dev).unwrap().0;
        // the newer generation fills up: the picture is in the older one now
        let filler = || -> gdk::Texture {
            let bytes = glib::Bytes::from(&vec![0u8; 64 * 64 * 4][..]);
            gdk::MemoryTexture::new(
                64,
                64,
                gdk::MemoryFormat::B8g8r8a8Premultiplied,
                &bytes,
                256,
            )
            .upcast()
        };
        let mut k = 0;
        while cache.now.contains_key(&key) {
            cache.keep(("note", k, k, 24, (0, 0), [0; 4]), filler());
            k += 1;
        }
        assert!(cache.before.contains_key(&key));
        // asked again: the same picture, moved back to the newer generation, at the same place
        let (again, r2) = cache.place("check", at, &c, dev).unwrap();
        assert_eq!(again, first);
        assert!(cache.now.contains_key(&key) && !cache.before.contains_key(&key));
        assert_eq!((r1.x(), r1.y(), r1.width()), (r2.x(), r2.y(), r2.width()));
    }

    #[test]
    fn while_the_zoom_moves_the_last_picture_stands_in_scaled() {
        let mut cache = IconCache::default();
        let c = gdk::RGBA::new(0.1, 0.6, 0.5, 1.0);
        let dev = ToDevice {
            a: 2.0,
            b: (3.0, 7.0),
        };
        let at = Rect {
            x: 10.0,
            y: 4.0,
            w: 8.0,
            h: 6.0,
        };
        let (first, sharp) = cache.place("check", at, &c, dev).unwrap();
        let (key, margin, _) = icon_spot("check", at, &c, dev).unwrap();
        // standing in at its own size: where the picture itself goes, to within its quarter-pixel offset
        let same = stand_in_rect(key, margin, &first, at, dev);
        assert!(
            (same.x() - sharp.x()).abs() <= 0.125 / 2.0
                && (same.y() - sharp.y()).abs() <= 0.125 / 2.0
        );
        assert!((same.width() - sharp.width()).abs() < 1e-4);
        // zooming: a new size is not drawn, the last picture stands in, its box over the new box
        cache.loose = true;
        let big = Rect {
            x: 9.0,
            y: 3.0,
            w: 12.0,
            h: 9.0,
        };
        let held = cache.now.len();
        let (t, r) = cache.place("check", big, &c, dev).unwrap();
        assert_eq!(t, first);
        assert_eq!((cache.now.len(), cache.stood_in), (held, 1));
        let (bw, fx) = (f64::from(key.1) / 16.0, f64::from(key.4 .0) / 4.0);
        let scale = big.w * dev.a / bw;
        let box_x = dev.a * f64::from(r.x()) + dev.b.0 + (margin + fx) * scale;
        assert!((box_x - (dev.a * big.x + dev.b.0)).abs() < 1e-3, "{box_x}");
        assert!((f64::from(r.width()) - f64::from(t.width()) * scale / dev.a).abs() < 1e-3);
        // still again: the new size is drawn
        cache.loose = false;
        let (t, _) = cache.place("check", big, &c, dev).unwrap();
        assert_ne!(t, first);
        assert_eq!(cache.now.len(), held + 1);
    }

    #[test]
    fn icons_land_on_whole_pixels_with_their_quarter_offset() {
        assert_eq!(on_pixels(10.3, 2.0), (8.0, 1));
        assert_eq!(on_pixels(10.5, 2.0), (8.0, 2));
        // past seven eighths, the next pixel
        assert_eq!(on_pixels(10.9, 2.0), (9.0, 0));
        assert_eq!(on_pixels(-0.3, 1.0), (-2.0, 3));
    }

    #[test]
    fn the_exercise_drags_then_zooms_then_drags_close_up_then_dense() {
        let base = Camera {
            zoom: 0.3,
            ox: 10.0,
            oy: 20.0,
        };
        let c = (400.0, 300.0);
        // 12 s: four quarters of 3 s
        let (name, cam) = exercise_camera(base, 0.0, 12.0, c);
        assert_eq!((name, cam.zoom), ("arrasto", 0.3));
        // a quarter into the zoom: all the way in
        let (name, cam) = exercise_camera(base, 3.75, 12.0, c);
        assert_eq!(name, "zoom");
        assert!((cam.zoom - 1.5).abs() < 1e-9, "{}", cam.zoom);
        let (name, cam) = exercise_camera(base, 7.0, 12.0, c);
        assert_eq!(name, "arrasto_perto");
        assert!((cam.zoom - 1.0).abs() < 1e-9, "{}", cam.zoom);
        let (name, cam) = exercise_camera(base, 10.0, 12.0, c);
        assert_eq!(name, "denso");
        assert!(
            (cam.zoom - (NAMES_FROM + 0.05)).abs() < 1e-9,
            "{}",
            cam.zoom
        );
    }

    #[test]
    fn the_taint_mark_and_the_rings_are_the_designs() {
        // padding 1/6/1/5, the alert icon 7,5, gap 3: "web" (21 px) makes the design's 42,5
        assert_eq!(chip_width(21.0), 42.5);
        assert_eq!(Ring::of(Some(&Status::Confirmed)).width(), 2.0);
        assert_eq!(Ring::of(Some(&Status::Hypothesis)).dash(), &[4.0, 3.0]);
        assert_eq!(Ring::of(None), Ring::Fact);
    }
}
