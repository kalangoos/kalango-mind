//! The Explorador's model (docs/TELAS.md §3.1 items 1 and 2): what `search` and `show` say, turned into rows,
//! states, epistemic chains and inspector sections. Pure functions, tested without GTK.
//!
//! Everything here is DATA from the service: note text and evidence are shown as text and never interpreted
//! (the screens use plain labels, never markup). The search filters ([`Filters`]) only offer the words the service
//! takes; what it does not filter on (outside content, the spaces a person may see) is said plainly, never faked,
//! and `docs/TELAS-PEDIDOS-SERVICO.md` records the request.

use serde_json::Value;

use crate::api::ApiError;
use crate::i18n::{tr, trf};
use crate::vm::Tone;

/// How many entities and how many excerpts one page of a search asks for ("Mostrar mais" asks for the next page).
pub const SEARCH_LIMIT: usize = 20;
/// The header search waits this long after the last key before asking (docs/TELAS.md §5.2).
pub const SEARCH_DELAY_MS: u32 = 120;
/// Text shown from a note or an evidence is cut here (a pasted wall of text must not break the layout).
const SHOWN_MAX: usize = 600;

// ---- search

/// An entity the search found by name.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct EntityHit {
    pub entity_id: String,
    pub name: String,
    pub kind: String,
}

/// A text excerpt the search found (the fields of the service's `Hit` the screen reads).
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub unit_id: i64,
    pub document_path: Option<String>,
    pub block_ref: Option<String>,
    pub title: String,
    pub snippet: String,
    pub provenance: String,
    pub taint_kinds: Vec<String>,
    pub in_facts: bool,
    /// `bm25`, or `recentes` when every term is too frequent to rank.
    pub ranking: String,
}

/// `search --json`.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct SearchAnswer {
    #[serde(rename = "entidades")]
    pub entities: Vec<EntityHit>,
    #[serde(rename = "trechos")]
    pub snippets: Vec<Snippet>,
    /// Entities plus excerpts that match (the service counts beyond the page it returns).
    pub total: Option<u64>,
    #[serde(rename = "total_entidades")]
    pub total_entities: Option<u64>,
    #[serde(rename = "total_trechos")]
    pub total_snippets: Option<u64>,
    /// The service stopped counting: the totals are "at least".
    #[serde(rename = "total_aproximado")]
    pub total_capped: bool,
    /// Where this page starts and how long it is; the entities and the excerpts are paged side by side.
    pub offset: usize,
    pub limit: usize,
}

impl SearchAnswer {
    /// Entities and excerpts loaded so far (what the service's totals count).
    pub fn loaded(&self) -> usize {
        self.entities.len() + self.snippets.len()
    }

    /// Where the next page starts.
    pub fn next_offset(&self) -> usize {
        self.offset + self.limit
    }

    /// The service has entities or excerpts beyond the pages loaded (an older service without the per-kind totals
    /// never offers more).
    pub fn has_more(&self) -> bool {
        if self.limit == 0 {
            return false;
        }
        let next = self.next_offset() as u64;
        self.total_entities.is_some_and(|t| t > next)
            || self.total_snippets.is_some_and(|t| t > next)
    }

    /// Adds the next page. An item already loaded is not repeated (the first page and the next ones may tie
    /// differently); the totals and the position are the newest page's.
    pub fn append(&mut self, page: SearchAnswer) {
        for e in page.entities {
            if !self.entities.iter().any(|x| x.entity_id == e.entity_id) {
                self.entities.push(e);
            }
        }
        for s in page.snippets {
            if s.unit_id <= 0 || !self.snippets.iter().any(|x| x.unit_id == s.unit_id) {
                self.snippets.push(s);
            }
        }
        self.total = page.total;
        self.total_entities = page.total_entities;
        self.total_snippets = page.total_snippets;
        self.total_capped = page.total_capped;
        self.offset = page.offset;
        self.limit = page.limit;
    }
}

/// What a row stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Entity,
    Note,
}

/// One line of the results list.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultRow {
    /// What `show` and `forget` take (an entity id, a note path); `None` when the service gave no way to open it.
    pub target: Option<String>,
    pub kind: RowKind,
    pub title: String,
    pub subtitle: String,
    pub snippet: Option<String>,
    /// Where in the note (`path#^block`), for the card.
    pub place: Option<String>,
    pub taint: Vec<String>,
    /// More excerpts of the same note that are folded into this row.
    pub more: usize,
}

impl ResultRow {
    pub fn tainted(&self) -> bool {
        !self.taint.is_empty()
    }
}

/// The rows of an answer: entities first, then the notes (one row per note, in the service's order).
pub fn rows(a: &SearchAnswer) -> Vec<ResultRow> {
    let mut out: Vec<ResultRow> = a
        .entities
        .iter()
        .map(|e| ResultRow {
            target: Some(e.entity_id.clone()),
            kind: RowKind::Entity,
            title: shown(&e.name),
            subtitle: kind_label(&e.kind),
            snippet: None,
            place: None,
            taint: Vec::new(),
            more: 0,
        })
        .collect();
    let mut seen: Vec<String> = Vec::new();
    for s in &a.snippets {
        if let Some(path) = &s.document_path {
            if let Some(i) = seen.iter().position(|p| p == path) {
                let row = out.iter_mut().filter(|r| r.kind == RowKind::Note).nth(i);
                if let Some(row) = row {
                    row.more += 1;
                    for k in &s.taint_kinds {
                        if !row.taint.contains(k) {
                            row.taint.push(k.clone());
                        }
                    }
                }
                continue;
            }
            seen.push(path.clone());
        }
        let place = match (&s.document_path, &s.block_ref) {
            (Some(p), Some(b)) => Some(format!("{p}#^{b}")),
            (Some(p), None) => Some(p.clone()),
            _ => None,
        };
        let title = match &s.document_path {
            Some(p) => file_stem(p),
            None => note_title(&s.title),
        };
        out.push(ResultRow {
            // a hit without a note still opens: its own excerpt (`show unit:<id>`)
            target: s
                .document_path
                .clone()
                .or_else(|| (s.unit_id > 0).then(|| format!("unit:{}", s.unit_id))),
            kind: RowKind::Note,
            title: shown(&title),
            subtitle: provenance_label(&s.provenance),
            snippet: Some(shown(&s.snippet.replace('\n', " "))),
            place,
            taint: s.taint_kinds.clone(),
            more: 0,
        });
        // keep `seen` aligned with the note rows (a hit without a path is a row too)
        if s.document_path.is_none() {
            seen.push(String::new());
        }
    }
    out
}

/// The first part of a `Document > Heading` title.
fn note_title(title: &str) -> String {
    title.split(" > ").next().unwrap_or(title).to_owned()
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name).to_owned()
}

/// Characters that change how text reads without being seen: bidi overrides and isolates, zero-width marks, the
/// soft hyphen and the BOM. A hostile excerpt could use them to disguise what it shows.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
        | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
        | '\u{FFF0}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// Cuts long text at a character boundary and drops control and invisible characters (nothing from a note may
/// steer the layout or disguise what it shows).
pub fn shown(s: &str) -> String {
    let clean: String = s
        .chars()
        .filter(|c| (!c.is_control() || *c == '\n') && !invisible(*c))
        .collect();
    if clean.chars().count() > SHOWN_MAX {
        let cut: String = clean.chars().take(SHOWN_MAX).collect();
        format!("{cut}…")
    } else {
        clean
    }
}

/// The service's formula of the confidence (`show` → `conta.formula`), word for word.
const SERVICE_FORMULA: &str = "peso(e) = prior(procedencia) × suporte × decaimento; confianca = 1 − Π(1 − peso) sobre fontes independentes (a mesma fonte conta uma vez); × (1 − 0,5 × maior contradição vigente); teto 0,85 para hipótese e 0,60 só com fontes externas";

/// The formula in the person's language when it is the one the app knows; another one (a newer service) is shown
/// as it came, cleaned.
pub fn formula_text(service: &str) -> String {
    if service == SERVICE_FORMULA {
        tr("weight(e) = prior(provenance) × support × decay; confidence = 1 − Π(1 − weight) over independent sources (the same source counts once); × (1 − 0.5 × the largest contradiction in force); cap 0.85 for a hypothesis and 0.60 with only outside sources").to_owned()
    } else {
        shown(service)
    }
}

/// The kind of an evidence's source in words (`vault_block` → "trecho de nota do cofre"); an unknown kind is left out
/// rather than shown as the service's id.
pub fn source_kind_label(kind: &str) -> Option<String> {
    let t = match kind {
        "vault_block" => tr("read from a vault note"),
        "conversation_turn" => tr("said in a conversation"),
        "person_statement" => tr("said by you"),
        "trace_span" => tr("from an agent's trace"),
        "episode" => tr("from an episode"),
        "file_range" => tr("from a file"),
        "web_page" => tr("from a web page"),
        "mail" => tr("from an e-mail"),
        "system_observation" => tr("seen by the system"),
        "derived_from" => tr("derived from another item"),
        _ => return None,
    };
    Some(t.to_owned())
}

/// An outside-content kind (`web`, `paste`, ...) in words. A kind the app does not know yet still reads as
/// "outside", never as the service's word.
pub fn taint_kind_label(kind: &str) -> String {
    match kind {
        "web" => tr("web"),
        "mail" => tr("e-mail"),
        "file" => tr("file"),
        "tool" => tr("tool"),
        "paste" => tr("pasted"),
        "unknown" => tr("unknown origin"),
        _ => tr("outside"),
    }
    .to_owned()
}

