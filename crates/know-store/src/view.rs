//! Reads and queue operations the app's screens need (docs/TELAS-PEDIDOS-SERVICO.md, trilha S).
//!
//! Every read of knowledge takes the caller's [`ScopeFilter`] and applies it in SQL. The functions that read the
//! review queue and the quarantine take no filter: they are for the person only, and the service refuses them to
//! any other caller before they run (`know-daemon`).

use crate::search::{fts_query, EntityHit, Hit, Ranking};
use crate::{sens, NodeRef, Result, Store, StoreError, Tx};
use know_core::{Nanos, Scope, ScopeFilter, Status};
use rusqlite::types::Value;
use rusqlite::OptionalExtension;

/// Largest page one request may ask for.
pub const MAX_LIMIT: usize = 500;
/// Largest offset (a page this deep is a sign of a loop, not of a person).
pub const MAX_OFFSET: usize = 100_000;
/// Totals are counted up to this many; beyond it the answer says so.
pub const COUNT_CAP: usize = 10_000;

/// A search with the filters of the Explorer (every list is "any of"; an empty list does not filter).
#[derive(Clone, Debug, Default)]
pub struct SearchQuery {
    pub text: String,
    /// Entity kinds (`pessoa`, `projeto`...) and note kinds (`nota`, `gerada`...).
    pub kinds: Vec<String>,
    /// Statuses of the assertions about the entity (or the note's entity).
    pub states: Vec<Status>,
    /// Provenance values as `Provenance::to_string` writes them (`vault:own`, `external:web`...).
    pub sources: Vec<String>,
    /// Inclusive lower bound (creation of the excerpt, last update of the entity).
    pub since_ns: Option<Nanos>,
    /// Exclusive upper bound.
    pub until_ns: Option<Nanos>,
    /// Narrows the caller's own scopes; it can never widen them.
    pub scopes: Vec<Scope>,
    pub offset: usize,
    pub limit: usize,
}

impl SearchQuery {
    /// No filter and no offset: the plain search of the first version.
    pub fn is_plain(&self) -> bool {
        self.kinds.is_empty()
            && self.states.is_empty()
            && self.sources.is_empty()
            && self.since_ns.is_none()
            && self.until_ns.is_none()
            && self.scopes.is_empty()
            && self.offset == 0
    }
}

#[derive(Clone, Debug)]
pub struct SearchPage {
    pub entities: Vec<EntityHit>,
    pub hits: Vec<Hit>,
    pub total_entities: usize,
    pub total_hits: usize,
    /// A total reached [`COUNT_CAP`]: it is "at least".
    pub total_capped: bool,
}

