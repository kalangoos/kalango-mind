//! The graph (docs/TELAS.md §3.2 and §8.4): a native widget drawn with the snapshot — GSK paths for the edges and
//! the nodes, Pango layouts kept in a cache for the words — never a web view, a script library or a picture. The
//! force layout runs on its own thread with an iteration cap and sends the positions back by channel; the interface
//! thread only draws them. Drag a node or the background, scroll or pinch to zoom, click to select, double-click (or
//! Space) to bring a node's neighbours, Enter to open it; the arrows move between the nodes, and a list of the
//! neighbours stands in for the canvas (keyboard and screen readers). The Explorer and the "Why" page use this same
//! widget. The data, the layout and the camera are plain functions in [`crate::graph_model`].
//!
//! Development and measurement aids (never on in the real app): `KALANGO_MIND_GRAFO_MEDIR=<file.json>` writes the
//! layout time and the frame times; `KALANGO_MIND_GRAFO_EXERCICIO=<s>` zooms and pans by itself for that long once
//! the layout ends (the frames of a person moving around, measured the same way): the first half about the opening
//! view, the second close up about zoom 1, where the edges' words are drawn.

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
.graph-list { padding: 10px; }
.graph-pick { min-height: 34px; padding: 0 6px 0 10px; }
.graph-list-title { font-size: 12px; font-weight: 600; }
.graph-list list { background: none; color: @k_text; }
.graph-list row { border-radius: 4px; padding: 6px 8px; background: none; }
.graph-list row:selected, .graph-list row:hover { background: @k_control; }
.graph-status { padding: 14px 18px; }
"#;

/// The edges drawn with one style, as one path: (the style's key, colour, width, dash, opacity, the path, how many).
type EdgeBatch = (
    (u32, u32, u32, u32, u32, usize),
    gdk::RGBA,
    f64,
    &'static [f32],
    f64,
    gsk::PathBuilder,
    usize,
);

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
#[derive(Clone, Copy, Debug, PartialEq)]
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
    const ALL: [Ring; 4] = [Ring::Fact, Ring::Confirmed, Ring::Hypothesis, Ring::Record];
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

/// The frame times, for `KALANGO_MIND_GRAFO_MEDIR`.
#[derive(Default)]
struct Stats {
    snapshots: Vec<f64>,
    intervals: Vec<f64>,
    last_frame: Option<i64>,
    layout_ms: f64,
    layout_steps: usize,
    looks_ms: f64,
}

fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() as f64 - 1.0) * p).round() as usize]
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
    narrow: bool,
    palette: Palette,
    /// The steps' words as last drawn (world units, for a click on one), their step, and how far each sits from its
    /// edge.
    step_hits: Vec<(Rect, usize, f64)>,
    layout_running: bool,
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
            narrow: false,
            palette: Palette::load(),
            step_hits: Vec::new(),
            layout_running: false,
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
        if !self.pos.is_empty() {
            // the minimap is drawn, not a widget: the words keep out from under it too
            if let Some(m) = self.minimap_area(w, h) {
                self.covers.push(m);
            }
            let cam = self.camera;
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
            let steps = self.draw_edges(s, &vis, cam.zoom >= 0.6);
            self.draw_nodes(s, &vis, detail);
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
        // one path per style: a few GSK nodes for every edge
        let mut batches: Vec<EdgeBatch> = Vec::new();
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
            let key = (
                (color.red() * 255.0) as u32,
                (color.green() * 255.0) as u32,
                (color.blue() * 255.0) as u32,
                (width * 100.0) as u32,
                (alpha * 100.0) as u32,
                dash.len(),
            );
            let slot = match batches.iter().position(|b| b.0 == key && b.3 == dash) {
                Some(i) => i,
                None => {
                    batches.push((key, color, width, dash, alpha, gsk::PathBuilder::new(), 0));
                    batches.len() - 1
                }
            };
            let pb = &batches[slot].5;
            pb.move_to(a.0 as f32, a.1 as f32);
            pb.quad_to(c.1 .0 as f32, c.1 .1 as f32, b.0 as f32, b.1 as f32);
            batches[slot].6 += 1;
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
        for (_, color, width, dash, alpha, pb, count) in batches {
            if count == 0 {
                continue;
            }
            // the edges drawn in full stay a pixel wide on screen however far out the camera is
            let width = if alpha >= 1.0 {
                width.max(1.0 / self.camera.zoom.max(0.01))
            } else {
                width
            };
            let stroke = gsk::Stroke::new(width as f32);
            if !dash.is_empty() {
                stroke.set_dash(dash);
            }
            stroke.set_line_cap(gsk::LineCap::Round);
            if alpha < 1.0 {
                s.push_opacity(alpha);
            }
            s.append_stroke(&pb.to_path(), &stroke, &color);
            if alpha < 1.0 {
                s.pop();
            }
        }
        self.step_hits.clear();
        // the path's and the accent edges' words first; a label that would cover another label or a node is left
        // out (zooming in brings it back)
        label_list.sort_by_key(|(e, _)| {
            let on_path = self.mode == Mode::Why && self.path.edges.contains_key(e);
            (!on_path, self.edge_style(*e).3 < 1.0)
        });
        // what floats over the canvas counts as taken: no word hides under the focus bar or the list
        let cam = self.camera;
        let mut taken: Vec<Rect> = self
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
        let over_node = |r: &Rect| (0..self.pos.len()).any(|i| self.node_rect(i).intersects(r));
        let mut placed: Vec<(usize, P)> = Vec::new();
        let mut steps: Vec<(usize, P, P)> = Vec::new();
        for (e, c) in label_list {
            let Some(size) = self.tags.get(e).and_then(|t| t.as_ref()).map(|t| t.size) else {
                continue;
            };
            let on_path = self.mode == Mode::Why && self.path.edges.contains_key(&e);
            if on_path {
                // a step's number always shows, on its edge or right beside it: off the nodes and the other
                // words when there is room, else where it covers least (it is drawn over the nodes)
                let (at, on_edge, _) = gm::label_place(&c, size, true, |r| {
                    u32::from(over_node(r))
                        + 2 * taken.iter().filter(|t| t.intersects(r)).count() as u32
                });
                taken.push(Rect::around(at, size));
                steps.push((e, at, on_edge));
                continue;
            }
            if crowded || twins.contains(&e) {
                continue;
            }
            let blocked = |r: &Rect| taken.iter().any(|t| t.intersects(r)) || over_node(r);
            let mid = if self.edge_style(e).3 >= 1.0 {
                // a word of the neighbourhood drawn in full: along its edge or right beside it, where it is clear
                match gm::label_place(&c, size, false, |r| u32::from(blocked(r))) {
                    (at, _, 0) => at,
                    _ => continue,
                }
            } else {
                // the faded context's: halfway or not at all
                let mid = gm::curve_mid(&c);
                if blocked(&Rect::around(mid, size)) {
                    continue;
                }
                mid
            };
            taken.push(Rect::around(mid, size));
            placed.push((e, mid));
        }
        for (e, mid) in placed {
            self.draw_tag(s, e, mid, 0.0);
        }
        steps
    }

    /// A step's word set beside its edge is tied to it by a short line, so it reads as that edge's; how long that
    /// line is (0 on the edge).
    fn draw_leader(&self, s: &gtk::Snapshot, from: P, to: P, e: usize) -> f64 {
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
        let pb = gsk::PathBuilder::new();
        pb.move_to(from.0 as f32, from.1 as f32);
        pb.line_to(end.0 as f32, end.1 as f32);
        let stroke = gsk::Stroke::new(1.0);
        stroke.set_line_cap(gsk::LineCap::Round);
        s.append_stroke(&pb.to_path(), &stroke, &self.palette.accent);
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
        let inset = stroke_w / 2.0;
        let outer = gsk::RoundedRect::from_rect(
            graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32),
            radius as f32,
        );
        let fill = gsk::PathBuilder::new();
        fill.add_rounded_rect(&outer);
        s.append_fill(&fill.to_path(), gsk::FillRule::Winding, &p.base);
        let line = gsk::PathBuilder::new();
        line.add_rounded_rect(&gsk::RoundedRect::from_rect(
            graphene::Rect::new(
                (r.x + inset) as f32,
                (r.y + inset) as f32,
                (r.w - 2.0 * inset) as f32,
                (r.h - 2.0 * inset) as f32,
            ),
            (radius - inset).max(0.0) as f32,
        ));
        s.append_stroke(
            &line.to_path(),
            &gsk::Stroke::new(stroke_w as f32),
            &stroke_color,
        );
        let mut x = r.x
            + if steps.is_some() {
                1.5 + 4.0
            } else {
                1.0 + 7.0
            };
        if let Some((nl, ns)) = &t.number {
            let circle = (ns.0.ceil() + 8.0).max(18.0);
            let cb = gsk::PathBuilder::new();
            cb.add_rounded_rect(&gsk::RoundedRect::from_rect(
                graphene::Rect::new(
                    x as f32,
                    (r.y + (r.h - 18.0) / 2.0) as f32,
                    circle as f32,
                    18.0,
                ),
                9.0,
            ));
            s.append_fill(&cb.to_path(), gsk::FillRule::Winding, &stroke_color);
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

    fn draw_nodes(&self, s: &gtk::Snapshot, vis: &Rect, detail: bool) {
        let n = self.pos.len();
        let top: Vec<usize> = self.selected.into_iter().collect();
        // the faded ones first, under the rest; the selected one last, on top
        let mut far = NodeBatch::default();
        let mut near = NodeBatch::default();
        // the nodes drawn larger than the zoom (`node_scale`), each in its own scale about its centre, over the rest
        let mut larger = Vec::new();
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
            self.add_node(b, i, detail);
        }
        far.flush(s, &self.palette, 0.32);
        near.flush(s, &self.palette, 1.0);
        // drawn at a readable scale, they keep their names however far out the camera is
        for i in larger {
            self.scaled(s, i, |s| {
                let mut one = NodeBatch::default();
                self.add_node(&mut one, i, true);
                one.flush(s, &self.palette, 1.0);
            });
        }
        for &i in &top {
            let full = detail || self.node_scale(i) > 1.0;
            self.scaled(s, i, |s| {
                let mut one = NodeBatch::default();
                self.add_node(&mut one, i, full);
                one.flush(s, &self.palette, if self.faded[i] { 0.32 } else { 1.0 });
                // the selection ring: 4 px out, 1,5 px, the accent
                let r = Rect::around(self.pos[i], self.looks[i].size);
                let ring = gsk::PathBuilder::new();
                let (x, y, w, h) = (r.x - 4.75, r.y - 4.75, r.w + 9.5, r.h + 9.5);
                ring.add_rounded_rect(&gsk::RoundedRect::from_rect(
                    graphene::Rect::new(x as f32, y as f32, w as f32, h as f32),
                    (h / 2.0) as f32,
                ));
                s.append_stroke(
                    &ring.to_path(),
                    &gsk::Stroke::new(1.5),
                    &self.palette.accent,
                );
            });
        }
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

    fn add_node(&self, b: &mut NodeBatch, i: usize, detail: bool) {
        let l = &self.looks[i];
        let node = &self.graph.nodes[i];
        let r = Rect::around(self.pos[i], l.size);
        let sw = l.ring.width();
        let cy = r.y + r.h / 2.0;
        if !detail {
            // far out: a dot of the type's colour, the state's ring around it
            let c = graphene::Point::new(self.pos[i].0 as f32, self.pos[i].1 as f32);
            b.circles[group_index(node.group)].add_circle(&c, (l.d / 2.0 + 3.0) as f32);
            b.counts.0 += 1;
            return;
        }
        let pill = gsk::RoundedRect::from_rect(
            graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32),
            (r.h / 2.0) as f32,
        );
        b.fill.add_rounded_rect(&pill);
        let inset = sw / 2.0;
        b.rings[ring_index(l.ring)].add_rounded_rect(&gsk::RoundedRect::from_rect(
            graphene::Rect::new(
                (r.x + inset) as f32,
                (r.y + inset) as f32,
                (r.w - sw) as f32,
                (r.h - sw) as f32,
            ),
            (r.h / 2.0 - inset) as f32,
        ));
        let cx = r.x + sw + l.pad.3 + l.d / 2.0;
        b.circles[group_index(node.group)].add_circle(
            &graphene::Point::new(cx as f32, cy as f32),
            (l.d / 2.0) as f32,
        );
        let (iw, ih) = node.group.icon_size();
        let k = l.d / 20.0;
        add_icon(
            &b.icons,
            node.group.icon(),
            cx - iw * k / 2.0,
            cy - ih * k / 2.0,
            iw * k,
            ih * k,
        );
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
            add_icon(&b.checks, "check", x, cy - CHECK.1 / 2.0, CHECK.0, CHECK.1);
            x += CHECK.0 + GAP;
        }
        if let Some((cl, cs)) = &l.chip {
            let w = chip_width(cs.0);
            b.chips.add_rounded_rect(&gsk::RoundedRect::from_rect(
                graphene::Rect::new(
                    x as f32,
                    (cy - CHIP_H / 2.0) as f32,
                    w as f32,
                    CHIP_H as f32,
                ),
                (CHIP_H / 2.0) as f32,
            ));
            add_icon(&b.chip_icons, "alert", x + 5.0, cy - 3.33, 7.5, 6.66);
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
        (self.mode == Mode::Explorer && !self.narrow && w >= 520.0 && !self.pos.is_empty())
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
        let rr = gsk::RoundedRect::from_rect(
            graphene::Rect::new(area.x as f32, area.y as f32, area.w as f32, area.h as f32),
            6.0,
        );
        let bg = gsk::PathBuilder::new();
        bg.add_rounded_rect(&rr);
        let bg = bg.to_path();
        s.append_fill(&bg, gsk::FillRule::Winding, &p.surface);
        let line = gsk::PathBuilder::new();
        line.add_rounded_rect(&gsk::RoundedRect::from_rect(
            graphene::Rect::new(
                (area.x + 0.5) as f32,
                (area.y + 0.5) as f32,
                (area.w - 1.0) as f32,
                (area.h - 1.0) as f32,
            ),
            5.5,
        ));
        s.append_stroke(&line.to_path(), &gsk::Stroke::new(1.0), &p.border);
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
            let dots: [gsk::PathBuilder; 6] = Default::default();
            for (i, pos) in self.pos.iter().enumerate() {
                if self.faded.get(i).copied().unwrap_or(false) == near {
                    continue;
                }
                let (x, y) = mm.to_screen(*pos);
                dots[group_index(self.graph.nodes[i].group)].add_circle(
                    &graphene::Point::new(x as f32, y as f32),
                    if near { r.max(1.5) } else { r },
                );
            }
            if !near {
                s.push_opacity(0.5);
            }
            for g in Group::ALL {
                s.append_fill(
                    &dots[group_index(g)].to_path(),
                    gsk::FillRule::Winding,
                    p.group(g),
                );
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
            let radius = 4.0f32.min(((cx1 - cx0).min(cy1 - cy0) / 2.0) as f32);
            let f = gsk::PathBuilder::new();
            f.add_rounded_rect(&gsk::RoundedRect::from_rect(
                graphene::Rect::new(
                    cx0 as f32,
                    cy0 as f32,
                    (cx1 - cx0) as f32,
                    (cy1 - cy0) as f32,
                ),
                radius,
            ));
            s.append_stroke(&f.to_path(), &gsk::Stroke::new(1.0), &p.accent);
        }
    }
}

