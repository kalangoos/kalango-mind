//! The graph's data and geometry, apart from GTK so they are tested as plain functions: the service's `neighbors`
//! answer ([`Hood`]), the graph the person grows by expanding nodes ([`Graph`]), the force layout that runs on a
//! worker thread with an iteration cap ([`Layout`]), the camera (pan, zoom, fit), hit tests, the curves of the edges
//! and the keyboard's moves between nodes. The widget (`ui/graph.rs`) only draws what these give it.

use std::collections::{HashMap, HashSet};

use crate::explore::{self, Status};
use crate::i18n::tr;

/// The design's six node types (the legend's "Tipo"); every kind the service knows falls in one of them, and a kind
/// the person made up in the notes reads as the catch-all "Lugar, org., dispositivo".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Person,
    Project,
    Note,
    Concept,
    Place,
    Episode,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::Person,
        Group::Project,
        Group::Note,
        Group::Concept,
        Group::Place,
        Group::Episode,
    ];

    pub fn of(kind: &str) -> Group {
        match kind.trim().to_lowercase().as_str() {
            "pessoa" | "person" => Group::Person,
            "projeto" | "project" => Group::Project,
            "nota" | "note" | "gerada" | "memoria" | "memória" | "anexo" | "quadro" | "canvas"
            | "desenho" | "excalidraw" => Group::Note,
            "conceito" | "concept" | "licao" | "lição" | "lesson" => Group::Concept,
            "episodio" | "episódio" | "episode" | "registro" | "evento" => Group::Episode,
            _ => Group::Place,
        }
    }

    /// The icon inside the type's circle (drawn in the design's size for a 20 px circle).
    pub fn icon(self) -> &'static str {
        match self {
            Group::Person => "user",
            Group::Project => "box",
            Group::Note => "doc",
            Group::Concept => "spark",
            Group::Place => "pin",
            Group::Episode => "clock",
        }
    }

    /// The icon's drawn size inside a 20 px circle (the design's; it scales with the circle).
    pub fn icon_size(self) -> (f64, f64) {
        match self {
            Group::Person => (6.88, 7.34),
            Group::Project => (8.24, 8.7),
            Group::Note => (5.96, 8.24),
            Group::Concept => (8.24, 8.24),
            Group::Place => (6.42, 8.24),
            Group::Episode => (8.24, 8.24),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Person => tr("Person"),
            Group::Project => tr("Project"),
            Group::Note => tr("Note"),
            Group::Concept => tr("Concept"),
            Group::Place => tr("Place, org., device"),
            Group::Episode => tr("Episode"),
        }
    }
}

/// One node as the screen keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    /// Already cleaned for the screen (no control or invisible characters, cut when very long).
    pub name: String,
    pub kind: String,
    pub group: Group,
    /// Hops from the focus (0 for the focus itself).
    pub hop: u32,
    /// The state of the strongest edge that reached it (the start: its own strongest edge); `None` when no edge did.
    pub state: Option<Status>,
    pub confidence: Option<f64>,
    /// Outside-content kinds (`web`, `mail`, …); empty for the person's own content.
    pub taint: Vec<String>,
    /// Edges it has in the whole neighbourhood the service walked (more than the screen may show).
    pub degree: u32,
    /// `pessoal`, `compartilhado` or a space; empty when the service did not say.
    pub scope: String,
}

impl Node {
    /// The number written on the node: only on a hypothesis, where it says how sure the link that reached it is.
    /// An entity has no confidence of its own (the design's numbers belong to beliefs), so a node reached by a fact
    /// writes none: every note's link would read the same 0,80. A confirmed node has a check instead.
    pub fn number(&self) -> Option<String> {
        match (&self.state, self.confidence) {
            (Some(Status::Hypothesis), Some(c)) if c > 0.0 => Some(explore::meter(c).1),
            _ => None,
        }
    }
}

/// One edge (an assertion between two entities).
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub id: String,
    pub from: usize,
    pub to: usize,
    pub predicate: String,
    pub label: Option<String>,
    pub state: Status,
    pub confidence: f64,
    pub taint: Vec<String>,
}

impl Edge {
    /// The words on the edge: the note's own label, or the predicate in words.
    pub fn words(&self) -> String {
        match &self.label {
            Some(l) if !l.trim().is_empty() => explore::shown(l.trim()),
            _ => crate::fact_view::predicate_label(&self.predicate),
        }
    }
}

/// An edge of an answer, its ends still ids.
#[derive(Clone, Debug, PartialEq)]
pub struct RawEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub predicate: String,
    pub label: Option<String>,
    pub state: Status,
    pub confidence: f64,
    pub taint: Vec<String>,
}

/// One page of `neighbors --json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hood {
    /// What was asked for (an entity, a note's path, an assertion): the next page asks the same.
    pub target: String,
    pub start: Vec<String>,
    pub hops: u32,
    pub nodes: Vec<Node>,
    pub edges: Vec<RawEdge>,
    /// Nodes in the whole neighbourhood (a floor when `approx`).
    pub total: u64,
    pub approx: bool,
    pub edges_cut: u64,
    /// The service's read ceiling stopped the walk: links among these nodes may be missing (not in `edges_cut`).
    pub edges_unread: bool,
    /// The offset of the next page, when there is one.
    pub next: Option<u64>,
    /// Nodes the caller sees in the whole database (the design's "de 1 284 nós").
    pub graph_total: u64,
}

fn strings(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Reads `neighbors --json` (fields pinned by the contract test against the real service).
pub fn parse_hood(v: &serde_json::Value) -> Result<Hood, String> {
    let s = |o: &serde_json::Value, k: &str| -> Result<String, String> {
        o.get(k)
            .and_then(|x| x.as_str())
            .map(str::to_owned)
            .ok_or_else(|| format!("neighbors: missing “{k}”"))
    };
    let u = |k: &str| v.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    let mut nodes = Vec::new();
    for n in v
        .get("nos")
        .and_then(|x| x.as_array())
        .ok_or("neighbors: missing “nos”")?
    {
        let kind = s(n, "tipo")?;
        nodes.push(Node {
            id: s(n, "id")?,
            name: explore::shown(&s(n, "nome")?),
            group: Group::of(&kind),
            kind,
            hop: n.get("salto").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            state: n
                .get("estado")
                .and_then(|x| x.as_str())
                .map(Status::from_key),
            confidence: n.get("confianca").and_then(|x| x.as_f64()),
            taint: strings(n.get("taint").unwrap_or(&serde_json::Value::Null)),
            degree: n.get("grau").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            scope: n
                .get("escopo")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_owned(),
        });
    }
    let mut edges = Vec::new();
    for e in v
        .get("arestas")
        .and_then(|x| x.as_array())
        .ok_or("neighbors: missing “arestas”")?
    {
        edges.push(RawEdge {
            id: s(e, "id")?,
            from: s(e, "de")?,
            to: s(e, "para")?,
            predicate: s(e, "predicado")?,
            label: e.get("rotulo").and_then(|x| x.as_str()).map(str::to_owned),
            state: Status::from_key(&s(e, "estado")?),
            confidence: e.get("confianca").and_then(|x| x.as_f64()).unwrap_or(0.0),
            taint: strings(e.get("taint").unwrap_or(&serde_json::Value::Null)),
        });
    }
    Ok(Hood {
        target: v
            .get("alvo")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_owned(),
        start: strings(v.get("inicio").ok_or("neighbors: missing “inicio”")?),
        hops: u("saltos") as u32,
        nodes,
        edges,
        total: u("total"),
        approx: v
            .get("total_aproximado")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        edges_cut: u("arestas_cortadas"),
        edges_unread: v
            .get("arestas_incompletas")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        next: v.get("proximo").and_then(|x| x.as_u64()),
        graph_total: u("total_nos"),
    })
}

/// Marks `hypotheses` % of the nodes and of the edges as hypotheses and `records` % as records, the same ones every
/// time (by a hash of their id); a hypothesis without a confidence gets 0,6. For the measurement of a graph with the
/// states a real one has (`KALANGO_MIND_GRAFO_ESTADOS`, docs/DESEMPENHO.md: the invented corpus's links are all
/// facts), never in the real app.
pub fn mark_states(hood: &mut Hood, hypotheses: u32, records: u32) {
    // FNV-1a: a share of 100 that stays the same from run to run
    let share = |id: &str| {
        let h = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        (h % 100) as u32
    };
    let pick = |id: &str| match share(id) {
        k if k < hypotheses => Some(Status::Hypothesis),
        k if k < hypotheses.saturating_add(records) => Some(Status::Record),
        _ => None,
    };
    for n in &mut hood.nodes {
        if let Some(st) = pick(&n.id) {
            if st == Status::Hypothesis && n.confidence.is_none() {
                n.confidence = Some(0.6);
            }
            n.state = Some(st);
        }
    }
    for e in &mut hood.edges {
        if let Some(st) = pick(&e.id) {
            if st == Status::Hypothesis {
                e.confidence = e.confidence.min(0.6);
            }
            e.state = st;
        }
    }
}

/// Adds another answer to `into`, up to `cap` nodes: a node already there stays as it is, a new one counts its hop
/// from `base`, and only the edges between nodes it has come along (once each). For the measurement of a graph
/// larger than one walk brings (`KALANGO_MIND_GRAFO_NOS`, docs/DESEMPENHO.md), never in the real app.
pub fn absorb(into: &mut Hood, more: Hood, base: u32, cap: usize) {
    let mut have: HashSet<String> = into.nodes.iter().map(|n| n.id.clone()).collect();
    for mut n in more.nodes {
        if into.nodes.len() >= cap {
            break;
        }
        if have.insert(n.id.clone()) {
            n.hop += base;
            into.nodes.push(n);
        }
    }
    let mut seen: HashSet<String> = into.edges.iter().map(|e| e.id.clone()).collect();
    into.edges.extend(
        more.edges.into_iter().filter(|e| {
            have.contains(&e.from) && have.contains(&e.to) && seen.insert(e.id.clone())
        }),
    );
    into.edges_cut += more.edges_cut;
    into.edges_unread |= more.edges_unread;
}

/// A request for more of the graph: `neighbors <target> --hops <hops> --offset <offset>`, merged around the node
/// `around`.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub around: String,
    pub target: String,
    pub hops: u32,
    pub offset: u64,
}

impl Ask {
    /// The page after `h`, when the service said there is one.
    fn after(h: &Hood) -> Option<Ask> {
        let offset = h.next?;
        let target = if h.target.is_empty() {
            h.start.first()?.clone()
        } else {
            h.target.clone()
        };
        Some(Ask {
            around: String::new(),
            target,
            hops: h.hops.max(1),
            offset,
        })
    }
}

/// The graph on screen: the focus's neighbourhood plus what the person expanded.
#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    by_id: HashMap<String, usize>,
    edge_ids: HashSet<String>,
    /// Edge indices per node.
    adjacent: Vec<Vec<usize>>,
    /// The start nodes (an entity; both ends of an assertion).
    pub focus: Vec<usize>,
    /// Nodes whose neighbours were asked for (the focus first): their neighbours show in full, the rest faded.
    pub expanded: HashSet<usize>,
    /// The next page of an expanded node's neighbourhood, when the service has more: the same walk (target and
    /// hops) from where the last page stopped.
    pub more: HashMap<usize, Ask>,
    /// Nodes the caller sees in the whole database.
    pub graph_total: u64,
    /// Edges the pages left out (the page's ceiling of edges).
    pub edges_cut: u64,
    /// A page whose walk the service's read ceiling stopped: links among its nodes may be missing.
    pub edges_unread: bool,
    /// The focus's walk: its hops, and the nodes in its whole neighbourhood (a floor when `around_approx`).
    pub hops: u32,
    pub around_total: u64,
    pub around_approx: bool,
}

