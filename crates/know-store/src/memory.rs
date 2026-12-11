//! Import of the agent's current "Memória" (`~/.local/share/kalango/memoria.json`, or `memoria.bin` encrypted with
//! ChaCha20-Poly1305 and the key in the Secret Service), in the format of KalangoOS `kalango-agente/src/memoria.rs`:
//!
//! ```json
//! {"proximo": 3, "ajustes": {...}, "lembrancas": [
//!   {"id": 1, "texto": "…", "categoria": "preferencias|rotinas|projetos|pessoas",
//!    "origem": "voce|observado|marcado|arquivo", "fonte": null, "criado": 1764000000, "atualizado": 1764000000,
//!    "espaco": null, "chave": null}]}
//! ```
//!
//! Each memory becomes a **record** in the pending scope, which only the person reads (what an agent wrote in its
//! Memória, not her word nor a confirmed fact: no agent reads it back from here; the engine proposes the old
//! Memória to her review queue once, and only what she confirms there reaches the agents) with provenance
//! `tool_local` (`arquivo` memories keep their file as an external source: `external:file`, tainted), an evidence
//! pointing at `memoria.json#<id>`,
//! and a searchable text unit derived from it. Re-importing is idempotent (an observed memory is identified by its `chave`, §17): unchanged memories are skipped, edited
//! ones are replaced, deleted ones leave the database, and what the person forgot in the Mind is not learned again.

use crate::{forget, NodeRef, Result, Store, StoreError};
use know_core::evidence::{NewEvidence, SourceKind};
use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
use know_core::{AssertionKind, Provenance, Scope, Sensitivity, Taint, Unconfirmed, Validity};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub id: u64,
    pub text: String,
    pub category: String,
    pub origin: String,
    pub source: Option<String>,
    pub created_s: i64,
    pub updated_s: i64,
    pub space: Option<String>,
    /// Observed facts: the same key replaces the old version (§17).
    pub key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct MemoryReport {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub skipped_forgotten: usize,
    /// Memories whose text gives orders to agents: kept in the quarantine, never imported.
    pub quarantined: usize,
}

/// `$XDG_DATA_HOME/kalango/` of the agent (where `memoria.json` / `memoria.bin` live).
pub fn default_memory_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        })
        .join("kalango")
}

/// Parses the JSON of the Memória (unknown fields ignored, the same defaults as the agent).
pub fn parse(v: &Value) -> Vec<Memory> {
    v["lembrancas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            Some(Memory {
                id: l["id"].as_u64()?,
                text: l["texto"].as_str()?.trim().to_owned(),
                category: l["categoria"].as_str().unwrap_or("preferencias").to_owned(),
                origin: l["origem"].as_str().unwrap_or("voce").to_owned(),
                source: l["fonte"].as_str().map(str::to_owned),
                created_s: l["criado"].as_i64().unwrap_or(0),
                updated_s: l["atualizado"].as_i64().unwrap_or(0),
                space: l["espaco"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                key: l["chave"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            })
        })
        .filter(|m| !m.text.is_empty())
        .collect()
}

/// Decrypts `memoria.bin` (12-byte nonce, then ciphertext + tag), as the agent writes it.
pub fn decrypt(key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
    if data.len() < 12 + 16 {
        return None;
    }
    let k = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).ok()?);
    let n: [u8; 12] = data[..12].try_into().ok()?;
    let mut buf = data[12..].to_vec();
    let clear = k
        .open_in_place(Nonce::assume_unique_for_key(n), Aad::empty(), &mut buf)
        .ok()?;
    Some(clear.to_vec())
}

fn b64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let s = s.trim().trim_end_matches('=');
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The agent's key from the Secret Service (`secret-tool lookup app kalango tipo memoria`), with a 3 s limit.
fn keyring_key() -> Option<[u8; 32]> {
    if std::env::var("KALANGO_MEMORIA_CHAVEIRO").as_deref() == Ok("nao")
        || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
    {
        return None;
    }
    let mut c = std::process::Command::new("secret-tool")
        .args(["lookup", "app", "kalango", "tipo", "memoria"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match c.try_wait() {
            Ok(Some(s)) if s.success() => {
                let mut out = String::new();
                std::io::Read::read_to_string(&mut c.stdout.take()?, &mut out).ok()?;
                return b64(&out)?.try_into().ok();
            }
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(30))
            }
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                return None;
            }
        }
    }
}

