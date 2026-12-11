mod common;

use common::*;
use know_core::time::DAY;
use know_core::{AssertionKind, Scope, ScopeFilter, Sensitivity, Taint, Unconfirmed};
use know_store::retention::RetentionPolicy;
use know_store::Store;
use std::os::unix::fs::PermissionsExt;

fn mode(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn folder_0700_files_0600_and_migrations_once() {
    let (d, mut s) = store();
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        tx.put_document(&doc(v, "a.md", &["olá"], Scope::Personal, Taint::NONE))?;
        Ok(())
    })
    .unwrap();
    let db = d.path().join("kalango/mind/mind.db");
    assert_eq!(mode(db.parent().unwrap()), 0o700);
    for f in ["", "-wal", "-shm"] {
        let p = std::path::PathBuf::from(format!("{}{f}", db.display()));
        assert_eq!(mode(&p), 0o600, "{}", p.display());
    }
    assert_eq!(s.schema_version().unwrap(), 9);
    drop(s);
    let s = Store::open(&db).unwrap();
    assert_eq!(s.schema_version().unwrap(), 9);
    let n: i64 = s
        .conn()
        .query_row("SELECT count(*) FROM schema_migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 9);
    let sd: i64 = s
        .conn()
        .query_row("PRAGMA secure_delete", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sd, 1);
    let jm: String = s
        .conn()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(jm, "wal");
    let fts_sd: i64 = s
        .conn()
        .query_row(
            "SELECT v FROM text_fts_config WHERE k = 'secure-delete'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_sd, 1);
}

#[test]
fn refuses_symlinked_database() {
    let d = tempfile::tempdir().unwrap();
    let real = d.path().join("real.db");
    std::fs::write(&real, b"").unwrap();
    let link = d.path().join("mind/mind.db");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(Store::open(&link).is_err());
}

#[test]
fn secrets_are_never_stored() {
    let (_d, mut s) = store();
    let key = "sk-abcdefghijklmnopqrstuvwx1234";
    let pw = "hunter2hunter2xyz";
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        tx.put_document(&doc(
            v,
            "a.md",
            &[&format!("a chave é {key} e password: {pw}")],
            Scope::Personal,
            Taint::NONE,
        ))?;
        entity(tx, "ent-k", &format!("token={pw}"), Scope::Personal);
        assertion(
            tx,
            "ent-k",
            None,
            &format!("usa {key}"),
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "a.md",
            &[],
        );
        Ok(())
    })
    .unwrap();
    s.checkpoint_truncate().unwrap();
    for (f, b) in db_bytes(&s) {
        assert!(!contains(&b, key.as_bytes()), "{f}");
        assert!(!contains(&b, pw.as_bytes()), "{f}");
    }
    assert!(s.stats().unwrap().secrets_discarded >= 4);
    let hits = s
        .search("chave", &ScopeFilter::person(vec![Scope::Personal]), 5)
        .unwrap();
    assert!(hits[0].snippet.contains("[REDACTED]"));
}

#[test]
fn agent_a_never_finds_what_is_only_agent_b() {
    let (_d, mut s) = store();
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        tx.put_document(&doc(
            v,
            "a.md",
            &["segredo operacional da agenda alfa"],
            Scope::Agent("a".into()),
            Taint::NONE,
        ))?;
        tx.put_document(&doc(
            v,
            "b.md",
            &["segredo operacional da agenda beta"],
            Scope::Agent("b".into()),
            Taint::NONE,
        ))?;
        tx.put_document(&doc(
            v,
            "p.md",
            &["agenda pessoal comum"],
            Scope::Personal,
            Taint::NONE,
        ))?;
        tx.put_document(&doc(
            v,
            "e.md",
            &["agenda de Ana, mora em Recife"],
            Scope::Personal,
            Taint::NONE,
        ))?;
        tx.put_document(&doc(
            v,
            "s.md",
            &["agenda do CPF 529.982.247-25"],
            Scope::Personal,
            Taint::NONE,
        ))?;
        Ok(())
    })
    .unwrap();
    let a = ScopeFilter::agent_default("a");
    let paths = |f: &ScopeFilter, q: &str| -> Vec<String> {
        let mut v: Vec<String> = s
            .search(q, f, 50)
            .unwrap()
            .into_iter()
            .filter_map(|h| h.document_path)
            .collect();
        v.sort();
        v
    };
    assert_eq!(paths(&a, "agenda"), vec!["a.md", "e.md", "p.md"]);
    assert!(paths(&a, "beta").is_empty());
    assert_eq!(
        paths(&ScopeFilter::agent_default("b"), "operacional"),
        vec!["b.md"]
    );
    // the sensitivity ceiling: sensitive is off by default
    assert!(paths(&a, "CPF").is_empty());
    let only_common = ScopeFilter::new(vec![Scope::Personal], Sensitivity::Common);
    assert_eq!(paths(&only_common, "agenda"), vec!["p.md"]);
    assert!(paths(&ScopeFilter::new(vec![], Sensitivity::Sensitive), "agenda").is_empty());
}

