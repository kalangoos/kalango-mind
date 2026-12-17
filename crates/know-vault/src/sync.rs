//! Keeping the database in step with the vault (docs/OBSIDIAN.md §7, §8).
//!
//! P1 detects changes by scanning (size + `mtime` + SHA-256 and the resolved links); the inotify watcher of §8
//! belongs to the service and feeds [`plan_events`], which already decides what a batch of events means
//! (`IN_Q_OVERFLOW` → full rescan).

use crate::generate;
use crate::import::{self, ImportOptions, ImportReport};
use crate::scan::{self, FileKind, ScanError, ScanOptions, VaultScan};
use crate::write::{self, Expect, WriteError, WriteHooks};
use know_store::{Store, StoreError};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Scan(#[from] ScanError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Write(#[from] WriteError),
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SyncReport {
    pub import: ImportReport,
    /// Own generated notes renamed because the person created a note with the same name.
    pub renamed: Vec<(String, String)>,
}

/// A filesystem event as the watcher reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsEvent {
    CloseWrite(String),
    MovedFrom {
        cookie: u32,
        path: String,
    },
    MovedTo {
        cookie: u32,
        path: String,
    },
    Create(String),
    Delete(String),
    /// `IN_Q_OVERFLOW`: events were lost.
    Overflow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncPlan {
    Full,
    Paths {
        changed: BTreeSet<String>,
        renamed: Vec<(String, String)>,
    },
}

/// What a batch of events (grouped over 1.5 s by the watcher) asks for.
pub fn plan_events(events: &[FsEvent]) -> SyncPlan {
    let mut changed = BTreeSet::new();
    let mut renamed = Vec::new();
    let mut from: Vec<(u32, String)> = Vec::new();
    for e in events {
        match e {
            FsEvent::Overflow => return SyncPlan::Full,
            FsEvent::CloseWrite(p) | FsEvent::Create(p) | FsEvent::Delete(p) => {
                changed.insert(p.clone());
            }
            FsEvent::MovedFrom { cookie, path } => from.push((*cookie, path.clone())),
            FsEvent::MovedTo { cookie, path } => match from.iter().position(|(c, _)| c == cookie) {
                Some(k) => renamed.push((from.remove(k).1, path.clone())),
                None => {
                    changed.insert(path.clone());
                }
            },
        }
    }
    changed.extend(from.into_iter().map(|(_, p)| p));
    SyncPlan::Paths { changed, renamed }
}

/// Renames own generated notes whose name the person now uses, and fixes the links **in our generated notes**
/// (never in hers).
fn rename_collisions(
    store: &mut Store,
    s: &VaultScan,
    vault_id: i64,
    mode: write::VaultMode,
) -> Result<Vec<(String, String)>, SyncError> {
    let now = know_core::time::now_ns();
    let mut renamed = Vec::new();
    let person_stems: BTreeSet<String> = s
        .files
        .iter()
        .filter(|a| {
            matches!(a.kind, FileKind::Note) || a.generated.as_ref().is_some_and(|g| !g.own)
        })
        .map(|a| know_core::norm(a.stem()))
        .collect();
    for g in s
        .files
        .iter()
        .filter(|a| a.generated.as_ref().is_some_and(|g| g.own))
    {
        let stem = g.stem().to_owned();
        if !person_stems.contains(&know_core::norm(&stem)) {
            continue;
        }
        let new_stem = generate::note_name(&stem, |c| s.index.name_taken(c));
        let dir = g.path.rsplit_once('/').map(|x| x.0).unwrap_or("");
        let new_rel = if dir.is_empty() {
            format!("{new_stem}.md")
        } else {
            format!("{dir}/{new_stem}.md")
        };
        // the same policy as any write: mode, open in Obsidian, quiet period (our own untouched file's recent
        // mtime is ours, so the quiet period only counts when the person edited it)
        let mut pol = write::WritePolicy::new(mode, s.config.open_files.clone());
        if g.generated.as_ref().is_some_and(|x| x.hash_ok) {
            pol.quiet_ns = 0;
        }
        if write::check(&pol, &g.path, Some(g), true, now).is_err()
            || write::check(&pol, &new_rel, None, false, now).is_err()
        {
            continue;
        }
        let bytes = std::fs::read(s.root.join(&g.path)).map_err(WriteError::Io)?;
        write::safe_write(
            &s.root,
            &new_rel,
            &bytes,
            &Expect::Absent,
            &WriteHooks::default(),
        )?;
        write::safe_remove(&s.root, &g.path, &g.sha256)?;
        store.tx(|tx| tx.move_vault_write(vault_id, &g.path, &new_rel))?;
        // links in our other generated notes
        for o in s
            .files
            .iter()
            .filter(|a| a.generated.as_ref().is_some_and(|x| x.own) && a.path != g.path)
        {
            let Ok(text) = std::fs::read_to_string(s.root.join(&o.path)) else {
                continue;
            };
            let fixed = text
                .replace(&format!("[[{stem}]]"), &format!("[[{new_stem}]]"))
                .replace(&format!("[[{stem}|"), &format!("[[{new_stem}|"))
                .replace(&format!("[[{stem}#"), &format!("[[{new_stem}#"));
            if fixed != text {
                let fixed = generate::rehash(&fixed).unwrap_or(fixed);
                write::safe_write(
                    &s.root,
                    &o.path,
                    fixed.as_bytes(),
                    &Expect::Same(o.sha256.clone()),
                    &WriteHooks::default(),
                )?;
                store.tx(|tx| tx.record_vault_write(vault_id, &o.path, fixed.as_bytes()))?;
            }
        }
        renamed.push((g.path.clone(), new_rel));
    }
    Ok(renamed)
}

/// Scans the vault and brings the database up to date.
pub fn sync(
    store: &mut Store,
    root: &Path,
    scan_opts: &ScanOptions,
    opts: &ImportOptions,
) -> Result<SyncReport, SyncError> {
    let mut s = scan::scan(root, scan_opts)?;
    let root_s = s.root.to_string_lossy().into_owned();
    let mut renamed = Vec::new();
    if let Some(v) = store.vault_by_root(&root_s)? {
        // the mode stored for the vault wins over the caller's
        let mode = write::VaultMode::parse(&v.mode).unwrap_or(write::VaultMode::ReadOnly);
        if mode != write::VaultMode::ReadOnly && opts.mode != "leitura" {
            renamed = rename_collisions(store, &s, v.id, mode)?;
            if !renamed.is_empty() {
                s = scan::scan(root, scan_opts)?;
            }
        }
    }
    let import = import::import(store, &s, opts)?;
    Ok(SyncReport { import, renamed })
}

/// Lets the service hold the watchers still (while it forgets: their syncs would hold WAL readers and could
/// re-read a mirror the forget is about to remove).
#[derive(Default, Debug)]
pub struct Gate {
    paused: std::sync::atomic::AtomicBool,
    busy: std::sync::atomic::AtomicUsize,
}

impl Gate {
    /// Stops new syncs and waits (up to 10 s) for the running ones to finish. Returns whether they did.
    pub fn pause(&self) -> bool {
        self.pause_for(std::time::Duration::from_secs(10))
    }
    /// [`Gate::pause`] with another time limit.
    pub fn pause_for(&self, limit: std::time::Duration) -> bool {
        use std::sync::atomic::Ordering;
        self.paused.store(true, Ordering::SeqCst);
        let end = std::time::Instant::now() + limit;
        while self.busy.load(Ordering::SeqCst) > 0 {
            if std::time::Instant::now() > end {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }
    pub fn resume(&self) {
        self.paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
    /// Waits until not paused, then marks one sync as running.
    pub fn enter(&self, stop: &std::sync::atomic::AtomicBool) -> bool {
        use std::sync::atomic::Ordering;
        loop {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            if !self.paused.load(Ordering::SeqCst) {
                self.busy.fetch_add(1, Ordering::SeqCst);
                if !self.paused.load(Ordering::SeqCst) {
                    return true;
                }
                self.busy.fetch_sub(1, Ordering::SeqCst);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    pub fn leave(&self) {
        self.busy.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Watches the vault and syncs after every batch that touches it, until `stop` is set. `on_sync` sees each report
/// (the daemon logs it; tests wait on it). A batch whose plan has no path (only ignored files) does nothing.
pub fn watch_and_sync(
    store: &mut Store,
    root: &Path,
    scan_opts: &ScanOptions,
    opts: &ImportOptions,
    stop: &std::sync::atomic::AtomicBool,
    gate: &Gate,
    mut on_sync: impl FnMut(&SyncPlan, &SyncReport),
) -> Result<(), SyncError> {
    watch_and_run(root, stop, gate, |plan| {
        let r = sync(store, root, scan_opts, opts)?;
        on_sync(plan, &r);
        Ok(())
    })
}

/// [`watch_and_sync`] with the sync left to `run`, once for each batch of changes (the service runs it in a process
/// of its own). An error of `run` ends the watching.
pub fn watch_and_run(
    root: &Path,
    stop: &std::sync::atomic::AtomicBool,
    gate: &Gate,
    mut run: impl FnMut(&SyncPlan) -> Result<(), SyncError>,
) -> Result<(), SyncError> {
    let mut w = crate::watch::Watcher::new(root).map_err(WriteError::Io)?;
    while let Some(plan) = w.next_plan(stop).map_err(WriteError::Io)? {
        let empty = matches!(&plan, SyncPlan::Paths { changed, renamed } if changed.is_empty() && renamed.is_empty());
        if empty {
            continue;
        }
        // a batch that arrives while paused waits and is applied after
        if !gate.enter(stop) {
            break;
        }
        let r = run(&plan);
        gate.leave();
        r?;
    }
    Ok(())
}

#[cfg(test)]
mod gate_tests {
    #[test]
    fn pause_waits_for_running_syncs_and_holds_new_ones() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        let g = Arc::new(super::Gate::default());
        let stop = AtomicBool::new(false);
        assert!(g.enter(&stop));
        let g2 = g.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            g2.leave();
        });
        let start = std::time::Instant::now();
        assert!(g.pause());
        assert!(
            start.elapsed() >= std::time::Duration::from_millis(90),
            "waited for the running sync"
        );
        t.join().unwrap();
        // while paused a new sync does not start
        let g3 = g.clone();
        let entered = Arc::new(AtomicBool::new(false));
        let e2 = entered.clone();
        let t = std::thread::spawn(move || {
            let s = AtomicBool::new(false);
            g3.enter(&s);
            e2.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!entered.load(std::sync::atomic::Ordering::SeqCst));
        g.resume();
        t.join().unwrap();
        assert!(entered.load(std::sync::atomic::Ordering::SeqCst));
    }
}
