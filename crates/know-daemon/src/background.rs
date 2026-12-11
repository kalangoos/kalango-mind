//! The heavy work of the service (importing a vault, bringing the vaults up to date, importing the Memória, writing an
//! export, and the sync the vault watchers start when files change) in a process of its own, in a scope of its own
//! (docs/PLANO.md §15): `kalango-conhecimento-<pid>-<n>.scope`, in `app.slice`, with `MemoryHigh=512M`,
//! `MemoryMax=768M`, `CPUWeight=20`, `IOWeight=20` and `ManagedOOMMemoryPressure=kill`, the process itself at `nice` 10
//! and `oom_score_adj` 500. Under memory pressure the system ends the import, not the person's apps nor the service
//! that answers them.
//!
//! The service hands the job to `kalango-knowd --background-job` (the binary the service runs, through
//! `/proc/<pid>/exe`: an update that replaced the file on disk still runs the service's own code) and waits for its
//! answer. The job is in the [`JOB_VAR`] variable; its stdin is the service's open database lock, which the job checks
//! and keeps until it ends: one writer per database even when the service is gone before its job (a new service the
//! socket starts waits up to 5 s for the lock, server.rs), and no job without it (a process that runs `--background-job` by hand gets the lock only when no
//! service holds it, as `kalango-mind` working directly does, and is the person only outside the agents' slice).
//! One job runs at a time.
//!
//! With `KALANGO_KNOWD_SCOPE=1` (set by `kalango-knowd.service`) the job starts through `systemd-run --user --scope`;
//! without it, or when the scope cannot be made (no user manager), it runs as a plain child process inside the
//! service's own limits, and says so on stderr. `KALANGO_KNOWD_JOBS=0` keeps the work in the service, as it was before
//! jobs existed (to measure, or as a way out). The job writes [`STARTED`] first: a job that never started may be tried
//! again without the scope; a job that started and was ended (by the memory limit, by the oomd) is reported, never run
//! again.

use crate::commands::{self, Cmd, Ctx, MemoriaCmd, Output, VaultCmd};
use know_core::i18n::{tr, trf};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The argument that makes `kalango-knowd` run one job instead of serving.
pub const JOB_ARG: &str = "--background-job";
/// The variable that carries the job (a JSON [`Job`]).
pub const JOB_VAR: &str = "KALANGO_KNOWD_JOB";
/// The service's pid, for the job to end with it ([`job_main`]).
pub const PARENT_VAR: &str = "KALANGO_KNOWD_PARENT";
/// The first line a job writes: from here on it has started.
pub const STARTED: &str = "kalango-knowd: job started";
/// The exit code of a job that did not start (no job in its variable, no database lock, no service any more).
pub const NOT_STARTED: u8 = 3;
/// The scopes' names: `kalango-conhecimento-<service pid>-<n>.scope`, one per job (the scope of the job before may
/// not be gone yet, and a name in use would leave the job without its limits).
pub const SCOPE_PREFIX: &str = "kalango-conhecimento";
/// The slice the scope goes to (the person's apps, outside the agents' slice).
pub const SCOPE_SLICE: &str = "app.slice";
/// The scope's limits (docs/PLANO.md §15). The process lowers its own priority and raises its own OOM score too
/// ([`lower_own_priority`]): a scope has no exec settings of its own.
pub const SCOPE_PROPERTIES: [&str; 5] = [
    "MemoryHigh=512M",
    "MemoryMax=768M",
    "CPUWeight=20",
    "IOWeight=20",
    "ManagedOOMMemoryPressure=kill",
];
/// The job's `nice` and `oom_score_adj` (the same as the plan's `Nice=10` and `OOMScoreAdjust=500`).
pub const JOB_NICE: i32 = 10;
pub const JOB_OOM_SCORE_ADJ: i32 = 500;
/// The most a job's answer (one JSON line) may be.
const ANSWER_LIMIT: u64 = 64 << 20;

/// Whether `cmd` is heavy work, run by a job (everything else stays in the writer thread).
pub fn is_heavy(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Vault { cmd } => matches!(
            cmd,
            VaultCmd::Import { .. } | VaultCmd::Sync { .. } | VaultCmd::Export { .. }
        ),
        Cmd::Memoria {
            cmd: MemoriaCmd::Importar { .. },
        } => true,
        #[cfg(feature = "test-hooks")]
        Cmd::TestHeavy { .. } => true,
        _ => false,
    }
}

