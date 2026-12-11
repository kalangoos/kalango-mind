//! The client against the real `kalango-knowd` (a subprocess in a private temporary folder: `XDG_RUNTIME_DIR` and
//! `XDG_DATA_HOME` are process-wide, so the service gets its own process and the tests never touch the real home).
//! The vault is the invented corpus of `testes/corpus-cofre`. Build the binaries first:
//! `scripts/cargo-limitado.sh build -p know-daemon -p know-cli` (the tests look next to their own executable, and
//! fail when a binary is missing, was built from another tree, or is older than a source file it is built from).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime};

use crate::api::{self, ApiError};
use crate::daemon::{self, Failure};
use crate::forget::{self, ExportOptions, Phase, Previewed};
use crate::vm::{EngineState, Probe};

pub(crate) fn target_dir() -> PathBuf {
    // target/debug/deps/<test exe> -> target/debug
    let exe = std::env::current_exe().unwrap();
    exe.parent().unwrap().parent().unwrap().to_path_buf()
}

/// The service's binaries and the crate each one is built from.
const BINS: [(&str, &str); 2] = [
    ("kalango-knowd", "know-daemon"),
    ("kalango-mind", "know-cli"),
];

/// How to get binaries the tests can trust.
const BUILD_THEM: &str = "build them from this tree first: `scripts/cargo-limitado.sh build -p know-daemon -p know-cli` \
     (or `cargo build -p know-daemon -p know-cli`; `cargo test --workspace` builds them too)";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// `name` from the target folder, only if it is this tree's current build: it exists, its dep-info
/// (`<name>.d`, written by cargo next to it) names files of every crate it is built from in this tree, and none
/// of those files is newer than the binary. Anything else fails the test, loudly, with how to build them.
pub(crate) fn bin(name: &str) -> PathBuf {
    let krate = BINS
        .iter()
        .find(|(b, _)| *b == name)
        .unwrap_or_else(|| panic!("{name} is not one of the service's binaries"))
        .1;
    built(name, krate, BUILD_THEM)
}

/// [`bin`] for any binary of the workspace: `krate` is the crate it is built from, `how` says how to build it.
pub(crate) fn built(name: &str, krate: &str, how: &str) -> PathBuf {
    let p = target_dir().join(name);
    let built = std::fs::metadata(&p)
        .and_then(|m| m.modified())
        .unwrap_or_else(|_| panic!("{} is not built: {how}", p.display()));
    let d = target_dir().join(format!("{name}.d"));
    let info = std::fs::read_to_string(&d).unwrap_or_else(|_| {
        panic!(
            "{} has no dep-info ({}), so what it was built from is unknown: {how}",
            p.display(),
            d.display()
        )
    });
    let ws = workspace();
    let crates = path_crates(&ws, krate);
    let listed: Vec<(PathBuf, Option<SystemTime>)> = dep_info_files(&info)
        .into_iter()
        .map(|f| {
            let f = if f.is_relative() { ws.join(f) } else { f };
            let f = f.canonicalize().unwrap_or(f);
            let t = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
            (f, t)
        })
        .collect();
    if let Some(why) = stale_reason(built, &listed, &crates) {
        panic!("{} cannot be trusted: {why}; {how}", p.display());
    }
    p
}

/// Why a binary built at `built` is not this tree's current build, or `None`. `listed` are the files its dep-info
/// names, with their modification time (`None`: gone); `crates` the folders of the crates it is built from.
fn stale_reason(
    built: SystemTime,
    listed: &[(PathBuf, Option<SystemTime>)],
    crates: &[PathBuf],
) -> Option<String> {
    if let Some(c) = crates
        .iter()
        .find(|c| !listed.iter().any(|(f, _)| f.starts_with(c)))
    {
        return Some(format!(
            "it was not built from {} (another work tree, or a build older than that crate)",
            c.display()
        ));
    }
    let ours = listed
        .iter()
        .filter(|(f, _)| crates.iter().any(|c| f.starts_with(c)));
    if let Some((f, _)) = ours.clone().find(|(_, t)| t.is_none()) {
        return Some(format!("{} is gone since it was built", f.display()));
    }
    let (newest, t) = ours.max_by_key(|(_, t)| *t)?;
    (t.is_some_and(|t| t > built)).then(|| format!("it is older than {}", newest.display()))
}

/// The files a cargo dep-info file names: `<target>: <file> <file> …`, with spaces in names escaped as `\ `.
fn dep_info_files(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((_, deps)) = line.split_once(": ") else {
            continue;
        };
        let mut cur = String::new();
        let mut chars = deps.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    cur.push(' ');
                    chars.next();
                }
                ' ' => {
                    if !cur.is_empty() {
                        out.push(PathBuf::from(std::mem::take(&mut cur)));
                    }
                }
                _ => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(PathBuf::from(cur));
        }
    }
    out
}

/// The folders of `krate` (under `<workspace>/crates`) and of every crate it depends on by path, read from the
/// Cargo.tomls: `[dependencies]` and `[build-dependencies]` (dev-dependencies are not in a binary) that carry a
/// `path` or name one of the workspace's own crates (`[workspace.dependencies]` with a `path`).
fn path_crates(workspace: &Path, krate: &str) -> Vec<PathBuf> {
    let read =
        |p: &Path| std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let own: Vec<(String, PathBuf)> = manifest_deps(
        &read(&workspace.join("Cargo.toml")),
        "workspace.dependencies",
    )
    .into_iter()
    .filter_map(|(name, path)| Some((name, workspace.join(path?))))
    .collect();
    let mut out: Vec<PathBuf> = Vec::new();
    let mut todo = vec![workspace.join("crates").join(krate)];
    while let Some(dir) = todo.pop() {
        let dir = dir
            .canonicalize()
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        if out.contains(&dir) {
            continue;
        }
        let toml = read(&dir.join("Cargo.toml"));
        for section in ["dependencies", "build-dependencies"] {
            for (name, path) in manifest_deps(&toml, section) {
                match path {
                    Some(p) => todo.push(dir.join(p)),
                    None => {
                        if let Some((_, p)) = own.iter().find(|(n, _)| *n == name) {
                            todo.push(p.clone());
                        }
                    }
                }
            }
        }
        out.push(dir);
    }
    out
}