impl Graph {
    pub fn new(h: Hood) -> Graph {
        let mut g = Graph {
            graph_total: h.graph_total,
            hops: h.hops.max(1),
            around_total: h.total,
            around_approx: h.approx,
            ..Graph::default()
        };
        let start = h.start.clone();
        let page = Ask::after(&h);
        g.add(h, 0);
        g.focus = start.iter().filter_map(|id| g.index(id)).collect();
        for &f in &g.focus.clone() {
            g.expanded.insert(f);
        }
        if let (Some(&f), Some(mut p)) = (g.focus.first(), page) {
            p.around = g.nodes[f].id.clone();
            g.more.insert(f, p);
        }
        g
    }

    /// What to ask for more around node `i`: its own neighbours the first time, then the next page of the walk that
    /// brought them (the focus's: the same target and hops as the first answer). None when there is no more.
    pub fn ask(&self, i: usize) -> Option<Ask> {
        let node = self.nodes.get(i)?;
        if !self.expanded.contains(&i) {
            return Some(Ask {
                around: node.id.clone(),
                target: node.id.clone(),
                hops: 1,
                offset: 0,
            });
        }
        self.more.get(&i).cloned()
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// Adds a page; a node already there keeps its place and takes the nearer hop. Returns the new nodes' indices.
    fn add(&mut self, h: Hood, base: u32) -> Vec<usize> {
        self.edges_cut += h.edges_cut;
        self.edges_unread |= h.edges_unread;
        let mut fresh = Vec::new();
        for mut n in h.nodes {
            let hop = base + n.hop;
            match self.by_id.get(&n.id) {
                Some(&i) => {
                    let old = &mut self.nodes[i];
                    old.hop = old.hop.min(hop);
                    old.degree = old.degree.max(n.degree);
                }
                None => {
                    n.hop = hop;
                    let i = self.nodes.len();
                    self.by_id.insert(n.id.clone(), i);
                    self.nodes.push(n);
                    self.adjacent.push(Vec::new());
                    fresh.push(i);
                }
            }
        }
        for e in h.edges {
            let (Some(from), Some(to)) = (self.index(&e.from), self.index(&e.to)) else {
                continue;
            };
            if from == to || !self.edge_ids.insert(e.id.clone()) {
                continue;
            }
            let k = self.edges.len();
            self.adjacent[from].push(k);
            self.adjacent[to].push(k);
            self.edges.push(Edge {
                id: e.id,
                from,
                to,
                predicate: e.predicate,
                label: e.label,
                state: e.state,
                confidence: e.confidence,
                taint: e.taint,
            });
        }
        fresh
    }

    /// The neighbourhood of node `around` (expanded by the person), or its next page. Returns the new nodes.
    pub fn merge(&mut self, h: Hood, around: usize) -> Vec<usize> {
        let base = self.nodes.get(around).map_or(0, |n| n.hop);
        let page = Ask::after(&h);
        let fresh = self.add(h, base);
        self.expanded.insert(around);
        match page {
            Some(mut p) => {
                p.around = self.nodes[around].id.clone();
                self.more.insert(around, p);
            }
            None => {
                self.more.remove(&around);
            }
        }
        fresh
    }

    /// The graph with only the nodes `keep` takes (the focus always stays) and the edges between them; the
    /// expansions and their next pages follow their nodes. Nodes and edges keep their order, so a page merged into
    /// `self` only appends to the filtered graph too.
    pub fn filtered(&self, keep: impl Fn(&Node) -> bool) -> Graph {
        let mut map = vec![None; self.nodes.len()];
        let mut g = Graph {
            graph_total: self.graph_total,
            edges_cut: self.edges_cut,
            edges_unread: self.edges_unread,
            hops: self.hops,
            around_total: self.around_total,
            around_approx: self.around_approx,
            ..Graph::default()
        };
        for (i, n) in self.nodes.iter().enumerate() {
            if self.focus.contains(&i) || keep(n) {
                map[i] = Some(g.nodes.len());
                g.by_id.insert(n.id.clone(), g.nodes.len());
                g.nodes.push(n.clone());
                g.adjacent.push(Vec::new());
            }
        }
        for e in &self.edges {
            let (Some(from), Some(to)) = (map[e.from], map[e.to]) else {
                continue;
            };
            let k = g.edges.len();
            g.adjacent[from].push(k);
            g.adjacent[to].push(k);
            g.edge_ids.insert(e.id.clone());
            g.edges.push(Edge {
                from,
                to,
                ..e.clone()
            });
        }
        g.focus = self.focus.iter().filter_map(|&f| map[f]).collect();
        g.expanded = self.expanded.iter().filter_map(|&i| map[i]).collect();
        g.more = self
            .more
            .iter()
            .filter_map(|(&i, a)| Some((map[i]?, a.clone())))
            .collect();
        g
    }

    pub fn edges_of(&self, i: usize) -> &[usize] {
        self.adjacent.get(i).map_or(&[], Vec::as_slice)
    }

    pub fn other(&self, e: usize, i: usize) -> usize {
        let e = &self.edges[e];
        if e.from == i {
            e.to
        } else {
            e.from
        }
    }

    /// Shown in full: a focus node or a neighbour of a node the person expanded. The rest is context, faded.
    pub fn is_near(&self, i: usize) -> bool {
        self.focus.contains(&i)
            || self
                .edges_of(i)
                .iter()
                .any(|&e| self.expanded.contains(&self.other(e, i)))
    }

    /// The ids of the nodes shown in full.
    pub fn near_ids(&self) -> HashSet<&str> {
        (0..self.nodes.len())
            .filter(|&i| self.is_near(i))
            .map(|i| self.nodes[i].id.as_str())
            .collect()
    }

    /// How many nodes show in full (the design's "8" of "8 de 1 284 nós").
    pub fn near_count(&self) -> usize {
        (0..self.nodes.len()).filter(|&i| self.is_near(i)).count()
    }

    /// The edges drawn in the accent: those touching a focus node or the selected one.
    pub fn emphasized(&self, e: usize, selected: Option<usize>) -> bool {
        let ed = &self.edges[e];
        self.focus.contains(&ed.from)
            || self.focus.contains(&ed.to)
            || selected.is_some_and(|s| ed.from == s || ed.to == s)
    }

    /// The neighbours of `i` for the list that stands in for the canvas: `(edge, other node)`, the strongest first.
    pub fn neighbours(&self, i: usize) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = self
            .edges_of(i)
            .iter()
            .map(|&e| (e, self.other(e, i)))
            .collect();
        v.sort_by(|a, b| {
            let (ea, eb) = (&self.edges[a.0], &self.edges[b.0]);
            rank(&eb.state)
                .cmp(&rank(&ea.state))
                .then(eb.confidence.total_cmp(&ea.confidence))
                .then(self.nodes[a.1].name.cmp(&self.nodes[b.1].name))
        });
        v
    }
}

/// The order of the states for "the strongest first" (the service's own).
pub fn rank(s: &Status) -> u8 {
    match s {
        Status::Confirmed => 3,
        Status::Fact => 2,
        Status::Hypothesis => 1,
        _ => 0,
    }
}

// ---- geometry

pub type P = (f64, f64);

/// A rectangle in world or screen units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn around(c: P, size: P) -> Rect {
        Rect {
            x: c.0 - size.0 / 2.0,
            y: c.1 - size.1 / 2.0,
            w: size.0,
            h: size.1,
        }
    }
    pub fn contains(&self, p: P) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
    /// The rectangle grown by `d` on every side.
    pub fn grown(&self, d: f64) -> Rect {
        Rect {
            x: self.x - d,
            y: self.y - d,
            w: self.w + 2.0 * d,
            h: self.h + 2.0 * d,
        }
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// The rectangle around every node (world units), or None for an empty graph.
pub fn bounds(pos: &[P], sizes: &[P]) -> Option<Rect> {
    pos.iter()
        .zip(sizes)
        .map(|(p, s)| Rect::around(*p, *s))
        .reduce(|a, b| a.union(&b))
}

/// What the screen shows of the world: `screen = world × zoom + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f64,
    pub ox: f64,
    pub oy: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            zoom: 1.0,
            ox: 0.0,
            oy: 0.0,
        }
    }
}

impl Camera {
    pub const MIN_ZOOM: f64 = 0.15;
    pub const MAX_ZOOM: f64 = 2.5;
    /// The zoom buttons' step.
    pub const STEP: f64 = 1.25;

    pub fn to_screen(self, p: P) -> P {
        (p.0 * self.zoom + self.ox, p.1 * self.zoom + self.oy)
    }
    pub fn to_world(self, s: P) -> P {
        ((s.0 - self.ox) / self.zoom, (s.1 - self.oy) / self.zoom)
    }
    pub fn rect_to_screen(&self, r: &Rect) -> Rect {
        let (x, y) = self.to_screen((r.x, r.y));
        Rect {
            x,
            y,
            w: r.w * self.zoom,
            h: r.h * self.zoom,
        }
    }

    /// The whole of `world` inside `view` (screen units), centred, never closer than 1:1 (a small graph stays at
    /// its drawn size instead of growing).
    pub fn fit(world: &Rect, view: &Rect) -> Camera {
        let zoom = if world.w <= 0.0 || world.h <= 0.0 {
            1.0
        } else {
            (view.w / world.w)
                .min(view.h / world.h)
                .clamp(Self::MIN_ZOOM, 1.0)
        };
        let cx = world.x + world.w / 2.0;
        let cy = world.y + world.h / 2.0;
        Camera {
            zoom,
            ox: view.x + view.w / 2.0 - cx * zoom,
            oy: view.y + view.h / 2.0 - cy * zoom,
        }
    }

    /// Zooms by `factor`, keeping the world point under `at` (screen) where it is.
    pub fn zoom_at(&mut self, factor: f64, at: P) {
        let w = self.to_world(at);
        self.zoom = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.ox = at.0 - w.0 * self.zoom;
        self.oy = at.1 - w.1 * self.zoom;
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.ox += dx;
        self.oy += dy;
    }

    /// The part of the world the screen `view` shows.
    pub fn visible(&self, view: &Rect) -> Rect {
        let (x, y) = self.to_world((view.x, view.y));
        Rect {
            x,
            y,
            w: view.w / self.zoom,
            h: view.h / self.zoom,
        }
    }

    /// A step between two cameras (`t` from 0 to 1), for the eased moves of the zoom buttons and of "fit".
    pub fn lerp(&self, to: &Camera, t: f64) -> Camera {
        let t = t.clamp(0.0, 1.0);
        Camera {
            zoom: self.zoom + (to.zoom - self.zoom) * t,
            ox: self.ox + (to.ox - self.ox) * t,
            oy: self.oy + (to.oy - self.oy) * t,
        }
    }
}