/// Where an item came from, in words (`vault:own` is the person's own note, `external:web` a web page).
pub fn provenance_label(p: &str) -> String {
    // an entity aggregates the provenance of its own items: "vault:own, external:web"
    if p.contains(", ") {
        return p
            .split(", ")
            .map(provenance_label)
            .collect::<Vec<_>>()
            .join(", ");
    }
    match p {
        "vault:own" | "own" => tr("Vault note").to_owned(),
        "vault:agent" => tr("Vault note written by an agent").to_owned(),
        "user" => tr("Said by you").to_owned(),
        "agent" => tr("An agent").to_owned(),
        "tool_local" => tr("A local tool").to_owned(),
        "external" => tr("From outside").to_owned(),
        "" | "unknown" => tr("Unknown source").to_owned(),
        other => match other.strip_prefix("external:") {
            Some(k) => trf("From outside ({kind})", &[("kind", taint_kind_label(k))]),
            None => tr("Other source").to_owned(),
        },
    }
}

/// The service's kind word (`pessoa`, `projeto`, ...) in words. A kind the person made up in their notes is their
/// own word, shown with a capital.
pub fn kind_label(kind: &str) -> String {
    let t = match kind.trim().to_lowercase().as_str() {
        "pessoa" | "person" => tr("Person"),
        "projeto" | "project" => tr("Project"),
        "nota" | "note" => tr("Note"),
        "conceito" | "concept" => tr("Concept"),
        "lugar" | "place" => tr("Place"),
        "organizacao" | "organização" | "organization" => tr("Organization"),
        "dispositivo" | "device" => tr("Device"),
        "episodio" | "episódio" | "episode" => tr("Episode"),
        "gerada" => tr("Generated note"),
        "memoria" | "memória" => tr("Agent memory"),
        "anexo" => tr("Attachment"),
        "quadro" | "canvas" => tr("Canvas"),
        "desenho" | "excalidraw" => tr("Drawing"),
        "" => tr("Item"),
        _ => {
            let w = shown(kind.trim());
            let mut c = w.chars();
            return match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => tr("Item").to_owned(),
            };
        }
    };
    t.to_owned()
}

/// A mark the vault scan left on a note (`copia_de_conflito`, ...) in words.
pub fn flag_label(flag: &str) -> String {
    match flag {
        "copia_de_conflito" => tr("conflict copy"),
        "editada_pela_pessoa" => tr("edited by you"),
        "frontmatter_aberto" => tr("frontmatter not closed"),
        "frontmatter_nao_editavel" => tr("frontmatter the engine cannot edit"),
        "grande_demais" => tr("too big to read whole"),
        "id_de_bloco_invalido" => tr("invalid block id"),
        "id_de_bloco_repetido" => tr("repeated block id"),
        "limite_de_registros" => tr("record limit reached"),
        "links_ambiguos" => tr("ambiguous links"),
        "marcadores_de_merge" => tr("git merge markers"),
        "nome_com_caractere_que_quebra_link" => tr("name with a character that breaks links"),
        "quarentena" => tr("part in quarantine"),
        "recorte_da_web" => tr("web clipping"),
        "sincronizado" => tr("synced"),
        _ => tr("other mark"),
    }
    .to_owned()
}

/// A scope in words: `pessoal`, `compartilhado`, a space (`espaco:trabalho` is the person's own name for it), an
/// agent's or a flow's.
pub fn scope_label(scope: &str) -> String {
    let cap = |w: &str| {
        let w = shown(w);
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    };
    match scope {
        "pessoal" => tr("Personal").to_owned(),
        "compartilhado" => tr("Shared").to_owned(),
        s => {
            if let Some(n) = s.strip_prefix("espaco:").filter(|n| !n.is_empty()) {
                cap(n)
            } else if let Some(n) = s.strip_prefix("agente:").filter(|n| !n.is_empty()) {
                trf("Agent {name}", &[("name", shown(n))])
            } else if let Some(n) = s.strip_prefix("fluxo:").filter(|n| !n.is_empty()) {
                trf("Flow {name}", &[("name", shown(n))])
            } else {
                tr("Other scope").to_owned()
            }
        }
    }
}

/// A sensitivity in words (`comum`, `pessoal`, `sensivel`).
pub fn sensitivity_label(s: &str) -> String {
    match s {
        "comum" => tr("common"),
        "pessoal" => tr("personal"),
        "sensivel" => tr("sensitive"),
        _ => tr("unknown sensitivity"),
    }
    .to_owned()
}

/// What the results area says. Pure: the screen only draws it.
#[derive(Clone, Debug, PartialEq)]
pub enum SearchPhase {
    /// Nothing typed yet.
    Idle,
    /// Asked, waiting (the old rows stay until the new answer comes).
    Loading {
        query: String,
    },
    Done {
        query: String,
        rows: Vec<ResultRow>,
        ranking: String,
        total: Option<u64>,
        /// Entities and excerpts loaded (several excerpts of one note fold into one row).
        loaded: usize,
        /// The total is "at least".
        capped: bool,
        /// The service has a next page.
        more: bool,
    },
    Failed {
        query: String,
        error: ApiError,
    },
}

impl SearchPhase {
    pub fn from_answer(query: &str, r: Result<SearchAnswer, ApiError>) -> SearchPhase {
        match r {
            Ok(a) => {
                let ranking = a
                    .snippets
                    .first()
                    .map(|s| s.ranking.clone())
                    .unwrap_or_else(|| "bm25".into());
                SearchPhase::Done {
                    query: query.to_owned(),
                    rows: rows(&a),
                    ranking,
                    total: a.total,
                    loaded: a.loaded(),
                    capped: a.total_capped,
                    more: a.has_more(),
                }
            }
            Err(error) => SearchPhase::Failed {
                query: query.to_owned(),
                error,
            },
        }
    }
}

/// The words of a results area that has no rows to list: (title, text), `None` when there are rows.
pub fn results_empty_text(p: &SearchPhase) -> Option<(String, String)> {
    match p {
        SearchPhase::Idle => Some((
            tr("Search to begin").into(),
            tr("Type in the field above (Ctrl K). The service does not list everything yet: a search needs a word.").into(),
        )),
        SearchPhase::Loading { .. } => None,
        SearchPhase::Done { rows, query, .. } if rows.is_empty() => Some((
            tr("Nothing found").into(),
            trf(
                "No note or entity has “{query}”. Try another word, or import more notes.",
                &[("query", shown(query))],
            ),
        )),
        SearchPhase::Done { .. } => None,
        SearchPhase::Failed { error, .. } => Some((tr("The search did not run").into(), error_text(error))),
    }
}

pub fn error_text(e: &ApiError) -> String {
    match e {
        ApiError::Off => tr("The engine is stopped.").into(),
        ApiError::TimedOut => tr("The engine took too long to answer.").into(),
        ApiError::Service(m) => shown(m),
        ApiError::Broken(_) => broken_text().into(),
    }
}

/// An answer the window could not read (an io or JSON error, in English and technical: not shown).
pub fn broken_text() -> &'static str {
    tr("The engine answered something this window cannot read. Nothing was changed; try again.")
}

/// The words of a search that found nothing while some filter narrows it.
pub fn filtered_empty_text(query: &str) -> (String, String) {
    (
        tr("Nothing found with these filters").into(),
        trf(
            "Nothing matches “{query}” with the filters above. Widen them or clear them.",
            &[("query", shown(query))],
        ),
    )
}

/// The footer line under the results (what the service did, said plainly): "Mostrando 8 de 14 · por relevância".
/// `loaded` counts entities and excerpts, as the service's `total` does.
pub fn results_footer(loaded: usize, total: Option<u64>, capped: bool, ranking: &str) -> String {
    let order = if ranking == "recentes" {
        tr("most recent first (the words are too common to rank)")
    } else {
        tr("by relevance")
    };
    let n = loaded.to_string();
    match total {
        Some(t) if capped => trf(
            "Showing {n} of more than {total} · {order}",
            &[
                ("n", n),
                ("total", t.to_string()),
                ("order", order.to_owned()),
            ],
        ),
        Some(t) if t > loaded as u64 => trf(
            "Showing {n} of {total} · {order}",
            &[
                ("n", n),
                ("total", t.to_string()),
                ("order", order.to_owned()),
            ],
        ),
        _ if loaded == 1 => trf("One found · {order}", &[("order", order.to_owned())]),
        _ => trf(
            "{n} found · {order}",
            &[("n", n), ("order", order.to_owned())],
        ),
    }
}

/// The number in the "Resultados" pill: the service's total when it sent one ("10000+" when it stopped counting),
/// otherwise the rows on screen.
pub fn results_count(total: Option<u64>, capped: bool, rows: usize) -> String {
    match total {
        Some(t) if capped => format!("{t}+"),
        Some(t) => t.to_string(),
        None => rows.to_string(),
    }
}

// ---- filters

/// A filter of the Explorer that keeps some words of a fixed list the service takes (`search --kind/--status/
/// --source/--scope`). Every word on is the same as no filter: nothing is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facet {
    Kind,
    State,
    Source,
    Scope,
}

