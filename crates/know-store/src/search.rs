//! Text search (FTS5 BM25), always filtered by the caller's scope and sensitivity ceiling in SQL (§6.6).

use crate::{sens, Result, Store};
use know_core::{Scope, ScopeFilter, Sensitivity, Taint};
use rusqlite::types::Value;
use rusqlite::OptionalExtension;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Hit {
    pub unit_id: i64,
    pub document_path: Option<String>,
    pub block_ref: Option<String>,
    pub title: String,
    pub snippet: String,
    pub score: f64,
    pub provenance: String,
    #[serde(skip)]
    pub taint: Taint,
    pub taint_kinds: Vec<&'static str>,
    #[serde(skip)]
    pub sensitivity: Sensitivity,
    pub in_facts: bool,
    /// `bm25`, or `recentes` when every term is so frequent that BM25 carries no signal.
    pub ranking: &'static str,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct EntityHit {
    pub entity_id: String,
    pub name: String,
    pub kind: String,
}

/// Turns free text into an FTS5 query of quoted terms (AND), so the person's text is never FTS syntax.
pub fn fts_query(q: &str) -> Option<String> {
    let terms: Vec<String> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || ('\u{300}'..='\u{36f}').contains(&c)))
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\""))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn scope_params(filter: &ScopeFilter, first: usize) -> (String, Vec<Value>) {
    let scopes: Vec<String> = filter.scopes().iter().map(Scope::to_string).collect();
    let ph: Vec<String> = (0..scopes.len())
        .map(|i| format!("?{}", first + i))
        .collect();
    (
        if ph.is_empty() {
            "NULL".to_owned()
        } else {
            ph.join(", ")
        },
        scopes.into_iter().map(Value::Text).collect(),
    )
}

impl Store {
    /// BM25 over the units the caller may see. The FTS index drives the query (`CROSS JOIN` keeps SQLite from
    /// starting at the units' scope index and re-running the match per row), and snippets are built only for the
    /// returned rows.
    pub fn search(&self, q: &str, filter: &ScopeFilter, limit: usize) -> Result<Vec<Hit>> {
        let Some(m) = fts_query(q) else {
            return Ok(Vec::new());
        };
        let ranking = self.ranking_for(q)?;
        let ranked = self.ranked_ids(&m, filter, limit, ranking)?;
        let mut detail = self.conn().prepare_cached(
            "SELECT d.path, u.block_ref, u.title, u.provenance, u.taint, u.sensitivity, u.in_facts
             FROM units u LEFT JOIN documents d ON d.id = u.document_id WHERE u.id = ?1",
        )?;
        let mut snip = self.conn().prepare_cached(
            "SELECT snippet(text_fts, 1, '[', ']', '…', 12) FROM text_fts WHERE text_fts MATCH ?1 AND rowid = ?2",
        )?;
        let mut out = Vec::with_capacity(ranked.len());
        for (id, score) in ranked {
            let snippet: String = snip.query_row(rusqlite::params![m, id], |r| r.get(0))?;
            let hit = detail.query_row([id], |r| {
                let taint = Taint::from_bits(r.get::<_, i64>(4)? as u8);
                Ok(Hit {
                    unit_id: id,
                    document_path: r.get(0)?,
                    block_ref: r.get(1)?,
                    title: r.get(2)?,
                    snippet: snippet.clone(),
                    score: -score,
                    provenance: r.get(3)?,
                    taint,
                    taint_kinds: taint.names(),
                    sensitivity: sens(r.get(5)?),
                    in_facts: r.get(6)?,
                    ranking: ranking.as_str(),
                })
            })?;
            out.push(hit);
        }
        Ok(out)
    }

