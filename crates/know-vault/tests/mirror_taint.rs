//! The units of a generated mirror carry the taint of the claims they show (§14.4): a tainted claim exported with
//! `include_tainted` does not come back into the index as clean text, and a `^c-` line the database does not know
//! is not indexed.

mod common;

use common::*;
use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
use know_core::{
    AssertionKind, ExternalKind, Scope, ScopeFilter, Sensitivity, Taint, Unconfirmed, Validity,
};

#[test]
fn mirror_units_inherit_the_taint_of_their_claims() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("cofre");
    std::fs::create_dir_all(root.join("Notas")).unwrap();
    std::fs::write(root.join("Notas/a.md"), "# a\n").unwrap();
    let mut st = store(d.path());
    let (so, io) = (know_vault::ScanOptions::new(INSTANCE), import_opts());
    know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    let paste = Taint::of(ExternalKind::Paste);
    st.tx(|tx| {
        tx.upsert_entity(
            "ent-x",
            &NewEntity {
                kind: "conceito".into(),
                name: "Atalhos".into(),
                aliases: vec![],
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                taint: Taint::NONE,
                prov_rank: 0,
            },
        )?;
        for (text, taint) in [
            ("Colado de uma página: tecla mágica", paste),
            ("Ctrl+K abre a busca limpa", Taint::NONE),
        ] {
            tx.insert_assertion(
                &NewAssertion {
                    subject_id: "ent-x".into(),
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
    let opts = know_vault::export::ExportOptions {
        include_tainted: true,
        include_sensitive: false,
    };
    let rep = know_vault::export::export_to_vault(&mut st, &s, vid, INSTANCE, &pol, opts).unwrap();
    let rel = rep.written[0].clone();
    // the person adds a line that looks like a claim the database never made
    let p = root.join(&rel);
    let mut t = std::fs::read_to_string(&p).unwrap();
    t.push_str("- Inventado pela pessoa palavrafantasma ^c-ffffff\n");
    std::fs::write(&p, t).unwrap();
    know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    let all = ScopeFilter::person(vec![Scope::Personal]);
    let tainted = st.search("tecla mágica", &all, 5).unwrap();
    assert_eq!(tainted.len(), 1);
    assert!(
        tainted[0].taint.contains(ExternalKind::Paste),
        "the claim's taint follows its line"
    );
    let clean = st.search("busca limpa", &all, 5).unwrap();
    assert_eq!(clean.len(), 1);
    assert!(clean[0].taint.is_empty());
    assert!(
        st.search("palavrafantasma", &all, 5).unwrap().is_empty(),
        "an unknown claim id is not indexed"
    );
}
