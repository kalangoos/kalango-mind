//! The heavy work of the service (importing a vault, bringing the vaults up to date, importing the Memória, writing an
//! export) in a process of its own, in a scope of its own (docs/PLANO.md §15): `kalango-conhecimento.scope`, in
//! `app.slice`, with `MemoryHigh=512M`, `MemoryMax=768M`, `CPUWeight=20`, `IOWeight=20` and
//! `ManagedOOMMemoryPressure=kill`, the process itself at `nice` 10 and `oom_score_adj` 500. Under memory pressure the
//! system ends the import, not the person's apps nor the service that answers them.
//!
//! The writer thread hands the command to `kalango-knowd --background-job` (the same binary, the same code as
//! before: [`commands::execute`] on its own connection to the database) and waits for its answer. With
//! `KALANGO_KNOWD_SCOPE=1` (set by `kalango-knowd.service`) the job starts through `systemd-run --user --scope`;
//! without it, or when the scope cannot be made (no user manager), it runs as a plain child process with the
//! service's own limits, and says so on stderr. The job writes [`STARTED`] first: a job that never started may be
//! tried again without the scope; a job that started and was ended (by the memory limit, by the oomd) is reported,
//! never run again.

use crate::commands::{self, Cmd, Ctx, MemoriaCmd, Output, VaultCmd};
use know_core::i18n::{tr, trf};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The argument that makes `kalango-knowd` run one job read from stdin instead of serving.
pub const JOB_ARG: &str = "--background-job";
/// The first line a job writes: from here on it has started.
pub const STARTED: &str = "kalango-knowd: job started";
/// The transient scope of the heavy work.
pub const SCOPE_UNIT: &str = "kalango-conhecimento.scope";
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

/// How the jobs start.
#[derive(Clone, Debug)]
pub struct Runner {
    /// This program (`/proc/self/exe`); `None` when it cannot be found (it was replaced on disk): the work then runs
    /// in the writer thread, as it did before jobs existed.
    pub exe: Option<PathBuf>,
    /// Through `systemd-run --user --scope` (`KALANGO_KNOWD_SCOPE=1`).
    pub scope: bool,
    /// The unit this service runs in (`kalango-knowd.service`), which the scope is bound to: stopping the service
    /// stops its job. `None` when the service is not a unit of its own (started by the app).
    pub bound_to: Option<String>,
}

impl Runner {
    pub fn from_env() -> Runner {
        let exe = std::env::current_exe()
            .ok()
            .filter(|p| !p.to_string_lossy().ends_with(" (deleted)"));
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        Runner {
            exe,
            scope: std::env::var("KALANGO_KNOWD_SCOPE").as_deref() == Ok("1"),
            bound_to: own_service(&cgroup),
        }
    }
}

/// The `.service` unit a `/proc/self/cgroup` text places this process in (its last path component).
pub fn own_service(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let leaf = path.trim().rsplit('/').next()?;
    (leaf.ends_with(".service") && leaf.len() > ".service".len()).then(|| leaf.to_owned())
}

