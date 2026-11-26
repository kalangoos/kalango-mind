//! The inotify watcher wired to the batch → plan logic, on a copy of the corpus.

mod common;

use common::*;
use know_vault::sync::SyncPlan;
use know_vault::watch::Watcher;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[test]
fn events_become_plans_and_ignored_files_do_not_count() {
    let (_d, root) = vault();
    let mut w = Watcher::new(&root).unwrap();
    assert!(w.watched() >= 10);
    let stop = AtomicBool::new(false);
    // a note written, the engine's temp file, Obsidian's config, a template: only the note counts
    std::fs::write(root.join("Notas/Nova.md"), "# Nova\n").unwrap();
    std::fs::write(root.join("Kalango/.x.md.kalango-tmp"), "tmp").unwrap();
    std::fs::write(root.join(".obsidian/app.json"), "{}").unwrap();
    std::fs::write(root.join("Modelos/Outro.md"), "# modelo\n").unwrap();
    match w.next_plan(&stop).unwrap().unwrap() {
        SyncPlan::Paths { changed, renamed } => {
            assert_eq!(
                changed.into_iter().collect::<Vec<_>>(),
                vec!["Notas/Nova.md"]
            );
            assert!(renamed.is_empty());
        }
        SyncPlan::Full => panic!("expected paths"),
    }
    // a rename keeps its cookie pair
    std::fs::rename(root.join("Notas/Nova.md"), root.join("Projetos/Nova.md")).unwrap();
    match w.next_plan(&stop).unwrap().unwrap() {
        SyncPlan::Paths { renamed, .. } => {
            assert_eq!(
                renamed,
                vec![("Notas/Nova.md".to_owned(), "Projetos/Nova.md".to_owned())]
            );
        }
        SyncPlan::Full => panic!("expected a rename"),
    }
    // a new folder means many paths at once: full rescan, and the folder is watched from now on
    std::fs::create_dir(root.join("Novos")).unwrap();
    assert_eq!(w.next_plan(&stop).unwrap().unwrap(), SyncPlan::Full);
    std::fs::write(root.join("Novos/a.md"), "# a\n").unwrap();
    match w.next_plan(&stop).unwrap().unwrap() {
        SyncPlan::Paths { changed, .. } => assert!(changed.contains("Novos/a.md")),
        SyncPlan::Full => panic!("the new folder is watched"),
    }
    stop.store(true, Ordering::Relaxed);
    assert!(w.next_plan(&stop).unwrap().is_none());
}

#[test]
fn a_saved_note_reaches_the_database_without_a_manual_sync() {
    let (d, root) = vault();
    let db = d.path().join("mind/mind.db");
    let mut st = know_store::Store::open(&db).unwrap();
    know_vault::sync::sync(
        &mut st,
        &root,
        &know_vault::ScanOptions::new(INSTANCE),
        &import_opts(),
    )
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    let (r2, s2, db2) = (root.clone(), stop.clone(), db.clone());
    let h = std::thread::spawn(move || {
        let mut st = know_store::Store::open(&db2).unwrap();
        know_vault::sync::watch_and_sync(
            &mut st,
            &r2,
            &know_vault::ScanOptions::new(INSTANCE),
            &import_opts(),
            &s2,
            &know_vault::sync::Gate::default(),
            |_, r| {
                let _ = tx.send(r.import.added + r.import.changed);
            },
        )
        .unwrap();
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::write(
        root.join("Notas/Salva agora.md"),
        "# Salva\n\nTexto com palavrachavequente.\n",
    )
    .unwrap();
    let n = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("a sync after the batch");
    assert_eq!(n, 1);
    let f = know_core::ScopeFilter::person(vec![know_core::Scope::Personal]);
    assert_eq!(st.search("palavrachavequente", &f, 5).unwrap().len(), 1);
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap();
}