/// What a job does.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    /// A heavy command line, as the client sent it.
    Command(Vec<String>),
    /// The sync of a watched vault (its root as stored), after its files changed.
    WatchedSync(PathBuf),
}

/// A job: the database the service serves, and the work.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Job {
    pub db: PathBuf,
    pub work: Work,
}

/// How the jobs start.
#[derive(Clone, Debug)]
pub struct Runner {
    /// The service's own binary (`/proc/<pid>/exe`); `None` keeps the work in the service.
    pub exe: Option<PathBuf>,
    /// Through `systemd-run --user --scope` (`KALANGO_KNOWD_SCOPE=1`).
    pub scope: bool,
    /// The unit this service runs in (`kalango-knowd.service`), which the scope is bound to: stopping the service
    /// stops its job. `None` when the service is not a unit of its own (started by the app).
    pub bound_to: Option<String>,
    /// The database the service serves.
    pub db: PathBuf,
    /// The service's open database lock (a second descriptor of it): each job gets it as stdin. `None` keeps the
    /// work in the service.
    pub lock: Option<Arc<std::fs::File>>,
}

impl Runner {
    /// The service's runner: its database and its lock.
    pub fn new(db: &Path, lock: Option<std::fs::File>) -> Runner {
        let exe = PathBuf::from(format!("/proc/{}/exe", std::process::id()));
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let wanted = std::env::var("KALANGO_KNOWD_JOBS").as_deref() != Ok("0");
        if wanted && !exe.exists() {
            eprintln!(
                "kalango-knowd: {}",
                trf(
                    "the background work runs in the service: {path} is not there",
                    &[("path", exe.display().to_string())]
                )
            );
        }
        Runner {
            exe: (wanted && exe.exists()).then_some(exe),
            scope: std::env::var("KALANGO_KNOWD_SCOPE").as_deref() == Ok("1"),
            bound_to: own_service(&cgroup),
            db: db.to_owned(),
            lock: lock.map(Arc::new),
        }
    }
}

/// The `.service` unit a `/proc/self/cgroup` text places this process in (its last path component).
pub fn own_service(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let leaf = path.trim().rsplit('/').next()?;
    (leaf.ends_with(".service") && leaf.len() > ".service".len()).then(|| leaf.to_owned())
}

