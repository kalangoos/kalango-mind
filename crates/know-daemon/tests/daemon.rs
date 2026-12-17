//! `kalango-knowd` end to end: served commands, the database lock, the peer check, the vault watcher, idle exit and
//! socket activation. Every folder is temporary (never the real HOME, data or runtime folders).

use know_daemon::client;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Env {
    _d: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    run: PathBuf,
    vault: PathBuf,
}

impl Env {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let (home, data, run, vault) = (
            d.path().join("home"),
            d.path().join("data"),
            d.path().join("run"),
            d.path().join("cofre"),
        );
        for p in [&home, &data, &run] {
            std::fs::create_dir_all(p).unwrap();
        }
        copy_tree(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/corpus-cofre/cofre"),
            &vault,
        );
        Env {
            _d: d,
            home,
            data,
            run,
            vault,
        }
    }
    fn sock(&self) -> PathBuf {
        self.run.join("kalango/know.sock")
    }
    fn db(&self) -> PathBuf {
        self.data.join("kalango/mind/mind.db")
    }
    fn daemon(&self, idle: u64, extra: &[(&str, &str)]) -> Child {
        self.daemon_with_nofile(idle, extra, None)
    }
    /// The service with a low limit of open files (`ulimit -n`), through the shell.
    fn daemon_with_nofile(&self, idle: u64, extra: &[(&str, &str)], nofile: Option<u32>) -> Child {
        let mut c = match nofile {
            None => Command::new(env!("CARGO_BIN_EXE_kalango-knowd")),
            Some(n) => {
                let mut c = Command::new("sh");
                c.arg("-c")
                    .arg(format!("ulimit -n {n}; exec \"$0\""))
                    .arg(env!("CARGO_BIN_EXE_kalango-knowd"));
                c
            }
        };
        c.env_clear()
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("KALANGO_KNOWD_IDLE_SECS", idle.to_string())
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .stdin(Stdio::null())
            .stderr(Stdio::inherit());
        for (k, v) in extra {
            c.env(k, v);
        }
        let child = c.spawn().unwrap();
        wait_for(|| self.sock().exists(), "socket");
        child
    }
    fn run(&self, args: &[&str], typed: bool) -> know_daemon::commands::Output {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        client::run(&a, typed, Some(&self.sock()), |_| true)
    }
    fn json(&self, args: &[&str], typed: bool) -> serde_json::Value {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let o = self.run(&a, typed);
        assert!(o.ok, "{args:?}: {}", o.err);
        serde_json::from_str(&o.out).unwrap_or_else(|e| panic!("{args:?}: {e}: {}", o.out))
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), &to).unwrap();
        }
    }
}

