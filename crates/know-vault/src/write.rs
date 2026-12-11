//! Safe writes into the vault (docs/OBSIDIAN.md §8): who may write where, and the atomic swap with comparison.
//!
//! Steps: (1) read the file and compare its SHA-256 with what the plan expects; (2) the new bytes are ready;
//! (3) write `.<name>.kalango-tmp` in the same folder (with a dot: Obsidian ignores it), `fsync`; (4) compare
//! `inode` + `mtime` + size of the original again; (5) `rename` over it; (6) `fsync` the folder; (7) read back and
//! compare. If the original changed between (1) and (4) the swap aborts ([`WriteError::Changed`]) and the caller
//! replans from the new version. Every path component is checked not to be a symlink and files are opened with
//! `O_NOFOLLOW`.
//!
//! Residual (documented in §8): a write by the person between steps 4 and 5 can still be overwritten; the bytes
//! read in step 1 are returned ([`WriteOutcome::previous`]) so the caller can restore them, but the event-driven
//! restore (inotify) is not part of P1.

use crate::scan::{Analysis, KALANGO_DIR};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Component, Path};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VaultMode {
    /// `leitura`: never writes.
    ReadOnly,
    /// `pasta_kalango` (default): writes only under `Kalango/`.
    KalangoFolder,
    /// `notas_da_pessoa`: also `kalango-*` properties and the delimited section of the person's notes.
    PersonNotes,
}

impl VaultMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "leitura" => Self::ReadOnly,
            "pasta_kalango" => Self::KalangoFolder,
            "notas_da_pessoa" => Self::PersonNotes,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "leitura",
            Self::KalangoFolder => "pasta_kalango",
            Self::PersonNotes => "notas_da_pessoa",
        }
    }
}

#[derive(Clone, Debug)]
pub struct WritePolicy {
    pub mode: VaultMode,
    /// No write into a file modified less than this long ago (30 s).
    pub quiet_ns: i64,
    /// Files open in Obsidian (`workspace.json`).
    pub open_files: BTreeSet<String>,
}

