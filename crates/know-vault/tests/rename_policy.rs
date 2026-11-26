//! Renaming our own generated note (when the person takes its name) goes through the same write policy as every
//! other write: a note open in Obsidian is not touched, and a vault in `leitura` mode is never written, whatever
//! mode the caller of `sync` passes.

mod common;

use common::*;
use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
use know_core::{
    ActionOrigin, AssertionKind, PersonAction, Provenance, Scope, Sensitivity, Taint, Unconfirmed,
    Validity,
};

fn setup(mode: &'static str) -> (tempfile::TempDir, std::path::PathBuf, know_store::Store) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("cofre");
    std::fs::create_dir_all(root.join("Projetos")).unwrap();
    std::fs::write(root.join("Projetos/Leia.md"), "# Leia\n").unwrap();
    let mut st = store(d.path());
    let so = know_vault::ScanOptions::new(INSTANCE);
    // the mirror is written while the vault is writable
    know_vault::sync::sync(&mut st, &root, &so, &import_opts()).unwrap();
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
                text: "Encerrado em 2026-05".into(),
                status: Unconfirmed::Fact,
                kind: AssertionKind::Fact,
                validity: Validity::recorded_now(),
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                taint: Taint::NONE,
            },
        )?;
        if mode == "leitura" {
            tx.query_conn()
                .execute("UPDATE vaults SET mode = 'leitura'", [])?;
        }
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
    know_vault::export::export_to_vault(&mut st, &s, vid, INSTANCE, &pol, Default::default())
        .unwrap();
    know_vault::sync::sync(&mut st, &root, &so, &import_opts()).unwrap();
    std::fs::write(root.join("Projetos/Farol.md"), "# Farol da pessoa\n").unwrap();
    (d, root, st)
}

const OURS: &str = "Kalango/Entidades/Projeto/Farol.md";

#[test]
fn a_note_open_in_obsidian_is_not_renamed() {
    let (_d, root, mut st) = setup("pasta_kalango");
    std::fs::create_dir_all(root.join(".obsidian")).unwrap();
    std::fs::write(
        root.join(".obsidian/workspace.json"),
        format!(r#"{{"lastOpenFiles": ["{OURS}"]}}"#),
    )
    .unwrap();
    let r = know_vault::sync::sync(
        &mut st,
        &root,
        &know_vault::ScanOptions::new(INSTANCE),
        &import_opts(),
    )
    .unwrap();
    assert!(r.renamed.is_empty(), "{:?}", r.renamed);
    assert!(root.join(OURS).exists());
}

#[test]
fn a_vault_in_leitura_mode_is_never_written_even_if_the_caller_asks_otherwise() {
    let (_d, root, mut st) = setup("leitura");
    let before = snapshot(&root);
    let r = know_vault::sync::sync(
        &mut st,
        &root,
        &know_vault::ScanOptions::new(INSTANCE),
        &import_opts(),
    )
    .unwrap();
    assert!(r.renamed.is_empty());
    assert_eq!(snapshot(&root), before, "no byte of the vault changed");
}
