//! The neighbourhood of a node, for the graph of the app (docs/TELAS-PEDIDOS-SERVICO.md, pedido N7).
//!
//! A breadth-first walk over the assertions between entities (`subject_id` → `object_id`), up to N hops, inside the
//! caller's [`ScopeFilter`] applied in SQL. The walk never passes through what the caller may not see: an edge the
//! caller may not see, or one whose other end the caller may not see, is not followed, so a hidden node never joins
//! two visible ones. Retracted and superseded assertions are not edges, and merged entities are not nodes.
//!
//! The nodes come in a fixed order (hop, then the strongest edge that reached them, then name and id), so a page
//! (`offset`, `limit`) is a slice of one list and the pages together are the whole neighbourhood. The edges of a
//! page are those of the induced subgraph that touch the page and whose other end is on this page or an earlier one,
//! so no edge comes twice and none is lost (except past `max_edges`, which the answer counts).
//!
//! The query may narrow the edges: their kinds (predicates), their states and a floor of confidence. The walk then
//! only follows the edges that pass, in SQL, so a node reached only through a left-out edge is not in the answer.

use crate::{sens, Result, Store};
use know_core::{ScopeFilter, Sensitivity, Status, Taint};
use rusqlite::types::Value;
use std::collections::{HashMap, HashSet};

/// The deepest walk one request may ask for.
pub const MAX_HOPS: u8 = 3;
/// The most nodes on one page.
pub const MAX_NODES: usize = 500;
/// The most edges on one page.
pub const MAX_EDGES: usize = 2_000;
/// The walk stops growing past this many nodes (a hub of a large vault): the total is then a floor and the answer
/// says so.
pub const EXPLORE_CAP: usize = 5_000;
/// Nor does it read more than this many edges.
pub const SCAN_CAP: usize = 50_000;
/// Ids per `IN (…)` list.
const CHUNK: usize = 400;

/// What to walk.
#[derive(Clone, Debug)]
pub struct NeighborQuery {
    /// 1 to [`MAX_HOPS`].
    pub hops: u8,
    /// Nodes on this page, 1 to [`MAX_NODES`].
    pub limit: usize,
    /// Edges on this page, 0 to [`MAX_EDGES`].
    pub max_edges: usize,
    /// Nodes of the earlier pages.
    pub offset: usize,
    /// Only edges of these kinds (`trabalha_em`, …); empty: every kind.
    pub predicates: Vec<String>,
    /// Only edges in these states; empty: every state.
    pub states: Vec<Status>,
    /// Only edges at least this confident (0 to 1).
    pub min_confidence: Option<f64>,
}

impl Default for NeighborQuery {
    fn default() -> Self {
        Self {
            hops: 1,
            limit: 50,
            max_edges: 200,
            offset: 0,
            predicates: Vec::new(),
            states: Vec::new(),
            min_confidence: None,
        }
    }
}

/// The edges a query lets the walk follow, as SQL: the conditions after the caller's visibility, and their values.
struct EdgeFilter {
    predicates: Vec<String>,
    states: Vec<&'static str>,
    min_confidence: Option<f64>,
}

impl EdgeFilter {
    fn of(q: &NeighborQuery) -> Self {
        let mut states: Vec<&'static str> = q.states.iter().map(|s| s.as_str()).collect();
        states.sort_unstable();
        states.dedup();
        let mut predicates = q.predicates.clone();
        predicates.sort_unstable();
        predicates.dedup();
        Self {
            predicates,
            states,
            min_confidence: q.min_confidence.filter(|c| c.is_finite()),
        }
    }

    /// The unary `+` keeps the planner off the indexes of these columns: a walk reads the edges by their ends
    /// (an index on the state would read every fact of the database).
    fn sql(&self) -> String {
        let mut out = String::new();
        if !self.predicates.is_empty() {
            out.push_str(&format!(
                " AND +predicate IN ({})",
                marks(self.predicates.len())
            ));
        }
        if !self.states.is_empty() {
            out.push_str(&format!(" AND +status IN ({})", marks(self.states.len())));
        }
        if self.min_confidence.is_some() {
            out.push_str(" AND +confidence >= ?");
        }
        out
    }

