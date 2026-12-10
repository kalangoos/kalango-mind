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
            log: log_path(),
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
    let mut cmd = Command::new(bin);
    cmd.env("XDG_RUNTIME_DIR", runtime);
    if let Some(d) = &l.data {
        cmd.env("XDG_DATA_HOME", d);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(
            l.log
                .as_deref()
                .and_then(log_file)
                .map_or_else(Stdio::null, Stdio::from),
        )
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(Some(code)) = child.try_wait() {
            return Err(format!("{} ({code})", tr("The engine exited right away")));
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
    Err(tr("The engine did not answer within 4 s.").into())
}

/// Where the engine writes when this window starts it: `$XDG_STATE_HOME/kalango/mind-app/knowd.log`.
pub fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local/state"))
        })?;
    Some(base.join("kalango/mind-app/knowd.log"))
}

fn log_file(p: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(p.parent()?).ok()?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .ok()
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
}