/// The edge's curve: a quadratic from one centre to the other, bent to one side by `bend` × 12 % of its length (the
/// design's gentle arcs; [`pair_bends`] gives each edge of a pair its own side). Returns `(start, control, end)`.
pub fn curve(a: P, b: P, bend: f64) -> (P, P, P) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return (a, a, b);
    }
    let bend = 0.12 * len * bend;
    let (nx, ny) = (-dy / len, dx / len);
    let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    (a, (mid.0 + nx * bend, mid.1 + ny * bend), b)
}

/// How much, and to which side, each edge bends (for [`curve`]): the edges between the same two nodes, in either
/// direction, take turns on the two sides of the line between them (+1, −1, +2, −2…), measured from the node that
/// comes first, so A → B and B → A never fall on one line.
pub fn pair_bends(edges: &[Edge]) -> Vec<f64> {
    let mut seen: HashMap<(usize, usize), usize> = HashMap::new();
    edges
        .iter()
        .map(|e| {
            let key = (e.from.min(e.to), e.from.max(e.to));
            let k = seen.entry(key).or_insert(0);
            let slot = *k;
            *k += 1;
            let side = if slot.is_multiple_of(2) { 1.0 } else { -1.0 };
            let m = (slot / 2 + 1) as f64 * side;
            // the side is the pair's, from its first node: going the other way flips the curve's own normal
            if e.from <= e.to {
                m
            } else {
                -m
            }
        })
        .collect()
}

/// The edges between the same two nodes (either direction) whose words are the same as an earlier edge's: only the
/// first one carries the label (one "liga a" for A → B and B → A, not two stacked). `order` is the order labels are
/// given out (the most important first).
pub fn twin_words(edges: &[Edge], order: &[usize]) -> HashSet<usize> {
    let mut first: HashSet<(usize, usize, String)> = HashSet::new();
    let mut twins = HashSet::new();
    for &e in order {
        let Some(ed) = edges.get(e) else { continue };
        let key = (ed.from.min(ed.to), ed.from.max(ed.to), ed.words());
        if !first.insert(key) {
            twins.insert(e);
        }
    }
    twins
}

/// The point halfway along a quadratic (where the edge's label sits).
pub fn curve_mid(c: &(P, P, P)) -> P {
    let ((ax, ay), (cx, cy), (bx, by)) = *c;
    (
        0.25 * ax + 0.5 * cx + 0.25 * bx,
        0.25 * ay + 0.5 * cy + 0.25 * by,
    )
}

/// The point at `t` (0 to 1) along a quadratic.
pub fn curve_at(c: &(P, P, P), t: f64) -> P {
    let ((ax, ay), (cx, cy), (bx, by)) = *c;
    let u = 1.0 - t;
    (
        u * u * ax + 2.0 * u * t * cx + t * t * bx,
        u * u * ay + 2.0 * u * t * cy + t * t * by,
    )
}

/// The longest trace that ties a step's word set beside its edge to it (local units; TELAS §11: on its edge or up
/// to 40 px from it).
pub const MAX_TRACE: f64 = 40.0;

/// Where a label that must show (a step of the "Why" path) sits: on its edge, halfway when that is clear, else
/// farther along it, else right beside it (across the edge, either side, its box just clear of the line). `covers`
/// says how much a label's rectangle would cover (0: nothing); with no clear place, the one that covers least,
/// on the edge first. `far` (a step's word, tied to its edge by a trace when beside it) also tries one more label's
/// depth away, never more than [`MAX_TRACE`] from the line, and two more points along it, and would rather its
/// trace's dot on the line were clear too. Also the point of the edge the label belongs to (itself when on the
/// edge) and what it covers there.
pub fn label_place(
    c: &(P, P, P),
    size: P,
    far: bool,
    covers: impl Fn(&Rect) -> u32,
) -> (P, P, u32) {
    label_place_apart(c, size, far, &covers, &covers)
}

/// [`label_place`], with what the trace's dot would cover said apart (`dot_covers`): a dot must keep clear of more
/// than the label does (the picked node's ring, drawn round it).
pub fn label_place_apart(
    c: &(P, P, P),
    size: P,
    far: bool,
    covers: impl Fn(&Rect) -> u32,
    dot_covers: impl Fn(&Rect) -> u32,
) -> (P, P, u32) {
    let (a, b) = (c.0, c.2);
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1e-6);
    let (nx, ny) = (-(b.1 - a.1) / len, (b.0 - a.0) / len);
    // across the edge: far enough that the label's own box clears the line whatever its slope, and no farther
    let reach = (size.0 * nx.abs() + size.1 * ny.abs()) / 2.0 + 4.0;
    let along = [0.5, 0.42, 0.58, 0.34, 0.66, 0.26, 0.74].map(|t| curve_at(c, t));
    // right beside it first, then one more label's depth away (a line ties it to its edge)
    let depths: &[f64] = if far {
        &[1.0, -1.0, 2.0, -2.0]
    } else {
        &[1.0, -1.0]
    };
    let ts: &[f64] = if far {
        &[0.5, 0.38, 0.62, 0.26, 0.74]
    } else {
        &[0.5, 0.38, 0.62]
    };
    let across = depths.iter().flat_map(|&k: &f64| {
        ts.iter().map(move |&t| {
            let p = curve_at(c, t);
            let d = reach * k + (k.abs() - 1.0) * 4.0 * k.signum();
            (p, (p.0 + nx * d, p.1 + ny * d))
        })
    });
    // the best so far: what its label covers, then what its trace's dot covers
    let mut best: Option<((u32, u32), P, P)> = None;
    let trace = |on: P, r: &Rect| {
        let end = (on.0.clamp(r.x, r.x + r.w), on.1.clamp(r.y, r.y + r.h));
        (end.0 - on.0).hypot(end.1 - on.1)
    };
    let dot_at = |on: P| dot_covers(&Rect::around(on, (7.0, 7.0)));
    for (on, at) in along.into_iter().map(|p| (p, p)).chain(across) {
        let r = Rect::around(at, size);
        let beside = far && on != at;
        if beside && trace(on, &r) > MAX_TRACE {
            continue;
        }
        let cost = covers(&r);
        // the design's dot is 7 px: under a node or a word it does not show where the word belongs. Covered there,
        // it slides along the edge to the middle of a clear stretch the trace still reaches
        let (on, dot) = if beside {
            match dot_at(on) {
                0 => (on, 0),
                n => clear_dot(c, on, |p| {
                    dot_at(p) == 0 && (4.0..=MAX_TRACE).contains(&trace(p, &r))
                })
                .map_or((on, n), |p| (p, 0)),
            }
        } else {
            (on, 0)
        };
        if cost == 0 && dot == 0 {
            return (at, on, 0);
        }
        if best.is_none_or(|(c, _, _)| (cost, dot) < c) {
            best = Some(((cost, dot), at, on));
        }
    }
    let mid = curve_mid(c);
    best.map_or((mid, mid, 0), |((cost, _), at, on)| (at, on, cost))
}

/// A point of curve `c` for a step's trace dot when the one at `on` is covered: among the points along it (every 1 %
/// of the way) where `fits` (the dot clear, the trace within reach of its word), the one deepest into its clear
/// stretch (the middle of the line between two nodes), the nearest to `on` of those; `None` when no point fits.
fn clear_dot(c: &(P, P, P), on: P, fits: impl Fn(P) -> bool) -> Option<P> {
    let pts: Vec<P> = (2..=98)
        .map(|i| curve_at(c, f64::from(i) / 100.0))
        .collect();
    let ok: Vec<bool> = pts.iter().map(|p| fits(*p)).collect();
    let mut best: Option<(usize, f64, P)> = None;
    let mut i = 0;
    while i < ok.len() {
        if !ok[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < ok.len() && ok[i] {
            i += 1;
        }
        for (j, p) in pts.iter().enumerate().take(i).skip(start) {
            let depth = (j - start).min(i - 1 - j);
            let near = (p.0 - on.0).hypot(p.1 - on.1);
            if best.is_none_or(|(d, n, _)| depth > d || (depth == d && near < n)) {
                best = Some((depth, near, *p));
            }
        }
    }
    best.map(|(_, _, p)| p)
}

/// The share of `r` (0 to 1) under `covers` (each counted alone: the covers do not overlap each other).
pub fn covered_share(r: &Rect, covers: &[Rect]) -> f64 {
    let area = r.w * r.h;
    if area <= 0.0 {
        return 0.0;
    }
    let under: f64 = covers
        .iter()
        .map(|c| {
            let w = (r.x + r.w).min(c.x + c.w) - r.x.max(c.x);
            let h = (r.y + r.h).min(c.y + c.h) - r.y.max(c.y);
            w.max(0.0) * h.max(0.0)
        })
        .sum();
    (under / area).min(1.0)
}

/// `area` less the tall panels over its sides (the neighbour list): what stays in view of a node brought to it.
/// Short covers (buttons, the focus bar) do not shrink it; a panel that would leave too little is ignored.
pub fn free_area(area: Rect, covers: &[Rect]) -> Rect {
    let mut out = area;
    for c in covers
        .iter()
        .filter(|c| c.h >= area.h * 0.6 && c.intersects(&area))
    {
        let (left, right) = (out.x, out.x + out.w);
        let (l, r) = if c.x + c.w / 2.0 > area.x + area.w / 2.0 {
            (left, right.min(c.x - 8.0))
        } else {
            (left.max(c.x + c.w + 8.0), right)
        };
        if r - l >= 120.0 {
            out.x = l;
            out.w = r - l;
        }
    }
    out
}

/// The nodes from the top of the drawing down: the selected one, then by layer (the higher drawn later, over the
/// lower) and, in a layer, the last drawn first.
pub fn top_down(n: usize, selected: Option<usize>, layer: impl Fn(usize) -> u8) -> Vec<usize> {
    let mut rest: Vec<usize> = (0..n).filter(|&i| Some(i) != selected).collect();
    rest.sort_by_key(|&i| std::cmp::Reverse((layer(i), i)));
    selected
        .filter(|&s| s < n)
        .into_iter()
        .chain(rest)
        .collect()
}

/// The node under `p` (world units): the first of `order` (the drawing's order from the top) whose rect holds it.
pub fn hit_first(rects: &[Rect], order: impl IntoIterator<Item = usize>, p: P) -> Option<usize> {
    order
        .into_iter()
        .find(|&i| rects.get(i).is_some_and(|r| r.contains(p)))
}

/// What an expansion changed on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brought {
    /// New nodes or edges, or nodes of the context now shown in full.
    Something,
    /// The walk brought something, but the filters hide all of it.
    Hidden,
    /// Nothing: the neighbours were already on screen, in full.
    Nothing,
}

/// What an expansion changed: `before` and `after` are the graph shown (after the filters), `grew` whether the
/// whole graph got nodes or edges. A neighbour's neighbours often came with the first walk as faded context, so
/// the same nodes now shown in full are news too.
pub fn brought(before: &Graph, after: &Graph, grew: bool) -> Brought {
    if before.nodes.len() != after.nodes.len()
        || before.edges.len() != after.edges.len()
        || before.near_ids() != after.near_ids()
    {
        Brought::Something
    } else if grew {
        Brought::Hidden
    } else {
        Brought::Nothing
    }
}

