//! The commands of `kalango-mind`, executed against a store: by the CLI itself when the service is not running, or
//! by `kalango-knowd` for the CLI (the same code both ways, so the two never disagree).

use clap::{Parser, Subcommand};
use know_core::i18n::{tr, trf};
use know_core::{Scope, ScopeFilter};
use know_store::view::SearchQuery;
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
        #[arg(long, value_delimiter = ',', help = tr("Only these kinds (entity or note), comma separated"))]
        kind: Vec<String>,
        #[arg(long, alias = "state", value_delimiter = ',', help = tr("Only these states: fact, hypothesis, confirmed, record"))]
        status: Vec<String>,
        #[arg(long, value_delimiter = ',', help = tr("Only these sources, such as vault:own or external:web"))]
        source: Vec<String>,
        #[arg(long, help = tr("Only from this day on (YYYY-MM-DD)"))]
        since: Option<String>,
        #[arg(long, help = tr("Only up to this day, inclusive (YYYY-MM-DD)"))]
        until: Option<String>,
        #[arg(long, value_delimiter = ',', help = tr("Only these scopes (never more than you may see)"))]
        scope: Vec<String>,
        #[arg(long, default_value_t = 0, help = tr("Skip this many results"))]
        offset: usize,
        #[arg(long, help = tr("Any of the words instead of all of them (the ones with more words first)"))]
        any: bool,
    },
    #[command(about = tr("Show a note, an entity, an assertion or an excerpt (unit:<id>)"))]
    Show { target: String },
    #[command(about = tr("The nodes near an entity, a note or an assertion, and the edges between them"))]
    Neighbors {
        target: String,
        #[arg(long, default_value_t = 1, help = tr("How many hops away (1 to 3)"))]
        hops: u8,
        #[arg(long, default_value_t = 50, help = tr("Maximum number of nodes on this page (up to 500)"))]
        limit: usize,
        #[arg(long, default_value_t = 200, help = tr("Maximum number of edges on this page (up to 2000)"))]
        max_edges: usize,
        #[arg(long, default_value_t = 0, help = tr("Skip this many nodes"))]
        offset: usize,
        #[arg(long, value_delimiter = ',', help = tr("Only edges of these kinds (trabalha_em, usa, …)"))]
        predicate: Vec<String>,
        #[arg(long, alias = "state", value_delimiter = ',', help = tr("Only edges in these states: record, hypothesis, fact, confirmed"))]
        status: Vec<String>,
        #[arg(long, help = tr("Only edges at least this confident (0 to 1)"))]
        min_confidence: Option<f64>,
    },
    #[command(about = tr("The vaults: mode, last scan, state and counts"))]
    Vaults,
    #[command(about = tr("The review queue (only you)"))]
    Reviews {
        #[arg(long, help = tr("Only this kind of review"))]
        kind: Option<String>,
        #[arg(long, help = tr("Only this state: pendente, decidido"))]
        state: Option<String>,
        #[arg(long, default_value_t = 50, help = tr("Maximum number of results"))]
        limit: usize,
        #[arg(long, default_value_t = 0, help = tr("Skip this many results"))]
        offset: usize,
    },
    #[command(about = tr("One review with the item it is about (only you)"))]
    Review { id: String },
    #[command(about = tr("Turn a review down: nothing is confirmed (only you)"))]
    Reject { id: String },
    #[command(about = tr("Issue a new confirmation token for a pending request (only you)"))]
    Reissue { review: String },
    #[command(about = tr("The quarantine of text that gives orders (only you)"))]
    Quarantine {
        #[command(subcommand)]
        cmd: QuarantineCmd,
    },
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
    /// Test only (feature `test-hooks`): heavy work (run by a job, `background.rs`) that waits `ms` milliseconds
    /// and says which process ran it.
    #[cfg(feature = "test-hooks")]
    #[command(hide = true)]
    TestHeavy {
        #[arg(long)]
        ms: u64,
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
    #[command(about = tr("What you confirmed: the facts agents may always use (newest first)"))]
    Central {
        #[arg(long, default_value_t = CENTRAL_DEFAULT, help = tr("Maximum number of results"))]
        limit: usize,
    },
    #[command(about = tr("An agent proposes something it learned (only through kalangod; it waits for you in the review queue)"))]
    Propose {
        text: String,
        #[arg(long, default_value = "pessoa", help = tr("What it is about (entity name)"))]
        about: String,
        #[arg(long, help = tr("Where the text came from when not from the person: web, file, mail or tool"))]
        external: Option<String>,
    },
}

/// `central` without `--limit`, and the most it gives.
pub const CENTRAL_DEFAULT: usize = 20;
pub const CENTRAL_MAX: usize = 50;
/// The longest text an agent may propose (§11: one short sentence).
pub const PROPOSAL_MAX_CHARS: usize = 300;
/// Proposals of one agent waiting for the person at the same time: beyond it the agent is told to wait (§14.14,
/// one source cannot flood the queue).
pub const PENDING_PER_AGENT: usize = 100;
/// Of that limit, the room only the person's own words fill (a proposal kalangod attests as hers, with no taint): what
/// the agent proposes from what it read, or the old memory it moves, never leaves her own "lembre que…" without room.
pub const PERSON_ROOM: usize = 20;

#[derive(Subcommand, Debug)]
pub enum QuarantineCmd {
    #[command(about = tr("List the quarantined excerpts (the only place their text is shown)"))]
    List {
        #[arg(long, default_value_t = 50, help = tr("Maximum number of results"))]
        limit: usize,
        #[arg(long, default_value_t = 0, help = tr("Skip this many results"))]
        offset: usize,
    },
    #[command(about = tr("Say the excerpt is not an order: it becomes ordinary text, still marked as external"))]
    Release { id: String },
    #[command(about = tr("Forget the excerpt for good"))]
    Drop { id: String },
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
/// `seen_by`: an agent's filter; a note at the place it names, in a vault, is one it may see (a note at the same
/// place in another vault that it may not see changes nothing in what it is answered). An agent's lookup goes through
/// every vault whatever an id found first: an id of a node it may not see and an id of none take the same work, so the
/// time never tells which (`ent-…` and `prop-<sha(agent, about)>` are ids an agent can compute).
fn resolve_target(st: &Store, t: &str, seen_by: Option<&ScopeFilter>) -> Res<NodeRef> {
    let mut found: Option<NodeRef> = None;
    // (`prop-…`: an agent's stand-in, in the pending scope: the person opens and forgets it; an agent never sees it)
    if (t.starts_with("ent-") || t.starts_with("prop-")) && st.entity(t).map_err(err)?.is_some() {
        found = Some(NodeRef::Entity(t.into()));
    }
    if let Some(n) = t.strip_prefix("unit:") {
        let n: i64 = n.parse().map_err(|_| {
            trf(
                "Nothing found for {target}",
                &[("target", t.chars().take(80).collect())],
            )
        })?;
        let there = st
            .conn()
            .query_row("SELECT 1 FROM units WHERE id = ?1", [n], |_| Ok(()))
            .is_ok();
        if there && found.is_none() {
            found = Some(NodeRef::Unit(n));
        }
    }
    if t.starts_with("asr-") && found.is_none() {
        found = Some(NodeRef::Assertion(t.into()));
    }
    if t.starts_with("qua-") && found.is_none() && st.quarantine_held(t).map_err(err)? {
        found = Some(NodeRef::Quarantine(t.into()));
    }
    if seen_by.is_none() {
        if let Some(n) = found {
            return Ok(n);
        }
    }
    for v in st.vaults().map_err(err)? {
        let rel = Path::new(t)
            .strip_prefix(&v.root)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| t.to_owned());
        if let Some(d) = st.document_by_path(v.id, &rel).map_err(err)? {
            let n = NodeRef::Document(d.id);
            let seen = match seen_by {
                Some(f) => st.node_visible(&n, f).map_err(err)?,
                None => true,
            };
            if seen && found.is_none() {
                found = Some(n);
            }
        }
    }
    found.ok_or_else(|| trf("Nothing found for {target}", &[("target", t.into())]))
}