/// The kinds the engine writes: notes (`nota`, `gerada`), the vault's other files (`anexo`, `quadro`, `desenho`),
/// the entities of `remember` (`conceito` by default, `pessoa`, `projeto`) and the agent's memory (`memoria`).
const KIND_WORDS: [&str; 9] = [
    "nota", "pessoa", "projeto", "conceito", "gerada", "memoria", "anexo", "quadro", "desenho",
];
/// The epistemic states (`know_core::Status`).
const STATE_WORDS: [&str; 4] = ["record", "hypothesis", "fact", "confirmed"];
/// Every provenance as the service writes it (`know_core::Provenance`).
const SOURCE_WORDS: [&str; 12] = [
    "vault:own",
    "vault:agent",
    "user",
    "agent",
    "tool_local",
    "external:web",
    "external:mail",
    "external:file",
    "external:tool",
    "external:paste",
    "external:unknown",
    "unknown",
];
/// The scopes the window can name. The spaces are not here: no call of the service lists them.
const SCOPE_WORDS: [&str; 2] = ["pessoal", "compartilhado"];

impl Facet {
    pub const ALL: [Facet; 4] = [Facet::Kind, Facet::State, Facet::Source, Facet::Scope];

    fn index(self) -> usize {
        match self {
            Facet::Kind => 0,
            Facet::State => 1,
            Facet::Source => 2,
            Facet::Scope => 3,
        }
    }

    /// The service's words, in the order the menu lists them.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Facet::Kind => &KIND_WORDS,
            Facet::State => &STATE_WORDS,
            Facet::Source => &SOURCE_WORDS,
            Facet::Scope => &SCOPE_WORDS,
        }
    }

    /// The switch of `search` that takes the words.
    pub fn switch(self) -> &'static str {
        match self {
            Facet::Kind => "--kind",
            Facet::State => "--status",
            Facet::Source => "--source",
            Facet::Scope => "--scope",
        }
    }

    /// For widget names (`filter-kind`, ...).
    pub fn key(self) -> &'static str {
        match self {
            Facet::Kind => "kind",
            Facet::State => "state",
            Facet::Source => "source",
            Facet::Scope => "scope",
        }
    }

    pub fn title(self) -> String {
        match self {
            Facet::Kind => tr("Type"),
            Facet::State => tr("State"),
            Facet::Source => tr("Source"),
            Facet::Scope => tr("Scope"),
        }
        .to_owned()
    }

    pub fn icon(self) -> Option<&'static str> {
        match self {
            Facet::Kind => Some("filter"),
            Facet::Scope => Some("lock"),
            Facet::State | Facet::Source => None,
        }
    }

    /// One word in the person's language (the same helpers the rows and the inspector use).
    pub fn word_label(self, word: &str) -> String {
        match self {
            Facet::Kind => kind_label(word),
            Facet::State => Status::from_key(word).label(),
            Facet::Source => provenance_label(word),
            Facet::Scope => scope_label(word),
        }
    }

    /// The summary when nothing is narrowed (pt-BR agrees with the noun: "todos", "todas").
    fn all_label(self) -> String {
        match self {
            Facet::Kind => tr("all kinds"),
            Facet::State => tr("all states"),
            Facet::Source => tr("all sources"),
            Facet::Scope => tr("all scopes"),
        }
        .to_owned()
    }

    /// What narrowing by this filter means, said in the menu.
    pub fn note(self) -> String {
        match self {
            Facet::Kind => tr("An excerpt that is in no note (one released from the quarantine, the agent's memory) has no type: narrowing by type leaves it out."),
            Facet::State => tr("Keeps the notes and entities with an assertion in the checked states."),
            Facet::Source => tr("An excerpt by its own source; an entity by the source of its note or of an evidence."),
            Facet::Scope => tr("Keeps what lives in the checked scopes; it never shows more than you may see."),
        }
        .to_owned()
    }
}

/// When the engine recorded what a search finds: it filters on the moment the engine indexed an excerpt and the
/// last update of an entity (`--since` / `--until`), not on the note's own date nor on when a fact holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Recorded {
    #[default]
    Any,
    Days7,
    Days30,
    Months12,
    /// Before the last 12 months.
    Older,
}

impl Recorded {
    pub const ALL: [Recorded; 5] = [
        Recorded::Any,
        Recorded::Days7,
        Recorded::Days30,
        Recorded::Months12,
        Recorded::Older,
    ];

    pub fn title() -> String {
        tr("Recorded").to_owned()
    }

    pub fn label(self) -> String {
        match self {
            Recorded::Any => tr("any date"),
            Recorded::Days7 => tr("last 7 days"),
            Recorded::Days30 => tr("last 30 days"),
            Recorded::Months12 => tr("last 12 months"),
            Recorded::Older => tr("over 12 months ago"),
        }
        .to_owned()
    }

    /// What the filter acts on, said in the menu.
    pub fn note() -> String {
        tr("When the engine indexed the excerpt, or last updated the entity. Not the note's own date, nor when a fact holds in the world.").to_owned()
    }

