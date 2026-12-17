//! The thin client of `kalango-knowd`: one JSON line `{"args": [...]}` over `$XDG_RUNTIME_DIR/kalango/know.sock`, one
//! line back (`{"ok", "out", "err"}`). One connection per request, no events. The wire format is fixed by a
//! contract test against `know_daemon::Request` / `commands::Output` (the window never links the store: the service
//! holds the database lock, the window is only a client).
//!
//! Pattern of `kalango-train-app/src/daemon.rs` (start the service as the person's own process, detached).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::i18n::tr;

/// Timeout of a quick read (`status`, `stats`, `search`, `show`). The design's "motor desligado" says 5 s.
pub const QUICK: Duration = Duration::from_secs(5);
/// Timeout of a long call (`vault import`, `init`, `memoria importar`): the engine answers when it ends.
pub const LONG: Duration = Duration::from_secs(600);
/// The quick-read timeout: [`QUICK`], or `$KALANGO_MIND_TIMEOUT_MS` (tests and development).
pub fn timeout() -> Duration {
    // the tests talk to a real service on a loaded machine (a compile, a capture): a quick read gets 30 s there, so
    // only a service that is really stuck fails them
    #[cfg(test)]
    if std::env::var_os("KALANGO_MIND_TIMEOUT_MS").is_none() {
        return Duration::from_secs(30);
    }
    std::env::var("KALANGO_MIND_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|ms| (50..=60_000).contains(ms))
        .map_or(QUICK, Duration::from_millis)
}

/// `$KALANGO_MIND_KNOWD`: the `kalango-knowd` to start (tests and development).
pub const BIN_ENV: &str = "KALANGO_MIND_KNOWD";

/// What the service answered (`commands::Output` on the wire).
#[derive(Clone, Debug, serde::Deserialize, PartialEq, Eq)]
pub struct Answer {
    pub ok: bool,
    #[serde(default)]
    pub out: String,
    #[serde(default)]
    pub err: String,
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Nobody listens on the socket (or there is no runtime folder): the engine is stopped.
    Off,
    /// Connected, but no answer within the time: the engine is stuck or busy.
    TimedOut,
    /// What listens on the socket is not the person's own engine outside the agents (another user, a process in
    /// the agents' slice, or credentials that could not be read): nothing was written to it.
    Untrusted,
    /// Anything else (a broken line, an unreadable answer).
    Broken(String),
}

/// What the window says when it refuses the program on the socket ([`Failure::Untrusted`]).
pub fn untrusted_text() -> &'static str {
    tr("What answers at the engine's address is not your own engine (it belongs to another user or runs among the agents), so the window sent it nothing.")
}

/// Whether the window refuses to write to the program on the other end of the socket: another (effective) uid, or
/// a cgroup inside the agents' slice. The cgroup rule is the one the window applies to itself
/// ([`crate::confirm::refused_by_cgroup`]), so a cgroup that could not be read (or says nothing) is a refusal too.
pub fn peer_refused(peer_uid: u32, own_uid: u32, peer_cgroup: Option<&str>) -> bool {
    peer_uid != own_uid
        || crate::confirm::refused_by_cgroup(peer_cgroup.filter(|c| !c.trim().is_empty()))
}

/// `/proc/<pid>/cgroup`, or `None` when it cannot be read.
fn proc_cgroup(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()
}

/// Judges the program on the other end of `s` by its `SO_PEERCRED` (uid and pid) with [`peer_refused`];
/// `cgroup_of` reads a pid's cgroup (the tests play a peer among the agents). Fails closed.
fn check_peer(s: &UnixStream, cgroup_of: fn(i32) -> Option<String>) -> Result<(), Failure> {
    let cred = rustix::net::sockopt::socket_peercred(s).map_err(|_| Failure::Untrusted)?;
    let cgroup = cgroup_of(cred.pid.as_raw_nonzero().get());
    if peer_refused(
        cred.uid.as_raw(),
        rustix::process::geteuid().as_raw(),
        cgroup.as_deref(),
    ) {
        Err(Failure::Untrusted)
    } else {
        Ok(())
    }
}

#[derive(serde::Serialize)]
struct Request<'a> {
    args: &'a [String],
}

/// `$XDG_RUNTIME_DIR/kalango/know.sock`.
pub fn socket_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("kalango").join("know.sock"))
}

/// Sends the CLI arguments (without the program name) and waits up to `timeout` for the answer.
pub fn request(sock: &Path, args: &[String], timeout: Duration) -> Result<Answer, Failure> {
    let mut line =
        serde_json::to_vec(&Request { args }).map_err(|e| Failure::Broken(e.to_string()))?;
    line.push(b'\n');
    exchange(sock, &line, timeout)
}

