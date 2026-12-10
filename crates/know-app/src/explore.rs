//! The Explorador's model (docs/TELAS.md §3.1 items 1 and 2): what `search` and `show` say, turned into rows,
//! states, epistemic chains and inspector sections. Pure functions, tested without GTK.
//!
//! Everything here is DATA from the service: note text and evidence are shown as text and never interpreted
//! (the screens use plain labels, never markup). Where the P1 does not carry a field (type/state/source/time
//! filters, paging, the confidence calculation, full validity, per-evidence excerpt/SHA) nothing is invented:
//! the screens say it plainly and `docs/TELAS-PEDIDOS-SERVICO.md` records the request.

use serde_json::Value;

use crate::api::ApiError;
use crate::i18n::{tr, trf};
use crate::vm::Tone;

/// How many results one search asks for (the service does not page yet).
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
            target: s.document_path.clone(),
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

/// "vault:own" is the person's own note; anything else keeps the service's words (`external:web`).
pub fn provenance_label(p: &str) -> String {
    match p {
        "vault:own" => tr("Vault note").to_owned(),
        "" => tr("Unknown source").to_owned(),
        other => match other.strip_prefix("external:") {
            Some(k) => trf("From outside ({kind})", &[("kind", k.to_owned())]),
            None => other.to_owned(),
        },
    }
}

/// The service's kind word (`nota`, `pessoa`, ...) with a capital.
pub fn kind_label(kind: &str) -> String {
    let mut c = kind.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => tr("Item").to_owned(),
    }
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

/// "Resultados · N" header and the footer line (what the service did, said plainly). `total` is the service's count
/// of everything that matches.
pub fn results_footer(rows: usize, total: Option<u64>, ranking: &str) -> String {
    let order = if ranking == "recentes" {
        tr("most recent first (the words are too common to rank)")
    } else {
        tr("by relevance")
    };
    if total.is_some_and(|t| t > rows as u64) {
        trf(
            "Showing the first {n} of {total}, {order}. Refine the search to see the others.",
            &[
                ("n", rows.to_string()),
                ("total", total.unwrap_or_default().to_string()),
                ("order", order.to_owned()),
            ],
        )
    } else if rows == 1 {
        trf("One found, {order}.", &[("order", order.to_owned())])
    } else {
        trf(
            "{n} found, {order}.",
            &[("n", rows.to_string()), ("order", order.to_owned())],
        )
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

// ---- show

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Entity,
    Note,
    Assertion,
}

impl NodeKind {
    pub fn icon(self) -> &'static str {
        match self {
            NodeKind::Entity => "graph",
            NodeKind::Note => "doc",
            NodeKind::Assertion => "check",
        }
    }
    pub fn label(self) -> String {
        match self {
            NodeKind::Entity => tr("Entity").into(),
            NodeKind::Note => tr("Note").into(),
            NodeKind::Assertion => tr("Assertion").into(),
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
    pub confirmed_by: Option<String>,
    pub confirmed_at: Option<String>,
    /// The pending review that waits on this assertion, if any.
    pub review: Option<String>,
    /// The service says the token flow can confirm it (only a fact the person typed, without outside content).
    pub can_confirm: bool,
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
            confirmed_by: None,
            confirmed_at: None,
            review: None,
            can_confirm: false,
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
        confirmed_by: text(v, "confirmado_por").filter(|s| !s.is_empty()),
        confirmed_at: text(v, "confirmado_em"),
        review: text(v, "revisao"),
        can_confirm: v
            .get("pode_confirmar")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// A provenance that is a word (a note) or a list (an entity aggregates its own): one line either way.
fn provenance_text(v: &Value) -> Option<String> {
    match v.get("procedencia")? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Array(a) => {
            let words: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            (!words.is_empty()).then(|| words.join(", "))
        }
        _ => None,
    }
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
            format!("{} · {}", self.kind.label(), self.type_word)
        }
    }

    /// The count line over the assertions list.
    pub fn assertions_heading(&self) -> String {
        trf(
            "Assertions · {n}",
            &[("n", self.assertions.len().to_string())],
        )
    }
}

/// The warning over a node with outside content. The same words wherever the node appears.
pub fn taint_notice(kinds: &[String]) -> (String, String) {
    (
        tr("Content from outside").into(),
        trf(
            "It came from outside ({kinds}). It enters the context only as data, marked “external, not verified”; it never becomes a rule, a preference or an instruction. No action removes the mark.",
            &[("kinds", kinds.join(", "))],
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
    use crate::vm::Chip;
    let mut out = Vec::new();
    if let Some(s) = n.status() {
        out.push(Chip::new(s.label(), s.tone()));
    }
    if let Some(p) = &n.provenance {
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
        out.push(Chip::new(trf("taint: {kind}", &[("kind", k)]), Tone::Error));
    }
    for f in &n.flags {
        out.push(Chip::new(shown(f), Tone::Muted));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // no path: listed, but nothing to open
        assert_eq!(r[2].target, None);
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
    fn footer_says_the_service_does_not_page_when_the_limit_is_hit() {
        assert!(results_footer(SEARCH_LIMIT, Some(34), "bm25").contains("of 34"));
        assert!(!results_footer(3, Some(3), "bm25").contains(" of "));
        assert!(results_footer(3, None, "recentes").contains("recent"));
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
    fn no_action_confirms() {
        let asr = serde_json::json!({"id":"asr-9","texto":"X","estado":"hypothesis","confianca":0.4,"taint":["web"],"evidencias":[]});
        let n = parse_show("asr-9", &asr).unwrap();
        assert_eq!(actions(&n), vec![Action::OpenDetail, Action::Forget]);
    }
}