    /// The switches for `today` (days since 1970-01-01, the service reads the dates at 00:00 UTC). The windows count
    /// today: 7 days are today and the 6 before; "over 12 months ago" ends where "last 12 months" begins.
    pub fn args(self, today: i64) -> Vec<String> {
        let since = |back: i64| vec!["--since".to_owned(), iso_day(today - back)];
        match self {
            Recorded::Any => Vec::new(),
            Recorded::Days7 => since(6),
            Recorded::Days30 => since(29),
            Recorded::Months12 => since(364),
            Recorded::Older => vec!["--until".to_owned(), iso_day(today - 365)],
        }
    }
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian; H. Hinnant's algorithm, as `know_core::time`).
#[cfg(test)]
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD` of a day number (the inverse of [`days_from_civil`]).
pub fn iso_day(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Today in days since 1970-01-01, UTC (the clock of the machine; the service's day starts at 00:00 UTC too).
pub fn today() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    secs.div_euclid(86_400)
}

/// The filters of the Explorer. Pure: the screen draws the summaries and sends [`Filters::args`] with the search.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    /// Per facet (in [`Facet::ALL`] order), the words switched off; empty means no filter.
    off: [Vec<&'static str>; 4],
    recorded: Recorded,
}

impl Filters {
    pub fn is_on(&self, f: Facet, word: &str) -> bool {
        !self.off[f.index()].contains(&word)
    }

    pub fn on_words(&self, f: Facet) -> Vec<&'static str> {
        f.words()
            .iter()
            .copied()
            .filter(|w| self.is_on(f, w))
            .collect()
    }

    /// Some word of `f` is off: the search is narrowed by it.
    pub fn narrowed(&self, f: Facet) -> bool {
        !self.off[f.index()].is_empty()
    }

    /// Nothing narrows the search.
    pub fn is_default(&self) -> bool {
        Facet::ALL.iter().all(|f| !self.narrowed(*f)) && self.recorded == Recorded::Any
    }

    /// Switches one word on or off; an unknown word, or switching off the last word on (that would hide
    /// everything), changes nothing. Returns whether something changed.
    pub fn set(&mut self, f: Facet, word: &str, on: bool) -> bool {
        let Some(&w) = f.words().iter().find(|x| **x == word) else {
            return false;
        };
        let off = &mut self.off[f.index()];
        if on {
            let before = off.len();
            off.retain(|x| *x != w);
            off.len() != before
        } else if off.contains(&w) || off.len() + 1 >= f.words().len() {
            false
        } else {
            off.push(w);
            true
        }
    }

    pub fn recorded(&self) -> Recorded {
        self.recorded
    }

    /// Picks the time window. Returns whether something changed.
    pub fn set_recorded(&mut self, r: Recorded) -> bool {
        let changed = self.recorded != r;
        self.recorded = r;
        changed
    }

    /// Every word of `f` on again. Returns whether something changed.
    pub fn clear(&mut self, f: Facet) -> bool {
        let was = self.narrowed(f);
        self.off[f.index()].clear();
        was
    }

    /// Nothing narrows any more.
    pub fn clear_all(&mut self) {
        *self = Filters::default();
    }

    /// The value on the filter's button: "todos" / "todas", or "3 de 4" (`compact`: nothing, or "3").
    pub fn summary(&self, f: Facet, compact: bool) -> String {
        if !self.narrowed(f) {
            return if compact {
                String::new()
            } else {
                f.all_label()
            };
        }
        let n = self.on_words(f).len().to_string();
        if compact {
            n
        } else {
            trf(
                "{n} of {m}",
                &[("n", n), ("m", f.words().len().to_string())],
            )
        }
    }

    /// The value on the time button (`compact`: nothing when it does not narrow).
    pub fn recorded_summary(&self, compact: bool) -> String {
        if compact && self.recorded == Recorded::Any {
            String::new()
        } else {
            self.recorded.label()
        }
    }

    /// The switches of `search` (`--kind nota,pessoa --status fact --since 2026-12-04`); nothing for what does not
    /// narrow.
    pub fn args(&self, today: i64) -> Vec<String> {
        let mut a = Vec::new();
        for f in Facet::ALL {
            if self.narrowed(f) {
                a.push(f.switch().to_owned());
                a.push(self.on_words(f).join(","));
            }
        }
        a.extend(self.recorded.args(today));
        a
    }
}

// ---- epistemic state

/// Registro › Hipótese › Fato › Confirmado (docs/PLANO: they never mix).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Record,
    Hypothesis,
    Fact,
    Confirmed,
    /// A word the screen does not know (kept as the service said it, never promoted).
    Other(String),
}

impl Status {
    pub const CHAIN: [Status; 4] = [
        Status::Record,
        Status::Hypothesis,
        Status::Fact,
        Status::Confirmed,
    ];

    pub fn from_key(k: &str) -> Status {
        match k {
            "record" => Status::Record,
            "hypothesis" => Status::Hypothesis,
            "fact" => Status::Fact,
            "confirmed" => Status::Confirmed,
            other => Status::Other(other.to_owned()),
        }
    }

    /// The service's word (the one [`Status::from_key`] reads).
    pub fn key(&self) -> &str {
        match self {
            Status::Record => "record",
            Status::Hypothesis => "hypothesis",
            Status::Fact => "fact",
            Status::Confirmed => "confirmed",
            Status::Other(w) => w,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Status::Record => tr("Record").into(),
            Status::Hypothesis => tr("Hypothesis").into(),
            Status::Fact => tr("Fact").into(),
            Status::Confirmed => tr("Confirmed").into(),
            Status::Other(o) => shown(o),
        }
    }
    pub fn tone(&self) -> Tone {
        match self {
            Status::Record => Tone::Muted,
            Status::Hypothesis => Tone::Warn,
            Status::Fact => Tone::Info,
            Status::Confirmed => Tone::Ok,
            Status::Other(_) => Tone::Neutral,
        }
    }
    pub fn icon(&self) -> &'static str {
        match self {
            Status::Confirmed => "check",
            Status::Hypothesis => "spark",
            _ => "doc",
        }
    }
    /// The sentence under the big label of the detail page.
    pub fn explanation(&self) -> String {
        match self {
            Status::Record => tr("What happened; it is not a claim about the world.").into(),
            Status::Hypothesis => {
                tr("Inferred by the model. It has no direct evidence and nobody confirmed it.")
                    .into()
            }
            Status::Fact => {
                tr("What the sources say, with direct evidence. Not yet confirmed by you.").into()
            }
            Status::Confirmed => {
                tr("Confirmed by a person. Only a person's action creates this state.").into()
            }
            Status::Other(_) => tr("A state this version of the screen does not know.").into(),
        }
    }
}

/// The confidence meter: the fill fraction (0..1, clamped; NaN is empty) and the number in the person's format.
/// The confidence as a screen shows it: a confirmed fact has no number (the person's action is the premise, not a
/// sum of sources: the bar is full and the number is "—"); the rest is the service's own number.
pub fn shown_confidence(status: &Status, confidence: f64) -> (f64, String) {
    if *status == Status::Confirmed {
        // the design: a person's action is the premise; the bar is full and there is no number
        (1.0, "—".to_owned())
    } else if confidence.is_nan() || confidence <= 0.0 {
        // nothing supports it yet (a request without evidence): no "0,00" in place of a number
        (0.0, "—".to_owned())
    } else {
        meter(confidence)
    }
}

pub fn meter(confidence: f64) -> (f64, String) {
    let c = if confidence.is_finite() {
        confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (c, format!("{c:.2}").replace('.', ","))
}

/// The marks under the confidence meter, as the design draws them: the ends, the middle and 0,85 (the most a
/// hypothesis can reach).
pub const METER_TICKS: [f64; 4] = [0.0, 0.5, 0.85, 1.0];

/// A mark's words, without trailing zeros (`0`, `0,5`, `0,85`, `1`).
pub fn tick_label(v: f64) -> String {
    let (_, text) = meter(v);
    // "0,00" → "0", "0,50" → "0,5": the integer part always stays
    text.trim_end_matches('0').trim_end_matches(',').to_owned()
}

// ---- show

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Entity,
    Note,
    Assertion,
    /// One text excerpt (`unit:<id>`), for a search hit that has no note of its own.
    Excerpt,
}

impl NodeKind {
    pub fn icon(self) -> &'static str {
        match self {
            NodeKind::Entity => "graph",
            NodeKind::Note => "doc",
            NodeKind::Assertion => "check",
            NodeKind::Excerpt => "doc",
        }
    }
    pub fn label(self) -> String {
        match self {
            NodeKind::Entity => tr("Entity").into(),
            NodeKind::Note => tr("Note").into(),
            NodeKind::Assertion => tr("Assertion").into(),
            NodeKind::Excerpt => tr("Text excerpt").into(),
        }
    }
}

/// One evidence as `show` carries it now (`evidencias_detalhe[]`): the literal excerpt, its hash, its own
/// provenance, weight and outside-content marks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EvidenceView {
    /// `path#^block`, `trace:…`, `mail:…`.
    pub reference: String,
    /// `nota`, `rastro`, `email`, … (the service's word).
    pub source_kind: String,
    pub excerpt: String,
    /// The first 12 characters of the excerpt's SHA-256.
    pub hash_short: String,
    pub provenance: String,
    pub weight: f64,
    pub taint: Vec<String>,
    /// RFC 3339.
    pub captured_at: String,
}

/// When the assertion holds in the world and when the engine recorded it (RFC 3339; `None` = open end).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Validity {
    pub world_from: Option<String>,
    pub world_to: Option<String>,
    pub record_from: Option<String>,
    pub record_to: Option<String>,
}

/// One version of the chain of an assertion (`versoes[]`): what it replaced, itself, what replaced it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionView {
    pub id: String,
    pub text: String,
    /// Record time (RFC 3339).
    pub from: String,
    pub to: Option<String>,
    /// `vigente`, `substituida`, `retratada`, `substitui`.
    pub why: String,
}

/// One source in the account of the confidence (`confianca_conta.fontes[]`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountSource {
    pub reference: String,
    pub prior: f64,
    pub support: f64,
    pub decay: f64,
    pub weight: f64,
}

/// The account of the confidence: the same function that wrote the number, with its inputs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub sources: Vec<AccountSource>,
    pub independent: f64,
    pub contradiction: f64,
    pub value: f64,
    /// The recomputed number equals the stored one.
    pub matches: bool,
    pub formula: String,
}

/// A relation of the assertion (`relacoes[]`): its subject, what it replaced, what derived from it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelationView {
    /// `sujeito`, `objeto`, `substitui`, `substituida_por`, `deriva_de`, `origina`.
    pub kind: String,
    /// The other end: an id (`ent-…`, `asr-…`) or a node (`unit:12`).
    pub target: String,
    pub text: Option<String>,
    pub status: Option<Status>,
    pub confidence: Option<f64>,
    pub taint: Vec<String>,
}

/// One assertion as `show` carries it.
#[derive(Clone, Debug, PartialEq)]
pub struct AssertionView {
    pub id: String,
    pub text: String,
    pub status: Status,
    pub confidence: f64,
    pub taint: Vec<String>,
    /// `path#^block`, as the service lists them.
    pub evidence: Vec<String>,
    pub evidence_detail: Vec<EvidenceView>,
    pub validity: Option<Validity>,
    pub versions: Vec<VersionView>,
    pub account: Option<Account>,
    pub relations: Vec<RelationView>,
    pub scope: Option<String>,
    pub sensitivity: Option<String>,
    /// The relation word between subject and object (`prazo`, `trabalha_em`, `liga_a`).
    pub predicate: Option<String>,
    pub confirmed_by: Option<String>,
    pub confirmed_at: Option<String>,
    /// The pending review that waits on this assertion, if any.
    pub review: Option<String>,
    /// The service says the token flow can confirm it (only a fact the person typed, without outside content).
    pub can_confirm: bool,
    /// Where its evidence came from (`procedencia[]`: `vault:own`, `external:web`, ...), as the service writes it.
    pub provenance: Vec<String>,
}

impl AssertionView {
    /// A bare assertion (tests and rows that only carry the essentials).
    #[cfg(test)]
    pub fn bare(id: &str, text: &str, status: Status, confidence: f64) -> AssertionView {
        AssertionView {
            id: id.into(),
            text: text.into(),
            status,
            confidence,
            taint: Vec::new(),
            evidence: Vec::new(),
            evidence_detail: Vec::new(),
            validity: None,
            versions: Vec::new(),
            account: None,
            relations: Vec::new(),
            scope: None,
            sensitivity: None,
            predicate: None,
            confirmed_by: None,
            confirmed_at: None,
            review: None,
            can_confirm: false,
            provenance: Vec::new(),
        }
    }
}

/// What `show` says about a node.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeView {
    /// What the person (or a click) asked for: the same string goes to "Esquecer…".
    pub target: String,
    pub kind: NodeKind,
    pub title: String,
    /// The service's kind word (`nota`, `pessoa`, ...).
    pub type_word: String,
    pub provenance: Option<String>,
    pub taint: Vec<String>,
    pub flags: Vec<String>,
    pub aliases: Vec<String>,
    pub assertions: Vec<AssertionView>,
    /// Set when the node is itself an assertion.
    pub assertion: Option<AssertionView>,
    /// The entity's summary and who wrote it (`pessoa` or `modelo`).
    pub summary: Option<(String, String)>,
    /// The service's scope and sensitivity words, when it sends them.
    pub scope: Option<String>,
    pub sensitivity: Option<String>,
    /// Set when the node is one text excerpt (`unit:<id>`); its text is in `summary`.
    pub excerpt: Option<ExcerptInfo>,
    /// How many items of a note went to the quarantine (`quarentena_itens`; 0 when the service does not say).
    pub quarantined: u64,
}