#[derive(Clone, Copy)]
enum Ink {
    Text,
    Muted,
    Gold,
    OnCoral,
}

/// One layer of nodes, drawn as a handful of GSK nodes: one fill for every pill, one stroke per state, one fill per
/// type colour, one stroke for the icons; only the words are one node each.
#[derive(Default)]
struct NodeBatch {
    fill: gsk::PathBuilder,
    rings: [gsk::PathBuilder; 4],
    circles: [gsk::PathBuilder; 6],
    icons: gsk::PathBuilder,
    checks: gsk::PathBuilder,
    chips: gsk::PathBuilder,
    chip_icons: gsk::PathBuilder,
    texts: Vec<(pango::Layout, f64, f64, Ink)>,
    /// (dots, full nodes)
    counts: (usize, usize),
}

impl NodeBatch {
    fn flush(self, s: &gtk::Snapshot, p: &Palette, alpha: f64) {
        if self.counts == (0, 0) {
            return;
        }
        // the pill's ground stays opaque (the edges behind a faded node do not show through it, as in the
        // design); only what is drawn on it fades
        if self.counts.1 > 0 {
            s.append_fill(&self.fill.to_path(), gsk::FillRule::Winding, &p.surface);
        }
        if alpha < 1.0 {
            s.push_opacity(alpha);
        }
        let round = |w: f32| {
            let st = gsk::Stroke::new(w);
            st.set_line_cap(gsk::LineCap::Round);
            st.set_line_join(gsk::LineJoin::Round);
            st
        };
        if self.counts.1 > 0 {
            for (k, r) in Ring::ALL.iter().enumerate() {
                let st = gsk::Stroke::new(r.width() as f32);
                if !r.dash().is_empty() {
                    st.set_dash(r.dash());
                    if *r == Ring::Record {
                        st.set_line_cap(gsk::LineCap::Round);
                    }
                }
                s.append_stroke(&self.rings[k].to_path(), &st, &r.color(p));
            }
        }
        for g in Group::ALL {
            s.append_fill(
                &self.circles[group_index(g)].to_path(),
                gsk::FillRule::Winding,
                p.group(g),
            );
        }
        if self.counts.1 > 0 {
            s.append_stroke(&self.icons.to_path(), &round(1.5), &p.accent_fg);
            s.append_stroke(&self.checks.to_path(), &round(1.5), &p.teal);
            s.append_fill(&self.chips.to_path(), gsk::FillRule::Winding, &p.coral);
            s.append_stroke(&self.chip_icons.to_path(), &round(1.5), &p.accent_fg);
            for (l, x, y, ink) in &self.texts {
                let c = match ink {
                    Ink::Text => &p.text,
                    Ink::Muted => &p.muted,
                    Ink::Gold => &p.gold,
                    Ink::OnCoral => &p.accent_fg,
                };
                place_text(s, l, *x, *y, c);
            }
        }
        if alpha < 1.0 {
            s.pop();
        }
    }
}

