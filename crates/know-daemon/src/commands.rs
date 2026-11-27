//! The commands of `kalango-mind`, executed against a store: by the CLI itself when the service is not running, or
//! by `kalango-knowd` for the CLI (the same code both ways, so the two never disagree).

use clap::{Parser, Subcommand};
use know_core::i18n::{tr, trf};
use know_core::{Scope, ScopeFilter};
use know_store::{NodeRef, Store};
use know_vault::import::ImportOptions;
use know_vault::write::{VaultMode, WritePolicy};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "kalango-mind", version, about = tr("Kalango Mind: the knowledge of your agents, on your machine"))]
pub struct Cli {
    /// Database file (default: $XDG_DATA_HOME/kalango/mind/mind.db).
    #[arg(long, global = true, help = tr("Database file (default: $XDG_DATA_HOME/kalango/mind/mind.db)"))]
    pub db: Option<PathBuf>,
    #[arg(long, global = true, help = tr("Print JSON instead of text"))]
    pub json: bool,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    #[command(about = tr("Create the database (and the default vault folder)"))]
    Init {
        #[arg(long, help = tr("Vault folder (default: ~/Documentos/Kalango Mind)"))]
        vault: Option<PathBuf>,
    },
    #[command(about = tr("Obsidian vault: import, export, sync"))]
    Vault {
        #[command(subcommand)]
        cmd: VaultCmd,
    },
    #[command(about = tr("Search the text of your notes"))]
    Search {
        query: String,
        #[arg(long, default_value_t = 10, help = tr("Maximum number of results"))]
        limit: usize,
    },
    #[command(about = tr("Show a note, an entity or an assertion"))]
    Show { target: String },
    #[command(about = tr("Forget a note, an entity or an assertion, and everything derived only from it"))]
    Forget {
        target: String,
        #[arg(long, help = tr("Do not ask for confirmation"))]
        yes: bool,
        #[arg(long, help = tr("Only show what would be forgotten"))]
        preview: bool,
    },
    #[command(about = tr("Counts and size of the database"))]
    Stats,
    #[command(about = tr("Whether the service answered this command"))]
    Status,
    /// Test only (feature `test-hooks`, never built into the released service): panics inside the command.
    #[cfg(feature = "test-hooks")]
    #[command(hide = true)]
    TestPanic {
        #[arg(long)]
        fatal: bool,
    },
    #[command(about = tr("The agent's current Memória"))]
    Memoria {
        #[command(subcommand)]
        cmd: MemoriaCmd,
    },
    #[command(about = tr("Confirm an item with the token the app shows you"))]
    Confirmar {
        review: String,
        /// Read from stdin by `kalango-mind` (the flag is for the person's session and for tests).
        #[arg(long, hide = true, help = tr("One-time token from the person's session"))]
        token: Option<String>,
    },
    #[command(about = tr("Remember something (it waits for your confirmation in the app)"))]
    Remember {
        text: String,
        #[arg(long, help = tr("What it is about (entity name)"))]
        about: String,
        #[arg(long, default_value = "conceito", help = tr("Kind of the entity"))]
        kind: String,
        #[arg(long, help = tr("The text was pasted from elsewhere: it goes to the review queue"))]
        pasted: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum MemoriaCmd {
    #[command(about = tr("Import memoria.json (or memoria.bin) as records; running it again only brings changes"))]
    Importar {
        #[arg(long, help = tr("Folder of the Memória (default: $XDG_DATA_HOME/kalango)"))]
        dir: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub enum VaultCmd {
    #[command(about = tr("Index a vault folder (reading never changes it)"))]
    Import {
        dir: PathBuf,
        #[arg(long, default_value = "pasta_kalango", help = tr("leitura | pasta_kalango | notas_da_pessoa"))]
        mode: String,
        #[arg(long, help = tr("Index even with more than 20 000 notes"))]
        allow_large: bool,
    },
    #[command(about = tr("Bring the database up to date with the vaults"))]
    Sync {
        dir: Option<PathBuf>,
        #[arg(long, help = tr("Index even with more than 20 000 notes"))]
        allow_large: bool,
    },
    #[command(about = tr("Write the knowledge into Kalango/ of the vault, or as JSON"))]
    Export {
        dir: Option<PathBuf>,
        #[arg(long, help = tr("Also write the JSON export to this file"))]
        json_file: Option<PathBuf>,
        #[arg(long, help = tr("Include items with external content (taint)"))]
        include_tainted: bool,
        #[arg(long, help = tr("Include sensitive items"))]
        include_sensitive: bool,
    },
}

type Res<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn default_vault() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Documentos").join("Kalango Mind")
}

fn instance(st: &mut Store) -> Res<String> {
    if let Some(i) = st.meta("instance_id").map_err(err)? {
        return Ok(i);
    }
    let id = format!("inst-{}", &know_core::ids::new_id("x")[2..10]);
    st.tx(|tx| tx.set_meta("instance_id", &id)).map_err(err)?;
    Ok(id)
}

thread_local! {
    static OUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn print(cli: &Cli, json: serde_json::Value, text: String) {
    let s = if cli.json {
        serde_json::to_string_pretty(&json).unwrap_or_default()
    } else {
        text
    };
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        o.push_str(&s);
        o.push('\n');
    });
}

fn person_filter(st: &Store) -> Res<ScopeFilter> {
    let mut s = st.all_scopes().map_err(err)?;
    if !s.contains(&Scope::Personal) {
        s.push(Scope::Personal);
    }
    Ok(ScopeFilter::person(s))
}

fn import_opts(mode: &str, inst: &str) -> Res<ImportOptions> {
    let m = VaultMode::parse(mode)
        .ok_or_else(|| trf("Unknown mode: {mode}", &[("mode", mode.into())]))?;
    Ok(ImportOptions {
        scope: Scope::Personal,
        mode: m.as_str(),
        instance_id: inst.to_owned(),
    })
}

fn report_import(cli: &Cli, r: &know_vault::sync::SyncReport) {
    let i = &r.import;
    let text = trf(
        "{added} new, {changed} changed, {unchanged} unchanged, {removed} removed; {assertions} links as facts, {quarantined} excerpts in quarantine, {reviews} items in the review queue, {ignored} ignored, {errors} errors",
        &[
            ("added", i.added.to_string()),
            ("changed", i.changed.to_string()),
            ("unchanged", i.unchanged.to_string()),
            ("removed", i.removed.to_string()),
            ("assertions", i.assertions.to_string()),
            ("quarantined", i.quarantined.to_string()),
            ("reviews", i.reviews.to_string()),
            ("ignored", i.ignored.to_string()),
            ("errors", i.errors.len().to_string()),
        ],
    );
    let mut text = text;
    for (p, e) in &i.errors {
        text.push_str(&format!(
            "\n  {}",
            trf(
                "could not read {path}: {error}",
                &[("path", p.clone()), ("error", e.clone())]
            )
        ));
    }
    for (a, b) in &r.renamed {
        text.push_str(&format!(
            "\n  {}",
            trf(
                "renamed our note {from} to {to}",
                &[("from", a.clone()), ("to", b.clone())]
            )
        ));
    }
    print(cli, serde_json::to_value(r).unwrap_or_default(), text);
}

fn scan_opts(inst: &str, allow_large: bool) -> know_vault::ScanOptions {
    let mut o = know_vault::ScanOptions::new(inst);
    o.allow_large = allow_large;
    o
}

fn sync_one(cli: &Cli, st: &mut Store, dir: &Path, mode: &str, allow_large: bool) -> Res<()> {
    let inst = instance(st)?;
    let r = know_vault::sync::sync(
        st,
        dir,
        &scan_opts(&inst, allow_large),
        &import_opts(mode, &inst)?,
    )
    .map_err(|e| match e {
        know_vault::sync::SyncError::Scan(know_vault::scan::ScanError::NeedsConfirmation {
            notes,
            ..
        }) => trf(
            "The vault has {notes} notes; run again with --allow-large to index it",
            &[("notes", notes.to_string())],
        ),
        e => err(e),
    })?;
    report_import(cli, &r);
    Ok(())
}

/// Resolves what the person typed (an id, or a vault path) to a node.
fn resolve_target(st: &Store, t: &str) -> Res<NodeRef> {
    if t.starts_with("ent-") && st.entity(t).map_err(err)?.is_some() {
        return Ok(NodeRef::Entity(t.into()));
    }
    if t.starts_with("asr-") {
        return Ok(NodeRef::Assertion(t.into()));
    }
    if t.starts_with("qua-") && st.quarantine().map_err(err)?.iter().any(|q| q.id == t) {
        return Ok(NodeRef::Quarantine(t.into()));
    }
    for v in st.vaults().map_err(err)? {
        let rel = Path::new(t)
            .strip_prefix(&v.root)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| t.to_owned());
        if let Some(d) = st.document_by_path(v.id, &rel).map_err(err)? {
            return Ok(NodeRef::Document(d.id));
        }
    }
    Err(trf("Nothing found for {target}", &[("target", t.into())]))
}

fn run(cli: &Cli, store: &mut Store, ctx: &Ctx) -> Res<()> {
    match &cli.cmd {
        Cmd::Init { vault } => {
            let st = &mut *store;
            let inst = instance(st)?;
            let v = vault.clone().unwrap_or_else(default_vault);
            if !v.exists() {
                std::fs::create_dir_all(&v).map_err(err)?;
            }
            st.tx(|tx| tx.set_meta("default_vault", &v.to_string_lossy()))
                .map_err(err)?;
            print(
                cli,
                serde_json::json!({ "db": st.path(), "instance_id": inst, "vault": v }),
                trf(
                    "Database at {db}; vault at {vault} (the engine writes only in Kalango/ inside it)",
                    &[("db", st.path().display().to_string()), ("vault", v.display().to_string())],
                ),
            );
        }
        Cmd::Vault { cmd } => {
            let st = &mut *store;
            match cmd {
                VaultCmd::Import {
                    dir,
                    mode,
                    allow_large,
                } => sync_one(cli, st, dir, mode, *allow_large)?,
                VaultCmd::Sync { dir, allow_large } => {
                    let targets: Vec<(PathBuf, String)> = match dir {
                        Some(d) => vec![(d.clone(), "pasta_kalango".into())],
                        None => st
                            .vaults()
                            .map_err(err)?
                            .into_iter()
                            .map(|v| (PathBuf::from(v.root), v.mode))
                            .collect(),
                    };
                    if targets.is_empty() {
                        return Err(tr(
                            "No vault imported yet: use `kalango-mind vault import <folder>`",
                        )
                        .into());
                    }
                    for (d, m) in targets {
                        sync_one(cli, st, &d, &m, *allow_large)?;
                    }
                }
                VaultCmd::Export {
                    dir,
                    json_file,
                    include_tainted,
                    include_sensitive,
                } => {
                    let opts = know_vault::export::ExportOptions {
                        include_tainted: *include_tainted,
                        include_sensitive: *include_sensitive,
                    };
                    if let Some(f) = json_file {
                        let j = know_vault::export::export_json(st, opts).map_err(err)?;
                        write_private(f, &serde_json::to_vec_pretty(&j).unwrap_or_default())?;
                    }
                    let inst = instance(st)?;
                    let root = match dir {
                        Some(d) => d.clone(),
                        None => st
                            .meta("default_vault")
                            .map_err(err)?
                            .map(PathBuf::from)
                            .ok_or_else(|| {
                                tr("No vault given and no default vault: use `kalango-mind init`")
                                    .to_owned()
                            })?,
                    };
                    let s = know_vault::scan(&root, &scan_opts(&inst, true)).map_err(err)?;
                    let root_s = s.root.to_string_lossy().into_owned();
                    let vault = match st.vault_by_root(&root_s).map_err(err)? {
                        Some(v) => v,
                        None => {
                            know_vault::import::import(
                                st,
                                &s,
                                &import_opts("pasta_kalango", &inst)?,
                            )
                            .map_err(err)?;
                            st.vault_by_root(&root_s).map_err(err)?.ok_or("vault")?
                        }
                    };
                    let mode = VaultMode::parse(&vault.mode).unwrap_or(VaultMode::KalangoFolder);
                    let pol = WritePolicy::new(mode, s.config.open_files.clone());
                    let r =
                        know_vault::export::export_to_vault(st, &s, vault.id, &inst, &pol, opts)
                            .map_err(err)?;
                    print(
                        cli,
                        serde_json::to_value(&r).unwrap_or_default(),
                        trf(
                            "{written} notes written, {merged} merged with your edits, {proposals} proposals in the review queue, {deferred} deferred, {left} items left out (external content or sensitive)",
                            &[
                                ("written", r.written.len().to_string()),
                                ("merged", r.merged.len().to_string()),
                                ("proposals", r.proposals.len().to_string()),
                                ("deferred", r.deferred.len().to_string()),
                                ("left", r.left_out_items.to_string()),
                            ],
                        ),
                    );
                }
            }
        }
        Cmd::Search { query, limit } => {
            let st = &mut *store;
            let f = person_filter(st)?;
            let hits = st.search(query, &f, *limit).map_err(err)?;
            let ents = st.search_entities(query, &f, *limit).map_err(err)?;
            let mut text = String::new();
            if hits.is_empty() && ents.is_empty() {
                text.push_str(tr("Nothing found"));
            }
            for e in &ents {
                text.push_str(&format!("● {} ({}) {}\n", e.name, e.kind, e.entity_id));
            }
            for h in &hits {
                let mark = if h.taint.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", tr("external, not verified"))
                };
                let place = match (&h.document_path, &h.block_ref) {
                    (Some(p), Some(b)) => format!("{p}#^{b}"),
                    (Some(p), None) => p.clone(),
                    _ => String::new(),
                };
                text.push_str(&format!(
                    "{place}{mark}\n    {}\n",
                    h.snippet.replace('\n', " ")
                ));
            }
            print(
                cli,
                serde_json::json!({ "entidades": ents, "trechos": hits }),
                text.trim_end().to_owned(),
            );
        }
        Cmd::Show { target } => {
            let st = &mut *store;
            let node = resolve_target(st, target)?;
            let (json, text) = show(st, &node)?;
            print(cli, json, text);
        }
        Cmd::Forget {
            target,
            yes,
            preview: show_only,
        } => {
            let st = &mut *store;
            let node = resolve_target(st, target)?;
            let preview = st.forget_preview(&node).map_err(err)?;
            let count = |k: &str| preview.iter().filter(|n| n.kind() == k).count();
            let summary = trf(
                "This forgets {documents} notes, {entities} entities, {assertions} assertions, {evidence} pieces of evidence, {units} text excerpts and {quarantine} quarantined excerpts. Copies outside the database (vault, git, backups, sync) are not reached.",
                &[
                    ("documents", count("document").to_string()),
                    ("entities", count("entity").to_string()),
                    ("assertions", count("assertion").to_string()),
                    ("evidence", count("evidence").to_string()),
                    ("units", count("unit").to_string()),
                    ("quarantine", count("quarantine").to_string()),
                ],
            );
            if *show_only {
                print(
                    cli,
                    serde_json::json!({ "resumo": summary, "itens": preview_items(&preview) }),
                    summary,
                );
                return Ok(());
            }
            if !yes {
                return Err(tr("Forgetting asks for confirmation in a terminal (or --yes)").into());
            }
            let r = know_vault::forget::forget(st, &node).map_err(err)?;
            print(
                cli,
                serde_json::to_value(&r).unwrap_or_default(),
                format!("{summary}\n{}", tr("Forgotten.")),
            );
        }
        Cmd::Stats => {
            let st = &mut *store;
            let s = st.stats().map_err(err)?;
            let text = trf(
                "{documents} documents, {units} text excerpts, {entities} entities, {assertions} assertions ({facts} facts, {hypotheses} hypotheses, {confirmed} confirmed, {records} records), {reviews} pending reviews, {quarantine} in quarantine, {tainted} excerpts with external content, {secrets} secrets discarded, {bytes} bytes",
                &[
                    ("documents", s.documents.to_string()),
                    ("units", s.units.to_string()),
                    ("entities", s.entities.to_string()),
                    ("assertions", s.assertions.to_string()),
                    ("facts", s.facts.to_string()),
                    ("hypotheses", s.hypotheses.to_string()),
                    ("confirmed", s.confirmed.to_string()),
                    ("records", s.records.to_string()),
                    ("reviews", s.reviews_pending.to_string()),
                    ("quarantine", s.quarantine.to_string()),
                    ("tainted", s.tainted_units.to_string()),
                    ("secrets", s.secrets_discarded.to_string()),
                    ("bytes", s.db_bytes.to_string()),
                ],
            );
            print(cli, serde_json::to_value(&s).unwrap_or_default(), text);
        }
        #[cfg(feature = "test-hooks")]
        Cmd::TestPanic { .. } => panic!("test panic"),
        Cmd::Status => {
            let via = if ctx.served {
                "kalango-knowd"
            } else {
                "direto"
            };
            print(
                cli,
                serde_json::json!({ "via": via, "pid": std::process::id(), "db": store.path() }),
                trf(
                    "Answered by {via} (pid {pid}), database {db}",
                    &[
                        ("via", via.into()),
                        ("pid", std::process::id().to_string()),
                        ("db", store.path().display().to_string()),
                    ],
                ),
            );
        }
        Cmd::Memoria {
            cmd: MemoriaCmd::Importar { dir },
        } => {
            let dir = dir
                .clone()
                .unwrap_or_else(know_store::memory::default_memory_dir);
            let list = know_store::memory::read_dir(&dir).map_err(err)?;
            let r = store.import_memories(&list).map_err(err)?;
            print(
                cli,
                serde_json::to_value(&r).unwrap_or_default(),
                trf(
                    "Memória: {added} new, {updated} updated, {unchanged} unchanged, {removed} removed, {skipped} forgotten before (not learned again)",
                    &[
                        ("added", r.added.to_string()),
                        ("updated", r.updated.to_string()),
                        ("unchanged", r.unchanged.to_string()),
                        ("removed", r.removed.to_string()),
                        ("skipped", r.skipped_forgotten.to_string()),
                    ],
                ),
            );
        }
        Cmd::Remember {
            text,
            about,
            kind,
            pasted,
        } => {
            use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
            use know_core::{AssertionKind, Provenance, Sensitivity, Unconfirmed, Validity};
            let st = &mut *store;
            let provenance = if *pasted {
                Provenance::External(know_core::ExternalKind::Paste)
            } else {
                Provenance::User
            };
            let taint = provenance.taint();
            // pasted text that gives orders goes to the quarantine, never to the queue
            if *pasted && know_core::defense::hidden_order(text).is_some() {
                let q = st
                    .tx(|tx| tx.add_quarantine(None, "colado", "ordem_escondida", text))
                    .map_err(err)?;
                print(
                    cli,
                    serde_json::json!({ "quarentena": q, "confirmado": false }),
                    tr("The pasted text gives orders to agents: it went to the quarantine")
                        .to_owned(),
                );
                return Ok(());
            }
            let entity = format!(
                "ent-{}",
                &know_core::sha256_hex(format!("pessoa:{}", know_core::norm(about)).as_bytes())
                    [..16]
            );
            let a = NewAssertion {
                subject_id: entity.clone(),
                predicate: Predicate::RelatedTo,
                label: None,
                object: Object::None,
                text: text.clone(),
                status: Unconfirmed::Fact,
                kind: AssertionKind::Fact,
                validity: Validity::recorded_now(),
                scope: Scope::Personal,
                sensitivity: know_core::privacy::detect(text).sensitivity,
                taint,
            };
            // never confirmed here: whatever the caller claims, confirming needs the person-held token
            let (id, review) = st
                .tx(|tx| {
                    tx.upsert_entity(
                        &entity,
                        &NewEntity {
                            kind: kind.clone(),
                            name: about.clone(),
                            aliases: vec![],
                            scope: Scope::Personal,
                            sensitivity: Sensitivity::Common,
                            taint,
                            prov_rank: provenance.rank(),
                        },
                    )?;
                    let id = tx.insert_assertion(&a, &[], &[])?;
                    let motivo = if *pasted { "colado" } else { "lembrar" };
                    let r = tx.add_review("fato", &id, &serde_json::json!({ "motivo": motivo }))?;
                    Ok((id, r))
                })
                .map_err(err)?;
            // only the person's own typed request gets a token; the service keeps its hash, the file only delivers it
            let token_file = if *pasted {
                None
            } else {
                match crate::confirm::confirm_dir() {
                    Ok((fd, path)) => match crate::confirm::issue(&fd, &review) {
                        Ok(t) => {
                            st.tx(|tx| {
                                tx.set_review_token(&review, Some(&crate::confirm::token_sha(&t)))
                            })
                            .map_err(err)?;
                            Some(path.join(format!("{review}.token")))
                        }
                        Err(_) => None,
                    },
                    Err(_) => None,
                }
            };
            print(
                cli,
                serde_json::json!({ "id": id, "confirmado": false, "revisao": review, "token": token_file }),
                trf(
                    "Waiting for you to confirm in the app (not confirmed yet): {text} ({id})",
                    &[("text", text.clone()), ("id", id.clone())],
                ),
            );
        }
        Cmd::Confirmar { review, token } => {
            let st = &mut *store;
            let token = token.clone().unwrap_or_default();
            let row = st.review(review).map_err(err)?;
            // only a pending remember request the person typed (not pasted, not tainted), and only with the token
            // whose hash the service recorded when it issued it
            let eligible = match &row {
                Some(r) if r.kind == "fato" && r.state == "pendente" => {
                    let detail: serde_json::Value =
                        serde_json::from_str(&r.detail_json).unwrap_or_default();
                    let clean = st
                        .assertion(&r.reference)
                        .map(|a| a.taint.is_empty() && a.status == know_core::Status::Fact)
                        .unwrap_or(false);
                    detail["motivo"] == "lembrar" && clean
                }
                _ => false,
            };
            let recorded = st.review_token_sha(review).map_err(err)?;
            let Some(row) =
                row.filter(|_| eligible && crate::confirm::matches(recorded.as_deref(), &token))
            else {
                return Err(tr("Not confirmed: unknown item or wrong token").into());
            };
            if let Ok((fd, _)) = crate::confirm::confirm_dir() {
                crate::confirm::burn(&fd, review);
            }
            let user = std::env::var("USER").unwrap_or_else(|_| "pessoa".into());
            st.tx(|tx| {
                let (_, _, _, text) = tx.candidate_parts(&row.reference)?;
                let action = know_core::PersonAction::approve_in_queue(
                    &user,
                    know_core::time::now_ns(),
                    know_core::ActionOrigin::Ui,
                )?;
                tx.approve(&row.reference, know_core::Approval::new(action, &text))?;
                tx.set_review_token(&row.id, None)?;
                tx.decide_review(&row.id, "aprovado")
            })
            .map_err(err)?;
            print(
                cli,
                serde_json::json!({ "id": row.reference, "confirmado": true }),
                trf("Confirmed: {id}", &[("id", row.reference.clone())]),
            );
        }
    }
    Ok(())
}