/// The scopes the caller may see, narrowed by the ones asked for (never widened).
fn effective_scopes(filter: &ScopeFilter, asked: &[Scope]) -> Vec<String> {
    filter
        .scopes()
        .iter()
        .filter(|s| asked.is_empty() || asked.contains(s))
        .map(Scope::to_string)
        .collect()
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn texts(v: &[String]) -> Vec<Value> {
    v.iter().cloned().map(Value::Text).collect()
}

impl Store {
    /// The search of the Explorer: BM25 over the excerpts and trigram over the names, both filtered by the
    /// caller's scope and sensitivity in SQL, then by `q`'s filters, paged, with the totals.
    pub fn search_page(&self, q: &SearchQuery, filter: &ScopeFilter) -> Result<SearchPage> {
        self.search_page_within(q, filter, crate::search::SEARCH_BUDGET)
    }

    pub fn search_page_within(
        &self,
        q: &SearchQuery,
        filter: &ScopeFilter,
        budget: std::time::Duration,
    ) -> Result<SearchPage> {
        let limit = q.limit.min(MAX_LIMIT);
        let offset = q.offset.min(MAX_OFFSET);
        let scopes = effective_scopes(filter, &q.scopes);
        let empty = SearchPage {
            entities: vec![],
            hits: vec![],
            total_entities: 0,
            total_hits: 0,
            total_capped: false,
        };
        if scopes.is_empty() {
            return Ok(empty);
        }
        self.with_budget(budget, |deadline| {
            let mut page = empty;
            let mut capped = false;
            if let Some(m) = fts_query(&q.text) {
                let ranking = self.ranking_for(&q.text)?;
                let (cond, cparams) = unit_conditions(q, filter, &scopes);
                let from = "FROM text_fts CROSS JOIN units u ON u.id = text_fts.rowid
                            LEFT JOIN documents d ON d.id = u.document_id";
                if limit == 0 {
                    // only the totals were asked for
                } else if q.is_plain() {
                    // no filter, no offset: the candidate-window search of the plain command (fast for frequent terms)
                    page.hits = self.search_inner(&q.text, &m, filter, limit, deadline)?;
                } else {
                    let order = match ranking {
                        Ranking::Bm25 => "bm25(text_fts, 5.0, 1.0)",
                        Ranking::Recent => "(u.taint <> 0) * 9.0e18 - text_fts.rowid",
                    };
                    let mut p = vec![Value::Text(m.clone())];
                    p.extend(cparams.clone());
                    p.push(Value::Integer(limit as i64));
                    p.push(Value::Integer(offset as i64));
                    let sql = format!(
                        "SELECT text_fts.rowid, {order} AS s {from} WHERE text_fts MATCH ? AND {cond}
                         ORDER BY s LIMIT ? OFFSET ?"
                    );
                    let ranked = self
                        .conn()
                        .prepare_cached(&sql)?
                        .query_map(rusqlite::params_from_iter(p), |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
                        })?
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    page.hits = self.hits_for(ranked, &q.text, ranking, deadline)?;
                }
                let mut p = vec![Value::Text(m)];
                p.extend(cparams);
                p.push(Value::Integer(COUNT_CAP as i64 + 1));
                let n: i64 = self
                    .conn()
                    .prepare_cached(&format!(
                        "SELECT count(*) FROM (SELECT 1 {from} WHERE text_fts MATCH ? AND {cond} LIMIT ?)"
                    ))?
                    .query_row(rusqlite::params_from_iter(p), |r| r.get(0))?;
                capped |= n as usize > COUNT_CAP;
                page.total_hits = (n as usize).min(COUNT_CAP);
            }
            let name = q.text.trim();
            if name.chars().count() >= 3 {
                let (cond, cparams) = entity_conditions(q, filter, &scopes);
                let from = "FROM name_fts CROSS JOIN entity_names n ON n.rowid = name_fts.rowid
                            JOIN entities e ON e.id = n.entity_id";
                let m = format!("\"{}\"", name.replace('"', "\"\""));
                let mut p = vec![Value::Text(m.clone())];
                p.extend(cparams.clone());
                p.push(Value::Integer(limit as i64));
                p.push(Value::Integer(offset as i64));
                page.entities = self
                    .conn()
                    .prepare_cached(&format!(
                        "SELECT e.id, e.name, e.kind {from} WHERE name_fts MATCH ? AND {cond}
                         ORDER BY rank LIMIT ? OFFSET ?"
                    ))?
                    .query_map(rusqlite::params_from_iter(p), |r| {
                        Ok(EntityHit {
                            entity_id: r.get(0)?,
                            name: r.get(1)?,
                            kind: r.get(2)?,
                        })
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut p = vec![Value::Text(m)];
                p.extend(cparams);
                p.push(Value::Integer(COUNT_CAP as i64 + 1));
                let n: i64 = self
                    .conn()
                    .prepare_cached(&format!(
                        "SELECT count(*) FROM (SELECT 1 {from} WHERE name_fts MATCH ? AND {cond} LIMIT ?)"
                    ))?
                    .query_row(rusqlite::params_from_iter(p), |r| r.get(0))?;
                capped |= n as usize > COUNT_CAP;
                page.total_entities = (n as usize).min(COUNT_CAP);
            }
            page.total_capped = capped;
            Ok(page)
        })
    }

    /// Whether the caller may see the node (scope and sensitivity, in SQL). Quarantined excerpts are never visible
    /// here: only the person's own commands read them.
    pub fn node_visible(&self, n: &NodeRef, filter: &ScopeFilter) -> Result<bool> {
        let (sql, id) = match n {
            NodeRef::Entity(e) => ("SELECT scope, sensitivity FROM entities WHERE id = ?1", e.clone()),
            NodeRef::Assertion(a) => ("SELECT scope, sensitivity FROM assertions WHERE id = ?1", a.clone()),
            NodeRef::Document(d) => ("SELECT scope, sensitivity FROM documents WHERE id = ?1", d.to_string()),
            NodeRef::Unit(u) => ("SELECT scope, sensitivity FROM units WHERE id = ?1", u.to_string()),
            NodeRef::Evidence(e) => (
                "SELECT a.scope, a.sensitivity FROM evidence v JOIN assertions a ON a.id = v.assertion_id
                 WHERE v.id = ?1",
                e.clone(),
            ),
            NodeRef::Quarantine(_) => return Ok(false),
        };
        let row: Option<(String, i64)> = self
            .conn()
            .prepare_cached(sql)?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(match row {
            Some((scope, level)) => {
                filter.scopes().iter().any(|s| s.to_string() == scope)
                    && level <= filter.max_sensitivity().level()
            }
            None => false,
        })
    }

    /// One text excerpt (the person asked `show unit:<id>`): where it comes from and what it says, only if the
    /// caller may see it.
    pub fn unit_detail(&self, id: i64, filter: &ScopeFilter) -> Result<Option<UnitDetail>> {
        if !self.node_visible(&NodeRef::Unit(id), filter)? {
            return Ok(None);
        }
        Ok(self
            .conn()
            .query_row(
                "SELECT u.id, d.path, u.block_ref, u.title, u.body, u.provenance, u.taint, u.scope, u.sensitivity,
                        u.in_facts, u.created_ns
                 FROM units u LEFT JOIN documents d ON d.id = u.document_id WHERE u.id = ?1",
                [id],
                |r| {
                    Ok(UnitDetail {
                        id: r.get(0)?,
                        document_path: r.get(1)?,
                        block_ref: r.get(2)?,
                        title: r.get(3)?,
                        body: r.get(4)?,
                        provenance: r.get(5)?,
                        taint: know_core::Taint::from_bits(r.get::<_, i64>(6)? as u8),
                        scope: r.get(7)?,
                        sensitivity: sens(r.get(8)?),
                        in_facts: r.get(9)?,
                        created_ns: r.get(10)?,
                    })
                },
            )
            .optional()?)
    }

    /// Entity facts the screens aggregate: summary, its origin, and the union of taint and provenance over what
    /// the caller may see about it.
    pub fn entity_overview(
        &self,
        id: &str,
        filter: &ScopeFilter,
    ) -> Result<Option<EntityOverview>> {
        if !self.node_visible(&NodeRef::Entity(id.to_owned()), filter)? {
            return Ok(None);
        }
        let (summary, origin, taint, scope, level, updated): (
            Option<String>,
            Option<String>,
            i64,
            String,
            i64,
            i64,
        ) = self.conn().query_row(
            "SELECT summary, summary_origin, taint, scope, sensitivity, updated_ns FROM entities WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?;
        let scopes: Vec<String> = filter.scopes().iter().map(Scope::to_string).collect();
        let mut taint = taint;
        let mut sql_taint = self.conn().prepare_cached(&format!(
            "SELECT taint FROM assertions WHERE (subject_id = ? OR object_id = ?) AND scope IN ({}) AND sensitivity <= ?",
            marks(scopes.len())
        ))?;
        let mut p = vec![Value::Text(id.to_owned()), Value::Text(id.to_owned())];
        p.extend(texts(&scopes));
        p.push(Value::Integer(filter.max_sensitivity().level()));
        for t in sql_taint.query_map(rusqlite::params_from_iter(p.clone()), |r| {
            r.get::<_, i64>(0)
        })? {
            taint |= t?;
        }
        let mut prov = self.conn().prepare_cached(&format!(
            "SELECT DISTINCT v.provenance FROM evidence v JOIN assertions a ON a.id = v.assertion_id
             WHERE (a.subject_id = ? OR a.object_id = ?) AND a.scope IN ({}) AND a.sensitivity <= ?
             ORDER BY v.provenance",
            marks(scopes.len())
        ))?;
        let provenance = prov
            .query_map(rusqlite::params_from_iter(p), |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Some(EntityOverview {
            summary,
            summary_origin: origin,
            taint: know_core::Taint::from_bits(taint as u8),
            provenance,
            scope,
            sensitivity: sens(level),
            updated_ns: updated,
        }))
    }

    /// The ids of the assertions an assertion replaces, is replaced by, and the nodes it derives from or that
    /// derive from it, limited to what the caller may see.
    pub fn assertion_links(&self, id: &str, filter: &ScopeFilter) -> Result<AssertionLinks> {
        let visible = |a: &str| self.node_visible(&NodeRef::Assertion(a.to_owned()), filter);
        let mut out = AssertionLinks::default();
        let sup: Option<String> = self
            .conn()
            .query_row(
                "SELECT superseded_by FROM assertions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(s) = sup.filter(|s| visible(s).unwrap_or(false)) {
            out.superseded_by = Some(s);
        }
        let mut st = self.conn().prepare_cached(
            "SELECT id FROM assertions WHERE superseded_by = ?1 ORDER BY recorded_ns, id",
        )?;
        for r in st.query_map([id], |r| r.get::<_, String>(0))? {
            let r = r?;
            if visible(&r)? {
                out.supersedes.push(r);
            }
        }
        let mut st = self.conn().prepare_cached(
            "SELECT parent_kind, parent_id FROM derivations WHERE child_kind = 'assertion' AND child_id = ?1
             ORDER BY parent_kind, parent_id",
        )?;
        for r in st.query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (k, i) = r?;
            if let Some(n) = NodeRef::from_parts(&k, &i) {
                if self.node_visible(&n, filter)? {
                    out.derived_from.push((k, i));
                }
            }
        }
        let mut st = self.conn().prepare_cached(
            "SELECT child_kind, child_id FROM derivations WHERE parent_kind = 'assertion' AND parent_id = ?1
             ORDER BY child_kind, child_id",
        )?;
        for r in st.query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (k, i) = r?;
            if let Some(n) = NodeRef::from_parts(&k, &i) {
                if self.node_visible(&n, filter)? {
                    out.derives.push((k, i));
                }
            }
        }
        Ok(out)
    }

    /// Quarantined excerpts attached to a note (a count only: the text is for `quarantine list`).
    pub fn quarantine_count_for_document(&self, doc: i64) -> Result<i64> {
        Ok(self.conn().query_row(
            "SELECT count(*) FROM quarantine WHERE document_id = ?1",
            [doc],
            |r| r.get(0),
        )?)
    }

    /// The vaults with what the Vaults screen shows. Counts are of the whole database (the person's view).
    pub fn vault_overview(&self) -> Result<Vec<VaultOverview>> {
        let mut st = self.conn().prepare(
            "SELECT v.id, v.root, v.mode, v.instance_id, v.last_scan_ns,
                    (SELECT count(*) FROM documents d WHERE d.vault_id = v.id),
                    (SELECT count(*) FROM units u JOIN documents d ON d.id = u.document_id WHERE d.vault_id = v.id),
                    (SELECT count(*) FROM documents d WHERE d.vault_id = v.id AND d.taint <> 0),
                    (SELECT count(*) FROM quarantine q JOIN documents d ON d.id = q.document_id
                      WHERE d.vault_id = v.id),
                    (SELECT count(*) FROM reviews r JOIN documents d ON ('doc:' || d.path) = r.ref
                      WHERE d.vault_id = v.id AND r.state = 'pendente')
             FROM vaults v ORDER BY v.id",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(VaultOverview {
                    id: r.get(0)?,
                    root: r.get(1)?,
                    mode: r.get(2)?,
                    instance_id: r.get(3)?,
                    last_scan_ns: r.get(4)?,
                    documents: r.get(5)?,
                    units: r.get(6)?,
                    tainted_documents: r.get(7)?,
                    quarantine: r.get(8)?,
                    reviews_pending: r.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The review queue (person only), oldest first, with the total of the filter.
    pub fn review_list(
        &self,
        kind: Option<&str>,
        state: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<ReviewFull>, i64)> {
        let mut cond = vec!["1 = 1".to_owned()];
        let mut p: Vec<Value> = vec![];
        if let Some(k) = kind {
            cond.push("kind = ?".into());
            p.push(Value::Text(k.to_owned()));
        }
        if let Some(s) = state {
            cond.push("state = ?".into());
            p.push(Value::Text(s.to_owned()));
        }
        let cond = cond.join(" AND ");
        let total: i64 = self.conn().query_row(
            &format!("SELECT count(*) FROM reviews WHERE {cond}"),
            rusqlite::params_from_iter(p.clone()),
            |r| r.get(0),
        )?;
        p.push(Value::Integer(limit.min(MAX_LIMIT) as i64));
        p.push(Value::Integer(offset.min(MAX_OFFSET) as i64));
        let mut st = self.conn().prepare(&format!(
            "SELECT {REVIEW_COLS} FROM reviews WHERE {cond} ORDER BY created_ns, id LIMIT ? OFFSET ?"
        ))?;
        let rows = st
            .query_map(rusqlite::params_from_iter(p), review_full_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok((rows, total))
    }

    /// The pending reviews that wait on `reference` (an assertion id or `doc:<path>`).
    pub fn pending_reviews_for(&self, reference: &str) -> Result<Vec<ReviewFull>> {
        let mut st = self.conn().prepare_cached(&format!(
            "SELECT {REVIEW_COLS} FROM reviews WHERE ref = ?1 AND state = 'pendente' ORDER BY created_ns, id"
        ))?;
        let rows = st
            .query_map([reference], review_full_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn review_full(&self, id: &str) -> Result<Option<ReviewFull>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {REVIEW_COLS} FROM reviews WHERE id = ?1"),
                [id],
                review_full_row,
            )
            .optional()?)
    }

    /// The quarantine (person only), oldest first, with the total.
    pub fn quarantine_page(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<QuarantineFull>, i64)> {
        let total: i64 = self
            .conn()
            .query_row("SELECT count(*) FROM quarantine", [], |r| r.get(0))?;
        let mut st = self.conn().prepare(
            "SELECT id, document_id, source_ref, reason, excerpt_sha256, excerpt, created_ns FROM quarantine
             ORDER BY created_ns, id LIMIT ?1 OFFSET ?2",
        )?;
        let rows = st
            .query_map(
                [limit.min(MAX_LIMIT) as i64, offset.min(MAX_OFFSET) as i64],
                quarantine_full_row,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok((rows, total))
    }

    pub fn quarantine_full(&self, id: &str) -> Result<Option<QuarantineFull>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id, document_id, source_ref, reason, excerpt_sha256, excerpt, created_ns FROM quarantine
                 WHERE id = ?1",
                [id],
                quarantine_full_row,
            )
            .optional()?)
    }

    /// Provenance, taint, scope and sensitivity of the note a quarantined excerpt came from.
    pub fn document_origin(
        &self,
        doc: i64,
    ) -> Result<Option<(String, know_core::Taint, String, i64)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT provenance, taint, scope, sensitivity FROM documents WHERE id = ?1",
                [doc],
                |r| {
                    Ok((
                        r.get(0)?,
                        know_core::Taint::from_bits(r.get::<_, i64>(1)? as u8),
                        r.get(2)?,
                        r.get(3)?,
                    ))
                },
            )
            .optional()?)
    }
}