/// Sends one request line already built (ending in `\n`) and reads the answer. The confirmation builds its own line
/// so it can wipe the token from it afterwards (`confirm.rs`).
pub fn exchange(sock: &Path, line: &[u8], timeout: Duration) -> Result<Answer, Failure> {
    exchange_with(sock, line, timeout, proc_cgroup)
}

/// [`exchange`] with the reader of the peer's cgroup given.
fn exchange_with(
    sock: &Path,
    line: &[u8],
    timeout: Duration,
    cgroup_of: fn(i32) -> Option<String>,
) -> Result<Answer, Failure> {
    let mut s = UnixStream::connect(sock).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => Failure::Off,
        _ => Failure::Broken(e.to_string()),
    })?;
    // before a single byte goes out (the confirmation's line carries the one-time key, the others the person's
    // questions): the listener must be this person's own process outside the agents. Every call pays for it; it is
    // one getsockopt and one small read of /proc.
    check_peer(&s, cgroup_of)?;
    s.set_read_timeout(Some(timeout))
        .and_then(|()| s.set_write_timeout(Some(Duration::from_secs(10))))
        .map_err(|e| Failure::Broken(e.to_string()))?;
    s.write_all(line)
        .map_err(|e| Failure::Broken(e.to_string()))?;
    let mut answer = String::new();
    match BufReader::new(&s).read_line(&mut answer) {
        Ok(0) => Err(Failure::Broken(tr("empty answer").to_owned())),
        Ok(_) => serde_json::from_str(&answer).map_err(|e| Failure::Broken(e.to_string())),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(Failure::TimedOut)
        }
        Err(e) => Err(Failure::Broken(e.to_string())),
    }
}

/// `--json` goes first, as the service expects.
pub fn json_args(args: &[&str]) -> Vec<String> {
    std::iter::once("--json")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect()
}

/// Looks for `kalango-knowd`: `$KALANGO_MIND_KNOWD`, then next to this program, then the directories of `$PATH`.
pub fn find_binary() -> Option<PathBuf> {
    let is_file = |p: &Path| p.is_file();
    if let Some(p) = std::env::var_os(BIN_ENV)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
    {
        return is_file(&p).then_some(p);
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        let p = dir.join("kalango-knowd");
        if is_file(&p) {
            return Some(p);
        }
    }
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|d| d.join("kalango-knowd"))
            .find(|p| is_file(p))
    })
}

/// Starts `kalango-knowd` as the person's own process, detached from the window (its own process group: closing
/// the window does not stop the engine). Returns once the socket answers, or the reason it did not. Never as root.
pub fn start() -> Result<(), String> {
    start_with(&Launch::from_env())
}

/// What [`start`] takes from this process, kept apart so a test can start a real engine in folders of its own.
pub struct Launch {
    /// This process runs as root (the window never starts the engine then).
    pub root: bool,
    /// `$XDG_RUNTIME_DIR`: the socket is `<runtime>/kalango/know.sock`.
    pub runtime: Option<PathBuf>,
    /// `$XDG_DATA_HOME`, handed to the engine as it is (unset: the engine's own default).
    pub data: Option<std::ffi::OsString>,
    /// The `kalango-knowd` to run ([`find_binary`]).
    pub bin: Option<PathBuf>,
    /// Where the engine's errors go ([`log_path`]); `None` drops them.
    pub log: Option<PathBuf>,
}

impl Launch {
    pub fn from_env() -> Launch {
        Launch {
            root: rustix::process::geteuid().is_root(),
            runtime: std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            data: std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()),
            bin: find_binary(),
            log: log_path().inspect(|new| {
                if let Some(old) = old_log_path() {
                    move_old_log(&old, new);
                }
            }),
        }
    }
}