/// The next job's scope: `kalango-conhecimento-<service pid>-<n>.scope`.
fn next_scope() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!(
        "{SCOPE_PREFIX}-{}-{}.scope",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// The `systemd-run` arguments that put `exe --background-job` in the scope `unit`.
pub fn scope_command(exe: &Path, unit: &str, bound_to: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        &format!("--unit={unit}"),
        &format!("--slice={SCOPE_SLICE}"),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(format!(
        "--description={}",
        tr("Kalango Mind: background work")
    ));
    for p in SCOPE_PROPERTIES {
        a.push("--property".into());
        a.push(p.into());
    }
    if let Some(unit) = bound_to {
        a.push("--property".into());
        a.push(format!("BindsTo={unit}"));
        a.push("--property".into());
        a.push(format!("After={unit}"));
    }
    a.push("--".into());
    a.push(exe.to_string_lossy().into_owned());
    a.push(JOB_ARG.into());
    a
}

/// How one attempt went.
#[derive(Debug, PartialEq, Eq)]
enum Attempt {
    /// The job never started (the scope could not be made, the program could not run): nothing was done.
    NotStarted(String),
    /// The job started and ended: its answer, or what ended it.
    Done(Output),
}

/// Runs `work` in a job; `None` when no job could start at all (the caller then runs it in its own thread).
pub fn run(runner: &Runner, work: Work) -> Option<Output> {
    let exe = runner.exe.as_deref()?;
    let lock = runner.lock.as_deref()?;
    let job = match serde_json::to_string(&Job {
        db: runner.db.clone(),
        work,
    }) {
        Ok(j) => j,
        Err(e) => {
            eprintln!(
                "kalango-knowd: {}",
                trf(
                    "the background work could not start a process ({why}); it runs in the service",
                    &[("why", e.to_string())]
                )
            );
            return None;
        }
    };
    // one job at a time: two would write the same vault at once, and their memory limits would add up
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    if runner.scope {
        let mut c = Command::new("systemd-run");
        c.args(scope_command(
            exe,
            &next_scope(),
            runner.bound_to.as_deref(),
        ));
        match attempt(c, &job, lock) {
            Attempt::Done(o) => return Some(o),
            Attempt::NotStarted(why) => eprintln!(
                "kalango-knowd: {}",
                trf(
                    "no scope for the background work ({why}); it runs as a plain child process, inside the service's limits",
                    &[("why", why)]
                )
            ),
        }
    }
    let mut c = Command::new(exe);
    c.arg(JOB_ARG);
    match attempt(c, &job, lock) {
        Attempt::Done(o) => Some(o),
        Attempt::NotStarted(why) => {
            eprintln!(
                "kalango-knowd: {}",
                trf(
                    "the background work could not start a process ({why}); it runs in the service",
                    &[("why", why)]
                )
            );
            None
        }
    }
}

fn attempt(mut c: Command, job: &str, lock: &std::fs::File) -> Attempt {
    // stdin is the database lock (the same open file: the job holds it while it works); stderr stays the service's
    // (the journal, or the app's log file): the job's own lines go where the service's go
    let stdin = match lock.try_clone() {
        Ok(f) => f,
        Err(e) => return Attempt::NotStarted(e.to_string()),
    };
    let mut child = match c
        .env(JOB_VAR, job)
        .env(PARENT_VAR, std::process::id().to_string())
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(ch) => ch,
        Err(e) => return Attempt::NotStarted(e.to_string()),
    };
    let lines = child.stdout.take().map(answer_lines).unwrap_or_default();
    match child.wait() {
        Ok(status) => read_answer(&lines, status.code(), status.signal()),
        // (a job that said it started may have done part of the work: never "not started", which would run it again)
        Err(e) if lines.first().map(String::as_str) == Some(STARTED) => Attempt::Done(Output {
            ok: false,
            out: String::new(),
            err: trf(
                "The background work ended without an answer ({error}).",
                &[("error", e.to_string())],
            ),
        }),
        Err(e) => Attempt::NotStarted(e.to_string()),
    }
}

/// The job's [`STARTED`] line and its answer, and no more: reading stops there (a process the job left behind with
/// the pipe open cannot keep the service waiting), and at [`ANSWER_LIMIT`].
fn answer_lines(out: impl Read) -> Vec<String> {
    let mut r = BufReader::new(out.take(ANSWER_LIMIT));
    let mut lines = Vec::new();
    for _ in 0..2 {
        let mut l = String::new();
        match r.read_line(&mut l) {
            Ok(n) if n > 0 => lines.push(l.trim_end_matches('\n').to_owned()),
            _ => break,
        }
        if lines[0] != STARTED {
            break;
        }
    }
    lines
}

/// What a job's stdout lines and its end say.
fn read_answer(lines: &[String], code: Option<i32>, signal: Option<i32>) -> Attempt {
    if lines.first().map(String::as_str) != Some(STARTED) {
        return Attempt::NotStarted(match (code, signal) {
            (Some(c), _) => trf("exit code {code}", &[("code", c.to_string())]),
            (_, Some(s)) => trf("signal {signal}", &[("signal", s.to_string())]),
            _ => String::new(),
        });
    }
    if let Some(o) = lines
        .get(1)
        .and_then(|l| serde_json::from_str::<Output>(l).ok())
    {
        return Attempt::Done(o);
    }
    let err = match (signal, code) {
        // SIGKILL: what the memory limit and the oomd send
        (Some(9), _) => tr(
            "The background work was ended by the system before it finished (signal 9), probably because it reached its memory limit. What it had not saved yet is lost, and run again under the same limit it may stop at the same point.",
        )
        .to_owned(),
        (Some(s), _) => trf(
            "The background work was ended before it finished (signal {signal}). What it had not saved yet is lost; it can be run again.",
            &[("signal", s.to_string())],
        ),
        (_, c) => trf(
            "The background work ended without an answer (exit code {code}).",
            &[("code", c.map_or_else(|| "?".into(), |c| c.to_string()))],
        ),
    };
    Attempt::Done(Output {
        ok: false,
        out: String::new(),
        err,
    })
}