fn group_index(g: Group) -> usize {
    Group::ALL.iter().position(|x| *x == g).unwrap_or(0)
}

fn ring_index(r: Ring) -> usize {
    Ring::ALL.iter().position(|x| *x == r).unwrap_or(0)
}

fn place_text(s: &gtk::Snapshot, l: &pango::Layout, x: f64, y: f64, c: &gdk::RGBA) {
    s.save();
    s.translate(&graphene::Point::new(x as f32, y as f32));
    s.append_layout(l, c);
    s.restore();
}

/// A Design System icon scaled into `w × h` at `(x, y)` (its segments as cubic curves).
fn add_icon(b: &gsk::PathBuilder, name: &str, x: f64, y: f64, w: f64, h: f64) {
    let Some(ic) = ICONS.iter().find(|i| i.name == name) else {
        return;
    };
    let k = if ic.height > 0.0 {
        (w / ic.width).min(h / ic.height)
    } else {
        w / ic.width
    };
    let ox = x + (w - ic.width * k) / 2.0;
    let oy = y + (h - ic.height * k) / 2.0;
    let mut last: Option<(f64, f64)> = None;
    for sg in ic.segments {
        let p = |i: usize| ((ox + sg[i] * k) as f32, (oy + sg[i + 1] * k) as f32);
        if last != Some((sg[0], sg[1])) {
            let (mx, my) = p(0);
            b.move_to(mx, my);
        }
        let ((ax, ay), (bx, by), (cx, cy)) = (p(2), p(4), p(6));
        b.cubic_to(ax, ay, bx, by, cx, cy);
        last = Some((sg[6], sg[7]));
    }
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
                exercise: RefCell::new(None),
                resized: RefCell::new(None),
                spread: Cell::new(1.0),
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
            sc.draw(s, width, height);
            drop(sc);
            if measuring() {
                self.stats
                    .borrow_mut()
                    .snapshots
                    .push(t.elapsed().as_secs_f64() * 1000.0);
            }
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
            {
                let mut st = imp.stats.borrow_mut();
                if let (Some(last), true) = (st.last_frame, measuring()) {
                    st.intervals.push((now - last) as f64 / 1000.0);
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
            let ex = *imp.exercise.borrow();
            if let Some((start, seconds, base)) = ex {
                let t = start.elapsed().as_secs_f64();
                if t < seconds {
                    let (cw, ch) = (f64::from(w.width()), f64::from(w.height()));
                    let mut cam = base;
                    // the second half close up (zoom 1 about the same centre): the edges' words are drawn, the
                    // costliest frames
                    if t >= seconds / 2.0 && cam.zoom > 0.0 {
                        cam.zoom_at(1.0 / cam.zoom, (cw / 2.0, ch / 2.0));
                    }
                    cam.zoom_at(1.0 + 0.6 * (t * 1.7).sin(), (cw / 2.0, ch / 2.0));
                    cam.pan(120.0 * (t * 0.9).cos(), 80.0 * (t * 1.3).sin());
                    imp.scene.borrow_mut().camera = cam;
                    moving = true;
                } else {
                    *imp.exercise.borrow_mut() = None;
                    w.write_stats();
                }
            }
            w.queue_draw();
            if moving {
                glib::ControlFlow::Continue
            } else {
                imp.stats.borrow_mut().last_frame = None;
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

    fn layout_ended(&self) {
        if let Some(s) = std::env::var("KALANGO_MIND_GRAFO_EXERCICIO")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
        {
            let cam = self.imp().scene.borrow().camera;
            *self.imp().exercise.borrow_mut() = Some((Instant::now(), s, cam));
            let mut st = self.imp().stats.borrow_mut();
            st.snapshots.clear();
            st.intervals.clear();
            drop(st);
            self.tick();
        } else {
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
        let over = st.intervals.iter().filter(|&&v| v > 16.7 * 1.5).count();
        let v = serde_json::json!({
            "nos": sc.graph.nodes.len(),
            "arestas": sc.graph.edges.len(),
            "medir_textos_ms": st.looks_ms,
            "layout_ms": st.layout_ms,
            "layout_passos": st.layout_steps,
            "quadros": st.intervals.len(),
            "snapshot_ms": {"p50": percentile(&st.snapshots, 0.5), "p95": percentile(&st.snapshots, 0.95),
                "max": st.snapshots.iter().copied().fold(0.0, f64::max)},
            "intervalo_ms": {"p50": percentile(&st.intervals, 0.5), "p95": percentile(&st.intervals, 0.95),
                "max": st.intervals.iter().copied().fold(0.0, f64::max)},
            "quadros_acima_de_25ms": over,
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
    list: gtk::ListBox,
    list_expand: gtk::Button,
    list_open: gtk::Button,
    /// "Why" (a page with no inspector): the node the person picked, with its way to the detail.
    pick: gtk::Box,
    pick_name: gtk::Label,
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
const LIST_WIDTH: i32 = 280;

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

        // the state over an empty canvas (loading, nothing around, failed)
        let status = vbox(6);
        status.add_css_class("graph-status");
        status.set_halign(gtk::Align::Center);
        status.set_valign(gtk::Align::Center);
        status.set_widget_name("graph-status");
        let status_title = label("", &["t13", "semibold"]);
        let status_text = widgets::wrapping("", &["t12", "muted"]);
        status_text.set_max_width_chars(42);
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
        focus_bar.append(&icon("graph", 14, &["accent-fg"]));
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
        tools.set_halign(gtk::Align::End);
        let list_toggle = gtk::ToggleButton::new();
        list_toggle.add_css_class("graph-tool");
        list_toggle.set_widget_name("graph-list-toggle");
        list_toggle.set_child(Some(&icon("list", 14, &[])));
        list_toggle.set_tooltip_text(Some(tr("The neighbours as a list")));
        list_toggle.update_property(&[gtk::accessible::Property::Label(tr(
            "The neighbours as a list",
        ))]);
        tools.append(&list_toggle);
        root.add_overlay(&tools);

        // "Why": the picked node and "Abrir detalhe" (bottom left; the Explorer's inspector does this there)
        let pick = hbox(8);
        pick.add_css_class("graph-float");
        pick.add_css_class("graph-pick");
        pick.set_widget_name("graph-pick");
        pick.set_halign(gtk::Align::Start);
        pick.set_valign(gtk::Align::End);
        pick.set_margin_start(12);
        pick.set_margin_bottom(12);
        pick.set_margin_end(58);
        let pick_name = label("", &["t12", "semibold"]);
        pick_name.set_ellipsize(pango::EllipsizeMode::End);
        pick_name.set_max_width_chars(28);
        pick_name.set_valign(gtk::Align::Center);
        pick.append(&pick_name);
        let pick_open = widgets::button(tr("Open detail"), widgets::Kind::Secondary);
        pick_open.add_css_class("small");
        pick_open.set_widget_name("btn-graph-pick-open");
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
        let list_title = widgets::wrapping("", &["graph-list-title"]);
        list_title.set_max_width_chars(1);
        list_panel.append(&list_title);
        let list_expand = widgets::button(tr("Bring its neighbours"), widgets::Kind::Secondary);
        list_expand.add_css_class("small");
        list_expand.set_widget_name("btn-graph-expand");
        let list_open = widgets::button(tr("Open detail"), widgets::Kind::Secondary);
        list_open.add_css_class("small");
        list_open.set_widget_name("btn-graph-open");
        let list_actions = hbox(8);
        list_actions.append(&list_expand);
        list_actions.append(&list_open);
        list_panel.append(&list_actions);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.set_activate_on_single_click(true);
        list.update_property(&[gtk::accessible::Property::Label(tr("Neighbours"))]);
        let sw = gtk::ScrolledWindow::new();
        sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        sw.set_vexpand(true);
        sw.set_child(Some(&list));
        list_panel.append(&sw);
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
            list,
            list_expand,
            list_open,
            pick,
            pick_name,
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
                v.canvas.queue_draw();
                if t.is_active() {
                    v.render_list();
                    v.list.grab_focus();
                    // beside the list (wide), the neighbourhood moves into the room right of it
                    if !v.narrow.get() {
                        v.canvas
                            .make_room(f64::from(v.list_panel.margin_start() + LIST_WIDTH));
                    }
                }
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
            tr("Pick a result to see what is around it."),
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
        self.tools.set_margin_end(if narrow { 8 } else { 10 });
        // under the zoom (wide), above it (narrow)
        self.tools.set_margin_top(12 + 97 + 8);
        // the narrow "Why" is the graph alone (the design): the pager under it walks the steps, and the keys and the
        // fingers still zoom. A "Why" canvas only narrow (a 700 to 1000 px window, the steps beside it) keeps the zoom,
        // in the narrow design's place
        let narrow_why = self.window_narrow.get() && self.mode == Mode::Why;
        self.zoom.set_visible(has && !narrow_why);
        // the list of neighbours stays (the graph's other way in, for the keyboard and a screen reader): alone at
        // the bottom right of the narrow "Why"
        self.tools.set_visible(has);
        self.tools
            .set_margin_bottom(if narrow_why { 12 } else { 23 + 97 + 8 });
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
        self.list_panel.set_halign(if narrow {
            gtk::Align::Fill
        } else {
            gtk::Align::Start
        });
        // under the focus bar and over the legend (wide Explorer); the whole height otherwise
        let wide_explorer = !narrow && self.mode == Mode::Explorer;
        self.list_panel
            .set_margin_top(if wide_explorer { 12 + 36 + 8 } else { 12 });
        self.list_panel
            .set_margin_bottom(if wide_explorer { 2 + 130 + 8 } else { 12 });
        self.list_panel.set_margin_end(if narrow { 58 } else { 0 });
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
        let name = id.filter(|_| self.mode == Mode::Why).and_then(|id| {
            let sc = self.canvas.imp().scene.borrow();
            sc.graph.index(id).map(|i| sc.graph.nodes[i].name.clone())
        });
        match name {
            Some(n) => {
                self.pick_name.set_text(&n);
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
            self.list_expand.set_visible(false);
            return;
        };
        let node = &sc.graph.nodes[i];
        let mut title = trf("Neighbours of {name}", &[("name", node.name.clone())]);
        let shown = sc.graph.edges_of(i).len();
        if node.degree as usize > shown {
            // the walk saw more links than the graph holds: the button below brings them
            title.push('\n');
            title.push_str(&trf(
                "{shown} of its {n} links are in the graph.",
                &[("shown", shown.to_string()), ("n", node.degree.to_string())],
            ));
        }
        if sc.graph.edges_unread {
            // the service's read ceiling stopped the walk: the list may miss links too, and says so
            title.push('\n');
            title.push_str(tr(
                "Some links among these nodes were not read (the service's reading ceiling).",
            ));
        }
        self.list_title.set_text(&title);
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
                let st = edge.state.label();
                if !states.contains(&st) {
                    states.push(st);
                }
            }
            let (said, spoken, state) = (said.join(", "), spoken.join(", "), states.join(", "));
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&other.id);
            let b = hbox(8);
            let dot = gtk::DrawingArea::new();
            dot.set_content_width(14);
            dot.set_content_height(14);
            dot.set_valign(gtk::Align::Start);
            let color = *sc.palette.group(other.group);
            dot.set_draw_func(move |_, cr, w, h| {
                cr.set_source_rgba(
                    f64::from(color.red()),
                    f64::from(color.green()),
                    f64::from(color.blue()),
                    1.0,
                );
                cr.arc(
                    f64::from(w) / 2.0,
                    f64::from(h) / 2.0,
                    7.0,
                    0.0,
                    std::f64::consts::TAU,
                );
                let _ = cr.fill();
            });
            b.append(&dot);
            let col = vbox(2);
            col.append(&widgets::ellipsized(&other.name, &["t12", "semibold"]));
            let mut line = format!("{said} · {} · {state}", other.group.label());
            if other.degree > 0 {
                line.push_str(" · ");
                if other.degree == 1 {
                    line.push_str(tr("1 link"));
                } else {
                    line.push_str(&trf("{n} links", &[("n", other.degree.to_string())]));
                }
            }
            col.append(&widgets::ellipsized(&line, &["t11", "muted"]));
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

/// `KALANGO_MIND_GRAFO_MEDIR` is on: only then are the frame times kept (they would grow for as long as the app runs).
fn measuring() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("KALANGO_MIND_GRAFO_MEDIR").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_taint_mark_and_the_rings_are_the_designs() {
        // padding 1/6/1/5, the alert icon 7,5, gap 3: "web" (21 px) makes the design's 42,5
        assert_eq!(chip_width(21.0), 42.5);
        assert_eq!(Ring::of(Some(&Status::Confirmed)).width(), 2.0);
        assert_eq!(Ring::of(Some(&Status::Hypothesis)).dash(), &[4.0, 3.0]);
        assert_eq!(Ring::of(None), Ring::Fact);
    }
}
