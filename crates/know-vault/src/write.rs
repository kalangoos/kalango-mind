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
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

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
    pub before_rename: Option<&'a dyn Fn()>,
}

#[derive(Debug)]
pub struct WriteOutcome {
    /// Bytes of the file before the swap (kept by the caller for the restore window).
    pub previous: Option<Vec<u8>>,
}

fn nofollow() -> i32 {
    libc::O_NOFOLLOW
}

/// Makes sure every folder of `rel` under `root` exists and none is a symlink.
fn safe_parent(root: &Path, rel: &str) -> Result<PathBuf, WriteError> {
    let mut cur = root.to_path_buf();
    let comps: Vec<_> = Path::new(rel).components().collect();
    for c in &comps[..comps.len().saturating_sub(1)] {
        cur.push(c.as_os_str());
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(WriteError::Unsafe(format!(
                    "{} is a symlink",
                    cur.display()
                )))
            }
            Ok(m) if !m.is_dir() => {
                return Err(WriteError::Unsafe(format!(
                    "{} is not a folder",
                    cur.display()
                )))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&cur)?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(cur)
}

type Stamp = (u64, i64, i64, u64);

fn stamp(m: &std::fs::Metadata) -> Stamp {
    (m.ino(), m.mtime(), m.mtime_nsec(), m.len())
}

fn read_nofollow(p: &Path) -> std::io::Result<Option<(Vec<u8>, Stamp)>> {
    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nofollow())
        .open(p)
    {
        Ok(mut f) => {
            let m = f.metadata()?;
            if !m.is_file() {
                return Err(std::io::Error::other("not a regular file"));
            }
            let mut b = Vec::new();
            f.read_to_end(&mut b)?;
            Ok(Some((b, stamp(&m))))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The atomic swap with comparison.
pub fn safe_write(
    root: &Path,
    rel: &str,
    bytes: &[u8],
    expect: &Expect,
    hooks: &WriteHooks<'_>,
) -> Result<WriteOutcome, WriteError> {
    check_rel(rel)?;
    let dir = safe_parent(root, rel)?;
    let name = Path::new(rel)
        .file_name()
        .ok_or_else(|| WriteError::Unsafe(rel.to_owned()))?
        .to_string_lossy()
        .into_owned();
    let target = dir.join(&name);
    // (1) read and compare
    let original = read_nofollow(&target).map_err(|e| match e.raw_os_error() {
        Some(libc::ELOOP) => WriteError::Unsafe(format!("{} is a symlink", target.display())),
        _ => WriteError::Io(e),
    })?;
    match (expect, &original) {
        (Expect::Absent, None) => {}
        (Expect::Same(sha), Some((b, _))) if &know_core::sha256_hex(b) == sha => {}
        _ => return Err(WriteError::Changed),
    }
    let mode = original
        .as_ref()
        .and_then(|_| std::fs::metadata(&target).ok())
        .map(|m| m.mode() & 0o777)
        .unwrap_or(0o644);
    // (3) temp file next to it
    let tmp = dir.join(format!(".{name}.kalango-tmp"));
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(nofollow())
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Some(h) = hooks.before_rename {
        h();
    }
    // (4) compare again
    let now = match std::fs::symlink_metadata(&target) {
        Ok(m) if m.file_type().is_symlink() => {
            let _ = std::fs::remove_file(&tmp);
            return Err(WriteError::Unsafe(format!(
                "{} became a symlink",
                target.display()
            )));
        }
        Ok(m) => Some(stamp(&m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
    };
    if now != original.as_ref().map(|o| o.1) {
        let _ = std::fs::remove_file(&tmp);
        return Err(WriteError::Changed);
    }
    // (5) swap, (6) fsync the folder, (7) read back
    std::fs::rename(&tmp, &target)?;
    std::fs::File::open(&dir)?.sync_all()?;
    match read_nofollow(&target)? {
        Some((b, _)) if b == bytes => {}
        _ => return Err(WriteError::Changed),
    }
    Ok(WriteOutcome {
        previous: original.map(|o| o.0),
    })
}

/// Removes a file the engine owns after checking it still has the expected content.
pub fn safe_remove(root: &Path, rel: &str, sha: &str) -> Result<(), WriteError> {
    check_rel(rel)?;
    let dir = safe_parent(root, rel)?;
    let target = dir.join(Path::new(rel).file_name().unwrap_or_default());
    match read_nofollow(&target)? {
        Some((b, _)) if know_core::sha256_hex(&b) == sha => {
            std::fs::remove_file(&target)?;
            std::fs::File::open(&dir)?.sync_all()?;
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