/// Lowers this process's CPU priority to [`JOB_NICE`] and raises its OOM score to [`JOB_OOM_SCORE_ADJ`] (never the
/// other way: a job started from a lower priority keeps it). The I/O class `idle` of the service's unit is inherited.
pub fn lower_own_priority() {
    if rustix::process::getpriority_process(None).is_ok_and(|n| n < JOB_NICE) {
        let _ = rustix::process::setpriority_process(None, JOB_NICE);
    }
    let now = std::fs::read_to_string("/proc/self/oom_score_adj")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok());
    if now.is_some_and(|n| n < JOB_OOM_SCORE_ADJ) {
        let _ = std::fs::write("/proc/self/oom_score_adj", JOB_OOM_SCORE_ADJ.to_string());
    }
}

/// Holds the database lock through stdin: stdin must be `<db>.lock` and its lock must be this open file's (the
/// service's, passed on) or free (then this process takes it, as `kalango-mind` working directly does).
fn hold_lock(db: &Path) -> Result<(), String> {
    let stdin = std::io::stdin();
    let fd = stdin.as_fd();
    let have = rustix::fs::fstat(fd).map_err(|e| e.to_string())?;
    let want = rustix::fs::stat(crate::lock::lock_path(db)).map_err(|e| e.to_string())?;
    if (have.st_dev, have.st_ino) != (want.st_dev, want.st_ino) {
        return Err(tr("its stdin is not the database lock").into());
    }
    match rustix::fs::flock(fd, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(()),
        Err(e) if e == rustix::io::Errno::WOULDBLOCK => Err(tr(
            "The database is in use by another process (kalango-knowd or kalango-mind)",
        )
        .into()),
        Err(e) => Err(e.to_string()),
    }
}

/// `kalango-knowd --background-job`: reads the [`Job`] from [`JOB_VAR`], holds the database lock (stdin), writes
/// [`STARTED`], does the work and writes its [`Output`] as one JSON line. Without a job or the lock it writes nothing
/// and exits with [`NOT_STARTED`].
pub fn job_main() -> std::process::ExitCode {
    let not_started = |why: String| {
        eprintln!(
            "kalango-knowd: {}",
            trf("the background work did not start: {why}", &[("why", why)])
        );
        std::process::ExitCode::from(NOT_STARTED)
    };
    // the service's end ends the job (a plain child process has no unit to bind it to), and a service already gone
    // means no job
    if let Some(parent) = std::env::var(PARENT_VAR)
        .ok()
        .and_then(|p| p.parse::<i32>().ok())
    {
        let _ =
            rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::TERM));
        if rustix::process::getppid().map(|p| p.as_raw_nonzero().get()) != Some(parent) {
            return not_started(tr("the service is gone").into());
        }
    }
    let Some(job) = std::env::var(JOB_VAR)
        .ok()
        .and_then(|j| serde_json::from_str::<Job>(&j).ok())
    else {
        return not_started(tr("no job").into());
    };
    if let Err(e) = hold_lock(&job.db) {
        return not_started(e);
    }
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{STARTED}");
    let _ = stdout.flush();
    lower_own_priority();
    let o = work(&job);
    let _ = writeln!(
        stdout,
        "{}",
        serde_json::to_string(&o).unwrap_or_else(|_| "{}".into())
    );
    let _ = stdout.flush();
    if o.ok {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

fn refused(e: String) -> Output {
    Output {
        ok: false,
        out: String::new(),
        err: e,
    }
}

/// Runs the job's work, saying on stderr when it started and how long it took.
fn work(job: &Job) -> Output {
    let (what, cli) = match &job.work {
        Work::Command(args) => {
            let cli = match <commands::Cli as clap::Parser>::try_parse_from(
                std::iter::once("kalango-mind".to_owned()).chain(args.iter().cloned()),
            ) {
                Ok(c) => c,
                Err(e) => return refused(e.to_string()),
            };
            if cli.db.is_some() || !is_heavy(&cli.cmd) {
                return refused(
                    tr("The background work runs only imports, syncs and exports").into(),
                );
            }
            let what: Vec<&str> = args
                .iter()
                .map(String::as_str)
                .filter(|a| !a.starts_with('-'))
                .take(2)
                .collect();
            (what.join(" "), Some(cli))
        }
        Work::WatchedSync(root) => (format!("vault sync {}", root.display()), None),
    };
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let place = cgroup
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .and_then(|p| p.trim().rsplit('/').next())
        .unwrap_or("?")
        .to_owned();
    eprintln!(
        "kalango-knowd: {}",
        trf(
            "background work {what} started (pid {pid}, in {place})",
            &[
                ("what", what.clone()),
                ("pid", std::process::id().to_string()),
                ("place", place),
            ]
        )
    );
    let started = std::time::Instant::now();
    let mut store = match know_store::Store::open(&job.db) {
        Ok(s) => s,
        Err(e) => return refused(e.to_string()),
    };
    // the person, unless this process is in the agents' slice: the same check as `kalango-mind` working directly (an
    // agent's request never comes here: the service lets agents only search, show, read the confirmed memory and
    // propose, none of them heavy)
    let ctx = Ctx {
        served: true,
        person: Ctx::direct().person,
        agent: None,
    };
    let o =
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match (&job.work, &cli) {
            (Work::WatchedSync(root), _) => watched_sync(&mut store, root),
            (_, Some(cli)) => commands::execute(cli, &mut store, &ctx),
            (_, None) => refused(tr("Internal error").into()),
        })) {
            Ok(o) => o,
            Err(_) => refused(tr("Internal error").into()),
        };
    eprintln!(
        "kalango-knowd: {}",
        trf(
            "background work {what} finished in {secs} s",
            &[
                ("what", what),
                ("secs", format!("{:.1}", started.elapsed().as_secs_f64())),
            ]
        )
    );
    o
}

