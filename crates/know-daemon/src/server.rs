//! The service loop: accept, check the peer, run the command, answer; watch the vaults; exit when idle.

use crate::background;
use crate::commands::{self, Ctx, Output};
use crate::{lock, peer, Request};
use know_core::i18n::trf;
use know_store::Store;
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const DEFAULT_IDLE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug)]
pub struct Config {
    pub db: PathBuf,
    pub socket: PathBuf,
    /// Exit after this long without requests and without background work.
    pub idle: Duration,
    /// Callers inside this cgroup slice are refused.
    pub agent_slice: String,
    pub watch_vaults: bool,
    /// Requests being read at the same time (`KALANGO_KNOWD_MAX_CONN`, default 32).
    pub max_connections: usize,
    /// Writes waiting for the single writer thread (`KALANGO_KNOWD_WRITE_QUEUE`, default 64); beyond it the
    /// client is told "busy" at once.
    pub write_queue: usize,
}

impl Config {
    /// From the environment: `XDG_RUNTIME_DIR`, `XDG_DATA_HOME`, `KALANGO_KNOWD_IDLE_SECS`,
    /// `KALANGO_KNOWD_AGENT_SLICE` (tests only), `KALANGO_KNOWD_WATCH=0` (the jobs read theirs: `KALANGO_KNOWD_SCOPE`,
    /// `KALANGO_KNOWD_JOBS=0`, background.rs).
    pub fn from_env() -> Result<Config, String> {
        let socket =
            crate::socket_path().ok_or("XDG_RUNTIME_DIR is not set: no place for the socket")?;
        let idle = std::env::var("KALANGO_KNOWD_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_IDLE);
        Ok(Config {
            db: know_store::default_db_path(),
            socket,
            idle,
            agent_slice: peer::agents_slice(),
            watch_vaults: std::env::var("KALANGO_KNOWD_WATCH").as_deref() != Ok("0"),
            max_connections: std::env::var("KALANGO_KNOWD_MAX_CONN")
                .ok()
                .and_then(|v| parse_max_conn(&v))
                .unwrap_or(DEFAULT_MAX_CONN),
            write_queue: std::env::var("KALANGO_KNOWD_WRITE_QUEUE")
                .ok()
                .and_then(|v| parse_write_queue(&v))
                .unwrap_or(DEFAULT_WRITE_QUEUE),
        })
    }
}

const DEFAULT_MAX_CONN: usize = 32;
const DEFAULT_WRITE_QUEUE: usize = 64;

/// `KALANGO_KNOWD_WRITE_QUEUE`: 1 to 1024; anything else is ignored.
fn parse_write_queue(v: &str) -> Option<usize> {
    v.trim().parse().ok().filter(|n| (1..=1024).contains(n))
}

/// `KALANGO_KNOWD_MAX_CONN`: 1 to 1024; anything else (not a number, 0, huge) is ignored.
fn parse_max_conn(v: &str) -> Option<usize> {
    v.trim().parse().ok().filter(|n| (1..=1024).contains(n))
}

/// `KALANGO_KNOWD_REQUEST_DEADLINE_MS`: 50 ms to 60 s; anything else is ignored (the default stays).
fn parse_deadline_ms(v: &str) -> Option<Duration> {
    v.trim()
        .parse::<u64>()
        .ok()
        .filter(|ms| (50..=60_000).contains(ms))
        .map(Duration::from_millis)
}

/// What the read loop does when its deadline has passed: the first time it reads once more (under load the thread
/// can wake late, with bytes already waiting in the socket that a deadline passed while it slept must not discard);
/// the second time it gives up.
fn give_up(left: Duration, expired: &mut bool) -> bool {
    if !left.is_zero() {
        return false;
    }
    if *expired {
        return true;
    }
    *expired = true;
    false
}

/// The listening socket systemd passed (socket activation: `LISTEN_PID` is us, `LISTEN_FDS` is 1, fd 3). Called
/// first thing, before the service opens anything, so fd 3 can only be what the parent passed. fd 3 is adopted
/// only after it is checked, through a borrow that never closes it, to be a socket in the listening state;
/// otherwise it is left exactly as it is (it is not ours).
#[allow(unsafe_code)]
fn activated_listener() -> Option<UnixListener> {
    use std::os::fd::{BorrowedFd, FromRawFd};
    let pid: u32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    let fds = std::env::var("LISTEN_FDS").ok()?;
    std::env::remove_var("LISTEN_PID");
    std::env::remove_var("LISTEN_FDS");
    std::env::remove_var("LISTEN_FDNAMES");
    if pid != std::process::id() || fds != "1" {
        return None;
    }
    // SAFETY: borrow_raw only requires fd 3 to stay open while the borrow lives; the borrow is used for two
    // syscalls right here, nothing in this process closes fd 3 meanwhile (no other thread exists yet), and a
    // borrowed fd is never closed on drop. If fd 3 is not open, fstat fails with EBADF and nothing else happens.
    let fd = unsafe { BorrowedFd::borrow_raw(3) };
    let st = rustix::fs::fstat(fd).ok()?;
    let is_socket = rustix::fs::FileType::from_raw_mode(st.st_mode) == rustix::fs::FileType::Socket;
    if !is_socket || !rustix::net::sockopt::socket_acceptconn(fd).ok()? {
        return None;
    }
    // the activator passes it inheritable: a process this service starts (a background job, systemd-run, what the
    // job runs) must not get the listening socket
    rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC).ok()?;
    // SAFETY: fd 3 is open, is a listening socket (checked above), and was handed to this process by the socket
    // activation protocol for it to own (LISTEN_PID is us, LISTEN_FDS=1, the variables are now removed so nothing
    // adopts it twice); nothing else in the process refers to it.
    Some(unsafe { UnixListener::from_raw_fd(3) })
}

