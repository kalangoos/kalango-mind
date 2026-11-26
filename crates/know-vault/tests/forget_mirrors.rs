//! Forgetting reaches the generated mirror notes in `Kalango/` and every review that names them, in the same
//! transaction for the database and right after for the files; the next sync does not learn it back.

mod common;

use common::*;
use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
use know_core::{
    ActionOrigin, AssertionKind, PersonAction, Provenance, Scope, ScopeFilter, Sensitivity, Taint,
    Unconfirmed, Validity,
};
use know_store::NodeRef;

const SENTINEL: &str = "Espelhomaravilha9931";

fn bytes_have(st: &know_store::Store, needle: &str) -> Vec<String> {
    let mut out = Vec::new();
    for suf in ["", "-wal", "-shm"] {
        let f = format!("{}{suf}", st.path().display());
        if let Ok(b) = std::fs::read(&f) {
            for n in [needle.to_owned(), needle.to_lowercase()] {
                if b.windows(n.len()).any(|w| w == n.as_bytes()) {
                    out.push(format!("{n} in {f}"));
                }
            }
        }
    }
    out
}

fn setup(
    person_edits: bool,
    sync_after_export: bool,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    know_store::Store,
    String,
) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("cofre");
    std::fs::create_dir_all(root.join("Notas")).unwrap();
    std::fs::write(root.join("Notas/Leia.md"), "# Leia\n").unwrap();
    let mut st = store(d.path());
    let (so, io) = (know_vault::ScanOptions::new(INSTANCE), import_opts());
    know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    st.tx(|tx| {
        tx.upsert_entity(
            "ent-farol",
            &NewEntity {
                kind: "projeto".into(),
                name: "Farol".into(),
                aliases: vec![],
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                taint: Taint::NONE,
                prov_rank: 0,
            },
        )?;
        let action =
            PersonAction::remember_typed("p", 1, ActionOrigin::Ui, Provenance::User, Taint::NONE)
                .unwrap();
        tx.remember(
            action,
            &NewAssertion {
                subject_id: "ent-farol".into(),
                predicate: Predicate::RelatedTo,
                label: None,
                object: Object::None,
                text: format!("O código do farol é {SENTINEL}"),
                status: Unconfirmed::Fact,
                kind: AssertionKind::Fact,
                validity: Validity::recorded_now(),
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                taint: Taint::NONE,
            },
        )?;
        let action =
            PersonAction::remember_typed("p", 2, ActionOrigin::Ui, Provenance::User, Taint::NONE)
                .unwrap();
        tx.remember(
            action,
            &NewAssertion {
                subject_id: "ent-farol".into(),
                predicate: Predicate::RelatedTo,
                label: None,
                object: Object::None,
                text: "Fica no cais norte".into(),
                status: Unconfirmed::Fact,
                kind: AssertionKind::Fact,
                validity: Validity::recorded_now(),
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                taint: Taint::NONE,
            },
        )?;
        Ok(())
    })
    .unwrap();
    let vid = st.vaults().unwrap()[0].id;
    let s = know_vault::scan(&root, &so).unwrap();
    let mut pol = know_vault::write::WritePolicy::new(
        know_vault::write::VaultMode::KalangoFolder,
        Default::default(),
    );
    pol.quiet_ns = 0;
    let rep =
        know_vault::export::export_to_vault(&mut st, &s, vid, INSTANCE, &pol, Default::default())
            .unwrap();
    let rel = rep.written[0].clone();
    if person_edits {
        let p = root.join(&rel);
        let mut t = std::fs::read_to_string(&p).unwrap();
        t.push_str("\nAnotação minha.\n");
        std::fs::write(&p, t).unwrap();
    }
    if sync_after_export {
        know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    }
    // a review that names the mirror carries the text too (a fusion proposal)
    st.tx(|tx| {
        tx.add_review(
            "cofre",
            &format!("doc:{rel}"),
            &serde_json::json!({ "proposta": SENTINEL }),
        )
    })
    .unwrap();
    st.checkpoint_truncate().unwrap();
    let all = ScopeFilter::person(vec![Scope::Personal]);
    if sync_after_export {
        assert!(
            !st.search(SENTINEL, &all, 5).unwrap().is_empty(),
            "control: the mirror is indexed"
        );
    }
    assert!(
        !bytes_have(&st, SENTINEL).is_empty(),
        "control: the text is in the bytes"
    );
    (d, root, st, rel)
}