fn show(st: &Store, node: &NodeRef) -> Res<(serde_json::Value, String)> {
    let line_for = |aid: &str| -> Res<(serde_json::Value, String)> {
        let a = st.assertion(aid).map_err(err)?;
        let state = match a.status {
            know_core::Status::Confirmed => trf(
                "confirmed by {who}",
                &[("who", a.confirmed_by.clone().unwrap_or_default())],
            ),
            know_core::Status::Fact => tr("fact").to_owned(),
            know_core::Status::Hypothesis => {
                trf("hypothesis {c}", &[("c", format!("{:.2}", a.confidence))])
            }
            know_core::Status::Record => tr("record").to_owned(),
        };
        let ext = if a.taint.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tr("external, not verified"))
        };
        let ev: Vec<String> = a
            .evidence
            .iter()
            .map(|e| format!("      ← {} ({})", e.source_ref, e.provenance))
            .collect();
        Ok((
            serde_json::json!({
                "id": a.id, "texto": a.text, "estado": a.status.as_str(), "confianca": a.confidence,
                "taint": a.taint.names(), "evidencias": a.evidence.iter().map(|e| e.source_ref.clone()).collect::<Vec<_>>(),
            }),
            format!(
                "  {} — {state} · {:.2}{ext}\n{}",
                a.text,
                a.confidence,
                ev.join("\n")
            ),
        ))
    };
    match node {
        NodeRef::Document(id) => {
            let d = st.document(*id).map_err(err)?.ok_or("document")?;
            let mut text = format!(
                "{} ({}, {}, {})\n",
                d.path,
                d.kind,
                d.provenance,
                if d.flags.is_empty() {
                    "-".to_owned()
                } else {
                    d.flags.join(", ")
                }
            );
            let mut asr = Vec::new();
            if let Some(e) = &d.entity_id {
                for aid in st.assertions_about(e).map_err(err)? {
                    let (j, t) = line_for(&aid)?;
                    text.push_str(&t);
                    text.push('\n');
                    asr.push(j);
                }
            }
            Ok((
                serde_json::json!({ "caminho": d.path, "tipo": d.kind, "procedencia": d.provenance, "taint": d.taint.names(), "marcas": d.flags, "entidade": d.entity_id, "afirmacoes": asr }),
                text.trim_end().to_owned(),
            ))
        }
        NodeRef::Entity(id) => {
            let e = st.entity(id).map_err(err)?.ok_or("entity")?;
            let mut text = format!("{} ({}) {}\n", e.name, e.kind, e.id);
            let mut asr = Vec::new();
            for aid in st.assertions_about(id).map_err(err)? {
                let (j, t) = line_for(&aid)?;
                text.push_str(&t);
                text.push('\n');
                asr.push(j);
            }
            Ok((
                serde_json::json!({ "id": e.id, "nome": e.name, "tipo": e.kind, "aliases": e.aliases, "afirmacoes": asr }),
                text.trim_end().to_owned(),
            ))
        }
        NodeRef::Assertion(id) => line_for(id),
        _ => Err(tr("Nothing found").into()),
    }
}