#[test]
fn retention_expires_hypotheses_and_evidence_never_confirmed() {
    let (_d, mut s) = store();
    let (h, f) = s
        .tx(|tx| {
            entity(tx, "ent-1", "Orla", Scope::Personal);
            let h = assertion(
                tx,
                "ent-1",
                None,
                "talvez use Tecido",
                AssertionKind::Fact,
                Unconfirmed::Hypothesis,
                Taint::NONE,
                "n.md",
                &[],
            );
            let f = assertion(
                tx,
                "ent-1",
                None,
                "prazo 12/12",
                AssertionKind::Fact,
                Unconfirmed::Fact,
                Taint::NONE,
                "n.md",
                &[],
            );
            tx.query_conn().execute(
                "UPDATE evidence SET expires_ns = 5 WHERE assertion_id = ?1",
                [&f],
            )?;
            Ok((h, f))
        })
        .unwrap();
    s.conn()
        .execute_batch(
            "UPDATE assertions SET recorded_ns = 0; UPDATE evidence SET captured_ns = 0;",
        )
        .unwrap();
    let now = 61 * DAY;
    let rep = s.apply_retention(now, RetentionPolicy::default()).unwrap();
    assert_eq!(rep.expired_evidence, 1);
    assert_eq!(rep.expired_hypotheses, 1);
    assert_eq!(s.assertion(&h).unwrap().retracted_ns, Some(now));
    let fa = s.assertion(&f).unwrap();
    assert!(fa.evidence.is_empty());
    assert_eq!(fa.confidence, 0.0);
    assert_eq!(
        s.reviews()
            .unwrap()
            .iter()
            .filter(|r| r.kind == "expirada")
            .count(),
        1
    );
    // idempotent
    assert_eq!(
        s.apply_retention(now, RetentionPolicy::default())
            .unwrap()
            .expired_hypotheses,
        0
    );
}

#[test]
fn filtered_results_beyond_the_ranked_window_are_still_found() {
    // 200 strong matches the caller cannot see rank above the one it can: the exact filtered query must run
    let (_d, mut s) = store();
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        for i in 0..200 {
            tx.put_document(&doc(
                v,
                &format!("b{i}.md"),
                &["farol farol farol farol"],
                Scope::Agent("b".into()),
                Taint::NONE,
            ))?;
        }
        tx.put_document(&doc(
            v,
            "a.md",
            &["um texto longo que cita o farol uma vez entre muitas outras palavras comuns"],
            Scope::Agent("a".into()),
            Taint::NONE,
        ))?;
        Ok(())
    })
    .unwrap();
    let hits = s
        .search("farol", &ScopeFilter::agent_default("a"), 10)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].document_path.as_deref(), Some("a.md"));
    assert_eq!(
        s.search("farol", &ScopeFilter::agent_default("b"), 10)
            .unwrap()
            .len(),
        10
    );
}