/// The `systemd-run` arguments that put `exe --background-job` in the scope.
pub fn scope_command(exe: &std::path::Path, bound_to: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        &format!("--unit={SCOPE_UNIT}"),
        &format!("--slice={SCOPE_SLICE}"),
        "--description=Kalango Mind: background work",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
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

/// Runs the heavy command `args` (as the client sent them) in a job; `None` when no job could start at all (the
/// caller then runs it in its own thread).
pub fn run(runner: &Runner, args: &[String]) -> Option<Output> {
    let exe = runner.exe.as_deref()?;
    if runner.scope {
        let mut c = Command::new("systemd-run");
        c.args(scope_command(exe, runner.bound_to.as_deref()));
        match attempt(c, args) {
            Attempt::Done(o) => return Some(o),
            Attempt::NotStarted(why) => eprintln!(
                "kalango-knowd: {}",
                trf(
                    "no scope for the background work ({why}); it runs as a plain child process",
                    &[("why", why)]
                )
            ),
        }
    }
    let mut c = Command::new(exe);
    c.arg(JOB_ARG);
    match attempt(c, args) {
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

fn attempt(mut c: Command, args: &[String]) -> Attempt {
    // stderr stays the service's (the journal, or the app's log file): the job's own lines go where the service's go
    let mut child = match c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(ch) => ch,
        Err(e) => return Attempt::NotStarted(e.to_string()),
    };
    let input = serde_json::to_vec(args).unwrap_or_default();
    if let Some(mut stdin) = child.stdin.take() {
        // (a job that died before reading its input is told apart below: it never wrote STARTED)
        let _ = stdin.write_all(&input);
    }
    let mut lines = Vec::new();
    if let Some(out) = child.stdout.take() {
        for l in BufReader::new(out).lines() {
            match l {
                Ok(l) => lines.push(l),
                Err(_) => break,
            }
        }
    }
    let status = match child.wait() {
        Ok(s) => s,
        Err(e) => return Attempt::NotStarted(e.to_string()),
    };
    read_answer(&lines, status.code(), status.signal())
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
        .iter()
        .skip(1)
        .rev()
        .find_map(|l| serde_json::from_str::<Output>(l).ok())
    {
        return Attempt::Done(o);
    }
    let err = match (signal, code) {
        (Some(s), _) => trf(
            "The background work was ended by the system before it finished (signal {signal}), probably for lack of memory. Run it again: what was already done stays.",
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

/// `kalango-knowd --background-job`: reads the command's arguments (a JSON list) from stdin, writes [`STARTED`],
/// runs the command against the person's database and writes its [`Output`] as one JSON line. Only heavy commands
/// run here; the service already checked the caller (this process opens the same database any program of the person
/// could open: the folder's protection, not this binary, keeps it from the agents).
pub fn job_main() -> std::process::ExitCode {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{STARTED}");
    let _ = stdout.flush();
    lower_own_priority();
    let o = job(&input);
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

fn job(input: &str) -> Output {
    let refused = |e: String| Output {
        ok: false,
        out: String::new(),
        err: e,
    };
    let Ok(args) = serde_json::from_str::<Vec<String>>(input) else {
        return refused(tr("The background work got no command").into());
    };
    let cli = match <commands::Cli as clap::Parser>::try_parse_from(
        std::iter::once("kalango-mind".to_owned()).chain(args.iter().cloned()),
    ) {
        Ok(c) => c,
        Err(e) => return refused(e.to_string()),
    };
    if cli.db.is_some() || !is_heavy(&cli.cmd) {
        return refused(tr("The background work runs only imports, syncs and exports").into());
    }
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let place = cgroup
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .and_then(|p| p.trim().rsplit('/').next())
        .unwrap_or("?")
        .to_owned();
    let what: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with('-'))
        .take(2)
        .collect();
    eprintln!(
        "kalango-knowd: {}",
        trf(
            "background work {what} started (pid {pid}, in {place})",
            &[
                ("what", what.join(" ")),
                ("pid", std::process::id().to_string()),
                ("place", place),
            ]
        )
    );
    let started = std::time::Instant::now();
    let mut store = match know_store::Store::open(&know_store::default_db_path()) {
        Ok(s) => s,
        Err(e) => return refused(e.to_string()),
    };
    let o = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        commands::execute(&cli, &mut store, &Ctx::served_person())
    })) {
        Ok(o) => o,
        Err(_) => refused(tr("Internal error").into()),
    };
    eprintln!(
        "kalango-knowd: {}",
        trf(
            "background work {what} finished in {secs} s",
            &[
                ("what", what.join(" ")),
                ("secs", format!("{:.1}", started.elapsed().as_secs_f64())),
            ]
        )
    );
    o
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
    fn the_scope_has_the_plans_limits_and_is_bound_to_the_service() {
        let a = scope_command(
            std::path::Path::new("/usr/bin/kalango-knowd"),
            Some("kalango-knowd.service"),
        );
        let s = a.join(" ");
        for want in [
            "--user --scope",
            "--unit=kalango-conhecimento.scope",
            "--slice=app.slice",
            "--property MemoryHigh=512M",
            "--property MemoryMax=768M",
            "--property CPUWeight=20",
            "--property IOWeight=20",
            "--property ManagedOOMMemoryPressure=kill",
            "--property BindsTo=kalango-knowd.service",
            "-- /usr/bin/kalango-knowd --background-job",
        ] {
            assert!(s.contains(want), "{want} missing in {s}");
        }
        assert!(!scope_command(std::path::Path::new("/k"), None)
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
        // the job started and the system ended it: reported, never "not started"
        match read_answer(&[STARTED.into()], None, Some(9)) {
            Attempt::Done(o) => assert!(!o.ok && o.err.contains('9'), "{o:?}"),
            other => panic!("{other:?}"),
        }
        match read_answer(&[STARTED.into(), "lixo".into()], Some(3), None) {
            Attempt::Done(o) => assert!(!o.ok && o.err.contains('3'), "{o:?}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_job_refuses_light_commands_and_another_database() {
        for args in [
            r#"["status"]"#,
            r#"["--db","/x.db","vault","sync"]"#,
            "nada",
        ] {
            let o = job(args);
            assert!(!o.ok, "{args}: {o:?}");
        }
    }
}
