//! The invariants of esperado.json / docs/OBSIDIAN.md §10, and the three-way merge corpus (`fusao/`).

mod common;

use common::*;
use know_vault::merge::{merge3, MergeOutcome};
use know_vault::scan::FileKind;
use know_vault::write::{self, Expect, VaultMode, WriteError, WriteHooks, WritePolicy};
use std::cell::Cell;

#[test]
fn b_writing_without_changes_gives_identical_bytes_for_every_note() {
    let (_d, root) = vault();
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let mut n = 0;
    for a in s.files.iter().filter(|a| a.path.ends_with(".md")) {
        let before = std::fs::read(root.join(&a.path)).unwrap();
        // the plan with no edits is the file itself; the swap writes it back through the whole safe path
        write::safe_write(
            &root,
            &a.path,
            &before,
            &Expect::Same(a.sha256.clone()),
            &WriteHooks::default(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(root.join(&a.path)).unwrap(),
            before,
            "{}",
            a.path
        );
        // and the analysis spans cover the text without losing a byte
        if let Some(fm) = &a.frontmatter {
            for p in &fm.props {
                assert!(p.span.0 < p.span.1 && p.span.1 <= before.len());
            }
        }
        n += 1;
    }
    assert!(n >= 28, "{n}");
    // no temporary file left behind
    let snap = snapshot(&root);
    assert!(snap.keys().all(|k| !k.ends_with(".kalango-tmp")));
}

#[test]
fn c_editing_a_kalango_key_changes_only_its_lines() {
    let (_d, root) = vault();
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let mut n = 0;
    for a in s.files.iter().filter(|a| a.properties_editable()) {
        let text = std::fs::read_to_string(root.join(&a.path)).unwrap();
        let has = a
            .frontmatter
            .as_ref()
            .and_then(|f| f.get("kalango-estado"))
            .is_some();
        let edited =
            know_vault::generate::set_kalango_property(&text, "kalango-estado", "hipótese")
                .unwrap();
        let old: Vec<&str> = text.split_inclusive('\n').collect();
        let new: Vec<&str> = edited.split_inclusive('\n').collect();
        if has {
            assert_eq!(old.len(), new.len(), "{}", a.path);
            let diff: Vec<usize> = (0..old.len()).filter(|&i| old[i] != new[i]).collect();
            assert!(diff.len() <= 1, "{}: {diff:?}", a.path);
            if let Some(&i) = diff.first() {
                assert!(
                    old[i].starts_with("kalango-estado:")
                        && new[i].starts_with("kalango-estado: hipótese")
                );
            }
        } else {
            assert_eq!(
                new.len(),
                old.len()
                    + 1
                    + if a.frontmatter.as_ref().unwrap().span.is_none() {
                        2
                    } else {
                        0
                    },
                "{}",
                a.path
            );
            let added: Vec<&&str> = new.iter().filter(|l| !old.contains(l)).collect();
            assert!(
                added
                    .iter()
                    .all(|l| l.starts_with("kalango-estado: hipótese") || l.trim_end() == "---"),
                "{}: {added:?}",
                a.path
            );
            // the BOM and the line endings are those of the file
            assert_eq!(edited.starts_with('\u{feff}'), a.bom);
            if a.line_ending == "crlf" {
                assert!(edited.split_inclusive('\n').all(|l| l.ends_with("\r\n")));
            }
        }
        n += 1;
    }
    assert!(n >= 20, "{n}");
    // notes whose properties are not editable are not edited
    for p in ["Notas/Frontmatter quebrado.md", "Notas/YAML com âncoras.md"] {
        let text = std::fs::read_to_string(root.join(p)).unwrap();
        assert!(
            know_vault::generate::set_kalango_property(&text, "kalango-id", "x").is_err(),
            "{p}"
        );
    }
}

#[test]
fn d_default_mode_never_writes_outside_kalango() {
    let (_d, root) = vault();
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let mut pol = WritePolicy::new(VaultMode::KalangoFolder, s.config.open_files.clone());
    pol.quiet_ns = 0;
    for a in &s.files {
        let r = write::check(&pol, &a.path, Some(a), true, i64::MAX);
        if a.path.starts_with("Kalango/") {
            if a.generated.as_ref().is_some_and(|g| !g.own) {
                assert!(
                    matches!(r, Err(WriteError::Refused("outra_instalacao"))),
                    "{}",
                    a.path
                );
            }
        } else {
            assert!(
                matches!(r, Err(WriteError::Refused("fora_de_kalango"))),
                "{}: {r:?}",
                a.path
            );
        }
    }
    // read-only mode refuses everything; hidden and escaping paths are never valid
    let ro = WritePolicy::new(VaultMode::ReadOnly, Default::default());
    assert!(matches!(
        write::check(&ro, "Kalango/x.md", None, false, 0),
        Err(WriteError::Refused("modo_leitura"))
    ));
    for bad in [
        "../fora.md",
        "/etc/passwd",
        "Kalango/../Projetos/Orla.md",
        ".obsidian/app.json",
        "Kalango/.x.md",
    ] {
        assert!(
            matches!(
                write::check(&pol, bad, None, false, 0),
                Err(WriteError::Unsafe(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn e_swap_aborts_when_the_file_changes_in_the_middle() {
    let (_d, root) = vault();
    let rel = "Kalango/Entidades/Projeto/Orla (Kalango).md";
    let orig = std::fs::read(root.join(rel)).unwrap();
    let sha = know_core::sha256_hex(&orig);
    let person =
        b"---\nkalango-gerado: true\n---\n# Orla\n\nA pessoa escreveu isto agora.\n".to_vec();
    let fired = Cell::new(false);
    let hook = || {
        // the person saves between the comparison and the rename
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(root.join(rel), &person).unwrap();
        fired.set(true);
    };
    let r = write::safe_write(
        &root,
        rel,
        b"versao do motor\n",
        &Expect::Same(sha.clone()),
        &WriteHooks {
            before_rename: Some(&hook),
            ..Default::default()
        },
    );
    assert!(fired.get());
    assert!(matches!(r, Err(WriteError::Changed)), "{r:?}");
    assert_eq!(
        std::fs::read(root.join(rel)).unwrap(),
        person,
        "nothing of the person's is lost"
    );
    assert!(!root
        .join("Kalango/Entidades/Projeto/.Orla (Kalango).md.kalango-tmp")
        .exists());
    // replanning from the new version works
    let new_sha = know_core::sha256_hex(&person);
    write::safe_write(
        &root,
        rel,
        b"replanejado\n",
        &Expect::Same(new_sha),
        &WriteHooks::default(),
    )
    .unwrap();
    // a stale plan is refused before anything is written
    assert!(matches!(
        write::safe_write(&root, rel, b"x", &Expect::Same(sha), &WriteHooks::default()),
        Err(WriteError::Changed)
    ));
    assert!(matches!(
        write::safe_write(&root, rel, b"x", &Expect::Absent, &WriteHooks::default()),
        Err(WriteError::Changed)
    ));
}

#[test]
fn writes_refuse_symlinks_anywhere_on_the_path() {
    let (d, root) = vault();
    let outside = d.path().join("fora");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("alvo.md"), b"de fora").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("Kalango/Link")).unwrap();
    let r = write::safe_write(
        &root,
        "Kalango/Link/alvo.md",
        b"x",
        &Expect::Same(know_core::sha256_hex(b"de fora")),
        &WriteHooks::default(),
    );
    assert!(matches!(r, Err(WriteError::Unsafe(_))), "{r:?}");
    std::os::unix::fs::symlink(outside.join("alvo.md"), root.join("Kalango/arquivo.md")).unwrap();
    let r = write::safe_write(
        &root,
        "Kalango/arquivo.md",
        b"x",
        &Expect::Same(know_core::sha256_hex(b"de fora")),
        &WriteHooks::default(),
    );
    assert!(matches!(r, Err(WriteError::Unsafe(_))), "{r:?}");
    assert_eq!(std::fs::read(outside.join("alvo.md")).unwrap(), b"de fora");
}

#[test]
fn three_way_merge_corpus() {
    let dir = corpus().join("fusao");
    let mut cases: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    cases.sort();
    assert_eq!(cases.len(), 3);
    for c in cases {
        let rd = |n: &str| std::fs::read_to_string(c.join(n)).unwrap();
        let exp: serde_json::Value = serde_json::from_str(&rd("esperado.json")).unwrap();
        let r = merge3(&rd("base.md"), &rd("nossa.md"), &rd("deles.md"));
        let name = c.file_name().unwrap().to_string_lossy().into_owned();
        let (result, on_disk, proposal) = match &r.outcome {
            MergeOutcome::Merged(m) => ("fundido", m.clone(), false),
            MergeOutcome::PersonWins { proposal } => {
                ("versao_da_pessoa", rd("deles.md"), proposal.is_some())
            }
        };
        assert_eq!(result, exp["resultado"], "{name}");
        assert_eq!(on_disk, rd("esperado.md"), "{name}");
        assert_eq!(
            proposal,
            exp["proposta_pendente"].as_bool().unwrap(),
            "{name}"
        );
        let want: Vec<String> = exp["pedidos_na_fila"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(r.requests, want, "{name}");
        assert!(
            !on_disk.contains("<<<<<<<"),
            "{name}: no conflict markers ever"
        );
    }
}

#[test]
fn kalango_estado_on_disk_never_changes_the_database() {
    use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
    use know_core::{
        ActionOrigin, PersonAction, Provenance, Scope, Sensitivity, Taint, Unconfirmed, Validity,
    };
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("cofre");
    std::fs::create_dir_all(root.join("Projetos")).unwrap();
    std::fs::write(root.join("Projetos/Leia-me.md"), "# Leia-me\n").unwrap();
    let mut st = store(d.path());
    let opts = import_opts();
    let sopts = know_vault::ScanOptions::new(INSTANCE);
    know_vault::sync::sync(&mut st, &root, &sopts, &opts).unwrap();
    let hyp = st
        .tx(|tx| {
            tx.upsert_entity(
                "ent-tecido",
                &NewEntity {
                    kind: "projeto".into(),
                    name: "Tecido".into(),
                    aliases: vec![],
                    scope: Scope::Personal,
                    sensitivity: Sensitivity::Common,
                    taint: Taint::NONE,
                    prov_rank: 0,
                },
            )?;
            let a = NewAssertion {
                subject_id: "ent-tecido".into(),
                predicate: Predicate::RelatedTo,
                label: None,
                object: Object::None,
                text: "Talvez seja usada no Orla".into(),
                status: Unconfirmed::Hypothesis,
                kind: know_core::AssertionKind::Fact,
                validity: Validity::recorded_now(),
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                taint: Taint::NONE,
            };
            let h = tx.insert_assertion(&a, &[], &[])?;
            let action = PersonAction::remember_typed(
                "pessoa",
                5,
                ActionOrigin::InteractiveCli,
                Provenance::User,
                Taint::NONE,
            )
            .unwrap();
            tx.remember(
                action,
                &NewAssertion {
                    text: "É uma biblioteca de mapas".into(),
                    status: Unconfirmed::Fact,
                    ..a
                },
            )?;
            Ok(h)
        })
        .unwrap();
    let vault_id = st.vaults().unwrap()[0].id;
    let s = know_vault::scan(&root, &sopts).unwrap();
    let mut pol = WritePolicy::new(VaultMode::KalangoFolder, Default::default());
    pol.quiet_ns = 0;
    let rep = know_vault::export::export_to_vault(
        &mut st,
        &s,
        vault_id,
        INSTANCE,
        &pol,
        Default::default(),
    )
    .unwrap();
    assert_eq!(
        rep.written,
        vec!["Kalango/Entidades/Projeto/Tecido.md"],
        "{rep:?}"
    );
    let p = root.join("Kalango/Entidades/Projeto/Tecido.md");
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("kalango-estado: confirmado"));
    assert!(text.contains("(hipótese 0,00) ^c-") || text.contains("(hipótese"));
    let first = know_vault::sync::sync(&mut st, &root, &sopts, &opts).unwrap();
    assert_eq!(first.import.added, 1);
    assert!(st
        .reviews()
        .unwrap()
        .iter()
        .all(|r| !r.detail_json.contains("editada_pela_pessoa")));
    // the person (or a clipping template) writes "confirmado" everywhere by hand
    let forged = text
        .replace("hipótese", "confirmado")
        .replace("kalango-confianca: 1.00", "kalango-confianca: 0.99");
    std::fs::write(&p, forged).unwrap();
    let before = st.stats().unwrap();
    let r = know_vault::sync::sync(&mut st, &root, &sopts, &opts).unwrap();
    assert_eq!(r.import.changed, 1);
    let after = st.stats().unwrap();
    assert_eq!(
        before.confirmed, after.confirmed,
        "no state changed in the database"
    );
    assert_eq!(
        st.assertion(&hyp).unwrap().status,
        know_core::Status::Hypothesis
    );
    let rv: Vec<_> = st
        .reviews()
        .unwrap()
        .into_iter()
        .filter(|r| r.detail_json.contains("editada_pela_pessoa"))
        .collect();
    assert_eq!(rv.len(), 1);
    assert!(
        rv[0].detail_json.contains("pedido_estado"),
        "{}",
        rv[0].detail_json
    );
    assert!(
        rv[0].detail_json.contains("correcao_da_pessoa"),
        "{}",
        rv[0].detail_json
    );
    // generated note kind
    let s = know_vault::scan(&root, &sopts).unwrap();
    assert_eq!(
        s.file("Kalango/Entidades/Projeto/Tecido.md").unwrap().kind,
        FileKind::Generated
    );
}

#[test]
fn delimited_section_only_with_the_option_and_only_between_markers() {
    let (_d, root) = vault();
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let a = s.file("Pessoas/Bruno Siqueira.md").unwrap();
    let before = std::fs::read_to_string(root.join(&a.path)).unwrap();
    let lines = vec!["- Ligado a [[Projetos/Orla]] (fato) ^c-9f9f9f".to_owned()];
    let mut pol = WritePolicy::new(VaultMode::KalangoFolder, Default::default());
    pol.quiet_ns = 0;
    // default mode: refused
    assert!(matches!(
        write::write_person_section(&root, a, &lines, false, &pol, i64::MAX),
        Err(WriteError::Refused(_))
    ));
    assert_eq!(std::fs::read_to_string(root.join(&a.path)).unwrap(), before);
    pol.mode = VaultMode::PersonNotes;
    let new = write::write_person_section(&root, a, &lines, false, &pol, i64::MAX).unwrap();
    assert!(new.starts_with(&before));
    assert_eq!(std::fs::read_to_string(root.join(&a.path)).unwrap(), new);
    // a plan from the old bytes is refused: the note changed
    assert!(matches!(
        write::write_person_section(&root, a, &lines, true, &pol, i64::MAX),
        Err(WriteError::Changed)
    ));
    // the person deletes the end marker: the engine stops
    let broken = new.replace("%% kalango:fim %%\n", "");
    std::fs::write(root.join(&a.path), &broken).unwrap();
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let a = s.file("Pessoas/Bruno Siqueira.md").unwrap();
    assert!(matches!(
        write::write_person_section(&root, a, &lines, true, &pol, i64::MAX),
        Err(WriteError::Refused("marcador_removido"))
    ));
    assert_eq!(std::fs::read_to_string(root.join(&a.path)).unwrap(), broken);
    // notes the engine must never write stay refused even with the option on
    let m = s.file("Notas/Marcadores de merge.md").unwrap();
    assert!(matches!(
        write::write_person_section(&root, m, &lines, false, &pol, i64::MAX),
        Err(WriteError::Refused(_))
    ));
}

#[test]
fn a_folder_swapped_for_a_symlink_mid_write_never_sends_the_write_outside() {
    let (d, root) = vault();
    let outside = d.path().join("fora");
    std::fs::create_dir_all(&outside).unwrap();
    let rel = "Kalango/Entidades/Projeto/Orla (Kalango).md";
    let orig = std::fs::read(root.join(rel)).unwrap();
    // the attacker prepares the same bytes outside so a path-based plan would match
    std::fs::write(outside.join("Orla (Kalango).md"), &orig).unwrap();
    let folder = root.join("Kalango/Entidades/Projeto");
    let hook = || {
        std::fs::rename(&folder, root.join("Kalango/Entidades/Projeto.antes")).unwrap();
        std::os::unix::fs::symlink(&outside, &folder).unwrap();
    };
    let r = write::safe_write(
        &root,
        rel,
        b"nova versao do motor\n",
        &Expect::Same(know_core::sha256_hex(&orig)),
        &WriteHooks {
            after_walk: Some(&hook),
            ..Default::default()
        },
    );
    assert_eq!(
        std::fs::read(outside.join("Orla (Kalango).md")).unwrap(),
        orig,
        "nothing written outside: {r:?}"
    );
    assert!(
        std::fs::read_dir(&outside).unwrap().count() == 1,
        "no temp file left outside"
    );
}

#[test]
fn the_target_becoming_a_symlink_before_the_rename_is_refused() {
    let (d, root) = vault();
    let outside = d.path().join("alvo-de-fora.md");
    std::fs::write(&outside, b"de fora").unwrap();
    let rel = "Kalango/Entidades/Projeto/Orla (Kalango).md";
    let orig = std::fs::read(root.join(rel)).unwrap();
    let hook = || {
        std::fs::remove_file(root.join(rel)).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(rel)).unwrap();
    };
    let r = write::safe_write(
        &root,
        rel,
        b"motor\n",
        &Expect::Same(know_core::sha256_hex(&orig)),
        &WriteHooks {
            before_rename: Some(&hook),
            ..Default::default()
        },
    );
    assert!(matches!(r, Err(WriteError::Unsafe(_))), "M10: {r:?}");
    assert_eq!(std::fs::read(&outside).unwrap(), b"de fora");
    assert!(
        std::fs::symlink_metadata(root.join(rel))
            .unwrap()
            .file_type()
            .is_symlink(),
        "not replaced"
    );
}