impl Tx<'_> {
    /// The person turned a pending request down: the review is decided `rejeitado`, its token is gone, and an
    /// assertion that is still only a fact or a hypothesis is retracted. Nothing is confirmed here, and a
    /// `confirmed` assertion is never touched. Only a pending review can be rejected.
    pub fn reject_review(&self, id: &str, now: Nanos) -> Result<ReviewFull> {
        let r = self
            .query_conn()
            .query_row(
                &format!("SELECT {REVIEW_COLS} FROM reviews WHERE id = ?1"),
                [id],
                review_full_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        if r.state != "pendente" {
            return Err(StoreError::Refused("the review is already decided".into()));
        }
        if r.kind == "fato" || r.kind == "expirada" {
            self.query_conn().execute(
                "UPDATE assertions SET retracted_ns = ?2
                 WHERE id = ?1 AND status IN ('fact', 'hypothesis') AND retracted_ns IS NULL",
                rusqlite::params![r.reference, now],
            )?;
        }
        self.set_review_token(id, None)?;
        self.decide_review(id, "rejeitado")?;
        Ok(r)
    }

    /// Marks a released excerpt as outside the facts (it stays external text, never a fact).
    pub fn keep_unit_out_of_facts(&self, unit: i64) -> Result<()> {
        self.query_conn()
            .execute("UPDATE units SET in_facts = 0 WHERE id = ?1", [unit])?;
        Ok(())
    }

    /// Deletes a unit (used to roll back a half-done release).
    pub fn delete_unit(&self, unit: i64) -> Result<()> {
        self.query_conn()
            .execute("DELETE FROM units WHERE id = ?1", [unit])?;
        Ok(())
    }
}

