//! Forgetting across the database and the vault (docs/PLANO.md §14.9): the database part is one transaction
//! ([`know_store::Store::forget`], which takes the generated mirror notes of a forgotten entity with it); right
//! after, each mirror file the engine wrote is removed if it still holds exactly what the engine wrote, and kept
//! (it is the person's now) otherwise. Notes of entities that survive but lost assertions are written again
//! without them. Every text unit that went leaves a tombstone, so a mirror the person kept is not indexed again.

use crate::write::{self, VaultMode, WritePolicy};
use know_store::{forget::ForgetReport, NodeRef, Store, StoreError};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct VaultForgetReport {
    pub database: ForgetReport,
    /// Mirror notes removed from the vault (`Kalango/…`).
    pub files_removed: Vec<String>,
    /// Mirror notes the person edited: hers now, left in place (their forgotten lines are not indexed again).
    pub files_kept: Vec<String>,
    /// Mirror notes rewritten without the forgotten assertions.
    pub files_rewritten: Vec<String>,
    /// KalangoOS conversations whose list of what they read here lost what was forgotten
    /// ([`forget_conversation_reads`]).
    pub conversations_rewritten: usize,
}

/// The ids KalangoOS's agents see of what is forgotten (`unit:…`, `asr-…`, `ent-…`, `prop-…`, `qua-…`).
fn agent_ids(gone: &BTreeSet<NodeRef>) -> BTreeSet<String> {
    gone.iter()
        .filter_map(|n| match n {
            NodeRef::Unit(u) => Some(format!("unit:{u}")),
            NodeRef::Entity(e) | NodeRef::Assertion(e) | NodeRef::Quarantine(e) => Some(e.clone()),
            NodeRef::Document(_) | NodeRef::Evidence(_) => None,
        })
        .collect()
}

/// Forgetting reaches what KalangoOS keeps beside a conversation of what it read here: `notas-lidas.json` in each
/// folder of `conversas/`, next to the Mind's own folder (`<data>/kalango/mind/mind.db` → `<data>/kalango/conversas`),
/// holds the ids of what the conversation read (never the text). The forgotten ones are taken out, and counted as
/// reads it cannot read again (`sem_id`: picked up, the conversation takes them as unknown, never as nothing read): no
/// id of what she forgot, which may carry a name in its hash, stays beside her conversations. Each file is replaced
/// whole on a handle of its folder, never through a link (`write::safe_write`), and only if it did not change since
/// it was read. Returns how many were rewritten.
pub fn forget_conversation_reads(db: &std::path::Path, gone: &BTreeSet<NodeRef>) -> usize {
    let ids = agent_ids(gone);
    let Some(kalango) = db
        .parent()
        .filter(|m| m.file_name().is_some_and(|n| n == "mind"))
        .and_then(|m| m.parent())
    else {
        return 0;
    };
    let root = kalango.join("conversas");
    if ids.is_empty() || !std::fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
        return 0;
    }
    let mut rewritten = 0;
    for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let Some(conversation) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let file = entry.path().join("notas-lidas.json");
        // (a folder or a file that is a link is left alone: `safe_write` would refuse it too)
        if !entry.file_type().is_ok_and(|t| t.is_dir())
            || !std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file())
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let Some(kept) = v["ids"].as_array() else {
            continue;
        };
        let left: Vec<serde_json::Value> = kept
            .iter()
            .filter(|i| !i.as_str().is_some_and(|i| ids.contains(i)))
            .cloned()
            .collect();
        let taken = kept.len() - left.len();
        if taken == 0 {
            continue;
        }
        v["ids"] = serde_json::Value::Array(left);
        v["sem_id"] = serde_json::json!(v["sem_id"].as_u64().unwrap_or(0) + taken as u64);
        let out = v.to_string();
        let expect = write::Expect::Same(know_core::sha256_hex(&bytes));
        let rel = format!("{conversation}/notas-lidas.json");
        if write::safe_write(&root, &rel, out.as_bytes(), &expect, &Default::default()).is_ok() {
            rewritten += 1;
        }
    }
    rewritten
}

struct Mirror {
    root: PathBuf,
    path: String,
    sha: String,
    mode: String,
}

fn mirrors(store: &Store, docs: &BTreeSet<i64>) -> Result<Vec<Mirror>, StoreError> {
    let mut out = Vec::new();
    for d in docs {
        let Some(doc) = store.document(*d)? else {
            continue;
        };
        if doc.kind != "gerada" || doc.writer != "agente:kalango-mind" {
            continue;
        }
        let Some(v) = store.vaults()?.into_iter().find(|v| v.id == doc.vault_id) else {
            continue;
        };
        out.push(Mirror {
            root: PathBuf::from(&v.root),
            path: doc.path.clone(),
            // only what the engine itself wrote last may be removed (the hash it recorded: the merge base may have lost
            // the lines of facts forgotten since)
            sha: store.vault_write_sha(v.id, &doc.path)?.unwrap_or_default(),
            mode: v.mode.clone(),
        });
    }
    Ok(out)
}