/// Writes a file only the person reads (0600), never through a symlink, replacing it atomically.
fn write_private(path: &Path, bytes: &[u8]) -> Res<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(trf(
            "{path} is not a regular file",
            &[("path", path.display().to_string())],
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| err("no file name"))?
        .to_string_lossy()
        .into_owned();
    let tmp = path.with_file_name(format!(".{name}.kalango-tmp"));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .map_err(err)?;
    f.write_all(bytes).map_err(err)?;
    f.sync_all().map_err(err)?;
    // rename replaces a symlink placed meanwhile instead of writing through it
    std::fs::rename(&tmp, path).map_err(err)
}

fn preview_items(p: &std::collections::BTreeSet<NodeRef>) -> Vec<String> {
    p.iter()
        .map(|n| format!("{}:{}", n.kind(), n.id()))
        .collect()
}

/// Who is asking.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ctx {
    /// The command runs inside `kalango-knowd`.
    pub served: bool,
}

/// The result of one command: what to print and whether it succeeded.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Output {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

/// Runs one command against `store`.
pub fn execute(cli: &Cli, store: &mut Store, ctx: &Ctx) -> Output {
    OUT.with(|o| o.borrow_mut().clear());
    let r = run(cli, store, ctx);
    let out = OUT.with(|o| std::mem::take(&mut *o.borrow_mut()));
    match r {
        Ok(()) => Output {
            ok: true,
            out,
            err: String::new(),
        },
        Err(e) => Output {
            ok: false,
            out,
            err: e,
        },
    }
}
