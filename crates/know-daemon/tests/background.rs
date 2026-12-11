//! The heavy work in a job of its own (`background.rs`): a process apart from the service, through
//! `systemd-run --user --scope` with the plan's limits when the unit asks for it (`KALANGO_KNOWD_SCOPE=1`), a plain
//! child process when the scope cannot be made, and never run twice when the system ends it. `systemd-run` here is a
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
        let mut c = Command::new(env!("CARGO_BIN_EXE_kalango-knowd"));
        c.env_clear()
            .env("HOME", self.d.path().join("home"))
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("KALANGO_KNOWD_IDLE_SECS", "30")
            .env("KALANGO_KNOWD_WATCH", "0")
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
        let child = c.spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        while !self.sock().exists() {
            assert!(Instant::now() < end, "no socket");
            std::thread::sleep(Duration::from_millis(50));
        }
        child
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
        "--unit=kalango-conhecimento.scope",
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
    // the scope's memory limit, played by the test: the job is ended (SIGKILL) after it started
    e.systemd_run(
        "while [ \"$1\" != -- ]; do shift; done; shift\n(sleep 1; kill -9 $$) >/dev/null 2>&1 &\nexec \"$@\"",
    );
    let d = e.daemon(true);
    let t = Instant::now();
    let (o, pid) = e.heavy(8000);
    assert!(!o.ok && pid.is_none(), "{o:?}");
    assert!(o.err.contains('9'), "the signal is said: {o:?}");
    assert!(
        t.elapsed() < Duration::from_secs(7),
        "not run again: {:?}",
        t.elapsed()
    );
    assert_eq!(e.calls().len(), 1, "{:?}", e.calls());
    let log = e.stderr();
    assert!(
        !log.contains("plain child process") && !log.contains("processo filho comum"),
        "no second try: {log}"
    );
    // the service goes on
    let (o, _) = e.heavy(10);
    assert!(o.ok, "{o:?}");
    stop(d);
}

#[test]
fn the_job_mode_runs_only_heavy_commands() {
    let d = tempfile::tempdir().unwrap();
    for input in [
        r#"["status"]"#,
        r#"["--db","/nao/existe.db","vault","sync"]"#,
        "[]",
    ] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kalango-knowd"))
            .arg("--background-job")
            .env_clear()
            .env("HOME", d.path())
            .env("XDG_DATA_HOME", d.path().join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        use std::io::Write;
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = c.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        assert_eq!(
            lines.next(),
            Some(know_daemon::background::STARTED),
            "{input}"
        );
        let o: know_daemon::commands::Output = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert!(!o.ok && !out.status.success(), "{input}: {o:?}");
    }
    // nothing was opened or created for a refused command
    assert!(!d.path().join("data").exists());
}
