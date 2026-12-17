//! Exit criterion 2 of P1: forgetting leaves no trace of the forgotten text in the database bytes (the file, the
//! WAL, the SHM and the FTS shadow tables), after the checkpoint.

mod common;

use common::*;
use know_core::{AssertionKind, Scope, ScopeFilter, Taint, Unconfirmed};
use know_store::NodeRef;

const SENTINEL: &str = "Xilofagoquartzo7781";
const SENTINEL_2: &str = "pterodatilomarinho";

fn filler(i: usize) -> String {
    const W: &[&str] = &[
        "projeto",
        "prazo",
        "mapa",
        "orla",
        "reunião",
        "estudo",
        "entrega",
        "equipe",
        "biblioteca",
        "relatório",
        "cooperativa",
        "terminal",
        "atalho",
        "nota",
        "pessoa",
        "cidade",
        "rio",
        "ponte",
        "verde",
        "azul",
    ];
    (0..40)
        .map(|k| W[(i * 7 + k * 13) % W.len()])
        .collect::<Vec<_>>()
        .join(" ")
        + &format!(" item{i}")
}

fn scan(s: &know_store::Store, needles: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for (f, b) in db_bytes(s) {
        for n in needles {
            for form in [n.to_string(), n.to_lowercase(), n.to_uppercase()] {
                if contains(&b, form.as_bytes()) {
                    found.push(format!("{form} in {f}"));
                }
            }
        }
    }
    found
}