/// The entries of the TOML table `section` (and of its `[section.<name>]` sub-tables) as (name, `path` if any),
/// in the forms Cargo.toml uses: `name.workspace = true`, `name = { path = "…", … }`, `name = "1"`.
fn manifest_deps(toml: &str, section: &str) -> Vec<(String, Option<String>)> {
    let quoted_path = |s: &str| -> Option<String> {
        let rest = &s[s.find("path")? + 4..];
        let rest = rest
            .trim_start()
            .strip_prefix('=')?
            .trim_start()
            .strip_prefix('"')?;
        Some(rest[..rest.find('"')?].to_owned())
    };
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut current: Option<String> = None;
    let mut sub: Option<String> = None;
    for line in toml.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(h) = line.strip_prefix('[') {
            let h = h.trim_end_matches(']').trim();
            current = Some(h.to_owned());
            sub = h
                .strip_prefix(section)
                .and_then(|r| r.strip_prefix('.'))
                .map(|n| n.trim_matches('"').to_owned());
            if let Some(n) = &sub {
                out.push((n.clone(), None));
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if let Some(n) = &sub {
            // `[dependencies.name]` then `path = "…"`
            if line.starts_with("path") {
                if let Some(p) = quoted_path(line) {
                    if let Some(e) = out.iter_mut().rev().find(|(m, _)| m == n) {
                        e.1 = Some(p);
                    }
                }
            }
            continue;
        }
        if current.as_deref() != Some(section) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let name = key.trim().split('.').next().unwrap_or("").trim_matches('"');
        if !name.is_empty() {
            out.push((name.to_owned(), quoted_path(value)));
        }
    }
    out
}

/// A private temporary world: runtime folder, data folder, and (optionally) a running service.
pub(crate) struct World {
    _dir: tempfile::TempDir,
    pub(crate) run: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) sock: PathBuf,
    knowd: Option<Child>,
}