/// A short argument (an id, a kind): bounded, no control characters.
fn short(s: &str) -> Res<&str> {
    if s.is_empty() || s.len() > 128 || s.chars().any(char::is_control) {
        return Err(tr("Nothing found").into());
    }
    Ok(s)
}

/// A target as typed (an id or a vault path): bounded like a path, no control characters.
fn short_target(s: &str) -> Res<&str> {
    if s.is_empty() || s.len() > 4096 || s.chars().any(char::is_control) {
        return Err(tr("Nothing found").into());
    }
    Ok(s)
}

/// The filters of a search as typed.
struct RawFilters<'a> {
    kind: &'a [String],
    status: &'a [String],
    source: &'a [String],
    since: &'a Option<String>,
    until: &'a Option<String>,
    scope: &'a [String],
}

const MAX_FILTER_VALUES: usize = 32;

fn values<'a>(v: &'a [String], what: &str) -> Res<Vec<&'a str>> {
    if v.len() > MAX_FILTER_VALUES {
        return Err(trf("Too many values for {what}", &[("what", what.into())]));
    }
    v.iter()
        .map(|x| {
            short(x.trim())
                .map_err(|_| trf("Not a valid value for {what}", &[("what", what.into())]))
        })
        .collect()
}

/// Validates what the person typed and turns it into the store's query; unknown values are errors, never a
/// silently empty filter.
fn build_query(text: &str, limit: usize, offset: usize, raw: &RawFilters<'_>) -> Res<SearchQuery> {
    let day = |d: &Option<String>| -> Res<Option<i64>> {
        d.as_deref()
            .map(|d| {
                know_core::time::parse_date_ns(d.trim()).ok_or_else(|| {
                    trf(
                        "Not a date (YYYY-MM-DD): {value}",
                        &[("value", d.chars().take(40).collect())],
                    )
                })
            })
            .transpose()
    };
    let mut states = Vec::new();
    for s in values(raw.status, "--status")? {
        states.push(
            know_core::Status::parse(s)
                .ok_or_else(|| trf("Unknown state: {value}", &[("value", s.to_owned())]))?,
        );
    }
    let mut sources = Vec::new();
    for s in values(raw.source, "--source")? {
        let p: know_core::Provenance = s
            .parse()
            .map_err(|()| trf("Unknown source: {value}", &[("value", s.to_owned())]))?;
        sources.push(p.to_string());
    }
    let mut scopes = Vec::new();
    for s in values(raw.scope, "--scope")? {
        let sc = s
            .parse::<Scope>()
            .or_else(|()| {
                // a bare name is a space; anything with a prefix of its own must already be a valid scope
                if s.contains(':') {
                    Err(())
                } else {
                    format!("espaco:{s}").parse::<Scope>()
                }
            })
            .map_err(|()| trf("Unknown scope: {value}", &[("value", s.to_owned())]))?;
        scopes.push(sc);
    }
    Ok(SearchQuery {
        text: text.chars().take(2_000).collect(),
        kinds: values(raw.kind, "--kind")?
            .into_iter()
            .map(str::to_owned)
            .collect(),
        states,
        sources,
        since_ns: day(raw.since)?,
        until_ns: day(raw.until)?.map(|n| n.saturating_add(know_core::time::DAY)),
        scopes,
        offset,
        limit,
        any: false,
    })
}

fn review_json(
    st: &Store,
    r: &know_store::view::ReviewFull,
    full: bool,
    filter: &know_core::ScopeFilter,
) -> serde_json::Value {
    let detail: serde_json::Value = serde_json::from_str(&r.detail_json).unwrap_or_default();
    let taint = st
        .assertion(&r.reference)
        .map(|a| a.taint.names())
        .unwrap_or_default();
    let mut j = serde_json::json!({
        "id": r.id, "tipo": r.kind, "estado": r.state, "referencia": r.reference,
        "motivo": detail["motivo"],
        "criado_em": crate::views::rfc3339(r.created_ns),
        "decidido_em": r.decided_ns.map(crate::views::rfc3339),
        "decisao": r.decision,
        "tem_token": r.has_token,
        "taint": taint,
        "pode_confirmar": crate::views::confirmable(st, &r.kind, &r.state, &r.detail_json, &r.reference),
        // never: nothing here approves in bulk, and taint never leaves the person's own hands
        "pode_aprovar_em_lote": false,
    });
    // who an agent's proposal is about (its stand-in's name): what confirming files it under
    let about = (detail["motivo"] == "agente")
        .then(|| st.assertion(&r.reference).ok())
        .flatten()
        .and_then(|a| st.entity(&a.subject_id).ok().flatten())
        .map(|e| e.name);
    if let Some(a) = &about {
        j["sobre"] = serde_json::json!(a);
    }
    if full {
        // the text of a quarantined excerpt is only ever shown by `quarantine list`
        j["detalhe"] = if r.kind == "quarentena" {
            serde_json::json!({ "motivo": detail["motivo"], "itens": detail["itens"] })
        } else {
            let mut d = detail;
            if let (Some(a), Some(o)) = (&about, d.as_object_mut()) {
                o.insert("sobre".into(), serde_json::json!(a));
            }
            d
        };
        if r.reference.starts_with("asr-") {
            if let Ok(a) = crate::views::assertion_json(st, &r.reference, filter) {
                j["item"] = a;
            }
        }
    }
    j
}