fn bind(path: &Path) -> std::io::Result<UnixListener> {
    // %t/kalango is opened without following symlinks, must be ours and 0700 (nothing outside is chmodded)
    let (_dir, dir_path) = crate::confirm::kalango_runtime_dir()?;
    if path.parent() != Some(dir_path.as_path()) {
        return Err(std::io::Error::other(
            "the socket must live in $XDG_RUNTIME_DIR/kalango",
        ));
    }
    if path.exists() {
        // a socket left by a service that died: nobody answers it
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another kalango-knowd answers",
            ));
        }
        std::fs::remove_file(path)?;
    }
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

fn now_s() -> i64 {
    know_core::time::now_ns() / 1_000_000_000
}

fn answer(s: &mut UnixStream, o: &Output) {
    let mut line = serde_json::to_string(o).unwrap_or_default();
    line.push('\n');
    let _ = s.write_all(line.as_bytes());
}

fn refused(s: &mut UnixStream, e: &str) {
    answer(
        s,
        &Output {
            ok: false,
            out: String::new(),
            err: e.to_owned(),
        },
    );
}

/// One connection, read in its own thread: a client that connects and says nothing (or slowly) never holds the
/// service; the request goes to the main loop, which owns the store.
/// Runs `f` with the vault watchers stopped; `None` (and `f` not run) when a running sync does not finish within
/// `limit`: forgetting never runs next to a sync that could read back what it removes.
pub(crate) fn with_watchers_paused<T>(
    gate: &know_vault::sync::Gate,
    limit: Duration,
    f: impl FnOnce() -> T,
) -> Option<T> {
    let stopped = gate.pause_for(limit);
    let r = stopped.then(f);
    gate.resume();
    r
}

/// Largest request line accepted (a command line is a few hundred bytes).
const MAX_REQUEST: u64 = 64 * 1024;

/// Progress deadline: once a request has started (first byte in), the whole line must arrive within this time or
/// the connection loses its reading slot. A real client writes the line in one go; this is not a patience limit.
const REQUEST_DEADLINE: Duration = Duration::from_secs(1);

/// Time for the first byte of a request (a real client writes its request right after connecting).
const FIRST_BYTE: Duration = Duration::from_millis(250);

/// How long a request that already started waits for a free reading slot before the service answers "busy".
const SLOT_WAIT: Duration = Duration::from_millis(400);

/// How long a new connection waits for a free first-byte slot before the service answers "busy".
const FIRST_BYTE_WAIT: Duration = Duration::from_millis(300);

/// A counted pool of slots with a total and a per-process limit (pid from `SO_PEERCRED`).
struct Pool {
    held: std::sync::Mutex<std::collections::HashMap<u32, usize>>,
    total: usize,
    per_pid: usize,
}

impl Pool {
    fn new(total: usize, per_pid: usize) -> Self {
        Pool {
            held: std::sync::Mutex::new(std::collections::HashMap::new()),
            total,
            per_pid: per_pid.max(1),
        }
    }

    /// Slots held right now.
    fn in_use(&self) -> usize {
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .sum()
    }

    /// A slot for `pid`, waiting up to `wait` for one to free up.
    fn acquire(self: &Arc<Self>, pid: u32, wait: Duration) -> Option<Slot> {
        let until = std::time::Instant::now() + wait;
        loop {
            {
                let mut m = self.held.lock().unwrap_or_else(|e| e.into_inner());
                let total: usize = m.values().sum();
                let mine = m.get(&pid).copied().unwrap_or(0);
                if total < self.total && mine < self.per_pid {
                    *m.entry(pid).or_insert(0) += 1;
                    return Some(Slot {
                        pool: self.clone(),
                        pid,
                    });
                }
            }
            if std::time::Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A slot, given back when dropped.
struct Slot {
    pool: Arc<Pool>,
    pid: u32,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.pool.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.pid) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.pid);
            }
        }
    }
}