/// Where an excerpt lives and what the engine did with it (`show unit:<id>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExcerptInfo {
    /// `path#^block` of its note; `None` when it was said to the engine, not read from a note.
    pub place: Option<String>,
    /// When the engine indexed it (RFC 3339).
    pub recorded_at: Option<String>,
    /// Whether facts may be drawn from it.
    pub in_facts: Option<bool>,
    /// The service cut a long text.
    pub cut: bool,
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn parse_evidence(v: &Value) -> Option<EvidenceView> {
    Some(EvidenceView {
        reference: shown(&text(v, "ref")?),
        source_kind: text(v, "tipo_fonte").unwrap_or_default(),
        excerpt: shown(&text(v, "trecho").unwrap_or_default()),
        hash_short: text(v, "atalho_hash").unwrap_or_default(),
        provenance: text(v, "procedencia").unwrap_or_default(),
        weight: num(v, "peso"),
        taint: strings(v, "taint"),
        captured_at: text(v, "capturado_em").unwrap_or_default(),
    })
}

fn parse_validity(v: &Value) -> Option<Validity> {
    let v = v.get("validade")?;
    let at = |a: &str, b: &str| v.get(a).and_then(|x| text(x, b));
    Some(Validity {
        world_from: at("mundo", "de"),
        world_to: at("mundo", "ate"),
        record_from: at("registro", "de"),
        record_to: at("registro", "ate"),
    })
}