/// The radius of the minimap's dots for `n` nodes over `area` (the part of the minimap the graph takes): 2 px for a
/// neighbourhood the design's size, smaller as the nodes grow (they cover at most about 8 % of it), never under
/// 0,6 px.
pub fn minimap_dot(n: usize, area: &Rect) -> f64 {
    let n = n.max(1) as f64;
    (0.08 * area.w * area.h / (n * std::f64::consts::PI))
        .sqrt()
        .clamp(0.6, 2.0)
}

/// The nearest node in the direction of an arrow key (`dir` is a unit vector): the nodes within 45° of it first
/// (so "right" never climbs to a node more above than to the right), the distance across the direction counting
/// twice; a node only ahead of `from`, outside that cone, when the cone is empty (the key still moves).
pub fn step_towards(
    pos: &[P],
    from: usize,
    dir: P,
    visible: &dyn Fn(usize) -> bool,
) -> Option<usize> {
    let o = pos.get(from)?;
    let ahead: Vec<(usize, f64, bool)> = (0..pos.len())
        .filter(|&i| i != from && visible(i))
        .filter_map(|i| {
            let (dx, dy) = (pos[i].0 - o.0, pos[i].1 - o.1);
            let along = dx * dir.0 + dy * dir.1;
            let across = (dx * dir.1 - dy * dir.0).abs();
            (along > 1.0).then_some((i, along + 2.0 * across, across <= along))
        })
        .collect();
    let best = |in_cone: bool| {
        ahead
            .iter()
            .filter(|a| a.2 || !in_cone)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|a| a.0)
    };
    best(true).or_else(|| best(false))
}

// ---- layout

/// The force layout's limits: it stops at [`MAX_ITERATIONS`] or when nothing moves more than [`SETTLED`] px.
pub const MAX_ITERATIONS: usize = 300;
pub const SETTLED: f64 = 0.4;
/// From this many nodes the repulsion is Barnes-Hut (a quadtree, θ = [`THETA`]) instead of every pair.
pub const BARNES_HUT_FROM: usize = 300;
pub const THETA: f64 = 0.9;
/// Room kept between two nodes (px at zoom 1).
const GAP: P = (18.0, 14.0);

/// Starting places: kept ones stay; the focus at the centre (several side by side); the first ring around it, the
/// strongest first from the top, clockwise; a farther node out from its nearer neighbour. Deterministic: the same
/// graph always starts the same (the captures and the tests rely on it).
/// The rings are `spread` times as wide as the design's (a narrow canvas: see [`spread_for`]).
pub fn seed(g: &Graph, sizes: &[P], kept: &HashMap<String, P>, spread: f64) -> Vec<P> {
    let n = g.nodes.len();
    let mut pos: Vec<Option<P>> = g.nodes.iter().map(|x| kept.get(&x.id).copied()).collect();
    let focus: Vec<usize> = g
        .focus
        .iter()
        .copied()
        .filter(|&f| pos[f].is_none())
        .collect();
    if !focus.is_empty() {
        let apart = 160.0 * spread;
        let width: f64 = focus.iter().map(|&f| sizes[f].0 + apart).sum::<f64>() - apart;
        let mut x = -width / 2.0;
        for &f in &focus {
            pos[f] = Some((x + sizes[f].0 / 2.0, 0.0));
            x += sizes[f].0 + apart;
        }
    }
    // rings by hop, each node out from the nearer node that reached it
    let max_hop = g.nodes.iter().map(|x| x.hop).max().unwrap_or(0);
    for hop in 1..=max_hop {
        let layer: Vec<usize> = (0..n)
            .filter(|&i| pos[i].is_none() && g.nodes[i].hop == hop)
            .collect();
        if layer.is_empty() {
            continue;
        }
        // group the layer by parent (a placed neighbour with a smaller hop, the strongest edge first)
        let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        let mut order: Vec<Option<usize>> = Vec::new();
        for &i in &layer {
            let parent = g
                .neighbours(i)
                .into_iter()
                .map(|(_, o)| o)
                .find(|&o| pos[o].is_some() && g.nodes[o].hop < hop);
            if !children.contains_key(&parent) {
                order.push(parent);
            }
            children.entry(parent).or_default().push(i);
        }
        for parent in order {
            let kids = &children[&parent];
            let centre = parent.and_then(|p| pos[p]).unwrap_or((0.0, 0.0));
            let out = if centre.0.abs() + centre.1.abs() < 1e-6 {
                None
            } else {
                let l = (centre.0 * centre.0 + centre.1 * centre.1).sqrt();
                Some((centre.0 / l, centre.1 / l))
            };
            let room: f64 = kids.iter().map(|&k| sizes[k].0 * 0.6 + 40.0).sum();
            let radius =
                (room / std::f64::consts::TAU).max(if hop == 1 { 240.0 } else { 190.0 }) * spread;
            let count = kids.len() as f64;
            for (j, &k) in kids.iter().enumerate() {
                let angle = match out {
                    // around the centre, from the top, clockwise
                    None => -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * j as f64 / count,
                    // a fan pointing away from the centre, ±60°
                    Some((ux, uy)) => {
                        let base = uy.atan2(ux);
                        let spread = (std::f64::consts::PI * 2.0 / 3.0).min(0.5 * count);
                        if count <= 1.0 {
                            base
                        } else {
                            base - spread / 2.0 + spread * j as f64 / (count - 1.0)
                        }
                    }
                };
                pos[k] = Some((
                    centre.0 + radius * angle.cos(),
                    centre.1 + radius * angle.sin(),
                ));
            }
        }
    }
    // anything not reached (a node whose hop is unknown): a spiral far out, in index order
    let mut spare = 0.0f64;
    pos.into_iter()
        .map(|p| {
            p.unwrap_or_else(|| {
                spare += 1.0;
                let a = spare * 2.4;
                let r = 420.0 + 30.0 * spare;
                (r * a.cos(), r * a.sin())
            })
        })
        .collect()
}

/// How far apart a canvas `w` × `h` lays the nodes: the design's distances on its 902 × 827 canvas, closer on a
/// narrower one (down to 0,55: a 458 px canvas), so a neighbourhood still fits at a zoom that reads. The nodes keep
/// their size and never overlap (the layout pushes overlaps apart at any spread).
pub fn spread_for(w: f64, h: f64) -> f64 {
    if w <= 0.0 || h <= 0.0 {
        return 1.0;
    }
    (w.min(h * 1.1) / 800.0).clamp(0.55, 1.0)
}

/// The force layout of one graph, run step by step on a worker thread.
pub struct Layout {
    pub pos: Vec<P>,
    sizes: Vec<P>,
    springs: Vec<(usize, usize, f64)>,
    /// The pairs' push (smaller with a smaller spread, so the springs' rest lengths hold).
    repulsion: f64,
    pinned: Vec<bool>,
    pub iteration: usize,
    pub cap: usize,
    /// The largest move of the last step (px).
    pub moved: f64,
}

impl Layout {
    /// `pinned` nodes never move (the focus, and a node the person dropped by hand).
    pub fn new(
        pos: Vec<P>,
        sizes: Vec<P>,
        edges: &[(usize, usize)],
        pinned: Vec<bool>,
        cap: usize,
    ) -> Layout {
        let springs = edges
            .iter()
            .filter(|(a, b)| a != b && *a < pos.len() && *b < pos.len())
            .map(|&(a, b)| (a, b, 170.0 + (sizes[a].0 + sizes[b].0) / 6.0))
            .collect();
        Layout {
            pos,
            sizes,
            springs,
            repulsion: 90_000.0,
            pinned,
            iteration: 0,
            cap: cap.min(MAX_ITERATIONS),
            moved: f64::INFINITY,
        }
    }

    /// The nodes `spread` times as far apart as the design's (see [`spread_for`]).
    pub fn with_spread(mut self, spread: f64) -> Layout {
        for s in &mut self.springs {
            s.2 *= spread;
        }
        self.repulsion *= spread * spread;
        self
    }

    pub fn done(&self) -> bool {
        self.iteration >= self.cap || self.moved < SETTLED
    }

    /// Node `i` put at `at` by the person while the layout runs: it stays there, and the rest settles around it.
    pub fn hold(&mut self, i: usize, at: P) {
        if i < self.pos.len() && at.0.is_finite() && at.1.is_finite() {
            self.pos[i] = at;
            if let Some(p) = self.pinned.get_mut(i) {
                *p = true;
            }
        }
    }

    /// One step: repulsion (every pair, or Barnes-Hut from [`BARNES_HUT_FROM`] nodes), springs on the edges, a weak
    /// pull to the centre, then the overlaps pushed apart. The step shrinks as the iterations go (cooling).
    pub fn step(&mut self) {
        let n = self.pos.len();
        if n == 0 {
            self.moved = 0.0;
            self.iteration = self.cap;
            return;
        }
        let mut force = vec![(0.0f64, 0.0f64); n];
        let repulsion = self.repulsion;
        if n >= BARNES_HUT_FROM {
            let tree = QuadTree::build(&self.pos);
            for (i, f) in force.iter_mut().enumerate() {
                let (fx, fy) = tree.force(&self.pos, i, repulsion);
                f.0 += fx;
                f.1 += fy;
            }
        } else {
            for i in 0..n {
                for j in (i + 1)..n {
                    let (dx, dy) = delta(self.pos[i], self.pos[j], i, j);
                    let d2 = (dx * dx + dy * dy).max(100.0);
                    let k = repulsion / d2;
                    let d = d2.sqrt();
                    let (fx, fy) = (dx / d * k, dy / d * k);
                    force[i].0 += fx;
                    force[i].1 += fy;
                    force[j].0 -= fx;
                    force[j].1 -= fy;
                }
            }
        }
        for &(a, b, rest) in &self.springs {
            let (dx, dy) = delta(self.pos[b], self.pos[a], b, a);
            let d = (dx * dx + dy * dy).sqrt().max(1.0);
            let k = 0.06 * (d - rest);
            let (fx, fy) = (dx / d * k, dy / d * k);
            force[a].0 += fx;
            force[a].1 += fy;
            force[b].0 -= fx;
            force[b].1 -= fy;
        }
        for (i, f) in force.iter_mut().enumerate() {
            f.0 -= 0.004 * self.pos[i].0;
            f.1 -= 0.004 * self.pos[i].1;
        }
        let heat = 36.0 * (1.0 - self.iteration as f64 / self.cap.max(1) as f64) + 1.0;
        let mut moved: f64 = 0.0;
        for (i, &(fx, fy)) in force.iter().enumerate() {
            if self.pinned.get(i).copied().unwrap_or(false) {
                continue;
            }
            let l = (fx * fx + fy * fy).sqrt();
            if l < 1e-9 {
                continue;
            }
            let s = l.min(heat);
            self.pos[i].0 += fx / l * s;
            self.pos[i].1 += fy / l * s;
            moved = moved.max(s);
        }
        moved = moved.max(self.separate());
        self.moved = moved;
        self.iteration += 1;
    }