#[test]
fn a_schema_1_database_is_migrated_in_place() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("mind/mind.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(include_str!("../migrations/0001_init.sql"))
            .unwrap();
        c.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_ns INTEGER NOT NULL) STRICT;
             INSERT INTO schema_migrations VALUES (1, 0); PRAGMA user_version = 1;
             INSERT INTO entities(id, kind, name, scope, sensitivity, prov_rank, created_ns, updated_ns)
                 VALUES ('ent-1', 'projeto', 'Cooperativa Maré', 'pessoal', 0, 0, 0, 0);
             INSERT INTO name_fts(entity_id, name) VALUES ('ent-1', 'Cooperativa Maré');",
        )
        .unwrap();
    }
    let mut s = Store::open(&db).unwrap();
    assert_eq!(s.schema_version().unwrap(), 9);
    let f = ScopeFilter::person(vec![Scope::Personal]);
    assert_eq!(
        s.search_entities("perativ", &f, 5).unwrap()[0].entity_id,
        "ent-1"
    );
    s.forget(&know_store::NodeRef::Entity("ent-1".into()))
        .unwrap();
    assert!(s.search_entities("perativ", &f, 5).unwrap().is_empty());
}

#[test]
fn queries_made_only_of_frequent_terms_are_ordered_by_recency() {
    let (_d, mut s) = store();
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        for i in 0..1200 {
            let body = if i % 10 == 0 {
                format!("comum raro{i}")
            } else {
                "comum frequente".to_owned()
            };
            tx.put_document(&doc(
                v,
                &format!("n{i}.md"),
                &[&body],
                Scope::Personal,
                Taint::NONE,
            ))?;
        }
        Ok(())
    })
    .unwrap();
    let f = ScopeFilter::person(vec![Scope::Personal]);
    assert_eq!(
        s.ranking_for("comum").unwrap(),
        know_store::search::Ranking::Recent
    );
    assert_eq!(
        s.ranking_for("comum raro50").unwrap(),
        know_store::search::Ranking::Bm25
    );
    let h = s.search("comum", &f, 5).unwrap();
    assert_eq!(h.len(), 5);
    assert_eq!(
        h[0].document_path.as_deref(),
        Some("n1199.md"),
        "newest first"
    );
    assert!(h.windows(2).all(|w| w[0].unit_id > w[1].unit_id));
    let r = s.search("comum raro50", &f, 5).unwrap();
    assert_eq!((r.len(), r[0].ranking), (1, "bm25"));
    // the filter still applies on the recency path, beyond the first window
    assert!(
        s.search("comum", &ScopeFilter::agent_default("x"), 5)
            .unwrap()
            .len()
            == 5
    );
    assert!(s
        .search(
            "comum",
            &ScopeFilter::new(vec![Scope::Shared], know_core::Sensitivity::Common),
            5
        )
        .unwrap()
        .is_empty());
}

#[test]
fn secrets_in_paths_headings_tags_and_refs_are_never_stored() {
    use know_core::evidence::{NewEvidence, SourceKind};
    let (_d, mut s) = store();
    let key = "ghp_abcdefghijklmnopqrstuvwxyz0123";
    let pw = "hunter2hunter2xyz";
    // a file whose name holds a secret is refused, not stored under another name
    let r = s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        tx.put_document(&doc(
            v,
            &format!("Notas/{key}.md"),
            &["x"],
            Scope::Personal,
            Taint::NONE,
        ))
    });
    assert!(r.is_err());
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        let mut d = doc(v, "Notas/ok.md", &["texto"], Scope::Personal, Taint::NONE);
        d.blocks.push(know_store::NewBlock {
            block_ref: Some(format!("id-{key}")),
            heading_path: format!("Acesso > password: {pw}"),
            kind: "paragrafo".into(),
            span: (0, 1),
            sha256: String::new(),
        });
        d.tags.push(know_store::NewTag {
            tag: format!("token={pw}"),
            tag_norm: format!("token={pw}"),
            source: "inline",
            span_start: None,
        });
        d.links.push(know_store::NewLink {
            raw: "[[x]]".into(),
            kind: "wikilink",
            target_path: Some(format!("a/{key}.md")),
            heading: Some(format!("token: {pw}")),
            block_ref: Some(key.into()),
            display: None,
            state: "nao_resolvido",
            span: (0, 1),
        });
        tx.put_document(&d)?;
        entity(tx, "ent-s", "Acesso", Scope::Personal);
        let a = assertion(
            tx,
            "ent-s",
            None,
            "acesso",
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "n.md",
            &[],
        );
        tx.add_evidence(
            &a,
            &NewEvidence {
                source_kind: SourceKind::VaultBlock,
                source_ref: format!("Notas/ok.md#^{key}"),
                quote: "acesso".into(),
                source_sha256: "x".into(),
                provenance: know_core::Provenance::VaultOwn,
                taint: Taint::NONE,
                captured_ns: 1,
                expires_ns: None,
                support: 1.0,
            },
        )?;
        tx.add_review(
            "cofre",
            &format!("doc:Notas/{key}.md"),
            &serde_json::json!({}),
        )?;
        Ok(())
    })
    .unwrap();
    s.checkpoint_truncate().unwrap();
    for (f, b) in db_bytes(&s) {
        assert!(!contains(&b, key.as_bytes()), "key in {f}");
        assert!(!contains(&b, pw.as_bytes()), "password in {f}");
    }
}