/// Whether a file's bytes are what the engine wrote: its recorded hash is keyed (`Store::file_key`).
fn as_written<'a>(store: &'a Store, keyed: &'a str) -> impl Fn(&[u8]) -> bool + 'a {
    move |b| {
        store
            .file_key(&know_core::sha256_hex(b))
            .is_ok_and(|k| !keyed.is_empty() && k == keyed)
    }
}

pub fn forget(store: &mut Store, node: &NodeRef) -> Result<VaultForgetReport, StoreError> {
    let preview = store.forget_preview(node)?;
    let docs: BTreeSet<i64> = preview
        .iter()
        .filter_map(|n| match n {
            NodeRef::Document(d) => Some(*d),
            _ => None,
        })
        .collect();
    let mut gone_mirrors = mirrors(store, &docs)?;
    // mirrors the engine wrote but no sync has indexed yet: known from its own write records
    for n in &preview {
        if let NodeRef::Entity(e) = n {
            for (root, path, sha) in store.mirror_writes(e)? {
                if gone_mirrors
                    .iter()
                    .any(|m| m.path == path && m.root.as_path() == std::path::Path::new(&root))
                {
                    continue;
                }
                let mode = store
                    .vault_by_root(&root)?
                    .map(|v| v.mode)
                    .unwrap_or_else(|| "leitura".into());
                gone_mirrors.push(Mirror {
                    root: PathBuf::from(root),
                    path,
                    sha,
                    mode,
                });
            }
        }
    }
    // entities that survive but lose assertions: their mirrors are rewritten (or removed when nothing is left).
    // Mirrors are found through the engine's own write records, so a note exported but never synced counts too.
    let mut touched_vaults: BTreeSet<i64> = BTreeSet::new();
    let mut touched_subjects: BTreeSet<String> = BTreeSet::new();
    for n in &preview {
        if let NodeRef::Assertion(a) = n {
            if let Ok(x) = store.assertion(a) {
                if !preview.contains(&NodeRef::Entity(x.subject_id.clone())) {
                    for (root, _, _) in store.mirror_writes(&x.subject_id)? {
                        if let Some(v) = store.vault_by_root(&root)? {
                            touched_vaults.insert(v.id);
                            touched_subjects.insert(x.subject_id.clone());
                        }
                    }
                }
            }
        }
    }
    let database = store.forget(node)?;
    let mut rep = VaultForgetReport {
        database,
        conversations_rewritten: forget_conversation_reads(store.path(), &preview),
        ..Default::default()
    };
    for m in gone_mirrors {
        if VaultMode::parse(&m.mode) == Some(VaultMode::ReadOnly) {
            rep.files_kept.push(m.path);
            continue;
        }
        match write::safe_remove_if(&m.root, &m.path, as_written(store, &m.sha)) {
            Ok(()) => rep.files_removed.push(m.path),
            Err(_) => rep.files_kept.push(m.path),
        }
    }
    for vid in touched_vaults {
        let Some(v) = store.vaults()?.into_iter().find(|v| v.id == vid) else {
            continue;
        };
        let mode = VaultMode::parse(&v.mode).unwrap_or(VaultMode::KalangoFolder);
        if mode == VaultMode::ReadOnly {
            continue;
        }
        let Ok(s) = crate::scan(
            std::path::Path::new(&v.root),
            &crate::ScanOptions::new(&v.instance_id),
        ) else {
            continue;
        };
        let mut pol = WritePolicy::new(mode, s.config.open_files.clone());
        pol.quiet_ns = 0;
        if let Ok(r) = crate::export::export_to_vault(
            store,
            &s,
            v.id,
            &v.instance_id,
            &pol,
            Default::default(),
        ) {
            // proposals and requests about the old content of a rewritten mirror may hold the forgotten text
            for p in r.written.iter().chain(r.merged.iter()) {
                store.tx(|tx| {
                    tx.query_conn()
                        .execute(
                            "DELETE FROM reviews WHERE ref = ?1 AND (vault_id IS NULL OR vault_id = ?2)",
                            rusqlite::params![format!("doc:{p}"), vid],
                        )
                        .map(|_| ())
                        .map_err(Into::into)
                })?;
            }
            rep.files_rewritten
                .extend(r.written.into_iter().chain(r.merged));
        }
    }
    // a surviving entity with nothing left to show: its mirror goes
    let (shown, _) = crate::export::plan_notes(store, Default::default())
        .map_err(|e| StoreError::Refused(e.to_string()))?;
    for e in touched_subjects {
        if shown.iter().any(|n| n.kalango_id == e) {
            continue;
        }
        for (root, path, sha) in store.mirror_writes(&e)? {
            match write::safe_remove_if(std::path::Path::new(&root), &path, as_written(store, &sha))
            {
                Ok(()) => {
                    if let Some(v) = store.vault_by_root(&root)? {
                        store.tx(|tx| tx.drop_vault_write(v.id, &path))?;
                    }
                    rep.files_removed.push(path)
                }
                Err(_) => rep.files_kept.push(path),
            }
        }
    }
    Ok(rep)
}
