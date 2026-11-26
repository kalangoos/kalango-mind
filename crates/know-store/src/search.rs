//! Text search (FTS5 BM25), always filtered by the caller's scope and sensitivity ceiling in SQL (§6.6).

use crate::{sens, Result, Store};
use know_core::{Scope, ScopeFilter, Sensitivity, Taint};
use rusqlite::types::Value;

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
    pub fn search(&self, q: &str, filter: &ScopeFilter, limit: usize) -> Result<Vec<Hit>> {
        let Some(m) = fts_query(q) else {
            return Ok(Vec::new());
        };
        let (ph, scopes) = scope_params(filter, 4);
        let sql = format!(
            "SELECT u.id, d.path, u.block_ref, u.title,
                    snippet(text_fts, 1, '[', ']', '…', 12), bm25(text_fts, 5.0, 1.0) AS s,
                    u.provenance, u.taint, u.sensitivity, u.in_facts
             FROM text_fts JOIN units u ON u.id = text_fts.rowid
             LEFT JOIN documents d ON d.id = u.document_id
             WHERE text_fts MATCH ?1 AND u.sensitivity <= ?2 AND u.scope IN ({ph})
             ORDER BY s LIMIT ?3"
        );
        let mut params: Vec<Value> = vec![
            Value::Text(m),
            Value::Integer(filter.max_sensitivity().level()),
            Value::Integer(limit as i64),
        ];
        params.extend(scopes);
        let mut st = self.conn().prepare_cached(&sql)?;
        let rows = st
            .query_map(rusqlite::params_from_iter(params), |r| {
                let taint = Taint::from_bits(r.get::<_, i64>(7)? as u8);
                Ok(Hit {
                    unit_id: r.get(0)?,
                    document_path: r.get(1)?,
                    block_ref: r.get(2)?,
                    title: r.get(3)?,
                    snippet: r.get(4)?,
                    score: -r.get::<_, f64>(5)?,
                    provenance: r.get(6)?,
                    taint,
                    taint_kinds: taint.names(),
                    sensitivity: sens(r.get(8)?),
                    in_facts: r.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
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
            "SELECT e.id, e.name, e.kind FROM name_fts JOIN entities e ON e.id = name_fts.entity_id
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