#[test]
fn derived_assertions_carry_the_union_of_evidence_and_parent_taint() {
    // §14.4: derivation is a union; neither the evidence nor the parents can be laundered away
    use know_core::ExternalKind;
    let (_d, mut s) = store();
    let web = Taint::of(ExternalKind::Web);
    let mail = Taint::of(ExternalKind::Mail);
    let (from_doc, from_asr) = s
        .tx(|tx| {
            let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
            let d = tx.put_document(&doc(v, "clip.md", &["x"], Scope::Personal, web))?;
            entity(tx, "ent-1", "Orla", Scope::Personal);
            let a = assertion(
                tx,
                "ent-1",
                None,
                "derivada do documento",
                AssertionKind::Fact,
                Unconfirmed::Hypothesis,
                Taint::NONE,
                "n.md",
                &[know_store::NodeRef::Document(d)],
            );
            let parent = assertion(
                tx,
                "ent-1",
                None,
                "pai com e-mail",
                AssertionKind::Fact,
                Unconfirmed::Fact,
                mail,
                "m",
                &[],
            );
            let b = assertion(
                tx,
                "ent-1",
                None,
                "derivada de outra afirmação",
                AssertionKind::Lesson,
                Unconfirmed::Hypothesis,
                Taint::NONE,
                "n.md",
                &[know_store::NodeRef::Assertion(parent)],
            );
            Ok((a, b))
        })
        .unwrap();
    assert!(s
        .assertion(&from_doc)
        .unwrap()
        .taint
        .contains(ExternalKind::Web));
    let b = s.assertion(&from_asr).unwrap();
    assert!(b.taint.contains(ExternalKind::Mail));
    // and so the lesson derived from mail can never be confirmed
    let e = s
        .tx(|tx| {
            tx.approve(
                &from_asr,
                know_core::Approval::new(
                    know_core::PersonAction::approve_in_queue("p", 1, know_core::ActionOrigin::Ui)
                        .unwrap(),
                    "derivada de outra afirmação",
                ),
            )
        })
        .unwrap_err();
    assert!(
        matches!(
            e,
            know_store::StoreError::Confirm(know_core::ConfirmError::TaintedDirective)
        ),
        "{e}"
    );
}

#[test]
fn opening_a_database_in_someone_elses_folder_does_not_change_its_mode() {
    let d = tempfile::tempdir().unwrap();
    let shared = d.path().join("compartilhada");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _s = Store::open(&shared.join("outro.db")).unwrap();
    assert_eq!(
        mode(&shared),
        0o755,
        "a folder it did not create keeps its mode"
    );
    assert_eq!(
        mode(&shared.join("outro.db")),
        0o600,
        "the file it created is private"
    );
    // a folder it creates is private
    let _t = Store::open(&d.path().join("nova/sub/mind.db")).unwrap();
    assert_eq!(mode(&d.path().join("nova/sub")), 0o700);
}

