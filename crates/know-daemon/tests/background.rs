//! The heavy work in a job of its own (`background.rs`): a process apart from the service, through
//! `systemd-run --user --scope` with the plan's limits when the unit asks for it (`KALANGO_KNOWD_SCOPE=1`), a plain
//! child process when the scope cannot be made, never run twice when the system ends it, holding the service's
//! database lock and ending with the service. The vault watchers' syncs go the same way. `systemd-run` here is a
//! script of the test (first in `PATH`): the tests never reach the person's systemd. Every folder is temporary.

use know_daemon::client;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Env {
    d: tempfile::TempDir,
    data: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl Env {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let (data, run, bin) = (
            d.path().join("data"),
            d.path().join("run"),
            d.path().join("bin"),
        );
        for p in [&data, &run, &bin, &d.path().join("home")] {
            std::fs::create_dir_all(p).unwrap();
        }
        Env { d, data, run, bin }
    }
    fn sock(&self) -> PathBuf {
        self.run.join("kalango/know.sock")
    }
    /// A `systemd-run` of the test: `body` runs with the arguments in `$@` (and the call is appended to `calls`).
    fn systemd_run(&self, body: &str) {
        let p = self.bin.join("systemd-run");
        let calls = self.d.path().join("calls");
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{body}\n",
                calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.d.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
    fn stderr(&self) -> String {
        std::fs::read_to_string(self.d.path().join("knowd.log")).unwrap_or_default()
    }
    fn daemon(&self, scope: bool) -> Child {
        self.daemon_watching(scope, false)
    }
    fn daemon_watching(&self, scope: bool, watch: bool) -> Child {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kalango-knowd"));
        self.service_env(&mut c, scope, watch);
        let child = c.spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        while !self.sock().exists() {
            assert!(Instant::now() < end, "no socket");
            std::thread::sleep(Duration::from_millis(50));
        }
        child
    }
    /// The service as systemd starts it in the image, by its socket: the listening socket, bound here, handed over as
    /// fd 3 with `LISTEN_PID` and `LISTEN_FDS` (what systemd does; no systemd tool needed). The listener stays the
    /// test's, as the socket stays systemd's.
    #[allow(unsafe_code)]
    fn activated(&self, scope: bool) -> (Child, std::os::unix::net::UnixListener) {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let dir = self.run.join("kalango");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(self.sock()).unwrap();
        let fd = listener.as_raw_fd();
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg("LISTEN_PID=$$ LISTEN_FDS=1 exec \"$0\"")
            .arg(env!("CARGO_BIN_EXE_kalango-knowd"));
        self.service_env(&mut c, scope, false);
        // SAFETY: between fork and exec only dup2 and fcntl, both async-signal-safe, on descriptors of the child; the
        // copy at fd 3 is inheritable (dup2 clears close-on-exec, and fcntl does when the listener was fd 3 already)
        unsafe {
            c.pre_exec(move || {
                if libc::dup2(fd, 3) != 3 || libc::fcntl(3, libc::F_SETFD, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        (c.spawn().unwrap(), listener)
    }
    fn service_env(&self, c: &mut Command, scope: bool, watch: bool) {
        c.env_clear()
            .env("HOME", self.d.path().join("home"))
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("KALANGO_KNOWD_IDLE_SECS", "30")
            .env("KALANGO_KNOWD_WATCH", if watch { "1" } else { "0" })
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .stdin(Stdio::null())
            .stderr(std::fs::File::create(self.d.path().join("knowd.log")).unwrap());
        if scope {
            c.env("KALANGO_KNOWD_SCOPE", "1");
        }
    }
    fn run(&self, args: &[&str]) -> know_daemon::commands::Output {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        client::run(&a, false, Some(&self.sock()), |_| true)
    }
    /// The pid of the process that ran a `test-heavy` job.
    fn heavy(&self, ms: u64) -> (know_daemon::commands::Output, Option<u32>) {
        let o = self.run(&["--json", "test-heavy", "--ms", &ms.to_string()]);
        let pid = serde_json::from_str::<serde_json::Value>(&o.out)
            .ok()
            .and_then(|v| v["pid"].as_u64())
            .map(|p| p as u32);
        (o, pid)
    }
}

fn stop(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}

/// A note vault of a few notes, to import for real.
fn vault(dir: &Path) {
    std::fs::create_dir_all(dir.join("Notas")).unwrap();
    for i in 0..30 {
        std::fs::write(
            dir.join(format!("Notas/nota-{i}.md")),
            format!("# Nota {i}\n\nO farol da ilha inventada {i} acende às 18h.\n"),
        )
        .unwrap();
    }
}

#[test]
fn heavy_work_runs_in_a_process_of_its_own_and_answers_as_before() {
    let e = Env::new();
    let d = e.daemon(false);
    let (o, pid) = e.heavy(10);
    assert!(o.ok, "{o:?}");
    let pid = pid.expect("the job says its pid");
    assert_ne!(pid, d.id(), "the job is not the service");
    // a real import goes through a job too, and what it wrote is what the service then reads
    let v = e.d.path().join("cofre");
    vault(&v);
    assert!(e.run(&["init", "--vault", v.to_str().unwrap()]).ok);
    let o = e.run(&["vault", "import", v.to_str().unwrap()]);
    assert!(o.ok, "{o:?}");
    let found = e.run(&["--json", "search", "farol"]);
    assert!(found.ok && found.out.contains("farol"), "{found:?}");
    let log = e.stderr();
    assert!(
        log.contains("vault import") && (log.contains("started") || log.contains("começou")),
        "the job says what it runs: {log}"
    );
    // without the unit's variable, systemd is never asked
    assert!(e.calls().is_empty(), "{:?}", e.calls());
    stop(d);
}

#[test]
fn with_the_scope_asked_for_the_job_starts_through_systemd_run_with_the_plans_limits() {
    let e = Env::new();
    // a systemd-run that makes no scope: it runs what comes after "--"
    e.systemd_run("while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"");
    let d = e.daemon(true);
    let (o, pid) = e.heavy(10);
    assert!(o.ok, "{o:?}");
    assert_ne!(pid, Some(d.id()));
    let calls = e.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    for want in [
        "--user --scope",
        "--unit=kalango-conhecimento-",
        "--slice=app.slice",
        "--property MemoryHigh=512M",
        "--property MemoryMax=768M",
        "--property CPUWeight=20",
        "--property IOWeight=20",
        "--property ManagedOOMMemoryPressure=kill",
        "--background-job",
    ] {
        assert!(calls[0].contains(want), "{want} missing: {}", calls[0]);
    }
    // light commands never start a job
    assert!(e.run(&["status"]).ok && e.run(&["stats"]).ok);
    assert_eq!(e.calls().len(), 1);
    // each job its own scope (the one before may not be gone yet)
    assert!(e.heavy(10).0.ok);
    let units: Vec<String> = e
        .calls()
        .iter()
        .filter_map(|c| {
            c.split(' ')
                .find(|a| a.starts_with("--unit="))
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(units.len(), 2, "{units:?}");
    assert_ne!(units[0], units[1]);
    // the job runs the service's own binary, by its pid (an update on disk does not change the code that runs)
    assert!(
        calls[0].contains(&format!("-- /proc/{}/exe --background-job", d.id())),
        "{}",
        calls[0]
    );
    stop(d);
}

#[test]
fn a_scope_that_cannot_be_made_falls_back_to_a_plain_child_process() {
    let e = Env::new();
    e.systemd_run("echo 'Failed to connect to user scope bus via local transport' >&2; exit 1");
    let d = e.daemon(true);
    let (o, pid) = e.heavy(10);
    assert!(o.ok, "{o:?}");
    assert!(
        pid.is_some_and(|p| p != d.id()),
        "a child process ran it: {o:?}"
    );
    assert_eq!(e.calls().len(), 1);
    let log = e.stderr();
    assert!(
        log.contains("plain child process") || log.contains("processo filho comum"),
        "the fallback is said: {log}"
    );
    stop(d);
}

#[test]
fn a_job_the_system_ends_is_reported_and_never_run_again() {
    let e = Env::new();
    // the scope's memory limit, played by the test: the job is ended (SIGKILL) once it said it started (its line in
    // the service's log, with its pid: the job is this script's process), never before, however slow the machine
    let log = e.d.path().join("knowd.log");
    e.systemd_run(&format!(
        "while [ \"$1\" != -- ]; do shift; done; shift\n\
         (i=0; while ! grep -q \"(pid $$,\" '{}' && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done; kill -9 $$) \
         >/dev/null 2>&1 &\nexec \"$@\"",
        log.display()
    ));
    let d = e.daemon(true);
    let t = Instant::now();
    let (o, pid) = e.heavy(60_000);
    assert!(!o.ok && pid.is_none(), "{o:?}");
    assert!(o.err.contains('9'), "the signal is said: {o:?}");
    // (run again, the job would take its 60 s)
    assert!(
        t.elapsed() < Duration::from_secs(45),
        "not run again: {:?}",
        t.elapsed()
    );
    assert_eq!(e.calls().len(), 1, "{:?}", e.calls());
    let log = e.stderr();
    assert!(
        !log.contains("plain child process") && !log.contains("processo filho comum"),
        "no second try: {log}"
    );
    // the service goes on (with a scope that no longer ends its jobs)
    e.systemd_run("while [ \"$1\" != -- ]; do shift; done; shift\nexec \"$@\"");
    let (o, _) = e.heavy(10);
    assert!(o.ok, "{o:?}");
    stop(d);
}

/// Runs `kalango-knowd --background-job` by hand: the job in its variable, `stdin` as given.
fn job_by_hand(d: &Path, job: Option<&str>, stdin: Stdio) -> (Option<i32>, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kalango-knowd"));
    c.arg("--background-job")
        .env_clear()
        .env("HOME", d)
        .env("XDG_DATA_HOME", d.join("data"))
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(j) = job {
        c.env(know_daemon::background::JOB_VAR, j);
    }
    let out = c.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_job_mode_needs_the_database_lock_and_runs_only_heavy_commands() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("data/kalango/mind/mind.db");
    let job = |args: &[&str]| serde_json::json!({"db": db, "work": {"command": args}}).to_string();
    let not_started = Some(i32::from(know_daemon::background::NOT_STARTED));
    // no job, or a stdin that is not the lock: nothing starts, nothing is opened
    let (code, out, _) = job_by_hand(d.path(), None, Stdio::null());
    assert_eq!((code, out.as_str()), (not_started, ""));
    let (code, out, err) = job_by_hand(d.path(), Some(&job(&["vault", "sync"])), Stdio::null());
    assert_eq!((code, out.as_str()), (not_started, ""), "{err}");
    assert!(
        !db.exists() && !db.parent().unwrap().exists(),
        "nothing created"
    );
    // the lock held by another process (a service): refused, even with the lock file itself as stdin
    let held = know_daemon::lock::try_lock(&db).unwrap().unwrap();
    let file = std::fs::File::open(know_daemon::lock::lock_path(&db)).unwrap();
    let (code, out, err) = job_by_hand(d.path(), Some(&job(&["vault", "sync"])), Stdio::from(file));
    assert_eq!((code, out.as_str()), (not_started, ""), "{err}");
    assert!(err.contains("in use") || err.contains("em uso"), "{err}");
    // the service's own lock, passed on: the job starts (and refuses what is not heavy work)
    let (code, out, err) = job_by_hand(
        d.path(),
        Some(&job(&["status"])),
        Stdio::from(held.share().unwrap()),
    );
    let mut lines = out.lines();
    assert_eq!(
        lines.next(),
        Some(know_daemon::background::STARTED),
        "{err}"
    );
    let o: know_daemon::commands::Output = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert!(!o.ok && code == Some(1), "{o:?}");
    let (_, out, _) = job_by_hand(
        d.path(),
        Some(&job(&["--db", "/nao/existe.db", "vault", "sync"])),
        Stdio::from(held.share().unwrap()),
    );
    assert!(out.contains("\"ok\":false"), "{out}");
    assert!(!db.exists(), "nothing opened for a refused command");
    drop(held);
    // a free lock: taken by the job, as kalango-mind working directly takes it
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(know_daemon::lock::lock_path(&db))
        .unwrap();
    let (_, out, err) = job_by_hand(d.path(), Some(&job(&["vault", "sync"])), Stdio::from(file));
    assert!(
        out.starts_with(know_daemon::background::STARTED),
        "{out} {err}"
    );
}

#[test]
fn a_job_holds_the_database_lock_and_ends_with_the_service() {
    let e = Env::new();
    let d = e.daemon(false);
    let db = e.data.join("kalango/mind/mind.db");
    let sock = e.sock();
    let t = std::thread::spawn(move || {
        let a: Vec<String> = ["test-heavy", "--ms", "20000"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        client::run(&a, false, Some(&sock), |_| true)
    });
    // the job's own line says its pid
    let end = Instant::now() + Duration::from_secs(15);
    let job_pid = loop {
        let log = e.stderr();
        if let Some(p) = log
            .lines()
            .find(|l| l.contains("test-heavy") && l.contains("pid "))
            .and_then(|l| l.split("pid ").nth(1))
            .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|p| p.parse::<i32>().ok())
        {
            break p;
        }
        assert!(Instant::now() < end, "no job line: {log}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_ne!(job_pid as u32, d.id());
    // the service ends without a word (SIGKILL): its job ends with it, and only then is the lock free
    let (mut d, alive) = (d, |p: i32| Path::new(&format!("/proc/{p}")).exists());
    d.kill().unwrap();
    d.wait().unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while alive(job_pid)
        && !std::fs::read_to_string(format!("/proc/{job_pid}/stat"))
            .unwrap_or_default()
            .contains(") Z")
    {
        assert!(Instant::now() < end, "the job outlived the service");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = t.join();
    let end = Instant::now() + Duration::from_secs(5);
    while know_daemon::lock::try_lock(&db).unwrap().is_none() {
        assert!(Instant::now() < end, "the lock stayed held");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_watched_vaults_sync_runs_in_a_job_too() {
    let e = Env::new();
    let d = e.daemon_watching(false, true);
    let v = e.d.path().join("cofre");
    vault(&v);
    assert!(e.run(&["init", "--vault", v.to_str().unwrap()]).ok);
    assert!(e.run(&["vault", "import", v.to_str().unwrap()]).ok);
    // the watcher starts after the import, at a moment the log does not say: what it does from here on is read from
    // this point of the log, and the new note is written again every 2 s until a sync sees it (a write before the
    // watcher is armed is never seen; the note stays new to the database until one is)
    let from = e.stderr().len();
    let write = || {
        std::fs::write(
            v.join("Notas/nova.md"),
            "# Nova\n\nO farol novo acende às 19h.\n",
        )
        .unwrap()
    };
    write();
    let mut written = Instant::now();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if written.elapsed() > Duration::from_secs(2) {
            write();
            written = Instant::now();
        }
        let log = e.stderr()[from..].to_owned();
        if log.contains("synced (1 new") {
            let job = log.lines().find(|l| {
                l.contains("vault sync") && (l.contains("started") || l.contains("começou"))
            });
            assert!(
                job.is_some_and(|l| !l.contains(&format!("pid {},", d.id()))),
                "the sync ran in a job: {log}"
            );
            break;
        }
        assert!(Instant::now() < end, "no sync: {log}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let found = e.run(&["--json", "search", "farol novo"]);
    assert!(
        found.ok && found.out.to_lowercase().contains("nova"),
        "{found:?}"
    );
    stop(d);
}

/// The service as systemd starts it in the image (socket activation, [`Env::activated`]): a job, and what starts it
/// (`systemd-run`, here the test's, which runs the job in its own place), never get the listening socket.
#[test]
fn a_job_never_gets_the_services_listening_socket() {
    for scope in [false, true] {
        let e = Env::new();
        // a systemd-run that makes no scope: it becomes the job (what comes after "--")
        e.systemd_run("while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"");
        let (d, _listener) = e.activated(scope);
        // a job that lasts long enough to look at
        let sock = e.sock();
        let heavy = std::thread::spawn(move || {
            client::run(
                &[
                    "--json".into(),
                    "test-heavy".into(),
                    "--ms".into(),
                    "2500".into(),
                ],
                false,
                Some(&sock),
                |_| true,
            )
        });
        let children = |pid: u32| -> Vec<u32> {
            std::fs::read_dir(format!("/proc/{pid}/task"))
                .map(|tasks| {
                    tasks
                        .flatten()
                        .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
                        .flat_map(|s| {
                            s.split_whitespace()
                                .filter_map(|p| p.parse().ok())
                                .collect::<Vec<u32>>()
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        // the job itself (with the scope, `systemd-run` first: it becomes the job)
        let is_job = |pid: &u32| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|c| String::from_utf8_lossy(&c).contains("--background-job"))
        };
        let end = Instant::now() + Duration::from_secs(15);
        let job = loop {
            if let Some(j) = children(d.id()).into_iter().find(is_job) {
                break j;
            }
            assert!(Instant::now() < end, "no job started: {}", e.stderr());
            std::thread::sleep(Duration::from_millis(20));
        };
        let fds = |pid: u32| -> Vec<String> {
            std::fs::read_dir(format!("/proc/{pid}/fd"))
                .map(|fds| {
                    fds.flatten()
                        .filter_map(|f| std::fs::read_link(f.path()).ok())
                        .map(|l| l.display().to_string())
                        .collect()
                })
                .unwrap_or_default()
        };
        let listening = std::fs::read_link(format!("/proc/{}/fd/3", d.id()))
            .expect("the service's fd 3")
            .display()
            .to_string();
        assert!(listening.starts_with("socket:"), "{listening}");
        let of_job = fds(job);
        assert!(!of_job.is_empty(), "the job's descriptors were not read");
        assert!(
            !of_job.contains(&listening),
            "scope {scope}: the job got the listening socket {listening}: {of_job:?}"
        );
        let o = heavy.join().unwrap();
        assert!(o.ok, "{o:?}");
        assert_eq!(e.calls().len(), usize::from(scope), "{:?}", e.calls());
        stop(d);
    }
}

/// A service the socket starts while the database lock is still held (the job of a service that has just died ends
/// a moment later, and lets it go only then) waits for the lock and answers, instead of failing the start.
#[test]
fn a_service_started_by_the_socket_waits_for_a_lock_that_is_about_to_be_free() {
    let e = Env::new();
    let held = know_daemon::lock::try_lock(&e.data.join("kalango/mind/mind.db"))
        .unwrap()
        .expect("the lock, for the test");
    let (mut d, _listener) = e.activated(false);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        d.try_wait().unwrap().is_none(),
        "the service gave up on the lock at once: {}",
        e.stderr()
    );
    drop(held);
    let st = e.run(&["--json", "status"]);
    assert!(st.ok, "{st:?}: {}", e.stderr());
    assert!(st.out.contains("kalango-knowd"), "{st:?}");
    stop(d);
}
