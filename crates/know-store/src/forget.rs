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
    Ok(closure_with_quotes(conn, roots, true)?.0)
}

/// [`closure`], and the link facts in it that go only because every quote of theirs went (the paragraphs their link
/// is in): the person forgot those words, not the link, so they leave no key of their own.
///
/// `forgetting`: the person forgets `roots` (not a note that left her vault, nor a copy made again): only then does
/// what agents said about a name go with it.
fn closure_with_quotes(
    conn: &Connection,
    roots: &[NodeRef],
    forgetting: bool,
) -> Result<(BTreeSet<NodeRef>, BTreeSet<String>)> {
    let mut removed: BTreeSet<NodeRef> = roots.iter().cloned().collect();
    let mut queue: Vec<NodeRef> = roots.to_vec();
    let mut quoted: HashSet<i64> = HashSet::new();
    let mut unquoted_links: BTreeSet<String> = BTreeSet::new();
    let mut lined: HashSet<String> = HashSet::new();
    loop {
        walk(conn, &mut removed, &mut queue, forgetting)?;
        // the line of each fact that goes in a mirror of its entity (`^c-…`), the engine's or one she moved out of
        // `Kalango/`, even when the mirror is not rewritten now (open in Obsidian: deferred) and the file stays as it
        // was: searched until then, and indexed again from it; and so what quotes that line goes too (a link in it is
        // a link fact of the note, quoting it)
        let facts: BTreeSet<NodeRef> = removed
            .iter()
            .filter(|n| matches!(n, NodeRef::Assertion(a) if lined.insert(a.clone())))
            .cloned()
            .collect();
        let mut more: Vec<NodeRef> = mirror_lines_of(conn, &facts)?
            .into_iter()
            .map(NodeRef::Unit)
            .collect();
        // what the walk cannot see: the evidence that quotes an excerpt that goes (a link fact's quote is the
        // paragraph its link is in), then a link fact left with no quote at all
        let units: Vec<i64> = removed
            .iter()
            .filter_map(|n| match n {
                NodeRef::Unit(u) if !quoted.contains(u) => Some(*u),
                _ => None,
            })
            .collect();
        quoted.extend(&units);
        more.extend(
            evidence_quoting(conn, &units)?
                .into_iter()
                .map(NodeRef::Evidence),
        );
        for a in links_left_without_quotes(conn, &removed)? {
            unquoted_links.insert(a.clone());
            more.push(NodeRef::Assertion(a));
        }
        let mut grew = false;
        for m in more {
            if removed.insert(m.clone()) {
                queue.push(m);
                grew = true;
            }
        }
        if !grew {
            return Ok((removed, unquoted_links));
        }
    }
}

/// The evidence whose quote is one of the excerpts `units` (kept as the stored excerpt, clipped): forgetting an
/// excerpt takes its words wherever they are kept.
fn evidence_quoting(conn: &Connection, units: &[i64]) -> Result<Vec<String>> {
    let mut quotes: BTreeSet<String> = BTreeSet::new();
    for u in units {
        if let Some(body) = conn
            .query_row("SELECT body FROM units WHERE id = ?1", [u], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            if !body.trim().is_empty() {
                quotes.insert(know_core::evidence::clip_quote(&body));
            }
        }
    }
    let quotes: Vec<String> = quotes.into_iter().collect();
    let mut out = Vec::new();
    for chunk in quotes.chunks(400) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let mut st = conn.prepare(&format!("SELECT id FROM evidence WHERE quote IN ({marks})"))?;
        for id in st.query_map(rusqlite::params_from_iter(chunk), |r| r.get::<_, String>(0))? {
            out.push(id?);
        }
    }
    Ok(out)
}

/// The link facts not in `removed` whose every piece of evidence is.
fn links_left_without_quotes(
    conn: &Connection,
    removed: &BTreeSet<NodeRef>,
) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for n in removed {
        let NodeRef::Evidence(ev) = n else { continue };
        let Some(a) = conn
            .query_row(
                "SELECT a.id FROM evidence e JOIN assertions a ON a.id = e.assertion_id
                 WHERE e.id = ?1 AND a.kind = 'link'",
                [ev],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        else {
            continue;
        };
        if removed.contains(&NodeRef::Assertion(a.clone())) || !seen.insert(a.clone()) {
            continue;
        }
        let all = ids(conn, "SELECT id FROM evidence WHERE assertion_id = ?1", &a)?;
        if all
            .iter()
            .all(|e| removed.contains(&NodeRef::Evidence(e.clone())))
        {
            out.push(a);
        }
    }
    Ok(out)
}