/// Connection pools, all limited in total and per process so that one process (even with hundreds of connections)
/// never takes a pool whole:
/// - `open`: threads alive (`8 x max`, `2 x max` per process), refused at once beyond that;
/// - `first`: connections waiting for their first byte (`4 x max`, `max` per process), each held at most
///   [`FIRST_BYTE`]; a newcomer waits up to [`FIRST_BYTE_WAIT`] for one;
/// - `reading`: requests started but incomplete (`max`, a quarter per process); a whole line that arrives at once
///   needs none.
struct Slots {
    open: Arc<Pool>,
    first: Arc<Pool>,
    reading: Arc<Pool>,
    /// Writes waiting for (or running on) the writer thread, a quarter of them at most per process. Each one holds
    /// its client's socket, so this is also what keeps the file descriptors bounded.
    write: Arc<Pool>,
    /// `REQUEST_DEADLINE` (`KALANGO_KNOWD_REQUEST_DEADLINE_MS` overrides it, 50 ms to 60 s; meant for tests).
    deadline: Duration,
}

impl Slots {
    #[cfg(test)]
    fn new(max: usize) -> Self {
        Self::with_queue(max, DEFAULT_WRITE_QUEUE)
    }

    fn with_queue(max: usize, queue: usize) -> Self {
        Slots {
            open: Arc::new(Pool::new(8 * max, 2 * max)),
            first: Arc::new(Pool::new(4 * max, max)),
            reading: Arc::new(Pool::new(max, max / 4)),
            write: Arc::new(Pool::new(queue, queue / 4)),
            deadline: std::env::var("KALANGO_KNOWD_REQUEST_DEADLINE_MS")
                .ok()
                .and_then(|v| parse_deadline_ms(&v))
                .unwrap_or(REQUEST_DEADLINE),
        }
    }
}

fn busy(s: &mut UnixStream) {
    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
    refused(
        s,
        "kalango-knowd is busy (too many open requests); try again",
    );
}

fn read_request(
    mut s: UnixStream,
    agent_slice: &str,
    tx: &std::sync::mpsc::Sender<(Request, UnixStream, u32)>,
    slots: &Slots,
    pid: u32,
) {
    let mut reading: Option<Slot> = None;
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
    let from_broker = match peer::check(&s, agent_slice) {
        Ok(p) => p.from_broker,
        Err(e) => {
            eprintln!("kalango-knowd: {e}");
            refused(&mut s, &e.to_string());
            return;
        }
    };
    let mut waiting = match slots.first.acquire(pid, FIRST_BYTE_WAIT) {
        Some(w) => Some(w),
        None => return busy(&mut s),
    };
    // before the first byte only FIRST_BYTE counts; once it arrives (and a slot is held) the whole line must come
    // within REQUEST_DEADLINE (not each read: a client trickling one byte at a time would otherwise hold a reader)
    let mut deadline = std::time::Instant::now() + FIRST_BYTE;
    let mut buf: Vec<u8> = Vec::with_capacity(512);
    let mut chunk = [0u8; 4096];
    let mut expired = false;
    loop {
        use std::io::Read;
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if give_up(left, &mut expired) {
            // a connection that sends nothing is dropped quietly; one that started and stalled is told
            if !buf.is_empty() {
                refused(&mut s, "request took too long");
            }
            return;
        }
        let _ = s.set_read_timeout(Some(
            left.clamp(Duration::from_millis(1), Duration::from_millis(500)),
        ));
        match (&s).read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.contains(&b'\n') {
                    break;
                }
                // only a request still incomplete after its first bytes needs a reading slot: a whole line that
                // arrived at once (every real client) is already in memory and never waits behind half-sent ones
                if reading.is_none() {
                    reading = match slots.reading.acquire(pid, SLOT_WAIT) {
                        Some(r) => Some(r),
                        None => return busy(&mut s),
                    };
                    drop(waiting.take());
                    deadline = std::time::Instant::now() + slots.deadline;
                    expired = false;
                }
                if buf.len() as u64 >= MAX_REQUEST {
                    refused(&mut s, "request too long");
                    return;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return,
        }
    }
    let end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
    let line = String::from_utf8_lossy(&buf[..end]).into_owned();
    drop(reading);
    match serde_json::from_str::<Request>(&line) {
        Ok(req) if !peer::broker_request_allowed(from_broker, req.agent.as_deref()) => {
            eprintln!("kalango-knowd: refused: a request from kalangod without its agent");
            refused(&mut s, "kalangod's requests name the agent they are for");
        }
        Ok(req) => {
            let _ = tx.send((req, s, pid));
        }
        Err(_) => refused(&mut s, "bad request"),
    }
}

/// What the main loop does with a request.
enum Plan {
    /// Answered at once (parse errors, `--help`, refusals).
    Now(Output),
    /// A short read: served by the main loop with its own connection.
    Read(commands::Cli, Ctx),
    /// Anything that may write (and so may take long): the single writer thread, in arrival order. The arguments
    /// as they came go along: heavy work is handed to a job of its own (`background.rs`), which parses them again.
    Write(commands::Cli, Ctx, Vec<String>),
}

/// Commands that only read and finish quickly (a search has its own time budget): they never wait behind a
/// `forget` or an import.
fn reads_only(cmd: &commands::Cmd) -> bool {
    use commands::Cmd;
    matches!(
        cmd,
        Cmd::Search { .. }
            | Cmd::Show { .. }
            | Cmd::Neighbors { .. }
            | Cmd::Central { .. }
            | Cmd::Status
            | Cmd::Stats
            | Cmd::Vaults
            | Cmd::Reviews { .. }
            | Cmd::Review { .. }
            | Cmd::Quarantine {
                cmd: commands::QuarantineCmd::List { .. }
            }
    )
}

