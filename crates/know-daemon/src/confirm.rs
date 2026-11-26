//! The person-held capability that confirms (docs/PLANO.md §6.2, §14.10).
//!
//! Nothing a caller says makes an item `confirmed`: not a field on the wire, not a terminal (`isatty` is fakeable
//! with `script`), not the caller's cgroup (a same-user process can move itself out of the agents' slice). A
//! typed request to remember creates a **pending** item and a one-time token. The service keeps only the token's
//! SHA-256, in the review row; the token itself goes once into `$XDG_RUNTIME_DIR/kalango/mind-confirm/<review>.token`
//! (folder 0700, file 0600), which is only a way to **deliver** it to the person's session (the shell or the app,
//! which show the item). A confirmation is checked against the recorded hash, never against the file: a file
//! planted there, or a symlink, confirms nothing. Pasted (external) items get no token.
//!
//! The folders are opened with `openat(O_DIRECTORY | O_NOFOLLOW)` from the runtime folder, must belong to this uid
//! and be 0700; the token file is created relative to that handle with `O_CREAT | O_EXCL | O_NOFOLLOW`. A symlink
//! anywhere on that path is refused, and nothing outside is created or chmodded.
//!
//! The agents' sandbox (kalangod) denies that folder, writes to `/sys/fs/cgroup`, the systemd user manager's D-Bus
//! and `systemd-run` (docs/PATCH-KALANGOOS.md): that denial, not the cgroup check, keeps an agent from confirming.

use rustix::fs::{AtFlags, Mode, OFlags};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn refuse(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, what.to_owned())
}

/// Opens `name` under `parent` (creating it 0700 when missing) without following a symlink; it must belong to
/// this uid; a group/other permission on our own folder is taken away through the handle.
pub fn private_dir_at(parent: impl AsFd, name: &str) -> std::io::Result<OwnedFd> {
    let fd = match rustix::fs::openat(&parent, name, dir_flags(), Mode::empty()) {
        Ok(fd) => fd,
        Err(e) if e == rustix::io::Errno::NOENT => {
            rustix::fs::mkdirat(&parent, name, Mode::from_raw_mode(0o700))?;
            rustix::fs::openat(&parent, name, dir_flags(), Mode::empty())?
        }
        Err(e) if e == rustix::io::Errno::LOOP || e == rustix::io::Errno::NOTDIR => {
            return Err(refuse(&format!("{name} is a symlink or not a folder")))
        }
        Err(e) => return Err(e.into()),
    };
    let st = rustix::fs::fstat(&fd)?;
    if st.st_uid != rustix::process::getuid().as_raw() {
        return Err(refuse(&format!("{name} belongs to another user")));
    }
    if st.st_mode & 0o077 != 0 {
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o700))?;
    }
    Ok(fd)
}

/// `$XDG_RUNTIME_DIR/kalango`, opened safely (the runtime folder itself must be ours).
pub fn kalango_runtime_dir() -> std::io::Result<(OwnedFd, PathBuf)> {
    let rt = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| refuse("XDG_RUNTIME_DIR is not set"))?;
    let root = rustix::fs::open(
        &rt,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    if rustix::fs::fstat(&root)?.st_uid != rustix::process::getuid().as_raw() {
        return Err(refuse("the runtime folder belongs to another user"));
    }
    Ok((private_dir_at(&root, "kalango")?, rt.join("kalango")))
}

/// `$XDG_RUNTIME_DIR/kalango/mind-confirm`, opened safely, and its path (to tell the person's session).
pub fn confirm_dir() -> std::io::Result<(OwnedFd, PathBuf)> {
    let (k, p) = kalango_runtime_dir()?;
    Ok((private_dir_at(&k, "mind-confirm")?, p.join("mind-confirm")))
}

fn valid_review(review: &str) -> bool {
    !review.is_empty()
        && review
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn random_hex() -> std::io::Result<String> {
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Creates a fresh token for `review` in the folder handle; returns the token (the caller records its hash).
pub fn issue(dir: impl AsFd, review: &str) -> std::io::Result<String> {
    if !valid_review(review) {
        return Err(refuse("bad review id"));
    }
    let token = random_hex()?;
    let fd = rustix::fs::openat(
        &dir,
        format!("{review}.token").as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?;
    let mut f = std::fs::File::from(fd);
    f.write_all(token.as_bytes())?;
    f.sync_all()?;
    Ok(token)
}

/// Removes the delivery file after use (best effort: what counts is the recorded hash, cleared by the caller).
pub fn burn(dir: impl AsFd, review: &str) {
    if valid_review(review) {
        let _ = rustix::fs::unlinkat(&dir, format!("{review}.token").as_str(), AtFlags::empty());
    }
}

pub fn token_sha(token: &str) -> String {
    know_core::sha256_hex(token.trim().as_bytes())
}

/// Whether `token` is the one whose hash was recorded (constant time over the hash).
pub fn matches(recorded_sha: Option<&str>, token: &str) -> bool {
    let Some(want) = recorded_sha.filter(|s| s.len() == 64) else {
        return false;
    };
    let got = token_sha(token);
    let diff = want
        .bytes()
        .zip(got.bytes())
        .fold(0u8, |d, (a, b)| d | (a ^ b));
    diff == 0 && got.len() == want.len() && token.trim().len() >= 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_tokens_match_only_their_hash() {
        let d = tempfile::tempdir().unwrap();
        let root = rustix::fs::open(d.path(), dir_flags(), Mode::empty()).unwrap();
        let dir = private_dir_at(&root, "mind-confirm").unwrap();
        let t = issue(&dir, "rev-1").unwrap();
        let h = token_sha(&t);
        assert!(matches(Some(&h), &t));
        let wrong: String = t
            .chars()
            .map(|c| if c == 'a' { 'b' } else { 'a' })
            .collect();
        assert!(!matches(Some(&h), &wrong), "same length, other content");
        assert!(!matches(None, &t), "nothing recorded: nothing confirms");
        assert!(!matches(Some("00"), &t));
        assert!(issue(&dir, "rev-1").is_err(), "never overwrites");
        assert!(issue(&dir, "../x").is_err());
        let m = rustix::fs::statat(&dir, "rev-1.token", AtFlags::SYMLINK_NOFOLLOW).unwrap();
        assert_eq!(m.st_mode & 0o777, 0o600);
    }

    #[test]
    fn a_loosened_private_folder_is_reset_to_0700() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("mind-confirm");
        std::fs::create_dir(&f).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let root = rustix::fs::open(d.path(), dir_flags(), Mode::empty()).unwrap();
        private_dir_at(&root, "mind-confirm").unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o700,
            "M1g"
        );
    }

    #[test]
    fn symlinked_folders_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("fora");
        std::fs::create_dir(&out).unwrap();
        std::os::unix::fs::symlink(&out, d.path().join("mind-confirm")).unwrap();
        let root = rustix::fs::open(d.path(), dir_flags(), Mode::empty()).unwrap();
        assert!(private_dir_at(&root, "mind-confirm").is_err());
    }
}