    /// Pushes overlapping nodes apart along the axis where they overlap least, on a grid so it is not every pair.
    fn separate(&mut self) -> f64 {
        let n = self.pos.len();
        let cell = self
            .sizes
            .iter()
            .map(|s| s.0.max(s.1))
            .fold(40.0f64, f64::max)
            + GAP.0;
        let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for i in 0..n {
            let k = (
                (self.pos[i].0 / cell).floor() as i64,
                (self.pos[i].1 / cell).floor() as i64,
            );
            grid.entry(k).or_default().push(i);
        }
        let mut moved: f64 = 0.0;
        for i in 0..n {
            let k = (
                (self.pos[i].0 / cell).floor() as i64,
                (self.pos[i].1 / cell).floor() as i64,
            );
            for gx in -1..=1 {
                for gy in -1..=1 {
                    let Some(list) = grid.get(&(k.0 + gx, k.1 + gy)) else {
                        continue;
                    };
                    for &j in list {
                        if j <= i {
                            continue;
                        }
                        let (dx, dy) = delta(self.pos[i], self.pos[j], i, j);
                        let ox = (self.sizes[i].0 + self.sizes[j].0) / 2.0 + GAP.0 - dx.abs();
                        let oy = (self.sizes[i].1 + self.sizes[j].1) / 2.0 + GAP.1 - dy.abs();
                        if ox <= 0.0 || oy <= 0.0 {
                            continue;
                        }
                        let (pi, pj) = (
                            self.pinned.get(i).copied().unwrap_or(false),
                            self.pinned.get(j).copied().unwrap_or(false),
                        );
                        if pi && pj {
                            continue;
                        }
                        let (sx, sy) = if ox < oy {
                            (ox * dx.signum(), 0.0)
                        } else {
                            (0.0, oy * dy.signum())
                        };
                        let (wi, wj) = match (pi, pj) {
                            (true, _) => (0.0, 1.0),
                            (_, true) => (1.0, 0.0),
                            _ => (0.5, 0.5),
                        };
                        self.pos[i].0 += sx * wi;
                        self.pos[i].1 += sy * wi;
                        self.pos[j].0 -= sx * wj;
                        self.pos[j].1 -= sy * wj;
                        moved = moved.max(sx.abs().max(sy.abs()) * 0.5);
                    }
                }
            }
        }
        moved
    }
}

/// `a − b`, never zero: two nodes on the same spot are pulled apart along a direction that depends on their indices.
fn delta(a: P, b: P, i: usize, j: usize) -> P {
    let (dx, dy) = (a.0 - b.0, a.1 - b.1);
    if dx.abs() + dy.abs() > 1e-6 {
        (dx, dy)
    } else {
        let t = (i * 7 + j * 13) as f64;
        (t.cos(), t.sin())
    }
}

/// The Barnes-Hut quadtree: far groups of nodes push as one mass at their centre.
struct QuadTree {
    cells: Vec<Cell>,
}

struct Cell {
    x: f64,
    y: f64,
    size: f64,
    mass: f64,
    cx: f64,
    cy: f64,
    children: [usize; 4],
    /// A leaf's single node (usize::MAX when empty or inner).
    node: usize,
}

const NONE: usize = usize::MAX;

impl QuadTree {
    fn build(pos: &[P]) -> QuadTree {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in pos {
            x0 = x0.min(p.0);
            y0 = y0.min(p.1);
            x1 = x1.max(p.0);
            y1 = y1.max(p.1);
        }
        let size = (x1 - x0).max(y1 - y0).max(1.0) + 1.0;
        let mut t = QuadTree {
            cells: vec![Cell::new(x0, y0, size)],
        };
        for (i, p) in pos.iter().enumerate() {
            t.insert(0, i, *p, pos, 0);
        }
        t.place_leaves(pos);
        t.sum();
        t
    }

    fn insert(&mut self, c: usize, i: usize, p: P, pos: &[P], depth: usize) {
        let cell = &self.cells[c];
        if cell.children == [NONE; 4] && cell.node == NONE && cell.mass == 0.0 {
            let cell = &mut self.cells[c];
            cell.node = i;
            cell.mass = 1.0;
            return;
        }
        if depth > 40 {
            // the same spot many times over: keep them in this leaf as one mass
            self.cells[c].mass += 1.0;
            return;
        }
        if self.cells[c].children == [NONE; 4] {
            let (x, y, half) = (self.cells[c].x, self.cells[c].y, self.cells[c].size / 2.0);
            for q in 0..4 {
                let k = self.cells.len();
                self.cells.push(Cell::new(
                    x + if q & 1 == 1 { half } else { 0.0 },
                    y + if q & 2 == 2 { half } else { 0.0 },
                    half,
                ));
                self.cells[c].children[q] = k;
            }
            let old = self.cells[c].node;
            self.cells[c].node = NONE;
            self.cells[c].mass = 0.0;
            if old != NONE {
                let q = self.quadrant(c, pos[old]);
                self.insert(self.cells[c].children[q], old, pos[old], pos, depth + 1);
            }
        }
        let q = self.quadrant(c, p);
        self.insert(self.cells[c].children[q], i, p, pos, depth + 1);
    }

    fn quadrant(&self, c: usize, p: P) -> usize {
        let cell = &self.cells[c];
        let half = cell.size / 2.0;
        usize::from(p.0 >= cell.x + half) | (usize::from(p.1 >= cell.y + half) << 1)
    }

    /// Masses and centres from the leaves up (iterative order: children always come after their parent).
    fn sum(&mut self) {
        for c in (0..self.cells.len()).rev() {
            if self.cells[c].children != [NONE; 4] {
                let (mut m, mut sx, mut sy) = (0.0, 0.0, 0.0);
                for q in 0..4 {
                    let k = self.cells[c].children[q];
                    m += self.cells[k].mass;
                    sx += self.cells[k].cx * self.cells[k].mass;
                    sy += self.cells[k].cy * self.cells[k].mass;
                }
                let cell = &mut self.cells[c];
                cell.mass = m;
                if m > 0.0 {
                    cell.cx = sx / m;
                    cell.cy = sy / m;
                }
            }
        }
    }

    fn force(&self, pos: &[P], i: usize, k: f64) -> P {
        let p = pos[i];
        let mut f = (0.0, 0.0);
        let mut stack = vec![0usize];
        while let Some(c) = stack.pop() {
            let cell = &self.cells[c];
            if cell.mass == 0.0 || cell.node == i && cell.children == [NONE; 4] {
                continue;
            }
            let (dx, dy) = (p.0 - cell.cx, p.1 - cell.cy);
            let d2 = (dx * dx + dy * dy).max(100.0);
            let leaf = cell.children == [NONE; 4];
            if leaf || cell.size * cell.size / d2 < THETA * THETA {
                let d = d2.sqrt();
                let (ux, uy) = if dx.abs() + dy.abs() < 1e-6 {
                    let t = i as f64;
                    (t.cos(), t.sin())
                } else {
                    (dx / d, dy / d)
                };
                let m = k * cell.mass / d2;
                f.0 += ux * m;
                f.1 += uy * m;
            } else {
                stack.extend(cell.children);
            }
        }
        f
    }
}

impl Cell {
    fn new(x: f64, y: f64, size: f64) -> Cell {
        Cell {
            x,
            y,
            size,
            mass: 0.0,
            cx: 0.0,
            cy: 0.0,
            children: [NONE; 4],
            node: NONE,
        }
    }
}

impl QuadTree {
    /// Leaves carry their node's position as their centre.
    fn place_leaves(&mut self, pos: &[P]) {
        for c in &mut self.cells {
            if c.node != NONE {
                c.cx = pos[c.node].0;
                c.cy = pos[c.node].1;
            }
        }
    }
}

/// Runs a layout to the end on the calling thread (the worker's): `frame` gets the positions every `every` steps
/// and at the end (`last`), with the steps taken so far, and returns false to stop (a newer layout replaced this
/// one). Returns the steps taken.
pub fn run(
    layout: &mut Layout,
    every: usize,
    alive: impl Fn() -> bool,
    mut before: impl FnMut(&mut Layout),
    mut frame: impl FnMut(&[P], bool, usize) -> bool,
) -> usize {
    while !layout.done() {
        // a newer layout (or a closed graph) stops this one at the next step, frames or not
        if !alive() {
            return layout.iteration;
        }
        // what the person did meanwhile (a node dragged) reaches the layout before each step
        before(layout);
        layout.step();
        if layout.iteration.is_multiple_of(every.max(1))
            && !layout.done()
            && !frame(&layout.pos, false, layout.iteration)
        {
            return layout.iteration;
        }
    }
    frame(&layout.pos, true, layout.iteration);
    layout.iteration
}

// ---- the "Why" page's path

/// What one step of the "Why" page points at in the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepTarget {
    /// The belief's own edge (an excerpt of a note, the note it was read from).
    Belief,
    /// Another assertion the belief derives from (an edge, when both its ends are entities).
    Edge(String),
    /// An entity the belief derives from.
    Node(String),
}

/// The highlighted path: each edge with the numbers of the steps that lead through it, and the nodes on it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WhyPath {
    pub edges: HashMap<usize, Vec<usize>>,
    pub nodes: HashSet<usize>,
}

/// Lays the page's steps (numbered from 1, in the page's order) on the graph: the belief's edge, the edges of the
/// assertions it derives from, and an entity's edge to the belief's ends when there is one. A step whose item is
/// not on the graph (the service did not send it) has no place; the cards below still show it.
pub fn why_path(g: &Graph, belief: &str, steps: &[StepTarget]) -> WhyPath {
    let mut p = WhyPath::default();
    let edge = |id: &str| g.edges.iter().position(|e| e.id == id);
    let belief_edge = edge(belief);
    let ends: Vec<usize> = match belief_edge {
        Some(b) => vec![g.edges[b].from, g.edges[b].to],
        None => g.focus.clone(),
    };
    p.nodes.extend(ends.iter().copied());
    if let Some(b) = belief_edge {
        p.edges.entry(b).or_default();
    }
    for (k, s) in steps.iter().enumerate() {
        let n = k + 1;
        let on = match s {
            StepTarget::Belief => belief_edge,
            StepTarget::Edge(id) => edge(id),
            StepTarget::Node(id) => g.index(id).and_then(|i| {
                p.nodes.insert(i);
                g.edges_of(i)
                    .iter()
                    .copied()
                    .find(|&e| ends.contains(&g.other(e, i)))
            }),
        };
        if let Some(e) = on {
            p.edges.entry(e).or_default().push(n);
        }
    }
    for e in p.edges.keys() {
        p.nodes.insert(g.edges[*e].from);
        p.nodes.insert(g.edges[*e].to);
    }
    p
}

