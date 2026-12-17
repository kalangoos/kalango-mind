//! Text search (FTS5 BM25), always filtered by the caller's scope and sensitivity ceiling in SQL (§6.6).

use crate::{sens, Result, Store, StoreError};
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

/// Time one search may take.
pub const SEARCH_BUDGET: std::time::Duration = std::time::Duration::from_millis(800);

fn too_slow() -> StoreError {
    StoreError::Refused(know_core::i18n::tr("The search took too long").to_owned())
}

fn is_token_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || ('\u{300}'..='\u{36f}').contains(&c)
}

/// Token byte ranges of `s` (same split as [`fts_terms`]).
fn token_ranges(s: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut start: Option<usize> = None;
    let mut it = s.char_indices();
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        loop {
            match it.next() {
                Some((i, c)) if is_token_char(c) => {
                    start.get_or_insert(i);
                }
                Some((i, _)) => {
                    if let Some(st) = start.take() {
                        return Some((st, i));
                    }
                }
                None => {
                    done = true;
                    return start.take().map(|st| (st, s.len()));
                }
            }
        }
    })
}

/// Longest stretch of text kept before and after the first match.
const SNIPPET_BEFORE: usize = 60;
const SNIPPET_AFTER: usize = 200;

/// A short excerpt around the first query term in `body`, the terms in `[ ]`; linear in the text up to the first
/// match and constant after it, whatever the number of matches.
fn make_snippet(body: &str, terms: &std::collections::HashSet<String>) -> String {
    let first = token_ranges(body).find(|&(a, b)| terms.contains(&know_core::fold(&body[a..b])));
    let at = first.map_or(0, |(a, _)| a);
    let mut from = at.saturating_sub(SNIPPET_BEFORE);
    while !body.is_char_boundary(from) {
        from -= 1;
    }
    let mut to = (at + SNIPPET_AFTER).min(body.len());
    while !body.is_char_boundary(to) {
        to += 1;
    }
    let win = &body[from..to];
    let mut out = String::with_capacity(win.len() + 8);
    if from > 0 {
        out.push('…');
    }
    let mut last = 0;
    for (a, b) in token_ranges(win) {
        if terms.contains(&know_core::fold(&win[a..b])) {
            out.push_str(&win[last..a]);
            out.push('[');
            out.push_str(&win[a..b]);
            out.push(']');
            last = b;
        }
    }
    out.push_str(&win[last..]);
    if to < body.len() {
        out.push('…');
    }
    out.replace('\n', " ")
}

/// The excerpts that match `m` that a caller who does not see everything may see (`scopes`, its effective ones), as a
/// subquery of unit ids (`id`) and its parameters. Its time never depends on what the caller may not see, so it never
/// tells how many hidden excerpts hold a word: the person's own scope, not sensitive (what every agent's grant
/// reaches), is searched in an index that holds only that (`reach_fts`); any other scope of the grant (an agent's own)
/// is gone through one excerpt of it at a time, looked up by id in the whole index. A hidden excerpt is never read.
pub(crate) fn reachable(filter: &ScopeFilter, scopes: &[String], m: &str) -> (String, Vec<Value>) {
    let level = filter.max_sensitivity();
    let personal = Scope::Personal.to_string();
    let mut parts = Vec::new();
    let mut p = Vec::new();
    let mut rest: Vec<&String> = scopes.iter().collect();
    if level == Sensitivity::Personal && rest.contains(&&personal) {
        parts.push("SELECT rowid AS id FROM reach_fts WHERE reach_fts MATCH ?".to_owned());
        p.push(Value::Text(m.to_owned()));
        rest.retain(|s| **s != personal);
    }
    if !rest.is_empty() {
        parts.push(format!(
            "SELECT x.id AS id FROM units x WHERE x.scope IN ({}) AND x.sensitivity <= ? \
             AND EXISTS (SELECT 1 FROM text_fts WHERE text_fts MATCH ? AND text_fts.rowid = x.id)",
            vec!["?"; rest.len()].join(", ")
        ));
        p.extend(rest.iter().map(|s| Value::Text((*s).clone())));
        p.push(Value::Integer(level.level()));
        p.push(Value::Text(m.to_owned()));
    }
    if parts.is_empty() {
        return ("SELECT NULL AS id WHERE 0".to_owned(), Vec::new());
    }
    (parts.join(" UNION ALL "), p)
}