/// What a watched vault's sync changed (the job's answer, in `out`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Synced {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

/// The watcher's sync of one vault (the vault as stored: a vault never imported, or read only, is not synced).
fn watched_sync(store: &mut know_store::Store, root: &Path) -> Output {
    let instance = store.meta("instance_id").ok().flatten().unwrap_or_default();
    let vault = match store.vault_by_root(&root.to_string_lossy()) {
        Ok(Some(v)) if v.mode != "leitura" && !instance.is_empty() => v,
        Ok(_) => return refused(tr("This folder is not a vault the service watches").into()),
        Err(e) => return refused(e.to_string()),
    };
    let opts = know_vault::import::ImportOptions {
        scope: know_core::Scope::Personal,
        mode: match vault.mode.as_str() {
            "notas_da_pessoa" => "notas_da_pessoa",
            _ => "pasta_kalango",
        },
        instance_id: instance.clone(),
    };
    match know_vault::sync::sync(store, root, &know_vault::ScanOptions::new(&instance), &opts) {
        Ok(r) => Output {
            ok: true,
            out: serde_json::to_string(&Synced {
                added: r.import.added,
                changed: r.import.changed,
                removed: r.import.removed,
            })
            .unwrap_or_default(),
            err: String::new(),
        },
        Err(e) => refused(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_heavy_commands_are_the_imports_the_syncs_and_the_exports() {
        let parse = |a: &[&str]| {
            <commands::Cli as clap::Parser>::try_parse_from(
                std::iter::once("kalango-mind").chain(a.iter().copied()),
            )
            .unwrap()
            .cmd
        };
        for heavy in [
            &["vault", "import", "/x"][..],
            &["vault", "sync"],
            &["vault", "export"],
            &["memoria", "importar"],
        ] {
            assert!(is_heavy(&parse(heavy)), "{heavy:?}");
        }
        for light in [&["status"][..], &["stats"], &["search", "x"], &["init"]] {
            assert!(!is_heavy(&parse(light)), "{light:?}");
        }
    }

    #[test]
    fn each_job_gets_a_scope_of_its_own_with_the_plans_limits_bound_to_the_service() {
        let (a, b) = (next_scope(), next_scope());
        assert_ne!(a, b);
        let pid = std::process::id();
        assert!(
            a.starts_with(&format!("kalango-conhecimento-{pid}-")) && a.ends_with(".scope"),
            "{a}"
        );
        let s =
            scope_command(Path::new("/proc/7/exe"), &a, Some("kalango-knowd.service")).join(" ");
        for want in [
            "--user --scope",
            &format!("--unit={a}"),
            "--slice=app.slice",
            "--property MemoryHigh=512M",
            "--property MemoryMax=768M",
            "--property CPUWeight=20",
            "--property IOWeight=20",
            "--property ManagedOOMMemoryPressure=kill",
            "--property BindsTo=kalango-knowd.service",
            "-- /proc/7/exe --background-job",
        ] {
            assert!(s.contains(want), "{want} missing in {s}");
        }
        assert!(!scope_command(Path::new("/k"), &b, None)
            .join(" ")
            .contains("BindsTo"));
    }

    #[test]
    fn the_own_unit_is_read_from_the_cgroup() {
        assert_eq!(
            own_service("0::/user.slice/user-1000.slice/user@1000.service/app.slice/kalango-knowd.service\n").as_deref(),
            Some("kalango-knowd.service")
        );
        assert_eq!(
            own_service("0::/user.slice/user-1000.slice/session-2.scope\n"),
            None
        );
        assert_eq!(own_service("0::/\n"), None);
        assert_eq!(own_service(""), None);
    }

    #[test]
    fn a_job_is_retried_only_when_it_never_started() {
        let line = |o: &Output| serde_json::to_string(o).unwrap();
        let ok = Output {
            ok: true,
            out: "feito".into(),
            err: String::new(),
        };
        // the scope could not be made: systemd-run printed its error and never ran the job
        assert!(matches!(
            read_answer(&[], Some(1), None),
            Attempt::NotStarted(_)
        ));
        // the job answered
        assert_eq!(
            read_answer(&[STARTED.into(), line(&ok)], Some(0), None),
            Attempt::Done(ok.clone())
        );
        // the job started and the system ended it: reported, never "not started"; the memory only for SIGKILL (the
        // messages in the test's own language, whatever it is)
        let memory = tr(
            "The background work was ended by the system before it finished (signal 9), probably because it reached its memory limit. What it had not saved yet is lost, and run again under the same limit it may stop at the same point.",
        );
        match read_answer(&[STARTED.into()], None, Some(9)) {
            Attempt::Done(o) => assert!(!o.ok && o.err == memory, "{o:?}"),
            other => panic!("{other:?}"),
        }
        match read_answer(&[STARTED.into()], None, Some(15)) {
            Attempt::Done(o) => assert!(!o.ok && o.err.contains("15") && o.err != memory, "{o:?}"),
            other => panic!("{other:?}"),
        }
        match read_answer(&[STARTED.into(), "lixo".into()], Some(3), None) {
            Attempt::Done(o) => assert!(!o.ok && o.err.contains('3'), "{o:?}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_the_started_line_and_the_answer_are_read() {
        let ok = serde_json::to_string(&Output {
            ok: true,
            out: String::new(),
            err: String::new(),
        })
        .unwrap();
        let text = format!("{STARTED}\n{ok}\nmore\nand more\n");
        assert_eq!(answer_lines(text.as_bytes()), vec![STARTED.to_owned(), ok]);
        // a job that never started: its one line, then nothing more is read
        assert_eq!(
            answer_lines(&b"Failed to start\nrest\n"[..]),
            vec!["Failed to start".to_owned()]
        );
        assert!(answer_lines(&b""[..]).is_empty());
    }

    #[test]
    fn a_job_refuses_light_commands_another_database_and_a_vault_it_does_not_watch() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("mind.db");
        for args in [
            &["status"][..],
            &["--db", "/x.db", "vault", "sync"],
            &["nada"],
        ] {
            let job = Job {
                db: db.clone(),
                work: Work::Command(args.iter().map(|s| s.to_string()).collect()),
            };
            let o = work(&job);
            assert!(!o.ok, "{args:?}: {o:?}");
        }
        // nothing was opened for a refused command
        assert!(!db.exists());
        let o = work(&Job {
            db: db.clone(),
            work: Work::WatchedSync(d.path().join("nao-e-cofre")),
        });
        assert!(!o.ok, "{o:?}");
    }

    #[test]
    fn the_job_travels_as_json() {
        let j = Job {
            db: "/d/mind.db".into(),
            work: Work::WatchedSync("/cofre".into()),
        };
        let back: Job = serde_json::from_str(&serde_json::to_string(&j).unwrap()).unwrap();
        assert_eq!((back.db, back.work), (j.db, j.work));
        let c: Job =
            serde_json::from_str(r#"{"db":"/d","work":{"command":["vault","sync"]}}"#).unwrap();
        assert_eq!(c.work, Work::Command(vec!["vault".into(), "sync".into()]));
    }
}