const REVIEW_COLS: &str =
    "id, kind, ref, detail_json, state, created_ns, decided_ns, decision, token_sha256 IS NOT NULL";

fn review_full_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewFull> {
    Ok(ReviewFull {
        id: r.get(0)?,
        kind: r.get(1)?,
        reference: r.get(2)?,
        detail_json: r.get(3)?,
        state: r.get(4)?,
        created_ns: r.get(5)?,
        decided_ns: r.get(6)?,
        decision: r.get(7)?,
        has_token: r.get(8)?,
    })
}

fn quarantine_full_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<QuarantineFull> {
    Ok(QuarantineFull {
        id: r.get(0)?,
        document_id: r.get(1)?,
        source_ref: r.get(2)?,
        reason: r.get(3)?,
        excerpt_sha256: r.get(4)?,
        excerpt: r.get(5)?,
        created_ns: r.get(6)?,
    })
}

#[derive(Clone, Debug)]
pub struct ReviewFull {
    pub id: String,
    pub kind: String,
    pub reference: String,
    pub detail_json: String,
    pub state: String,
    pub created_ns: Nanos,
    pub decided_ns: Option<Nanos>,
    pub decision: Option<String>,
    pub has_token: bool,
}

#[derive(Clone, Debug)]
pub struct QuarantineFull {
    pub id: String,
    pub document_id: Option<i64>,
    pub source_ref: String,
    pub reason: String,
    pub excerpt_sha256: String,
    pub excerpt: String,
    pub created_ns: Nanos,
}