/// Where a name search reads its names and how it matches them (`?`: the trigram query): the person goes through the
/// name index; anyone else starts at the entities it may see (the conditions on `e` come first) and looks each one's
/// names up by id, so the time never tells how many hidden names hold the letters.
pub(crate) fn name_source(whole: bool) -> (&'static str, &'static str) {
    if whole {
        (
            "FROM name_fts CROSS JOIN entity_names n ON n.rowid = name_fts.rowid JOIN entities e ON e.id = n.entity_id",
            "name_fts MATCH ?",
        )
    } else {
        (
            "FROM entities e CROSS JOIN entity_names n ON n.entity_id = e.id",
            "EXISTS (SELECT 1 FROM name_fts WHERE name_fts MATCH ? AND name_fts.rowid = n.rowid)",
        )
    }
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

/// [`fts_query`] with the terms joined by `OR`: any of them matches (each still a quoted phrase, so nothing in `q`
/// is FTS5 syntax). At most [`ANY_TERMS`] distinct terms, the longest first (short words say least).
pub fn fts_query_any(q: &str) -> Option<String> {
    let all: Vec<&str> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || ('\u{300}'..='\u{36f}').contains(&c)))
        .filter(|t| !t.is_empty())
        .collect();
    // words that match almost every note ("o", "de", "que", "uma") say nothing: left out; when nothing else is
    // there ("é o"), there is no search (any of them would match the whole vault)
    let telling = |t: &&str| {
        let f = know_core::fold(t);
        f.chars().count() >= 3 && !ANY_STOP_WORDS.contains(&f.as_str())
    };
    let mut terms: Vec<&str> = all.iter().copied().filter(telling).collect();
    terms.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));
    // the index folds accents and case: so does the list of terms
    let mut seen = std::collections::HashSet::new();
    let terms: Vec<String> = terms
        .into_iter()
        .filter(|t| seen.insert(know_core::fold(t)))
        .take(ANY_TERMS)
        .map(|t| format!("\"{t}\""))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

/// Words of three letters or more (folded) that a question carries and almost every note has (pt-BR and en).
const ANY_STOP_WORDS: &[&str] = &[
    "que", "qual", "quais", "quem", "como", "onde", "quando", "por", "porque", "para", "pra",
    "com", "sem", "uma", "uns", "umas", "dos", "das", "nos", "nas", "pelo", "pela", "pelos",
    "pelas", "num", "numa", "seu", "sua", "seus", "suas", "meu", "minha", "meus", "minhas", "ele",
    "ela", "eles", "elas", "voce", "isso", "isto", "esse", "essa", "este", "aquilo", "mais",
    "muito", "tem", "ter", "sao", "foi", "ser", "estar", "esta", "nao", "sim", "the", "and", "for",
    "with", "what", "which", "who", "how", "where", "when", "why", "you", "your", "this", "that",
    "are", "was", "has", "have", "not",
];

/// The most terms an "any of the words" search matches on.
pub const ANY_TERMS: usize = 12;