impl WritePolicy {
    pub fn new(mode: VaultMode, open_files: BTreeSet<String>) -> Self {
        Self {
            mode,
            quiet_ns: 30 * know_core::time::SECOND,
            open_files,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("write refused: {0}")]
    Refused(&'static str),
    #[error("write deferred: {0}")]
    Deferred(&'static str),
    #[error("the file changed since it was read: replan from the new version")]
    Changed,
    #[error("unsafe path: {0}")]
    Unsafe(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Validates a vault-relative path: no absolute path, no `..`, no hidden component.
pub fn check_rel(rel: &str) -> Result<(), WriteError> {
    let p = Path::new(rel);
    if rel.is_empty() || p.is_absolute() {
        return Err(WriteError::Unsafe(rel.to_owned()));
    }
    for c in p.components() {
        match c {
            Component::Normal(s) if !s.to_string_lossy().starts_with('.') => {}
            _ => return Err(WriteError::Unsafe(rel.to_owned())),
        }
    }
    Ok(())
}

/// May the engine write `rel` now? `analysis` is the current analysis of the file if it exists; `exists` says
/// whether something is at that path (an unanalyzed file, e.g. not UTF-8, is never written).
pub fn check(
    policy: &WritePolicy,
    rel: &str,
    analysis: Option<&Analysis>,
    exists: bool,
    now_ns: i64,
) -> Result<(), WriteError> {
    check_rel(rel)?;
    if policy.mode == VaultMode::ReadOnly {
        return Err(WriteError::Refused("modo_leitura"));
    }
    if !rel.starts_with(KALANGO_DIR) && policy.mode != VaultMode::PersonNotes {
        return Err(WriteError::Refused("fora_de_kalango"));
    }
    if exists && analysis.is_none() {
        return Err(WriteError::Refused("nao_analisado"));
    }
    if let Some(a) = analysis {
        if let Some(r) = a.never_write() {
            return Err(WriteError::Refused(r));
        }
        if policy.open_files.contains(rel) {
            return Err(WriteError::Deferred("aberto_no_obsidian"));
        }
        if now_ns - a.mtime_ns < policy.quiet_ns {
            return Err(WriteError::Deferred("periodo_de_silencio"));
        }
    } else if policy.open_files.contains(rel) {
        return Err(WriteError::Deferred("aberto_no_obsidian"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expect {
    /// The file must not exist.
    Absent,
    /// The file must have exactly this content (SHA-256 of what was read when planning).
    Same(String),
}

/// Test seam: runs between the comparison of step 1 and the re-check of step 4.
#[derive(Default)]
pub struct WriteHooks<'a> {
    /// After the folders were walked and checked, before the original is read.
    pub after_walk: Option<&'a dyn Fn()>,
    pub before_rename: Option<&'a dyn Fn()>,
}

#[derive(Debug)]
pub struct WriteOutcome {
    /// Bytes of the file before the swap (kept by the caller for the restore window).
    pub previous: Option<Vec<u8>>,
}

use rustix::fs::{AtFlags, Mode, OFlags};
use std::os::fd::OwnedFd;

fn errno(e: rustix::io::Errno, what: &str) -> WriteError {
    if e == rustix::io::Errno::LOOP || e == rustix::io::Errno::NOTDIR {
        WriteError::Unsafe(format!("{what} is a symlink or not a folder"))
    } else {
        WriteError::Io(e.into())
    }
}

/// Opens the folder of `rel` by walking from the vault root with `openat(O_DIRECTORY | O_NOFOLLOW)`, creating
/// missing folders with `mkdirat`. Every later step works on this handle, so swapping a folder of the path for a
/// symlink after the walk cannot redirect the write: it lands (or fails) in the folder that was checked.
fn open_parent(root: &Path, rel: &str) -> Result<(OwnedFd, String), WriteError> {
    check_rel(rel)?;
    let dirflags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir =
        rustix::fs::open(root, dirflags, Mode::empty()).map_err(|e| errno(e, "the vault root"))?;
    let comps: Vec<String> = Path::new(rel)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let (name, folders) = comps
        .split_last()
        .ok_or_else(|| WriteError::Unsafe(rel.to_owned()))?;
    for c in folders {
        let next = match rustix::fs::openat(&dir, c.as_str(), dirflags, Mode::empty()) {
            Ok(fd) => fd,
            Err(e) if e == rustix::io::Errno::NOENT => {
                rustix::fs::mkdirat(&dir, c.as_str(), Mode::from_raw_mode(0o755))
                    .map_err(|e| errno(e, c))?;
                rustix::fs::openat(&dir, c.as_str(), dirflags, Mode::empty())
                    .map_err(|e| errno(e, c))?
            }
            Err(e) => return Err(errno(e, c)),
        };
        dir = next;
    }
    Ok((dir, name.clone()))
}

type Stamp = (u64, i64, i64, u64);

fn stamp(st: &rustix::fs::Stat) -> Stamp {
    (
        st.st_ino,
        st.st_mtime,
        st.st_mtime_nsec as i64,
        st.st_size as u64,
    )
}

/// Reads `name` in `dir` without following a symlink; `None` when it does not exist.
fn read_at(dir: &OwnedFd, name: &str) -> Result<Option<(Vec<u8>, Stamp)>, WriteError> {
    let fd = match rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
        Err(e) => return Err(errno(e, name)),
    };
    let st = rustix::fs::fstat(&fd).map_err(|e| errno(e, name))?;
    if rustix::fs::FileType::from_raw_mode(st.st_mode) != rustix::fs::FileType::RegularFile {
        return Err(WriteError::Unsafe(format!("{name} is not a regular file")));
    }
    let mut f = std::fs::File::from(fd);
    let mut b = Vec::new();
    f.read_to_end(&mut b)?;
    Ok(Some((b, stamp(&st))))
}

fn stat_at(dir: &OwnedFd, name: &str) -> Result<Option<rustix::fs::Stat>, WriteError> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => Ok(Some(st)),
        Err(e) if e == rustix::io::Errno::NOENT => Ok(None),
        Err(e) => Err(errno(e, name)),
    }
}

/// The atomic swap with comparison, on a handle of the target's folder.
pub fn safe_write(
    root: &Path,
    rel: &str,
    bytes: &[u8],
    expect: &Expect,
    hooks: &WriteHooks<'_>,
) -> Result<WriteOutcome, WriteError> {
    let (dir, name) = open_parent(root, rel)?;
    if let Some(h) = hooks.after_walk {
        h();
    }
    // (1) read and compare
    let original = read_at(&dir, &name)?;
    match (expect, &original) {
        (Expect::Absent, None) => {}
        (Expect::Same(sha), Some((b, _))) if &know_core::sha256_hex(b) == sha => {}
        _ => return Err(WriteError::Changed),
    }
    let mode = match &original {
        Some(_) => stat_at(&dir, &name)?
            .map(|st| st.st_mode & 0o777)
            .unwrap_or(0o644),
        None => 0o644,
    };
    // (3) temp file next to it
    let tmp = format!(".{name}.kalango-tmp");
    let _ = rustix::fs::unlinkat(&dir, tmp.as_str(), AtFlags::empty());
    {
        let fd = rustix::fs::openat(
            &dir,
            tmp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(mode),
        )
        .map_err(|e| errno(e, &tmp))?;
        let mut f = std::fs::File::from(fd);
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    let cleanup = |e: WriteError| {
        let _ = rustix::fs::unlinkat(&dir, tmp.as_str(), AtFlags::empty());
        e
    };
    if let Some(h) = hooks.before_rename {
        h();
    }
    // (4) compare again (the entry itself must not have become a symlink)
    let now = stat_at(&dir, &name).map_err(cleanup)?;
    if let Some(st) = &now {
        if rustix::fs::FileType::from_raw_mode(st.st_mode) == rustix::fs::FileType::Symlink {
            return Err(cleanup(WriteError::Unsafe(format!(
                "{name} became a symlink"
            ))));
        }
    }
    if now.as_ref().map(stamp) != original.as_ref().map(|o| o.1) {
        return Err(cleanup(WriteError::Changed));
    }
    // (5) swap inside the same folder handle, (6) fsync the folder, (7) read back
    rustix::fs::renameat(&dir, tmp.as_str(), &dir, name.as_str())
        .map_err(|e| cleanup(errno(e, &name)))?;
    rustix::fs::fsync(&dir).map_err(|e| errno(e, "the folder"))?;
    match read_at(&dir, &name)? {
        Some((b, _)) if b == bytes => {}
        _ => return Err(WriteError::Changed),
    }
    Ok(WriteOutcome {
        previous: original.map(|o| o.0),
    })
}

/// Removes a file the engine owns after checking, on the folder handle, that it still has the expected content.
pub fn safe_remove(root: &Path, rel: &str, sha: &str) -> Result<(), WriteError> {
    safe_remove_if(root, rel, |b| know_core::sha256_hex(b) == sha)
}

/// [`safe_remove`] with the check given: `expected` is told the file's bytes, read on the folder handle.
pub fn safe_remove_if(
    root: &Path,
    rel: &str,
    expected: impl Fn(&[u8]) -> bool,
) -> Result<(), WriteError> {
    let (dir, name) = open_parent(root, rel)?;
    match read_at(&dir, &name)? {
        Some((b, _)) if expected(&b) => {
            rustix::fs::unlinkat(&dir, name.as_str(), AtFlags::empty())
                .map_err(|e| errno(e, &name))?;
            rustix::fs::fsync(&dir).map_err(|e| errno(e, "the folder"))?;
            Ok(())
        }
        _ => Err(WriteError::Changed),
    }
}

/// Writes the delimited section of a person's note (mode `notas_da_pessoa` only), through the safe swap: the plan is
/// made from the bytes analyzed (`a.sha256`), so a note changed since then is not touched.
pub fn write_person_section(
    root: &Path,
    a: &Analysis,
    lines: &[String],
    had_section: bool,
    policy: &WritePolicy,
    now_ns: i64,
) -> Result<String, WriteError> {
    if policy.mode != VaultMode::PersonNotes {
        return Err(WriteError::Refused("notas_da_pessoa_desligado"));
    }
    check(policy, &a.path, Some(a), true, now_ns)?;
    let text = std::fs::read_to_string(root.join(&a.path))?;
    if know_core::sha256_hex(text.as_bytes()) != a.sha256 {
        return Err(WriteError::Changed);
    }
    let new = crate::generate::set_kalango_section(&text, lines, had_section)
        .map_err(|_| WriteError::Refused("marcador_removido"))?;
    safe_write(
        root,
        &a.path,
        new.as_bytes(),
        &Expect::Same(a.sha256.clone()),
        &WriteHooks::default(),
    )?;
    Ok(new)
}
