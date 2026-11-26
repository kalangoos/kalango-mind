#![allow(dead_code, clippy::too_many_arguments)]

use know_core::evidence::{NewEvidence, SourceKind};
use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
use know_core::{AssertionKind, Provenance, Scope, Sensitivity, Taint, Unconfirmed, Validity};
use know_store::{NewDocument, NewUnit, NodeRef, Store, Tx};

pub fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("kalango/mind/mind.db")).unwrap();
    (dir, s)
}

pub fn doc(vault_id: i64, path: &str, units: &[&str], scope: Scope, taint: Taint) -> NewDocument {
    NewDocument {
        vault_id,
        path: path.into(),
        path_norm: know_core::norm(path),
        inode: 1,
        size: 10,
        mtime_ns: 1,
        sha256: know_core::sha256_hex(path.as_bytes()),
        line_ending: "lf",
        bom: false,
        final_newline: true,
        frontmatter_state: "ausente",
        kind: "nota",
        provenance: if taint.is_empty() {
            Provenance::VaultOwn
        } else {
            Provenance::External(know_core::ExternalKind::Web)
        },
        writer: "pessoa".into(),
        taint,
        scope,
        sensitivity: Sensitivity::Common,
        flags: vec![],
        in_facts: true,
        properties: vec![],
        blocks: vec![],
        links: vec![],
        tags: vec![],
        units: units
            .iter()
            .map(|b| NewUnit {
                block_ref: None,
                title: path.trim_end_matches(".md").into(),
                body: (*b).into(),
                sensitivity: know_core::privacy::detect(b).sensitivity,
                span: None,
                taint: Taint::NONE,
                foreign: false,
            })
            .collect(),
        quarantine: vec![],
    }
}

pub fn entity(tx: &Tx<'_>, id: &str, name: &str, scope: Scope) {
    tx.upsert_entity(
        id,
        &NewEntity {
            kind: "nota".into(),
            name: name.into(),
            aliases: vec![],
            scope,
            sensitivity: Sensitivity::Common,
            taint: Taint::NONE,
            prov_rank: 1,
        },
    )
    .unwrap();
}

pub fn assertion(
    tx: &Tx<'_>,
    subject: &str,
    object: Option<&str>,
    text: &str,
    kind: AssertionKind,
    status: Unconfirmed,
    taint: Taint,
    source: &str,
    parents: &[NodeRef],
) -> String {
    tx.insert_assertion(
        &NewAssertion {
            subject_id: subject.into(),
            predicate: Predicate::RelatedTo,
            label: None,
            object: object
                .map(|o| Object::Entity(o.into()))
                .unwrap_or(Object::None),
            text: text.into(),
            status,
            kind,
            validity: Validity::recorded_now(),
            scope: Scope::Personal,
            sensitivity: Sensitivity::Common,
            taint,
        },
        &[NewEvidence {
            source_kind: SourceKind::VaultBlock,
            source_ref: source.into(),
            quote: text.into(),
            source_sha256: know_core::sha256_hex(source.as_bytes()),
            provenance: Provenance::VaultOwn,
            taint,
            captured_ns: know_core::time::now_ns(),
            expires_ns: None,
            support: 1.0,
        }],
        parents,
    )
    .unwrap()
}

/// Every byte of the database, its WAL and its SHM.
pub fn db_bytes(s: &Store) -> Vec<(String, Vec<u8>)> {
    let p = s.path();
    let mut out = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let f = format!("{}{suffix}", p.display());
        if let Ok(b) = std::fs::read(&f) {
            out.push((f, b));
        }
    }
    out
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}