pub(crate) fn scope_params(filter: &ScopeFilter, first: usize) -> (String, Vec<Value>) {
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
        self.search_within(q, filter, limit, SEARCH_BUDGET)
    }

    /// [`Store::search`] with its own time budget: when it runs out the search stops with an error ("the search took
    /// too long") instead of holding the service (SQL statements are interrupted by a watchdog thread, the loops
    /// over candidates and hits check the clock).
    pub fn search_within(
        &self,
        q: &str,
        filter: &ScopeFilter,
        limit: usize,
        budget: std::time::Duration,
    ) -> Result<Vec<Hit>> {
        let Some(m) = fts_query(q) else {
            return Ok(Vec::new());
        };
        self.with_budget(budget, |deadline| {
            self.search_inner(q, &m, filter, limit, deadline)
        })
    }

    /// Runs `f` under a time budget: a watchdog interrupts the running SQL statement when it ends, and `f` gets the
    /// deadline for its own loops. The overrun is reported as "the search took too long".
    pub(crate) fn with_budget<T>(
        &self,
        budget: std::time::Duration,
        f: impl FnOnce(std::time::Instant) -> Result<T>,
    ) -> Result<T> {
        let deadline = std::time::Instant::now() + budget;
        // a watchdog interrupts the running SQL statement when the budget ends
        let handle = self.conn().get_interrupt_handle();
        let (done, waiting) = std::sync::mpsc::channel::<()>();
        let dog = std::thread::spawn(move || {
            if waiting.recv_timeout(budget) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                // SQLite forgets an interrupt that lands between two statements, so it is repeated until the
                // search is over
                loop {
                    handle.interrupt();
                    let wait = waiting.recv_timeout(std::time::Duration::from_millis(1));
                    if !matches!(wait, Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
                        break;
                    }
                }
            }
        });
        let r = f(deadline);
        let _ = done.send(());
        let _ = dog.join();
        match r {
            Err(StoreError::Sql(rusqlite::Error::SqliteFailure(e, _)))
                if e.code == rusqlite::ErrorCode::OperationInterrupted =>
            {
                Err(too_slow())
            }
            r => r,
        }
    }

    pub(crate) fn search_inner(
        &self,
        q: &str,
        m: &str,
        filter: &ScopeFilter,
        limit: usize,
        deadline: std::time::Instant,
    ) -> Result<Vec<Hit>> {
        // (BM25 and the choice of it count every note: only for the person, who sees them all)
        let ranking = if filter.sees_everything() {
            self.ranking_for(q)?
        } else {
            Ranking::Recent
        };
        let ranked = self.ranked_ids(m, filter, limit, ranking)?;
        self.hits_for(ranked, q, ranking, filter, deadline)
    }

    /// The hits (snippets built only here) for ranked unit ids.
    pub(crate) fn hits_for(
        &self,
        ranked: Vec<(i64, f64)>,
        q: &str,
        ranking: Ranking,
        filter: &ScopeFilter,
        deadline: std::time::Instant,
    ) -> Result<Vec<Hit>> {
        // the excerpt's note path only when the caller may see the note
        let (ph, scopes) = scope_params(filter, 3);
        let mut detail = self.conn().prepare_cached(&format!(
            "SELECT d.path, u.block_ref, u.title, u.provenance, u.taint, u.sensitivity, u.in_facts
             FROM units u LEFT JOIN documents d ON d.id = u.document_id AND d.sensitivity <= ?2
               AND d.scope IN ({ph})
             WHERE u.id = ?1"
        ))?;
        let level = Value::Integer(filter.max_sensitivity().level());
        let mut body = self
            .conn()
            .prepare_cached("SELECT body FROM units WHERE id = ?1")?;
        let terms: std::collections::HashSet<String> = fts_terms(q).into_iter().collect();
        let mut out = Vec::with_capacity(ranked.len());
        for (id, score) in ranked {
            if std::time::Instant::now() >= deadline {
                return Err(too_slow());
            }
            // built here, not by FTS5's snippet(): that one is quadratic in the matches inside one unit (a 1 MB
            // note of "a a a a" took over a minute); this scans up to the first match and cuts a small window
            let text: String = body.query_row([id], |r| r.get(0))?;
            let snippet = make_snippet(&text, &terms);
            let p: Vec<Value> = [Value::Integer(id), level.clone()]
                .into_iter()
                .chain(scopes.iter().cloned())
                .collect();
            let hit = detail.query_row(rusqlite::params_from_iter(p), |r| {
                let taint = Taint::from_bits(r.get::<_, i64>(4)? as u8);
                Ok(Hit {
                    unit_id: id,
                    document_path: r.get(0)?,
                    block_ref: r.get(1)?,
                    title: r.get(2)?,
                    snippet: snippet.clone(),
                    // (a score over the whole database only for the person; the order says the rest)
                    score: if filter.sees_everything() {
                        -score
                    } else {
                        0.0
                    },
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
        let (from, matching) = name_source(filter.sees_everything());
        let sql = format!(
            "SELECT e.id, e.name, e.kind {from}
             WHERE e.sensitivity <= ?2 AND e.scope IN ({ph}) AND {}
             ORDER BY {order} LIMIT ?3",
            matching.replace('?', "?1"),
            // (the trigram rank counts every name: whoever does not see everything gets the shorter names first)
            order = if filter.sees_everything() {
                "rank"
            } else {
                "length(e.name), e.name, e.id"
            }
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
        // a skip scan over each table's scope index: one step per distinct scope, never a read of every row (the
        // assertions' index is on `scope || ''`, see migration 6)
        let mut st = self.conn().prepare_cached(
            "WITH RECURSIVE
               u(v) AS (SELECT (SELECT min(scope) FROM units)
                        UNION ALL SELECT (SELECT min(scope) FROM units WHERE scope > u.v) FROM u WHERE u.v IS NOT NULL),
               e(v) AS (SELECT (SELECT min(scope) FROM entities)
                        UNION ALL SELECT (SELECT min(scope) FROM entities WHERE scope > e.v) FROM e WHERE e.v IS NOT NULL),
               a(v) AS (SELECT (SELECT min(scope || '') FROM assertions)
                        UNION ALL SELECT (SELECT min(scope || '') FROM assertions WHERE scope || '' > a.v)
                        FROM a WHERE a.v IS NOT NULL)
             SELECT v FROM u WHERE v IS NOT NULL
             UNION SELECT v FROM e WHERE v IS NOT NULL
             UNION SELECT v FROM a WHERE v IS NOT NULL",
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
        if !filter.sees_everything() {
            // (newest first, external content after: what `Ranking::Recent` orders, over what it may see only)
            let scopes: Vec<String> = filter.scopes().iter().map(Scope::to_string).collect();
            let (sub, mut params) = reachable(filter, &scopes, m);
            params.push(Value::Integer(limit as i64));
            let mut st = self.conn().prepare_cached(&format!(
                "SELECT u.id, 0.0 FROM ({sub}) AS c CROSS JOIN units u ON u.id = c.id
                 ORDER BY (u.taint <> 0), u.id DESC LIMIT ?"
            ))?;
            let v = st
                .query_map(rusqlite::params_from_iter(params), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            return Ok(v);
        }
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
    use super::*;
    use crate::Store;
    use know_core::{Scope, ScopeFilter};
    #[test]
    fn query_is_never_fts_syntax() {
        assert_eq!(
            super::fts_query("orla OR \"x\" NEAR(a b)").unwrap(),
            "\"orla\" \"OR\" \"x\" \"NEAR\" \"a\" \"b\""
        );
        assert_eq!(super::fts_query("  -*() "), None);
        assert_eq!(super::fts_query("reunião").unwrap(), "\"reunião\"");
        assert_eq!(
            super::fts_query_any("a casa OR casa\" NEAR(x)").unwrap(),
            "\"casa\" OR \"NEAR\""
        );
        assert_eq!(super::fts_query_any(" -*() "), None);
        // short and empty words are left out, unless nothing else is there; accents and case fold to one term
        assert_eq!(
            super::fts_query_any("o que é a vida de um gato?").unwrap(),
            "\"vida\" OR \"gato\""
        );
        assert_eq!(super::fts_query_any("é o"), None);
        assert_eq!(super::fts_query_any("o que é?"), None);
        assert_eq!(
            super::fts_query_any("Reunião reuniao REUNIÃO").unwrap(),
            "\"Reunião\""
        );
        let many = (0..40)
            .map(|i| format!("p{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            super::fts_query_any(&many).unwrap().matches(" OR ").count(),
            super::ANY_TERMS - 1
        );
    }

    #[test]
    fn snippet_is_cut_around_the_first_match_and_marks_terms() {
        let terms: std::collections::HashSet<String> = ["reuniao".to_owned()].into();
        let long = format!(
            "{} a Reunião de hoje {}",
            "x ".repeat(200),
            "y ".repeat(300)
        );
        let s = super::make_snippet(&long, &terms);
        assert!(s.contains("[Reunião]"), "{s}");
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(s.chars().count() < 300, "{}", s.chars().count());
        // no match (found through the title): the start of the body
        let s = super::make_snippet("começo do texto", &terms);
        assert_eq!(s, "começo do texto");
    }

    #[test]
    fn the_loop_over_hits_checks_the_clock() {
        // search_inner is called directly with a deadline that has passed, so neither the watchdog nor the final
        // check of `search_within` can be what refuses it
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(&dir.path().join("m/mind.db")).unwrap();
        s.conn()
            .execute_batch(
                "INSERT INTO units(title, body, scope, sensitivity, provenance, created_ns)
                 VALUES ('t', 'palavra alvo', 'pessoal', 0, 'vault_own', 1);",
            )
            .unwrap();
        let person = ScopeFilter::person(vec![Scope::Personal]);
        let past = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let m = fts_query("alvo").unwrap();
        let e = s.search_inner("alvo", &m, &person, 10, past).unwrap_err();
        assert!(
            e.to_string().contains("too long") || e.to_string().contains("demorou"),
            "{e}"
        );
        let ok = s.search_inner(
            "alvo",
            &m,
            &person,
            10,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
        );
        assert_eq!(ok.unwrap().len(), 1);
        let _ = &mut s;
    }

    #[test]
    fn a_score_reaches_only_the_person() {
        // whatever score a caller hands it, a hit says it only to whoever sees everything
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("m/mind.db")).unwrap();
        s.conn()
            .execute_batch(
                "INSERT INTO units(title, body, scope, sensitivity, provenance, created_ns)
                 VALUES ('t', 'palavra alvo', 'pessoal', 0, 'vault_own', 1);",
            )
            .unwrap();
        let id: i64 = s
            .conn()
            .query_row("SELECT id FROM units", [], |r| r.get(0))
            .unwrap();
        let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let score = |f: &ScopeFilter| {
            s.hits_for(vec![(id, -3.5)], "alvo", Ranking::Bm25, f, later)
                .unwrap()[0]
                .score
        };
        assert_eq!(score(&ScopeFilter::person(vec![Scope::Personal])), 3.5);
        assert_eq!(score(&ScopeFilter::agent_default("a1")), 0.0);
    }
}