    fn push(&self, p: &mut Vec<Value>) {
        p.extend(self.predicates.iter().cloned().map(Value::Text));
        p.extend(self.states.iter().map(|s| Value::Text((*s).to_owned())));
        if let Some(c) = self.min_confidence {
            p.push(Value::Real(c));
        }
    }
}

/// One node: an entity the caller may see.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// Hops from the start (0 for the start).
    pub hops: u8,
    /// The state and confidence of the strongest edge that reached it (for the start: of its strongest edge in the
    /// walk); none when no edge reached it.
    pub state: Option<Status>,
    pub confidence: Option<f64>,
    /// The id of that edge.
    pub via: Option<String>,
    pub taint: Taint,
    pub scope: String,
    pub sensitivity: Sensitivity,
    /// Edges of the walk that touch it (the caller's view, not the database's).
    pub degree: usize,
}

/// One edge: an assertion between two visible entities.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub predicate: String,
    pub label: Option<String>,
    pub state: Status,
    pub confidence: f64,
    pub taint: Taint,
}

/// One page of a neighbourhood.
#[derive(Clone, Debug, Default)]
pub struct NeighborPage {
    /// The nodes the walk started from (the ones the caller may see).
    pub start: Vec<String>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    /// Nodes of the whole neighbourhood (a floor when `total_capped`).
    pub total: usize,
    pub total_capped: bool,
    /// Edges of this page left out by `max_edges`.
    pub edges_cut: usize,
    /// The read ceiling (`SCAN_CAP`) stopped the walk inside a layer: edges among the nodes found may be missing,
    /// and `edges_cut` does not count them.
    pub edges_unread: bool,
    /// The offset of the next page, when there is one.
    pub next_offset: Option<usize>,
    /// Entities the caller may see in the whole database ("8 de 1 284 nós").
    pub graph_total: i64,
}

fn rank(s: Status) -> u8 {
    match s {
        Status::Confirmed => 3,
        Status::Fact => 2,
        Status::Hypothesis => 1,
        Status::Record => 0,
    }
}

/// Whether `a` is a stronger reason to show a node than `b`: the state first, then the confidence, then the id.
fn stronger(a: &GraphEdge, b: &GraphEdge) -> bool {
    (rank(a.state), a.confidence, std::cmp::Reverse(&a.id))
        > (rank(b.state), b.confidence, std::cmp::Reverse(&b.id))
}