/// The walk of [`closure`] from `queue`: derivations, and each kind's own children.
fn walk(
    conn: &Connection,
    removed: &mut BTreeSet<NodeRef>,
    queue: &mut Vec<NodeRef>,
    forgetting: bool,
) -> Result<()> {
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
                add(c, removed, queue);
            }
        }
        match &n {
            NodeRef::Document(d) => {
                for u in ids(conn, "SELECT id FROM units WHERE document_id = ?1", d)? {
                    add(NodeRef::Unit(u.parse().unwrap_or_default()), removed, queue);
                }
                // its excerpts held in the quarantine, each with its tombstone (the foreign key would take them with no
                // trace: the same page clipped again, or an agent's order in their words, would be held again)
                for q in ids(conn, "SELECT id FROM quarantine WHERE document_id = ?1", d)? {
                    add(NodeRef::Quarantine(q), removed, queue);
                }
            }
            NodeRef::Entity(e) => {
                for a in ids(
                    conn,
                    "SELECT id FROM assertions WHERE subject_id = ?1 OR object_id = ?1",
                    e,
                )? {
                    add(NodeRef::Assertion(a), removed, queue);
                }
                // the agents' proposals waiting about it (their stand-ins, `prop-…`, named like it or one of its
                // aliases): forgetting a name takes what agents proposed about it. Only when she forgets it: a note
                // of hers that she renamed or deleted, or that changed, takes nothing of the agents' (their queue and
                // its limit are hers to act on, and the answers they get never tell that a note changed)
                if forgetting && !e.starts_with("prop-") {
                    for s in stand_ins_named_like(conn, e)? {
                        add(NodeRef::Entity(s), removed, queue);
                    }
                    // and the orders they proposed about it, held in the quarantine (`<name>: <text>`), or that
                    // name it: what agents said about a name goes with it, held or waiting
                    for q in held_orders_naming(conn, e)? {
                        add(NodeRef::Quarantine(q), removed, queue);
                    }
                    // and what they proposed about anyone else that names it in its words, still waiting
                    for a in pending_proposals_naming(conn, e)? {
                        add(NodeRef::Assertion(a), removed, queue);
                    }
                }
                // the notes it stands for: the person's note that defines it and the generated notes that mirror it
                // (search shows the entity's id next to its note; forgetting it must take the note's text too)
                for d in ids(conn, "SELECT id FROM documents WHERE entity_id = ?1", e)? {
                    add(
                        NodeRef::Document(d.parse().unwrap_or_default()),
                        removed,
                        queue,
                    );
                }
            }
            NodeRef::Assertion(a) => {
                for ev in ids(conn, "SELECT id FROM evidence WHERE assertion_id = ?1", a)? {
                    add(NodeRef::Evidence(ev), removed, queue);
                }
                // a record of an agent's Memória takes its excerpt (`Memória do agente · …`, the same words): it is
                // that record's only, and her search would still find what she forgot
                for u in ids(
                    conn,
                    "SELECT unit_id FROM memory_imports WHERE assertion_id = ?1",
                    a,
                )? {
                    add(NodeRef::Unit(u.parse().unwrap_or_default()), removed, queue);
                }
            }
            NodeRef::Unit(_) | NodeRef::Evidence(_) | NodeRef::Quarantine(_) => {}
        }
    }
    Ok(())
}

/// The prefix of an agent's stand-in entity while its proposals wait (`prop-…`).
const STAND_IN: &str = "prop-";

/// The agents' proposals still waiting whose words are those of one of `texts` (what the person is forgetting, read as
/// search reads it, `know_core::words_form`: without accents, signs or invisible characters), alone or as they are
/// kept and shown, `<about>: <text>`: they go with it, as their reviews become discarded ones ([`cascade`]).
fn pending_proposals_saying(conn: &Connection, texts: &[String]) -> Result<Vec<String>> {
    let texts: Vec<String> = texts
        .iter()
        .map(|t| know_core::words_form(t))
        .filter(|t| !t.is_empty())
        .collect();
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare_cached(
        "SELECT a.id, a.text, coalesce(e.name, 'pessoa') FROM assertions a JOIN reviews r ON r.ref = a.id
         LEFT JOIN entities e ON e.id = a.subject_id
         WHERE a.scope = 'pendente' AND r.state = 'pendente' AND json_extract(r.detail_json, '$.motivo') = 'agente'",
    )?;
    let all = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(all
        .into_iter()
        .filter(|(_, t, about)| {
            texts.contains(&know_core::words_form(t))
                || about != "pessoa"
                    && texts.contains(&know_core::words_form(&format!("{about}: {t}")))
        })
        .map(|(id, _, _)| id)
        .collect())
}

