//! The vault watcher (docs/OBSIDIAN.md §8): inotify on every folder the scan reads (`IN_CLOSE_WRITE`,
//! `IN_MOVED_FROM/TO` with the cookie, `IN_CREATE`, `IN_DELETE`; `IN_Q_OVERFLOW` → full rescan), events grouped
//! over 1.5 s and turned into a plan by [`crate::sync::plan_events`]. Folders created later are watched as they
//! appear. The engine's own temporary files (`.<name>.kalango-tmp`) and everything the scan ignores do not count.

use crate::config::VaultConfig;
use crate::sync::{plan_events, FsEvent, SyncPlan};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use std::collections::HashMap;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const BATCH_WINDOW: Duration = Duration::from_millis(1500);

pub struct Watcher {
    fd: OwnedFd,
    root: PathBuf,
    cfg: VaultConfig,
    dirs: HashMap<i32, String>,
    buf: Vec<MaybeUninit<u8>>,
}

fn flags() -> WatchFlags {
    WatchFlags::CLOSE_WRITE
        | WatchFlags::CREATE
        | WatchFlags::DELETE
        | WatchFlags::MOVED_FROM
        | WatchFlags::MOVED_TO
        | WatchFlags::DELETE_SELF
        | WatchFlags::DONT_FOLLOW
        | WatchFlags::ONLYDIR
}

impl Watcher {
    pub fn new(root: &Path) -> std::io::Result<Self> {
        let root = std::fs::canonicalize(root)?;
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let mut w = Watcher {
            fd,
            cfg: VaultConfig::read(&root),
            root,
            dirs: HashMap::new(),
            buf: vec![MaybeUninit::uninit(); 64 * 1024],
        };
        w.add_tree("")?;
        Ok(w)
    }

    /// Number of folders watched.
    pub fn watched(&self) -> usize {
        self.dirs.len()
    }

    fn ignored(&self, rel: &str) -> bool {
        is_ignored(&self.cfg, rel)
    }

    fn add_tree(&mut self, rel: &str) -> std::io::Result<()> {
        if !rel.is_empty() && self.ignored(rel) {
            return Ok(());
        }
        let abs = if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        };
        match inotify::add_watch(&self.fd, &abs, flags()) {
            Ok(wd) => {
                self.dirs.insert(wd, rel.to_owned());
            }
            Err(e) => return Err(e.into()),
        }
        let Ok(rd) = std::fs::read_dir(&abs) else {
            return Ok(());
        };
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if let Some(n) = e.file_name().to_str() {
                    let r = if rel.is_empty() {
                        n.to_owned()
                    } else {
                        format!("{rel}/{n}")
                    };
                    let _ = self.add_tree(&r);
                }
            }
        }
        Ok(())
    }

    /// Reads what is pending now (non-blocking).
    fn drain(&mut self, out: &mut Vec<FsEvent>) -> std::io::Result<()> {
        let mut new_dirs = Vec::new();
        let mut gone = Vec::new();
        {
            let Watcher {
                fd, buf, dirs, cfg, ..
            } = &mut *self;
            let mut r = inotify::Reader::new(&*fd, buf);
            loop {
                let ev = match r.next() {
                    Ok(e) => e,
                    Err(e) if e == rustix::io::Errno::AGAIN => break,
                    Err(e) => return Err(e.into()),
                };
                let f = ev.events();
                if f.contains(ReadFlags::QUEUE_OVERFLOW) {
                    out.push(FsEvent::Overflow);
                    continue;
                }
                let Some(dir) = dirs.get(&ev.wd()).cloned() else {
                    continue;
                };
                if f.contains(ReadFlags::DELETE_SELF) || f.contains(ReadFlags::IGNORED) {
                    gone.push(ev.wd());
                    continue;
                }
                let Some(name) = ev
                    .file_name()
                    .and_then(|n| n.to_str().ok())
                    .map(str::to_owned)
                else {
                    continue;
                };
                let rel = if dir.is_empty() {
                    name.clone()
                } else {
                    format!("{dir}/{name}")
                };
                if name.starts_with('.') || is_ignored(cfg, &rel) {
                    continue;
                }
                if f.contains(ReadFlags::ISDIR) {
                    if f.contains(ReadFlags::CREATE) || f.contains(ReadFlags::MOVED_TO) {
                        new_dirs.push(rel.clone());
                    }
                    // a folder moved or deleted changes many paths at once
                    out.push(FsEvent::Overflow);
                    continue;
                }
                let e = if f.contains(ReadFlags::MOVED_FROM) {
                    FsEvent::MovedFrom {
                        cookie: ev.cookie(),
                        path: rel,
                    }
                } else if f.contains(ReadFlags::MOVED_TO) {
                    FsEvent::MovedTo {
                        cookie: ev.cookie(),
                        path: rel,
                    }
                } else if f.contains(ReadFlags::DELETE) {
                    FsEvent::Delete(rel)
                } else if f.contains(ReadFlags::CREATE) {
                    FsEvent::Create(rel)
                } else {
                    FsEvent::CloseWrite(rel)
                };
                out.push(e);
            }
        }
        for wd in gone {
            self.dirs.remove(&wd);
        }
        for d in new_dirs {
            let _ = self.add_tree(&d);
        }
        Ok(())
    }

    /// Waits for events and returns the plan of one batch (the events of [`BATCH_WINDOW`] after the first one),
    /// or `None` when `stop` is set.
    pub fn next_plan(&mut self, stop: &AtomicBool) -> std::io::Result<Option<SyncPlan>> {
        let mut evs = Vec::new();
        let mut first: Option<Instant> = None;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let before = evs.len();
            self.drain(&mut evs)?;
            if first.is_none() && evs.len() > before {
                first = Some(Instant::now());
            }
            if let Some(t) = first {
                if t.elapsed() >= BATCH_WINDOW {
                    return Ok(Some(plan_events(&evs)));
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn is_ignored(cfg: &VaultConfig, rel: &str) -> bool {
    rel.split('/')
        .any(|c| c.starts_with('.') || c == "node_modules")
        || cfg.user_ignored(rel)
        || cfg.user_ignored(&format!("{rel}/"))
        || cfg.in_templates(&format!("{rel}/"))
        || cfg.in_templates(rel)
        || cfg.templates_folder.as_deref() == Some(rel)
}
