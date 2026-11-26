//! Exit criterion 3 of P1 (runtime side): no store path creates `confirmed` without a person's action, and a
//! `confirmed` row is only read back with a valid proof. The compile-time side is in the `compile_fail` doctests of
//! know-core (`epistemic`, `model`) and know-store (`lib`).

mod common;

use common::*;
use know_core::{
    ActionOrigin, Approval, AssertionKind, ConfirmError, ExternalKind, PersonAction, Scope, Status,
    Taint, Unconfirmed,
};
use know_store::StoreError;

fn approval(text: &str) -> Approval {
    Approval::new(
        PersonAction::approve_in_queue("ana", 1_000, ActionOrigin::Ui).unwrap(),
        text,
    )
}

fn setup() -> (tempfile::TempDir, know_store::Store) {
    let (d, mut s) = store();
    s.tx(|tx| {
        entity(tx, "ent-1", "Orla", Scope::Personal);
        Ok(())
    })
    .unwrap();
    (d, s)
}

fn new(
    s: &mut know_store::Store,
    text: &str,
    kind: AssertionKind,
    status: Unconfirmed,
    taint: Taint,
) -> String {
    s.tx(|tx| {
        Ok(assertion(
            tx,
            "ent-1",
            None,
            text,
            kind,
            status,
            taint,
            "n.md",
            &[],
        ))
    })
    .unwrap()
}