/// Entity `e`'s name and aliases, folded.
fn names_of(conn: &Connection, e: &str) -> Result<Vec<String>> {
    let names: Vec<String> = conn
        .prepare_cached("SELECT name FROM entities WHERE id = ?1 UNION ALL SELECT alias FROM aliases WHERE entity_id = ?1")?
        .query_map([e], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(names
        .iter()
        .map(|n| know_core::norm(n))
        .filter(|n| !n.trim().is_empty())
        .collect())
}

/// Whether a text names entity `e` (its name or an alias, as whole words), or is about it (`<name>: <text>`, how a held
/// order is kept): what forgetting a name takes of what agents said. Both are read without accents and invisible
/// characters and with look-alike letters as Latin ones, as the checks of a later proposal read them
/// (`know_core::seen_form`, `crate::tombstone_forms`): `Jose Souza` and `Јosé Souza` say `José Souza`.
fn naming(conn: &Connection, e: &str) -> Result<Option<impl Fn(&str) -> bool>> {
    let seen = |s: &str| know_core::seen_form(s);
    let names: Vec<String> = names_of(conn, e)?.iter().map(|n| seen(n)).collect();
    if names.is_empty() {
        return Ok(None);
    }
    let named: Vec<Vec<String>> = names
        .iter()
        .map(|n| words_of(n))
        .filter(|w| !w.is_empty())
        .collect();
    Ok(Some(move |text: &str| {
        let t = seen(text);
        let ws = words_of(&t);
        names.iter().any(|n| t.starts_with(&format!("{n}: ")))
            || named
                .iter()
                .any(|n| ws.windows(n.len()).any(|w| w == n.as_slice()))
    }))
}

fn words_of(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The agents' held orders (`agente:…` in the quarantine, and an order of an agent's Memória, `memoria.json#…`) about
/// entity `e` (`<name>: <text>`) or that name it, whole words: forgetting a name takes them.
fn held_orders_naming(conn: &Connection, e: &str) -> Result<Vec<String>> {
    let Some(names_it) = naming(conn, e)? else {
        return Ok(Vec::new());
    };
    let mut st = conn.prepare_cached(
        "SELECT id, excerpt FROM quarantine WHERE source_ref LIKE 'agente:%' OR source_ref LIKE 'memoria.json#%'",
    )?;
    let all = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(all
        .into_iter()
        .filter(|(_, ex)| names_it(ex))
        .map(|(id, _)| id)
        .collect())
}

/// The agents' proposals still waiting whose words name entity `e` (whole words), whatever they are about, and the
/// records of an agent's Memória that do (kept waiting, `memoria`): forgetting a name takes them, as it takes the held
/// orders that name it. A proposal's words are read with what it is about, as `propose` and `confirmar` read them
/// (`<about>: <text>`, the stand-in's name: `Ana: Souza mora em Olinda` says `Ana Souza`).
fn pending_proposals_naming(conn: &Connection, e: &str) -> Result<Vec<String>> {
    let Some(names_it) = naming(conn, e)? else {
        return Ok(Vec::new());
    };
    let mut st = conn.prepare_cached(
        "SELECT a.id, a.text, s.name FROM assertions a JOIN reviews r ON r.ref = a.id
           LEFT JOIN entities s ON s.id = a.subject_id AND s.id LIKE 'prop-%'
         WHERE a.scope = 'pendente' AND r.state = 'pendente' AND json_extract(r.detail_json, '$.motivo') = 'agente'
         UNION
         SELECT a.id, a.text, NULL FROM assertions a JOIN memory_imports m ON m.assertion_id = a.id
         WHERE a.scope = 'pendente'",
    )?;
    let all = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(all
        .into_iter()
        .filter(|(_, t, about)| {
            names_it(t)
                || about
                    .as_ref()
                    .is_some_and(|n| names_it(&format!("{n}: {t}")))
        })
        .map(|(id, _, _)| id)
        .collect())
}

/// The agents' pending stand-ins (`prop-…`) whose name says entity `e`'s name or one of its aliases, as whole words
/// (`Ana Souza` when she forgets `Ana`): what `propose` discards once the name is forgotten (`<about>: <text>`), a
/// proposal made before takes with it.
fn stand_ins_named_like(conn: &Connection, e: &str) -> Result<Vec<String>> {
    let Some(names_it) = naming(conn, e)? else {
        return Ok(Vec::new());
    };
    let mut st = conn.prepare_cached(
        "SELECT id, name FROM entities WHERE id LIKE 'prop-%' AND scope = 'pendente'",
    )?;
    let all = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(all
        .into_iter()
        .filter(|(_, n)| names_it(n))
        .map(|(id, _)| id)
        .collect())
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
            let mut keys: Vec<(String, String)> = v
                .into_iter()
                .map(|a| ("alias".to_owned(), know_core::norm(&a)))
                .collect();
            // and each name by its words (`Ana (mãe)` as `ana mãe`), as `naming` reads a name in a text: a text that
            // says it with a sign after it (`Ana (mãe),`) names it (`crate::names_forgotten_in_text`)
            if !e.starts_with(STAND_IN) {
                for n in names_of(conn, e)? {
                    let w = words_of(&n);
                    if !w.is_empty() {
                        keys.push((crate::NAME_WORDS.to_owned(), w.join(" ")));
                    }
                    // (a longer name than a text's runs are read in: by its first words too, `crate::NAME_HEAD`)
                    if w.len() > crate::LONGEST_NAME_RUN {
                        keys.push((
                            crate::NAME_HEAD.to_owned(),
                            w[..crate::LONGEST_NAME_RUN].join(" "),
                        ));
                    }
                }
            }
            keys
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
        // (a stand-in's name is an agent's word, not the person's: forgetting it forgets what was proposed, never
        // the name, which may be the person's own note or another agent's proposal)
        NodeRef::Entity(e) if e.starts_with(STAND_IN) => None,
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

/// The excerpts that are the lines of the facts in `removed` in their entity's mirror: the mirror of the subject
/// (`documents.entity_id`, kind `gerada`), the block `^c-…` the export gives each fact (`know_vault::export::claim_id`:
/// `c-` and the first 6 hex of the SHA-256 of the fact's id).
fn mirror_lines_of(conn: &Connection, removed: &BTreeSet<NodeRef>) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    // (in the mirror the engine wrote, and in one she moved or copied out of `Kalango/`, which still says which entity
    // it shows: `kalango-id`)
    let mut st = conn.prepare_cached(
        "SELECT u.id FROM units u JOIN documents d ON d.id = u.document_id
         WHERE u.block_ref = ?2
           AND ((d.kind = 'gerada' AND d.entity_id = (SELECT subject_id FROM assertions WHERE id = ?1))
                OR EXISTS (SELECT 1 FROM properties p WHERE p.document_id = d.id AND p.key = 'kalango-id'
                             AND json_valid(p.value_json)
                             AND json_extract(p.value_json, '$') = (SELECT subject_id FROM assertions WHERE id = ?1)))",
    )?;
    for n in removed {
        if let NodeRef::Assertion(a) = n {
            let block = format!("c-{}", &know_core::sha256_hex(a.as_bytes())[..6]);
            for u in st.query_map(params![a, block], |r| r.get::<_, i64>(0))? {
                out.push(u?);
            }
        }
    }
    Ok(out)
}

/// The id of a fact's line in its entity's mirror (`know_vault::export::claim_id`): `c-` and the first 6 hex of the
/// SHA-256 of the fact's id.
pub fn claim_id(assertion_id: &str) -> String {
    format!("c-{}", &know_core::sha256_hex(assertion_id.as_bytes())[..6])
}

/// The claim id (`c-…`) a mirror's line ends with (` ^c-…`).
pub(crate) fn claim_of_line(line: &str) -> Option<&str> {
    let t = line.trim_end();
    let id = &t[t.rfind(" ^c-")? + 2..];
    (id.len() > 2
        && id[2..]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-'))
    .then_some(id)
}

/// The claim ids a review's detail names: a proposal's lines (` ^c-…`) and the person's requests (`…:c-…`).
pub(crate) fn claims_named(detail: &str) -> Vec<&str> {
    let b = detail.as_bytes();
    let mut out = Vec::new();
    for (i, _) in detail.match_indices("c-") {
        let end = i + 8;
        if i > 0
            && matches!(b[i - 1], b'^' | b':')
            && end <= b.len()
            && b[i + 2..end].iter().all(u8::is_ascii_hexdigit)
            && !b.get(end).is_some_and(u8::is_ascii_alphanumeric)
        {
            out.push(&detail[i..end]);
        }
    }
    out
}

/// Takes the lines of the forgotten `assertions` (`… ^c-…`) out of the merge bases of their subjects' mirrors (and of
/// the bases no entity is recorded for); each line's id leaves a key ([`crate::Store::claim_forgotten`]), so the next
/// merge takes the line out of the file too instead of keeping it as one she added.
fn strip_claim_lines(conn: &Connection, assertions: &HashSet<String>) -> Result<()> {
    if assertions.is_empty() {
        return Ok(());
    }
    let mut subjects: HashSet<String> = HashSet::new();
    let mut ends: Vec<String> = Vec::new();
    let now = know_core::time::now_ns();
    for a in assertions {
        if let Some(s) = conn
            .query_row(
                "SELECT subject_id FROM assertions WHERE id = ?1",
                [a],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            subjects.insert(s);
        }
        let id = claim_id(a);
        conn.execute(
            "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, 'claim', ?2)",
            params![tombstone_key(conn, "claim", &id)?, now],
        )?;
        // a fusion proposal (the engine's whole text) or a request about her edit of the line, for any mirror,
        // whatever came of it (in conflict still, deferred, in a read-only vault): they go with the line
        conn.execute(
            "DELETE FROM reviews WHERE ref LIKE 'doc:%' AND (instr(detail_json, ?1) > 0 OR instr(detail_json, ?2) > 0)",
            params![format!("^{id}"), format!(":{id}")],
        )?;
        ends.push(format!(" ^{id}"));
    }
    let rows: Vec<(i64, String, Option<String>)> = conn
        .prepare("SELECT vault_id, path, entity_id FROM vault_writes")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (vault, path, entity) in rows {
        if entity.as_ref().is_some_and(|e| !subjects.contains(e)) {
            continue;
        }
        let blob: Vec<u8> = conn.query_row(
            "SELECT base_blob FROM vault_writes WHERE vault_id = ?1 AND path = ?2",
            params![vault, path],
            |r| r.get(0),
        )?;
        let Ok(bytes) = zstd::decode_all(&blob[..]) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let kept: String = text
            .split_inclusive('\n')
            .filter(|l| !ends.iter().any(|e| l.trim_end().ends_with(e.as_str())))
            .collect();
        if kept.len() != text.len() {
            // (and its check line for what is left: the old one hashed the body with the forgotten line in it)
            conn.execute(
                "UPDATE vault_writes SET base_blob = ?3 WHERE vault_id = ?1 AND path = ?2",
                params![
                    vault,
                    path,
                    zstd::encode_all(rehashed(&kept).as_bytes(), 3)?
                ],
            )?;
        }
    }
    Ok(())
}

/// A note's frontmatter (with its closing line) and its body; no frontmatter: empty and the whole text.
fn split_frontmatter(text: &str) -> (&str, &str) {
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let t = &text[bom..];
    if !t.starts_with("---\n") {
        return ("", text);
    }
    match t[3..].find("\n---\n") {
        Some(i) => text.split_at(bom + 3 + i + 5),
        None => ("", text),
    }
}

/// `text` with its check line (`kalango-hash`) for its own body, as the engine computes it: a base cut after it was
/// written never keeps the hash of a body that held what was cut.
pub(crate) fn rehashed(text: &str) -> String {
    let (fm, body) = split_frontmatter(text);
    let key = format!("{}:", crate::GENERATED_HASH);
    if !fm.lines().any(|l| l.starts_with(&key)) {
        return text.to_owned();
    }
    let h = know_core::sha256_hex(body.as_bytes());
    let mut out = String::with_capacity(text.len());
    for line in fm.split_inclusive('\n') {
        if line.starts_with(&key) {
            out.push_str(&format!("{} {h}\n", key));
        } else {
            out.push_str(line);
        }
    }
    out.push_str(body);
    out
}

/// What the engine itself wrote, out of a merge base an earlier version kept as the merged file (her lines in it): the
/// frontmatter, the title, the confirmation callout and the claim lines (`- … ^c-xxxxxx`), as the engine lays them out,
/// with the check line for that body. Her lines, taken as the engine's, would be overwritten by the next export and
/// deleted with the file when she forgets the entity; and their check line is a plain hash of a body with her text.
pub(crate) fn engine_text_of(text: &str) -> String {
    let (fm, body) = split_frontmatter(text);
    let mut lines = body.lines().map(|l| l.trim_end_matches('\r'));
    let title = lines.next().filter(|l| l.starts_with("# "));
    let mut callout = None;
    let mut claims = Vec::new();
    for l in lines {
        if callout.is_none() && l.starts_with("> [!kalango-confirmado]") {
            callout = Some(l);
        } else if l.starts_with("- ") && claim_of_line(l).is_some() {
            claims.push(l);
        }
    }
    let mut out = fm.to_owned();
    for (part, gap) in [(title, "\n\n"), (callout, "\n\n")] {
        if let Some(p) = part {
            out.push_str(p);
            out.push_str(gap);
        }
    }
    for c in claims {
        out.push_str(c);
        out.push('\n');
    }
    rehashed(&out)
}

/// Deletes the links, the inline tags and the block the parse of a note found in a paragraph (`start..end` of
/// document `doc`).
pub(crate) fn drop_parse_of(conn: &Connection, doc: i64, start: i64, end: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM links WHERE from_document = ?1 AND span_start >= ?2 AND span_end <= ?3",
        params![doc, start, end],
    )?;
    conn.execute(
        "DELETE FROM tags WHERE document_id = ?1 AND source = 'inline' AND span_start >= ?2 AND span_start < ?3",
        params![doc, start, end],
    )?;
    conn.execute(
        "DELETE FROM blocks WHERE document_id = ?1 AND span_start >= ?2 AND span_end <= ?3",
        params![doc, start, end],
    )?;
    Ok(())
}

/// `text` without each of `paragraphs` where it stands on lines of its own (with its line end and the blank line
/// after it).
pub(crate) fn without_paragraphs(text: &str, paragraphs: &[String]) -> String {
    let mut text = text.to_owned();
    for p in paragraphs {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(i) = rest.match_indices(p).map(|(i, _)| i).find(|&i| {
            let end = i + p.len();
            (i == 0 || rest[..i].ends_with('\n'))
                && (end == rest.len()
                    || rest[end..].starts_with('\n')
                    || rest[end..].starts_with("\r\n"))
        }) {
            out.push_str(&rest[..i]);
            let mut end = i + p.len();
            for line_end in 0..2 {
                let after = &rest[end..];
                if after.starts_with("\r\n") {
                    end += 2;
                } else if after.starts_with('\n') {
                    end += 1;
                } else {
                    break;
                }
                // (only one blank line after it, and only when the paragraph ended its line)
                if line_end == 0
                    && !(rest[end..].starts_with('\n') || rest[end..].starts_with("\r\n"))
                {
                    break;
                }
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
        text = out;
    }
    text
}

/// Takes the paragraphs that went (`paragraphs`, as stored) out of every merge base (what the engine last wrote to a
/// mirror, kept for the next three-way merge): a paragraph she typed into a mirror the engine merged, then forgot, keeps
/// no copy in the database. The file is hers and stays as it is.
fn strip_paragraphs(conn: &Connection, paragraphs: &[String]) -> Result<()> {
    if paragraphs.iter().all(|p| p.trim().is_empty()) {
        return Ok(());
    }
    let rows: Vec<(i64, String, Vec<u8>)> = conn
        .prepare("SELECT vault_id, path, base_blob FROM vault_writes")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (vault, path, blob) in rows {
        let Ok(bytes) = zstd::decode_all(&blob[..]) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let kept = without_paragraphs(&text, paragraphs);
        if kept != text {
            conn.execute(
                "UPDATE vault_writes SET base_blob = ?3 WHERE vault_id = ?1 AND path = ?2",
                params![
                    vault,
                    path,
                    zstd::encode_all(rehashed(&kept).as_bytes(), 3)?
                ],
            )?;
        }
    }
    Ok(())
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
    // forgetting a text takes the agents' proposals still waiting with the same words: the person's queue never
    // keeps what she forgot, nor does a confirmation bring it back
    let mut roots = roots.to_vec();
    if tombstone {
        // (every text that goes, not only a root's: forgetting a note or an entity forgets its paragraphs and facts)
        let texts: Vec<String> = closure(conn, &roots)?
            .iter()
            .filter(|r| !matches!(r, NodeRef::Entity(_) | NodeRef::Document(_)))
            .map(|r| tombstone_for(conn, r))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .map(|(_, text)| text)
            .collect();
        for a in pending_proposals_saying(conn, &texts)? {
            let n = NodeRef::Assertion(a);
            if !roots.contains(&n) {
                roots.push(n);
            }
        }
    }
    let roots = &roots[..];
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
            // (a name is kept also without its accents, as search and the aliases read it: a later `Jose Souza`
            // says the `José Souza` she forgot, and a text or a name without its invisible characters,
            // `crate::tombstone_forms`)
            for v in crate::tombstone_forms(&k, v) {
                rep.tombstones += conn.execute(
                    "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, ?2, ?3)",
                    params![tombstone_key(conn, &k, &v)?, k, now],
                )?;
            }
        }
    }
    let (removed, unquoted_links) = closure_with_quotes(conn, roots, tombstone)?;
    if tombstone {
        // every text unit that goes leaves its content-free key: a copy left in the vault (a mirror the person
        // edited, the same paragraph in another note) is not indexed again
        let now = know_core::time::now_ns();
        for n in &removed {
            // every note that goes leaves its keys, its content and its place, not only a root's: the person's note
            // of a forgotten entity is not indexed again by the next sync. (A mirror of it is not: one she did not
            // edit leaves the vault with it, one she edited stays hers — its old lines keep their units' keys.)
            let mirror = match n {
                NodeRef::Document(d) => conn
                    .query_row(
                        "SELECT kind = 'gerada' FROM documents WHERE id = ?1",
                        [d],
                        |r| r.get::<_, bool>(0),
                    )
                    .optional()?
                    .unwrap_or(true),
                _ => true,
            };
            if !mirror {
                let mut keys: Vec<(String, String)> = tombstone_for(conn, n)?.into_iter().collect();
                keys.extend(identity_tombstones(conn, n)?);
                for (k, v) in keys {
                    for v in crate::tombstone_forms(&k, v) {
                        rep.tombstones += conn.execute(
                            "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, ?2, ?3)",
                            params![tombstone_key(conn, &k, &v)?, k, now],
                        )?;
                    }
                }
            }
            // every assertion that goes leaves its key too: whatever re-derives it (an import of the agent's
            // Memória, a sync) does not learn it back
            // (not a link fact that goes only because its quotes went: the person forgot those words, not the link)
            let fact = match n {
                NodeRef::Assertion(a) if !unquoted_links.contains(a) => Some(a),
                _ => None,
            };
            if let Some(a) = fact {
                if let Some(text) = conn
                    .query_row("SELECT text FROM assertions WHERE id = ?1", [a], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?
                {
                    for v in crate::tombstone_forms("assertion", know_core::norm(&text)) {
                        rep.tombstones += conn.execute(
                            "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, 'assertion', ?2)",
                            params![tombstone_key(conn, "assertion", &v)?, now],
                        )?;
                    }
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
                        for v in crate::tombstone_forms("unit", know_core::norm(&body)) {
                            rep.tombstones += conn.execute(
                                "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, 'unit', ?2)",
                                params![tombstone_key(conn, "unit", &v)?, now],
                            )?;
                        }
                    }
                }
            }
            // every excerpt held in the quarantine that goes (a forgotten note's): the same page clipped again, or an
            // agent's order in its words, is not held again
            if let NodeRef::Quarantine(_) = n {
                if let Some((k, v)) = tombstone_for(conn, n)? {
                    for v in crate::tombstone_forms(&k, v) {
                        rep.tombstones += conn.execute(
                            "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, ?2, ?3)",
                            params![tombstone_key(conn, &k, &v)?, k, now],
                        )?;
                    }
                }
            }
        }
    }
    // her paragraphs that go, as stored: out of the merge bases too (`strip_paragraphs`)
    let mut paragraphs: Vec<String> = Vec::new();
    if tombstone {
        for n in &removed {
            if let NodeRef::Unit(u) = n {
                if let Some(b) = conn
                    .query_row("SELECT body FROM units WHERE id = ?1", [u], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?
                {
                    paragraphs.push(b);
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
                // what the parse of the paragraph kept beside it (its links, raw and as shown, its tags, its block)
                // goes with it, as for a quarantined one (`know_vault::scan`)
                if let Some((doc, start, end)) = conn
                    .query_row(
                        "SELECT document_id, span_start, span_end FROM units
                         WHERE id = ?1 AND document_id IS NOT NULL AND span_start IS NOT NULL AND span_end IS NOT NULL",
                        [u],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
                    )
                    .optional()?
                {
                    // (a note that goes whole takes them all with it)
                    if !removed.contains(&NodeRef::Document(doc)) {
                        drop_parse_of(conn, doc, start, end)?;
                    }
                }
                rep.units += conn.execute("DELETE FROM units WHERE id = ?1", [u])?
            }
            NodeRef::Quarantine(q) => {
                // an order an agent proposed, held, then forgotten: to that agent it stays like one still held (a
                // discarded review in the person's queue, keyed as `propose` keys it, answers its repeat as a
                // repeat), so forgetting it tells the agent nothing
                if tombstone {
                    let held: Option<(String, String)> = conn
                        .query_row(
                            "SELECT source_ref, excerpt FROM quarantine WHERE id = ?1",
                            [q],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let Some((agent, excerpt)) = held.as_ref().and_then(|(src, ex)| {
                        src.strip_prefix("agente:")
                            .map(|a| (a.to_owned(), ex.clone()))
                    }) {
                        let key =
                            tombstone_key(conn, "proposta-ordem", &know_core::norm(&excerpt))?;
                        conn.execute(
                            "INSERT INTO reviews(id, kind, ref, detail_json, created_ns) VALUES (?1, 'fato', ?2, ?3, ?4)",
                            params![
                                know_core::ids::new_id("rev"),
                                know_core::ids::new_id("asr"),
                                serde_json::json!({ "motivo": "agente_descartada", "agente": agent, "chave": key })
                                    .to_string(),
                                know_core::time::now_ns()
                            ],
                        )?;
                    }
                }
                conn.execute("DELETE FROM quarantine WHERE id = ?1", [q])?;
            }
            _ => {}
        }
    }
    // the line of each fact that goes in what the engine last wrote to a mirror (the merge base, kept for the next
    // three-way merge): a mirror not rewritten now (open in Obsidian, in a read-only vault, one she edited) keeps no
    // forgotten line in the database, and the line's id leaves a key so the next merge takes it out of the file too
    if tombstone {
        strip_claim_lines(conn, &removed_assertions)?;
        strip_paragraphs(conn, &paragraphs)?;
    }
    for a in &removed_assertions {
        rep.assertions += conn.execute("DELETE FROM assertions WHERE id = ?1", [a])?;
    }
    for n in &removed {
        if let NodeRef::Entity(e) = n {
            // a mirror of it she moved or copied out of `Kalango/` is hers and stays, but only she sees it from now on,
            // as the next reading of it says (`MirrorOf`: its entity is gone), its name and heading being of the
            // entity she forgot: the note, its lines, and what the import made of it (its own entity, named as she
            // named the file, and the link facts from it and to it, whose quotes are its lines)
            if tombstone {
                let moved = "SELECT d.id FROM documents d JOIN properties p ON p.document_id = d.id
                    WHERE d.kind <> 'gerada' AND p.key = 'kalango-id' AND json_valid(p.value_json)
                      AND json_extract(p.value_json, '$') = ?1";
                for sql in [
                    format!("UPDATE documents SET sensitivity = max(sensitivity, 2) WHERE id IN ({moved})"),
                    format!("UPDATE units SET sensitivity = max(sensitivity, 2) WHERE document_id IN ({moved})"),
                    format!(
                        "UPDATE assertions SET sensitivity = max(sensitivity, 2) WHERE subject_id IN
                           (SELECT entity_id FROM documents WHERE id IN ({moved}))
                         OR object_id IN (SELECT entity_id FROM documents WHERE id IN ({moved}))"
                    ),
                    format!(
                        "UPDATE entities SET sensitivity = max(sensitivity, 2) WHERE id IN
                           (SELECT entity_id FROM documents WHERE id IN ({moved}))"
                    ),
                ] {
                    conn.execute(&sql, [e])?;
                }
            }
            // its mirrors the engine wrote (synced or not): the reviews that name them, then the write records
            conn.execute(
                "DELETE FROM reviews WHERE id IN (SELECT r.id FROM reviews r JOIN vault_writes w
                    ON r.ref = 'doc:' || w.path AND (r.vault_id IS NULL OR r.vault_id = w.vault_id)
                  WHERE w.entity_id = ?1)",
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
                "DELETE FROM reviews WHERE id IN (SELECT r.id FROM reviews r JOIN documents d
                    ON r.ref = 'doc:' || d.path AND (r.vault_id IS NULL OR r.vault_id = d.vault_id)
                  WHERE d.id = ?1)",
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
        // an agent's proposal still waiting becomes a discarded one (who proposed it and its keyed key, no text,
        // nothing to confirm): to that agent it stays waiting, so forgetting tells it nothing; one the person
        // already decided keeps its review (the decision, what stops the same proposal coming back)
        conn.execute(
            "UPDATE reviews SET token_sha256 = NULL,
                detail_json = json_object('motivo', 'agente_descartada',
                    'agente', json_extract(detail_json, '$.agente'), 'chave', json_extract(detail_json, '$.chave'))
             WHERE ref = ?1 AND state = 'pendente' AND json_extract(detail_json, '$.motivo') = 'agente'",
            [n.id()],
        )?;
        conn.execute(
            "DELETE FROM reviews WHERE ref = ?1
               AND coalesce(json_extract(detail_json, '$.motivo'), '') NOT IN ('agente', 'agente_descartada')",
            [n.id()],
        )?;
    }
    // a stand-in left with nothing proposed about it goes too
    conn.execute(
        "DELETE FROM entities WHERE id LIKE 'prop-%' AND scope = 'pendente'
           AND NOT EXISTS (SELECT 1 FROM assertions WHERE subject_id = entities.id OR object_id = entities.id)",
        [],
    )?;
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
                 INSERT INTO reach_fts(rowid, title, body) VALUES (-1, '', 'kalangoreescrita');
                 INSERT INTO reach_fts(reach_fts) VALUES ('optimize');
                 INSERT INTO reach_fts(reach_fts, rowid, title, body) VALUES ('delete', -1, '', 'kalangoreescrita');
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

#[cfg(test)]
mod tests {
    use super::without_paragraphs;

    #[test]
    fn a_forgotten_paragraph_leaves_a_base_with_its_line_end_and_one_blank_line() {
        let base = "# Ana\n\nLembrete do maracujá.\n\nAna mora em Olinda ^c-1a2b3c\n";
        let gone = vec!["Lembrete do maracujá.".to_owned()];
        assert_eq!(
            without_paragraphs(base, &gone),
            "# Ana\n\nAna mora em Olinda ^c-1a2b3c\n"
        );
        // CRLF, at the end, with no line end after it
        assert_eq!(
            without_paragraphs("# Ana\r\n\r\nLembrete do maracujá.\r\n", &gone),
            "# Ana\r\n\r\n"
        );
        assert_eq!(
            without_paragraphs("# Ana\n\nLembrete do maracujá.", &gone),
            "# Ana\n\n"
        );
        // every copy, never a piece of another line
        assert_eq!(
            without_paragraphs(
                "Lembrete do maracujá.\nVer: Lembrete do maracujá.\nLembrete do maracujá.\n",
                &gone
            ),
            "Ver: Lembrete do maracujá.\n"
        );
        assert_eq!(
            without_paragraphs("Lembrete do maracujá. E mais.\n", &gone),
            "Lembrete do maracujá. E mais.\n"
        );
        // a paragraph of two lines; an empty one changes nothing
        let two = vec!["linha um\nlinha dois".to_owned(), "  ".to_owned()];
        assert_eq!(
            without_paragraphs("a\n\nlinha um\nlinha dois\n\nb\n", &two),
            "a\n\nb\n"
        );
    }
}
