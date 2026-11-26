//! Forgetting is deleting for real (docs/PLANO.md §14.9, AGENTS.md).
//!
//! [`cascade`] removes, in the caller's transaction, a set of root nodes and everything derived **only** from them:
//! a child goes when all its parents in `derivations` are gone; an entity takes the assertions about it; an
//! assertion takes its evidence; a document takes its units, blocks, links, tags, properties, quarantine rows and
//! the engine's last write of it. Survivors that lost evidence get their confidence recomputed. With `tombstone`,
//! each root leaves a content-free key (SHA-256) so it is not learned again.
//!
//! [`crate::Store::forget`] wraps it in one transaction and then runs `wal_checkpoint(TRUNCATE)`; with
//! `secure_delete=ON` and the FTS5 `secure-delete` option, the forgotten text is gone from the database file, the
//! WAL and the FTS shadow tables (proved by `tests/forget_bytes.rs`).

use crate::{recompute_confidence, tombstone_key, NodeRef, Result, Store};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ForgetReport {
    pub documents: usize,
    pub entities: usize,
    pub assertions: usize,
    pub evidence: usize,
    pub units: usize,
    pub recomputed: usize,
    pub tombstones: usize,
    /// The rows are deleted (committed); the page cleanup (FTS merge, WAL truncation) could not finish yet.
    pub cleanup_pending: bool,
}

