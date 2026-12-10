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
use crate::forget::{self, ExportOptions, Phase, Previewed};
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

    fn cli(&self, args: &[&str]) -> String {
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
    // the very plan "Começar" sends, step by step, through the socket
    for step in first_use::plan(&vault, Some(&mem)) {
        let a = daemon::request(&w.sock, &step, daemon::LONG).unwrap();
        assert!(a.ok, "{step:?}: {}", a.err);
    }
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

fn imported_world() -> World {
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
    use crate::confirm::Refusal;
    let w = fresh();
    let review = remember(&w, "Tiago Ramos conhece Marina Duarte", false);
    let agent = "0::/user.slice/user-1000.slice/user@1000.service/kalango.slice/kalango-agentes.slice/run-a1.scope\n";
    assert_eq!(
        crate::confirm::approve_as(&w.sock, &review, Some(agent)),
        Err(Refusal::AgentSlice)
    );
    assert_eq!(
        crate::confirm::approve_as(&w.sock, &review, None),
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
    assert!(crate::queue::decisions(&row.item).approve.is_err());
    assert_eq!(
        crate::confirm::approve(&w.sock, &review),
        Err(Refusal::NoToken)
    );
    // a key planted in the folder confirms nothing: the service checks the hash it recorded (none here)
    let dir = w.run.join("kalango").join("mind-confirm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(token_file(&w, &review), "f".repeat(64)).unwrap();
    std::fs::set_permissions(
        token_file(&w, &review),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(matches!(
        crate::confirm::approve(&w.sock, &review),
        Err(Refusal::Service(_))
    ));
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
