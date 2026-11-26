//! The person-held capability that confirms (docs/PLANO.md §6.2, §14.10).
//!
//! Nothing a caller says makes an item `confirmed`: not a field on the wire, not a terminal (`isatty` is fakeable
//! with `script`), not the caller's cgroup (a same-user process can move itself out of the agents' slice). A
//! request to remember creates a **pending** item and a one-time token in
//! `$XDG_RUNTIME_DIR/kalango/mind-confirm/<review>.token` (folder 0700, file 0600). The person's session (the
//! shell or the app, which show the item) reads the token and confirms with it. The agents' sandbox (kalangod)
//! denies that folder, writes to `/sys/fs/cgroup`, the systemd user manager's D-Bus and `systemd-run`
//! (docs/PATCH-KALANGOOS.md): that denial, not the cgroup check, is what keeps an agent from confirming.

use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub fn dir() -> Option<PathBuf> {
    crate::socket_path().and_then(|s| s.parent().map(|p| p.join("mind-confirm")))
}

fn token_path(dir: &Path, review: &str) -> Option<PathBuf> {
    let ok = !review.is_empty()
        && review
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-');
    ok.then(|| dir.join(format!("{review}.token")))
}

fn random_hex() -> std::io::Result<String> {
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Writes a fresh token for `review`; returns the file.
pub fn issue(dir: &Path, review: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let p = token_path(dir, review).ok_or_else(|| std::io::Error::other("bad review id"))?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)?;
    f.write_all(random_hex()?.as_bytes())?;
    f.sync_all()?;
    Ok(p)
}

/// Checks `token` against the file of `review` (constant time) and burns it when it matches.
pub fn redeem(dir: &Path, review: &str, token: &str) -> bool {
    let Some(p) = token_path(dir, review) else {
        return false;
    };
    let Ok(m) = std::fs::symlink_metadata(&p) else {
        return false;
    };
    if !m.is_file() || m.permissions().mode() & 0o077 != 0 {
        return false;
    }
    let Ok(want) = std::fs::read_to_string(&p) else {
        return false;
    };
    let (a, b) = (want.trim().as_bytes(), token.trim().as_bytes());
    if a.len() != b.len() || a.len() < 32 {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y));
    diff == 0 && std::fs::remove_file(&p).is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_time_and_exact() {
        let d = tempfile::tempdir().unwrap();
        let p = super::issue(d.path(), "rev-1").unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(!super::redeem(d.path(), "rev-1", &t[..t.len() - 1]));
        assert!(!super::redeem(d.path(), "rev-2", &t));
        assert!(!super::redeem(d.path(), "../rev-1", &t));
        assert!(super::redeem(d.path(), "rev-1", &t));
        assert!(!super::redeem(d.path(), "rev-1", &t));
    }
}