fn children(conn: &Connection, n: &NodeRef) -> Result<Vec<NodeRef>> {
    let mut out = Vec::new();
    let mut st = conn.prepare_cached(
        "SELECT child_kind, child_id FROM derivations WHERE parent_kind = ?1 AND parent_id = ?2",
    )?;
    for r in st.query_map(params![n.kind(), n.id()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (k, id) = r?;
        if let Some(c) = NodeRef::from_parts(&k, &id) {
            out.push(c);
        }
    }
    Ok(out)
}

fn parents(conn: &Connection, n: &NodeRef) -> Result<Vec<NodeRef>> {
    let mut out = Vec::new();
    let mut st = conn.prepare_cached(
        "SELECT parent_kind, parent_id FROM derivations WHERE child_kind = ?1 AND child_id = ?2",
    )?;
    for r in st.query_map(params![n.kind(), n.id()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (k, id) = r?;
        if let Some(c) = NodeRef::from_parts(&k, &id) {
            out.push(c);
        }
    }
    Ok(out)
}

fn ids(conn: &Connection, sql: &str, p: &dyn rusqlite::ToSql) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(sql)?;
    let v = st
        .query_map([p], |r| r.get::<_, rusqlite::types::Value>(0))?
        .map(|v| {
            v.map(|v| match v {
                rusqlite::types::Value::Integer(i) => i.to_string(),
                rusqlite::types::Value::Text(s) => s,
                _ => String::new(),
            })
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(v)
}

/// The closure of what goes with `roots`.
pub fn closure(conn: &Connection, roots: &[NodeRef]) -> Result<BTreeSet<NodeRef>> {
    let mut removed: BTreeSet<NodeRef> = roots.iter().cloned().collect();
    let mut queue: Vec<NodeRef> = roots.to_vec();
    while let Some(n) = queue.pop() {
        let add = |c: NodeRef, removed: &mut BTreeSet<NodeRef>, queue: &mut Vec<NodeRef>| {
            if removed.insert(c.clone()) {
                queue.push(c);
            }
        };
        for c in children(conn, &n)? {
            if removed.contains(&c) {
                continue;
            }
            if parents(conn, &c)?.iter().all(|p| removed.contains(p)) {
                add(c, &mut removed, &mut queue);
            }
        }
        match &n {
            NodeRef::Document(d) => {
                for u in ids(conn, "SELECT id FROM units WHERE document_id = ?1", d)? {
                    add(
                        NodeRef::Unit(u.parse().unwrap_or_default()),
                        &mut removed,
                        &mut queue,
                    );
                }
            }
            NodeRef::Entity(e) => {
                for a in ids(
                    conn,
                    "SELECT id FROM assertions WHERE subject_id = ?1 OR object_id = ?1",
                    e,
                )? {
                    add(NodeRef::Assertion(a), &mut removed, &mut queue);
                }
                // the notes it stands for: the person's note that defines it and the generated notes that mirror it
                // (search shows the entity's id next to its note; forgetting it must take the note's text too)
                for d in ids(conn, "SELECT id FROM documents WHERE entity_id = ?1", e)? {
                    add(
                        NodeRef::Document(d.parse().unwrap_or_default()),
                        &mut removed,
                        &mut queue,
                    );
                }
            }
            NodeRef::Assertion(a) => {
                for ev in ids(conn, "SELECT id FROM evidence WHERE assertion_id = ?1", a)? {
                    add(NodeRef::Evidence(ev), &mut removed, &mut queue);
                }
            }
            NodeRef::Unit(_) | NodeRef::Evidence(_) | NodeRef::Quarantine(_) => {}
        }
    }
    Ok(removed)
}

/// What else identifies a forgotten root, so an edited copy is not learned back: a note's place in its vault,
/// an entity's aliases.
fn identity_tombstones(conn: &Connection, n: &NodeRef) -> Result<Vec<(String, String)>> {
    Ok(match n {
        NodeRef::Document(d) => conn
            .query_row(
                "SELECT vault_id, path_norm FROM documents WHERE id = ?1",
                [d],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(v, p)| vec![("document_path".to_owned(), format!("{v}:{p}"))])
            .unwrap_or_default(),
        NodeRef::Entity(e) => {
            let mut st = conn.prepare_cached("SELECT alias FROM aliases WHERE entity_id = ?1")?;
            let v = st
                .query_map([e], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            v.into_iter()
                .map(|a| ("alias".to_owned(), know_core::norm(&a)))
                .collect()
        }
        _ => Vec::new(),
    })
}

fn tombstone_for(conn: &Connection, n: &NodeRef) -> Result<Option<(String, String)>> {
    Ok(match n {
        NodeRef::Document(d) => conn
            .query_row("SELECT sha256 FROM documents WHERE id = ?1", [d], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|s| ("document".to_owned(), s)),
        NodeRef::Entity(e) => conn
            .query_row("SELECT name FROM entities WHERE id = ?1", [e], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|s| ("entity".to_owned(), know_core::norm(&s))),
        NodeRef::Assertion(a) => conn
            .query_row("SELECT text FROM assertions WHERE id = ?1", [a], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|s| ("assertion".to_owned(), know_core::norm(&s))),
        NodeRef::Unit(u) => conn
            .query_row("SELECT body FROM units WHERE id = ?1", [u], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|s| ("unit".to_owned(), know_core::norm(&s))),
        NodeRef::Quarantine(q) => conn
            .query_row("SELECT excerpt FROM quarantine WHERE id = ?1", [q], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|s| ("quarantine".to_owned(), know_core::norm(&s))),
        NodeRef::Evidence(_) => None,
    })
}

/// Deletes `roots` and their closure inside the current transaction. `extra_tombstones` are `(kind, key)` pairs
/// to record as well (for example a vault path the person asked never to read again).
pub fn cascade(
    conn: &Connection,
    roots: &[NodeRef],
    tombstone: bool,
    extra_tombstones: &[(String, String)],
) -> Result<ForgetReport> {
    let mut rep = ForgetReport::default();
    if tombstone {
        let now = know_core::time::now_ns();
        let mut keys: Vec<(String, String)> = extra_tombstones.to_vec();
        for r in roots {
            if let Some(k) = tombstone_for(conn, r)? {
                keys.push(k);
            }
            keys.extend(identity_tombstones(conn, r)?);
        }
        for (k, v) in keys {
            rep.tombstones += conn.execute(
                "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, ?2, ?3)",
                params![tombstone_key(conn, &k, &v)?, k, now],
            )?;
        }
    }
    let removed = closure(conn, roots)?;
    if tombstone {
        // every text unit that goes leaves its content-free key: a copy left in the vault (a mirror the person
        // edited, the same paragraph in another note) is not indexed again
        let now = know_core::time::now_ns();
        for n in &removed {
            // every assertion that goes leaves its key too: whatever re-derives it (an import of the agent's
            // Memória, a sync) does not learn it back
            if let NodeRef::Assertion(a) = n {
                if let Some(text) = conn
                    .query_row("SELECT text FROM assertions WHERE id = ?1", [a], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?
                {
                    rep.tombstones += conn.execute(
                        "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, 'assertion', ?2)",
                        params![tombstone_key(conn, "assertion", &know_core::norm(&text))?, now],
                    )?;
                }
            }
            if let NodeRef::Unit(u) = n {
                // in a generated mirror only the engine's claim lines (`^c-…`) are tombstoned: the rest is the
                // person's own text
                if let Some(body) = conn
                    .query_row(
                        "SELECT u.body FROM units u LEFT JOIN documents d ON d.id = u.document_id
                         WHERE u.id = ?1 AND (d.kind IS NOT 'gerada' OR u.block_ref LIKE 'c-%')",
                        [u],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    if !body.trim().is_empty() {
                        rep.tombstones += conn.execute(
                            "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, 'unit', ?2)",
                            params![tombstone_key(conn, "unit", &know_core::norm(&body))?, now],
                        )?;
                    }
                }
            }
        }
    }
    let removed_assertions: HashSet<String> = removed
        .iter()
        .filter_map(|n| match n {
            NodeRef::Assertion(a) => Some(a.clone()),
            _ => None,
        })
        .collect();
    let mut touched: HashSet<String> = HashSet::new();
    for n in &removed {
        match n {
            NodeRef::Evidence(e) => {
                if let Some(a) = conn
                    .query_row(
                        "SELECT assertion_id FROM evidence WHERE id = ?1",
                        [e],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    if !removed_assertions.contains(&a) {
                        touched.insert(a);
                    }
                }
                rep.evidence += conn.execute("DELETE FROM evidence WHERE id = ?1", [e])?;
            }
            NodeRef::Unit(u) => {
                rep.units += conn.execute("DELETE FROM units WHERE id = ?1", [u])?
            }
            NodeRef::Quarantine(q) => {
                conn.execute("DELETE FROM quarantine WHERE id = ?1", [q])?;
            }
            _ => {}
        }
    }
    for a in &removed_assertions {
        rep.assertions += conn.execute("DELETE FROM assertions WHERE id = ?1", [a])?;
    }
    for n in &removed {
        if let NodeRef::Entity(e) = n {
            // its mirrors the engine wrote (synced or not): the reviews that name them, then the write records
            conn.execute(
                "DELETE FROM reviews WHERE ref IN (SELECT 'doc:' || path FROM vault_writes WHERE entity_id = ?1)",
                [e],
            )?;
            conn.execute("DELETE FROM vault_writes WHERE entity_id = ?1", [e])?;
            rep.entities += conn.execute("DELETE FROM entities WHERE id = ?1", [e])?;
        }
    }
    for n in &removed {
        if let NodeRef::Document(d) = n {
            conn.execute(
                "DELETE FROM vault_writes WHERE (vault_id, path) IN (SELECT vault_id, path FROM documents WHERE id = ?1)",
                [d],
            )?;
            // fusion proposals and person-edit requests name the document by path
            conn.execute(
                "DELETE FROM reviews WHERE ref = (SELECT 'doc:' || path FROM documents WHERE id = ?1)",
                [d],
            )?;
            rep.documents += conn.execute("DELETE FROM documents WHERE id = ?1", [d])?;
        }
    }
    for n in &removed {
        // two statements: an OR across the primary key and the parent index would scan the table
        conn.prepare_cached("DELETE FROM derivations WHERE child_kind = ?1 AND child_id = ?2")?
            .execute(params![n.kind(), n.id()])?;
        conn.prepare_cached("DELETE FROM derivations WHERE parent_kind = ?1 AND parent_id = ?2")?
            .execute(params![n.kind(), n.id()])?;
        conn.execute("DELETE FROM reviews WHERE ref = ?1", [n.id()])?;
    }
    for a in touched {
        if conn
            .query_row("SELECT 1 FROM assertions WHERE id = ?1", [&a], |_| Ok(()))
            .optional()?
            .is_some()
        {
            recompute_confidence(conn, &a)?;
            rep.recomputed += 1;
        }
    }
    Ok(rep)
}

impl Store {
    /// Forgets `target` and everything derived only from it, in one transaction, leaves a tombstone, and truncates
    /// the WAL so no copy of the forgotten pages stays behind.
    pub fn forget(&mut self, target: &NodeRef) -> Result<ForgetReport> {
        let mut rep =
            self.tx(|tx| cascade(tx.query_conn(), std::slice::from_ref(target), true, &[]))?;
        // committed: from here on it is forgotten; what is left is cleaning the pages, never an error
        rep.cleanup_pending = !self.finish_cleanup().unwrap_or(false);
        Ok(rep)
    }

    /// What would go with `target` (shown to the person before she confirms).
    pub fn forget_preview(&self, target: &NodeRef) -> Result<BTreeSet<NodeRef>> {
        closure(self.conn(), std::slice::from_ref(target))
    }

    /// After deletions: merge the FTS segments (so no old segment page keeps a term) and truncate the WAL,
    /// retrying while a reader holds old frames (up to ~2 s). `Ok(false)` leaves the cleanup pending (recorded in
    /// `meta`, retried by the service and by the next forget); the deleted rows are gone either way.
    pub fn finish_cleanup(&mut self) -> Result<bool> {
        // `optimize` alone is a no-op on an index that is already one segment, and secure-delete leaves that
        // segment's page keys (`*_idx`, prefixes of the deleted terms) in place. A one-term row at rowid -1 makes a
        // second segment, so `optimize` really rewrites the index; the row is then deleted again.
        let mut done = self
            .conn()
            .execute_batch(
                "INSERT INTO text_fts(rowid, title, body) VALUES (-1, '', 'kalangoreescrita');
                 INSERT INTO text_fts(text_fts) VALUES ('optimize');
                 INSERT INTO text_fts(text_fts, rowid, title, body) VALUES ('delete', -1, '', 'kalangoreescrita');
                 INSERT INTO name_fts(rowid, names) VALUES (-1, 'kalangoreescrita');
                 INSERT INTO name_fts(name_fts) VALUES ('optimize');
                 INSERT INTO name_fts(name_fts, rowid, names) VALUES ('delete', -1, 'kalangoreescrita');",
            )
            .is_ok();
        if done {
            done = false;
            // short waits per attempt: the default 5 s busy timeout would make 20 attempts take minutes
            let _ = self
                .conn()
                .busy_timeout(std::time::Duration::from_millis(20));
            for _ in 0..20 {
                if self.checkpoint_truncate().is_ok() {
                    done = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let _ = self.conn().busy_timeout(std::time::Duration::from_secs(5));
        }
        let flag = if done { "0" } else { "1" };
        let _ = self.conn().execute(
            "INSERT INTO meta(key, value) VALUES ('cleanup_pending', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [flag],
        );
        if done {
            let _ = self.checkpoint_truncate();
        }
        Ok(done)
    }

    /// A cleanup left pending by an earlier forget.
    pub fn cleanup_pending(&self) -> Result<bool> {
        Ok(self.meta("cleanup_pending")?.as_deref() == Some("1"))
    }
}
