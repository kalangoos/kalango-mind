//! Mirror of the database into `Kalango/` (docs/OBSIDIAN.md §7) and the JSON export (PLANO §13.10).
//!
//! Only knowledge entities are mirrored (not the entities that stand for the vault's own notes). Items with taint
//! or `sensivel` are left out by default. A generated note the person edited is merged in three ways; on overlap
//! her version stays and ours becomes a proposal in the review queue.

use crate::generate::{self, Claim, EntityNote};
use crate::merge::{self, MergeOutcome};
use crate::scan::VaultScan;
use crate::write::{self, Expect, WriteError, WriteHooks, WritePolicy};
use know_core::{Sensitivity, Status, Taint};
use know_store::{Store, StoreError};
use rusqlite::OptionalExtension;

#[derive(Clone, Copy, Debug, Default)]
pub struct ExportOptions {
    pub include_tainted: bool,
    pub include_sensitive: bool,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ExportReport {
    pub written: Vec<String>,
    pub merged: Vec<String>,
    pub unchanged: usize,
    pub proposals: Vec<String>,
    pub deferred: Vec<(String, String)>,
    pub refused: Vec<(String, String)>,
    pub left_out_items: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Write(#[from] WriteError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

const NOTE_KINDS: &[&str] = &["nota", "anexo", "quadro", "desenho"];

/// The `^c-…` block id of an assertion in a generated note.
pub fn claim_id(assertion_id: &str) -> String {
    format!("c-{}", &know_core::sha256_hex(assertion_id.as_bytes())[..6])
}

fn date_label(ns: i64) -> String {
    // civil date from days since the epoch (inverse of days_from_civil)
    let z = ns.div_euclid(know_core::time::DAY) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}/{m:02}/{y}")
}

/// Entity notes the database would write now.
pub fn plan_notes(
    store: &Store,
    opts: ExportOptions,
) -> Result<(Vec<EntityNote>, usize), ExportError> {
    let mut st = store.conn().prepare(
        "SELECT id, kind, name FROM entities WHERE merged_into IS NULL ORDER BY name, id",
    )?;
    let ents: Vec<(String, String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut notes = Vec::new();
    let mut left_out = 0;
    for (id, kind, name) in ents {
        if NOTE_KINDS.contains(&kind.as_str()) {
            continue;
        }
        let e = store
            .entity(&id)?
            .ok_or_else(|| StoreError::NotFound(id.clone()))?;
        if (!e.taint.is_empty() && !opts.include_tainted)
            || (e.sensitivity >= Sensitivity::Sensitive && !opts.include_sensitive)
        {
            left_out += 1;
            continue;
        }
        let mut claims = Vec::new();
        let mut best = Status::Hypothesis;
        let mut conf: f64 = 0.0;
        let mut confirmed_on = None;
        for aid in store.assertions_about(&id)? {
            let a = store.assertion(&aid)?;
            if a.subject_id != id
                || a.retracted_ns.is_some()
                || a.kind == know_core::AssertionKind::Link
            {
                continue;
            }
            if (a.taint != Taint::NONE && !opts.include_tainted)
                || (a.sensitivity >= Sensitivity::Sensitive && !opts.include_sensitive)
            {
                left_out += 1;
                continue;
            }
            if a.status == Status::Confirmed {
                best = Status::Confirmed;
                let at: Option<i64> = store
                    .conn()
                    .query_row(
                        "SELECT approved_ns FROM assertions WHERE id = ?1",
                        [&aid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                confirmed_on = at.map(date_label);
            } else if a.status == Status::Fact && best != Status::Confirmed {
                best = Status::Fact;
            }
            conf = conf.max(a.confidence);
            claims.push(Claim {
                id: claim_id(&a.id),
                text: a.text.clone(),
                status: a.status,
                confidence: a.confidence,
                source: None,
            });
        }
        if claims.is_empty() {
            continue;
        }
        notes.push(EntityNote {
            kalango_id: id,
            kind,
            title: name,
            status: best,
            confidence: if best == Status::Confirmed { 1.0 } else { conf },
            sources: Vec::new(),
            aliases: e.aliases,
            confirmed_on,
            claims,
        });
    }
    Ok((notes, left_out))
}

/// Writes the mirror into `Kalango/Entidades/<Tipo>/<Nome>.md` of the scanned vault.
pub fn export_to_vault(
    store: &mut Store,
    scan: &VaultScan,
    vault_id: i64,
    instance: &str,
    policy: &WritePolicy,
    opts: ExportOptions,
) -> Result<ExportReport, ExportError> {
    let (notes, left_out) = plan_notes(store, opts)?;
    let mut rep = ExportReport {
        left_out_items: left_out,
        ..Default::default()
    };
    let now = know_core::time::now_ns();
    for n in notes {
        // where this entity's note already is (ours, by kalango-id), or a new name nobody uses
        let existing = scan.files.iter().find(|a| {
            a.generated
                .as_ref()
                .is_some_and(|g| g.own && g.kalango_id.as_deref() == Some(n.kalango_id.as_str()))
        });
        let rel = match existing {
            Some(a) => a.path.clone(),
            None => {
                let folder = generate::clean_name(&{
                    let mut k = n.kind.clone();
                    if let Some(f) = k.get_mut(0..1) {
                        f.make_ascii_uppercase();
                    }
                    k
                });
                let name = generate::note_name(&n.title, |c| scan.index.name_taken(c));
                format!("Kalango/Entidades/{folder}/{name}.md")
            }
        };
        let ours = generate::render(&n, instance);
        let exists = scan.root.join(&rel).exists();
        if let Err(e) = write::check(policy, &rel, existing, exists, now) {
            match e {
                WriteError::Deferred(r) => rep.deferred.push((rel, r.to_owned())),
                WriteError::Refused(r) => rep.refused.push((rel, r.to_owned())),
                other => return Err(other.into()),
            }
            continue;
        }
        let disk = std::fs::read(scan.root.join(&rel)).ok();
        let (to_write, expect, merged) = match &disk {
            None => (ours.clone(), Expect::Absent, false),
            Some(d) if d == ours.as_bytes() => {
                rep.unchanged += 1;
                continue;
            }
            Some(d) => {
                let sha = know_core::sha256_hex(d);
                let base = store.vault_write_base(vault_id, &rel)?;
                match base {
                    Some(b) if &b == d => (ours.clone(), Expect::Same(sha), false),
                    base => {
                        let b = base
                            .map(|b| String::from_utf8_lossy(&b).into_owned())
                            .unwrap_or_default();
                        let theirs = String::from_utf8_lossy(d).into_owned();
                        let r = merge::merge3(&b, &ours, &theirs);
                        match r.outcome {
                            MergeOutcome::Merged(m) => {
                                let m = generate::rehash(&m).unwrap_or(m);
                                (m, Expect::Same(sha), true)
                            }
                            MergeOutcome::PersonWins { proposal } => {
                                store.tx(|tx| {
                                    tx.add_review(
                                        "cofre",
                                        &format!("doc:{rel}"),
                                        &serde_json::json!({
                                            "motivo": "proposta_de_fusao",
                                            "proposta": proposal,
                                            "pedidos": r.requests,
                                        }),
                                    )
                                })?;
                                rep.proposals.push(rel);
                                continue;
                            }
                        }
                    }
                }
            }
        };
        match write::safe_write(
            &scan.root,
            &rel,
            to_write.as_bytes(),
            &expect,
            &WriteHooks::default(),
        ) {
            Ok(_) => {
                store.tx(|tx| {
                    tx.record_vault_write(vault_id, &rel, to_write.as_bytes())?;
                    // which entity this mirror shows: forgetting it finds the file even before any sync
                    tx.set_vault_write_entity(vault_id, &rel, &n.kalango_id)
                })?;
                if merged {
                    rep.merged.push(rel);
                } else {
                    rep.written.push(rel);
                }
            }
            Err(WriteError::Changed) => rep.deferred.push((rel, "mudou_durante_a_escrita".into())),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(rep)
}

/// Everything the person may take with her, as JSON (without tainted items unless asked).
pub fn export_json(store: &Store, opts: ExportOptions) -> Result<serde_json::Value, ExportError> {
    let (notes, left_out) = plan_notes(store, opts)?;
    let entities: Vec<serde_json::Value> = notes
        .iter()
        .map(|n| {
            serde_json::json!({
                "id": n.kalango_id,
                "tipo": n.kind,
                "nome": n.title,
                "aliases": n.aliases,
                "afirmacoes": n.claims.iter().map(|c| serde_json::json!({
                    "id": c.id, "texto": c.text, "estado": generate::status_label(c.status), "confianca": c.confidence,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(
        serde_json::json!({ "versao": 1, "entidades": entities, "itens_deixados_de_fora": left_out }),
    )
}