/// [`start`] with what it needs given.
pub fn start_with(l: &Launch) -> Result<(), String> {
    if l.root {
        return Err(
            tr("The window does not start the engine as root: open it as your own user.").into(),
        );
    }
    let runtime = l
        .runtime
        .as_deref()
        .ok_or_else(|| tr("There is no runtime folder (XDG_RUNTIME_DIR).").to_string())?;
    let sock = runtime.join("kalango").join("know.sock");
    let bin = l.bin.as_deref().ok_or_else(|| {
        tr("kalango-knowd was not found next to this program nor in PATH.").to_string()
    })?;
    // the log file says this window started the engine (its time also tells "Ver o registro" that the file, not the
    // journal, is the newest log: [`log_to_show`]). A start that fails keeps its lines there, but gives the file back
    // the time it had: an engine of this window that never ran must not hide the journal of the one that runs
    let before = l
        .log
        .as_deref()
        .and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
        .unwrap_or(std::time::UNIX_EPOCH);
    let log = l.log.as_deref().and_then(log_file);
    let keep = log.as_ref().and_then(|f| f.try_clone().ok());
    let failed = |why: String| -> Result<(), String> {
        if let Some(f) = keep.as_ref() {
            let _ = f.set_modified(before);
        }
        Err(why)
    };
    if let Some(mut f) = log.as_ref() {
        let _ = writeln!(
            f,
            "--- {} {} ({})",
            utc_now(),
            tr("kalango-knowd started by the Kalango Mind window"),
            bin.display()
        );
    }
    let mut cmd = Command::new(bin);
    cmd.env("XDG_RUNTIME_DIR", runtime);
    if let Some(d) = &l.data {
        cmd.env("XDG_DATA_HOME", d);
    }
    let mut child = match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.map_or_else(Stdio::null, Stdio::from))
        .process_group(0)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return failed(format!("{}: {e}", bin.display())),
    };
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(Some(code)) = child.try_wait() {
            return failed(format!("{} ({code})", tr("The engine exited right away")));
        }
        if request(&sock, &json_args(&["status"]), Duration::from_millis(800)).is_ok() {
            // the engine outlives the window: reap it in the background if it exits while we are open
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    // a failed start too: the file keeps its lines but not the time (an engine that comes up later makes it the
    // newest again by writing)
    failed(tr("The engine did not answer within 4 s.").into())
}

/// Where the engine writes when this window starts it: `$XDG_DATA_HOME/kalango/mind/logs/knowd.log`, in the engine's
/// own folder, which KalangoOS keeps from the agents as it keeps the database the log speaks of (`MIND_PROTECTED`).
pub fn log_path() -> Option<PathBuf> {
    let home = data_home();
    (!home.as_os_str().is_empty()).then(|| home.join("kalango/mind/logs/knowd.log"))
}

/// The log's folder, made only for the person (0700), as the engine's own folder; one made before with another mode
/// is made private too (only that folder: the ones above are the engine's).
fn private_dir(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(d)?;
    let meta = std::fs::symlink_metadata(d)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other(crate::i18n::trf(
            "{path} is not a folder",
            &[("path", d.display().to_string())],
        )));
    }
    if meta.permissions().mode() & 0o777 != 0o700 {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Where the window's log was before it moved to the engine's folder: `$XDG_STATE_HOME/kalango/mind-app/knowd.log`.
fn old_log_path() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local/state"))
        })
        .map(|s| s.join("kalango/mind-app/knowd.log"))
}

/// The log of an older version, outside the engine's folder, moved into it (or dropped when there is one there
/// already), and its folder removed when nothing else is left in it. A log that could not be moved (the folder is not
/// usable, the disk is full) stays where it is, for the next start to try again.
fn move_old_log(old: &Path, new: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(old) else {
        return;
    };
    if meta.is_file() && !new.exists() {
        let moved = new.parent().is_some_and(|d| private_dir(d).is_ok())
            && (std::fs::rename(old, new).is_ok() || copy_keeping_time(old, new, &meta));
        if !moved {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o600));
    }
    let _ = std::fs::remove_file(old);
    if let Some(dir) = old.parent() {
        let _ = std::fs::remove_dir(dir);
    }
}

/// A copy (the two folders on different file systems) with the old log's time: a copy made now would count as the
/// newest log ([`pick_log`]) over the journal of the engine that runs.
fn copy_keeping_time(old: &Path, new: &Path, meta: &std::fs::Metadata) -> bool {
    if std::fs::copy(old, new).is_err() {
        return false;
    }
    if let Ok(t) = meta.modified() {
        let _ = std::fs::File::options()
            .append(true)
            .open(new)
            .and_then(|f| f.set_modified(t));
    }
    true
}

fn log_file(p: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    private_dir(p.parent()?).ok()?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(p)
        .ok()?;
    // (the mode above is only for a new file: one from before is made private too)
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
        .ok()?;
    Some(f)
}

/// The systemd units whose journal is the engine's: the service (started by its socket) and the scopes of its heavy
/// work (`know_daemon::background::SCOPE_PREFIX`, one per job: a pattern `journalctl -u` takes).
pub const JOURNAL_UNITS: [&str; 2] = ["kalango-knowd.service", "kalango-conhecimento-*.scope"];
/// How many lines of the journal "Ver o registro" shows (the newest).
pub const JOURNAL_LINES: u32 = 2000;
/// How long "Ver o registro" waits for each `journalctl` (a big journal on a slow disk) before it ends it: the
/// window's other requests to the engine wait behind it.
pub const JOURNAL_WAIT: Duration = Duration::from_secs(5);

