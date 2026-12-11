//! One writer process per database: an exclusive `flock` on `<db>.lock` (next to the database, 0600), held by the
//! service for its whole life and by the CLI while it works on the store directly.

use rustix::fs::{flock, FlockOperation};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub struct DbLock {
    file: std::fs::File,
    pub path: PathBuf,
}

impl DbLock {
    /// A second descriptor of the same open file (the same lock): the service's background jobs hold it while they
    /// work (`background.rs`).
    pub fn share(&self) -> std::io::Result<std::fs::File> {
        self.file.try_clone()
    }
}

pub fn lock_path(db: &Path) -> PathBuf {
    let mut p = db.as_os_str().to_owned();
    p.push(".lock");
    PathBuf::from(p)
}

/// Takes the lock without waiting; `Ok(None)` when another process holds it.
pub fn try_lock(db: &Path) -> std::io::Result<Option<DbLock>> {
    if let Some(d) = db.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d)?;
    }
    let path = lock_path(db);
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    match flock(&f, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(DbLock { file: f, path })),
        Err(e) if e == rustix::io::Errno::WOULDBLOCK => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn exclusive_between_holders() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("mind/mind.db");
        let a = super::try_lock(&db).unwrap();
        assert!(a.is_some());
        // a second open file description is refused while the first holds it
        assert!(super::try_lock(&db).unwrap().is_none());
        drop(a);
        assert!(super::try_lock(&db).unwrap().is_some());
    }
}