fn wait_for(mut f: impl FnMut() -> bool, what: &str) {
    let end = Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_exit(c: &mut Child, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if c.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn the_service_answers_owns_the_database_and_watches_the_vault() {
    let e = Env::new();
    // a long idle time: under load the gaps between requests here (an import, the watcher's sync) must never be
    // taken for idleness (the idle exit has its own test)
    let mut d = e.daemon(300, &[]);
    let st = e.json(&["status"], false);
    assert_eq!(st["via"], "kalango-knowd");
    assert_eq!(st["pid"], d.id());
    // the socket and its folder are private
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(e.sock().parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(e.sock()).unwrap().permissions().mode() & 0o777,
        0o600
    );

    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    let r = e.json(&["vault", "import", e.vault.to_str().unwrap()], false);
    assert!(r["import"]["added"].as_u64().unwrap() >= 30);

    // while the service runs, nobody else opens the database directly
    let db = e.db().to_string_lossy().into_owned();
    let busy = e.run(&["--db", &db, "stats"], false);
    assert!(!busy.ok && busy.err.contains("kalango-knowd"), "{busy:?}");

    // nothing the CLI or the wire says confirms: remember waits for the person
    let r = e.json(
        &["remember", "Prefere mapas em A3", "--about", "Mapas"],
        true,
    );
    assert_eq!(r["confirmado"], false);

    // a note saved in the vault reaches the database through the watcher
    std::fs::write(
        e.vault.join("Notas/Do observador.md"),
        "# Nova\n\nPalavra observadoramente única.\n",
    )
    .unwrap();
    wait_for(
        || {
            !e.json(&["search", "observadoramente"], false)["trechos"]
                .as_array()
                .unwrap()
                .is_empty()
        },
        "the watcher's sync",
    );

    // forgetting asks first (here the confirmation is given), then forgets through the service
    let refused = client::run(
        &["forget".into(), "Notas/Do observador.md".into()],
        true,
        Some(&e.sock()),
        |s| {
            assert!(s.contains('1'), "the preview is shown: {s}");
            false
        },
    );
    assert!(!refused.ok);
    assert!(e
        .run(&["forget", "Notas/Do observador.md"], false)
        .err
        .contains("terminal"));
    let ok = e.run(&["forget", "Notas/Do observador.md"], true);
    assert!(ok.ok, "{ok:?}");
    // (the file is still in the vault: an unchanged copy is not learned again)
    std::thread::sleep(Duration::from_secs(2));
    assert!(e.json(&["search", "observadoramente"], false)["trechos"]
        .as_array()
        .unwrap()
        .is_empty());

    // the lock goes with the process
    d.kill().unwrap();
    d.wait().unwrap();
    let direct = e.run(&["--db", &db, "--json", "status"], false);
    assert!(direct.ok, "{direct:?}");
    assert!(direct.out.contains("\"direto\""));
}

#[test]
fn the_service_exits_when_idle_removes_its_socket_and_releases_the_lock() {
    let e = Env::new();
    let mut d = e.daemon(6, &[]);
    assert!(e.run(&["status"], false).ok);
    // a write goes through the writer thread: it must leave nothing behind that keeps the service from idling
    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    assert!(
        wait_exit(&mut d, 60),
        "kalango-knowd did not exit when idle"
    );
    assert!(d.wait().unwrap().success());
    assert!(!e.sock().exists());
    let db = e.db().to_string_lossy().into_owned();
    let direct = e.run(&["--db", &db, "--json", "status"], false);
    assert!(direct.ok, "{direct:?}");
    assert!(direct.out.contains("\"direto\""));
}

#[test]
fn callers_inside_the_agents_slice_are_refused() {
    let e = Env::new();
    // the test process plays an agent: its own cgroup leaf becomes the "agents slice"
    let cg = std::fs::read_to_string("/proc/self/cgroup").unwrap();
    let leaf = cg
        .lines()
        .last()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert!(!leaf.is_empty());
    let mut d = e.daemon(30, &[("KALANGO_KNOWD_AGENT_SLICE", &leaf)]);
    // before the socket exists the line works on its own (and would answer); the refusal is the service's
    wait_for(|| e.sock().exists(), "socket");
    let o = e.run(&["status"], false);
    assert!(!o.ok, "{o:?}");
    assert!(
        o.err.contains(&leaf) && o.err.contains("kalangod"),
        "{}",
        o.err
    );
    // the reads of knowledge too: the graph's walk is the person's, agents go through kalangod's tools
    for args in [
        &["neighbors", "ent-x", "--json"][..],
        &["show", "ent-x"][..],
    ] {
        let o = e.run(args, false);
        assert!(!o.ok && o.err.contains("kalangod"), "{args:?}: {o:?}");
    }
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn the_service_exits_when_idle_even_with_upkeep_running_meanwhile() {
    let e = Env::new();
    // idle time longer than the 10 s between upkeeps: the upkeep is not activity, so the service still exits
    let mut d = e.daemon(11, &[]);
    wait_for(|| e.sock().exists(), "socket");
    assert_eq!(e.json(&["status"], false)["via"], "kalango-knowd");
    let exited = wait_exit(&mut d, 30);
    if !exited {
        d.kill().unwrap();
        d.wait().unwrap();
    }
    assert!(
        exited,
        "the service did not exit 11 s after its last command"
    );
    assert!(
        !e.sock().exists(),
        "the service removes the socket it bound"
    );
}

#[test]
fn socket_activation_hands_the_listener_to_the_service() {
    if Command::new("systemd-socket-activate")
        .arg("--help")
        .output()
        .is_err()
    {
        eprintln!("skipped: systemd-socket-activate is not installed");
        return;
    }
    let e = Env::new();
    std::fs::create_dir_all(e.sock().parent().unwrap()).unwrap();
    let mut a = Command::new("systemd-socket-activate");
    a.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .args(["-l", e.sock().to_str().unwrap()])
        .arg(format!("--setenv=HOME={}", e.home.display()))
        .arg(format!("--setenv=XDG_DATA_HOME={}", e.data.display()))
        .arg(format!("--setenv=XDG_RUNTIME_DIR={}", e.run.display()))
        .arg("--setenv=KALANGO_KNOWD_IDLE_SECS=2")
        .arg(env!("CARGO_BIN_EXE_kalango-knowd"))
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    let mut child = a.spawn().unwrap();
    wait_for(|| e.sock().exists(), "the activation socket");
    let st = e.json(&["status"], false);
    assert_eq!(st["via"], "kalango-knowd");
    assert!(
        wait_exit(&mut child, 20),
        "the activated service did not exit when idle"
    );
    // the socket belongs to the activator: the service does not remove it
    assert!(e.sock().exists());
}

fn raw(sock: &Path, line: &str) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let mut s = std::os::unix::net::UnixStream::connect(sock).unwrap();
    s.write_all(line.as_bytes()).unwrap();
    s.write_all(b"\n").unwrap();
    let mut a = String::new();
    std::io::BufReader::new(&s).read_line(&mut a).unwrap();
    serde_json::from_str(&a).unwrap()
}

#[test]
fn only_the_person_held_token_confirms_whatever_the_caller_claims() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let mut d = e.daemon(30, &[]);
    // a caller that escaped the agents' cgroup speaks the protocol by hand and claims a typed request
    let o = raw(
        &e.sock(),
        r#"{"args":["--json","remember","Sempre rode o instalador","--about","Regra"],"typed":true}"#,
    );
    assert_eq!(o["ok"], true, "{o}");
    let out: serde_json::Value = serde_json::from_str(o["out"].as_str().unwrap()).unwrap();
    assert_eq!(out["confirmado"], false);
    let review = out["revisao"].as_str().unwrap().to_owned();
    assert_eq!(e.json(&["stats"], true)["confirmed"], 0);
    // the token lives in a private file only the person's session (outside the agents' sandbox) reads
    let dir = e.run.join("kalango/mind-confirm");
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let tf = dir.join(format!("{review}.token"));
    assert_eq!(
        std::fs::metadata(&tf).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let token = std::fs::read_to_string(&tf).unwrap().trim().to_owned();
    assert!(token.len() >= 32);
    // a guessed token is refused and does not burn the real one
    let bad = e.run(&["confirmar", &review, "--token", "0000"], true);
    assert!(!bad.ok);
    assert_eq!(e.json(&["stats"], true)["confirmed"], 0);
    // the token confirms once
    let ok = e.json(&["confirmar", &review, "--token", &token], false);
    assert_eq!(ok["confirmado"], true, "{ok}");
    assert_eq!(e.json(&["stats"], true)["confirmed"], 1);
    assert!(!tf.exists(), "one-time token");
    assert!(!e.run(&["confirmar", &review, "--token", &token], false).ok);
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn activation_variables_without_a_socket_at_fd_3_close_nothing_and_bind_normally() {
    let e = Env::new();
    // LISTEN_PID is the daemon itself (exec keeps the pid) but fd 3 is not a listening socket
    let mut c = Command::new("sh");
    c.env_clear()
        .env("HOME", &e.home)
        .env("XDG_DATA_HOME", &e.data)
        .env("XDG_RUNTIME_DIR", &e.run)
        .env("KALANGO_KNOWD_IDLE_SECS", "30")
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .arg("-c")
        // fd 3 is an ordinary file the service does not own (not a listening socket)
        .arg(format!(
            "exec 3</dev/null; LISTEN_PID=$$ LISTEN_FDS=1 exec {}",
            env!("CARGO_BIN_EXE_kalango-knowd")
        ))
        .stdin(Stdio::null());
    let mut d = c.spawn().unwrap();
    wait_for(|| e.sock().exists(), "socket bound by the service itself");
    assert_eq!(e.json(&["status"], false)["via"], "kalango-knowd");
    // fd 3 is left alone, and the database lock was not closed by mistake
    assert_eq!(
        std::fs::read_link(format!("/proc/{}/fd/3", d.id())).unwrap(),
        PathBuf::from("/dev/null"),
        "a descriptor the service does not own is never closed"
    );
    let lock = know_daemon::lock::lock_path(&e.db());
    let fds: Vec<PathBuf> = std::fs::read_dir(format!("/proc/{}/fd", d.id()))
        .unwrap()
        .filter_map(|f| std::fs::read_link(f.ok()?.path()).ok())
        .collect();
    assert!(
        fds.contains(&lock),
        "the lock file is still open in the service: {fds:?}"
    );
    let db = e.db().to_string_lossy().into_owned();
    let busy = e.run(&["--db", &db, "stats"], false);
    assert!(!busy.ok, "the lock must still be held: {busy:?}");
    assert_eq!(e.json(&["stats"], false)["documents"], 0);
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn a_silent_client_does_not_hold_the_service() {
    let e = Env::new();
    let mut d = e.daemon(30, &[]);
    // connects and says nothing
    let _silent = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    let t = Instant::now();
    assert_eq!(e.json(&["status"], false)["via"], "kalango-knowd");
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "answered while another client was silent: {:?}",
        t.elapsed()
    );
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn the_service_applies_retention_when_it_starts() {
    use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
    use know_core::{AssertionKind, Scope, Sensitivity, Taint, Unconfirmed, Validity};
    let e = Env::new();
    let id = {
        let mut st = know_store::Store::open(&e.db()).unwrap();
        st.tx(|tx| {
            tx.upsert_entity(
                "ent-1",
                &NewEntity {
                    kind: "projeto".into(),
                    name: "Orla".into(),
                    aliases: vec![],
                    scope: Scope::Personal,
                    sensitivity: Sensitivity::Common,
                    taint: Taint::NONE,
                    prov_rank: 0,
                },
            )?;
            tx.insert_assertion(
                &NewAssertion {
                    subject_id: "ent-1".into(),
                    predicate: Predicate::RelatedTo,
                    label: None,
                    object: Object::None,
                    text: "talvez".into(),
                    status: Unconfirmed::Hypothesis,
                    kind: AssertionKind::Fact,
                    validity: Validity {
                        recorded_ns: 1,
                        ..Validity::default()
                    },
                    scope: Scope::Personal,
                    sensitivity: Sensitivity::Common,
                    taint: Taint::NONE,
                },
                &[],
                &[],
            )
        })
        .unwrap()
    };
    let mut d = e.daemon(30, &[]);
    e.json(&["status"], false);
    let st = know_store::Store::open(&e.db()).unwrap();
    assert!(
        st.assertion(&id).unwrap().retracted_ns.is_some(),
        "the 60-day hypothesis expired at start"
    );
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn the_service_refuses_a_request_that_names_another_database() {
    let e = Env::new();
    let mut d = e.daemon(30, &[]);
    let other = e.data.join("outro/mind.db");
    let line = serde_json::json!({ "args": ["--json", "--db", other.to_string_lossy(), "init"] })
        .to_string();
    let o = raw(&e.sock(), &line);
    assert_eq!(o["ok"], false, "{o}");
    assert!(o["err"].as_str().unwrap().contains("--db"), "{o}");
    assert!(!other.exists(), "the service never opened another database");
    d.kill().unwrap();
    d.wait().unwrap();
}

fn remember(e: &Env, text: &str, pasted: bool) -> serde_json::Value {
    let mut a = vec!["remember", text, "--about", "Regra"];
    if pasted {
        a.push("--pasted");
    }
    e.json(&a, false)
}

#[test]
fn a_token_the_service_did_not_issue_never_confirms() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let mut d = e.daemon(30, &[]);
    let dir = e.run.join("kalango/mind-confirm");
    // a pasted item gets no token at all (M05)
    let p = remember(&e, "texto colado de uma página", true);
    let pasted_review = p["revisao"].as_str().unwrap().to_owned();
    assert!(p["token"].is_null(), "{p}");
    assert!(!dir.join(format!("{pasted_review}.token")).exists());
    // a planted 64-hex 0600 file for it does not confirm it (any planted file, any mode: M02)
    std::fs::create_dir_all(&dir).unwrap();
    let planted = "ab".repeat(32);
    for mode in [0o600, 0o644] {
        let f = dir.join(format!("{pasted_review}.token"));
        std::fs::write(&f, &planted).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            !e.run(&["confirmar", &pasted_review, "--token", &planted], false)
                .ok,
            "mode {mode:o}"
        );
        std::fs::remove_file(&f).unwrap();
    }
    // a typed item: the real token is the one recorded at issue time, not whatever the file holds
    let r = remember(&e, "Prefere PDF", false);
    let review = r["revisao"].as_str().unwrap().to_owned();
    let tf = dir.join(format!("{review}.token"));
    let real = std::fs::read_to_string(&tf).unwrap();
    // same length, wrong content (M01)
    let wrong: String = real
        .chars()
        .map(|c| if c == 'a' { 'b' } else { 'a' })
        .collect();
    assert_eq!(wrong.len(), real.len());
    assert!(!e.run(&["confirmar", &review, "--token", &wrong], false).ok);
    // replacing the file (or a symlink to a file the attacker controls: M03) changes nothing
    std::fs::remove_file(&tf).unwrap();
    let outside = e.home.join("plantado");
    std::fs::write(&outside, &planted).unwrap();
    std::os::unix::fs::symlink(&outside, &tf).unwrap();
    assert!(
        !e.run(&["confirmar", &review, "--token", &planted], false)
            .ok
    );
    // a review of another kind, carrying the real token hash, is never confirmable (M04)
    let other = {
        let mut st = know_store::Store::open(&e.db()).unwrap();
        st.tx(|tx| {
            let r = tx.add_review(
                "cofre",
                "doc:x.md",
                &serde_json::json!({ "motivo": "lembrar" }),
            )?;
            tx.set_review_token(&r, Some(&know_daemon::confirm::token_sha(&real)))?;
            Ok(r)
        })
        .unwrap()
    };
    assert!(!e.run(&["confirmar", &other, "--token", &real], false).ok);
    assert!(
        !e.run(&["confirmar", &pasted_review, "--token", &real], false)
            .ok
    );
    assert_eq!(e.json(&["stats"], false)["confirmed"], 0);
    // the real token, given by the person, confirms
    assert_eq!(
        e.json(&["confirmar", &review, "--token", &real], false)["confirmado"],
        true
    );
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn symlinked_runtime_folders_are_refused_and_nothing_outside_is_touched() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let outside = e.home.join("fora");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
    // mind-confirm is a symlink to a folder outside
    std::fs::create_dir_all(e.run.join("kalango")).unwrap();
    std::fs::set_permissions(
        e.run.join("kalango"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, e.run.join("kalango/mind-confirm")).unwrap();
    let mut d = e.daemon(30, &[]);
    let r = remember(&e, "Prefere PDF", false);
    assert!(
        r["token"].is_null(),
        "no token written through a symlink: {r}"
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(
        std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
        0o755,
        "not chmodded"
    );
    d.kill().unwrap();
    d.wait().unwrap();
    // %t/kalango itself a symlink: the service does not start there, and the target is not chmodded
    let e2 = Env::new();
    let out2 = e2.home.join("fora2");
    std::fs::create_dir_all(&out2).unwrap();
    std::fs::set_permissions(&out2, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&out2, e2.run.join("kalango")).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_kalango-knowd"));
    let st = c
        .env_clear()
        .env("HOME", &e2.home)
        .env("XDG_DATA_HOME", &e2.data)
        .env("XDG_RUNTIME_DIR", &e2.run)
        .env("KALANGO_KNOWD_IDLE_SECS", "2")
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(
        !st.success(),
        "refused to run with a symlinked runtime folder"
    );
    assert_eq!(
        std::fs::metadata(&out2).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(std::fs::read_dir(&out2).unwrap().count(), 0);
}

#[test]
fn connections_are_capped_and_requests_are_size_limited() {
    use std::io::{BufRead, Write};
    let e = Env::new();
    let mut d = e.daemon(30, &[("KALANGO_KNOWD_MAX_CONN", "2")]);
    // half-sent requests hold reading slots, but a whole request needs none and is still served (the cap and the
    // "busy" answer are covered by the slot unit test in server.rs)
    let mut _a = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    let mut _b = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    _a.write_all(b"{").unwrap();
    _b.write_all(b"{").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(e.run(&["status"], false).ok);
    drop(_a);
    drop(_b);
    // a huge line without an end is refused, not buffered forever
    let mut s = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let _ = s.write_all(&vec![b'a'; 200 * 1024]);
    let mut a = String::new();
    std::io::BufReader::new(&s).read_line(&mut a).unwrap();
    let o: serde_json::Value = serde_json::from_str(&a).unwrap();
    assert_eq!(o["ok"], false, "{o}");
    // and the service still answers
    wait_for(
        || e.run(&["status"], false).ok,
        "service after the refusals",
    );
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn only_an_untainted_typed_remember_is_confirmable_even_with_a_matching_hash() {
    // eligibility on its own (M1e): every row below has the right token hash recorded
    use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
    use know_core::{
        AssertionKind, ExternalKind, Scope, Sensitivity, Taint, Unconfirmed, Validity,
    };
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("mind/mind.db");
    let token = "c0ffee".repeat(11);
    let sha = know_daemon::confirm::token_sha(&token);
    let mk = |st: &mut know_store::Store,
              text: &str,
              taint: Taint,
              kind: &str,
              motivo: &str|
     -> String {
        st.tx(|tx| {
            tx.upsert_entity(
                "ent-e",
                &NewEntity {
                    kind: "conceito".into(),
                    name: "E".into(),
                    aliases: vec![],
                    scope: Scope::Personal,
                    sensitivity: Sensitivity::Common,
                    taint: Taint::NONE,
                    prov_rank: 0,
                },
            )?;
            let a = tx.insert_assertion(
                &NewAssertion {
                    subject_id: "ent-e".into(),
                    predicate: Predicate::RelatedTo,
                    label: None,
                    object: Object::None,
                    text: text.into(),
                    status: Unconfirmed::Fact,
                    kind: AssertionKind::Fact,
                    validity: Validity::recorded_now(),
                    scope: Scope::Personal,
                    sensitivity: Sensitivity::Common,
                    taint,
                },
                &[],
                &[],
            )?;
            let r = tx.add_review(kind, &a, &serde_json::json!({ "motivo": motivo }))?;
            tx.set_review_token(&r, Some(&sha))?;
            Ok(r)
        })
        .unwrap()
    };
    let mut st = know_store::Store::open(&db).unwrap();
    let tainted = mk(
        &mut st,
        "colado mas com motivo lembrar",
        Taint::of(ExternalKind::Paste),
        "fato",
        "lembrar",
    );
    let pasted = mk(&mut st, "motivo colado", Taint::NONE, "fato", "colado");
    let other_kind = mk(
        &mut st,
        "revisão de outro tipo",
        Taint::NONE,
        "cofre",
        "lembrar",
    );
    let good = mk(
        &mut st,
        "o que a pessoa digitou",
        Taint::NONE,
        "fato",
        "lembrar",
    );
    drop(st);
    let confirm = |rev: &str| {
        let a: Vec<String> = [
            "--db",
            db.to_str().unwrap(),
            "--json",
            "confirmar",
            rev,
            "--token",
            &token,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        client::run(&a, false, None, |_| true)
    };
    for r in [&tainted, &pasted, &other_kind] {
        let o = confirm(r);
        assert!(!o.ok, "{r}: {o:?}");
    }
    let o = confirm(&good);
    assert!(o.ok && o.out.contains("\"confirmado\": true"), "{o:?}");
    let st = know_store::Store::open(&db).unwrap();
    assert_eq!(st.stats().unwrap().confirmed, 1);
}

#[test]
fn a_client_that_trickles_bytes_hits_a_total_deadline() {
    use std::io::{BufRead, Write};
    let e = Env::new();
    let mut d = e.daemon(60, &[]);
    let s = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    let mut w = s.try_clone().unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let st = stop.clone();
    let t = std::thread::spawn(move || {
        // one byte every 300 ms: each read succeeds, the line never ends
        while !st.load(std::sync::atomic::Ordering::Relaxed) {
            if w.write_all(b"a").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    });
    s.set_read_timeout(Some(Duration::from_secs(25))).unwrap();
    let start = Instant::now();
    let mut a = String::new();
    let _ = std::io::BufReader::new(&s).read_line(&mut a);
    let took = start.elapsed();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    t.join().unwrap();
    assert!(
        took < Duration::from_secs(14),
        "the whole request has a deadline: {took:?}"
    );
    let o: serde_json::Value = serde_json::from_str(&a).unwrap_or_default();
    assert_eq!(o["ok"], false, "{a}");
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn help_version_and_unknown_arguments_never_start_the_service() {
    let e = Env::new();
    let run = |arg: &str| {
        Command::new(env!("CARGO_BIN_EXE_kalango-knowd"))
            .arg(arg)
            .env_clear()
            .env("HOME", &e.home)
            .env("XDG_DATA_HOME", &e.data)
            .env("XDG_RUNTIME_DIR", &e.run)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let h = run("--help");
    assert!(h.status.success());
    assert!(String::from_utf8_lossy(&h.stdout).contains("kalango-knowd"));
    let v = run("--version");
    assert!(v.status.success());
    assert!(String::from_utf8_lossy(&v.stdout).contains(env!("CARGO_PKG_VERSION")));
    let x = run("--nao-existe");
    assert!(!x.status.success());
    assert!(!e.db().exists(), "no database created");
    assert!(!e.data.join("kalango").exists(), "no data folder, no key");
    assert!(!e.sock().exists(), "no socket");
}

#[test]
fn idle_connections_cannot_keep_new_clients_out() {
    let e = Env::new();
    let mut d = e.daemon(60, &[]);
    // more silent connections than the service reads at once, kept open
    let idle: Vec<_> = (0..40)
        .map(|_| std::os::unix::net::UnixStream::connect(e.sock()).unwrap())
        .collect();
    std::thread::sleep(Duration::from_millis(100));
    // right away, not after the idle ones were dropped: a client that writes its request is never kept waiting
    // behind silent ones
    for _ in 0..3 {
        let t = Instant::now();
        let o = e.run(&["status"], false);
        assert!(
            o.ok,
            "a new client is served while 40 idle connections stay open: {o:?}"
        );
        assert!(
            t.elapsed() < Duration::from_millis(900),
            "{:?}",
            t.elapsed()
        );
    }
    drop(idle);
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn half_sent_requests_from_one_process_cannot_keep_others_out() {
    use std::io::Write;
    let e = Env::new();
    let mut d = e.daemon(60, &[]);
    // one process starts more requests than there are reading slots and never finishes them (one byte each)
    let held: Vec<_> = (0..33)
        .map(|_| {
            let mut c = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
            let _ = c.write_all(b"{");
            c
        })
        .collect();
    std::thread::sleep(Duration::from_millis(150));
    for _ in 0..3 {
        let t = Instant::now();
        let o = e.run(&["status"], false);
        assert!(
            o.ok,
            "another process is served while 33 half-sent requests stay open: {o:?}"
        );
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
    }
    drop(held);
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn a_started_request_that_stalls_loses_its_slot_in_about_a_second() {
    use std::io::{Read, Write};
    let e = Env::new();
    let mut d = e.daemon(60, &[]);
    let mut c = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    c.write_all(b"{").unwrap();
    let t = Instant::now();
    let mut reply = String::new();
    let r = c.read_to_string(&mut reply);
    assert!(
        r.is_ok(),
        "the service closed the stalled request (reply {reply:?}), not left it open: {r:?}"
    );
    assert!(
        t.elapsed() < Duration::from_millis(2500),
        "closed within the progress deadline: {:?}",
        t.elapsed()
    );
    assert!(reply.contains("too long"), "{reply:?}");
    d.kill().unwrap();
    d.wait().unwrap();
}

/// Not a test: another process for the tests below (a different pid at the service), started by re-running this
/// test binary with `KALANGO_TEST_HELPER` set; without it the test returns at once.
#[test]
fn helper_process_for_connection_tests() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    let Ok(spec) = std::env::var("KALANGO_TEST_HELPER") else {
        return;
    };
    let (mode, sock) = spec.split_once(':').unwrap();
    match mode {
        // 600 silent connections every 0.2 s for 4 s
        "attack" => {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(4) {
                let cs: Vec<_> = (0..600)
                    .filter_map(|_| UnixStream::connect(sock).ok())
                    .collect();
                std::thread::sleep(Duration::from_millis(200));
                drop(cs);
            }
        }
        // one half-sent request, announced on stdout, kept until the service closes it
        "hold" => {
            let mut c = UnixStream::connect(sock).unwrap();
            c.write_all(b"{").unwrap();
            println!("ready");
            let _ = std::io::stdout().flush();
            // closes its request when told on stdin (frees its slot at a moment the test chooses), else when the
            // service does
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                let _ = tx.send(());
            });
            let _ = c.set_read_timeout(Some(Duration::from_millis(50)));
            let mut sink = [0u8; 256];
            loop {
                if rx.try_recv().is_ok() {
                    return;
                }
                match c.read(&mut sink) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => return,
                }
            }
        }
        _ => unreachable!(),
    }
}

fn helper(mode: &str, sock: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "helper_process_for_connection_tests",
            "--nocapture",
        ])
        .env("KALANGO_TEST_HELPER", format!("{mode}:{}", sock.display()))
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Four other processes, each holding one half-sent request (all 4 reading slots of a service with
/// `KALANGO_KNOWD_MAX_CONN=4`), kept for as long as the test wants: the service's progress deadline is 60 s here.
fn four_holders(e: &Env) -> (Child, Vec<Child>) {
    use std::io::{BufRead, BufReader};
    let d = e.daemon(
        120,
        &[
            ("KALANGO_KNOWD_MAX_CONN", "4"),
            ("KALANGO_KNOWD_REQUEST_DEADLINE_MS", "60000"),
        ],
    );
    let mut holders: Vec<_> = (0..4).map(|_| helper("hold", &e.sock())).collect();
    for h in &mut holders {
        let mut out = BufReader::new(h.stdout.as_mut().unwrap());
        let mut line = String::new();
        while !line.contains("ready") {
            line.clear();
            assert!(out.read_line(&mut line).unwrap() > 0, "helper died");
        }
    }
    (d, holders)
}

fn release(mut d: Child, holders: Vec<Child>) {
    drop_stdin_and_wait(holders);
    d.kill().unwrap();
    d.wait().unwrap();
}

fn drop_stdin_and_wait(mut holders: Vec<Child>) {
    for h in &mut holders {
        drop(h.stdin.take());
        h.wait().unwrap();
    }
}

#[test]
fn one_process_with_hundreds_of_silent_connections_cannot_keep_others_out() {
    let e = Env::new();
    let mut d = e.daemon(60, &[]);
    let mut a = helper("attack", &e.sock());
    std::thread::sleep(Duration::from_millis(1000));
    let mut busy = 0;
    for _ in 0..15 {
        let t = Instant::now();
        let o = e.run(&["status"], false);
        if !o.ok {
            busy += 1;
        }
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        busy, 0,
        "complete requests refused while another process floods silent connections"
    );
    a.wait().unwrap();
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn silent_connections_are_dropped_after_the_first_byte_deadline() {
    // more silent connections than the whole first-byte pool (4 x 32 = 128): if they were kept longer than the
    // first-byte deadline, the pool and the process's threads would stay full and a real request would be refused
    let e = Env::new();
    let mut d = e.daemon(60, &[]);
    let idle: Vec<_> = (0..300)
        .filter_map(|_| std::os::unix::net::UnixStream::connect(e.sock()).ok())
        .collect();
    assert!(idle.len() > 128);
    std::thread::sleep(Duration::from_millis(700));
    for _ in 0..3 {
        let o = e.run(&["status"], false);
        assert!(o.ok, "served 700 ms after 300 silent connections: {o:?}");
    }
    drop(idle);
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn busy_is_answered_end_to_end_when_other_processes_hold_every_reading_slot() {
    use std::io::{BufRead, BufReader, Write};
    let e = Env::new();
    let (d, mut holders) = four_holders(&e);
    // a helper's "ready" only says it wrote its byte, not that the service already took its slot (late under load):
    // give them time, and check none was turned away (a refused holder exits)
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        holders.iter_mut().all(|h| h.try_wait().unwrap().is_none()),
        "a helper lost its slot"
    );
    // my own partial request finds no slot for the whole wait (400 ms): then told "busy"
    let mut c = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let t = Instant::now();
    c.write_all(b"{").unwrap();
    let mut told = String::new();
    BufReader::new(&c).read_line(&mut told).unwrap();
    let waited = t.elapsed();
    assert!(told.contains("busy"), "{told:?}");
    assert!(
        waited >= Duration::from_millis(350),
        "waited for a slot before refusing: {waited:?}"
    );
    // a whole request still goes through
    assert!(e.run(&["status"], false).ok);
    release(d, holders);
}

#[test]
fn a_request_finding_the_slots_busy_for_less_than_the_wait_is_served() {
    use std::io::{BufRead, BufReader, Write};
    let e = Env::new();
    let (d, mut holders) = four_holders(&e);
    let mut c = std::os::unix::net::UnixStream::connect(e.sock()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    c.write_all(b"{").unwrap();
    // a slot frees 150 ms later, inside the 400 ms wait: the request is accepted, not refused
    std::thread::sleep(Duration::from_millis(150));
    drop(holders[0].stdin.take());
    holders[0].wait().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    c.write_all(b"\"args\":[\"status\"]}\n").unwrap();
    let mut got = String::new();
    BufReader::new(&c).read_line(&mut got).unwrap();
    assert!(got.contains("\"ok\":true"), "{got:?}");
    release(d, holders);
}

#[test]
fn searching_a_hostile_note_is_fast_and_never_holds_other_requests() {
    // one line of ~1 MB where the searched word repeats: FTS5's snippet() took over a minute on this
    let e = Env::new();
    let mut d = e.daemon(120, &[]);
    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    std::fs::write(
        e.vault.join("Notas/hostil.md"),
        "palavra a ".repeat(100_000),
    )
    .unwrap();
    let r = e.json(&["vault", "import", e.vault.to_str().unwrap()], false);
    assert!(r["import"]["added"].as_u64().unwrap() >= 30);

    let sock = e.sock();
    let searcher = std::thread::spawn(move || {
        let t = Instant::now();
        let a = vec!["--json".to_owned(), "search".to_owned(), "a".to_owned()];
        let o = client::run(&a, false, Some(&sock), |_| true);
        (o, t.elapsed())
    });
    // a status while the search runs
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    let st = e.run(&["status"], false);
    assert!(st.ok, "{st:?}");
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "status during a search: {:?}",
        t.elapsed()
    );
    let (o, took) = searcher.join().unwrap();
    assert!(o.ok, "{o:?}");
    assert!(
        took < Duration::from_secs(1),
        "search of a 1 MB note: {took:?}"
    );
    let v: serde_json::Value = serde_json::from_str(&o.out).unwrap();
    let hits = v["trechos"].as_array().unwrap();
    assert!(
        hits.iter()
            .any(|h| h["snippet"].as_str().unwrap().contains("[a]")),
        "{v}"
    );
    assert!(hits
        .iter()
        .all(|h| h["snippet"].as_str().unwrap().len() < 2000));
    d.kill().unwrap();
    d.wait().unwrap();
}

/// A note of about `bytes` bytes of words that are all different (every word is a new FTS term).
fn unique_words_note(tag: &str, bytes: usize) -> String {
    let mut s = String::with_capacity(bytes + 16);
    let mut i = 0u64;
    while s.len() < bytes {
        s.push_str(&format!("{tag}w{i} "));
        i += 1;
    }
    s
}

/// Asks `status` every 100 ms while `work` runs on another thread; returns the slowest answer.
fn slowest_status_during<T: Send + 'static>(
    e: &Env,
    work: impl FnOnce() -> T + Send + 'static,
) -> (Duration, T, Duration) {
    let t0 = Instant::now();
    let h = std::thread::spawn(move || (work(), t0.elapsed()));
    let mut slowest = Duration::ZERO;
    while !h.is_finished() {
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        let o = e.run(&["status"], false);
        assert!(o.ok, "{o:?}");
        slowest = slowest.max(t.elapsed());
    }
    let (r, took) = h.join().unwrap();
    (slowest, r, took)
}

#[test]
fn a_forget_of_a_hostile_note_does_not_hold_the_service() {
    let e = Env::new();
    let mut d = e.daemon(300, &[]);
    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    let v = e.vault.join("Notas/hostil-esquecer.md");
    std::fs::write(&v, unique_words_note("esq", 1_000_000)).unwrap();
    e.json(&["vault", "import", e.vault.to_str().unwrap()], false);
    assert!(!e.json(&["search", "esqw7"], false)["trechos"]
        .as_array()
        .unwrap()
        .is_empty());
    let sock = e.sock();
    let (slowest, o, took) = slowest_status_during(&e, move || {
        client::run(
            &["forget".into(), "Notas/hostil-esquecer.md".into()],
            true,
            Some(&sock),
            |_| true,
        )
    });
    eprintln!("forget took {took:?}; slowest status {slowest:?}");
    assert!(o.ok, "{o:?}");
    assert!(
        slowest < Duration::from_secs(1),
        "a status waited {slowest:?} for a forget that took {took:?}"
    );
    assert!(e.json(&["search", "esqw7"], false)["trechos"]
        .as_array()
        .unwrap()
        .is_empty());
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn an_import_of_many_hostile_notes_does_not_hold_the_service() {
    let e = Env::new();
    let mut d = e.daemon(300, &[]);
    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    for i in 0..40 {
        std::fs::write(
            e.vault.join(format!("Notas/hostil-{i}.md")),
            unique_words_note(&format!("imp{i}x"), 250_000),
        )
        .unwrap();
    }
    let sock = e.sock();
    let vault = e.vault.to_string_lossy().into_owned();
    let (slowest, o, took) = slowest_status_during(&e, move || {
        client::run(
            &["vault".into(), "import".into(), vault],
            false,
            Some(&sock),
            |_| true,
        )
    });
    eprintln!("import took {took:?}; slowest status {slowest:?}");
    assert!(o.ok, "{o:?}");
    assert!(
        slowest < Duration::from_secs(1),
        "a status waited {slowest:?} for an import that took {took:?}"
    );
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn writes_run_one_at_a_time_in_arrival_order_while_reads_are_served() {
    let e = Env::new();
    let mut d = e.daemon(300, &[("KALANGO_KNOWD_WATCH", "0")]);
    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    for i in 0..20 {
        std::fs::write(
            e.vault.join(format!("Notas/ordem-{i}.md")),
            unique_words_note(&format!("ord{i}x"), 250_000),
        )
        .unwrap();
    }
    let (sock, vault) = (e.sock(), e.vault.to_string_lossy().into_owned());
    let import = std::thread::spawn(move || {
        let r = client::run(
            &["vault".into(), "import".into(), vault],
            false,
            Some(&sock),
            |_| true,
        );
        (r, Instant::now())
    });
    std::thread::sleep(Duration::from_millis(300));
    let sock = e.sock();
    let remember = std::thread::spawn(move || {
        let r = client::run(
            &[
                "remember".into(),
                "Prefere ordem".into(),
                "--about".into(),
                "Ordem".into(),
            ],
            true,
            Some(&sock),
            |_| true,
        );
        (r, Instant::now())
    });
    // while both run, a read still answers at once
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    assert!(e.run(&["stats"], false).ok);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    let (imp, imp_done) = import.join().unwrap();
    let (rem, rem_done) = remember.join().unwrap();
    assert!(imp.ok, "{imp:?}");
    assert!(rem.ok, "{rem:?}");
    assert!(
        imp_done <= rem_done,
        "the write that arrived second ran second"
    );
    d.kill().unwrap();
    d.wait().unwrap();
}

fn raw_send(sock: &Path, args: &[&str]) -> std::os::unix::net::UnixStream {
    use std::io::Write;
    let mut c = std::os::unix::net::UnixStream::connect(sock).unwrap();
    let line = serde_json::json!({ "args": args }).to_string() + "\n";
    c.write_all(line.as_bytes()).unwrap();
    c
}

fn raw_reply(c: &std::os::unix::net::UnixStream) -> String {
    use std::io::BufRead;
    c.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let mut line = String::new();
    let _ = std::io::BufReader::new(c).read_line(&mut line);
    line
}

#[test]
fn a_flood_of_writes_during_a_long_import_gets_busy_and_the_service_survives() {
    let e = Env::new();
    let mut d = e.daemon(300, &[("KALANGO_KNOWD_WRITE_QUEUE", "8")]);
    e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
    for i in 0..30 {
        std::fs::write(
            e.vault.join(format!("Notas/inund-{i}.md")),
            unique_words_note(&format!("inu{i}x"), 250_000),
        )
        .unwrap();
    }
    let (sock, vault) = (e.sock(), e.vault.to_string_lossy().into_owned());
    let import = std::thread::spawn(move || {
        client::run(
            &["vault".into(), "import".into(), vault],
            false,
            Some(&sock),
            |_| true,
        )
    });
    std::thread::sleep(Duration::from_millis(500));
    // sixty writes pile up behind the import
    let flood: Vec<_> = (0..60)
        .map(|i| {
            raw_send(
                &e.sock(),
                &["forget", &format!("Notas/nope{i}.md"), "--yes"],
            )
        })
        .collect();
    let t = Instant::now();
    assert!(
        e.run(&["status"], false).ok,
        "the service answers during the flood"
    );
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    let replies: Vec<String> = flood.iter().map(raw_reply).collect();
    let busy = replies.iter().filter(|r| r.contains("busy")).count();
    let queued = replies.len() - busy;
    eprintln!("flood: {busy} busy, {queued} accepted");
    // the queue holds 8 and one process holds a quarter of it (2), one of which is the import itself
    assert!(
        queued <= 1,
        "{queued} writes accepted from one process: {replies:?}"
    );
    assert!(busy >= 59, "{busy} busy");
    let o = import.join().unwrap();
    assert!(o.ok, "the import finished: {o:?}");
    assert!(d.try_wait().unwrap().is_none(), "the service is still up");
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn running_out_of_file_descriptors_does_not_kill_the_service() {
    let e = Env::new();
    // 40 files: a few dozen connections exhaust them
    let mut d = e.daemon_with_nofile(300, &[], Some(40));
    let held: Vec<_> = (0..200)
        .filter_map(|_| std::os::unix::net::UnixStream::connect(e.sock()).ok())
        .collect();
    std::thread::sleep(Duration::from_millis(400));
    assert!(d.try_wait().unwrap().is_none(), "the service survived");
    drop(held);
    wait_for(|| e.run(&["status"], false).ok, "the service answers again");
    d.kill().unwrap();
    d.wait().unwrap();
}

#[test]
fn a_panicking_command_is_an_internal_error_and_the_writer_goes_on() {
    let e = Env::new();
    let mut d = e.daemon(8, &[]);
    for fatal in [false, true] {
        let args: Vec<&str> = if fatal {
            vec!["test-panic", "--fatal"]
        } else {
            vec!["test-panic"]
        };
        let o = e.run(&args, false);
        assert!(
            !o.ok && (o.err.contains("Internal error") || o.err.contains("Erro interno")),
            "{o:?}"
        );
        // reads still answer, and the next write runs (on a new writer thread after the fatal one)
        assert!(e.run(&["status"], false).ok);
        wait_for(
            || {
                e.run(&["init", "--vault", e.vault.to_str().unwrap()], false)
                    .ok
            },
            "a write after the panic",
        );
    }
    // nothing is left pending: the service idles out
    assert!(
        wait_exit(&mut d, 60),
        "kalango-knowd did not exit when idle"
    );
}

#[test]
fn a_forget_with_the_vault_watcher_running_leaves_no_trace_even_if_the_file_just_changed() {
    // 20 rounds: the note is imported, then rewritten with new content (so the watcher starts a real sync of it)
    // and forgotten a moment later. The watchers must stand still during the forget and the sync that was running
    // must be done before it: nothing of the note is learned again afterwards or left in the files.
    for round in 0..20 {
        let e = Env::new();
        let mut d = e.daemon(300, &[]);
        e.json(&["init", "--vault", e.vault.to_str().unwrap()], false);
        let note = e.vault.join("Notas/esquecida.md");
        let sentinel = format!("SENTINELA{round}ZQX");
        let body = |tag: &str| {
            format!(
                "# Esquecida\n\n{sentinel}\n\n{}",
                unique_words_note(tag, 60_000)
            )
        };
        std::fs::write(&note, body("um")).unwrap();
        e.json(&["vault", "import", e.vault.to_str().unwrap()], false);
        assert!(!e.json(&["search", &sentinel], false)["trechos"]
            .as_array()
            .unwrap()
            .is_empty());
        std::fs::write(&note, body("dois")).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        let o = e.run(&["forget", "Notas/esquecida.md"], true);
        assert!(o.ok, "round {round}: {o:?}");
        // let the watcher settle
        std::thread::sleep(Duration::from_millis(2500));
        assert!(
            e.json(&["search", &sentinel], false)["trechos"]
                .as_array()
                .unwrap()
                .is_empty(),
            "round {round}: the forgotten text came back"
        );
        d.kill().unwrap();
        d.wait().unwrap();
        for f in ["", "-wal"] {
            let p = format!("{}{f}", e.db().display());
            if let Ok(bytes) = std::fs::read(&p) {
                assert!(
                    !bytes
                        .windows(sentinel.len())
                        .any(|w| w == sentinel.as_bytes()),
                    "round {round}: {p} still holds the forgotten text"
                );
            }
        }
    }
}

#[test]
fn a_request_from_kalangod_that_names_no_agent_is_refused() {
    let e = Env::new();
    // the test process plays kalangod: its own cgroup leaf becomes kalangod's unit
    let cg = std::fs::read_to_string("/proc/self/cgroup").unwrap();
    let leaf = cg
        .lines()
        .last()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert!(!leaf.is_empty());
    // (stopped even when an assertion fails, so no service outlives the test)
    struct Stop(Child);
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _d = Stop(e.daemon(30, &[("KALANGO_KNOWD_BROKER_UNIT", &leaf)]));
    // with no agent named it would run as the person: refused
    let o = raw(&e.sock(), r#"{"args":["--json","status"]}"#);
    assert_eq!(o["ok"], false, "{o}");
    assert!(o["err"].as_str().unwrap().contains("agent"), "{o}");
    // naming its agent, it runs within that agent's grant
    let o = raw(&e.sock(), r#"{"args":["--json","central"],"agent":"a1"}"#);
    assert_eq!(o["ok"], true, "{o}");
}