#[derive(Clone, Debug)]
pub struct UnitDetail {
    pub id: i64,
    pub document_path: Option<String>,
    pub block_ref: Option<String>,
    pub title: String,
    pub body: String,
    pub provenance: String,
    pub taint: know_core::Taint,
    pub scope: String,
    pub sensitivity: know_core::Sensitivity,
    pub in_facts: bool,
    pub created_ns: Nanos,
}

#[derive(Clone, Debug)]
pub struct EntityOverview {
    pub summary: Option<String>,
    pub summary_origin: Option<String>,
    pub taint: know_core::Taint,
    pub provenance: Vec<String>,
    pub scope: String,
    pub sensitivity: know_core::Sensitivity,
    pub updated_ns: Nanos,
}

#[derive(Clone, Debug, Default)]
pub struct AssertionLinks {
    pub superseded_by: Option<String>,
    pub supersedes: Vec<String>,
    pub derived_from: Vec<(String, String)>,
    pub derives: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct VaultOverview {
    pub id: i64,
    pub root: String,
    pub mode: String,
    pub instance_id: String,
    pub last_scan_ns: Option<Nanos>,
    pub documents: i64,
    pub units: i64,
    pub tainted_documents: i64,
    pub quarantine: i64,
    pub reviews_pending: i64,
}

/// SQL for the excerpts: `u` is the unit and `d` its note (maybe null). The filter's scope and sensitivity come
/// first; the optional filters narrow further.
fn unit_conditions(
    q: &SearchQuery,
    filter: &ScopeFilter,
    scopes: &[String],
) -> (String, Vec<Value>) {
    let level = filter.max_sensitivity().level();
    let mut c = vec![
        "u.sensitivity <= ?".to_owned(),
        format!("u.scope IN ({})", marks(scopes.len())),
    ];
    let mut p = vec![Value::Integer(level)];
    p.extend(texts(scopes));
    if !q.kinds.is_empty() {
        c.push(format!(
            "(d.kind IN ({m}) OR EXISTS (SELECT 1 FROM entities e WHERE e.id = d.entity_id AND e.kind IN ({m})))",
            m = marks(q.kinds.len())
        ));
        p.extend(texts(&q.kinds));
        p.extend(texts(&q.kinds));
    }
    if !q.states.is_empty() {
        c.push(format!(
            "EXISTS (SELECT 1 FROM assertions a WHERE a.subject_id = d.entity_id AND a.status IN ({}) \
             AND a.scope IN ({}) AND a.sensitivity <= ?)",
            marks(q.states.len()),
            marks(scopes.len())
        ));
        p.extend(q.states.iter().map(|s| Value::Text(s.as_str().to_owned())));
        p.extend(texts(scopes));
        p.push(Value::Integer(level));
    }
    if !q.sources.is_empty() {
        c.push(format!("u.provenance IN ({})", marks(q.sources.len())));
        p.extend(texts(&q.sources));
    }
    if let Some(t) = q.since_ns {
        c.push("u.created_ns >= ?".into());
        p.push(Value::Integer(t));
    }
    if let Some(t) = q.until_ns {
        c.push("u.created_ns < ?".into());
        p.push(Value::Integer(t));
    }
    (c.join(" AND "), p)
}

/// SQL for the names: `e` is the entity.
fn entity_conditions(
    q: &SearchQuery,
    filter: &ScopeFilter,
    scopes: &[String],
) -> (String, Vec<Value>) {
    let level = filter.max_sensitivity().level();
    let mut c = vec![
        "e.sensitivity <= ?".to_owned(),
        format!("e.scope IN ({})", marks(scopes.len())),
    ];
    let mut p = vec![Value::Integer(level)];
    p.extend(texts(scopes));
    if !q.kinds.is_empty() {
        c.push(format!("e.kind IN ({})", marks(q.kinds.len())));
        p.extend(texts(&q.kinds));
    }
    if !q.states.is_empty() {
        c.push(format!(
            "EXISTS (SELECT 1 FROM assertions a WHERE (a.subject_id = e.id OR a.object_id = e.id) \
             AND a.status IN ({}) AND a.scope IN ({}) AND a.sensitivity <= ?)",
            marks(q.states.len()),
            marks(scopes.len())
        ));
        p.extend(q.states.iter().map(|s| Value::Text(s.as_str().to_owned())));
        p.extend(texts(scopes));
        p.push(Value::Integer(level));
    }
    if !q.sources.is_empty() {
        c.push(format!(
            "(EXISTS (SELECT 1 FROM documents d WHERE d.entity_id = e.id AND d.provenance IN ({s}) \
              AND d.scope IN ({sc}) AND d.sensitivity <= ?) \
              OR EXISTS (SELECT 1 FROM evidence v JOIN assertions a ON a.id = v.assertion_id \
              WHERE (a.subject_id = e.id OR a.object_id = e.id) AND v.provenance IN ({s}) \
              AND a.scope IN ({sc}) AND a.sensitivity <= ?))",
            s = marks(q.sources.len()),
            sc = marks(scopes.len())
        ));
        for _ in 0..2 {
            p.extend(texts(&q.sources));
            p.extend(texts(scopes));
            p.push(Value::Integer(level));
        }
    }
    if let Some(t) = q.since_ns {
        c.push("e.updated_ns >= ?".into());
        p.push(Value::Integer(t));
    }
    if let Some(t) = q.until_ns {
        c.push("e.updated_ns < ?".into());
        p.push(Value::Integer(t));
    }
    (c.join(" AND "), p)
}