#[test]
fn re_upserting_an_entity_never_lowers_its_taint_or_sensitivity_nor_opens_its_scope() {
    use know_core::model::NewEntity;
    use know_core::ExternalKind;
    let (_d, mut s) = store();
    let e = |taint: Taint, sensitivity: Sensitivity| NewEntity {
        kind: "pessoa".into(),
        name: "Ana".into(),
        aliases: vec![],
        scope: Scope::Personal,
        sensitivity,
        taint,
        prov_rank: 1,
    };
    s.tx(|tx| {
        tx.upsert_entity(
            "ent-a",
            &e(Taint::of(ExternalKind::Web), Sensitivity::Sensitive),
        )
    })
    .unwrap();
    // a later source that is clean and common does not wash the entity
    s.tx(|tx| tx.upsert_entity("ent-a", &e(Taint::NONE, Sensitivity::Common)))
        .unwrap();
    let x = s.entity("ent-a").unwrap().unwrap();
    assert!(
        x.taint.contains(ExternalKind::Web),
        "taint accumulates (M12)"
    );
    assert_eq!(
        x.sensitivity,
        Sensitivity::Sensitive,
        "sensitivity never drops (M23)"
    );
    // and it keeps growing
    s.tx(|tx| {
        tx.upsert_entity(
            "ent-a",
            &e(Taint::of(ExternalKind::Mail), Sensitivity::Common),
        )
    })
    .unwrap();
    let x = s.entity("ent-a").unwrap().unwrap();
    assert!(x.taint.contains(ExternalKind::Web) && x.taint.contains(ExternalKind::Mail));
    // nor its scope more open: narrowed (personal to one agent's), never widened nor moved to another context's
    let with_scope = |scope: Scope| NewEntity {
        scope,
        ..e(Taint::NONE, Sensitivity::Common)
    };
    let a1 = Scope::Agent("a1".into());
    s.tx(|tx| tx.upsert_entity("ent-a", &with_scope(a1.clone())))
        .unwrap();
    assert_eq!(s.entity("ent-a").unwrap().unwrap().scope, a1.to_string());
    for wider in [Scope::Personal, Scope::Shared, Scope::Agent("a2".into())] {
        s.tx(|tx| tx.upsert_entity("ent-a", &with_scope(wider.clone())))
            .unwrap();
        assert_eq!(
            s.entity("ent-a").unwrap().unwrap().scope,
            a1.to_string(),
            "{wider}"
        );
    }
    s.tx(|tx| tx.upsert_entity("ent-a", &with_scope(Scope::Pending)))
        .unwrap();
    assert_eq!(s.entity("ent-a").unwrap().unwrap().scope, "pendente");
}

#[test]
fn tombstone_keys_are_keyed_by_a_per_installation_secret_outside_the_database() {
    let (d, mut s) = store();
    let keyf = d.path().join("kalango/mind/mind.db.tombkey");
    assert_eq!(std::fs::metadata(&keyf).unwrap().len(), 32);
    assert_eq!(mode(&keyf), 0o600);
    s.tx(|tx| {
        entity(tx, "ent-t", "Nome Esquecido", Scope::Personal);
        Ok(())
    })
    .unwrap();
    s.forget(&know_store::NodeRef::Entity("ent-t".into()))
        .unwrap();
    let keys: Vec<String> = {
        let mut q = s
            .conn()
            .prepare("SELECT key_sha256 FROM tombstones")
            .unwrap();
        q.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    // a plain hash of the name would let anyone with the file test guesses ("was X ever forgotten?")
    let plain = know_core::sha256_hex(b"entity:nome esquecido");
    assert!(!keys.contains(&plain), "{keys:?}");
    let k = std::fs::read(&keyf).unwrap();
    assert!(keys.contains(&know_core::hmac_sha256_hex(&k, b"entity:nome esquecido")));
    assert!(s.is_tombstoned("entity", "nome esquecido").unwrap());
    // reopening keeps the same key
    drop(s);
    let s = Store::open(&d.path().join("kalango/mind/mind.db")).unwrap();
    assert!(s.is_tombstoned("entity", "nome esquecido").unwrap());
    assert_eq!(std::fs::read(&keyf).unwrap(), k);
}

#[test]
fn reopening_resets_a_loosened_database_file_to_0600() {
    let (d, s) = store();
    drop(s);
    let db = d.path().join("kalango/mind/mind.db");
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _s = Store::open(&db).unwrap();
    assert_eq!(mode(&db), 0o600, "M15");
}

#[test]
fn newest_first_puts_external_content_after_the_persons_own() {
    // §14.14: taint demotes in the ranking, also on the recency path
    use know_core::ExternalKind;
    let (_d, mut s) = store();
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        for i in 0..1200 {
            // the newest 100 are web clippings
            let taint = if i >= 1100 {
                Taint::of(ExternalKind::Web)
            } else {
                Taint::NONE
            };
            tx.put_document(&doc(
                v,
                &format!("n{i}.md"),
                &["comum frequente"],
                Scope::Personal,
                taint,
            ))?;
        }
        Ok(())
    })
    .unwrap();
    let f = ScopeFilter::person(vec![Scope::Personal]);
    assert_eq!(
        s.ranking_for("comum").unwrap(),
        know_store::search::Ranking::Recent
    );
    let h = s.search("comum", &f, 5).unwrap();
    assert_eq!(h.len(), 5);
    assert!(
        h.iter().all(|x| x.taint.is_empty()),
        "the person's own notes come first"
    );
    assert_eq!(h[0].document_path.as_deref(), Some("n1099.md"));
}