/// The edges touching `ids` on one side (`subject_id` or `object_id`), visible to the caller and let through by the
/// query's filter (`only`: [`EdgeFilter::sql`]).
fn edges_sql(side: &str, ids: usize, scopes: usize, only: &str) -> String {
    format!(
        "SELECT id, subject_id, object_id, predicate, label, status, confidence, taint
         FROM assertions
         WHERE {side} IN ({}) AND object_id IS NOT NULL AND retracted_ns IS NULL
           AND superseded_by IS NULL AND scope IN ({}) AND sensitivity <= ?{only}",
        marks(ids),
        marks(scopes)
    )
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// The caller's filter as SQL values: the scopes, then the sensitivity ceiling.
struct Visible {
    scopes: Vec<String>,
    level: i64,
}

impl Visible {
    fn push(&self, p: &mut Vec<Value>) {
        p.extend(self.scopes.iter().cloned().map(Value::Text));
        p.push(Value::Integer(self.level));
    }
}

/// What the walk has read: the edges already seen (each is read once) and how many, up to `cap`.
#[derive(Default)]
struct Scan {
    seen: HashSet<String>,
    scanned: usize,
    cap: usize,
    capped: bool,
}

impl Store {
    /// The entities a neighbourhood of `node` starts from: the entity itself; both ends of an assertion between
    /// entities (its subject alone when its object is a value); the entity of a note, or of an excerpt's note.
    /// Nothing for the rest. Visibility is the caller's to check ([`Store::node_visible`] and the walk's filter).
    pub fn graph_start(&self, node: &crate::NodeRef) -> Result<Vec<String>> {
        use crate::NodeRef;
        use rusqlite::OptionalExtension;
        let one = |sql: &str, key: i64| -> Result<Vec<String>> {
            Ok(self
                .conn()
                .query_row(sql, [key], |r| r.get::<_, Option<String>>(0))
                .optional()?
                .flatten()
                .into_iter()
                .collect())
        };
        Ok(match node {
            NodeRef::Entity(id) => vec![id.clone()],
            NodeRef::Assertion(id) => {
                let ends: Option<(String, Option<String>)> = self
                    .conn()
                    .query_row(
                        "SELECT subject_id, object_id FROM assertions WHERE id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match ends {
                    Some((s, Some(o))) => vec![s, o],
                    Some((s, None)) => vec![s],
                    None => vec![],
                }
            }
            NodeRef::Document(d) => one("SELECT entity_id FROM documents WHERE id = ?1", *d)?,
            NodeRef::Unit(u) => one(
                "SELECT d.entity_id FROM units u JOIN documents d ON d.id = u.document_id WHERE u.id = ?1",
                *u,
            )?,
            _ => vec![],
        })
    }

    /// The entities among `ids` the caller may see, at `hops` from the start.
    fn graph_nodes(
        &self,
        ids: &[String],
        hops: u8,
        v: &Visible,
        out: &mut Vec<GraphNode>,
    ) -> Result<()> {
        for chunk in ids.chunks(CHUNK) {
            let mut p: Vec<Value> = chunk.iter().cloned().map(Value::Text).collect();
            v.push(&mut p);
            let mut st = self.conn().prepare_cached(&format!(
                "SELECT id, name, kind, taint, scope, sensitivity FROM entities
                 WHERE id IN ({}) AND merged_into IS NULL AND scope IN ({}) AND sensitivity <= ?",
                marks(chunk.len()),
                marks(v.scopes.len())
            ))?;
            let rows = st.query_map(rusqlite::params_from_iter(p), |r| {
                Ok(GraphNode {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    hops,
                    state: None,
                    confidence: None,
                    via: None,
                    taint: Taint::from_bits(r.get::<_, i64>(3)? as u8),
                    scope: r.get(4)?,
                    sensitivity: sens(r.get(5)?),
                    degree: 0,
                })
            })?;
            for n in rows {
                out.push(n?);
            }
        }
        Ok(())
    }

    /// The edges the caller may see that touch `ids` and pass `only`, each once over the whole walk.
    fn graph_edges(
        &self,
        ids: &[String],
        v: &Visible,
        only: &EdgeFilter,
        scan: &mut Scan,
    ) -> Result<Vec<GraphEdge>> {
        let mut out = Vec::new();
        let tail = only.sql();
        for chunk in ids.chunks(CHUNK) {
            for side in ["subject_id", "object_id"] {
                let mut p: Vec<Value> = chunk.iter().cloned().map(Value::Text).collect();
                v.push(&mut p);
                only.push(&mut p);
                let mut st = self.conn().prepare_cached(&edges_sql(
                    side,
                    chunk.len(),
                    v.scopes.len(),
                    &tail,
                ))?;
                let rows = st.query_map(rusqlite::params_from_iter(p), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, f64>(6)?,
                        r.get::<_, i64>(7)?,
                    ))
                })?;
                for row in rows {
                    let (id, from, to, predicate, label, state, confidence, taint) = row?;
                    if from == to || !scan.seen.insert(id.clone()) {
                        continue;
                    }
                    scan.scanned += 1;
                    if scan.scanned > scan.cap {
                        scan.capped = true;
                        return Ok(out);
                    }
                    let Some(state) = Status::parse(&state) else {
                        continue;
                    };
                    out.push(GraphEdge {
                        id,
                        from,
                        to,
                        predicate,
                        label,
                        state,
                        confidence,
                        taint: Taint::from_bits(taint as u8),
                    });
                }
            }
        }
        Ok(out)
    }

    /// The neighbourhood of `start` (entity ids) inside `filter`. Start ids the caller may not see are dropped; when
    /// none is left the page is empty (`start` empty).
    pub fn neighbors(
        &self,
        start: &[String],
        q: &NeighborQuery,
        filter: &ScopeFilter,
    ) -> Result<NeighborPage> {
        self.walk_neighbors(start, q, filter, SCAN_CAP)
    }

    /// `neighbors`, reading at most `read_cap` edges.
    fn walk_neighbors(
        &self,
        start: &[String],
        q: &NeighborQuery,
        filter: &ScopeFilter,
        read_cap: usize,
    ) -> Result<NeighborPage> {
        let hops = q.hops.clamp(1, MAX_HOPS);
        let limit = q.limit.clamp(1, MAX_NODES);
        let max_edges = q.max_edges.min(MAX_EDGES);
        let offset = q.offset.min(crate::view::MAX_OFFSET);
        let v = Visible {
            scopes: filter.scopes().iter().map(ToString::to_string).collect(),
            level: filter.max_sensitivity().level(),
        };
        let mut page = NeighborPage::default();
        if v.scopes.is_empty() {
            return Ok(page);
        }
        page.graph_total = {
            let mut p = Vec::new();
            v.push(&mut p);
            self.conn().query_row(
                &format!(
                    "SELECT count(*) FROM entities WHERE merged_into IS NULL AND scope IN ({}) AND sensitivity <= ?",
                    marks(v.scopes.len())
                ),
                rusqlite::params_from_iter(p),
                |r| r.get(0),
            )?
        };

        let mut wanted: Vec<String> = Vec::new();
        for s in start {
            if !wanted.contains(s) {
                wanted.push(s.clone());
            }
        }
        // the nodes found so far, in the order found, and where each one is
        let mut nodes: Vec<GraphNode> = Vec::new();
        self.graph_nodes(&wanted, 0, &v, &mut nodes)?;
        nodes.sort_by_key(|n| wanted.iter().position(|w| *w == n.id));
        let mut index: HashMap<String, usize> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            index.insert(n.id.clone(), i);
        }
        page.start = nodes.iter().map(|n| n.id.clone()).collect();
        if nodes.is_empty() {
            return Ok(page);
        }

        let mut scan = Scan {
            cap: read_cap,
            ..Scan::default()
        };
        let only = EdgeFilter::of(q);
        let mut edges: Vec<GraphEdge> = Vec::new();
        let mut frontier: Vec<String> = page.start.clone();
        // the exploration cap cut a layer: no farther layer, but the edges among the nodes kept are still read
        let mut full = false;
        for hop in 1..=hops + 1 {
            if frontier.is_empty() || scan.capped {
                break;
            }
            let found = self.graph_edges(&frontier, &v, &only, &mut scan)?;
            if hop > hops || full {
                // the last layer: only the edges between nodes already found (the induced subgraph)
                edges.extend(
                    found
                        .into_iter()
                        .filter(|e| index.contains_key(&e.from) && index.contains_key(&e.to)),
                );
                break;
            }
            // the far ends not seen yet, then which of them the caller may see
            let mut new_ids: Vec<String> = Vec::new();
            let mut new_set: HashSet<String> = HashSet::new();
            for e in &found {
                for end in [&e.from, &e.to] {
                    if !index.contains_key(end) && new_set.insert(end.clone()) {
                        new_ids.push(end.clone());
                    }
                }
            }
            let mut layer: Vec<GraphNode> = Vec::new();
            self.graph_nodes(&new_ids, hop, &v, &mut layer)?;
            let layer_ids: HashSet<String> = layer.iter().map(|n| n.id.clone()).collect();
            // the strongest edge from the layer before reached each new node
            let mut best: HashMap<String, GraphEdge> = HashMap::new();
            for e in &found {
                for (near, far) in [(&e.from, &e.to), (&e.to, &e.from)] {
                    if index.get(near).is_some_and(|&i| nodes[i].hops + 1 == hop)
                        && layer_ids.contains(far)
                        && best.get(far).is_none_or(|b| stronger(e, b))
                    {
                        best.insert(far.clone(), e.clone());
                    }
                }
            }
            for n in &mut layer {
                if let Some(e) = best.get(&n.id) {
                    n.state = Some(e.state);
                    n.confidence = Some(e.confidence);
                    n.via = Some(e.id.clone());
                }
            }
            // the order of a layer: the strongest edge first, then the name and the id
            layer.sort_by(|a, b| {
                let key = |n: &GraphNode| {
                    (
                        std::cmp::Reverse(n.state.map_or(0, |s| rank(s) + 1)),
                        std::cmp::Reverse(ordered(n.confidence.unwrap_or(0.0))),
                    )
                };
                key(a)
                    .cmp(&key(b))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.id.cmp(&b.id))
            });
            let room = EXPLORE_CAP.saturating_sub(nodes.len());
            if layer.len() > room {
                full = true;
                layer.truncate(room);
            }
            frontier.clear();
            for n in layer {
                index.insert(n.id.clone(), nodes.len());
                frontier.push(n.id.clone());
                nodes.push(n);
            }
            // the edges among what is known now; the ones to a node left out are dropped
            edges.extend(
                found
                    .into_iter()
                    .filter(|e| index.contains_key(&e.from) && index.contains_key(&e.to)),
            );
        }

        // degrees, and the state of the start (its strongest edge)
        for e in &edges {
            for end in [&e.from, &e.to] {
                if let Some(&i) = index.get(end) {
                    nodes[i].degree += 1;
                }
            }
        }
        for node in nodes.iter_mut().take(page.start.len()) {
            let mut strongest: Option<&GraphEdge> = None;
            for e in edges
                .iter()
                .filter(|e| e.from == node.id || e.to == node.id)
            {
                if strongest.is_none_or(|b| stronger(e, b)) {
                    strongest = Some(e);
                }
            }
            if let Some(e) = strongest {
                node.state = Some(e.state);
                node.confidence = Some(e.confidence);
                node.via = Some(e.id.clone());
            }
        }

        page.total = nodes.len();
        page.total_capped = scan.capped || full;
        page.edges_unread = scan.capped;
        let end = (offset + limit).min(nodes.len());
        if offset < end {
            // the edges of this page: inside the prefix up to the page's end, touching the page
            let at = |id: &str| index.get(id).copied();
            let mut mine: Vec<GraphEdge> = edges
                .into_iter()
                .filter(|e| match (at(&e.from), at(&e.to)) {
                    (Some(a), Some(b)) => a < end && b < end && (a >= offset || b >= offset),
                    _ => false,
                })
                .collect();
            // the edges nearest the start first, then the strongest
            let hop = |e: &GraphEdge| nodes[index[&e.from]].hops.max(nodes[index[&e.to]].hops);
            let near = |e: &GraphEdge| index[&e.from].min(index[&e.to]);
            mine.sort_by(|a, b| {
                hop(a)
                    .cmp(&hop(b))
                    .then_with(|| rank(b.state).cmp(&rank(a.state)))
                    .then_with(|| ordered(b.confidence).cmp(&ordered(a.confidence)))
                    .then_with(|| near(a).cmp(&near(b)))
                    .then_with(|| a.id.cmp(&b.id))
            });
            page.edges_cut = mine.len().saturating_sub(max_edges);
            mine.truncate(max_edges);
            page.edges = mine;
            page.nodes = nodes[offset..end].to_vec();
        }
        page.next_offset = (end < page.total).then_some(end);
        Ok(page)
    }
}