/// The person says an excerpt is not an order. It becomes an ordinary text excerpt of her own scope, still marked
/// as external content (`paste`), outside the facts and never confirmed; the quarantine copy is forgotten.
fn release_quarantined(st: &mut Store, q: &know_store::view::QuarantineFull) -> Res<i64> {
    use know_core::{ExternalKind, Provenance, Sensitivity, Taint};
    // an agent's proposal held for giving orders is never released into her notes, where every agent would read
    // it: she drops it, or says it herself (`remember`). Nor is what an agent wrote before the Mind (its Memória,
    // `memoria.json#…`), nor anything else that is not a note of her vault or a text she pasted: only those are hers
    let hers = q.document_id.is_some() || q.source_ref == "colado";
    if !hers {
        return Err(tr(
            "An agent's held proposal is not released: drop it, or say it yourself with remember",
        )
        .into());
    }
    let origin = match q.document_id {
        Some(d) => st.document_origin(d).map_err(err)?,
        None => None,
    };
    let (scope, level) = origin
        .as_ref()
        .map(|(_, _, sc, lv)| (sc.parse::<Scope>().unwrap_or(Scope::Personal), *lv))
        .unwrap_or((Scope::Personal, 0));
    let doc_taint = origin.map_or(Taint::NONE, |o| o.1);
    let taint = doc_taint.union(Taint::of(ExternalKind::Paste));
    let sensitivity = know_core::privacy::detect(&q.excerpt)
        .sensitivity
        .raise(Sensitivity::from_level(level).unwrap_or(Sensitivity::Sensitive));
    let unit = know_store::NewUnit {
        block_ref: None,
        title: "Trecho liberado da quarentena".into(),
        body: q.excerpt.clone(),
        sensitivity,
        span: None,
        taint: Taint::NONE,
        foreign: false,
    };
    let id = st
        .tx(|tx| {
            let id = tx.insert_unit(
                &unit,
                &scope,
                Provenance::External(ExternalKind::Paste),
                taint,
            )?;
            tx.keep_unit_out_of_facts(id)?;
            // it came from that note: forgetting the note takes it too
            if let Some(d) = q.document_id {
                tx.add_derivation(&NodeRef::Unit(id), &NodeRef::Document(d))?;
            }
            Ok(id)
        })
        .map_err(err)?;
    if let Err(e) = know_vault::forget::forget(st, &NodeRef::Quarantine(q.id.clone())) {
        let _ = st.tx(|tx| tx.delete_unit(id));
        return Err(err(e));
    }
    Ok(id)
}