fn forget_something(s: &mut Store) {
    s.tx(|tx| {
        entity(tx, "ent-k", "Algo esquecido", Scope::Personal);
        Ok(())
    })
    .unwrap();
    s.forget(&know_store::NodeRef::Entity("ent-k".into()))
        .unwrap();
}

#[test]
fn a_missing_or_foreign_tombstone_key_is_refused_never_replaced() {
    let (d, mut s) = store();
    forget_something(&mut s);
    drop(s);
    let db = d.path().join("kalango/mind/mind.db");
    let keyf = d.path().join("kalango/mind/mind.db.tombkey");
    let good = std::fs::read(&keyf).unwrap();
    // missing (a backup restored without its key): refused, and no new key is made
    std::fs::remove_file(&keyf).unwrap();
    let e = Store::open(&db).err().expect("refused without its key");
    assert!(e.to_string().contains("tombkey"), "{e}");
    assert!(!keyf.exists(), "never replaced by a fresh key");
    // another installation's key, or random bytes: refused
    std::fs::write(&keyf, [7u8; 32]).unwrap();
    std::fs::set_permissions(&keyf, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        Store::open(&db).is_err(),
        "a key whose check does not match"
    );
    // wrong length (M8b)
    std::fs::write(&keyf, &good[..31]).unwrap();
    assert!(Store::open(&db).is_err());
    // a symlink to the right key is not followed (M8d)
    std::fs::remove_file(&keyf).unwrap();
    let elsewhere = d.path().join("chave-em-outro-lugar");
    std::fs::write(&elsewhere, &good).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &keyf).unwrap();
    assert!(Store::open(&db).is_err(), "O_NOFOLLOW");
    // the right key opens it again, and forgotten things stay forgotten
    std::fs::remove_file(&keyf).unwrap();
    std::fs::write(&keyf, &good).unwrap();
    let s = Store::open(&db).unwrap();
    assert!(s.is_tombstoned("entity", "algo esquecido").unwrap());
}

#[test]
fn a_fresh_database_gets_its_own_random_key() {
    let (d1, s1) = store();
    let (d2, s2) = store();
    let k1 = std::fs::read(d1.path().join("kalango/mind/mind.db.tombkey")).unwrap();
    let k2 = std::fs::read(d2.path().join("kalango/mind/mind.db.tombkey")).unwrap();
    assert_eq!((k1.len(), k2.len()), (32, 32));
    assert_ne!(k1, k2, "M8g: every installation has its own key");
    assert_ne!(k1, vec![0u8; 32]);
    // the key lives only in memory while open: temporary tables are never written to a temp file (M8f)
    let ts: i64 = s1
        .conn()
        .query_row("PRAGMA temp_store", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ts, 2, "temp_store = MEMORY");
    drop((s1, s2));
    // a database with no tombstones yet may get a new key if its file is gone (nothing to lose)
    std::fs::remove_file(d1.path().join("kalango/mind/mind.db.tombkey")).unwrap();
    assert!(Store::open(&d1.path().join("kalango/mind/mind.db")).is_ok());
}