/// Where "Ver o registro" looks (docs/TELAS.md §5.4). The engine writes in one of two places: the file
/// [`log_path`] when this window started it ([`start_with`]), the person's systemd journal when its socket did (the
/// way every KalangoOS session starts it).
pub struct Logs {
    /// [`log_path`].
    pub file: Option<PathBuf>,
    /// Where the journal's lines are written for the editor to open: `knowd-journal.log` beside the file.
    pub snapshot: Option<PathBuf>,
    /// The `journalctl` to run (`journalctl` from `PATH`; a test gives its own).
    pub journalctl: PathBuf,
}

impl Logs {
    pub fn from_env() -> Logs {
        let file = log_path();
        if let (Some(old), Some(new)) = (old_log_path(), file.as_deref()) {
            move_old_log(&old, new);
        }
        Logs {
            snapshot: file
                .as_deref()
                .and_then(Path::parent)
                .map(|d| d.join("knowd-journal.log")),
            file,
            journalctl: PathBuf::from("journalctl"),
        }
    }
}

/// Which log is the engine's now: the one written last. `None`: neither exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogSource {
    File,
    Journal,
}

/// The newest of the two wins: the file's last write ([`start_with`] writes a line each time this window starts the
/// engine) against the journal's last entry of [`JOURNAL_UNITS`] (systemd writes one each time the socket starts it).
pub fn pick_log(
    file: Option<std::time::SystemTime>,
    journal: Option<std::time::SystemTime>,
) -> Option<LogSource> {
    match (file, journal) {
        (None, None) => None,
        (Some(_), None) => Some(LogSource::File),
        (None, Some(_)) => Some(LogSource::Journal),
        (Some(f), Some(j)) if f > j => Some(LogSource::File),
        _ => Some(LogSource::Journal),
    }
}

fn journal_args(extra: &[&str]) -> Vec<String> {
    let mut a = vec![
        "--user".to_owned(),
        "--no-pager".to_owned(),
        "--quiet".to_owned(),
    ];
    for u in JOURNAL_UNITS {
        a.push("-u".into());
        a.push(u.into());
    }
    a.extend(extra.iter().map(|s| s.to_string()));
    a
}

/// Runs `journalctl` with `args`, ended after `wait`: what it wrote, or what went wrong (it could not run, it
/// failed, saying why or with its exit status, or it did not finish in time).
fn journalctl_output(
    journalctl: &Path,
    args: &[String],
    wait: Duration,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut child = Command::new(journalctl)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", journalctl.display()))?;
    // read while it runs (a full pipe would hold it); not waited for when it is ended
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let end = std::time::Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::i18n::trf(
                    "journalctl did not finish within {seconds} s",
                    &[("seconds", wait.as_secs().to_string())],
                ));
            }
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    if !status.success() {
        let said = String::from_utf8_lossy(&err).trim().to_owned();
        return Err(if said.is_empty() {
            crate::i18n::trf(
                "journalctl ended with {status}",
                &[("status", status.to_string())],
            )
        } else {
            said
        });
    }
    Ok(out)
}

/// The time of the journal's newest entry of the engine's units (`journalctl -o json -n 1`); `Ok(None)` when it has
/// none, an error when there is no journal to read (no `journalctl`, no permission, no journal at all, or none
/// within `wait`).
pub fn journal_newest(
    journalctl: &Path,
    wait: Duration,
) -> Result<Option<std::time::SystemTime>, String> {
    let out = journalctl_output(journalctl, &journal_args(&["-n", "1", "-o", "json"]), wait)?;
    Ok(newest_of_json(&String::from_utf8_lossy(&out)))
}

/// `__REALTIME_TIMESTAMP` (microseconds since the epoch) of the last JSON entry of `journalctl -o json`.
pub fn newest_of_json(text: &str) -> Option<std::time::SystemTime> {
    let us = text
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find_map(|v| v.get("__REALTIME_TIMESTAMP")?.as_str()?.parse::<u64>().ok())?;
    Some(std::time::UNIX_EPOCH + Duration::from_micros(us))
}

/// What "Ver o registro" opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFound {
    /// The log; `None`: there is none yet.
    pub path: Option<PathBuf>,
    /// The journal could not be read, so the file is opened, and it may not be the engine's newest log: why, to say
    /// beside it.
    pub journal_error: Option<String>,
}