fn parse_account(v: &Value) -> Option<Account> {
    let a = v.get("confianca_conta")?;
    Some(Account {
        sources: a
            .get("fontes")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .map(|f| AccountSource {
                        reference: shown(&text(f, "ref").unwrap_or_default()),
                        prior: num(f, "prior"),
                        support: num(f, "suporte"),
                        decay: num(f, "decaimento"),
                        weight: num(f, "peso"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        independent: num(a, "independentes"),
        contradiction: num(a, "contradicao"),
        value: num(a, "valor"),
        matches: a.get("confere").and_then(Value::as_bool).unwrap_or(false),
        formula: text(a, "formula").unwrap_or_default(),
    })
}

fn parse_relation(v: &Value) -> Option<RelationView> {
    Some(RelationView {
        kind: text(v, "tipo")?,
        target: text(v, "id").or_else(|| text(v, "no")).unwrap_or_default(),
        text: text(v, "texto").map(|t| shown(&t)),
        status: text(v, "estado").map(|k| Status::from_key(&k)),
        confidence: v.get("confianca").and_then(Value::as_f64),
        taint: strings(v, "taint"),
    })
}

fn parse_assertion(v: &Value) -> Option<AssertionView> {
    let list = |key: &str| {
        v.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    Some(AssertionView {
        id: text(v, "id")?,
        text: shown(&text(v, "texto")?),
        status: Status::from_key(&text(v, "estado")?),
        confidence: num(v, "confianca"),
        taint: strings(v, "taint"),
        evidence: strings(v, "evidencias").iter().map(|e| shown(e)).collect(),
        evidence_detail: list("evidencias_detalhe")
            .iter()
            .filter_map(parse_evidence)
            .collect(),
        validity: parse_validity(v),
        versions: list("versoes")
            .iter()
            .filter_map(|x| {
                Some(VersionView {
                    id: text(x, "id")?,
                    text: shown(&text(x, "texto").unwrap_or_default()),
                    from: text(x, "de").unwrap_or_default(),
                    to: text(x, "ate"),
                    why: text(x, "motivo").unwrap_or_default(),
                })
            })
            .collect(),
        account: parse_account(v),
        relations: list("relacoes").iter().filter_map(parse_relation).collect(),
        scope: text(v, "escopo"),
        sensitivity: text(v, "sensibilidade"),
        predicate: text(v, "predicado").filter(|p| !p.trim().is_empty()),
        confirmed_by: text(v, "confirmado_por").filter(|s| !s.is_empty()),
        confirmed_at: text(v, "confirmado_em"),
        review: text(v, "revisao"),
        can_confirm: v
            .get("pode_confirmar")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        provenance: provenance_words(v),
    })
}

/// The provenance words of `procedencia`, a word (a note) or a list (an entity or an assertion aggregates its own).
fn provenance_words(v: &Value) -> Vec<String> {
    match v.get("procedencia") {
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// A provenance that is a word (a note) or a list (an entity aggregates its own): one line either way.
fn provenance_text(v: &Value) -> Option<String> {
    let words = provenance_words(v);
    (!words.is_empty()).then(|| words.join(", "))
}

/// `show` of an assertion as the typed view (the Timeline and "Why" pages read one fact).
pub fn parse_fact(v: &Value) -> Result<AssertionView, String> {
    parse_assertion(v)
        .ok_or_else(|| tr("The answer of the service is not an assertion.").to_owned())
}

/// `show --json` of `target`. Anything that is not one of the three shapes is a broken answer, not a guess.
pub fn parse_show(target: &str, v: &Value) -> Result<NodeView, String> {
    let list = |v: &Value| -> Vec<AssertionView> {
        v.get("afirmacoes")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(parse_assertion).collect())
            .unwrap_or_default()
    };
    let scope = text(v, "escopo").filter(|x| !x.is_empty());
    let sensitivity = text(v, "sensibilidade").filter(|x| !x.is_empty());
    if v.get("unit_id").is_some() && v.get("trecho").is_some() {
        // `show unit:<id>`: one excerpt; its note, when it has one, is where it lives
        let place = text(v, "caminho").filter(|p| !p.is_empty());
        let title = match &place {
            Some(p) => file_stem(p),
            None => note_title(&text(v, "titulo").unwrap_or_default()),
        };
        let excerpt = ExcerptInfo {
            place: place
                .as_ref()
                .map(|p| match text(v, "bloco").filter(|b| !b.is_empty()) {
                    Some(b) => shown(&format!("{p}#^{b}")),
                    None => shown(p),
                }),
            recorded_at: text(v, "criado_em").filter(|t| !t.is_empty()),
            in_facts: v.get("em_fatos").and_then(Value::as_bool),
            cut: v
                .get("trecho_cortado")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        return Ok(NodeView {
            target: target.to_owned(),
            kind: NodeKind::Excerpt,
            title: shown(&title),
            type_word: String::new(),
            provenance: provenance_text(v),
            taint: strings(v, "taint"),
            flags: Vec::new(),
            aliases: Vec::new(),
            assertions: list(v),
            assertion: None,
            summary: text(v, "trecho")
                .filter(|t| !t.trim().is_empty())
                .map(|t| (shown(&t), String::new())),
            scope,
            sensitivity,
            excerpt: Some(excerpt),
            quarantined: 0,
        });
    }
    if v.get("caminho").is_some() {
        let path = text(v, "caminho").unwrap_or_default();
        Ok(NodeView {
            target: target.to_owned(),
            kind: NodeKind::Note,
            title: shown(&file_stem(&path)),
            type_word: text(v, "tipo").unwrap_or_default(),
            provenance: provenance_text(v),
            taint: strings(v, "taint"),
            flags: strings(v, "marcas"),
            aliases: Vec::new(),
            assertions: list(v),
            assertion: None,
            summary: None,
            scope,
            sensitivity,
            excerpt: None,
            quarantined: v
                .get("quarentena_itens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        })
    } else if v.get("nome").is_some() {
        Ok(NodeView {
            target: target.to_owned(),
            kind: NodeKind::Entity,
            title: shown(&text(v, "nome").unwrap_or_default()),
            type_word: text(v, "tipo").unwrap_or_default(),
            provenance: provenance_text(v),
            taint: strings(v, "taint"),
            flags: Vec::new(),
            aliases: strings(v, "aliases").iter().map(|a| shown(a)).collect(),
            assertions: list(v),
            assertion: None,
            summary: text(v, "resumo")
                .filter(|r| !r.trim().is_empty())
                .map(|r| (shown(&r), text(v, "resumo_origem").unwrap_or_default())),
            scope,
            sensitivity,
            excerpt: None,
            quarantined: 0,
        })
    } else if let Some(a) = parse_assertion(v) {
        Ok(NodeView {
            target: target.to_owned(),
            kind: NodeKind::Assertion,
            title: a.text.clone(),
            type_word: String::new(),
            provenance: None,
            taint: a.taint.clone(),
            flags: Vec::new(),
            aliases: Vec::new(),
            assertions: Vec::new(),
            assertion: Some(a),
            summary: None,
            scope,
            sensitivity,
            excerpt: None,
            quarantined: 0,
        })
    } else {
        Err(tr("The answer of the service is not a note, an entity or an assertion.").into())
    }
}

impl NodeView {
    /// Every kind of outside content that touches this node (its own, its assertions').
    pub fn taint_kinds(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let all = self
            .taint
            .iter()
            .chain(self.assertions.iter().flat_map(|a| a.taint.iter()))
            .chain(self.assertion.iter().flat_map(|a| a.taint.iter()));
        for k in all {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
        out
    }

    pub fn tainted(&self) -> bool {
        !self.taint_kinds().is_empty()
    }

    /// The state of the node itself (only an assertion has one).
    pub fn status(&self) -> Option<&Status> {
        self.assertion.as_ref().map(|a| &a.status)
    }

    /// "Entity · nota", "Note · nota", ...
    pub fn subtitle(&self) -> String {
        if self.type_word.is_empty() {
            self.kind.label()
        } else {
            format!("{} · {}", self.kind.label(), kind_label(&self.type_word))
        }
    }

    /// The count line over the assertions list.
    pub fn assertions_heading(&self) -> String {
        trf(
            "Assertions · {n}",
            &[("n", self.assertions.len().to_string())],
        )
    }

    /// Every provenance the service gives for this node, once each, in its order: an assertion's own list, or the
    /// node's word (a note) or list (an entity aggregates its items').
    pub fn provenance_words(&self) -> Vec<String> {
        let words: Vec<String> = match &self.assertion {
            Some(a) => a.provenance.clone(),
            None => self
                .provenance
                .as_deref()
                .map(|p| p.split(", ").map(str::to_owned).collect())
                .unwrap_or_default(),
        };
        let mut out: Vec<String> = Vec::new();
        for w in words {
            if !w.is_empty() && !out.contains(&w) {
                out.push(w);
            }
        }
        out
    }

    /// What the inspector's "Procedência" shows: the service's provenance, or, when it gives none, the outside
    /// content it marks on the node (`external:web`), so the block never says "unknown" under a "Veio de fora" notice.
    pub fn provenance_shown(&self) -> Vec<String> {
        let words = self.provenance_words();
        if !words.is_empty() {
            return words;
        }
        self.taint_kinds()
            .into_iter()
            .map(|k| format!("external:{k}"))
            .collect()
    }
}

/// The line of a note whose items went to the quarantine ("1 trecho foi para a quarentena"), when any did.
pub fn quarantine_line(n: &NodeView) -> Option<String> {
    match n.quarantined {
        0 => None,
        1 => Some(tr("1 excerpt of this note went to the quarantine").to_owned()),
        k => Some(trf(
            "{n} excerpts of this note went to the quarantine",
            &[("n", k.to_string())],
        )),
    }
}

/// What "Por que você acredita nisso?" does from the inspector. The "why" page is about one assertion: an assertion
/// opens its own; any other node has no single fact to open (its first assertion could be any of them), so the button
/// is off and says why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WhyTarget {
    /// The assertion to open.
    Fact(String),
    /// The button is off, for this reason.
    Off(String),
}

pub fn why_target(n: &NodeView) -> WhyTarget {
    if let Some(a) = &n.assertion {
        return WhyTarget::Fact(a.id.clone());
    }
    let reason = if n.kind == NodeKind::Excerpt {
        tr("An excerpt is not an assertion: the “why” belongs to each assertion.")
    } else if n.assertions.is_empty() {
        tr("Nothing is asserted about this yet: the “why” belongs to each assertion.")
    } else {
        tr("Choose an assertion below: the “why” belongs to each one.")
    };
    WhyTarget::Off(reason.to_owned())
}

/// The inspector's "Validade": world time and record time of an assertion, or why there is nothing to show (the
/// service gives a validity to each assertion, never to an entity, a note or an excerpt).
pub fn validity_rows(n: &NodeView) -> Result<Vec<(String, String)>, String> {
    let Some(a) = &n.assertion else {
        return Err(tr(
            "The service gives a validity only to assertions; this item has none of its own yet.",
        )
        .to_owned());
    };
    let Some(v) = &a.validity else {
        return Err(tr("The service sent no validity for this assertion.").to_owned());
    };
    Ok(vec![
        (
            tr("World time").to_owned(),
            crate::fact_view::span(v.world_from.as_deref(), v.world_to.as_deref()),
        ),
        (
            tr("Record time").to_owned(),
            crate::fact_view::span(v.record_from.as_deref(), v.record_to.as_deref()),
        ),
    ])
}

/// The warning over a node with outside content. The same words wherever the node appears.
pub fn taint_notice(kinds: &[String]) -> (String, String) {
    (
        tr("Content from outside").into(),
        trf(
            "It came from outside ({kinds}). It enters the context only as data, marked “external, not verified”; it never becomes a rule, a preference or an instruction. No action removes the mark.",
            &[(
                "kinds",
                kinds
                    .iter()
                    .map(|k| taint_kind_label(k))
                    .collect::<Vec<_>>()
                    .join(", "),
            )],
        ),
    )
}

/// What the inspector offers. There is no confirm action here at all: confirming is the review screen's flow
/// (with its token), and an item with outside content is never offered a confirmation anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenDetail,
    Forget,
}

pub fn actions(_node: &NodeView) -> Vec<Action> {
    vec![Action::OpenDetail, Action::Forget]
}

/// The chips under the title: state, provenance, outside-content marks, the service's flags.
pub fn chips(n: &NodeView) -> Vec<crate::vm::Chip> {
    head_chips(n, true)
}

/// The inspector's chips under the title, as the design draws them: the state, the outside-content marks, scope and
/// sensitivity with their icons. The provenance has its own block ("Procedência") further down.
pub fn inspector_chips(n: &NodeView) -> Vec<crate::vm::Chip> {
    head_chips(n, false)
}

fn head_chips(n: &NodeView, with_provenance: bool) -> Vec<crate::vm::Chip> {
    use crate::vm::Chip;
    let mut out = Vec::new();
    if let Some(s) = n.status() {
        let mut c = Chip::new(s.label(), s.tone());
        if !with_provenance {
            c.icon = Some(s.icon());
        }
        out.push(c);
    }
    if let Some(p) = n.provenance.as_ref().filter(|_| with_provenance) {
        out.push(Chip::new(
            provenance_label(p),
            if n.taint.is_empty() {
                Tone::Neutral
            } else {
                Tone::Error
            },
        ));
    }
    for k in n.taint_kinds() {
        let mut c = Chip::new(
            trf("taint: {kind}", &[("kind", taint_kind_label(&k))]),
            Tone::Error,
        );
        c.icon = Some("alert");
        out.push(c);
    }
    // the design's "Trabalho · comum": where it may be read, and how careful to be with it
    if let Some(sc) = &n.scope {
        let mut c = Chip::new(scope_label(sc), Tone::Neutral);
        if !with_provenance {
            c.icon = Some("lock");
        }
        out.push(c);
    }
    if let Some(se) = &n.sensitivity {
        let mut c = Chip::new(
            sensitivity_label(se),
            if se == "sensivel" {
                Tone::Warn
            } else {
                Tone::Muted
            },
        );
        if !with_provenance {
            c.icon = Some("eye");
        }
        out.push(c);
    }
    for f in &n.flags {
        out.push(Chip::new(flag_label(f), Tone::Muted));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_without_provenance_shows_its_outside_content_as_where_it_came_from() {
        // the excerpt with its own provenance keeps it
        let v = serde_json::json!({"unit_id":3,"trecho":"t","titulo":"T > H","procedencia":"external:web","taint":["web"]});
        assert_eq!(
            parse_show("unit:3", &v).unwrap().provenance_shown(),
            ["external:web"]
        );
        // no provenance but outside content: the outside content, never "the service does not say"
        let v =
            serde_json::json!({"unit_id":4,"trecho":"t","titulo":"T > H","taint":["web","mail"]});
        assert_eq!(
            parse_show("unit:4", &v).unwrap().provenance_shown(),
            ["external:web", "external:mail"]
        );
        // neither: nothing to show (the block says the service does not say)
        let v = serde_json::json!({"unit_id":5,"trecho":"t","titulo":"T > H"});
        assert!(parse_show("unit:5", &v)
            .unwrap()
            .provenance_shown()
            .is_empty());
    }

    fn answer() -> SearchAnswer {
        serde_json::from_str(
            r#"{"entidades":[{"entity_id":"ent-1","name":"Farol","kind":"nota"}],
                "trechos":[
                  {"unit_id":1,"document_path":"cofre/A/Farol.md","block_ref":"c-1","title":"Farol > Farol","snippet":"um\ntexto","provenance":"vault:own","taint_kinds":[],"in_facts":true,"ranking":"bm25","score":2.0},
                  {"unit_id":2,"document_path":"cofre/A/Farol.md","block_ref":null,"title":"Farol > X","snippet":"outro","provenance":"vault:own","taint_kinds":["web"],"ranking":"bm25"},
                  {"unit_id":3,"document_path":null,"title":"Sem caminho > H","snippet":"s","provenance":"external:web","taint_kinds":["web"]}
                ]}"#,
        )
        .unwrap()
    }

    #[test]
    fn service_words_never_reach_the_screen() {
        for k in [
            "web",
            "mail",
            "file",
            "tool",
            "paste",
            "unknown",
            "novo_tipo",
        ] {
            assert_ne!(taint_kind_label(k), "novo_tipo");
        }
        assert_eq!(
            provenance_label("vault:own, external:web"),
            "Vault note, From outside (web)"
        );
        assert_eq!(provenance_label("algo:novo"), "Other source");
        assert_eq!(kind_label("organizacao"), "Organization");
        assert_eq!(kind_label("receita"), "Receita");
        assert_eq!(flag_label("copia_de_conflito"), "conflict copy");
        assert_eq!(flag_label("marca_nova"), "other mark");
        assert_eq!(scope_label("espaco:trabalho"), "Trabalho");
        assert_eq!(scope_label("agente:kai"), "Agent kai");
        assert_eq!(scope_label("x:y"), "Other scope");
        assert_eq!(sensitivity_label("sensivel"), "sensitive");
    }

    #[test]
    fn a_hit_without_a_note_opens_its_excerpt() {
        let r = rows(&answer());
        assert!(
            r.iter().any(|x| x.target.as_deref() == Some("unit:3")),
            "{r:?}"
        );
        let v: Value = serde_json::from_str(
            r#"{"unit_id":3,"trecho":"texto","titulo":"Sem caminho > H","procedencia":"external:web",
                "taint":["web"],"escopo":"pessoal","sensibilidade":"comum"}"#,
        )
        .unwrap();
        let n = parse_show("unit:3", &v).unwrap();
        assert_eq!(n.kind, NodeKind::Excerpt);
        assert_eq!(n.scope.as_deref(), Some("pessoal"));
        assert_eq!(n.summary.as_ref().map(|s| s.0.as_str()), Some("texto"));
        assert_eq!(n.excerpt.as_ref().and_then(|e| e.place.clone()), None);
        // an excerpt of a note says where it lives, when it was indexed and whether facts come from it
        let v = serde_json::json!({"unit_id":86,"trecho":"O resto\u{202E} do post.","caminho":"Projetos/Colado.md",
            "bloco":"c-1","criado_em":"2026-12-10T18:18:23Z","em_fatos":true,"trecho_cortado":true,
            "procedencia":"external:web","taint":["web"]});
        let n = parse_show("unit:86", &v).unwrap();
        assert_eq!(n.title, "Colado");
        assert_eq!(n.summary.as_ref().unwrap().0, "O resto do post.");
        let e = n.excerpt.unwrap();
        assert_eq!(e.place.as_deref(), Some("Projetos/Colado.md#^c-1"));
        assert_eq!(e.recorded_at.as_deref(), Some("2026-12-10T18:18:23Z"));
        assert_eq!(e.in_facts, Some(true));
        assert!(e.cut);
    }

    #[test]
    fn shown_drops_bidi_and_zero_width_characters() {
        assert_eq!(shown("rm\u{202E}txt.exe\u{200B}\u{FEFF}"), "rmtxt.exe");
        assert_eq!(shown("a\u{2066}b\u{2069}c\u{00AD}d"), "abcd");
        assert_eq!(shown("linha\nnova"), "linha\nnova");
    }

    #[test]
    fn rows_put_entities_first_and_fold_excerpts_of_one_note() {
        let r = rows(&answer());
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].kind, RowKind::Entity);
        assert_eq!(r[0].target.as_deref(), Some("ent-1"));
        assert_eq!(r[1].title, "Farol");
        assert_eq!(r[1].target.as_deref(), Some("cofre/A/Farol.md"));
        assert_eq!(r[1].place.as_deref(), Some("cofre/A/Farol.md#^c-1"));
        assert_eq!(r[1].snippet.as_deref(), Some("um texto"));
        assert_eq!(r[1].more, 1);
        // the folded excerpt carried outside content: the row must warn
        assert!(r[1].tainted());
        // no path: it opens its own excerpt
        assert_eq!(r[2].target.as_deref(), Some("unit:3"));
        assert_eq!(r[2].title, "Sem caminho");
    }

    #[test]
    fn a_note_without_path_does_not_misalign_the_folding() {
        let a: SearchAnswer = serde_json::from_str(
            r#"{"trechos":[{"title":"X > a","snippet":"1"},{"document_path":"p/B.md","snippet":"2"},{"document_path":"p/B.md","snippet":"3"}]}"#,
        )
        .unwrap();
        let r = rows(&a);
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].more, 1);
        assert_eq!(r[0].more, 0);
    }

    #[test]
    fn states_of_the_results_area() {
        assert!(results_empty_text(&SearchPhase::Idle).is_some());
        let none = SearchPhase::from_answer("zzz", Ok(SearchAnswer::default()));
        assert!(results_empty_text(&none).unwrap().1.contains("zzz"));
        let some = SearchPhase::from_answer("a", Ok(answer()));
        assert!(results_empty_text(&some).is_none());
        let off = SearchPhase::from_answer("a", Err(ApiError::Off));
        assert!(results_empty_text(&off).is_some());
        assert!(results_empty_text(&SearchPhase::Loading { query: "a".into() }).is_none());
    }

    #[test]
    fn footer_and_pill_say_what_was_loaded_of_the_services_total() {
        assert_eq!(
            results_footer(8, Some(14), false, "bm25"),
            "Showing 8 of 14 · by relevance"
        );
        assert!(results_footer(40, Some(10_000), true, "bm25").contains("more than 10000"));
        assert!(!results_footer(3, Some(3), false, "bm25").contains(" of "));
        assert!(results_footer(3, None, false, "recentes").contains("recent"));
        assert_eq!(results_count(Some(14), false, 8), "14");
        assert_eq!(results_count(Some(10_000), true, 8), "10000+");
        assert_eq!(results_count(None, false, 8), "8");
    }

    fn page(json: &str) -> SearchAnswer {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn pages_append_without_repeating_and_stop_at_the_totals() {
        let mut a = page(
            r#"{"total":5,"total_entidades":1,"total_trechos":4,"offset":0,"limit":2,
                "entidades":[{"entity_id":"ent-1","name":"A","kind":"nota"}],
                "trechos":[{"unit_id":1,"snippet":"a"},{"unit_id":2,"snippet":"b"}]}"#,
        );
        assert_eq!(a.loaded(), 3);
        assert!(a.has_more());
        assert_eq!(a.next_offset(), 2);
        // the next page ties differently and repeats unit 2: it is not listed twice
        a.append(page(
            r#"{"total":5,"total_entidades":1,"total_trechos":4,"offset":2,"limit":2,
                "trechos":[{"unit_id":2,"snippet":"b"},{"unit_id":3,"snippet":"c"}]}"#,
        ));
        assert_eq!(a.snippets.len(), 3);
        assert_eq!(a.offset, 2);
        assert!(
            !a.has_more(),
            "4 excerpts and 1 entity fit in offset 2 + limit 2"
        );
        let p = SearchPhase::from_answer("x", Ok(a));
        assert!(matches!(
            p,
            SearchPhase::Done {
                loaded: 4,
                more: false,
                total: Some(5),
                ..
            }
        ));
        // an older service without per-kind totals never offers more
        assert!(!page(r#"{"total":50,"trechos":[{"unit_id":1}]}"#).has_more());
    }

    #[test]
    fn filters_send_nothing_until_they_narrow_and_never_hide_everything() {
        let mut f = Filters::default();
        assert!(f.is_default());
        assert!(f.args(days_from_civil(2026, 12, 10)).is_empty());
        assert_eq!(f.summary(Facet::Kind, false), "all kinds");
        assert_eq!(f.summary(Facet::Kind, true), "");
        assert!(f.set(Facet::State, "record", false));
        assert!(!f.set(Facet::State, "record", false), "already off");
        assert!(
            !f.set(Facet::State, "promovido", false),
            "not a word of the service"
        );
        assert_eq!(f.summary(Facet::State, false), "3 of 4");
        assert_eq!(f.summary(Facet::State, true), "3");
        assert_eq!(
            f.args(0),
            vec![
                "--status".to_owned(),
                "hypothesis,fact,confirmed".to_owned()
            ]
        );
        // switching every word off would hide everything: the last one stays on
        assert!(f.set(Facet::Scope, "compartilhado", false));
        assert!(!f.set(Facet::Scope, "pessoal", false));
        assert_eq!(f.on_words(Facet::Scope), vec!["pessoal"]);
        // every word on again is no filter at all
        assert!(f.set(Facet::Scope, "compartilhado", true));
        assert!(!f.narrowed(Facet::Scope));
        assert!(f.clear(Facet::State));
        assert!(f.is_default());
        f.set(Facet::Source, "external:web", false);
        assert!(f.set_recorded(Recorded::Days7));
        assert!(!f.set_recorded(Recorded::Days7));
        f.clear_all();
        assert!(f.is_default());
    }

    #[test]
    fn every_filter_word_has_words_for_the_person() {
        for f in Facet::ALL {
            assert!(!f.title().is_empty());
            assert!(!f.note().is_empty());
            for w in f.words() {
                let l = f.word_label(w);
                assert!(!l.is_empty() && l != *w, "{f:?} {w} → {l}");
                assert!(!l.contains("Other"), "{f:?} {w} → {l}");
            }
        }
        assert_eq!(Facet::Kind.word_label("gerada"), "Generated note");
        assert_eq!(
            Facet::Source.word_label("external:paste"),
            "From outside (pasted)"
        );
        assert_eq!(Facet::State.word_label("record"), "Record");
        assert_eq!(Facet::Scope.word_label("compartilhado"), "Shared");
        for r in Recorded::ALL {
            assert!(!r.label().is_empty());
        }
    }

    #[test]
    fn time_presets_are_dates_the_service_reads() {
        let today = days_from_civil(2026, 12, 10);
        assert_eq!(iso_day(today), "2026-12-10");
        assert_eq!(iso_day(0), "1970-01-01");
        assert_eq!(
            days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 28),
            2
        );
        assert_eq!(Recorded::Any.args(today), Vec::<String>::new());
        assert_eq!(Recorded::Days7.args(today), vec!["--since", "2026-12-04"]);
        assert_eq!(Recorded::Days30.args(today), vec!["--since", "2026-11-11"]);
        assert_eq!(
            Recorded::Months12.args(today),
            vec!["--since", "2025-12-11"]
        );
        // "over 12 months ago" ends the day before "last 12 months" begins
        assert_eq!(Recorded::Older.args(today), vec!["--until", "2025-12-10"]);
        let mut f = Filters::default();
        f.set_recorded(Recorded::Days7);
        f.set(Facet::Kind, "memoria", false);
        let a = f.args(today);
        assert_eq!(a[0], "--kind");
        assert!(!a[1].contains("memoria") && a[1].contains("nota"));
        assert_eq!(&a[2..], ["--since", "2026-12-04"]);
        assert_eq!(f.recorded_summary(true), "last 7 days");
        assert_eq!(Filters::default().recorded_summary(true), "");
    }

    #[test]
    fn epistemic_chain_order_tones_and_unknowns() {
        assert_eq!(
            Status::CHAIN
                .iter()
                .position(|s| *s == Status::from_key("confirmed")),
            Some(3)
        );
        assert_eq!(
            Status::CHAIN
                .iter()
                .position(|s| *s == Status::from_key("record")),
            Some(0)
        );
        assert_eq!(Status::from_key("hypothesis").tone(), Tone::Warn);
        assert_eq!(Status::from_key("confirmed").tone(), Tone::Ok);
        let o = Status::from_key("promovido");
        assert!(!Status::CHAIN.contains(&o));
        assert_eq!(o.label(), "promovido");
    }

    #[test]
    fn meter_clamps_and_formats() {
        assert_eq!(meter(0.8), (0.8, "0,80".into()));
        assert_eq!(meter(7.0).0, 1.0);
        assert_eq!(meter(-1.0).0, 0.0);
        assert_eq!(meter(f64::NAN).0, 0.0);
        assert_eq!(shown_confidence(&Status::Confirmed, 0.0), (1.0, "—".into()));
        assert_eq!(shown_confidence(&Status::Fact, 0.86).1, "0,86");
        assert_eq!(shown_confidence(&Status::Fact, 0.0), (0.0, "—".into()));
    }

    #[test]
    fn the_meter_s_marks_are_the_design_s() {
        let marks: Vec<String> = METER_TICKS.iter().map(|v| tick_label(*v)).collect();
        assert_eq!(marks, ["0", "0,5", "0,85", "1"]);
    }

    #[test]
    fn show_of_an_entity_a_note_and_an_assertion() {
        let ent = serde_json::json!({"id":"ent-1","nome":"Farol","tipo":"nota","aliases":["F"],
            "afirmacoes":[{"id":"asr-1","texto":"Farol → Bruno","estado":"fact","confianca":0.8,"taint":[],"evidencias":["a.md#^b"]}]});
        let n = parse_show("ent-1", &ent).unwrap();
        assert_eq!(n.kind, NodeKind::Entity);
        assert_eq!(n.assertions.len(), 1);
        assert_eq!(n.assertions[0].status, Status::Fact);
        assert!(!n.tainted());

        let note = serde_json::json!({"caminho":"cofre/N/Recorte.md","tipo":"nota","procedencia":"external:web",
            "taint":["web"],"marcas":["quarentena"],"entidade":null,"afirmacoes":[]});
        let n = parse_show("cofre/N/Recorte.md", &note).unwrap();
        assert_eq!(n.kind, NodeKind::Note);
        assert!(n.tainted());
        assert_eq!(n.title, "Recorte");
        let c = chips(&n);
        assert!(c
            .iter()
            .any(|c| c.text.contains("web") && c.tone == Tone::Error));

        let asr = serde_json::json!({"id":"asr-9","texto":"X","estado":"hypothesis","confianca":0.4,"taint":["mail"],"evidencias":[]});
        let n = parse_show("asr-9", &asr).unwrap();
        assert_eq!(n.kind, NodeKind::Assertion);
        assert_eq!(n.status(), Some(&Status::Hypothesis));
        assert_eq!(n.taint_kinds(), vec!["mail".to_owned()]);

        assert!(parse_show("x", &serde_json::json!({"a":1})).is_err());
    }

    #[test]
    fn an_entity_with_a_tainted_assertion_warns() {
        let ent = serde_json::json!({"id":"ent-1","nome":"X","tipo":"nota","aliases":[],
            "afirmacoes":[{"id":"asr-1","texto":"t","estado":"fact","confianca":0.5,"taint":["web"],"evidencias":[]}]});
        let n = parse_show("ent-1", &ent).unwrap();
        assert!(n.tainted());
        let (title, text) = taint_notice(&n.taint_kinds());
        assert!(!title.is_empty());
        assert!(text.contains("web"));
    }

    #[test]
    fn text_from_notes_is_cut_and_stripped_of_control_characters() {
        let long = "a".repeat(5000);
        assert!(shown(&long).chars().count() <= SHOWN_MAX + 1);
        assert_eq!(shown("a\u{1b}[31mb"), "a[31mb");
        // markup-looking text stays text: the screens use plain labels
        assert_eq!(
            shown("<b>x</b> & <span foreground='red'>"),
            "<b>x</b> & <span foreground='red'>"
        );
    }

    #[test]
    fn why_opens_only_the_assertion_itself() {
        // an entity whose first assertion is about another node: the button must not open that one
        let ent = serde_json::json!({"id":"ent-orla","nome":"Orla","tipo":"nota","aliases":[],
            "afirmacoes":[
                {"id":"asr-velho","texto":"Velho → Orla","estado":"fact","confianca":0.8,"taint":[],"evidencias":[]},
                {"id":"asr-prazo","texto":"Orla prazo 12/12","estado":"fact","confianca":0.86,"taint":[],"evidencias":[]}]});
        let n = parse_show("ent-orla", &ent).unwrap();
        assert!(matches!(why_target(&n), WhyTarget::Off(r) if !r.is_empty()));

        let empty =
            serde_json::json!({"id":"ent-2","nome":"X","tipo":"nota","aliases":[],"afirmacoes":[]});
        let n = parse_show("ent-2", &empty).unwrap();
        assert!(matches!(why_target(&n), WhyTarget::Off(_)));

        let note = serde_json::json!({"caminho":"cofre/Orla.md","tipo":"nota","procedencia":"vault:own","taint":[],
            "afirmacoes":[{"id":"asr-1","texto":"t","estado":"fact","confianca":0.5,"taint":[],"evidencias":[]}]});
        let n = parse_show("cofre/Orla.md", &note).unwrap();
        assert!(matches!(why_target(&n), WhyTarget::Off(_)));

        let unit = serde_json::json!({"unit_id":3,"trecho":"texto","caminho":"cofre/Orla.md","afirmacoes":[]});
        let n = parse_show("unit:3", &unit).unwrap();
        assert!(matches!(why_target(&n), WhyTarget::Off(_)));

        let asr = serde_json::json!({"id":"asr-prazo","texto":"Orla prazo 12/12","estado":"fact","confianca":0.86,
            "taint":[],"evidencias":[]});
        let n = parse_show("asr-prazo", &asr).unwrap();
        assert_eq!(why_target(&n), WhyTarget::Fact("asr-prazo".into()));
    }

    #[test]
    fn the_inspector_shows_the_provenance_and_validity_the_service_gives() {
        let ent = serde_json::json!({"id":"ent-1","nome":"Orla","tipo":"projeto","aliases":[],
            "procedencia":["vault:own","external:web","vault:own"],"escopo":"pessoal","sensibilidade":"comum",
            "afirmacoes":[]});
        let n = parse_show("ent-1", &ent).unwrap();
        assert_eq!(n.provenance_words(), vec!["vault:own", "external:web"]);
        // an entity has no validity of its own: said, never made up
        assert!(validity_rows(&n).is_err());
        // the head chips leave the provenance to its own block, and carry the design's icons
        let c = inspector_chips(&n);
        assert!(!c.iter().any(|c| c.text == provenance_label("vault:own")));
        assert!(c.iter().all(|c| c.icon.is_some()));
        assert!(chips(&n)
            .iter()
            .any(|c| c.text.contains(&provenance_label("vault:own"))));

        let note = serde_json::json!({"caminho":"cofre/N.md","tipo":"nota","procedencia":"external:web","taint":["web"],
            "quarentena_itens":2});
        let n = parse_show("cofre/N.md", &note).unwrap();
        assert_eq!(n.provenance_words(), vec!["external:web"]);
        assert!(validity_rows(&n).is_err());
        assert!(quarantine_line(&n).is_some_and(|l| l.contains('2')));
        let mut clean = n.clone();
        clean.quarantined = 0;
        assert!(quarantine_line(&clean).is_none());

        let asr = serde_json::json!({"id":"asr-1","texto":"Velho → Orla","estado":"fact","confianca":0.8,"taint":[],
            "evidencias":[],"procedencia":["vault:own"],
            "validade":{"mundo":{"de":null,"ate":null},"registro":{"de":"2026-12-10T19:13:39Z","ate":null}}});
        let n = parse_show("asr-1", &asr).unwrap();
        assert_eq!(n.provenance_words(), vec!["vault:own"]);
        let rows = validity_rows(&n).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, crate::fact_view::span(None, None));
        assert_eq!(
            rows[1].1,
            crate::fact_view::span(Some("2026-12-10T19:13:39Z"), None)
        );

        let bare = serde_json::json!({"id":"asr-2","texto":"X","estado":"fact","confianca":0.8,"taint":[],"evidencias":[]});
        let n = parse_show("asr-2", &bare).unwrap();
        assert!(n.provenance_words().is_empty());
        assert!(validity_rows(&n).is_err());
    }

    #[test]
    fn no_action_confirms() {
        let asr = serde_json::json!({"id":"asr-9","texto":"X","estado":"hypothesis","confianca":0.4,"taint":["web"],"evidencias":[]});
        let n = parse_show("asr-9", &asr).unwrap();
        assert_eq!(actions(&n), vec![Action::OpenDetail, Action::Forget]);
    }
}