fn refusal(err: String) -> Plan {
    Plan::Now(Output {
        ok: false,
        out: String::new(),
        err,
    })
}

fn plan(req: Request) -> Plan {
    // a request kalangod sends for an agent runs with that agent's grant, and only the agents' commands
    let ctx = match req.agent.as_deref() {
        None => Ctx::served_person(),
        Some(a) if crate::valid_agent_id(a) => Ctx::served_agent(a),
        Some(_) => return refusal(know_core::i18n::tr("Not a valid agent").into()),
    };
    let raw = req.args.clone();
    let args = std::iter::once("kalango-mind".to_owned()).chain(req.args);
    match <commands::Cli as clap::Parser>::try_parse_from(args) {
        Ok(cli) if cli.db.is_some() => refusal(
            "--db opens another database directly; the service serves only its own".into(),
        ),
        Ok(cli) if ctx.agent.is_some() && !crate::agent_request_allowed(&cli.cmd) => {
            refusal(
                know_core::i18n::tr(
                    "Agents may only search, show, read the confirmed memory and propose; the rest is yours",
                )
                .into(),
            )
        }
        Ok(cli) if reads_only(&cli.cmd) => Plan::Read(cli, ctx),
        Ok(cli) => Plan::Write(cli, ctx, raw),
        Err(e) => Plan::Now(Output {
            ok: !e.use_stderr(),
            out: if e.use_stderr() {
                String::new()
            } else {
                e.to_string()
            },
            err: if e.use_stderr() {
                e.to_string()
            } else {
                String::new()
            },
        }),
    }
}

/// How long a forget waits for a running vault sync to finish before refusing.
const FORGET_PAUSE: Duration = Duration::from_secs(10);

fn run_cli(
    cli: &commands::Cli,
    ctx: &Ctx,
    store: &mut Store,
    gate: &know_vault::sync::Gate,
) -> Output {
    run_cli_within(cli, ctx, store, gate, FORGET_PAUSE)
}

fn run_cli_within(
    cli: &commands::Cli,
    ctx: &Ctx,
    store: &mut Store,
    gate: &know_vault::sync::Gate,
    pause: Duration,
) -> Output {
    // while forgetting, the watchers hold still (no WAL readers, no re-reading a mirror being removed)
    let forgetting = matches!(
        cli.cmd,
        commands::Cmd::Forget { yes: true, .. }
            | commands::Cmd::Quarantine {
                cmd: commands::QuarantineCmd::Drop { .. } | commands::QuarantineCmd::Release { .. }
            }
    );
    if forgetting {
        match with_watchers_paused(gate, pause, || commands::execute(cli, store, ctx)) {
            Some(o) => o,
            None => Output {
                ok: false,
                out: String::new(),
                err: know_core::i18n::tr(
                    "A vault sync is still running; nothing was forgotten. Try again in a moment.",
                )
                .into(),
            },
        }
    } else {
        commands::execute(cli, store, ctx)
    }
}

/// Work for the writer thread. Each job holds its slot of the write queue until it is done (or dropped).
enum Job {
    Cmd(Box<commands::Cli>, Ctx, Vec<String>, UnixStream, Slot),
    /// Pending cleanup and the daily retention.
    Upkeep(Slot),
}

/// The single writer: every request that may write or take long runs here, one at a time and in the order it
/// arrived, on its own connection (WAL: the main loop keeps answering short reads meanwhile). The confirmation
/// token, the peer checks and the forget itself are exactly the code that ran in the main loop before. A panic in
/// one command is answered as an internal error and the thread goes on.
fn writer_thread(
    db: PathBuf,
    jobs: std::sync::mpsc::Receiver<Job>,
    gate: Arc<know_vault::sync::Gate>,
    activity: Arc<AtomicI64>,
    changed: Arc<AtomicBool>,
    runner: background::Runner,
) {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let mut store = Store::open(&db);
    for job in jobs {
        match job {
            Job::Cmd(cli, ctx, args, mut s, _slot) => {
                let run = catch_unwind(AssertUnwindSafe(|| {
                    // heavy work in a process (and a scope) of its own, which runs it as the person's; here only when
                    // no process could start (an agent's request never is heavy: `plan` lets agents only search, show,
                    // read the confirmed memory and propose)
                    if background::is_heavy(&cli.cmd) {
                        if let Some(o) =
                            background::run(&runner, background::Work::Command(args.clone()))
                        {
                            return o;
                        }
                    }
                    match store.as_mut() {
                        Ok(st) => run_cli(&cli, &ctx, st, &gate),
                        Err(e) => Output {
                            ok: false,
                            out: String::new(),
                            err: e.to_string(),
                        },
                    }
                }));
                let (o, panicked) = match run {
                    Ok(o) => (o, None),
                    Err(p) => {
                        eprintln!("kalango-knowd: a command panicked: {}", panic_text(&*p));
                        (
                            Output {
                                ok: false,
                                out: String::new(),
                                err: know_core::i18n::tr("Internal error").into(),
                            },
                            Some(p),
                        )
                    }
                };
                answer(&mut s, &o);
                #[cfg(feature = "test-hooks")]
                if let (Some(p), commands::Cmd::TestPanic { fatal: true }) = (panicked, &cli.cmd) {
                    // test only: the thread itself dies, to prove the main loop restarts it
                    std::panic::resume_unwind(p);
                }
                #[cfg(not(feature = "test-hooks"))]
                drop(panicked);
                // a command is activity; the upkeep below is not (it runs every 10 s while the service is idle, and
                // counting it would keep the service up forever whenever its idle time is longer than that)
                activity.store(now_s(), Ordering::Relaxed);
            }
            Job::Upkeep(_slot) => {
                let r = catch_unwind(AssertUnwindSafe(|| {
                    if let Ok(st) = store.as_mut() {
                        if st.cleanup_pending().unwrap_or(false) {
                            let _ = st.finish_cleanup();
                        }
                        retention_if_due(st);
                    }
                }));
                if let Err(p) = r {
                    eprintln!("kalango-knowd: upkeep panicked: {}", panic_text(&*p));
                }
            }
        }
        changed.store(true, Ordering::SeqCst);
    }
    if let Ok(st) = store.as_mut() {
        let _ = st.finish_cleanup();
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "?".into())
}

