//! The client against the real `kalango-knowd` (a subprocess in a private temporary folder: `XDG_RUNTIME_DIR` and
//! `XDG_DATA_HOME` are process-wide, so the service gets its own process and the tests never touch the real home).
//! The vault is the invented corpus of `testes/corpus-cofre`. Build the binaries first:
//! `scripts/cargo-limitado.sh build -p know-daemon -p know-cli` (the tests look next to their own executable).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::api::{self, ApiError};
use crate::daemon::{self, Failure};
use crate::vm::{EngineState, Probe};

fn target_dir() -> PathBuf {
    // target/debug/deps/<test exe> -> target/debug
    let exe = std::env::current_exe().unwrap();
    exe.parent().unwrap().parent().unwrap().to_path_buf()
}

fn bin(name: &str) -> PathBuf {
    let p = target_dir().join(name);
    assert!(
        p.is_file(),
        "{} not built: run `scripts/cargo-limitado.sh build -p know-daemon -p know-cli` first",
        p.display()
    );
    p
}

/// A private temporary world: runtime folder, data folder, and (optionally) a running service.
struct World {
    _dir: tempfile::TempDir,
    run: PathBuf,
    data: PathBuf,
    sock: PathBuf,
    knowd: Option<Child>,
}

impl World {
    fn new() -> World {
        // short path: a Unix socket path is limited to ~100 bytes
        let dir = tempfile::Builder::new().prefix("mk").tempdir_in("/tmp").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let run = dir.path().join("r");
        let data = dir.path().join("d");
        for d in [&run, &data] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let sock = run.join("kalango").join("know.sock");
        World {
            _dir: dir,
            run,
            data,
            sock,
            knowd: None,
        }
    }

    fn cli(&self, args: &[&str]) -> String {
        let out = Command::new(bin("kalango-mind"))
            .args(args)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("XDG_DATA_HOME", &self.data)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn start(&mut self) {
        self.knowd = Some(
            Command::new(bin("kalango-knowd"))
                .env("XDG_RUNTIME_DIR", &self.run)
                .env("XDG_DATA_HOME", &self.data)
                .env("KALANGO_KNOWD_WATCH", "0")
                .env("KALANGO_KNOWD_IDLE_SECS", "3600")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        for _ in 0..100 {
            if daemon::request(&self.sock, &daemon::json_args(&["status"]), Duration::from_secs(2)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the service did not answer");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(mut c) = self.knowd.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn probe(sock: &Path) -> Result<Probe, ApiError> {
    Ok(Probe {
        status: api::status(sock)?,
        stats: api::stats(sock)?,
    })
}

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/corpus-cofre")
}

#[test]
fn a_fresh_service_answers_and_the_state_is_the_empty_one() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.start();
    let st = api::status(&w.sock).unwrap();
    assert_eq!(st.via, "kalango-knowd");
    assert!(st.pid > 0);
    assert!(st.db.ends_with("mind.db"), "{}", st.db);
    let p = probe(&w.sock);
    assert_eq!(EngineState::from_probe(&p), EngineState::Ready { empty: true });
}

#[test]
fn an_imported_vault_makes_the_state_ready_with_data() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&["vault", "import", corpus().to_str().unwrap()]);
    w.start();
    let p = probe(&w.sock).unwrap();
    assert!(p.stats.documents > 0, "{:?}", p.stats);
    assert!(p.stats.units > 0);
    assert_eq!(
        EngineState::from_probe(&Ok(p)),
        EngineState::Ready { empty: false }
    );
}

#[test]
fn nobody_listening_is_off_not_an_error() {
    let w = World::new();
    assert_eq!(api::status(&w.sock), Err(ApiError::Off));
    assert_eq!(
        EngineState::from_probe(&probe(&w.sock)),
        EngineState::Off { timed_out: false }
    );
}

/// A stand-in socket: it is a socket, not a model. `answer` is what it says to every request (`None`: nothing).
fn stand_in(w: &World, answer: Option<&'static str>) {
    std::fs::create_dir_all(w.sock.parent().unwrap()).unwrap();
    let l = UnixListener::bind(&w.sock).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in l.incoming().flatten() {
            if let Some(a) = answer {
                let mut line = String::new();
                let mut r = BufReader::new(&s);
                let _ = r.read_line(&mut line);
                let _ = (&s).write_all(format!("{a}\n").as_bytes());
            } else {
                held.push(s); // open and mute
            }
        }
    });
}