#[test]
fn a_tombstone_key_of_the_wrong_length_is_refused_even_on_a_new_database() {
    // M8b on its own: no tombstones and no check value yet, so only the length rule can refuse it
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("mind");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mind.db.tombkey"), [1u8; 31]).unwrap();
    assert!(Store::open(&dir.join("mind.db")).is_err());
    std::fs::write(dir.join("mind.db.tombkey"), [1u8; 33]).unwrap();
    assert!(Store::open(&dir.join("mind.db")).is_err());
}

#[test]
fn tombstones_ignore_whitespace_only_differences() {
    let (_d, mut s) = store();
    forget_something(&mut s);
    assert!(s.is_tombstoned("entity", "algo esquecido").unwrap());
    assert!(
        s.is_tombstoned("entity", "  algo \t esquecido\n").unwrap(),
        "runs of spaces and tabs fold"
    );
}

#[test]
fn a_loosened_tombstone_key_is_tightened_to_0600() {
    let (d, s) = store();
    drop(s);
    let keyf = d.path().join("kalango/mind/mind.db.tombkey");
    std::fs::set_permissions(&keyf, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _s = Store::open(&d.path().join("kalango/mind/mind.db")).unwrap();
    assert_eq!(mode(&keyf), 0o600);
}

#[test]
fn keyword_led_secrets_without_a_known_shape_are_not_stored() {
    let (_d, mut s) = store();
    let secrets = [
        "Hunter2-Inventada-Banco",
        "Tr0ub4dor-e-3",
        "Xq9-cavalo-bateria",
    ];
    s.tx(|tx| {
        entity(tx, "ent-s", "Banco", Scope::Personal);
        assertion(
            tx,
            "ent-s",
            None,
            &format!("a senha do banco é {}", secrets[0]),
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "p",
            &[],
        );
        assertion(
            tx,
            "ent-s",
            None,
            &format!("my password is {}", secrets[1]),
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "p",
            &[],
        );
        assertion(
            tx,
            "ent-s",
            None,
            &format!("chave do wifi: {}", secrets[2]),
            AssertionKind::Fact,
            Unconfirmed::Fact,
            Taint::NONE,
            "p",
            &[],
        );
        Ok(())
    })
    .unwrap();
    s.checkpoint_truncate().unwrap();
    for (f, b) in db_bytes(&s) {
        for x in secrets {
            assert!(!contains(&b, x.as_bytes()), "{x} in {f}");
        }
    }
}

#[test]
fn a_proposal_about_a_forgotten_name_or_saying_forgotten_words_is_never_promoted() {
    let (_d, mut s) = store();
    let pending = |s: &Store, a: &str| {
        s.conn()
            .execute(
                "UPDATE assertions SET scope = 'pendente' WHERE id = ?1",
                [a],
            )
            .unwrap();
    };
    let (words, name, fine, mine, bia) = s
        .tx(|tx| {
            entity(tx, "prop-1", "Ana", Scope::Pending);
            entity(tx, "ent-eu", "Eu", Scope::Personal);
            entity(tx, "ent-bia", "Bia", Scope::Personal);
            let new = |text: &str| {
                assertion(
                    tx,
                    "prop-1",
                    None,
                    text,
                    AssertionKind::Fact,
                    Unconfirmed::Fact,
                    Taint::NONE,
                    "agente:a1",
                    &[],
                )
            };
            let words = new("Toca flauta doce");
            let name = new("Mora em Olinda");
            let fine = new("Gosta de chá");
            let mine = assertion(
                tx,
                "ent-eu",
                None,
                "Toca flauta doce",
                AssertionKind::Fact,
                Unconfirmed::Fact,
                Taint::NONE,
                "pessoa",
                &[],
            );
            Ok((words, name, fine, mine, "ent-bia".to_owned()))
        })
        .unwrap();
    for a in [&words, &name, &fine] {
        pending(&s, a);
    }
    // the person forgets her own words (no review: the proposal is not swept) and a name
    s.forget(&know_store::NodeRef::Assertion(mine)).unwrap();
    s.forget(&know_store::NodeRef::Entity(bia)).unwrap();
    let person = |name: &str| know_core::model::NewEntity {
        kind: "pessoa".into(),
        name: name.into(),
        aliases: vec![],
        scope: Scope::Personal,
        sensitivity: Sensitivity::Common,
        taint: Taint::NONE,
        prov_rank: 1,
    };
    let promote = |s: &mut Store, a: &str, id: &str, name: &str| {
        let e = person(name);
        s.tx(|tx| tx.promote_proposal(a, id, &e))
    };
    let err = promote(&mut s, &words, "ent-ana", "Ana")
        .unwrap_err()
        .to_string();
    assert!(err.contains("forgot"), "{err}");
    let err = promote(&mut s, &name, "ent-bia2", "Bia")
        .unwrap_err()
        .to_string();
    assert!(err.contains("name the person forgot"), "{err}");
    promote(&mut s, &fine, "ent-ana", "Ana").unwrap();
    let scope: String = s
        .conn()
        .query_row("SELECT scope FROM assertions WHERE id = ?1", [&fine], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(scope, "pessoal");
}

#[test]
fn the_stores_search_never_ranks_or_scores_by_what_the_caller_may_not_see() {
    // the same notes and names a caller may see, next to none, many short or many long hidden ones: BM25 counts the
    // whole table, so its order and score would move with them
    let look = |hidden: &str, filter: &ScopeFilter| {
        let (_d, mut s) = store();
        s.tx(|tx| {
            let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
            let visible = [
                "Fulano Fulano Fulano disse que a reunião foi longa demais para todos nós hoje",
                "Fulano mandou o relatório ontem",
                "Fulano",
            ];
            for (i, b) in visible.iter().enumerate() {
                tx.put_document(&doc(
                    v,
                    &format!("v{i}.md"),
                    &[b],
                    Scope::Personal,
                    Taint::NONE,
                ))?;
            }
            entity(
                tx,
                "ent-a",
                "Fulano Fulano Costa Lima Rocha",
                Scope::Personal,
            );
            entity(tx, "ent-b", "Fulano Silva", Scope::Personal);
            let long = "palavra ".repeat(40);
            for i in 0..12 {
                let (text, name) = match hidden {
                    "short" => (format!("Fulano {i}"), format!("Lia {i}")),
                    "long" => (
                        format!("{long} {i}"),
                        format!("Zélia Albuquerque Figueiredo Nascimento Vasconcelos {i}"),
                    ),
                    _ => break,
                };
                let space = Scope::Space("trabalho".into());
                tx.put_document(&doc(
                    v,
                    &format!("h{i}.md"),
                    &[&text],
                    space.clone(),
                    Taint::NONE,
                ))?;
                entity(tx, &format!("ent-h{i}"), &name, space);
            }
            Ok(())
        })
        .unwrap();
        let hits: Vec<(String, f64)> = s
            .search("Fulano", filter, 10)
            .unwrap()
            .into_iter()
            .map(|h| (h.snippet, h.score))
            .collect();
        let names: Vec<String> = s
            .search_entities("Fulano", filter, 10)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        (hits, names)
    };
    let agent = ScopeFilter::agent_default("a1");
    let alone = look("", &agent);
    assert_eq!((alone.0.len(), alone.1.len()), (3, 2), "{alone:?}");
    assert!(alone.0.iter().all(|(_, score)| *score == 0.0), "{alone:?}");
    for hidden in ["short", "long"] {
        assert_eq!(look(hidden, &agent), alone, "{hidden}");
    }
    // the person's ranking counts everything: a score, and an order that moves with the table
    let person = ScopeFilter::person(vec![Scope::Personal, Scope::Space("trabalho".into())]);
    let (hits, _) = look("long", &person);
    assert!(hits.iter().all(|(_, score)| *score != 0.0), "{hits:?}");
}