type Writer = (std::sync::mpsc::Sender<Job>, std::thread::JoinHandle<()>);

fn start_writer(
    db: &Path,
    gate: &Arc<know_vault::sync::Gate>,
    activity: &Arc<AtomicI64>,
    changed: &Arc<AtomicBool>,
    runner: &background::Runner,
) -> Writer {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    let (db, gate, activity, changed, runner) = (
        db.to_owned(),
        gate.clone(),
        activity.clone(),
        changed.clone(),
        runner.clone(),
    );
    let h = std::thread::spawn(move || writer_thread(db, rx, gate, activity, changed, runner));
    (tx, h)
}

/// Whether an `accept` error is the end of the listening socket (anything else is a passing condition of the
/// machine: no descriptors left, a connection that gave up, a signal).
fn accept_error_is_fatal(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EBADF | libc::EINVAL | libc::ENOTSOCK | libc::EFAULT | libc::EOPNOTSUPP)
    )
}

fn spawn_watchers(
    store: &Store,
    cfg: &Config,
    running: &mut HashMap<String, std::thread::JoinHandle<()>>,
    stop: &Arc<AtomicBool>,
    activity: &Arc<AtomicI64>,
    gate: &Arc<know_vault::sync::Gate>,
    runner: &background::Runner,
) {
    if !cfg.watch_vaults {
        return;
    }
    let Ok(vaults) = store.vaults() else { return };
    let instance = store.meta("instance_id").ok().flatten().unwrap_or_default();
    for v in vaults.into_iter().filter(|v| v.mode != "leitura") {
        if running.contains_key(&v.root) || instance.is_empty() {
            continue;
        }
        let (db, stop, activity, gate, runner) = (
            cfg.db.clone(),
            stop.clone(),
            activity.clone(),
            gate.clone(),
            runner.clone(),
        );
        let root = PathBuf::from(&v.root);
        let mode: &'static str = match v.mode.as_str() {
            "notas_da_pessoa" => "notas_da_pessoa",
            _ => "pasta_kalango",
        };
        let inst = instance.clone();
        let h = std::thread::spawn(move || {
            let opts = know_vault::import::ImportOptions {
                scope: know_core::Scope::Personal,
                mode,
                instance_id: inst.clone(),
            };
            let synced = |s: &background::Synced| {
                activity.store(now_s(), Ordering::Relaxed);
                eprintln!(
                    "kalango-knowd: {} synced ({} new, {} changed, {} removed)",
                    root.display(),
                    s.added,
                    s.changed,
                    s.removed
                );
            };
            // opened only when a sync runs in this thread (no process could start for it)
            let mut st: Option<Store> = None;
            let in_thread = |st: &mut Option<Store>| -> Result<background::Synced, String> {
                if st.is_none() {
                    *st = Some(Store::open(&db).map_err(|e| e.to_string())?);
                }
                let Some(st) = st.as_mut() else {
                    return Err(String::new());
                };
                let r =
                    know_vault::sync::sync(st, &root, &know_vault::ScanOptions::new(&inst), &opts)
                        .map_err(|e| e.to_string())?;
                Ok(background::Synced {
                    added: r.import.added,
                    changed: r.import.changed,
                    removed: r.import.removed,
                })
            };
            // a failed sync does not end the watching (the next change tries again: a job the system ended under
            // memory pressure, a file in the middle of being written), but WATCH_FAILURES in a row do: something
            // that stays broken must not start a job at every change
            let mut failures = 0;
            let r = know_vault::sync::watch_and_run(&root, &stop, &gate, |_| {
                // the vault's whole scan (every file read and hashed) in a process and a scope of their own, as the
                // other heavy work
                let done =
                    match background::run(&runner, background::Work::WatchedSync(root.clone())) {
                        Some(o) if o.ok => serde_json::from_str::<background::Synced>(&o.out)
                            .map_err(|e| e.to_string()),
                        Some(o) => Err(o.err),
                        None => in_thread(&mut st),
                    };
                match done {
                    Ok(s) => {
                        failures = 0;
                        synced(&s);
                        Ok(())
                    }
                    Err(e) => {
                        failures += 1;
                        eprintln!(
                            "kalango-knowd: {}",
                            trf(
                                "syncing {vault} failed: {error}",
                                &[("vault", root.display().to_string()), ("error", e)]
                            )
                        );
                        if failures < WATCH_FAILURES {
                            return Ok(());
                        }
                        Err(know_vault::sync::SyncError::Write(
                            know_vault::write::WriteError::Io(std::io::Error::other(trf(
                                "{n} syncs in a row failed",
                                &[("n", WATCH_FAILURES.to_string())],
                            ))),
                        ))
                    }
                }
            });
            if let Err(e) = r {
                eprintln!("kalango-knowd: watching {} stopped: {e}", root.display());
            }
        });
        running.insert(v.root, h);
    }
}

