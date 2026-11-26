//! A generated note from another installation (synced in): its `^c-` claim lines are that installation's
//! knowledge, not the person's and not ours. They are indexed with provenance `unknown`, outside the facts, make no
//! link facts, and go to the review queue.

mod common;

use common::*;

#[test]
fn claims_of_another_installation_are_unknown_outside_the_facts_and_reviewed() {
    let (d, root) = vault();
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let mut st = store(d.path());
    let rep = know_vault::import::import(&mut st, &s, &import_opts()).unwrap();
    let path = "Kalango/Entidades/Projeto/Farol.md";
    let doc = st.document_by_path(rep.vault_id, path).unwrap().unwrap();
    let rows: Vec<(String, String, i64)> = {
        let mut q = st
            .conn()
            .prepare("SELECT coalesce(block_ref, ''), provenance, in_facts FROM units WHERE document_id = ?1")
            .unwrap();
        q.query_map([doc.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let claims: Vec<_> = rows.iter().filter(|r| r.0.starts_with("c-")).collect();
    assert!(!claims.is_empty(), "{rows:?}");
    for c in claims {
        assert_eq!((c.1.as_str(), c.2), ("unknown", 0), "{c:?}");
    }
    // the link inside the foreign claim line does not become a fact
    let from_claim: i64 = st
        .conn()
        .query_row(
            "SELECT count(*) FROM evidence WHERE source_ref LIKE 'Kalango/Entidades/Projeto/Farol.md%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(from_claim, 0);
    assert!(st
        .reviews()
        .unwrap()
        .iter()
        .any(|r| r.reference == format!("doc:{path}")
            && r.detail_json.contains("afirmacoes_de_outra_instalacao")));
}