/// Reads the Memória from `dir` (encrypted first, as the agent does).
pub fn read_dir(dir: &Path) -> Result<Vec<Memory>> {
    let bin = dir.join("memoria.bin");
    if let Ok(d) = std::fs::read(&bin) {
        let key = keyring_key().ok_or_else(|| {
            StoreError::Refused(
                "memoria.bin is encrypted and the system keyring is locked or missing".into(),
            )
        })?;
        let clear = decrypt(&key, &d)
            .ok_or_else(|| StoreError::Refused("memoria.bin could not be decrypted".into()))?;
        let v: Value =
            serde_json::from_slice(&clear).map_err(|e| StoreError::Refused(e.to_string()))?;
        return Ok(parse(&v));
    }
    match std::fs::read(dir.join("memoria.json")) {
        Ok(d) => {
            let v: Value =
                serde_json::from_slice(&d).map_err(|e| StoreError::Refused(e.to_string()))?;
            Ok(parse(&v))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// Identity of a memory across imports: its `chave` when it has one (observed facts, §17), else id + creation.
fn source_key(m: &Memory) -> String {
    match &m.key {
        Some(k) => format!("memoria:chave:{k}:{}", m.space.as_deref().unwrap_or("")),
        None => format!("memoria:{}:{}", m.id, m.created_s),
    }
}

/// `arquivo` memories came from a file the agent read: external content, with the file as the source.
fn origin_of(m: &Memory) -> (Provenance, Taint) {
    if m.origin == "arquivo" {
        let p = Provenance::External(know_core::ExternalKind::File);
        (p, p.taint())
    } else {
        (Provenance::ToolLocal, Taint::NONE)
    }
}

/// What tells an imported memory changed: keyed with the store's secret (as tombstones are), never a plain hash of its
/// text, which with a secret in it would let anyone holding the database test guesses of the secret.
/// What a memory's identity is stored as (`memory_imports.source_key`, and the source of an order of it held in the
/// quarantine): keyed with the store's secret, as tombstones are, since the key an agent gave a memory may hold anything
/// it wrote.
fn stored_source_key(c: &rusqlite::Connection, m: &Memory) -> Result<String> {
    crate::tombstone_key(c, "memoria-origem", &source_key(m))
}

/// The identities an earlier version stored as written (`memoria:…`, also after `memoria.json#` in the quarantine),
/// keyed in place, once: the next import finds each memory as the same one.
pub(crate) fn key_memory_sources(c: &rusqlite::Connection) -> Result<()> {
    let raw: Vec<String> = c
        .prepare(
            "SELECT source_key FROM memory_imports WHERE substr(source_key, 1, 8) = 'memoria:'",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for k in raw {
        c.execute(
            "UPDATE memory_imports SET source_key = ?2 WHERE source_key = ?1",
            params![k, crate::tombstone_key(c, "memoria-origem", &k)?],
        )?;
    }
    let held: Vec<(String, String)> = c
        .prepare("SELECT id, source_ref FROM quarantine WHERE substr(source_ref, 1, 21) = 'memoria.json#memoria:'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, src) in held {
        let k = &src["memoria.json#".len()..];
        c.execute(
            "UPDATE quarantine SET source_ref = ?2 WHERE id = ?1",
            params![
                id,
                format!(
                    "memoria.json#{}",
                    crate::tombstone_key(c, "memoria-origem", k)?
                )
            ],
        )?;
    }
    Ok(())
}

fn content_sha(c: &rusqlite::Connection, m: &Memory) -> Result<String> {
    crate::tombstone_key(
        c,
        "memoria-conteudo",
        &format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{:?}",
            m.text, m.category, m.origin, m.space
        ),
    )
}

fn scope_of(m: &Memory) -> Scope {
    match &m.space {
        Some(s) if !s.contains(char::is_whitespace) => Scope::Space(s.clone()),
        Some(s) => Scope::Space(s.split_whitespace().collect::<Vec<_>>().join("-")),
        None => Scope::Personal,
    }
}

impl Store {
    /// Imports (mirrors) a list of memories. One transaction, then the WAL is truncated if anything was removed.
    pub fn import_memories(&mut self, list: &[Memory]) -> Result<MemoryReport> {
        let mut rep = MemoryReport::default();
        let now = know_core::time::now_ns();
        self.tx(|tx| {
            let c = tx.query_conn();
            let present: HashSet<String> = list
                .iter()
                .map(|m| stored_source_key(c, m))
                .collect::<Result<_>>()?;
            let mut st = c.prepare("SELECT source_key, assertion_id FROM memory_imports")?;
            let old: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
            for (k, a) in old.iter().filter(|(k, _)| !present.contains(k)) {
                forget::cascade(c, &[NodeRef::Assertion(a.clone())], false, &[])?;
                c.execute("DELETE FROM memory_imports WHERE source_key = ?1", [k])?;
                rep.removed += 1;
            }
            for m in list {
                let key = stored_source_key(c, m)?;
                let sha = content_sha(c, m)?;
                let existing: Option<(String, String)> = c
                    .query_row(
                        "SELECT content_sha, assertion_id FROM memory_imports WHERE source_key = ?1",
                        [&key],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match &existing {
                    Some((s, _)) if *s == sha => {
                        rep.unchanged += 1;
                        continue;
                    }
                    Some((_, a)) => {
                        forget::cascade(c, &[NodeRef::Assertion(a.clone())], false, &[])?;
                        c.execute("DELETE FROM memory_imports WHERE source_key = ?1", [&key])?;
                    }
                    None => {}
                }
                // (forgotten as a fact, an excerpt or a quarantined one, or saying a name she forgot: never learned
                // back)
                if crate::text_forgotten_in(c, &m.text)? || crate::names_forgotten_in_text(c, &m.text)? {
                    rep.skipped_forgotten += 1;
                    continue;
                }
                if know_core::defense::hidden_order(&m.text).is_some() {
                    let src = format!("memoria.json#{key}");
                    let seen = c
                        .query_row("SELECT 1 FROM quarantine WHERE source_ref = ?1", [&src], |_| Ok(()))
                        .optional()?
                        .is_some();
                    let (clean_text, _) = know_core::privacy::clean_for_storage(&m.text);
                    let forgotten = tx.text_forgotten(&clean_text)?;
                    if !seen && !forgotten {
                        tx.add_quarantine(None, &src, "ordem_escondida", &m.text)?;
                        rep.quarantined += 1;
                    }
                    continue;
                }
                // what an agent wrote in its Memória is not the person's word: it stays where only she reads it (the
                // pending scope, in no agent's grant) until she says it herself; the engine proposes the old
                // Memória to her review queue once (KalangoOS), and that is how it reaches the agents. Grouped by
                // the space it was written in.
                let subject = format!("ent-memoria-{}", &know_core::sha256_hex(scope_of(m).to_string().as_bytes())[..12]);
                let scope = Scope::Pending;
                tx.upsert_entity(
                    &subject,
                    &NewEntity {
                        kind: "memoria".into(),
                        name: "Memória do agente".into(),
                        aliases: vec![],
                        scope: scope.clone(),
                        sensitivity: Sensitivity::Common,
                        taint: Taint::NONE,
                        prov_rank: Provenance::ToolLocal.rank(),
                    },
                )?;
                let sensitivity = know_core::privacy::detect(&m.text).sensitivity;
                let (provenance, taint) = origin_of(m);
                let created = m.created_s.saturating_mul(1_000_000_000);
                let aid = tx.insert_assertion(
                    &NewAssertion {
                        subject_id: subject,
                        predicate: Predicate::RelatedTo,
                        label: Some(format!("memoria:{}:{}", m.category, m.origin)),
                        object: Object::None,
                        text: m.text.clone(),
                        status: Unconfirmed::Record,
                        kind: AssertionKind::Fact,
                        validity: Validity {
                            recorded_ns: if created > 0 { created } else { now },
                            ..Validity::default()
                        },
                        scope: scope.clone(),
                        sensitivity,
                        taint,
                    },
                    &[NewEvidence {
                        source_kind: if m.origin == "arquivo" {
                            SourceKind::FileRange
                        } else {
                            SourceKind::SystemObservation
                        },
                        source_ref: match &m.source {
                            Some(f) if m.origin == "arquivo" => format!("memoria.json#{} ← {f}", m.id),
                            _ => format!("memoria.json#{}", m.id),
                        },
                        quote: m.text.clone(),
                        source_sha256: sha.clone(),
                        provenance,
                        taint,
                        captured_ns: now,
                        expires_ns: None,
                        support: 1.0,
                    }],
                    &[],
                )?;
                let uid = tx.insert_unit(
                    &crate::NewUnit {
                        block_ref: None,
                        title: format!("Memória do agente · {}", m.category),
                        body: m.text.clone(),
                        sensitivity,
                        span: None,
                        taint: Taint::NONE,
                        foreign: false,
                    },
                    &scope,
                    provenance,
                    taint,
                )?;
                tx.add_derivation(&NodeRef::Unit(uid), &NodeRef::Assertion(aid.clone()))?;
                c.execute(
                    "INSERT INTO memory_imports(source_key, content_sha, assertion_id, unit_id, imported_ns)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![key, sha, aid, uid, now],
                )?;
                if existing.is_some() {
                    rep.updated += 1;
                } else {
                    rep.added += 1;
                }
            }
            Ok(())
        })?;
        if rep.removed + rep.updated > 0 {
            self.checkpoint_truncate()?;
        }
        Ok(rep)
    }
}