const RETENTION_EVERY_NS: i64 = 24 * 3600 * 1_000_000_000;

/// Failed syncs in a row that end a vault's watching (until the service starts again).
const WATCH_FAILURES: u32 = 3;

/// Retention once a day (at start and every 24 h while running), remembered in `meta`.
fn retention_if_due(store: &mut Store) {
    let now = know_core::time::now_ns();
    let last: i64 = store
        .meta("retention_last_ns")
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if now - last < RETENTION_EVERY_NS {
        return;
    }
    match store.apply_retention(now, know_store::retention::RetentionPolicy::default()) {
        Ok(r) => {
            let _ = store.tx(|tx| tx.set_meta("retention_last_ns", &now.to_string()));
            if r.expired_hypotheses + r.expired_evidence + r.context_log_deleted > 0 {
                eprintln!("kalango-knowd: retention {r:?}");
            }
        }
        Err(e) => eprintln!("kalango-knowd: retention failed: {e}"),
    }
}

/// How long a service started by the socket waits for the database lock.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The database lock, waiting up to `wait` for it.
fn lock_within(db: &Path, wait: Duration) -> Result<Option<lock::DbLock>, String> {
    let end = std::time::Instant::now() + wait;
    loop {
        match lock::try_lock(db).map_err(|e| e.to_string())? {
            Some(l) => return Ok(Some(l)),
            None if std::time::Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(100))
            }
            None => return Ok(None),
        }
    }
}