#[test]
fn a_mute_service_is_a_timeout() {
    let w = World::new();
    stand_in(&w, None);
    let r = daemon::request(&w.sock, &daemon::json_args(&["status"]), Duration::from_millis(300));
    assert_eq!(r, Err(Failure::TimedOut));
    assert_eq!(
        EngineState::from_probe(&Err(ApiError::from(r.unwrap_err()))),
        EngineState::Off { timed_out: true }
    );
}

#[test]
fn an_error_answer_becomes_the_error_state_with_its_code() {
    let w = World::new();
    stand_in(
        &w,
        Some(r#"{"ok":false,"out":"","err":"The database is in use by another process (kalango-knowd or kalango-mind)"}"#),
    );
    let e = api::stats(&w.sock).unwrap_err();
    assert!(matches!(e, ApiError::Service(_)), "{e:?}");
    match EngineState::from_probe(&Err(e)) {
        EngineState::Error { code, detail } => {
            assert_eq!(code.as_deref(), Some("SQLITE_BUSY"));
            assert!(detail.contains("in use"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_line_that_is_not_json_is_a_broken_answer() {
    let w = World::new();
    stand_in(&w, Some("isto não é json"));
    assert!(matches!(api::status(&w.sock), Err(ApiError::Broken(_))));
}

#[test]
fn the_service_refuses_a_caller_inside_the_agents_slice() {
    // the window is a person's tool: it must never be started inside kalango-agentes.slice. The service itself
    // refuses such a peer (KALANGO_KNOWD_AGENT_SLICE marks a slice for tests); the window shows it as an error.
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    // the test process's own cgroup scope is the "agents slice" for this service
    let cg = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    // the service matches one path component (a slice or scope name), so take the last one of our own cgroup
    let line = cg
        .lines()
        .find_map(|l| l.split("::").nth(1))
        .and_then(|p| p.trim().rsplit('/').next())
        .filter(|c| !c.is_empty())
        .unwrap_or("kalango-agentes.slice")
        .to_owned();
    w.knowd = Some(
        Command::new(bin("kalango-knowd"))
            .env("XDG_RUNTIME_DIR", &w.run)
            .env("XDG_DATA_HOME", &w.data)
            .env("KALANGO_KNOWD_WATCH", "0")
            .env("KALANGO_KNOWD_AGENT_SLICE", &line)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if w.sock.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    match api::status(&w.sock) {
        Err(ApiError::Service(_)) | Err(ApiError::Broken(_)) => {}
        other => panic!("a peer in the agents slice must not get data: {other:?}"),
    }
}

#[test]
fn the_first_use_plan_runs_against_the_real_service_and_leaves_the_empty_state() {
    use crate::first_use;
    use crate::vm::EngineState;
    let mut w = World::new();
    w.start();
    // before: the service answers and holds nothing
    assert_eq!(EngineState::from_probe(&probe(&w.sock)), EngineState::Ready { empty: true });
    // an invented Obsidian vault in the temporary world, and a Memory with two invented items
    let vault = w.data.join("Notas");
    std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
    std::fs::write(vault.join("Orla.md"), "# Orla\nMarina Duarte mora em Orla, perto de Maré Alta.\n").unwrap();
    let mem_dir = w.data.join("kalango");
    std::fs::create_dir_all(&mem_dir).unwrap();
    std::fs::write(
        mem_dir.join("memoria.json"),
        r#"{"lembrancas":[{"id":1,"texto":"Marina prefere café sem açúcar","criada":1},{"id":2,"texto":"A reunião de Maré Alta é na terça","criada":2}]}"#,
    )
    .unwrap();
    let mem = first_use::memory_info(&mem_dir).unwrap();
    assert_eq!(mem.count, Some(2));
    // the very plan "Começar" sends, step by step, through the socket
    for step in first_use::plan(&vault, Some(&mem)) {
        let a = daemon::request(&w.sock, &step, daemon::LONG).unwrap();
        assert!(a.ok, "{step:?}: {}", a.err);
    }
    let p = probe(&w.sock).unwrap();
    assert!(p.stats.vaults >= 1 && p.stats.documents >= 1, "{:?}", p.stats);
    assert_eq!(EngineState::from_probe(&Ok(p)), EngineState::Ready { empty: false });
}