/// The log to open for "Ver o registro": the file, or the journal's newest [`JOURNAL_LINES`] lines of the engine's
/// units written to [`Logs::snapshot`] (with the command that read them on top). An error when there is no file and
/// the journal cannot be read (not the same as a journal without the engine, which is "no log yet"); with a file, a
/// journal that cannot be read opens the file and says why ([`LogFound::journal_error`]).
pub fn log_to_show(l: &Logs, wait: Duration) -> Result<LogFound, String> {
    let file = l
        .file
        .as_ref()
        .and_then(|p| Some((p.clone(), std::fs::metadata(p).ok()?.modified().ok()?)));
    let unreadable = |e: String| {
        crate::i18n::trf(
            "the system journal could not be read ({error})",
            &[("error", e)],
        )
    };
    let file_instead = |e: String| match &file {
        Some((p, _)) => Ok(LogFound {
            path: Some(p.clone()),
            journal_error: Some(unreadable(e)),
        }),
        None => Err(unreadable(e)),
    };
    let journal = match journal_newest(&l.journalctl, wait) {
        Ok(j) => j,
        Err(e) => return file_instead(e),
    };
    let found = |path: Option<PathBuf>| {
        Ok(LogFound {
            path,
            journal_error: None,
        })
    };
    match pick_log(file.as_ref().map(|f| f.1), journal) {
        None => found(None),
        Some(LogSource::File) => found(file.map(|f| f.0)),
        Some(LogSource::Journal) => {
            let Some(snapshot) = l.snapshot.as_deref() else {
                return found(None);
            };
            let lines = JOURNAL_LINES.to_string();
            let args = journal_args(&["-n", &lines, "-o", "short-iso"]);
            let out = match journalctl_output(&l.journalctl, &args, wait) {
                Ok(out) => out,
                Err(e) => return file_instead(e),
            };
            write_private(snapshot, &journal_text(&args, &out)).map_err(|e| e.to_string())?;
            found(Some(snapshot.to_owned()))
        }
    }
}

/// What the snapshot holds: the command, then its lines as they came.
pub fn journal_text(args: &[String], lines: &[u8]) -> Vec<u8> {
    let mut t = format!("# journalctl {}\n", args.join(" ")).into_bytes();
    t.extend_from_slice(lines);
    t
}

/// Replaces `p` with `bytes`, readable only by the person (the folder is made if needed).
fn write_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(d) = p.parent() {
        private_dir(d)?;
    }
    let tmp = p.with_extension("log.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(&tmp)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(&tmp, p)
}

/// Now as `YYYY-MM-DDTHH:MM:SSZ` (the log file's line when this window starts the engine).
fn utc_now() -> String {
    let ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64);
    know_daemon::views::rfc3339(ns)
}

/// `$XDG_DATA_HOME` (or `~/.local/share`): where the Memory of the agent lives, in `kalango/`.
pub fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_default()
}