/// Runs the service until it has been idle for `cfg.idle`.
pub fn serve(cfg: Config) -> Result<(), String> {
    // before anything is opened: fd 3 may only be what the activator passed
    let activated = activated_listener();
    // started by the socket, the service waits a little for the lock: the job of a service that has just died holds it
    // until it ends too (background.rs), and a start that fails here leaves the connection that started it unanswered
    // (and enough failed starts in a row stop the socket unit); started by hand, it says so at once
    let wait = if activated.is_some() {
        LOCK_WAIT
    } else {
        Duration::ZERO
    };
    let db_lock = lock_within(&cfg.db, wait)?
        .ok_or("another process is using the database (kalango-mind or kalango-knowd)")?;
    // the heavy work in jobs of their own, each holding this same lock while it works (background.rs)
    let lock_copy = db_lock
        .share()
        .map_err(|e| {
            eprintln!(
                "kalango-knowd: {}",
                trf(
                    "the background work runs in the service: the database lock could not be shared ({error})",
                    &[("error", e.to_string())]
                )
            )
        })
        .ok();
    let runner = background::Runner::new(&cfg.db, lock_copy);
    let mut store = Store::open(&cfg.db).map_err(|e| e.to_string())?;
    let (listener, bound) = match activated {
        Some(l) => (l, false),
        None => (bind(&cfg.socket).map_err(|e| e.to_string())?, true),
    };
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    retention_if_due(&mut store);
    let stop = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(know_vault::sync::Gate::default());
    let activity = Arc::new(AtomicI64::new(now_s()));
    let (jobs_tx, jobs) = std::sync::mpsc::channel::<(Request, UnixStream, u32)>();
    let mut watchers = HashMap::new();
    spawn_watchers(
        &store,
        &cfg,
        &mut watchers,
        &stop,
        &activity,
        &gate,
        &runner,
    );
    let changed = Arc::new(AtomicBool::new(false));
    let (mut writer_tx, mut writer) = start_writer(&cfg.db, &gate, &activity, &changed, &runner);
    let mut last_upkeep = now_s();
    let mut last_accept_log = 0;
    let slots = Arc::new(Slots::with_queue(cfg.max_connections, cfg.write_queue));
    loop {
        let mut idle_tick = true;
        match listener.accept() {
            Ok((s, _)) => {
                idle_tick = false;
                activity.store(now_s(), Ordering::Relaxed);
                // bounded threads, per process too: silent clients cannot pile them up (see `Slots`)
                let pid = rustix::net::sockopt::socket_peercred(&s)
                    .map(|c| c.pid.as_raw_nonzero().get() as u32)
                    .unwrap_or(0);
                match slots.open.acquire(pid, Duration::ZERO) {
                    None => {
                        let mut s = s;
                        let _ = s.set_nonblocking(false);
                        busy(&mut s);
                    }
                    Some(open) => {
                        let (tx, slice, slots) =
                            (jobs_tx.clone(), cfg.agent_slice.clone(), slots.clone());
                        std::thread::spawn(move || {
                            let _open = open;
                            read_request(s, &slice, &tx, &slots, pid)
                        });
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if accept_error_is_fatal(&e) => return Err(e.to_string()),
            Err(e) => {
                // no descriptors left, a connection that gave up...: the service stays up and tries again soon
                if now_s() != last_accept_log {
                    last_accept_log = now_s();
                    eprintln!("kalango-knowd: accept failed ({e}); trying again");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        while let Ok((req, mut s, pid)) = jobs.try_recv() {
            idle_tick = false;
            match plan(req) {
                Plan::Now(o) => answer(&mut s, &o),
                Plan::Read(cli, ctx) => {
                    let o = commands::execute(&cli, &mut store, &ctx);
                    answer(&mut s, &o);
                    activity.store(now_s(), Ordering::Relaxed);
                }
                Plan::Write(cli, ctx, args) => match slots.write.acquire(pid, Duration::ZERO) {
                    // the queue (or this process's share of it) is full: told at once, nothing is held
                    None => busy(&mut s),
                    Some(slot) => {
                        if let Err(std::sync::mpsc::SendError(job)) =
                            writer_tx.send(Job::Cmd(Box::new(cli), ctx, args, s, slot))
                        {
                            // the writer thread is gone: a new one, and the job goes to it
                            eprintln!("kalango-knowd: the writer thread stopped; starting another");
                            (writer_tx, writer) =
                                start_writer(&cfg.db, &gate, &activity, &changed, &runner);
                            if let Err(std::sync::mpsc::SendError(Job::Cmd(_, _, _, mut s, _))) =
                                writer_tx.send(job)
                            {
                                refused(&mut s, know_core::i18n::tr("Internal error"));
                            }
                        }
                    }
                },
            }
        }
        if changed.swap(false, Ordering::SeqCst) {
            spawn_watchers(
                &store,
                &cfg,
                &mut watchers,
                &stop,
                &activity,
                &gate,
                &runner,
            );
        }
        if idle_tick {
            if writer.is_finished() {
                eprintln!("kalango-knowd: the writer thread stopped; starting another");
                (writer_tx, writer) = start_writer(&cfg.db, &gate, &activity, &changed, &runner);
            }
            let busy_writing = slots.write.in_use() > 0;
            if now_s() - last_upkeep >= 10 && !busy_writing {
                last_upkeep = now_s();
                if let Some(slot) = slots.write.acquire(0, Duration::ZERO) {
                    let _ = writer_tx.send(Job::Upkeep(slot));
                }
            }
            if !busy_writing
                && now_s() - activity.load(Ordering::Relaxed) >= cfg.idle.as_secs() as i64
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    drop(writer_tx);
    let _ = writer.join();
    stop.store(true, Ordering::Relaxed);
    for (_, h) in watchers {
        let _ = h.join();
    }
    if bound {
        let _ = std::fs::remove_file(&cfg.socket);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_agents_request_for_the_persons_commands_is_never_planned() {
        let req = |agent: Option<&str>, args: &[&str]| crate::Request {
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            agent: agent.map(str::to_owned),
        };
        for args in [
            &["confirmar", "rev-1", "--token", "x"][..],
            &["reject", "rev-1"],
            &["forget", "asr-1", "--yes"],
            &["reviews"],
            &["quarantine", "list"],
            &["remember", "x", "--about", "eu"],
            &["vault", "sync"],
            &["status"],
        ] {
            // refused here, before any command runs (whatever `run` would say)
            match super::plan(req(Some("a1"), args)) {
                super::Plan::Now(o) => assert!(
                    !o.ok
                        && o.err
                            == know_core::i18n::tr(
                                "Agents may only search, show, read the confirmed memory and propose; the rest is yours"
                            ),
                    "{args:?}: {}",
                    o.err
                ),
                _ => panic!("{args:?} was planned for an agent"),
            }
            // the person's own request is planned
            assert!(
                !matches!(super::plan(req(None, args)), super::Plan::Now(_)),
                "{args:?}"
            );
        }
        for args in [
            &["search", "x"][..],
            &["show", "asr-1"],
            &["central"],
            &["propose", "x"],
        ] {
            assert!(
                !matches!(super::plan(req(Some("a1"), args)), super::Plan::Now(_)),
                "{args:?}"
            );
        }
    }

    #[test]
    fn a_forget_is_refused_when_the_watchers_do_not_stop_in_time() {
        let gate = know_vault::sync::Gate::default();
        let stop = std::sync::atomic::AtomicBool::new(false);
        assert!(gate.enter(&stop), "a sync is running");
        let r = super::with_watchers_paused(&gate, std::time::Duration::from_millis(50), || 1);
        assert!(r.is_none(), "not run while a sync holds the database");
        gate.leave();
        assert_eq!(
            super::with_watchers_paused(&gate, std::time::Duration::from_millis(50), || 1),
            Some(1)
        );
    }

    #[test]
    fn one_process_cannot_take_every_slot_of_a_pool() {
        let slots = super::Slots::new(8);
        let w = std::time::Duration::from_millis(100);
        let mine: Vec<_> = (0..2)
            .map(|_| slots.reading.acquire(1, w).expect("own share"))
            .collect();
        let t = std::time::Instant::now();
        assert!(
            slots.reading.acquire(1, w).is_none(),
            "a third slot for the same pid is refused after the wait"
        );
        assert!(t.elapsed() >= w, "it waited for one first");
        assert!(
            slots.reading.acquire(2, w).is_some(),
            "another process still gets one"
        );
        drop(mine);
        assert!(
            slots.reading.acquire(1, w).is_some(),
            "slots come back when dropped"
        );
        // the first-byte pool is limited per process too (max = 8)
        let first: Vec<_> = (0..8).map(|_| slots.first.acquire(1, w).unwrap()).collect();
        assert!(slots.first.acquire(1, w).is_none());
        assert!(slots.first.acquire(2, w).is_some());
        drop(first);
    }

    #[test]
    fn the_environment_knobs_are_clamped_and_invalid_values_ignored() {
        use super::{parse_deadline_ms, parse_max_conn};
        use std::time::Duration;
        assert_eq!(parse_max_conn("4"), Some(4));
        assert_eq!(parse_max_conn(" 1024 "), Some(1024));
        for bad in ["0", "1025", "-1", "x", "", "99999999999999999999"] {
            assert_eq!(parse_max_conn(bad), None, "{bad:?}");
        }
        assert_eq!(parse_deadline_ms("50"), Some(Duration::from_millis(50)));
        assert_eq!(parse_deadline_ms("60000"), Some(Duration::from_secs(60)));
        for bad in ["49", "0", "60001", "-5", "1e3", "", "abc"] {
            assert_eq!(parse_deadline_ms(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_passed_deadline_gets_one_last_read_before_giving_up() {
        use super::give_up;
        use std::time::Duration;
        let mut expired = false;
        assert!(
            !give_up(Duration::from_millis(5), &mut expired),
            "time left"
        );
        assert!(!expired);
        assert!(
            !give_up(Duration::ZERO, &mut expired),
            "first time over: read once more"
        );
        assert!(expired);
        assert!(
            give_up(Duration::ZERO, &mut expired),
            "second time over: give up"
        );
    }

    #[test]
    fn the_write_queue_variable_is_validated_and_accept_errors_are_not_fatal() {
        use super::{accept_error_is_fatal, parse_write_queue};
        assert_eq!(parse_write_queue("8"), Some(8));
        for bad in ["0", "1025", "-1", "x", ""] {
            assert_eq!(parse_write_queue(bad), None, "{bad:?}");
        }
        for passing in [
            libc::EMFILE,
            libc::ENFILE,
            libc::ECONNABORTED,
            libc::EINTR,
            libc::ENOMEM,
        ] {
            let e = std::io::Error::from_raw_os_error(passing);
            assert!(!accept_error_is_fatal(&e), "{e}");
        }
        for fatal in [libc::EBADF, libc::EINVAL, libc::ENOTSOCK] {
            let e = std::io::Error::from_raw_os_error(fatal);
            assert!(accept_error_is_fatal(&e), "{e}");
        }
    }

    #[test]
    fn a_forget_pauses_the_vault_watchers_and_is_refused_while_a_sync_runs() {
        use clap::Parser;
        let dir = tempfile::tempdir().unwrap();
        let mut store = know_store::Store::open(&dir.path().join("m/mind.db")).unwrap();
        let gate = know_vault::sync::Gate::default();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let cli =
            crate::commands::Cli::try_parse_from(["kalango-mind", "forget", "nada.md", "--yes"])
                .unwrap();
        // a sync is running: the forget does not go ahead (it would run next to a writer that can bring it back)
        assert!(gate.enter(&stop));
        let o = super::run_cli_within(
            &cli,
            &crate::commands::Ctx::served_person(),
            &mut store,
            &gate,
            std::time::Duration::from_millis(50),
        );
        assert!(!o.ok);
        assert!(
            o.err.contains("vault sync is still running") || o.err.contains("sincroniza"),
            "{o:?}"
        );
        gate.leave();
        // no sync: it runs (here: nothing to forget), and the watchers are let go again afterwards
        let o = super::run_cli_within(
            &cli,
            &crate::commands::Ctx::served_person(),
            &mut store,
            &gate,
            std::time::Duration::from_millis(50),
        );
        assert!(
            !(o.err.contains("vault sync is still running") || o.err.contains("sincroniza")),
            "{o:?}"
        );
        assert!(gate.enter(&stop), "the watchers can sync again");
        gate.leave();
    }
}