    /// Entity names and aliases by trigram (typos, partial names). Needs at least 3 characters.
    pub fn search_entities(
        &self,
        q: &str,
        filter: &ScopeFilter,
        limit: usize,
    ) -> Result<Vec<EntityHit>> {
        let q = q.trim();
        if q.chars().count() < 3 {
            return Ok(Vec::new());
        }
        let (ph, scopes) = scope_params(filter, 4);
        let sql = format!(
            "SELECT e.id, e.name, e.kind FROM name_fts CROSS JOIN entity_names n ON n.rowid = name_fts.rowid
             JOIN entities e ON e.id = n.entity_id
             WHERE name_fts MATCH ?1 AND e.sensitivity <= ?2 AND e.scope IN ({ph})
             ORDER BY rank LIMIT ?3"
        );
        let mut params: Vec<Value> = vec![
            Value::Text(format!("\"{}\"", q.replace('"', "\"\""))),
            Value::Integer(filter.max_sensitivity().level()),
            Value::Integer(limit as i64),
        ];
        params.extend(scopes);
        let mut st = self.conn().prepare_cached(&sql)?;
        let rows = st
            .query_map(rusqlite::params_from_iter(params), |r| {
                Ok(EntityHit {
                    entity_id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every scope present in the database (the person's own view).
    pub fn all_scopes(&self) -> Result<Vec<Scope>> {
        let mut st = self.conn().prepare(
            "SELECT scope FROM units UNION SELECT scope FROM entities UNION SELECT scope FROM assertions",
        )?;
        let v = st
            .query_map([], |r| r.get::<_, String>(0))?
            .filter_map(|s| s.ok().and_then(|s| s.parse().ok()))
            .collect();
        Ok(v)
    }
}

/// How a query is ordered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ranking {
    Bm25,
    /// Every term is in more than [`FREQUENT_SHARE`] of the units: BM25's idf is ~0 for all of them (FTS5 clamps it),
    /// the order would carry no signal and scoring every match costs O(matches). The most recent matches come first.
    Recent,
}

impl Ranking {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bm25 => "bm25",
            Self::Recent => "recentes",
        }
    }
}

/// Share of the units above which a term is "frequent" (a stop word for this database).
pub const FREQUENT_SHARE: f64 = 0.30;

/// Terms as the `unicode61 remove_diacritics 2` tokenizer stores them.
pub fn fts_terms(q: &str) -> Vec<String> {
    q.split(|c: char| !(c.is_alphanumeric() || c == '_' || ('\u{300}'..='\u{36f}').contains(&c)))
        .filter(|t| !t.is_empty())
        .map(know_core::fold)
        .collect()
}

impl Store {
    /// BM25 unless every term of the query is frequent.
    pub fn ranking_for(&self, q: &str) -> Result<Ranking> {
        let terms = fts_terms(q);
        if terms.is_empty() {
            return Ok(Ranking::Bm25);
        }
        let n: i64 = self
            .conn()
            .prepare_cached("SELECT coalesce(max(id), 0) FROM units")?
            .query_row([], |r| r.get(0))?;
        if n < 1000 {
            return Ok(Ranking::Bm25);
        }
        let mut st = self
            .conn()
            .prepare_cached("SELECT doc FROM text_vocab WHERE term = ?1")?;
        for t in &terms {
            let df: i64 = st.query_row([t], |r| r.get(0)).optional()?.unwrap_or(0);
            if (df as f64) <= FREQUENT_SHARE * n as f64 {
                return Ok(Ranking::Bm25);
            }
        }
        Ok(Ranking::Recent)
    }

    /// The ids (and scores) of the best `limit` units the caller may see. First the FTS5 index orders candidates
    /// by itself (rank or rowid), then the caller's filter is applied; when the filter leaves fewer than `limit` of
    /// those, the exact filtered query runs. The FTS index always drives (`CROSS JOIN`): starting at the units'
    /// scope index would re-run the match per row.
    fn ranked_ids(
        &self,
        m: &str,
        filter: &ScopeFilter,
        limit: usize,
        ranking: Ranking,
    ) -> Result<Vec<(i64, f64)>> {
        let fetch = (limit * 8).max(64);
        let (top_sql, order) = match ranking {
            Ranking::Bm25 => (
                "SELECT rowid, rank FROM text_fts WHERE text_fts MATCH ?1 AND rank MATCH 'bm25(5.0, 1.0)'
                 ORDER BY rank LIMIT ?2",
                "bm25(text_fts, 5.0, 1.0)",
            ),
            // newest first, but external content after the person's own (§14.14: taint demotes)
            Ranking::Recent => (
                "SELECT rowid, 0.0 FROM text_fts WHERE text_fts MATCH ?1 ORDER BY rowid DESC LIMIT ?2",
                "(u.taint <> 0) * 9.0e18 - text_fts.rowid",
            ),
        };
        let mut top = self.conn().prepare_cached(top_sql)?;
        let cands = top
            .query_map(rusqlite::params![m, fetch as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let allowed: std::collections::HashSet<String> =
            filter.scopes().iter().map(Scope::to_string).collect();
        let mut visible = self
            .conn()
            .prepare_cached("SELECT scope, sensitivity, taint FROM units WHERE id = ?1")?;
        let mut ranked = Vec::with_capacity(limit);
        let mut tainted = Vec::new();
        for (id, score) in &cands {
            let (scope, sensitivity, taint): (String, i64, i64) =
                visible.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            if allowed.contains(&scope) && sensitivity <= filter.max_sensitivity().level() {
                if ranking == Ranking::Recent && taint != 0 {
                    // demoted: only used if the window ends without enough of the person's own
                    tainted.push((*id, *score));
                    continue;
                }
                ranked.push((*id, *score));
                if ranked.len() == limit {
                    return Ok(ranked);
                }
            }
        }
        if cands.len() < fetch {
            ranked.extend(tainted.into_iter().take(limit - ranked.len()));
            return Ok(ranked);
        }
        let (ph, scopes) = scope_params(filter, 4);
        let sql = format!(
            "SELECT text_fts.rowid, {order} AS s
             FROM text_fts CROSS JOIN units u ON u.id = text_fts.rowid
             WHERE text_fts MATCH ?1 AND u.sensitivity <= ?2 AND u.scope IN ({ph})
             ORDER BY s LIMIT ?3"
        );
        let mut params: Vec<Value> = vec![
            Value::Text(m.to_owned()),
            Value::Integer(filter.max_sensitivity().level()),
            Value::Integer(limit as i64),
        ];
        params.extend(scopes);
        let mut st = self.conn().prepare_cached(&sql)?;
        let v = st
            .query_map(rusqlite::params_from_iter(params), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_is_never_fts_syntax() {
        assert_eq!(
            super::fts_query("orla OR \"x\" NEAR(a b)").unwrap(),
            "\"orla\" \"OR\" \"x\" \"NEAR\" \"a\" \"b\""
        );
        assert_eq!(super::fts_query("  -*() "), None);
        assert_eq!(super::fts_query("reunião").unwrap(), "\"reunião\"");
    }
}