/// The folder of the engine's data (`$XDG_DATA_HOME/kalango`), for "Abrir a pasta".
pub fn data_dir() -> PathBuf {
    data_home().join("kalango")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_goes_first() {
        assert_eq!(json_args(&["stats"]), ["--json", "stats"]);
    }

    #[test]
    fn a_missing_socket_is_off_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let r = request(&dir.path().join("no.sock"), &json_args(&["status"]), QUICK);
        assert_eq!(r, Err(Failure::Off));
    }

    const AGENT: &str = "0::/user.slice/user-1000.slice/user@1000.service/kalango.slice/kalango-agentes.slice/run-u7.scope\n";
    const PERSON: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-os.kalango.Mind.scope\n";

    #[test]
    fn only_the_persons_own_process_outside_the_agents_is_written_to() {
        assert!(!peer_refused(1000, 1000, Some(PERSON)));
        assert!(peer_refused(1001, 1000, Some(PERSON)), "another user");
        assert!(
            peer_refused(0, 1000, Some(PERSON)),
            "root is another user too"
        );
        assert!(peer_refused(1000, 1000, Some(AGENT)), "among the agents");
        assert!(peer_refused(1000, 1000, None), "unreadable: closed");
        assert!(peer_refused(1000, 1000, Some("")), "says nothing: closed");
        assert!(
            peer_refused(1000, 1000, Some(" \n")),
            "says nothing: closed"
        );
        // a name that only contains the slice's is not inside it (the window's own rule)
        assert!(!peer_refused(
            1000,
            1000,
            Some("0::/user.slice/x-kalango-agentes.slice.bak/y\n")
        ));
    }

    #[test]
    fn a_socketpair_peer_is_this_process_and_passes() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(check_peer(&a, proc_cgroup), Ok(()));
        // the same peer whose cgroup reads as the agents', or cannot be read: refused
        assert_eq!(
            check_peer(&a, |_| Some(AGENT.to_owned())),
            Err(Failure::Untrusted)
        );
        assert_eq!(check_peer(&a, |_| None), Err(Failure::Untrusted));
    }

    #[test]
    fn a_refused_listener_never_receives_the_line() {
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("know.sock");
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(&s).read_line(&mut line);
                log.lock().unwrap().push(line);
                let _ = (&s).write_all(b"{\"ok\":true,\"out\":\"{}\"}\n");
            }
        });
        let line =
            b"{\"args\":[\"--json\",\"confirmar\",\"--token\",\"segredo\",\"--\",\"rev-1\"]}\n";
        // a UnixListener in this process: same uid, same cgroup, so it hears the line
        assert!(exchange(&sock, line, QUICK).unwrap().ok);
        // the same listener seen among the agents: the connection closes with nothing written
        assert_eq!(
            exchange_with(&sock, line, QUICK, |_| Some(AGENT.to_owned())),
            Err(Failure::Untrusted)
        );
        assert_eq!(
            exchange_with(&sock, line, QUICK, |_| None),
            Err(Failure::Untrusted)
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while seen.lock().unwrap().len() < 3 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen[0].contains("segredo"));
        assert_eq!(seen[1], "", "nothing reached the refused peer");
        assert_eq!(seen[2], "", "nothing reached the refused peer");
    }

    #[test]
    fn the_wire_format_is_the_services() {
        // contract: our request line parses as the service's Request, and the service's Output parses as our Answer
        let args = json_args(&["search", "orla"]);
        let line = serde_json::to_string(&Request { args: &args }).unwrap();
        let req: know_daemon::Request = serde_json::from_str(&line).unwrap();
        assert_eq!(req.args, args);
        let out = know_daemon::commands::Output {
            ok: true,
            out: "{}".into(),
            err: String::new(),
        };
        let wire = serde_json::to_string(&out).unwrap();
        let a: Answer = serde_json::from_str(&wire).unwrap();
        assert_eq!((a.ok, a.out.as_str(), a.err.as_str()), (true, "{}", ""));
    }

    #[test]
    fn the_newest_log_wins_and_none_means_no_log() {
        use std::time::{Duration as D, UNIX_EPOCH as E};
        let (old, new) = (E + D::from_secs(100), E + D::from_secs(200));
        assert_eq!(pick_log(None, None), None);
        assert_eq!(pick_log(Some(old), None), Some(LogSource::File));
        assert_eq!(pick_log(None, Some(old)), Some(LogSource::Journal));
        // the window started the engine after the socket last did: the file
        assert_eq!(pick_log(Some(new), Some(old)), Some(LogSource::File));
        // the socket started it after the window last did (every KalangoOS session): the journal
        assert_eq!(pick_log(Some(old), Some(new)), Some(LogSource::Journal));
    }

    #[test]
    fn the_journals_newest_entry_is_read_from_its_json() {
        let t =
            newest_of_json("{\"MESSAGE\":\"a\",\"__REALTIME_TIMESTAMP\":\"1765400000000000\"}\n");
        assert_eq!(
            t,
            Some(std::time::UNIX_EPOCH + Duration::from_secs(1_765_400_000))
        );
        assert_eq!(newest_of_json(""), None);
        assert_eq!(newest_of_json("-- No entries --\n"), None);
    }

    /// A `journalctl` of the test: one entry at `us` for `-o json`, two lines for the rest; `None`: no entries.
    fn fake_journalctl(dir: &Path, us: Option<u64>) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("journalctl");
        let json = us.map_or(String::new(), |us| {
            format!("printf '{{\"__REALTIME_TIMESTAMP\":\"{us}\"}}\\n'")
        });
        let lines = if us.is_some() {
            "echo '2026-12-11T10:00:00-03:00 kalangoos kalango-knowd[42]: kalango-knowd: linha do diario'"
        } else {
            ":"
        };
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in *json*) {json};; *) {lines};; esac\n",
                dir.join("args").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        runnable(&p);
        // (the probe's own call is not one of the test's)
        let _ = std::fs::remove_file(dir.join("args"));
        p
    }

    /// Waits until a script just written can run: a process another test starts while the file is open for writing
    /// keeps it busy (ETXTBSY) until that process runs its own program. The probe is ended as soon as it runs (a
    /// script that stays up would hold the test).
    fn runnable(p: &Path) {
        for _ in 0..250 {
            match Command::new(p)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Ok(mut probe) => {
                    let _ = probe.kill();
                    let _ = probe.wait();
                    break;
                }
                Err(_) => break,
            }
        }
    }

    /// A `journalctl` that fails: an error and a non-zero exit (a journal with no files at all is not this: the real one
    /// says nothing and exits with 0, which is "no log yet").
    fn broken_journalctl(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("journalctl-quebrado");
        std::fs::write(
            &p,
            "#!/bin/sh\necho 'Failed to open the journal: Permission denied' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        runnable(&p);
        p
    }

    /// The log of an older version (in the state folder) moves into the engine's folder, private, and its folder goes;
    /// with a log there already, the old one is dropped. A logs folder made before with another mode is made private.
    #[test]
    fn the_old_log_moves_into_the_engines_folder() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join("state/kalango/mind-app/knowd.log");
        let new = d.path().join("data/kalango/mind/logs/knowd.log");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "--- antigo\n").unwrap();
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::set_permissions(
            new.parent().unwrap(),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        move_old_log(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "--- antigo\n");
        assert!(!old.exists() && !old.parent().unwrap().exists());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(new.parent().unwrap()), 0o700);
        assert_eq!(mode(&new), 0o600);
        // a log in the new place already: the old one is dropped, the new one kept
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "--- mais antigo\n").unwrap();
        move_old_log(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "--- antigo\n");
        assert!(!old.exists());
        // nothing there: nothing happens
        move_old_log(&old, &new);
        assert!(new.exists());
        // a copy (another file system) keeps the old log's time: it is not made the newest log
        let earlier = std::time::UNIX_EPOCH + Duration::from_secs(5_000_000);
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "--- copiado\n").unwrap();
        std::fs::File::options()
            .append(true)
            .open(&old)
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        let copy = d.path().join("data/kalango/mind/logs/copia.log");
        assert!(copy_keeping_time(
            &old,
            &copy,
            &std::fs::symlink_metadata(&old).unwrap()
        ));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "--- copiado\n");
        assert_eq!(
            std::fs::metadata(&copy).unwrap().modified().unwrap(),
            earlier
        );
        // a log that cannot be moved (the engine's log folder is a file here) is kept where it was
        let blocked = d.path().join("data2/kalango/mind/logs");
        std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        std::fs::write(&blocked, "não é uma pasta").unwrap();
        move_old_log(&old, &blocked.join("knowd.log"));
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "--- copiado\n");
    }

    /// A start of the window that fails (here an engine that finds the database taken and exits) leaves its lines in
    /// the file, but not its time: "Ver o registro" then still opens the journal of the engine that runs.
    #[test]
    fn a_failed_start_does_not_make_the_file_the_newest_log() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("kalango-knowd");
        std::fs::write(
            &bin,
            "#!/bin/sh\necho 'another process is using the database' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        runnable(&bin);
        let file = d.path().join("data/kalango/mind/logs/knowd.log");
        let launch = Launch {
            root: false,
            runtime: Some(d.path().join("run")),
            data: None,
            bin: Some(bin),
            log: Some(file.clone()),
        };
        assert!(start_with(&launch).is_err());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("another process is using the database"),
            "{text}"
        );
        // the journal's newest line is a second after 1970: older than anything written now, newer than the file
        let logs = Logs {
            file: Some(file.clone()),
            snapshot: Some(d.path().join("data/kalango/mind/logs/knowd-journal.log")),
            journalctl: fake_journalctl(d.path(), Some(1_000_000)),
        };
        assert_eq!(
            log_to_show(&logs, JOURNAL_WAIT),
            shown(Some(
                d.path().join("data/kalango/mind/logs/knowd-journal.log")
            ))
        );
        // a file that had a time keeps that one
        let earlier = std::time::UNIX_EPOCH + Duration::from_secs(5_000_000);
        std::fs::File::options()
            .append(true)
            .open(&file)
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        assert!(start_with(&launch).is_err());
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            earlier
        );
        // an engine that stays up without answering (4 s) is a failed start too
        std::fs::write(
            launch.bin.as_ref().unwrap(),
            "#!/bin/sh\necho 'kalango-knowd: still opening the database' >&2\nexec sleep 6\n",
        )
        .unwrap();
        runnable(launch.bin.as_ref().unwrap());
        assert_eq!(
            start_with(&launch),
            Err(tr("The engine did not answer within 4 s.").into())
        );
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .contains("still opening the database"));
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            earlier
        );
    }

    /// What [`log_to_show`] gives for `path` when the journal was read.
    fn shown(path: Option<PathBuf>) -> Result<LogFound, String> {
        Ok(LogFound {
            path,
            journal_error: None,
        })
    }

    /// A `journalctl` of the test from a script body.
    fn journalctl_doing(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        runnable(&p);
        p
    }

    #[test]
    fn see_the_log_opens_the_file_or_the_journal_whichever_is_newer() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("data/kalango/mind/logs/knowd.log");
        let snapshot = d.path().join("data/kalango/mind/logs/knowd-journal.log");
        let logs = |journalctl: PathBuf| Logs {
            file: Some(file.clone()),
            snapshot: Some(snapshot.clone()),
            journalctl,
        };
        let show = |j: PathBuf| log_to_show(&logs(j), JOURNAL_WAIT);
        // nothing yet: no file, a journal without the engine
        let empty = fake_journalctl(d.path(), None);
        assert_eq!(show(empty), shown(None));
        // a journal that cannot be read is said as such, not as "no log yet": no journalctl, one that fails saying
        // why, one that fails saying nothing (its exit status), one that does not finish (ended after the wait)
        let silent = journalctl_doing(d.path(), "journalctl-mudo", "exit 4");
        let slow = journalctl_doing(d.path(), "journalctl-lento", "exec sleep 30");
        for bad in [
            d.path().join("nao-ha"),
            broken_journalctl(d.path()),
            silent.clone(),
        ] {
            let e = show(bad).unwrap_err();
            assert!(e.contains("journal") || e.contains("diário"), "{e}");
        }
        assert!(show(broken_journalctl(d.path()))
            .unwrap_err()
            .contains("Permission denied"));
        assert!(show(silent.clone()).unwrap_err().contains("exit status: 4"));
        let t = std::time::Instant::now();
        let e = log_to_show(&logs(slow.clone()), Duration::from_secs(1)).unwrap_err();
        assert!(e.contains("1 s"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        // the window started the engine: the file; with a journal that cannot be read, the file and why (the journal
        // may hold a newer log)
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "--- motor ligado pela janela\n").unwrap();
        let r = show(broken_journalctl(d.path())).unwrap();
        assert_eq!(r.path, Some(file.clone()));
        assert!(r.journal_error.unwrap().contains("Permission denied"));
        let r = log_to_show(&logs(slow), Duration::from_secs(1)).unwrap();
        assert_eq!(r.path, Some(file.clone()));
        assert!(r.journal_error.unwrap().contains("1 s"));
        let older = fake_journalctl(d.path(), Some(1_000_000));
        assert_eq!(show(older), shown(Some(file.clone())));
        // the journal is newer but its lines cannot be read: the file, and why (not a snapshot with only its header)
        let half = journalctl_doing(
            d.path(),
            "journalctl-pela-metade",
            "case \"$*\" in *json*) printf '{\"__REALTIME_TIMESTAMP\":\"4000000000000000\"}\\n';; *) exit 4;; esac",
        );
        let r = show(half).unwrap();
        assert_eq!(r.path, Some(file.clone()));
        assert!(r.journal_error.unwrap().contains("exit status: 4"));
        assert!(!snapshot.exists());
        // the socket started it later: the journal's lines of the engine's units, in a file only the person reads
        let newer = fake_journalctl(d.path(), Some(4_000_000_000_000_000));
        assert_eq!(show(newer), shown(Some(snapshot.clone())));
        let text = std::fs::read_to_string(&snapshot).unwrap();
        assert!(
            text.starts_with("# journalctl --user --no-pager --quiet -u kalango-knowd.service -u kalango-conhecimento-*.scope -n 2000 -o short-iso\n"),
            "{text}"
        );
        assert!(text.contains("linha do diario"), "{text}");
        assert_eq!(
            std::fs::metadata(&snapshot).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // and journalctl was asked only for the person's own units
        let args = std::fs::read_to_string(d.path().join("args")).unwrap();
        assert!(args.lines().all(|l| l.starts_with("--user ")), "{args}");
    }

    #[test]
    fn the_log_lives_in_the_engines_own_folder_and_only_the_person_reads_it() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("data/kalango/mind/logs/knowd.log");
        // a log from before, readable by others: made private when the window writes to it again
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "antes\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let f = log_file(&p).unwrap();
        drop(f);
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let fresh = d.path().join("outra/kalango/mind/logs/knowd.log");
        drop(log_file(&fresh).unwrap());
        assert_eq!(
            std::fs::metadata(fresh.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        // the units' pattern is the engine's scopes'
        assert!(JOURNAL_UNITS[1].starts_with(know_daemon::background::SCOPE_PREFIX));
        assert!(utc_now().ends_with('Z') && utc_now().len() == "2026-12-11T12:00:00Z".len());
    }
}