/// A total order on confidences (they are never NaN in the database: a CHECK keeps them in 0..=1).
fn ordered(v: f64) -> i64 {
    (v * 1_000_000.0).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(st: &Store, sql: &str, params: usize) -> String {
        let p: Vec<Value> = (0..params).map(|i| Value::Text(format!("x{i}"))).collect();
        let mut q = st
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let rows = q
            .query_map(rusqlite::params_from_iter(p), |r| r.get::<_, String>(3))
            .unwrap();
        rows.map(|r| r.unwrap()).collect::<Vec<_>>().join(" | ")
    }

    #[test]
    fn the_walk_reads_the_edges_by_their_ends_never_by_scope() {
        // a plain index on `scope` made the planner walk every assertion of the scope (migration 6)
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("k.db")).unwrap();
        for side in ["subject_id", "object_id"] {
            let p = plan(&st, &edges_sql(side, 3, 1, ""), 3 + 1 + 1);
            let index = if side == "subject_id" {
                "assertions_subject"
            } else {
                "assertions_object"
            };
            assert!(p.contains(index), "{side}: {p}");
            // (in by the end; the scope and the sensitivity may only narrow it, right after the end: the reach
            // index of migration 9)
            assert!(p.contains(&format!("({side}=?")), "{side}: {p}");
            assert!(!p.contains("assertions_scope"), "{side}: {p}");
            // the edge filter adds conditions, never another way in (each alone too)
            let only = |predicates: usize, states: usize, floor: bool| EdgeFilter {
                predicates: vec!["usa".into(); predicates],
                states: vec!["fact"; states],
                min_confidence: floor.then_some(0.5),
            };
            for f in [
                only(1, 2, true),
                only(1, 0, false),
                only(0, 1, false),
                only(0, 0, true),
            ] {
                let n =
                    f.predicates.len() + f.states.len() + usize::from(f.min_confidence.is_some());
                let p = plan(&st, &edges_sql(side, 3, 1, &f.sql()), 3 + 1 + 1 + n);
                assert!(p.contains(index), "{side}: {p}");
                assert!(p.contains(&format!("({side}=?")), "{side}: {p}");
            }
        }
        // the list of scopes does use its own index, a jump per scope
        let p = plan(
            &st,
            "SELECT (SELECT min(scope || '') FROM assertions WHERE scope || '' > ?1)",
            1,
        );
        assert!(p.contains("assertions_scope_key"), "{p}");
    }

    #[test]
    fn a_walk_stopped_by_the_read_ceiling_says_its_edges_are_incomplete() {
        use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
        use know_core::{AssertionKind, Scope, Unconfirmed, Validity};
        let dir = tempfile::tempdir().unwrap();
        let mut st = Store::open(&dir.path().join("k.db")).unwrap();
        let ent = |name: String| NewEntity {
            kind: "pessoa".into(),
            name,
            aliases: vec![],
            scope: Scope::Personal,
            sensitivity: Sensitivity::Common,
            taint: Taint::NONE,
            prov_rank: 1,
        };
        let link = |from: &str, to: &str| NewAssertion {
            subject_id: from.into(),
            predicate: Predicate::WorksOn,
            label: None,
            object: Object::Entity(to.into()),
            text: format!("{from} → {to}"),
            status: Unconfirmed::Fact,
            kind: AssertionKind::Fact,
            validity: Validity::recorded_now(),
            scope: Scope::Personal,
            sensitivity: Sensitivity::Common,
            taint: Taint::NONE,
        };
        // a hub with 10 neighbours, and an edge between two of them
        st.tx(|tx| {
            tx.upsert_entity("ent-hub", &ent("Hub".into()))?;
            for i in 0..10 {
                let id = format!("ent-{i:02}");
                tx.upsert_entity(&id, &ent(format!("N{i:02}")))?;
                tx.insert_assertion(&link("ent-hub", &id), &[], &[])?;
            }
            tx.insert_assertion(&link("ent-00", "ent-01"), &[], &[])?;
            Ok(())
        })
        .unwrap();
        let filter = ScopeFilter::person(st.all_scopes().unwrap());
        let q = NeighborQuery {
            hops: 1,
            limit: 50,
            max_edges: 2_000,
            ..Default::default()
        };
        let start = ["ent-hub".to_owned()];
        // the whole walk reads 11 edges: under that ceiling, the page says so
        let all = st.walk_neighbors(&start, &q, &filter, 100).unwrap();
        assert!(!all.edges_unread && !all.total_capped);
        assert_eq!(all.edges.len(), 11);
        let cut = st.walk_neighbors(&start, &q, &filter, 5).unwrap();
        assert!(
            cut.edges_unread,
            "the ceiling stopped the walk inside the first layer"
        );
        assert!(cut.total_capped);
        assert!(cut.edges.len() < 11);
        assert_eq!(cut.edges_cut, 0, "the page's own ceiling cut nothing");
    }
}