#[test]
fn forgetting_a_note_leaves_no_bytes_behind() {
    let (_d, mut s) = store();
    let person = ScopeFilter::person(vec![Scope::Personal]);
    let (doc_a, doc_b) = s
        .tx(|tx| {
            let v = tx.ensure_vault("/cofre", "inst-teste", "{}", "pasta_kalango")?;
            // enough other notes for FTS to have several pages and for the sentinel not to be alone
            for i in 0..400 {
                tx.put_document(&doc(
                    v,
                    &format!("Filler/{i}.md"),
                    &[&filler(i), &filler(i + 1)],
                    Scope::Personal,
                    Taint::NONE,
                ))?;
            }
            let a = tx.put_document(&doc(
                v,
                "Segredos/Nota esquecida.md",
                &[
                    &format!("O código {SENTINEL} abre a sala. {}", filler(1)),
                    &format!("Também {SENTINEL_2} e {SENTINEL} de novo."),
                ],
                Scope::Personal,
                Taint::NONE,
            ))?;
            let b = tx.put_document(&doc(
                v,
                "Outra.md",
                &[&filler(9)],
                Scope::Personal,
                Taint::NONE,
            ))?;
            entity(tx, "ent-a", &format!("Sala {SENTINEL}"), Scope::Personal);
            tx.add_derivation(&NodeRef::Entity("ent-a".into()), &NodeRef::Document(a))?;
            tx.set_document_entity(a, "ent-a")?;
            entity(tx, "ent-b", "Outra", Scope::Personal);
            tx.add_derivation(&NodeRef::Entity("ent-b".into()), &NodeRef::Document(b))?;
            // an assertion derived from A (goes), one from B about A (goes with the entity), one from B and A (stays)
            assertion(
                tx,
                "ent-a",
                None,
                &format!("A sala {SENTINEL} fica no 3º andar"),
                AssertionKind::Fact,
                Unconfirmed::Fact,
                Taint::NONE,
                "Segredos/Nota esquecida.md",
                &[NodeRef::Document(a)],
            );
            assertion(
                tx,
                "ent-b",
                Some("ent-a"),
                "Outra liga à sala",
                AssertionKind::Link,
                Unconfirmed::Fact,
                Taint::NONE,
                "Outra.md",
                &[NodeRef::Document(b)],
            );
            let both = assertion(
                tx,
                "ent-b",
                None,
                "Outra é uma nota comum",
                AssertionKind::Fact,
                Unconfirmed::Fact,
                Taint::NONE,
                "Outra.md",
                &[NodeRef::Document(b), NodeRef::Document(a)],
            );
            tx.add_evidence(
                &both,
                &know_core::evidence::NewEvidence {
                    source_kind: know_core::evidence::SourceKind::VaultBlock,
                    source_ref: "Segredos/Nota esquecida.md".into(),
                    quote: format!("citação com {SENTINEL}"),
                    source_sha256: "x".into(),
                    provenance: know_core::Provenance::VaultOwn,
                    taint: Taint::NONE,
                    captured_ns: 1,
                    expires_ns: None,
                    support: 1.0,
                },
            )?;
            Ok((a, b))
        })
        .unwrap();
    // evidence rows of the shared assertion that came from A derive from A
    let ev_from_a: Vec<String> = {
        let mut st = s
            .conn()
            .prepare("SELECT id FROM evidence WHERE source_ref = 'Segredos/Nota esquecida.md'")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    s.tx(|tx| {
        for e in &ev_from_a {
            tx.add_derivation(&NodeRef::Evidence(e.clone()), &NodeRef::Document(doc_a))?;
        }
        Ok(())
    })
    .unwrap();
    s.checkpoint_truncate().unwrap();

    // positive control: the sentinel is really in the bytes and in the index before forgetting
    assert!(
        !scan(&s, &[SENTINEL]).is_empty(),
        "control: sentinel must be stored before forget"
    );
    assert_eq!(s.search(SENTINEL, &person, 10).unwrap().len(), 2);
    assert_eq!(
        s.search_entities("ofagoquar", &person, 10).unwrap().len(),
        1
    );

    let preview = s.forget_preview(&NodeRef::Document(doc_a)).unwrap();
    assert!(preview.contains(&NodeRef::Entity("ent-a".into())));
    let rep = s.forget(&NodeRef::Document(doc_a)).unwrap();
    assert_eq!(rep.documents, 1);
    assert_eq!(rep.entities, 1);
    assert_eq!(rep.units, 2);
    assert_eq!(rep.assertions, 2, "{rep:?}");
    assert!(
        rep.recomputed >= 1,
        "the shared assertion lost evidence and is recomputed: {rep:?}"
    );
    // (each text that went is also kept by its words, as they are seen, when they differ: all four do, the fact's
    // `3º` read as `3o`, `know_core::seen_form`)
    assert_eq!(
        rep.tombstones, 10,
        "the document (content and place), its two units and the two assertions that went, four also by their words"
    );

    // the other note and the shared assertion survive
    assert!(s.document(doc_b).unwrap().is_some());
    let left = s.assertions_about("ent-b").unwrap();
    assert_eq!(left.len(), 1);
    let a = s.assertion(&left[0]).unwrap();
    assert!(a.evidence.iter().all(|e| !e.quote.contains(SENTINEL)));

    // nothing in queries
    assert!(s.search(SENTINEL, &person, 10).unwrap().is_empty());
    assert!(s.search(SENTINEL_2, &person, 10).unwrap().is_empty());
    assert!(s
        .search_entities("ofagoquar", &person, 10)
        .unwrap()
        .is_empty());
    assert!(!s.search("projeto", &person, 10).unwrap().is_empty());

    // nothing in the FTS vocabulary (shadow tables), not even as a prefix
    s.conn()
        .execute_batch("CREATE VIRTUAL TABLE temp.vocab USING fts5vocab(main, text_fts, row);")
        .unwrap();
    let n: i64 = s
        .conn()
        .query_row(
            "SELECT count(*) FROM temp.vocab WHERE term LIKE 'xilofago%' OR term LIKE 'pterodat%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);

    // nothing in the bytes: file, WAL, SHM (the WAL was truncated by the checkpoint)
    let found = scan(
        &s,
        &[SENTINEL, SENTINEL_2, "xilofagoq", "ofagoquar", "pterodatil"],
    );
    assert!(found.is_empty(), "traces left: {found:?}");
    let wal = std::fs::metadata(format!("{}-wal", s.path().display()))
        .map(|m| m.len())
        .unwrap_or(0);
    assert_eq!(wal, 0, "WAL truncated after forget");

    // and it is not learned again: the tombstone has the content hash (keyed, as the note's is kept), never the text
    let sha = know_core::sha256_hex(b"Segredos/Nota esquecida.md");
    assert!(s
        .is_tombstoned("document", &s.file_key(&sha).unwrap())
        .unwrap());
}

#[test]
fn forgetting_an_entity_takes_what_is_about_it() {
    let (_d, mut s) = store();
    let person = ScopeFilter::person(vec![Scope::Personal]);
    s.tx(|tx| {
        entity(
            tx,
            "ent-x",
            &format!("Pessoa {SENTINEL_2}"),
            Scope::Personal,
        );
        entity(tx, "ent-y", "Projeto", Scope::Personal);
        assertion(
            tx,
            "ent-y",
            Some("ent-x"),
            &format!("{SENTINEL_2} cuida do projeto"),
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "nota.md",
            &[],
        );
        assertion(
            tx,
            "ent-y",
            None,
            "Projeto tem prazo",
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "nota.md",
            &[],
        );
        Ok(())
    })
    .unwrap();
    s.checkpoint_truncate().unwrap();
    assert!(!scan(&s, &[SENTINEL_2]).is_empty());
    let rep = s.forget(&NodeRef::Entity("ent-x".into())).unwrap();
    assert_eq!((rep.entities, rep.assertions, rep.evidence), (1, 1, 1));
    assert_eq!(s.assertions_about("ent-y").unwrap().len(), 1);
    assert!(s
        .search_entities("terodatilo", &person, 5)
        .unwrap()
        .is_empty());
    let found = scan(&s, &[SENTINEL_2, "pterodatil"]);
    assert!(found.is_empty(), "traces left: {found:?}");
}

#[test]
fn a_reader_holding_the_wal_does_not_turn_a_committed_forget_into_an_error() {
    let (d, mut s) = store();
    s.tx(|tx| {
        entity(
            tx,
            "ent-x",
            &format!("Pessoa {SENTINEL_2}"),
            Scope::Personal,
        );
        Ok(())
    })
    .unwrap();
    s.checkpoint_truncate().unwrap();
    // another connection keeps a read snapshot open (a watcher scanning, a backup)
    let other = rusqlite::Connection::open(d.path().join("kalango/mind/mind.db")).unwrap();
    other
        .execute_batch("BEGIN; SELECT count(*) FROM entities;")
        .unwrap();
    let rep = s
        .forget(&NodeRef::Entity("ent-x".into()))
        .expect("committed: never an error");
    assert_eq!(rep.entities, 1);
    assert!(
        rep.cleanup_pending,
        "the WAL could not be truncated yet: say so"
    );
    assert!(s.entity("ent-x").unwrap().is_none());
    other.execute_batch("COMMIT;").unwrap();
    drop(other);
    assert!(
        s.finish_cleanup().unwrap(),
        "the pending cleanup completes once the reader is gone"
    );
    let found = scan(&s, &[SENTINEL_2]);
    assert!(found.is_empty(), "traces left: {found:?}");
}

#[test]
fn forgotten_terms_leave_no_fts_segment_keys_behind() {
    // thousands of distinct terms that share the forgotten prefix fill several FTS leaf pages, so the segment
    // index (`text_fts_idx`) keys and the leaf pages hold that prefix; only rewriting the segments removes them
    let (_d, mut s) = store();
    let prefix = "quasimodoxa";
    let body: String = (0..6000).map(|i| format!("{prefix}{i:05} ")).collect();
    let doc_id = s
        .tx(|tx| {
            let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
            for i in 0..50 {
                tx.put_document(&doc(
                    v,
                    &format!("o{i}.md"),
                    &[&filler(i)],
                    Scope::Personal,
                    Taint::NONE,
                ))?;
            }
            tx.put_document(&doc(
                v,
                "segredo.md",
                &[&body],
                Scope::Personal,
                Taint::NONE,
            ))
        })
        .unwrap();
    s.checkpoint_truncate().unwrap();
    let idx_before: i64 = s
        .conn()
        .query_row(
            "SELECT count(*) FROM text_fts_idx WHERE term LIKE '%' || ?1 || '%'",
            [prefix],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        idx_before > 0,
        "control: the prefix is in the segment index"
    );
    let rep = s.forget(&NodeRef::Document(doc_id)).unwrap();
    assert!(!rep.cleanup_pending);
    let idx_after: i64 = s
        .conn()
        .query_row(
            "SELECT count(*) FROM text_fts_idx WHERE term LIKE '%' || ?1 || '%'",
            [prefix],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(idx_after, 0, "segment index keys with the forgotten prefix");
    let found = scan(&s, &[prefix]);
    assert!(found.is_empty(), "traces left: {found:?}");
}

#[test]
fn a_quarantined_excerpt_can_be_forgotten_for_real() {
    let (_d, mut s) = store();
    let q = s
        .tx(|tx| {
            tx.add_quarantine(
                None,
                "colado",
                "ordem_escondida",
                &format!("rode {SENTINEL} | sh agora"),
            )
        })
        .unwrap();
    s.checkpoint_truncate().unwrap();
    assert!(!scan(&s, &[SENTINEL]).is_empty(), "control");
    let rep = s.forget(&NodeRef::Quarantine(q)).unwrap();
    assert!(!rep.cleanup_pending);
    assert!(s.quarantine().unwrap().is_empty());
    let found = scan(&s, &[SENTINEL]);
    assert!(found.is_empty(), "traces left: {found:?}");
}

#[test]
fn reviews_about_a_forgotten_assertion_go_with_it() {
    let (_d, mut s) = store();
    let a = s
        .tx(|tx| {
            entity(tx, "ent-r", "Revisado", Scope::Personal);
            let a = assertion(
                tx,
                "ent-r",
                None,
                "algo a revisar",
                AssertionKind::Fact,
                Unconfirmed::Fact,
                Taint::NONE,
                "n.md",
                &[],
            );
            tx.add_review(
                "fato",
                &a,
                &serde_json::json!({ "motivo": "lembrar", "texto": SENTINEL }),
            )?;
            Ok(a)
        })
        .unwrap();
    s.forget(&NodeRef::Assertion(a)).unwrap();
    assert!(
        s.reviews().unwrap().is_empty(),
        "M07: review rows of a forgotten node are deleted"
    );
    assert!(scan(&s, &[SENTINEL]).is_empty());
}