#[test]
fn forgetting_an_entity_removes_its_mirror_note_and_leaves_no_bytes() {
    let (_d, root, mut st, rel) = setup(false, true);
    let r = know_vault::forget::forget(&mut st, &NodeRef::Entity("ent-farol".into())).unwrap();
    assert_eq!(r.files_removed, vec![rel.clone()]);
    assert!(
        !root.join(&rel).exists(),
        "the generated mirror is gone from the vault"
    );
    know_vault::sync::sync(
        &mut st,
        &root,
        &know_vault::ScanOptions::new(INSTANCE),
        &import_opts(),
    )
    .unwrap();
    st.checkpoint_truncate().unwrap();
    let all = ScopeFilter::person(vec![Scope::Personal]);
    assert!(st.search(SENTINEL, &all, 5).unwrap().is_empty());
    assert!(st
        .reviews()
        .unwrap()
        .iter()
        .all(|r| r.reference != format!("doc:{rel}")));
    let left = bytes_have(&st, SENTINEL);
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_mirror_the_person_edited_stays_hers_but_its_old_lines_are_not_learned_back() {
    let (_d, root, mut st, rel) = setup(true, true);
    let r = know_vault::forget::forget(&mut st, &NodeRef::Entity("ent-farol".into())).unwrap();
    assert!(r.files_removed.is_empty());
    assert_eq!(
        r.files_kept,
        vec![rel.clone()],
        "her edits are not overwritten"
    );
    assert!(root.join(&rel).exists());
    know_vault::sync::sync(
        &mut st,
        &root,
        &know_vault::ScanOptions::new(INSTANCE),
        &import_opts(),
    )
    .unwrap();
    st.checkpoint_truncate().unwrap();
    let all = ScopeFilter::person(vec![Scope::Personal]);
    assert!(
        st.search(SENTINEL, &all, 5).unwrap().is_empty(),
        "the forgotten lines are not indexed again"
    );
    assert!(
        !st.search("Anotação", &all, 5).unwrap().is_empty(),
        "her own new text is"
    );
    let left = bytes_have(&st, SENTINEL);
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_mirror_exported_but_never_synced_is_removed_too() {
    let (_d, root, mut st, rel) = setup(false, false);
    assert!(root.join(&rel).exists());
    let r = know_vault::forget::forget(&mut st, &NodeRef::Entity("ent-farol".into())).unwrap();
    assert_eq!(r.files_removed, vec![rel.clone()]);
    assert!(!root.join(&rel).exists());
    st.checkpoint_truncate().unwrap();
    let left = bytes_have(&st, SENTINEL);
    assert!(left.is_empty(), "{left:?}");
    let n: i64 = st
        .conn()
        .query_row("SELECT count(*) FROM vault_writes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0, "the engine's record of the write goes too");
}

fn assertion_with(st: &know_store::Store, text: &str) -> String {
    st.conn()
        .query_row(
            "SELECT id FROM assertions WHERE text LIKE '%' || ?1 || '%'",
            [text],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn forgetting_one_fact_rewrites_a_mirror_that_was_never_synced() {
    let (_d, root, mut st, rel) = setup(false, false);
    let a = assertion_with(&st, SENTINEL);
    let r = know_vault::forget::forget(&mut st, &NodeRef::Assertion(a)).unwrap();
    assert_eq!(r.files_rewritten, vec![rel.clone()], "{r:?}");
    let text = std::fs::read_to_string(root.join(&rel)).unwrap();
    assert!(!text.contains(SENTINEL), "{text}");
    assert!(text.contains("cais norte"), "the other fact stays");
    st.checkpoint_truncate().unwrap();
    assert!(bytes_have(&st, SENTINEL).is_empty());
    // the last fact goes: the mirror goes too
    let b = assertion_with(&st, "cais norte");
    let r = know_vault::forget::forget(&mut st, &NodeRef::Assertion(b)).unwrap();
    assert_eq!(r.files_removed, vec![rel.clone()], "{r:?}");
    assert!(!root.join(&rel).exists());
}