impl World {
    pub(crate) fn new() -> World {
        // short path: a Unix socket path is limited to ~100 bytes
        let dir = tempfile::Builder::new()
            .prefix("mk")
            .tempdir_in("/tmp")
            .unwrap();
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

    pub(crate) fn cli(&self, args: &[&str]) -> String {
        let out = Command::new(bin("kalango-mind"))
            .args(args)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("XDG_DATA_HOME", &self.data)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub(crate) fn start(&mut self) {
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
            if daemon::request(
                &self.sock,
                &daemon::json_args(&["status"]),
                Duration::from_secs(2),
            )
            .is_ok()
            {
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

pub(crate) fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/corpus-cofre")
}

// ---- the binaries the tests run

#[test]
fn the_service_binaries_here_are_this_trees_current_build() {
    for (b, _) in BINS {
        assert!(bin(b).is_file());
    }
}

#[test]
fn the_service_binaries_are_built_from_these_crates() {
    let ws = workspace();
    let names = |k: &str| -> Vec<String> {
        path_crates(&ws, k)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let knowd = names("know-daemon");
    for c in ["know-daemon", "know-core", "know-store", "know-vault"] {
        assert!(knowd.iter().any(|k| k == c), "{knowd:?}");
    }
    assert!(
        !knowd.iter().any(|k| k == "know-app" || k == "know-cli"),
        "{knowd:?}"
    );
    let cli = names("know-cli");
    assert!(
        cli.iter().any(|k| k == "know-cli") && knowd.iter().all(|c| cli.contains(c)),
        "{cli:?}"
    );
}

#[test]
fn the_manifest_reader_follows_the_forms_cargo_uses() {
    let toml = r#"
[package]
name = "x"
path = "nope"

[dependencies]
a.workspace = true
b = { workspace = true, features = ["path-like"] }
c = { version = "1", path = "../c" } # local
serde = "1"

[dev-dependencies]
d = { path = "../d" }

[dependencies.e]
path = "../e"

[build-dependencies]
f = { path = "../f" }
"#;
    let s = |x: &str| x.to_owned();
    assert_eq!(
        manifest_deps(toml, "dependencies"),
        [
            (s("a"), None),
            (s("b"), None),
            (s("c"), Some(s("../c"))),
            (s("serde"), None),
            (s("e"), Some(s("../e"))),
        ]
    );
    assert_eq!(
        manifest_deps(toml, "build-dependencies"),
        [(s("f"), Some(s("../f")))]
    );
}

#[test]
fn dep_info_names_every_file_with_escaped_spaces() {
    let d = "/t/debug/kalango-knowd: /w/crates/a/src/lib.rs /w/crates/a/my\\ notes.rs /w/crates/b/locales/pt.json\n";
    assert_eq!(
        dep_info_files(d),
        [
            PathBuf::from("/w/crates/a/src/lib.rs"),
            PathBuf::from("/w/crates/a/my notes.rs"),
            PathBuf::from("/w/crates/b/locales/pt.json"),
        ]
    );
}

#[test]
fn a_binary_from_another_tree_or_older_than_a_source_is_refused() {
    let t = |s: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
    let f = |p: &str, s: u64| (PathBuf::from(p), Some(t(s)));
    let crates = [
        PathBuf::from("/w/crates/know-daemon"),
        PathBuf::from("/w/crates/know-core"),
    ];
    let listed = [
        f("/w/crates/know-daemon/src/lib.rs", 10),
        f("/w/crates/know-core/src/lib.rs", 20),
        f("/elsewhere/not-ours.rs", 99),
    ];
    assert_eq!(stale_reason(t(30), &listed, &crates), None);
    // a source changed after the build
    assert!(stale_reason(t(15), &listed, &crates)
        .unwrap()
        .contains("older than /w/crates/know-core/src/lib.rs"));
    // built from another work tree: its dep-info names none of this tree's crates
    let other = [
        f("/v/crates/know-daemon/src/lib.rs", 1),
        f("/v/crates/know-core/src/lib.rs", 1),
    ];
    assert!(stale_reason(t(30), &other, &crates)
        .unwrap()
        .contains("not built from /w/crates/know-daemon"));
    // a crate it depends on now that the build did not have
    assert!(stale_reason(t(30), &listed[..1], &crates)
        .unwrap()
        .contains("not built from /w/crates/know-core"));
    // a source gone since the build
    let gone = [
        listed[0].clone(),
        (PathBuf::from("/w/crates/know-core/src/old.rs"), None),
    ];
    assert!(stale_reason(t(30), &gone, &crates)
        .unwrap()
        .contains("gone"));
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
    assert_eq!(
        EngineState::from_probe(&p),
        EngineState::Ready { empty: true }
    );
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
    let r = daemon::request(
        &w.sock,
        &daemon::json_args(&["status"]),
        Duration::from_millis(300),
    );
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
        Some(
            r#"{"ok":false,"out":"","err":"The database is in use by another process (kalango-knowd or kalango-mind)"}"#,
        ),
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
fn the_first_use_plan_runs_against_the_real_service_and_leaves_the_empty_state() {
    use crate::first_use;
    use crate::vm::EngineState;
    let mut w = World::new();
    w.start();
    // before: the service answers and holds nothing
    assert_eq!(
        EngineState::from_probe(&probe(&w.sock)),
        EngineState::Ready { empty: true }
    );
    // an invented Obsidian vault in the temporary world, and a Memory with two invented items
    let vault = w.data.join("Notas");
    std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
    std::fs::write(
        vault.join("Orla.md"),
        "# Orla\nMarina Duarte mora em Orla, perto de Maré Alta.\n",
    )
    .unwrap();
    let mem_dir = w.data.join("kalango");
    std::fs::create_dir_all(&mem_dir).unwrap();
    std::fs::write(
        mem_dir.join("memoria.json"),
        r#"{"lembrancas":[{"id":1,"texto":"Marina prefere café sem açúcar","criada":1},{"id":2,"texto":"A reunião de Maré Alta é na terça","criada":2}]}"#,
    )
    .unwrap();
    let mem = first_use::memory_info(&mem_dir).unwrap();
    assert_eq!(mem.count, Some(2));
    // the very plan "Começar" sends, the way the worker sends it; the import's report comes back for the toast
    // and the vault page's "Última leitura"
    let report = crate::worker::apply_on(&w.sock, &first_use::plan(&vault, Some(&mem)))
        .unwrap()
        .expect("the import's report");
    assert_eq!(report.import.added, 1, "{report:?}");
    let p = probe(&w.sock).unwrap();
    assert!(
        p.stats.vaults >= 1 && p.stats.documents >= 1,
        "{:?}",
        p.stats
    );
    assert_eq!(
        EngineState::from_probe(&Ok(p)),
        EngineState::Ready { empty: false }
    );
}

/// Every byte the database keeps on disk (the file, the WAL and the shared memory), to look for a forgotten phrase.
fn database_bytes(w: &World) -> Vec<u8> {
    let st = api::status(&w.sock).unwrap();
    let mut all = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        if let Ok(b) = std::fs::read(format!("{}{suffix}", st.db)) {
            all.extend(b);
        }
    }
    all
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

const PHRASE: &str = "Trabalhou no projeto Farol";
const NOTE: &str = "cofre/Pessoas/Bruno Siqueira.md";

#[test]
fn forgetting_a_note_for_real_erases_the_phrase() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&["vault", "import", corpus().to_str().unwrap()]);
    w.start();
    assert!(
        contains(&database_bytes(&w), PHRASE),
        "the phrase should be indexed before"
    );

    // the preview shows the cascade and removes nothing
    let preview = api::forget_preview(&w.sock, NOTE).unwrap();
    let previewed = Previewed::new(NOTE.into(), &preview);
    assert!(!previewed.cascade.is_empty(), "{preview:?}");
    assert!(previewed
        .cascade
        .rows
        .iter()
        .any(|r| r.kind == forget::NodeKind::Document));
    assert!(
        contains(&database_bytes(&w), PHRASE),
        "a preview must not touch the data"
    );

    // the person's click: only a previewed target can be confirmed
    let done = api::forget_confirm(&w.sock, &previewed).unwrap();
    assert!(done.database.documents >= 1, "{done:?}");
    assert!(!done.removed_text().is_empty());
    let phase = forget::after_confirm(previewed, Ok(done));
    assert!(matches!(phase, Phase::Forgotten { .. }));

    // gone from the search and from the bytes of the database
    let found = w.cli(&["--json", "search", "Farol"]);
    assert!(!found.contains(PHRASE), "{found}");
    assert!(
        !contains(&database_bytes(&w), PHRASE),
        "the phrase is still in the database bytes"
    );
    // a second preview of the same note finds nothing to resolve: the service says so, the screen shows it
    match api::forget_preview(&w.sock, NOTE) {
        Err(ApiError::Service(m)) => assert!(!m.is_empty()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn forgetting_an_unknown_target_is_the_services_error_not_a_success() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.start();
    let r = api::forget_preview(&w.sock, "nada/disso.md");
    assert!(matches!(r, Err(ApiError::Service(_))), "{r:?}");
    let phase = forget::after_preview("nada/disso.md", r);
    assert!(matches!(phase, Phase::Failed { .. }));
    assert!(!forget::can_confirm(&phase));
}

#[test]
fn the_export_runs_with_the_default_switches_and_with_a_json_file() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&[
        "vault",
        "import",
        corpus().to_str().unwrap(),
        "--mode",
        "pasta_kalango",
    ]);
    w.start();
    // markdown into Kalango/ of the vault, the defaults leave out tainted and sensitive items
    let done = api::export(&w.sock, &ExportOptions::default()).unwrap();
    assert_eq!(done.refused.len(), 0, "{done:?}");
    // json to a file of the person's choice
    let file = w.data.join("saida.json");
    let opts = ExportOptions {
        format: forget::ExportFormat::Json,
        json_file: Some(file.clone()),
        ..ExportOptions::default()
    };
    api::export(&w.sock, &opts).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok());
}

// ---- Explorador: search and show against the real service (invented corpus)

pub(crate) fn imported_world() -> World {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&["vault", "import", corpus().to_str().unwrap()]);
    w.start();
    w
}

#[test]
fn the_search_finds_an_entity_and_notes_and_the_rows_are_openable() {
    let w = imported_world();
    let answer = api::search(&w.sock, "Farol", crate::explore::SEARCH_LIMIT).unwrap();
    let rows = crate::explore::rows(&answer);
    assert!(
        rows.iter()
            .any(|r| r.kind == crate::explore::RowKind::Entity && r.title == "Farol"),
        "{rows:?}"
    );
    assert!(rows
        .iter()
        .any(|r| r.kind == crate::explore::RowKind::Note && r.snippet.is_some()));
    // every row that has a target can be opened by `show`, and the node says what it is
    for r in rows.iter().filter(|r| r.target.is_some()) {
        let n = api::show(&w.sock, r.target.as_ref().unwrap()).unwrap();
        assert!(!n.title.is_empty(), "{r:?}");
    }
}

#[test]
fn the_graph_reads_the_neighbourhood_the_service_walks() {
    let w = imported_world();
    let answer = api::search(&w.sock, "Farol", crate::explore::SEARCH_LIMIT).unwrap();
    let rows = crate::explore::rows(&answer);
    let farol = rows
        .iter()
        .find(|r| r.kind == crate::explore::RowKind::Entity && r.title == "Farol")
        .and_then(|r| r.target.clone())
        .expect("the corpus has the entity Farol");
    let hood = api::neighbors(&w.sock, &farol, 2, 50, 0).unwrap();
    assert_eq!(hood.start.len(), 1, "{hood:?}");
    assert_eq!(hood.hops, 2);
    assert!(hood.nodes.len() > 1 && !hood.edges.is_empty(), "{hood:?}");
    assert!(hood.graph_total >= hood.nodes.len() as u64);
    let g = crate::graph_model::Graph::new(hood.clone());
    assert_eq!(g.focus.len(), 1);
    assert_eq!(g.nodes[g.focus[0]].name, "Farol");
    assert_eq!(g.nodes[g.focus[0]].hop, 0);
    // every edge the screen keeps has both ends on screen, and every node but the focus is reached
    assert_eq!(g.edges.len(), hood.edges.len());
    assert!(g.nodes.iter().skip(1).all(|n| n.hop >= 1));
    // "Estado" goes to the walk: only edges in those states come, and the start is there even with none
    for (word, state) in [
        ("fact", crate::explore::Status::Fact),
        ("hypothesis", crate::explore::Status::Hypothesis),
    ] {
        let h = api::neighbors_in(&w.sock, &farol, 2, 50, 0, &[word.to_owned()]).unwrap();
        assert_eq!(h.start.len(), 1);
        assert!(h.edges.iter().all(|e| e.state == state), "{word}: {h:?}");
    }
    assert!(
        !api::neighbors_in(&w.sock, &farol, 2, 50, 0, &["fact".to_owned()])
            .unwrap()
            .edges
            .is_empty()
    );
    // a note path and an assertion start the walk too; the assertion from both of its ends
    let note = rows
        .iter()
        .find(|r| r.kind == crate::explore::RowKind::Note)
        .and_then(|r| r.target.clone())
        .unwrap();
    assert!(!api::neighbors(&w.sock, &note, 1, 10, 0)
        .unwrap()
        .start
        .is_empty());
    let node = api::show(&w.sock, &farol).unwrap();
    let (asr, by_fact) = node
        .assertions
        .iter()
        .find_map(|a| {
            let h = api::neighbors(&w.sock, &a.id, 1, 30, 0).ok()?;
            (h.start.len() == 2).then(|| (a.id.clone(), h))
        })
        .expect("Farol has an assertion about another entity");
    assert!(by_fact.edges.iter().any(|e| e.id == asr), "{by_fact:?}");
    // an unknown target is the service's error, never an empty graph
    assert!(matches!(
        api::neighbors(&w.sock, "ent-nobody", 1, 10, 0),
        Err(crate::api::ApiError::Service(_))
    ));
}

#[test]
fn the_filters_narrow_the_search_for_real_and_the_offset_pages() {
    use crate::explore::{Facet, Filters, Recorded};
    let w = imported_world();
    let today = crate::explore::today();
    let find = |q: &str, f: &Filters| api::search_with(&w.sock, q, 50, 0, &f.args(today)).unwrap();
    // every word the menus offer is one the service takes (it answers an unknown word with an error)
    for facet in Facet::ALL {
        let all = vec![facet.switch().to_owned(), facet.words().join(",")];
        let a = api::search_with(&w.sock, "Farol", 5, 0, &all);
        assert!(a.is_ok(), "{facet:?}: {a:?}");
    }
    let plain = find("Farol", &Filters::default());
    assert!(plain.total.unwrap_or(0) >= 3, "{plain:?}");
    assert_eq!(
        plain.total,
        Some(plain.total_entities.unwrap() + plain.total_snippets.unwrap())
    );
    // only outside content: the person's own notes about Farol are gone, the web clipping is found
    let mut web = Filters::default();
    for s in Facet::Source.words() {
        if *s != "external:web" {
            assert!(web.set(Facet::Source, s, false));
        }
    }
    assert_eq!(find("Farol", &web).total, Some(0));
    let clip = find("atalhos", &web);
    assert_eq!(clip.total, Some(1));
    assert!(clip.snippets.iter().all(|s| s.provenance == "external:web"));
    // a state nobody reached narrows everything out; the state the corpus has keeps it all
    let mut confirmed = Filters::default();
    for s in ["record", "hypothesis", "fact"] {
        confirmed.set(Facet::State, s, false);
    }
    assert_eq!(find("Farol", &confirmed).total, Some(0));
    let mut facts = Filters::default();
    for s in ["record", "hypothesis", "confirmed"] {
        facts.set(Facet::State, s, false);
    }
    assert_eq!(find("Farol", &facts).total, plain.total);
    // a kind the corpus has no notes of
    let mut generated = Filters::default();
    for k in Facet::Kind.words() {
        if *k != "gerada" {
            generated.set(Facet::Kind, k, false);
        }
    }
    assert!(find("Farol", &generated).total < plain.total);
    // everything was indexed now: the last 7 days keep it, "over 12 months ago" has nothing
    let mut recent = Filters::default();
    recent.set_recorded(Recorded::Days7);
    assert_eq!(find("Farol", &recent).total, plain.total);
    recent.set_recorded(Recorded::Older);
    assert_eq!(find("Farol", &recent).total, Some(0));

    // paging: two at a time, every page new, until the totals are reached
    let first = api::search_with(&w.sock, "projeto", 2, 0, &[]).unwrap();
    let total = first.total.unwrap() as usize;
    assert!(total > 4, "{first:?}");
    assert!(first.has_more());
    let mut all = first.clone();
    let mut pages = 1;
    while all.has_more() {
        let page = api::search_with(&w.sock, "projeto", 2, all.next_offset(), &[]).unwrap();
        assert_eq!(page.offset, all.next_offset());
        for s in &page.snippets {
            assert!(
                !first.snippets.iter().any(|f| f.unit_id == s.unit_id),
                "page at {} repeats unit {}",
                page.offset,
                s.unit_id
            );
        }
        all.append(page);
        pages += 1;
        assert!(pages < 50, "the pages never end");
    }
    assert_eq!(all.loaded(), total);
    let rows = crate::explore::rows(&all);
    let phase = crate::explore::SearchPhase::from_answer("projeto", Ok(all));
    assert!(matches!(
        phase,
        crate::explore::SearchPhase::Done { more: false, .. }
    ));
    assert!(!rows.is_empty());
}

#[test]
fn an_empty_search_and_a_word_nobody_has_are_empty_not_errors() {
    let w = imported_world();
    assert!(crate::explore::rows(&api::search(&w.sock, "", 20).unwrap()).is_empty());
    let none = api::search(&w.sock, "zzqxwv", 20).unwrap();
    assert!(crate::explore::rows(&none).is_empty());
    let phase = crate::explore::SearchPhase::from_answer("zzqxwv", Ok(none));
    assert!(crate::explore::results_empty_text(&phase).is_some());
}

#[test]
fn a_text_that_starts_with_a_dash_is_a_search_not_a_switch() {
    let w = imported_world();
    assert!(api::search(&w.sock, "-x", 5).is_ok());
    assert!(api::search(&w.sock, "--help", 5).is_ok());
}

#[test]
fn an_entity_shows_its_assertions_and_an_assertion_shows_its_state_and_evidence() {
    let w = imported_world();
    let answer = api::search(&w.sock, "Farol", 20).unwrap();
    let ent = answer
        .entities
        .iter()
        .find(|e| e.name == "Farol")
        .expect("entity Farol");
    let node = api::show(&w.sock, &ent.entity_id).unwrap();
    assert_eq!(node.kind, crate::explore::NodeKind::Entity);
    assert!(!node.assertions.is_empty());
    let first = &node.assertions[0];
    assert_eq!(first.status, crate::explore::Status::Fact);
    let asr = api::show(&w.sock, &first.id).unwrap();
    assert_eq!(asr.kind, crate::explore::NodeKind::Assertion);
    let a = asr.assertion.as_ref().unwrap();
    assert!(a.confidence > 0.0 && a.confidence <= 1.0);
    assert!(!a.evidence.is_empty());
    // a fact with direct evidence is not "confirmed": only a person's action creates that state
    assert_ne!(a.status, crate::explore::Status::Confirmed);
}

#[test]
fn outside_content_is_marked_in_the_search_and_in_the_node() {
    let w = imported_world();
    let answer = api::search(&w.sock, "atalhos", 20).unwrap();
    let rows = crate::explore::rows(&answer);
    let web = rows.iter().find(|r| r.tainted()).expect("a tainted row");
    assert!(web.taint.iter().any(|k| k == "web"));
    let node = api::show(&w.sock, web.target.as_ref().unwrap()).unwrap();
    assert!(node.tainted());
    assert!(node.taint_kinds().iter().any(|k| k == "web"));
    // the inspector's actions never include a confirmation for it
    assert_eq!(
        crate::explore::actions(&node),
        vec![
            crate::explore::Action::OpenDetail,
            crate::explore::Action::Forget
        ]
    );
}

#[test]
fn the_target_the_inspector_hands_to_forget_is_one_the_forget_screen_accepts() {
    let w = imported_world();
    let answer = api::search(&w.sock, "Farol", 20).unwrap();
    let rows = crate::explore::rows(&answer);
    for r in rows.iter().filter_map(|r| r.target.as_ref()).take(3) {
        let preview = api::forget_preview(&w.sock, r).unwrap();
        assert!(
            !Previewed::new(r.clone(), &preview).cascade.is_empty(),
            "{r}"
        );
    }
    // a preview removes nothing
    assert!(!api::search(&w.sock, "Farol", 20)
        .unwrap()
        .snippets
        .is_empty());
}

#[test]
fn an_unknown_target_is_the_services_error() {
    let w = imported_world();
    match api::show(&w.sock, "ent-inexistente") {
        Err(ApiError::Service(m)) => assert!(!m.is_empty()),
        other => panic!("{other:?}"),
    }
}

// ---- the queue, the protected click and the quarantine (trilha S), against the real service

/// `remember` typed by the person (or pasted): returns the review id the service created.
fn remember(w: &World, text: &str, pasted: bool) -> String {
    let mut args = vec![
        "--json",
        "remember",
        text,
        "--about",
        "Marina Duarte",
        "--kind",
        "pessoa",
    ];
    if pasted {
        args.push("--pasted");
    }
    let out = w.cli(&args);
    let v: serde_json::Value =
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(
        v["confirmado"], false,
        "nothing a caller says confirms: {v}"
    );
    v["revisao"]
        .as_str()
        .unwrap_or_else(|| panic!("no review: {v}"))
        .to_owned()
}

fn queued(w: &World, review: &str) -> Option<crate::queue::ReviewRow> {
    crate::queue::pending(&w.sock, 0)
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r.item.id == review)
}

fn token_file(w: &World, review: &str) -> PathBuf {
    w.run
        .join("kalango")
        .join("mind-confirm")
        .join(format!("{review}.token"))
}

fn fresh() -> World {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.start();
    w
}

#[test]
fn a_typed_fact_waits_in_the_queue_and_the_click_confirms_it_with_its_key() {
    use crate::explore::Status;
    let w = fresh();
    let review = remember(&w, "Marina prefere relatórios em PDF", false);
    let row = queued(&w, &review).expect("the request waits in the queue");
    assert_eq!(row.item.kind, "fato");
    assert!(row.item.can_confirm && row.item.has_token, "{:?}", row.item);
    assert_eq!(
        crate::queue::row_title(&row),
        "Marina prefere relatórios em PDF"
    );
    let d = crate::queue::review(&w.sock, &review).unwrap();
    assert_eq!(crate::queue::decisions(&d.item).approve, Ok(()));
    let fact = d.fact.clone().expect("the fact rides along");
    assert_ne!(fact.status, Status::Confirmed, "pending is not confirmed");
    assert!(
        fact.can_confirm && fact.review.as_deref() == Some(review.as_str()),
        "{fact:?}"
    );
    assert!(token_file(&w, &review).is_file());

    let id = crate::confirm::approve(&w.sock, &review).unwrap();
    assert_eq!(id, fact.id);
    // confirmed by a person, the key burnt, the item out of the queue, and the Explorer shows it confirmed
    let a = api::show(&w.sock, &fact.id).unwrap().assertion.unwrap();
    assert_eq!(a.status, Status::Confirmed);
    assert!(a.confirmed_at.is_some(), "{a:?}");
    assert!(!a.can_confirm);
    assert!(
        !token_file(&w, &review).exists(),
        "the service burns the key"
    );
    assert!(queued(&w, &review).is_none());
    let found = api::search(&w.sock, "Marina", 20).unwrap();
    let ent = found
        .entities
        .iter()
        .find(|e| e.name == "Marina Duarte")
        .expect("the Explorer finds it");
    let node = api::show(&w.sock, &ent.entity_id).unwrap();
    assert!(
        node.assertions
            .iter()
            .any(|x| x.id == fact.id && x.status == Status::Confirmed),
        "{node:?}"
    );
    // the same click again confirms nothing
    assert!(crate::confirm::approve(&w.sock, &review).is_err());
}

#[test]
fn a_lost_key_is_issued_again_and_only_then_the_click_confirms() {
    use crate::confirm::Refusal;
    let w = fresh();
    let review = remember(&w, "A reunião de Maré Alta é na terça", false);
    // a restart empties the runtime folder
    std::fs::remove_file(token_file(&w, &review)).unwrap();
    assert_eq!(
        crate::confirm::approve(&w.sock, &review),
        Err(Refusal::NoToken)
    );
    assert!(queued(&w, &review).is_some(), "nothing was confirmed");
    crate::queue::reissue(&w.sock, &review).unwrap();
    assert!(token_file(&w, &review).is_file());
    assert!(crate::confirm::approve(&w.sock, &review).is_ok());
    assert!(queued(&w, &review).is_none());
}

#[test]
fn a_window_among_the_agents_never_approves_even_with_the_key_there() {
    use crate::confirm::{GateFacts, Refusal};
    let w = fresh();
    let review = remember(&w, "Tiago Ramos conhece Marina Duarte", false);
    let facts = GateFacts::of(&crate::queue::review(&w.sock, &review).unwrap());
    assert!(facts.service_allows && facts.taint.is_empty(), "{facts:?}");
    let agent = "0::/user.slice/user-1000.slice/user@1000.service/kalango.slice/kalango-agentes.slice/run-a1.scope\n";
    assert_eq!(
        crate::confirm::approve_as(&w.sock, &review, &facts, Some(agent)),
        Err(Refusal::AgentSlice)
    );
    assert_eq!(
        crate::confirm::approve_as(&w.sock, &review, &facts, None),
        Err(Refusal::AgentSlice),
        "unreadable: closed"
    );
    assert!(
        token_file(&w, &review).is_file(),
        "the key was not even read"
    );
    assert!(
        queued(&w, &review).unwrap().item.can_confirm,
        "still pending"
    );
}

#[test]
fn a_pasted_fact_has_no_key_is_never_confirmed_and_can_be_rejected() {
    use crate::confirm::Refusal;
    use crate::explore::Status;
    use std::os::unix::fs::PermissionsExt;
    let w = fresh();
    let review = remember(&w, "Orla publica o guia na sexta", true);
    let row = queued(&w, &review).expect("pasted text waits in the queue");
    assert!(
        !row.item.can_confirm && !row.item.has_token,
        "{:?}",
        row.item
    );
    assert!(
        !row.item.taint.is_empty(),
        "pasted text is outside content: {:?}",
        row.item
    );
    let refused = crate::queue::decisions(&row.item).approve.unwrap_err();
    assert_eq!(
        crate::confirm::approve(&w.sock, &review),
        Err(Refusal::Gate(refused.clone())),
        "the window refuses it by the item's own facts"
    );
    // a key planted in the folder is never read nor sent: the window asks the service about the item (through a
    // stand-in that writes down every line and passes it on), and stops there
    let key = "f".repeat(64);
    let dir = w.run.join("kalango").join("mind-confirm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(token_file(&w, &review), &key).unwrap();
    std::fs::set_permissions(
        token_file(&w, &review),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let relay = w.run.join("kalango").join("relay.sock");
    let heard =
        crate::confirm::witness::recorder(&relay, crate::confirm::witness::forward(w.sock.clone()));
    let watch = crate::confirm::witness::Watch::new(&dir);
    assert_eq!(
        crate::confirm::approve(&relay, &review),
        Err(Refusal::Gate(refused))
    );
    assert!(!watch.touched(), "the key was not read");
    {
        let heard = heard.lock().unwrap();
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert!(heard[0].contains("\"review\""), "{heard:?}");
        assert!(
            !heard
                .iter()
                .any(|l| l.contains("confirmar") || l.contains(&key)),
            "the service never saw a confirmation: {heard:?}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(token_file(&w, &review)).unwrap(),
        key
    );
    // and the service, asked directly with that key, confirms nothing: it checks the hash it recorded (none here)
    let direct = daemon::request(
        &w.sock,
        &daemon::json_args(&["confirmar", "--token", &key, "--", &review]),
        daemon::timeout(),
    )
    .unwrap();
    assert!(!direct.ok, "{direct:?}");
    let asr = row.fact.as_ref().expect("the fact rides along").id.clone();
    crate::queue::reject(&w.sock, &review).unwrap();
    assert!(queued(&w, &review).is_none());
    let a = api::show(&w.sock, &asr).unwrap().assertion.unwrap();
    assert_ne!(a.status, Status::Confirmed);
    assert!(a.review.is_none() && !a.can_confirm, "{a:?}");
    // what the decision bar promises: rejected, it leaves what holds today and stays in the history
    assert!(!a.versions.is_empty(), "the history keeps it: {a:?}");
    assert!(
        !a.versions.iter().any(crate::fact_view::holds_today),
        "nothing about it holds today: {:?}",
        a.versions
    );
    assert!(
        crate::queue::reject(&w.sock, &review).is_err(),
        "decided once"
    );
}

#[test]
fn the_quarantine_lists_the_held_order_and_erases_it() {
    let w = imported_world();
    let page = crate::queue::quarantine(&w.sock).unwrap();
    assert!(page.total >= 1, "{page:?}");
    let held = page
        .items
        .iter()
        .find(|h| h.reason == "ordem_escondida")
        .expect("the corpus hides an order");
    assert!(
        !held.excerpt.is_empty() && held.sha256.len() == 64,
        "{held:?}"
    );
    assert_eq!(crate::queue::held_title(&held.reason), "Hidden order");
    let before = api::stats(&w.sock).unwrap().quarantine;
    crate::queue::drop_held(&w.sock, &held.id).unwrap();
    let after = crate::queue::quarantine(&w.sock).unwrap();
    assert!(after.items.iter().all(|h| h.id != held.id));
    assert_eq!(api::stats(&w.sock).unwrap().quarantine, before - 1);
    assert!(
        crate::queue::drop_held(&w.sock, &held.id).is_err(),
        "erased once"
    );
    // the vault's own reviews (links, provenance, ...) are listed too, and none can be approved with a key
    let q = crate::queue::pending(&w.sock, 0).unwrap();
    assert!(q.total >= 1 && !q.rows.is_empty(), "{q:?}");
    assert!(q
        .rows
        .iter()
        .all(|r| crate::queue::decisions(&r.item).approve.is_err()));
}

/// Every file of a folder, by path and bytes (what "nothing changes in your notes" is checked against).
fn folder_digest(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((p.clone(), std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn rejecting_an_item_that_is_not_a_fact_only_closes_the_request() {
    let w = imported_world();
    let q = crate::queue::pending(&w.sock, 0).unwrap();
    let item = q
        .rows
        .iter()
        .map(|r| r.item.clone())
        .find(|i| i.kind != "fato" && i.kind != "expirada")
        .expect("the corpus brings reviews of the vault that are not facts");
    // what the queue tells the person before she rejects it
    assert_eq!(
        crate::queue::reject_note(&item.kind),
        if item.kind == "quarentena" {
            "Rejecting keeps the excerpt held: it does not become a fact and the request leaves the queue."
        } else {
            "Rejecting only closes the request: nothing changes in your notes or your facts."
        }
    );
    let notes = folder_digest(&corpus());
    let before = api::stats(&w.sock).unwrap();
    crate::queue::reject(&w.sock, &item.id).unwrap();
    let after = api::stats(&w.sock).unwrap();
    // the request left the queue ...
    assert_eq!(after.reviews_pending, before.reviews_pending - 1);
    let q = crate::queue::pending(&w.sock, 0).unwrap();
    assert!(q.rows.iter().all(|r| r.item.id != item.id));
    // ... and nothing else moved: the facts, what is held in quarantine, the notes read and the notes on disk
    assert_eq!(
        (
            after.facts,
            after.assertions,
            after.confirmed,
            after.hypotheses
        ),
        (
            before.facts,
            before.assertions,
            before.confirmed,
            before.hypotheses
        )
    );
    assert_eq!(
        (after.quarantine, after.documents, after.units),
        (before.quarantine, before.documents, before.units)
    );
    assert!(folder_digest(&corpus()) == notes, "a note changed on disk");
}

#[test]
fn show_carries_the_validity_the_versions_the_account_and_the_evidence() {
    let w = imported_world();
    let found = api::search(&w.sock, "Farol", 20).unwrap();
    assert!(found.total.is_some(), "the service counts the matches");
    let mut fact = None;
    'outer: for e in &found.entities {
        for x in api::show(&w.sock, &e.entity_id).unwrap().assertions {
            let a = api::show(&w.sock, &x.id).unwrap().assertion.unwrap();
            if !a.evidence_detail.is_empty() {
                fact = Some(a);
                break 'outer;
            }
        }
    }
    let a = fact.expect("an assertion with evidence in the corpus");
    let e = &a.evidence_detail[0];
    assert!(
        !e.reference.is_empty() && !e.provenance.is_empty() && !e.captured_at.is_empty(),
        "{e:?}"
    );
    assert!(
        a.validity
            .as_ref()
            .and_then(|v| v.record_from.as_ref())
            .is_some(),
        "{a:?}"
    );
    let acc = a.account.as_ref().expect("account");
    assert!(
        acc.matches,
        "the account recomputes the stored number: {acc:?}"
    );
    // the app shows the formula and the kind of source in words, never the service's own text or id
    assert_ne!(
        crate::explore::formula_text(&acc.formula),
        crate::explore::shown(&acc.formula),
        "the app no longer knows the service's formula word for word: {}",
        acc.formula
    );
    assert!(
        crate::explore::source_kind_label(&e.source_kind).is_some(),
        "{e:?}"
    );
    assert!(!acc.sources.is_empty());
    // the timeline lays it out without guessing
    let now = crate::dates::epoch("2026-12-10T00:00:00Z").unwrap();
    let l = crate::fact_view::lanes(&a, now);
    assert_eq!(l.record.len(), a.versions.len());
}

// ---- the queue's tabs: each tab is the service's own list of its kinds (`reviews --kind`), counted by the service

#[test]
fn each_tab_lists_its_kinds_from_the_service_page_by_page_and_the_counts_match() {
    use crate::queue::{self, Tab};
    let w = imported_world();
    // two typed facts beside the vault's own reviews (conflict copies, links, provenance, quarantine)
    let typed = [
        remember(&w, "Marina prefere relatórios em PDF", false),
        remember(&w, "Tiago revisa os textos da Orla", false),
    ];
    let all = queue::pending(&w.sock, 0).unwrap();
    assert_eq!(all.rows.len() as u64, all.total, "one page holds the world");
    let kinds: Vec<&str> = all.rows.iter().map(|r| r.item.kind.as_str()).collect();
    assert!(
        kinds.contains(&"fato") && kinds.iter().any(|k| Tab::Vault.holds(k)),
        "two kinds at least: {kinds:?}"
    );
    let counts = queue::tab_counts(&w.sock).unwrap();
    assert_eq!(counts.get(Tab::All), Some(all.total));
    for t in Tab::ALL {
        // two at a time, so a tab of several kinds pages across them
        let mut cursors = t.start();
        let mut listed: Vec<queue::ReviewItem> = Vec::new();
        for _ in 0..50 {
            let p = queue::page_after(&w.sock, t, &cursors, 2).unwrap();
            assert_eq!((p.tab, p.offset), (t, listed.len()));
            assert_eq!(Some(p.total), counts.get(t), "{t:?}");
            assert!(p.rows.len() <= 2);
            let empty = p.rows.is_empty();
            listed.extend(p.rows.into_iter().map(|r| r.item));
            cursors = p.cursors;
            if empty || cursors.iter().all(queue::Cursor::done) {
                break;
            }
        }
        let mut got: Vec<&str> = listed.iter().map(|i| i.id.as_str()).collect();
        let mut expected: Vec<&str> = all
            .rows
            .iter()
            .filter(|r| t.holds(&r.item.kind))
            .map(|r| r.item.id.as_str())
            .collect();
        assert_eq!(counts.get(t), Some(expected.len() as u64), "{t:?}");
        assert!(listed.iter().all(|i| t.holds(&i.kind)), "{t:?}: {listed:?}");
        assert!(
            listed
                .windows(2)
                .all(|p| p[0].created_at <= p[1].created_at),
            "oldest first: {listed:?}"
        );
        // the same items "All" has of these kinds, each once (none skipped or repeated across the pages)
        got.sort_unstable();
        expected.sort_unstable();
        assert_eq!(got, expected, "{t:?}");
    }
    assert_eq!(counts.get(Tab::Facts), Some(2));
    assert!(counts.get(Tab::Vault).unwrap() >= 2, "{counts:?}");
    // the facts tab carries each typed fact with its assertion
    let facts = queue::tab_page(&w.sock, Tab::Facts, &Tab::Facts.start()).unwrap();
    for id in &typed {
        assert!(
            facts
                .rows
                .iter()
                .any(|r| &r.item.id == id && r.fact.is_some()),
            "{id}: {facts:?}"
        );
    }
}

// ---- the vault's conflicts: the conflict copies and the git merge markers the import put in the review queue

#[test]
fn the_vault_counts_and_lists_its_conflict_copies_and_merge_markers_from_the_queue() {
    use crate::queue::Tab;
    use crate::vault_view;
    let mut w = World::new();
    let vault = w.data.join("conflitos");
    let write = |rel: &str, text: &str| {
        let p = vault.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write("Trabalho/Orla.md", "# Orla\n\nEntrega: 12/12\n");
    write(
        "Trabalho/Orla.sync-conflict-20261124-101200-ABCDEFG.md",
        "# Orla\n\nEntrega: 12/12 (textos até 10/12)\n",
    );
    write(
        "Casa/Mudança.md",
        "# Mudança\n\n<<<<<<< HEAD\nCaixas: 12\n=======\nCaixas: 14\n>>>>>>> outra\n",
    );
    // two notes of one name make an ambiguous link: a vault review that is not a conflict
    write("A/Feira.md", "# Feira\n");
    write("B/Feira.md", "# Feira\n");
    write("Casa/Lista.md", "# Lista\n\nVer [[Feira]].\n");
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&["vault", "import", vault.to_str().unwrap()]);
    w.start();

    // the queue holds a vault review that is not a conflict: the filter by reason is the app's
    let other: serde_json::Value = crate::service::call_json(
        &w.sock,
        &["reviews", "--kind", "cofre", "--state", "pendente"],
        daemon::timeout(),
    )
    .unwrap();
    let reasons: Vec<&str> = other["revisoes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["motivo"].as_str())
        .collect();
    assert!(
        reasons.contains(&"links_ambiguos") && reasons.contains(&"marcadores_de_merge"),
        "{reasons:?}"
    );

    let c = vault_view::conflicts(&w.sock).unwrap();
    assert!(c.complete);
    assert_eq!(c.total, 2, "{c:?}");
    let mut refs: Vec<(&str, &str, &str)> = c
        .items
        .iter()
        .map(|i| (i.kind.as_str(), i.reason.as_str(), i.reference.as_str()))
        .collect();
    refs.sort_unstable();
    assert_eq!(
        refs,
        [
            ("cofre", "marcadores_de_merge", "doc:Casa/Mudança.md"),
            (
                "conflito",
                "copia_de_conflito",
                "doc:Trabalho/Orla.sync-conflict-20261124-101200-ABCDEFG.md"
            ),
        ]
    );
    // each row names its note and the queue's tab that lists it, and the queue opens that very item
    let rows = vault_view::conflict_rows(&c, 10);
    for r in &rows {
        let page = crate::queue::tab_page(&w.sock, r.tab, &r.tab.start()).unwrap();
        assert!(
            page.rows.iter().any(|x| x.item.id == r.id),
            "{r:?} is in its tab"
        );
        assert_eq!(crate::queue::review(&w.sock, &r.id).unwrap().item.id, r.id);
    }
    let copy = rows.iter().find(|r| r.tab == Tab::Conflicts).unwrap();
    assert_eq!(
        copy.title,
        "Trabalho/Orla.sync-conflict-20261124-101200-ABCDEFG.md"
    );
    assert!(rows
        .iter()
        .any(|r| r.tab == Tab::Vault && r.title == "Casa/Mudança.md"));

    // the screen's numbers are the service's
    let m = vault_view::Model {
        stats: Some(crate::service::stats(&w.sock).unwrap()),
        conflicts: Some(Ok(c)),
        ..vault_view::Model::default()
    };
    assert_eq!(vault_view::tiles(&m)[2].value, "2");
    assert!(vault_view::short_line(&m).ends_with("2 conflicts"));
}

// ---- "Ligar o motor": the window starts the real engine

fn launch(w: &World, bin: Option<PathBuf>) -> daemon::Launch {
    daemon::Launch {
        root: false,
        runtime: Some(w.run.clone()),
        data: Some(w.data.clone().into_os_string()),
        bin,
        log: Some(w.run.join("knowd.log")),
    }
}

/// Stops an engine this test started, by its own pid (it runs detached from the test), and waits, at most 5 s,
/// until its socket no longer answers.
fn stop_engine(sock: &Path, pid: u32) {
    let pid = rustix::process::Pid::from_raw(pid as i32).expect("a real pid");
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    for _ in 0..50 {
        if api::status(sock).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the engine did not stop");
}

#[test]
fn starting_the_engine_runs_the_real_service_until_its_socket_answers() {
    let w = World::new();
    assert!(api::status(&w.sock).is_err(), "nothing listens before");
    daemon::start_with(&launch(&w, Some(bin("kalango-knowd")))).unwrap();
    // it answers at once, and it is another process of this user, not this test
    let st = api::status(&w.sock).unwrap();
    assert_ne!(st.pid, std::process::id());
    assert!(probe(&w.sock).is_ok());
    stop_engine(&w.sock, st.pid);
}

#[test]
fn the_engine_is_not_started_as_root_without_a_runtime_folder_or_without_its_program() {
    let w = World::new();
    let as_root = daemon::Launch {
        root: true,
        ..launch(&w, Some(bin("kalango-knowd")))
    };
    assert!(daemon::start_with(&as_root).unwrap_err().contains("root"));
    let no_runtime = daemon::Launch {
        runtime: None,
        ..launch(&w, Some(bin("kalango-knowd")))
    };
    assert!(daemon::start_with(&no_runtime)
        .unwrap_err()
        .contains("XDG_RUNTIME_DIR"));
    assert!(daemon::start_with(&launch(&w, None))
        .unwrap_err()
        .contains("not found"));
    // a program that exits at once is said so, not waited for
    let e = daemon::start_with(&launch(&w, Some(PathBuf::from("/bin/false")))).unwrap_err();
    assert!(e.contains("exited right away"), "{e}");
    // none of these left anything listening
    assert!(api::status(&w.sock).is_err());
}