fn run(cli: &Cli, store: &mut Store, ctx: &Ctx) -> Res<()> {
    // a kalangod request for an agent: only what an agent may do, whatever path brought the command here
    if ctx.agent.is_some() && !crate::agent_request_allowed(&cli.cmd) {
        return Err(tr(
            "Agents may only search, show, read the confirmed memory and propose; the rest is yours",
        )
        .into());
    }
    // nobody else runs anything: a caller that is neither the person nor an agent kalangod names (run directly
    // inside the agents' slice, or where its cgroup cannot be read) reads, writes and counts nothing, whatever the
    // command, one added later included
    require_caller(ctx)?;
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
        Cmd::Search {
            query,
            limit,
            kind,
            status,
            source,
            since,
            until,
            scope,
            offset,
            any,
        } => {
            // the person, or an agent through kalangod's tools with its own grant (`caller_filter`): run directly
            // inside the agents' slice, this refuses
            let st = &mut *store;
            let f = caller_filter(st, ctx)?;
            let raw = RawFilters {
                kind,
                status,
                source,
                since,
                until,
                scope,
            };
            let mut q = build_query(query, *limit, *offset, &raw)?;
            q.any = *any;
            let page = st.search_page(&q, &f).map_err(err)?;
            let (hits, ents) = (&page.hits, &page.entities);
            let mut text = String::new();
            if hits.is_empty() && ents.is_empty() {
                text.push_str(tr("Nothing found"));
            }
            for e in ents {
                text.push_str(&format!("● {} ({}) {}\n", e.name, e.kind, e.entity_id));
            }
            for h in hits {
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
                serde_json::json!({
                    "api": crate::views::API,
                    "consulta": query,
                    "total": page.total_entities + page.total_hits,
                    "total_entidades": page.total_entities,
                    "total_trechos": page.total_hits,
                    "total_aproximado": page.total_capped,
                    "offset": q.offset.min(know_store::view::MAX_OFFSET),
                    "limit": q.limit.min(know_store::view::MAX_LIMIT),
                    "filtros": {
                        "tipo": q.kinds,
                        "estado": q.states.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
                        "fonte": q.sources,
                        "desde": since,
                        "ate": until,
                        "escopo": q.scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                    },
                    "entidades": page.entities,
                    "trechos": page.hits,
                }),
                text.trim_end().to_owned(),
            );
        }
        Cmd::Show { target } => {
            let st = &mut *store;
            let f = caller_filter(st, ctx)?;
            if ctx.agent.is_some() {
                // one answer for "not there" and "not yours" (and never the quarantine): an agent learns nothing
                // of what it may not see, not even that it exists; and nothing of the person's queue
                // (the quarantine is never visible to anyone but the person: `node_visible`)
                let hidden = || -> Res<()> { Err(tr("Nothing found").into()) };
                let Ok(node) = resolve_target(st, target, Some(&f)) else {
                    return hidden();
                };
                if !st.node_visible(&node, &f).map_err(err)? {
                    return hidden();
                }
                let Ok(mut json) = show(st, &node, &f) else {
                    return hidden();
                };
                crate::views::strip_person_only(&mut json);
                let text = crate::views::show_text(&json);
                print(cli, json, text);
                return Ok(());
            }
            let node = resolve_target(st, target, None)?;
            let json = show(st, &node, &f)?;
            let text = crate::views::show_text(&json);
            print(cli, json, text);
        }
        Cmd::Neighbors {
            target,
            hops,
            limit,
            max_edges,
            offset,
            predicate,
            status,
            min_confidence,
        } => {
            require_person(ctx)?;
            let mut states = Vec::new();
            for s in status.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                states
                    .push(know_core::Status::parse(s).ok_or_else(|| {
                        trf("Unknown state: {value}", &[("value", s.to_owned())])
                    })?);
            }
            if min_confidence.is_some_and(|c| !(0.0..=1.0).contains(&c)) {
                return Err(tr("The confidence goes from 0 to 1").into());
            }
            let predicates: Vec<String> = predicate
                .iter()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty())
                .collect();
            let st = &mut *store;
            let f = person_filter(st)?;
            let node = resolve_target(st, short_target(target)?, Some(&f))?;
            let start = crate::views::graph_start(st, &node, &f)?;
            let q = know_store::graph::NeighborQuery {
                hops: *hops,
                limit: *limit,
                max_edges: *max_edges,
                offset: *offset,
                predicates,
                states,
                min_confidence: *min_confidence,
            };
            let page = st.neighbors(&start, &q, &f).map_err(err)?;
            if page.start.is_empty() {
                return Err(tr("Nothing found").into());
            }
            print(
                cli,
                crate::views::neighbors_json(target, &q, &page),
                crate::views::neighbors_text(&page),
            );
        }
        Cmd::Vaults => {
            require_person(ctx)?;
            let st = &mut *store;
            let rows = st.vault_overview().map_err(err)?;
            let mut text = String::new();
            let mut items = Vec::new();
            for v in &rows {
                let present = Path::new(&v.root).is_dir();
                let state = if !present {
                    "ausente"
                } else if v.last_scan_ns.is_none() {
                    "sem_escaneamento"
                } else if v.quarantine > 0 || v.reviews_pending > 0 {
                    "atencao"
                } else {
                    "ok"
                };
                text.push_str(&trf(
                    "{root} ({mode}): {documents} notes, {units} excerpts, {quarantine} in quarantine, {reviews} reviews pending",
                    &[
                        ("root", v.root.clone()),
                        ("mode", v.mode.clone()),
                        ("documents", v.documents.to_string()),
                        ("units", v.units.to_string()),
                        ("quarantine", v.quarantine.to_string()),
                        ("reviews", v.reviews_pending.to_string()),
                    ],
                ));
                text.push('\n');
                items.push(serde_json::json!({
                    "id": v.id, "raiz": v.root, "modo": v.mode, "instancia": v.instance_id,
                    "ultimo_escaneamento": v.last_scan_ns.map(crate::views::rfc3339),
                    "estado": state, "presente": present,
                    "vigiado": ctx.served && present,
                    "contagens": {
                        "notas": v.documents, "trechos": v.units, "notas_com_taint": v.tainted_documents,
                        "quarentena": v.quarantine, "revisoes_pendentes": v.reviews_pending,
                    },
                }));
            }
            if rows.is_empty() {
                text.push_str(tr("No items"));
            }
            print(
                cli,
                serde_json::json!({ "api": crate::views::API, "cofres": items }),
                text.trim_end().to_owned(),
            );
        }
        Cmd::Reviews {
            kind,
            state,
            limit,
            offset,
        } => {
            require_person(ctx)?;
            let st = &mut *store;
            let pf = person_filter(st)?;
            let (rows, total) = st
                .review_list(
                    kind.as_deref().map(short).transpose()?,
                    state.as_deref().map(short).transpose()?,
                    *limit,
                    *offset,
                )
                .map_err(err)?;
            let mut items = Vec::new();
            let mut text = String::new();
            for r in &rows {
                text.push_str(&trf(
                    "{id} · {kind} · {state} · {reference}",
                    &[
                        ("id", r.id.clone()),
                        ("kind", r.kind.clone()),
                        ("state", r.state.clone()),
                        ("reference", r.reference.clone()),
                    ],
                ));
                text.push('\n');
                items.push(review_json(st, r, false, &pf));
            }
            if rows.is_empty() {
                text.push_str(tr("No items"));
            }
            print(
                cli,
                serde_json::json!({
                    "api": crate::views::API, "total": total,
                    "offset": (*offset).min(know_store::view::MAX_OFFSET),
                    "limit": (*limit).min(know_store::view::MAX_LIMIT),
                    "revisoes": items,
                }),
                text.trim_end().to_owned(),
            );
        }
        Cmd::Review { id } => {
            require_person(ctx)?;
            let st = &mut *store;
            let r = st
                .review_full(short(id)?)
                .map_err(err)?
                .ok_or_else(|| tr("Nothing found").to_owned())?;
            let j = review_json(st, &r, true, &person_filter(st)?);
            let text = trf(
                "{id} · {kind} · {state} · {reference}",
                &[
                    ("id", r.id.clone()),
                    ("kind", r.kind.clone()),
                    ("state", r.state.clone()),
                    ("reference", r.reference.clone()),
                ],
            );
            print(
                cli,
                serde_json::json!({ "api": crate::views::API, "revisao": j }),
                text,
            );
        }
        Cmd::Reject { id } => {
            require_person(ctx)?;
            let st = &mut *store;
            let id = short(id)?;
            let r = st
                .tx(|tx| {
                    let r = tx.reject_review(id, know_core::time::now_ns())?;
                    // an agent's proposal turned down: nothing the agent wrote is kept
                    if r.kind == "fato"
                        && proposal_reason(&r.detail_json).as_deref() == Some("agente")
                    {
                        tx.drop_rejected_proposal(&r.reference)?;
                    }
                    Ok(r)
                })
                .map_err(err)?;
            if let Ok((fd, _)) = crate::confirm::confirm_dir() {
                crate::confirm::burn(&fd, id);
            }
            print(
                cli,
                serde_json::json!({
                    "api": crate::views::API, "revisao": r.id, "decisao": "rejeitado", "confirmado": false,
                }),
                trf(
                    "Rejected: {id} (nothing was confirmed)",
                    &[("id", r.id.clone())],
                ),
            );
        }
        Cmd::Reissue { review } => {
            require_person(ctx)?;
            let st = &mut *store;
            let review = short(review)?;
            let row = st
                .review_full(review)
                .map_err(err)?
                .ok_or_else(|| tr("Nothing found").to_owned())?;
            // the same rule that lets `confirmar` work: only a pending request the person typed, not tainted
            if !crate::views::confirmable(
                st,
                &row.kind,
                &row.state,
                &row.detail_json,
                &row.reference,
            ) {
                return Err(
                    tr("This item cannot be confirmed with a token, so none is issued").into(),
                );
            }
            let (fd, path) = crate::confirm::confirm_dir().map_err(err)?;
            crate::confirm::burn(&fd, review);
            let fresh = match crate::confirm::issue(&fd, review) {
                Ok(t) => t,
                Err(e) => {
                    // no file and no recorded hash: nothing can confirm until the person asks again
                    st.tx(|tx| tx.set_review_token(review, None)).map_err(err)?;
                    return Err(err(e));
                }
            };
            st.tx(|tx| tx.set_review_token(review, Some(&crate::confirm::token_sha(&fresh))))
                .map_err(err)?;
            let file = path.join(format!("{review}.token"));
            print(
                cli,
                serde_json::json!({
                    "api": crate::views::API, "revisao": review, "confirmado": false, "token": file,
                }),
                trf(
                    "A new token was written to {path} (it is not shown here)",
                    &[("path", file.display().to_string())],
                ),
            );
        }
        Cmd::Quarantine { cmd } => {
            require_person(ctx)?;
            let st = &mut *store;
            match cmd {
                QuarantineCmd::List { limit, offset } => {
                    let (rows, total) = st.quarantine_page(*limit, *offset).map_err(err)?;
                    let items: Vec<_> = rows
                        .iter()
                        .map(|q| {
                            serde_json::json!({
                                "id": q.id, "origem": q.source_ref, "motivo": q.reason,
                                "trecho": q.excerpt, "sha256": q.excerpt_sha256,
                                "criado_em": crate::views::rfc3339(q.created_ns),
                            })
                        })
                        .collect();
                    let text = rows
                        .iter()
                        .map(|q| {
                            format!(
                                "{} · {} · {}\n    {}",
                                q.id,
                                q.reason,
                                q.source_ref,
                                q.excerpt.replace('\n', " ")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    print(
                        cli,
                        serde_json::json!({
                            "api": crate::views::API, "total": total,
                            "offset": (*offset).min(know_store::view::MAX_OFFSET),
                            "limit": (*limit).min(know_store::view::MAX_LIMIT),
                            "itens": items,
                        }),
                        if rows.is_empty() {
                            tr("No items").to_owned()
                        } else {
                            text
                        },
                    );
                }
                QuarantineCmd::Drop { id } => {
                    let id = short(id)?;
                    let row = st
                        .quarantine_full(id)
                        .map_err(err)?
                        .ok_or_else(|| tr("Nothing found").to_owned())?;
                    know_vault::forget::forget(st, &NodeRef::Quarantine(row.id.clone()))
                        .map_err(err)?;
                    print(
                        cli,
                        serde_json::json!({ "api": crate::views::API, "id": row.id, "esquecido": true }),
                        trf(
                            "Dropped from the quarantine and forgotten: {id}",
                            &[("id", row.id)],
                        ),
                    );
                }
                QuarantineCmd::Release { id } => {
                    let id = short(id)?;
                    let row = st
                        .quarantine_full(id)
                        .map_err(err)?
                        .ok_or_else(|| tr("Nothing found").to_owned())?;
                    let unit = release_quarantined(st, &row)?;
                    print(
                        cli,
                        serde_json::json!({
                            "api": crate::views::API, "id": row.id, "unit_id": unit,
                            "taint": "preservado", "em_fatos": false, "confirmado": false,
                        }),
                        trf(
                            "Released to your notes, still marked as external content: {id}",
                            &[("id", row.id)],
                        ),
                    );
                }
            }
        }
        Cmd::Forget {
            target,
            yes,
            preview: show_only,
        } => {
            let st = &mut *store;
            let node = resolve_target(st, target, None)?;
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
        #[cfg(feature = "test-hooks")]
        Cmd::TestHeavy { ms } => {
            std::thread::sleep(std::time::Duration::from_millis(*ms));
            let pid = std::process::id();
            print(cli, serde_json::json!({ "pid": pid }), format!("pid {pid}"));
        }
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
            use know_core::{AssertionKind, Provenance, Unconfirmed, Validity};
            // (invisible characters never reach a check, the queue, the store or `central`: what is judged for orders
            // and secrets is what is shown and kept, `know_core::defense::invisible`)
            let text = &know_core::defense::without_invisible(text);
            let about = &know_core::defense::without_invisible(about);
            let kind = &know_core::defense::without_invisible(kind);
            if text.trim().is_empty() {
                return Err(tr("There is nothing to keep: the text is empty").into());
            }
            let st = &mut *store;
            let provenance = if *pasted {
                Provenance::External(know_core::ExternalKind::Paste)
            } else {
                Provenance::User
            };
            let taint = provenance.taint();
            // a name that holds a secret is refused, not cut (a name with a hole in it names nothing, and the
            // entity's id is made from it)
            if know_core::privacy::redact_secrets(about).is_some() {
                return Err(tr("What it is about holds a secret; nothing was kept").into());
            }
            // (its kind is shown with it: a secret there is refused too)
            if know_core::privacy::redact_secrets(kind).is_some() {
                return Err(tr("The kind holds a secret; nothing was kept").into());
            }
            // (the text as read with what it is about, with its kind and with both, as they are shown together: a
            // secret split between them comes out of the text)
            let text = &text_with_about(
                about,
                text,
                "What it is about holds a secret; nothing was kept",
            )?;
            let text = &text_with_about(kind, text, "The kind holds a secret; nothing was kept")?;
            let both = format!("{about} {kind}");
            let text = &text_with_about(
                &both,
                text,
                "What it is about holds a secret; nothing was kept",
            )?;
            // pasted text that gives orders goes to the quarantine, never to the queue (also one split between the
            // text and what it is about or its kind, as they are read together)
            if *pasted
                && [
                    text.to_owned(),
                    format!("{about}: {text}"),
                    format!("{kind}: {text}"),
                    format!("{both}: {text}"),
                ]
                .iter()
                .any(|t| know_core::defense::hidden_order(t).is_some())
            {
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
            let about_sensitivity = know_core::privacy::detect(about)
                .sensitivity
                .max(know_core::privacy::detect(kind).sensitivity);
            let fact_sensitivity = know_core::privacy::detect(text)
                .sensitivity
                .max(about_sensitivity);
            // never confirmed here: whatever the caller claims, confirming needs the person-held token
            let (id, review) = st
                .tx(|tx| {
                    // What others see of the entity (its name and kind, that it exists) changes only by a write as
                    // visible as it: one made by this fact is as hidden as the fact, and one that exists keeps its
                    // name and kind when the fact is more hidden than it. (One that exists also keeps its scope and
                    // sensitivity when they are narrower: `upsert_entity`.)
                    let (name, kind, sensitivity) = match tx.entity_face(&entity)? {
                        None => (about.clone(), kind.clone(), fact_sensitivity),
                        Some((n, k, level)) if fact_sensitivity.level() > level => {
                            (n, k, about_sensitivity)
                        }
                        Some(_) => (about.clone(), kind.clone(), about_sensitivity),
                    };
                    tx.upsert_entity(
                        &entity,
                        &NewEntity {
                            kind,
                            name,
                            aliases: vec![],
                            scope: Scope::Personal,
                            sensitivity,
                            taint,
                            prov_rank: provenance.rank(),
                        },
                    )?;
                    // the fact is never more open than whom it is about, nor than its own words or the name
                    let (scope, sensitivity) =
                        tx.bounded_by_entity(&entity, &Scope::Personal, fact_sensitivity)?;
                    let a = NewAssertion {
                        subject_id: entity.clone(),
                        predicate: Predicate::RelatedTo,
                        label: None,
                        object: Object::None,
                        text: text.clone(),
                        status: Unconfirmed::Fact,
                        kind: AssertionKind::Fact,
                        validity: Validity::recorded_now(),
                        scope,
                        sensitivity,
                        taint,
                    };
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
            require_person(ctx)?;
            let st = &mut *store;
            let token = token.clone().unwrap_or_default();
            let row = st.review(review).map_err(err)?;
            // only a pending remember request the person typed (not pasted, not tainted), and only with the token
            // whose hash the service recorded when it issued it
            let eligible = row.as_ref().is_some_and(|r| {
                crate::views::confirmable(st, &r.kind, &r.state, &r.detail_json, &r.reference)
            });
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
            // an agent's proposal leaves the pending scope only now, about the person's own entity
            let promote = match proposal_reason(&row.detail_json).as_deref() {
                Some("agente") => Some(proposal_entity(st, &row.reference)?),
                _ => None,
            };
            // a name she forgot, or words she forgot, do not come back by confirming what an agent proposed
            if let Some((_, e)) = &promote {
                if st.name_forgotten(&e.name).map_err(err)? {
                    return Err(tr("Not confirmed: it is about a name you forgot").into());
                }
                let text = st.assertion(&row.reference).map_err(err)?.text;
                // (said alone, or as it is kept and shown, with whom it is about: as `propose` reads it)
                let excerpt = if e.name == "pessoa" {
                    text.clone()
                } else {
                    format!("{}: {text}", e.name)
                };
                if st.text_forgotten(&text).map_err(err)?
                    || st.text_forgotten(&excerpt).map_err(err)?
                {
                    return Err(tr("Not confirmed: you forgot these words").into());
                }
                // (nor a name she forgot said in its words or in whom it is about)
                if st.names_forgotten_in_text(&excerpt).map_err(err)? {
                    return Err(tr("Not confirmed: it is about a name you forgot").into());
                }
            }
            st.tx(|tx| {
                if let Some((entity, e)) = &promote {
                    tx.promote_proposal(&row.reference, entity, e)?;
                }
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
        Cmd::Central { limit } => {
            let st = &mut *store;
            let f = caller_filter(st, ctx)?;
            let (items, total) = st
                .confirmed_central(&f, (*limit).min(CENTRAL_MAX))
                .map_err(err)?;
            let mut text = String::new();
            if items.is_empty() {
                text.push_str(tr("Nothing confirmed yet"));
            }
            for i in &items {
                text.push_str(&format!("✓ {} ({})\n", i.text, i.id));
            }
            print(
                cli,
                serde_json::json!({
                    "api": crate::views::API,
                    "total": total,
                    "itens": items.iter().map(|i| serde_json::json!({
                        "id": i.id, "texto": i.text, "tipo": i.kind, "sobre": i.about, "escopo": i.scope,
                        "confirmado_em": i.approved_ns.map(crate::views::rfc3339),
                    })).collect::<Vec<_>>(),
                }),
                text.trim_end().to_owned(),
            );
        }
        Cmd::Propose {
            text,
            about,
            external,
        } => {
            use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
            use know_core::{AssertionKind, Unconfirmed, Validity};
            let Some(agent) = ctx.agent.as_deref() else {
                return Err(tr(
                    "Only agents propose, through kalangod; to remember something yourself use remember",
                )
                .into());
            };
            let st = &mut *store;
            let text = proposal_text(text)?;
            let about = proposal_about(about)?;
            let text = text_with_about(
                &about,
                &text,
                "What it is about holds a secret; nothing was proposed",
            )?;
            let provenance = proposal_source(external.as_deref())?;
            let taint = provenance.taint();
            let source = format!("agente:{agent}");
            let mine = st.agent_proposals(agent).map_err(err)?;
            let held = st.quarantine_from(&source).map_err(err)?;
            let excerpt = if about == "pessoa" {
                text.clone()
            } else {
                format!("{about}: {text}")
            };
            // text that gives orders is no memory, wherever it came from: the quarantine, which only the person reads.
            // Judged also as it is kept and read, `<about>: <text>`: an order split between the two is one order
            let ordered = know_core::defense::hidden_order(&text).is_some()
                || know_core::defense::hidden_order(&about).is_some()
                || know_core::defense::hidden_order(&excerpt).is_some();
            let quarantined = |cli: &Cli, repeated: bool| {
                print(
                    cli,
                    serde_json::json!({ "api": crate::views::API, "quarentena": true, "confirmado": false, "repetida": repeated }),
                    tr("The proposal gives orders to agents: it went to the quarantine, which only the person reads")
                        .to_owned(),
                );
            };
            let proposed = |cli: &Cli, id: &str| {
                print(
                    cli,
                    // (not the review: the queue is the person's)
                    serde_json::json!({
                        "api": crate::views::API, "id": id, "confirmado": false, "taint": taint.names(),
                    }),
                    trf(
                        "Proposed; it waits for the person in the review queue (not confirmed): {text}",
                        &[("text", text.clone())],
                    ),
                );
            };
            let repeated = |cli: &Cli, id: &str| {
                print(
                    cli,
                    serde_json::json!({ "api": crate::views::API, "id": id, "confirmado": false, "repetida": true }),
                    tr("Already proposed; it still waits for the person").to_owned(),
                );
            };
            // What matches something the person forgot (in any scope, of any sensitivity) or turned down for another
            // agent is not kept: only a review with no text in her queue, which she dismisses. To the agent it is
            // like any proposal it made (the same answer, an id of the same shape, counted in its limit, a repeat
            // answered as a repeat, and turned down when she dismisses it): telling them apart would let an agent ask
            // whether something it may not see ever existed. Only its own proposals turned down are refused aloud.
            // (The key is keyed with the store's secret: it never tells what it was made from.)
            let key = if ordered {
                st.secret_key("proposta-ordem", &know_core::norm(&excerpt))
            } else {
                st.secret_key("proposta", &proposal_key(&about, &text))
            }
            .map_err(err)?;
            // (a proposal is keyed by its words, as search reads them; one an earlier version keyed, with its accents
            // and signs, is found too: what she turned down then stays turned down)
            let key_before = if ordered {
                key.clone()
            } else {
                st.secret_key("proposta", &proposal_key_before(&about, &text))
                    .map_err(err)?
            };
            let keys = [key.as_str(), key_before.as_str()];
            let by_key = |st: &Store| -> Res<Vec<know_store::view::KeyedProposal>> {
                let mut all: Vec<know_store::view::KeyedProposal> = Vec::new();
                for k in keys {
                    for p in st.proposals_by_key(k).map_err(err)? {
                        if !all.iter().any(|q| q.review == p.review) {
                            all.push(p);
                        }
                    }
                }
                Ok(all)
            };
            let own_pending = mine.iter().find(|p| {
                p.key.as_deref().is_some_and(|k| keys.contains(&k))
                    && p.review_state == "pendente"
                    && !p.retracted
            });
            if ordered {
                // a repeat of this agent's adds nothing
                let folded = know_core::norm(&excerpt);
                if own_pending.is_some() || held.iter().any(|h| know_core::norm(h) == folded) {
                    quarantined(cli, true);
                    return Ok(());
                }
            } else {
                let same = by_key(st)?;
                if same
                    .iter()
                    .any(|p| p.agent == agent && p.decision.as_deref() == Some("rejeitado"))
                {
                    return Err(tr("Not proposed: the person already turned this down").into());
                }
                // this agent's own, still waiting
                if let Some(p) = own_pending {
                    repeated(cli, &p.assertion);
                    return Ok(());
                }
                // already the person's (proposed by any agent, or her own about the same entity): said only when
                // this agent may see it; otherwise a new proposal, so the answer tells nothing it may not see
                let f = caller_filter(st, ctx)?;
                let person_entity = person_entity_id(&about);
                let mut known: Vec<String> = same
                    .iter()
                    .filter(|p| p.status == "confirmed" && !p.retracted)
                    .map(|p| p.assertion.clone())
                    .collect();
                let folded = know_core::norm(&text);
                known.extend(
                    st.confirmed_about(&person_entity, &f)
                        .map_err(err)?
                        .into_iter()
                        .filter(|(_, t)| know_core::norm(t) == folded)
                        .map(|(id, _)| id),
                );
                for id in known {
                    if st
                        .node_visible(&NodeRef::Assertion(id.clone()), &f)
                        .map_err(err)?
                    {
                        print(
                            cli,
                            serde_json::json!({ "api": crate::views::API, "id": id, "confirmado": true, "repetida": true }),
                            tr("The person already confirmed this").to_owned(),
                        );
                        return Ok(());
                    }
                }
                // one of its own she confirmed, that it may not see now (confirmed into an entity hidden from agents, and
                // whatever became of it since: forgotten, retracted): answered as while it waited, so the answer never
                // tells that she acted, nor what she did with it after
                if let Some(p) = same
                    .iter()
                    .find(|p| p.agent == agent && p.decision.as_deref() == Some("aprovado"))
                {
                    repeated(cli, &p.assertion);
                    return Ok(());
                }
            }
            // one limit for all this agent left waiting for the person: its proposals (discarded ones too) and its
            // quarantine, before anything is kept or discarded. One she confirmed counts as still waiting unless the
            // agent sees it confirmed: to the agent it is waiting (a repeat answers so), and a slot it freed would tell
            // that she acted on what it may not see. (Each of its own is looked up, whatever its state: the time tells
            // only how many it made.)
            let f = caller_filter(st, ctx)?;
            let mut waiting = held.len();
            for p in &mine {
                let seen = st
                    .node_visible(&NodeRef::Assertion(p.assertion.clone()), &f)
                    .map_err(err)?;
                let seen_confirmed = seen && p.status == "confirmed" && !p.retracted;
                if p.review_state == "pendente"
                    || (p.decision.as_deref() == Some("aprovado") && !seen_confirmed)
                {
                    waiting += 1;
                }
            }
            let limit = if taint.is_empty() {
                PENDING_PER_AGENT
            } else {
                PENDING_PER_AGENT - PERSON_ROOM
            };
            if waiting >= limit {
                return Err(trf(
                    "This agent already has {n} proposals waiting for the person; nothing more until she reviews them",
                    &[("n", waiting.to_string())],
                ));
            }
            // (what the person forgot, in any of the forms forgetting leaves: `text_forgotten`, `name_forgotten`; and a
            // name she forgot said in its words, about anyone: what forgetting a name takes of what agents said, nothing
            // they say later keeps. Looked up whatever else decides, so the time never tells)
            // (each looked up before any decides: none is skipped because another already said so)
            let names = st.names_forgotten_in_text(&excerpt).map_err(err)?;
            let excerpt_forgotten = st.text_forgotten(&excerpt).map_err(err)?;
            let text_forgotten = st.text_forgotten(&text).map_err(err)?;
            let name_forgotten = about != "pessoa" && st.name_forgotten(&about).map_err(err)?;
            let turned_down = by_key(st)?
                .iter()
                .any(|p| p.decision.as_deref() == Some("rejeitado"));
            // (what she forgot is looked up also as the proposal is kept and shown, `<about>: <text>`: the name moved
            // between the two says the same words; an order held keeps the excerpt, and the name, too)
            let discard = names
                || excerpt_forgotten
                || text_forgotten
                || name_forgotten
                || !ordered && turned_down;
            if discard {
                let (id, review) = st
                    .tx(|tx| tx.add_discarded_proposal(agent, &key))
                    .map_err(err)?;
                // the same work as for a kept one (a key in the person's folder, which confirms nothing here: there
                // is nothing to confirm), so neither does the time it takes tell them apart. An order kept goes to
                // the quarantine with no key: one discarded gets none either
                if taint.is_empty() && !ordered {
                    issue_token(st, &review)?;
                }
                if ordered {
                    quarantined(cli, false);
                } else {
                    proposed(cli, &id);
                }
                return Ok(());
            }
            if ordered {
                st.tx(|tx| tx.add_quarantine(None, &source, "ordem_escondida", &excerpt))
                    .map_err(err)?;
                quarantined(cli, false);
                return Ok(());
            }
            // Until the person confirms, the proposal and what it is about stay in the pending scope, in no agent's
            // grant, about a stand-in of this agent's own (`prop-…`): no entity of the person's is created or
            // changed, and no agent (this one included) finds it. `confirmar` moves it to her scope and entity.
            let about_sensitivity = know_core::privacy::detect(&about).sensitivity;
            let stand_in = proposal_stand_in(agent, &about);
            // a model's restatement of what it learned: a hypothesis (AGENTS.md), never more until the person says so
            let a = NewAssertion {
                subject_id: stand_in.clone(),
                predicate: Predicate::RelatedTo,
                label: None,
                object: Object::None,
                text: text.clone(),
                status: Unconfirmed::Hypothesis,
                kind: AssertionKind::Fact,
                validity: Validity::recorded_now(),
                scope: Scope::Pending,
                sensitivity: know_core::privacy::detect(&text)
                    .sensitivity
                    .max(about_sensitivity),
                taint,
            };
            let (id, review) = st
                .tx(|tx| {
                    tx.insert_entity_if_absent(
                        &stand_in,
                        &NewEntity {
                            kind: "pessoa".into(),
                            name: about.clone(),
                            aliases: vec![],
                            scope: Scope::Pending,
                            sensitivity: about_sensitivity,
                            taint,
                            prov_rank: provenance.rank(),
                        },
                    )?;
                    let id = tx.insert_assertion(&a, &[], &[])?;
                    let r = tx.add_review(
                        "fato",
                        &id,
                        &serde_json::json!({ "motivo": "agente", "agente": agent, "origem": provenance.to_string(), "chave": key }),
                    )?;
                    Ok((id, r))
                })
                .map_err(err)?;
            // the person confirms it in the app with a one-time token only her session reads (never the agent:
            // kalangod's sandbox denies the folder); external text never gets one (`views::confirmable`)
            if taint.is_empty() {
                issue_token(st, &review)?;
            }
            proposed(cli, &id);
        }
    }
    Ok(())
}

fn show(st: &Store, node: &NodeRef, f: &know_core::ScopeFilter) -> Res<serde_json::Value> {
    match node {
        NodeRef::Document(id) => crate::views::document_json(st, *id, f),
        NodeRef::Entity(id) => crate::views::entity_json(st, id, f),
        NodeRef::Assertion(id) => crate::views::assertion_json(st, id, f),
        NodeRef::Unit(id) => crate::views::unit_json(st, *id, f),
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
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    /// The command runs inside `kalango-knowd`.
    pub served: bool,
    /// The caller is the person: the service checked `SO_PEERCRED` and that the caller lives outside the agents'
    /// slice; run directly, the process checks its own cgroup. Every command refuses a context where this is false
    /// and no agent is named; the review queue, the quarantine and every other command of hers refuse an agent too.
    pub person: bool,
    /// The agent a kalangod request is for (a valid id, [`crate::valid_agent_id`]): the command runs with that
    /// agent's grant (§6.6: `pessoal` and its own scope, nothing sensitive) and only if
    /// [`crate::agent_request_allowed`]. Never set together with `person`.
    pub agent: Option<String>,
}

impl Ctx {
    /// Inside the service, after the peer check of the connection.
    pub fn served_person() -> Self {
        Self {
            served: true,
            person: true,
            agent: None,
        }
    }

    /// Inside the service, for a request kalangod sent on behalf of `agent` (already checked by
    /// [`crate::valid_agent_id`]).
    pub fn served_agent(agent: &str) -> Self {
        Self {
            served: true,
            person: false,
            agent: Some(agent.to_owned()),
        }
    }

    /// In the CLI process itself: the person unless this process runs inside the agents' slice (fails closed when
    /// the cgroup cannot be read).
    pub fn direct() -> Self {
        let slice = crate::peer::agents_slice();
        let person = std::fs::read_to_string("/proc/self/cgroup")
            .map(|cg| !crate::peer::in_slice(&cg, &slice))
            .unwrap_or(false);
        Self {
            served: false,
            person,
            agent: None,
        }
    }
}

fn require_person(ctx: &Ctx) -> Res<()> {
    if ctx.person && ctx.agent.is_none() {
        Ok(())
    } else {
        Err(tr("Only you can do this: agents reach knowledge through kalangod's tools").into())
    }
}

/// Only the person or an agent kalangod names: anyone else is refused, whatever the command.
fn require_caller(ctx: &Ctx) -> Res<()> {
    if ctx.person || ctx.agent.is_some() {
        Ok(())
    } else {
        Err(tr("Only you can do this: agents reach knowledge through kalangod's tools").into())
    }
}

/// What the caller may see: an agent's grant (§6.6) for a kalangod request, the person's whole database for her,
/// nothing for anyone else (fails closed, also where `run`'s own check would not have refused).
fn caller_filter(st: &Store, ctx: &Ctx) -> Res<ScopeFilter> {
    require_caller(ctx)?;
    match &ctx.agent {
        Some(a) => Ok(ScopeFilter::agent_default(a)),
        None => person_filter(st),
    }
}

/// An agent's proposal as it will be stored: spaces folded, secrets taken out, one short sentence, no control
/// characters and no invisible ones (`know_core::defense::invisible`: what is scanned for orders leaves them out, so a
/// text with them would be judged as one string and shown, keyed and kept as another).
fn proposal_text(raw: &str) -> Res<String> {
    let folded = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.is_empty()
        || raw
            .chars()
            .any(|c| c.is_control() && !c.is_whitespace() || know_core::defense::invisible(c))
    {
        return Err(tr("A proposal is one short sentence of plain text").into());
    }
    if folded.chars().count() > PROPOSAL_MAX_CHARS {
        return Err(trf(
            "A proposal has at most {n} characters",
            &[("n", PROPOSAL_MAX_CHARS.to_string())],
        ));
    }
    // a secret is never kept: what is left is what the person would see in the queue
    Ok(know_core::privacy::redact_secrets(&folded)
        .map(|(t, _)| t)
        .unwrap_or(folded))
}

/// `text` as read with what it is about (`<about>: <text>`, how a fact and a proposal are kept and shown): a secret the
/// two make together (`--about="senha do wifi"` and the password as the text) comes out of the text; one the redactor
/// takes across both is refused (`refusal`), as a secret in the name is.
fn text_with_about(about: &str, text: &str, refusal: &'static str) -> Res<String> {
    match know_core::privacy::redact_secrets(&format!("{about}: {text}")) {
        None => Ok(text.to_owned()),
        Some((joined, _)) => joined
            .strip_prefix(&format!("{about}: "))
            .map(str::to_owned)
            .ok_or_else(|| tr(refusal).into()),
    }
}

/// What a proposal is about, as `propose` stores it: spaces folded, a short name, no control characters and no
/// invisible ones (as `proposal_text`), never a secret (refused, not cut: a name with a hole in it names nothing).
fn proposal_about(raw: &str) -> Res<String> {
    let about = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if about.is_empty()
        || about.chars().count() > 80
        || raw
            .chars()
            .any(|c| c.is_control() || know_core::defense::invisible(c))
    {
        return Err(tr("What it is about is a short name").into());
    }
    // (kalangod glues it to its switch, `--about=…`; a name that starts with a dash is still refused, so no caller
    // that splits it from the switch ever turns it into one of this command's switches)
    if about.starts_with('-') {
        return Err(tr("What it is about is a name: it cannot start with a dash").into());
    }
    if know_core::privacy::redact_secrets(&about).is_some() {
        return Err(tr("What it is about holds a secret; nothing was proposed").into());
    }
    Ok(about)
}

/// The stand-in entity of an agent's proposals about `about` while they wait (`prop-…`, apart from the person's
/// `ent-…` ids, and one per agent: no agent's stand-in is another's).
fn proposal_stand_in(agent: &str, about: &str) -> String {
    format!(
        "prop-{}",
        &know_core::sha256_hex(format!("{agent}\n{}", know_core::norm(about)).as_bytes())[..16]
    )
}

/// A review's `motivo`.
fn proposal_reason(detail_json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(detail_json).ok()?["motivo"]
        .as_str()
        .map(str::to_owned)
}

/// Issues the one-time token of an agent's proposal in the person's runtime folder (none without one).
fn issue_token(st: &mut Store, review: &str) -> Res<()> {
    if let Ok((fd, _)) = crate::confirm::confirm_dir() {
        if let Ok(t) = crate::confirm::issue(&fd, review) {
            st.tx(|tx| tx.set_review_token(review, Some(&crate::confirm::token_sha(&t))))
                .map_err(err)?;
        }
    }
    Ok(())
}

/// The id of the person's entity named `about` (the one `remember` uses: `ent-…` of "pessoa:<about>").
fn person_entity_id(about: &str) -> String {
    format!(
        "ent-{}",
        &know_core::sha256_hex(format!("pessoa:{}", know_core::norm(about)).as_bytes())[..16]
    )
}

/// What makes two proposals the same, for every agent: their words as they are kept and shown, `<about>: <text>`, as
/// search reads them (`know_core::words_form`): `--about Bia "Prefere chá"` and `"Bia prefere cha"` say the same.
fn proposal_key(about: &str, text: &str) -> String {
    let said = if about == "pessoa" {
        text.to_owned()
    } else {
        format!("{about}: {text}")
    };
    know_core::sha256_hex(know_core::words_form(&said).as_bytes())
}

/// [`proposal_key`] as versions before it was read by words made it (`norm`, accents and signs kept).
fn proposal_key_before(about: &str, text: &str) -> String {
    know_core::sha256_hex(
        format!("{}\n{}", know_core::norm(about), know_core::norm(text)).as_bytes(),
    )
}

/// The person's entity a confirmed proposal goes to (`ent-…` of "pessoa:<about>", the id `remember` uses), and how
/// to create it when it is not there yet; one that exists is left as it is.
fn proposal_entity(st: &Store, assertion: &str) -> Res<(String, know_core::model::NewEntity)> {
    let a = st.assertion(assertion).map_err(err)?;
    let about = st
        .entity(&a.subject_id)
        .map_err(err)?
        .map(|e| e.name)
        .unwrap_or_else(|| "pessoa".into());
    let id = person_entity_id(&about);
    let e = know_core::model::NewEntity {
        kind: "pessoa".into(),
        sensitivity: know_core::privacy::detect(&about).sensitivity,
        name: about,
        aliases: vec![],
        scope: Scope::Personal,
        taint: know_core::Taint::NONE,
        prov_rank: know_core::Provenance::Agent.rank(),
    };
    Ok((id, e))
}

/// `--external` of `propose`: which outside source the text came from.
fn proposal_source(external: Option<&str>) -> Res<know_core::Provenance> {
    use know_core::{ExternalKind, Provenance};
    Ok(match external.map(str::trim) {
        None => Provenance::Agent,
        Some("web") => Provenance::External(ExternalKind::Web),
        Some("file" | "arquivo") => Provenance::External(ExternalKind::File),
        Some("mail" | "email") => Provenance::External(ExternalKind::Mail),
        Some("tool" | "ferramenta") => Provenance::External(ExternalKind::Tool),
        Some(other) => {
            return Err(trf(
                "Unknown source: {value}",
                &[("value", other.chars().take(40).collect())],
            ))
        }
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What a caller may see is nothing when it is neither the person nor an agent kalangod names.
    #[test]
    fn a_caller_neither_the_person_nor_an_agent_sees_nothing() {
        let d = tempfile::tempdir().unwrap();
        let st = Store::open(&d.path().join("mind.db")).unwrap();
        let nobody = Ctx {
            served: true,
            person: false,
            agent: None,
        };
        assert!(caller_filter(&st, &nobody).is_err());
        assert!(caller_filter(&st, &Ctx::served_person()).is_ok());
        assert!(caller_filter(&st, &Ctx::served_agent("a1")).is_ok());
    }

    /// The person's own commands (behind `require_person`) are never an agent's, whatever else let the request in.
    #[test]
    fn what_a_proposal_is_about_never_starts_with_a_dash() {
        for bad in ["--scope", "-x", "  --confirm", "--about=pessoal"] {
            assert!(proposal_about(bad).is_err(), "{bad:?}");
        }
        assert_eq!(proposal_about("Ana --confirm").unwrap(), "Ana --confirm");
        assert_eq!(proposal_about(" Ana  Souza ").unwrap(), "Ana Souza");
    }

    #[test]
    fn only_the_person_passes_require_person() {
        assert!(require_person(&Ctx::served_person()).is_ok());
        assert!(require_person(&Ctx::served_agent("a1")).is_err());
        // (even a context that says "person" and names an agent: an agent's request)
        let both = Ctx {
            served: true,
            person: true,
            agent: Some("a1".into()),
        };
        assert!(require_person(&both).is_err());
    }
}