/// A step pill's number: one step ("2"), or the first and the last of several on the same edge ("1–3", "1, 3").
pub fn step_numbers(n: &[usize]) -> String {
    match n {
        [] => String::new(),
        [one] => one.to_string(),
        [first, .., last] if last - first + 1 == n.len() => format!("{first}–{last}"),
        _ => n
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A count as the design writes it: "1 284" (a no-break space every three digits).
pub fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

// ---- the minimap

/// Where the world goes inside the minimap's `area` (screen units): the whole graph, its proportions kept.
pub fn minimap(world: &Rect, area: &Rect) -> Camera {
    let pad = 8.0;
    let inner = Rect {
        x: area.x + pad,
        y: area.y + pad,
        w: (area.w - 2.0 * pad).max(1.0),
        h: (area.h - 2.0 * pad).max(1.0),
    };
    let zoom = if world.w <= 0.0 || world.h <= 0.0 {
        1.0
    } else {
        (inner.w / world.w).min(inner.h / world.h)
    };
    Camera {
        zoom,
        ox: inner.x + inner.w / 2.0 - (world.x + world.w / 2.0) * zoom,
        oy: inner.y + inner.h / 2.0 - (world.y + world.h / 2.0) * zoom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, hop: u32, kind: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "nome": format!("N{id}"), "tipo": kind, "salto": hop, "estado": "fact",
            "confianca": 0.8, "via": null, "taint": [], "escopo": "pessoal", "sensibilidade": "comum", "grau": 1})
    }
    fn edge(id: &str, a: &str, b: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "de": a, "para": b, "predicado": "liga_a", "rotulo": null, "estado": "fact",
            "confianca": 0.8, "taint": []})
    }
    fn hood(start: &[&str], nodes: Vec<serde_json::Value>, edges: Vec<serde_json::Value>) -> Hood {
        parse_hood(&serde_json::json!({"api": 1, "alvo": start[0], "inicio": start, "saltos": 2, "offset": 0,
            "limit": 50, "max_arestas": 200, "nos": nodes, "arestas": edges, "total": 9, "total_aproximado": false,
            "arestas_cortadas": 0, "proximo": null, "total_nos": 1284}))
        .unwrap()
    }

    #[test]
    fn marking_states_takes_the_same_share_every_time() {
        let nodes: Vec<serde_json::Value> = (0..1000)
            .map(|k| node(&format!("ent-{k}"), 1, "nota"))
            .collect();
        let edges: Vec<serde_json::Value> = (1..1000)
            .map(|k| edge(&format!("asr-{k}"), "ent-0", &format!("ent-{k}")))
            .collect();
        let mut a = hood(&["ent-0"], nodes, edges);
        for n in &mut a.nodes {
            n.confidence = None;
        }
        let mut b = a.clone();
        mark_states(&mut a, 30, 15);
        mark_states(&mut b, 30, 15);
        assert_eq!(a, b);
        let count = |st: Status| {
            a.nodes
                .iter()
                .filter(|n| n.state == Some(st.clone()))
                .count()
        };
        let (h, r) = (count(Status::Hypothesis), count(Status::Record));
        assert!((250..350).contains(&h), "{h} hypotheses of 1000");
        assert!((100..200).contains(&r), "{r} records of 1000");
        let eh = a
            .edges
            .iter()
            .filter(|e| e.state == Status::Hypothesis)
            .count();
        assert!((250..350).contains(&eh), "{eh} hypothesis edges of 999");
        // a hypothesis writes its number
        assert!(a
            .nodes
            .iter()
            .filter(|n| n.state == Some(Status::Hypothesis))
            .all(|n| n.confidence.is_some()));
        // none asked: nothing changes
        let mut c = b.clone();
        mark_states(&mut c, 0, 0);
        assert_eq!(c, b);
    }

    #[test]
    fn absorbing_another_walk_keeps_the_nodes_there_and_stops_at_the_cap() {
        let mut h = hood(
            &["a"],
            vec![node("a", 0, "projeto"), node("b", 1, "pessoa")],
            vec![edge("x1", "a", "b")],
        );
        // the walk around b (its hops from b): a again, c and d new; the cap leaves d out, and its edge with it
        let more = hood(
            &["b"],
            vec![
                node("b", 0, "pessoa"),
                node("a", 1, "projeto"),
                node("c", 1, "nota"),
                node("d", 2, "lugar"),
            ],
            vec![
                edge("x1", "a", "b"),
                edge("x2", "b", "c"),
                edge("x3", "c", "d"),
            ],
        );
        absorb(&mut h, more, 1, 3);
        let ids: Vec<(&str, u32)> = h.nodes.iter().map(|n| (n.id.as_str(), n.hop)).collect();
        assert_eq!(ids, [("a", 0), ("b", 1), ("c", 2)]);
        let edges: Vec<&str> = h.edges.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(edges, ["x1", "x2"]);
        let g = Graph::new(h);
        assert_eq!((g.nodes.len(), g.edges.len()), (3, 2));
    }

    #[test]
    fn a_page_the_read_ceiling_stopped_marks_the_graph_and_its_filtered_copy() {
        let mut v = serde_json::json!({"api": 1, "alvo": "a", "inicio": ["a"], "saltos": 1, "offset": 0,
            "limit": 50, "max_arestas": 200, "nos": [node("a", 0, "projeto")], "arestas": [], "total": 1,
            "total_aproximado": true, "arestas_cortadas": 0, "proximo": null, "total_nos": 1284});
        assert!(
            !Graph::new(parse_hood(&v).unwrap()).edges_unread,
            "absent: nothing said"
        );
        v["arestas_incompletas"] = serde_json::json!(true);
        let g = Graph::new(parse_hood(&v).unwrap());
        assert!(g.edges_unread);
        assert!(g.filtered(|_| true).edges_unread);
    }

    fn star() -> Graph {
        // a ─ b, c, d; b ─ e (hop 2); e ─ f (hop 3 after expanding e)
        Graph::new(hood(
            &["a"],
            vec![
                node("a", 0, "projeto"),
                node("b", 1, "pessoa"),
                node("c", 1, "nota"),
                node("d", 1, "lugar"),
                node("e", 2, "conceito"),
            ],
            vec![
                edge("x1", "a", "b"),
                edge("x2", "c", "a"),
                edge("x3", "a", "d"),
                edge("x4", "b", "e"),
            ],
        ))
    }

    #[test]
    fn an_expansion_that_lights_up_the_context_is_news_and_a_repeat_is_not() {
        // b's neighbour e came with the first walk, faded: expanding b brings no node, but e now shows in full
        let before = star();
        let mut after = star();
        let b = after.index("b").unwrap();
        let around_b = || {
            hood(
                &["b"],
                vec![
                    node("b", 0, "pessoa"),
                    node("a", 1, "projeto"),
                    node("e", 1, "conceito"),
                ],
                vec![edge("x1", "a", "b"), edge("x4", "b", "e")],
            )
        };
        after.merge(around_b(), b);
        assert_eq!(after.nodes.len(), before.nodes.len());
        assert!(!before.is_near(before.index("e").unwrap()));
        assert_eq!(brought(&before, &after, false), Brought::Something);
        // the same expansion again: nothing changes
        let mut once = star();
        once.merge(around_b(), b);
        let mut again = star();
        again.merge(around_b(), b);
        again.merge(around_b(), b);
        assert_eq!(brought(&once, &again, false), Brought::Nothing);
        // something came, but the filters hide it
        assert_eq!(brought(&once, &again, true), Brought::Hidden);
    }

    #[test]
    fn edges_both_ways_between_two_nodes_bend_apart_and_share_one_label() {
        // a → b, b → a, a → b again, and a → c: the three of the pair on three different curves
        let g = Graph::new(hood(
            &["a"],
            vec![
                node("a", 0, "nota"),
                node("b", 1, "nota"),
                node("c", 1, "nota"),
            ],
            vec![
                edge("x1", "a", "b"),
                edge("x2", "b", "a"),
                edge("x3", "a", "b"),
                edge("x4", "a", "c"),
            ],
        ));
        let bends = pair_bends(&g.edges);
        let (a, b) = ((0.0, 0.0), (100.0, 0.0));
        let ends = |e: usize| {
            let ed = &g.edges[e];
            let at = |i: usize| if i == g.index("a").unwrap() { a } else { b };
            (at(ed.from), at(ed.to))
        };
        let mids: Vec<P> = (0..3)
            .map(|e| {
                let (p, q) = ends(e);
                curve_mid(&curve(p, q, bends[e]))
            })
            .collect();
        // the first two on opposite sides, the third farther out on the first one's side
        assert!(mids[0].1 * mids[1].1 < 0.0, "{mids:?}");
        assert!(
            mids[2].1 * mids[0].1 > 0.0 && mids[2].1.abs() > mids[0].1.abs() + 1.0,
            "{mids:?}"
        );
        assert_eq!(bends[3], 1.0);
        // one "liga a" for the pair: the later ones of the same words are twins
        let twins = twin_words(&g.edges, &[0, 1, 2, 3]);
        assert_eq!(twins, HashSet::from([1, 2]));
        // the order decides which one keeps it
        assert_eq!(twin_words(&g.edges, &[2, 0, 1, 3]), HashSet::from([0, 1]));
    }

    #[test]
    fn a_step_label_moves_off_the_nodes_along_or_beside_its_edge() {
        let c = curve((0.0, 0.0), (200.0, 0.0), 1.0);
        let size = (40.0, 16.0);
        let mid = curve_mid(&c);
        // nothing in the way: halfway, on the edge
        assert_eq!(label_place(&c, size, true, |_| 0), (mid, mid, 0));
        // a node over the middle: farther along the edge, clear of it
        let node = Rect::around(mid, (30.0, 30.0));
        let (p, on, _) = label_place(&c, size, false, |r| u32::from(r.intersects(&node)));
        assert!(!Rect::around(p, size).intersects(&node), "{p:?}");
        assert_eq!(p, on, "still on the edge");
        // a short edge between two wide nodes: right beside the edge, its box just clear of the line
        let left = Rect::around((40.0, mid.1), (120.0, 6.0));
        let right = Rect::around((160.0, mid.1), (120.0, 6.0));
        let (p, on, cost) = label_place(&c, size, false, |r| {
            u32::from(r.intersects(&left) || r.intersects(&right))
        });
        assert_eq!(cost, 0);
        let r = Rect::around(p, size);
        assert!(!r.intersects(&left) && !r.intersects(&right), "{p:?}");
        assert!(
            p != on && (p.1 - on.1).abs() <= size.1 / 2.0 + 4.0 + 0.01,
            "{p:?} {on:?}"
        );
        // nowhere clear: where it covers least, on the edge when that ties
        assert_eq!(label_place(&c, size, true, |_| 1), (mid, mid, 1));
        let (p, _, cost) = label_place(&c, size, true, |r| u32::from(r.intersects(&node)) * 3 + 1);
        assert!(
            !Rect::around(p, size).intersects(&node) && cost == 1,
            "{p:?}"
        );
        // one more depth away only when asked: a wide node right along both sides of the line
        let band = Rect::around(mid, (400.0, size.1 + 8.0));
        let near = label_place(&c, size, false, |r| u32::from(r.intersects(&band)));
        let far = label_place(&c, size, true, |r| u32::from(r.intersects(&band)));
        assert!(near.2 > 0 && far.2 == 0, "{near:?} {far:?}");
        // a step's word beside its edge: never farther than its trace's longest, and where its dot shows
        let tall = (40.0, 90.0);
        let wide_band = Rect::around(mid, (400.0, 120.0));
        let (p, on, _) = label_place(&c, tall, true, |r| u32::from(r.intersects(&wide_band)));
        let r = Rect::around(p, tall);
        let end = (on.0.clamp(r.x, r.x + r.w), on.1.clamp(r.y, r.y + r.h));
        assert!(
            (end.0 - on.0).hypot(end.1 - on.1) <= MAX_TRACE,
            "{p:?} {on:?}"
        );
        // a node lying on the middle of the line: the word beside it, its dot where the line shows
        let over_mid = Rect::around(mid, (80.0, 6.0));
        let (p, on, cost) = label_place(&c, size, true, |r| u32::from(r.intersects(&over_mid)));
        assert_eq!(cost, 0, "{p:?}");
        assert!(
            p != on && !Rect::around(on, (7.0, 7.0)).intersects(&over_mid),
            "{p:?} {on:?}"
        );
    }

    #[test]
    fn a_step_dot_slides_off_the_nodes_into_the_middle_of_the_line_between_them() {
        // two nodes 35 px apart on a line (the picked one with its ring up to x 45, the other from x 80), as when a
        // node is dragged up to the picked one on a narrow window: the only clear place for the word (20 × 12) is
        // beside the picked node, where its dot would sit on the node
        let c = ((0.0, 0.0), (50.0, 0.0), (100.0, 0.0));
        let band = Rect::around((50.0, 0.0), (300.0, 2.0));
        let crowd = Rect {
            x: 37.0,
            y: -100.0,
            w: 200.0,
            h: 200.0,
        };
        let covers = |r: &Rect| u32::from(r.intersects(&band) || r.intersects(&crowd));
        let nodes = |r: &Rect| u32::from(r.x < 45.0 || r.x + r.w > 80.0);
        let (at, on, cost) = label_place_apart(&c, (20.0, 12.0), true, covers, nodes);
        assert_eq!(cost, 0);
        assert!((at.0 - 26.0).abs() < 1e-9, "{at:?}");
        // the dot left the node for the line between the two, near its middle, still within the trace's reach
        assert_eq!(nodes(&Rect::around(on, (7.0, 7.0))), 0, "{on:?}");
        assert!((55.0..=70.0).contains(&on.0) && on.1.abs() < 1e-9, "{on:?}");
        let r = Rect::around(at, (20.0, 12.0));
        let end = (on.0.clamp(r.x, r.x + r.w), on.1.clamp(r.y, r.y + r.h));
        assert!((end.0 - on.0).hypot(end.1 - on.1) <= MAX_TRACE);
        // with nothing clear on the line, the dot stays where its word put it
        let (_, on, _) = label_place_apart(&c, (20.0, 12.0), true, covers, |_| 1);
        assert!((on.0 - 26.0).abs() < 1e-9, "{on:?}");
    }

    #[test]
    fn a_filter_hides_nodes_but_never_the_focus_and_keeps_the_order() {
        let g = star();
        // only "pessoa" kept: the focus stays whatever its kind, the others go with their edges
        let f = g.filtered(|n| n.kind == "pessoa");
        assert_eq!(f.focus, vec![0]);
        assert!(f
            .nodes
            .iter()
            .all(|n| n.kind == "pessoa" || n.id == g.nodes[0].id));
        assert!(f
            .edges
            .iter()
            .all(|e| e.from < f.nodes.len() && e.to < f.nodes.len()));
        // the same nodes in the same order, and the expansion bookkeeping follows the nodes
        let all = g.filtered(|_| true);
        assert_eq!(
            all.nodes.iter().map(|n| &n.id).collect::<Vec<_>>(),
            g.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
        );
        assert_eq!(all.edges.len(), g.edges.len());
        assert_eq!(all.expanded, g.expanded);
        assert_eq!(all.ask(1), g.ask(1));
        assert_eq!(f.nodes[0].scope, "pessoal");
    }

    #[test]
    fn the_next_page_asks_the_same_walk_and_a_node_first_asks_its_own() {
        // an assertion's walk (two ends, 2 hops) with more to come: the next page asks the assertion again
        let mut v = serde_json::json!({"api": 1, "alvo": "asr-1", "inicio": ["a", "b"], "saltos": 2, "offset": 0,
            "limit": 2, "max_arestas": 200, "nos": [node("a", 0, "pessoa"), node("b", 0, "projeto")],
            "arestas": [edge("asr-1", "a", "b")], "total": 9, "total_aproximado": false, "arestas_cortadas": 0,
            "proximo": 2, "total_nos": 1284});
        let g = Graph::new(parse_hood(&v).unwrap());
        let next = g.ask(g.focus[0]).unwrap();
        assert_eq!(
            next,
            Ask {
                around: "a".into(),
                target: "asr-1".into(),
                hops: 2,
                offset: 2
            }
        );
        // a node never expanded asks its own first hop; one expanded with nothing more asks nothing
        let mut g = star();
        assert_eq!(g.ask(1).unwrap().target, "b");
        assert_eq!((g.ask(1).unwrap().hops, g.ask(1).unwrap().offset), (1, 0));
        assert_eq!(g.ask(0), None);
        // the page after an expansion's first page: the same node, its own walk, from the offset given
        v["alvo"] = "b".into();
        v["inicio"] = serde_json::json!(["b"]);
        v["saltos"] = 1.into();
        v["nos"] = serde_json::json!([node("b", 0, "pessoa"), node("z", 1, "nota")]);
        v["arestas"] = serde_json::json!([edge("y1", "b", "z")]);
        v["proximo"] = 50.into();
        g.merge(parse_hood(&v).unwrap(), 1);
        assert_eq!(
            g.ask(1).unwrap(),
            Ask {
                around: "b".into(),
                target: "b".into(),
                hops: 1,
                offset: 50
            }
        );
    }

    #[test]
    fn the_answer_is_read_and_the_kinds_fall_in_the_six_types() {
        let g = star();
        assert_eq!(g.nodes.len(), 5);
        assert_eq!(g.edges.len(), 4);
        assert_eq!(g.focus, vec![0]);
        assert_eq!(g.graph_total, 1284);
        assert_eq!(g.nodes[1].group, Group::Person);
        assert_eq!(g.nodes[2].group, Group::Note);
        assert_eq!(g.nodes[3].group, Group::Place);
        assert_eq!(g.nodes[4].group, Group::Concept);
        assert_eq!(Group::of("organização-inventada"), Group::Place);
        assert_eq!(Group::of("memoria"), Group::Note);
        // a fact's node writes no number; a hypothesis's writes how sure its link is
        assert_eq!(g.nodes[1].number(), None);
        let mut doubt = g.nodes[1].clone();
        doubt.state = Some(Status::Hypothesis);
        assert_eq!(doubt.number().as_deref(), Some("0,80"));
        // a broken answer says what is missing
        assert!(parse_hood(&serde_json::json!({"inicio": []})).is_err());
    }

    #[test]
    fn near_nodes_are_the_focus_and_the_neighbours_of_what_was_expanded() {
        let mut g = star();
        let near: Vec<bool> = (0..5).map(|i| g.is_near(i)).collect();
        assert_eq!(near, vec![true, true, true, true, false]);
        assert_eq!(g.near_count(), 4);
        // expanding e (hop 2) brings f at hop 3, and e's neighbours show in full
        let e = g.index("e").unwrap();
        let fresh = g.merge(
            hood(
                &["e"],
                vec![
                    node("e", 0, "conceito"),
                    node("f", 1, "pessoa"),
                    node("b", 1, "pessoa"),
                ],
                vec![edge("x4", "b", "e"), edge("x5", "e", "f")],
            ),
            e,
        );
        assert_eq!(fresh.len(), 1);
        let f = g.index("f").unwrap();
        assert_eq!(g.nodes[f].hop, 3);
        assert!(g.is_near(f));
        // the edge already there is not doubled
        assert_eq!(g.edges.len(), 5);
        assert!(g.emphasized(0, None));
        assert!(!g.emphasized(3, None));
        assert!(g.emphasized(3, Some(g.index("b").unwrap())));
    }

    #[test]
    fn the_seed_is_deterministic_and_puts_the_focus_in_the_middle() {
        let g = star();
        let sizes = vec![(100.0, 33.0); 5];
        let a = seed(&g, &sizes, &HashMap::new(), 1.0);
        let b = seed(&g, &sizes, &HashMap::new(), 1.0);
        assert_eq!(a, b);
        assert_eq!(a[0], (0.0, 0.0));
        // the first neighbour starts on top
        assert!(a[1].1 < -200.0 && a[1].0.abs() < 1e-6, "{:?}", a[1]);
        // e goes out beyond b
        let (b1, e) = (a[1], a[4]);
        assert!(e.1 < b1.1, "{e:?} {b1:?}");
        // a kept place stays
        let mut kept = HashMap::new();
        kept.insert("c".to_owned(), (5.0, 6.0));
        assert_eq!(seed(&g, &sizes, &kept, 1.0)[2], (5.0, 6.0));
    }

    fn overlaps(pos: &[P], sizes: &[P]) -> usize {
        let mut n = 0;
        for i in 0..pos.len() {
            for j in (i + 1)..pos.len() {
                if Rect::around(pos[i], sizes[i]).intersects(&Rect::around(pos[j], sizes[j])) {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn the_layout_stops_at_its_cap_and_leaves_no_overlaps() {
        let g = star();
        let sizes = vec![(140.0, 33.0); 5];
        let start = vec![(0.0, 0.0); 5];
        let edges: Vec<(usize, usize)> = g.edges.iter().map(|e| (e.from, e.to)).collect();
        let mut l = Layout::new(
            start,
            sizes.clone(),
            &edges,
            vec![true, false, false, false, false],
            120,
        );
        let mut frames = 0;
        let steps = run(
            &mut l,
            10,
            || true,
            |_| {},
            |_, _, _| {
                frames += 1;
                true
            },
        );
        assert!(steps <= 120);
        assert!(frames >= 1);
        assert_eq!(l.pos[0], (0.0, 0.0), "the focus is pinned");
        assert_eq!(overlaps(&l.pos, &sizes), 0, "{:?}", l.pos);
        // linked nodes end nearer than the far one
        let d = |a: P, b: P| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        assert!(d(l.pos[0], l.pos[1]) < d(l.pos[0], l.pos[4]));
    }

    #[test]
    fn a_newer_layout_stops_the_old_one() {
        let sizes = vec![(80.0, 33.0); 30];
        let start: Vec<P> = (0..30).map(|i| (i as f64, 0.0)).collect();
        let mut l = Layout::new(start, sizes, &[], vec![false; 30], MAX_ITERATIONS);
        let mut calls = 0;
        let steps = run(
            &mut l,
            5,
            || true,
            |_| {},
            |_, last, _| {
                calls += 1;
                last || calls < 3
            },
        );
        assert_eq!(steps, 15);
        // with no frames between (a capture, reduced motion) the generation still stops it at once
        let start: Vec<P> = (0..30).map(|i| (i as f64, 0.0)).collect();
        let mut l = Layout::new(
            start,
            vec![(80.0, 33.0); 30],
            &[],
            vec![false; 30],
            MAX_ITERATIONS,
        );
        let left = std::cell::Cell::new(4);
        let steps = run(
            &mut l,
            usize::MAX,
            || {
                left.set(left.get() - 1);
                left.get() > 0
            },
            |_| {},
            |_, _, _| true,
        );
        assert_eq!(steps, 3);
    }

    #[test]
    fn five_hundred_nodes_lay_out_with_barnes_hut_in_a_bounded_time() {
        // a hub with 499 neighbours in rings: the worst shape the screen asks for
        let n = 500;
        let sizes = vec![(120.0, 33.0); n];
        let edges: Vec<(usize, usize)> = (1..n)
            .map(|i| (if i < 50 { 0 } else { i % 50 }, i))
            .collect();
        let start: Vec<P> = (0..n)
            .map(|i| {
                let a = i as f64 * 2.4;
                (a.cos() * i as f64, a.sin() * i as f64)
            })
            .collect();
        let mut pinned = vec![false; n];
        pinned[0] = true;
        let mut l = Layout::new(start, sizes.clone(), &edges, pinned, MAX_ITERATIONS);
        let t = std::time::Instant::now();
        run(&mut l, 30, || true, |_| {}, |_, _, _| true);
        let took = t.elapsed();
        assert!(l.iteration <= MAX_ITERATIONS);
        assert!(l.pos.iter().all(|p| p.0.is_finite() && p.1.is_finite()));
        // debug builds are slow; the release number is in docs/DESEMPENHO.md
        assert!(took.as_secs_f64() < 30.0, "{took:?}");
    }

    #[test]
    fn the_quadtree_pushes_like_the_sum_of_pairs_when_theta_is_small() {
        let pos: Vec<P> = (0..40)
            .map(|i| ((i * 37 % 101) as f64 * 9.0, (i * 53 % 97) as f64 * 7.0))
            .collect();
        let t = QuadTree::build(&pos);
        for i in [0, 7, 39] {
            let (mut ex, mut ey) = (0.0, 0.0);
            for j in 0..pos.len() {
                if j == i {
                    continue;
                }
                let (dx, dy) = (pos[i].0 - pos[j].0, pos[i].1 - pos[j].1);
                let d2 = (dx * dx + dy * dy).max(100.0);
                let d = d2.sqrt();
                ex += dx / d * 1000.0 / d2;
                ey += dy / d * 1000.0 / d2;
            }
            let (fx, fy) = t.force(&pos, i, 1000.0);
            let err = ((fx - ex).powi(2) + (fy - ey).powi(2)).sqrt();
            let size = (ex * ex + ey * ey).sqrt();
            assert!(err < 0.35 * size + 1e-3, "node {i}: {fx},{fy} vs {ex},{ey}");
        }
    }

    #[test]
    fn the_camera_fits_zooms_at_the_pointer_and_never_passes_its_limits() {
        let world = Rect {
            x: -400.0,
            y: -200.0,
            w: 800.0,
            h: 400.0,
        };
        let view = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 400.0,
        };
        let c = Camera::fit(&world, &view);
        assert!((c.zoom - 0.5).abs() < 1e-9);
        assert_eq!(c.to_screen((0.0, 0.0)), (200.0, 200.0));
        // a small graph keeps its drawn size
        let small = Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert_eq!(Camera::fit(&small, &view).zoom, 1.0);
        let mut z = c;
        let under = z.to_world((300.0, 100.0));
        z.zoom_at(2.0, (300.0, 100.0));
        let after = z.to_world((300.0, 100.0));
        assert!((under.0 - after.0).abs() < 1e-9 && (under.1 - after.1).abs() < 1e-9);
        for _ in 0..40 {
            z.zoom_at(2.0, (0.0, 0.0));
        }
        assert_eq!(z.zoom, Camera::MAX_ZOOM);
        for _ in 0..80 {
            z.zoom_at(0.5, (0.0, 0.0));
        }
        assert_eq!(z.zoom, Camera::MIN_ZOOM);
        let half = c.lerp(
            &Camera {
                zoom: 1.5,
                ox: 10.0,
                oy: 20.0,
            },
            0.5,
        );
        assert!((half.zoom - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_node_dragged_while_the_layout_runs_stays_and_its_neighbours_follow() {
        let start = vec![(0.0, 0.0), (200.0, 0.0), (0.0, 200.0)];
        let sizes = vec![(100.0, 33.0); 3];
        let mut l = Layout::new(start, sizes, &[(0, 1)], vec![false; 3], MAX_ITERATIONS);
        let far = (1500.0, 0.0);
        let mut dropped = false;
        run(
            &mut l,
            10,
            || true,
            |l| {
                // the person drops node 0 far away a few steps in
                if l.iteration == 5 && !dropped {
                    l.hold(0, far);
                    dropped = true;
                }
            },
            |_, _, _| true,
        );
        assert!(dropped);
        assert_eq!(l.pos[0], far);
        let d = |a: P, b: P| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        // its neighbour went with it; the node without links did not
        assert!(d(l.pos[1], far) < d(l.pos[1], (0.0, 0.0)), "{:?}", l.pos);
        assert!(d(l.pos[2], far) > d(l.pos[1], far), "{:?}", l.pos);
    }

    #[test]
    fn hits_curves_and_arrow_keys() {
        let pos = vec![(0.0, 0.0), (200.0, 0.0), (0.0, 200.0), (190.0, -150.0)];
        let sizes = vec![(100.0, 33.0); 4];
        let rects: Vec<Rect> = pos
            .iter()
            .zip(&sizes)
            .map(|(p, s)| Rect::around(*p, *s))
            .collect();
        assert_eq!(hit_first(&rects, 0..4, (40.0, 10.0)), Some(0));
        assert_eq!(hit_first(&rects, 0..4, (100.0, 100.0)), None);
        // a pill four fifths under the focus bar, and one clear of it
        let bar = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 36.0,
        };
        let pill = Rect {
            x: 300.0,
            y: 4.0,
            w: 125.0,
            h: 26.0,
        };
        assert!((covered_share(&pill, &[bar]) - 0.8).abs() < 1e-9);
        assert_eq!(
            covered_share(
                &Rect {
                    x: 0.0,
                    y: 50.0,
                    w: 10.0,
                    h: 10.0
                },
                &[bar]
            ),
            0.0
        );
        // a tall panel on the right takes its width out of the area; a button does not
        let area = Rect {
            x: 14.0,
            y: 14.0,
            w: 800.0,
            h: 500.0,
        };
        let list = Rect {
            x: 534.0,
            y: 0.0,
            w: 280.0,
            h: 528.0,
        };
        let button = Rect {
            x: 770.0,
            y: 20.0,
            w: 32.0,
            h: 32.0,
        };
        let free = free_area(area, &[list, button]);
        assert_eq!((free.x, free.w), (14.0, 512.0));
        assert_eq!(free_area(area, &[button]).w, 800.0);
        // the drawing from the top: the selection, the larger layer, then the faded one under all, the later first
        let layer = |i: usize| [0u8, 1, 2, 0, 1][i];
        assert_eq!(top_down(5, Some(3), layer), vec![3, 2, 4, 1, 0]);
        assert_eq!(top_down(3, None, |_| 1), vec![2, 1, 0]);
        // a neighbour's edge over a faded context node: the neighbour (drawn over it) takes the click, though the
        // faded one has the higher index
        let near_and_far = vec![
            Rect::around((0.0, 0.0), (100.0, 33.0)),
            Rect::around((60.0, 0.0), (100.0, 33.0)),
        ];
        let order = top_down(2, None, |i| if i == 1 { 0 } else { 2 });
        assert_eq!(hit_first(&near_and_far, order, (40.0, 0.0)), Some(0));
        // two nodes over each other: the order (the drawing's, from the top) decides, not the index
        let over = vec![
            Rect::around((0.0, 0.0), (100.0, 33.0)),
            Rect::around((30.0, 0.0), (100.0, 33.0)),
        ];
        assert_eq!(hit_first(&over, [0, 1], (40.0, 0.0)), Some(0));
        assert_eq!(hit_first(&over, [1, 0], (40.0, 0.0)), Some(1));
        // right of the first: the one straight to the right, not the one up and right
        let all = |_| true;
        assert_eq!(step_towards(&pos, 0, (1.0, 0.0), &all), Some(1));
        assert_eq!(step_towards(&pos, 0, (0.0, 1.0), &all), Some(2));
        assert_eq!(step_towards(&pos, 2, (0.0, 1.0), &all), None);
        // the minimap's dots shrink with the nodes, never under a pixel
        let mm = Rect {
            x: 0.0,
            y: 0.0,
            w: 160.0,
            h: 100.0,
        };
        assert_eq!(minimap_dot(29, &mm), 2.0);
        let r500 = minimap_dot(500, &mm);
        assert!(r500 > 0.6 && r500 < 1.0, "{r500}");
        assert_eq!(minimap_dot(100_000, &mm), 0.6);
        // the lab's case: "right" from Orla went up to a near node (85 right, 157 up) past the ones to the right
        let lab = vec![(0.0, 0.0), (85.0, -157.0), (250.0, -110.0), (240.0, 110.0)];
        let right = step_towards(&lab, 0, (1.0, 0.0), &all);
        assert!(matches!(right, Some(2 | 3)), "{right:?}");
        assert_eq!(step_towards(&lab, 0, (0.0, -1.0), &all), Some(1));
        // nothing within 45°: the key still moves, to the one ahead that is closest to the direction
        let off = vec![(0.0, 0.0), (50.0, -300.0), (40.0, 200.0)];
        assert_eq!(step_towards(&off, 0, (1.0, 0.0), &all), Some(2));
        let c = curve((0.0, 0.0), (100.0, 0.0), 1.0);
        let m = curve_mid(&c);
        assert!((m.0 - 50.0).abs() < 1e-9 && m.1.abs() > 1.0);
        let c2 = curve((0.0, 0.0), (100.0, 0.0), -1.0);
        assert!(curve_mid(&c2).1 * m.1 < 0.0, "the other side");
        let mm = minimap(
            &Rect {
                x: 0.0,
                y: 0.0,
                w: 200.0,
                h: 100.0,
            },
            &Rect {
                x: 0.0,
                y: 0.0,
                w: 150.0,
                h: 96.0,
            },
        );
        let (x, y) = mm.to_screen((200.0, 100.0));
        assert!(x <= 142.0 + 1e-9 && y <= 88.0 + 1e-9);
    }

    #[test]
    fn the_why_path_numbers_the_edges_as_the_page_numbers_its_steps() {
        let g = star();
        // the belief is a ─ b; step 1 an excerpt (the belief), 2 the assertion b ─ e, 3 the entity c, 4 a missing
        let p = why_path(
            &g,
            "x1",
            &[
                StepTarget::Belief,
                StepTarget::Edge("x4".into()),
                StepTarget::Node("c".into()),
                StepTarget::Edge("gone".into()),
            ],
        );
        assert_eq!(p.edges[&0], vec![1]);
        assert_eq!(p.edges[&3], vec![2]);
        // c touches a (an end of the belief) through x2
        assert_eq!(p.edges[&1], vec![3]);
        assert_eq!(p.edges.len(), 3);
        let mut nodes: Vec<usize> = p.nodes.into_iter().collect();
        nodes.sort();
        assert_eq!(nodes, vec![0, 1, 2, 4]);
        assert_eq!(step_numbers(&[2]), "2");
        assert_eq!(step_numbers(&[1, 2, 3]), "1–3");
        assert_eq!(step_numbers(&[1, 3]), "1, 3");
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(thousands(8), "8");
        assert_eq!(thousands(1284), "1\u{a0}284");
        assert_eq!(thousands(1_000_000), "1\u{a0}000\u{a0}000");
    }

    #[test]
    fn the_neighbour_list_puts_the_strongest_first() {
        let mut h = hood(
            &["a"],
            vec![
                node("a", 0, "projeto"),
                node("b", 1, "pessoa"),
                node("c", 1, "nota"),
            ],
            vec![edge("x1", "a", "b"), edge("x2", "a", "c")],
        );
        h.edges[1].state = Status::Confirmed;
        let g = Graph::new(h);
        let list = g.neighbours(0);
        assert_eq!(list.iter().map(|x| x.1).collect::<Vec<_>>(), vec![2, 1]);
    }
}