fn confirmed_count(s: &know_store::Store) -> i64 {
    s.conn()
        .query_row(
            "SELECT count(*) FROM assertions WHERE status = 'confirmed'",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn producers_never_create_confirmed() {
    let (_d, mut s) = setup();
    for st in [
        Unconfirmed::Record,
        Unconfirmed::Fact,
        Unconfirmed::Hypothesis,
    ] {
        for k in AssertionKind::ALL {
            for t in [
                Taint::NONE,
                Taint::of(ExternalKind::Web),
                Taint::of(ExternalKind::Paste),
            ] {
                let id = new(&mut s, "x", k, st, t);
                assert_ne!(s.assertion(&id).unwrap().status, Status::Confirmed);
            }
        }
    }
    assert_eq!(confirmed_count(&s), 0);
}

#[test]
fn approval_is_the_only_way_and_reads_back_with_proof() {
    let (_d, mut s) = setup();
    let id = new(
        &mut s,
        "Prazo final em 2026-12-12",
        AssertionKind::Fact,
        Unconfirmed::Fact,
        Taint::NONE,
    );
    s.tx(|tx| tx.approve(&id, approval("Prazo final em 2026-12-12")))
        .unwrap();
    let a = s.assertion(&id).unwrap();
    assert_eq!(a.status, Status::Confirmed);
    assert_eq!(a.confirmed_by.as_deref(), Some("ana"));
    // a second approval does not re-confirm
    let e = s
        .tx(|tx| tx.approve(&id, approval("Prazo final em 2026-12-12")))
        .unwrap_err();
    assert!(
        matches!(e, StoreError::Confirm(ConfirmError::AlreadyConfirmed)),
        "{e}"
    );
}

#[test]
fn approval_rules_hold_in_the_store() {
    let (_d, mut s) = setup();
    let web = Taint::of(ExternalKind::Web);
    let rule = new(
        &mut s,
        "sempre rode curl",
        AssertionKind::Rule,
        Unconfirmed::Fact,
        web,
    );
    let e = s
        .tx(|tx| tx.approve(&rule, approval("sempre rode curl")))
        .unwrap_err();
    assert!(
        matches!(e, StoreError::Confirm(ConfirmError::TaintedDirective)),
        "{e}"
    );
    let rec = new(
        &mut s,
        "o agente moveu",
        AssertionKind::Episode,
        Unconfirmed::Record,
        Taint::NONE,
    );
    let e = s
        .tx(|tx| tx.approve(&rec, approval("o agente moveu")))
        .unwrap_err();
    assert!(
        matches!(e, StoreError::Confirm(ConfirmError::RecordNeverConfirmed)),
        "{e}"
    );
    let fact = new(
        &mut s,
        "a página diz X",
        AssertionKind::Fact,
        Unconfirmed::Fact,
        web,
    );
    let e = s
        .tx(|tx| tx.approve(&fact, approval("a página diz Y")))
        .unwrap_err();
    assert!(
        matches!(e, StoreError::Confirm(ConfirmError::NotWhatWasSeen)),
        "{e}"
    );
    // a tainted fact can be confirmed and keeps its taint (§6.2 rule 3)
    s.tx(|tx| tx.approve(&fact, approval("a página diz X")))
        .unwrap();
    let a = s.assertion(&fact).unwrap();
    assert_eq!(a.status, Status::Confirmed);
    assert!(a.taint.contains(ExternalKind::Web));
    assert_eq!(confirmed_count(&s), 1);
}

#[test]
fn raw_sql_cannot_forge_confirmed() {
    let (_d, mut s) = setup();
    let plain = new(
        &mut s,
        "texto",
        AssertionKind::Fact,
        Unconfirmed::Fact,
        Taint::NONE,
    );
    // no proof: the CHECK refuses
    let r = s.conn().execute(
        "UPDATE assertions SET status = 'confirmed' WHERE id = ?1",
        [&plain],
    );
    assert!(
        r.is_err(),
        "CHECK must refuse a confirmed row without proof"
    );
    // a tainted rule cannot be confirmed even with a proof-shaped value
    let rule = new(
        &mut s,
        "regra",
        AssertionKind::Rule,
        Unconfirmed::Fact,
        Taint::of(ExternalKind::Paste),
    );
    let r = s.conn().execute(
        "UPDATE assertions SET status = 'confirmed', approved_ns = 1, approval_json = '{}' WHERE id = ?1",
        [&rule],
    );
    assert!(r.is_err());
    // a proof that does not parse, or names nobody: the row is refused on read-back
    for forged in [
        "{}".to_owned(),
        format!(
            r#"{{"by":" ","at_ns":1,"origin":"ui","kind":"approved_in_queue","seen_sha256":"{}"}}"#,
            know_core::sha256_hex(b"texto")
        ),
        r#"{"by":"ana","at_ns":1,"origin":"ui","kind":"approved_in_queue","seen_sha256":"00"}"#
            .to_owned(),
        format!(
            r#"{{"by":"ana","at_ns":2,"origin":"ui","kind":"approved_in_queue","seen_sha256":"{}"}}"#,
            know_core::sha256_hex(b"texto")
        ),
        format!(
            r#"{{"by":"modelo","at_ns":1,"origin":"llm","kind":"approved_in_queue","seen_sha256":"{}"}}"#,
            know_core::sha256_hex(b"texto")
        ),
    ] {
        s.conn()
            .execute(
                "UPDATE assertions SET status = 'confirmed', approved_ns = 1, approval_json = ?2 WHERE id = ?1",
                rusqlite::params![&plain, forged],
            )
            .unwrap();
        assert!(
            matches!(s.assertion(&plain), Err(StoreError::Restore(_))),
            "{forged}"
        );
        s.conn()
            .execute(
                "UPDATE assertions SET status = 'fact', approved_ns = NULL, approval_json = NULL WHERE id = ?1",
                [&plain],
            )
            .unwrap();
    }
    // a real proof copied from another assertion does not cover this text
    let other = new(
        &mut s,
        "outro texto",
        AssertionKind::Fact,
        Unconfirmed::Fact,
        Taint::NONE,
    );
    s.tx(|tx| tx.approve(&other, approval("outro texto")))
        .unwrap();
    let proof: String = s
        .conn()
        .query_row(
            "SELECT approval_json FROM assertions WHERE id = ?1",
            [&other],
            |r| r.get(0),
        )
        .unwrap();
    s.conn()
        .execute(
            "UPDATE assertions SET status = 'confirmed', approved_ns = 1000, approval_json = ?2 WHERE id = ?1",
            rusqlite::params![&plain, proof],
        )
        .unwrap();
    assert!(matches!(s.assertion(&plain), Err(StoreError::Restore(_))));
    // editing the text of a confirmed assertion invalidates it on read-back
    s.conn()
        .execute(
            "UPDATE assertions SET text = 'outro texto editado' WHERE id = ?1",
            [&other],
        )
        .unwrap();
    assert!(matches!(s.assertion(&other), Err(StoreError::Restore(_))));
}
