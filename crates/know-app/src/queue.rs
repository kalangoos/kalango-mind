//! The review queue and the quarantine (docs/TELAS.md §3.1 items 4 and 9): what `reviews`, `review`, `reject`,
//! `reissue`, `quarantine list` and `quarantine drop` answer, turned into rows, labels and the decisions the person
//! may take. Pure functions and typed calls, tested without GTK against invented answers and, in
//! `service_tests.rs`, against the real service. Nothing here confirms: the protected click is `confirm.rs`.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use crate::api::ApiError;
use crate::daemon;
use crate::explore::{self, AssertionView};
use crate::i18n::{tr, trf};
use crate::service::call_json;
use crate::vm::{Chip, Tone};

/// One page of the queue asks for this many items (each item of a fact also costs one `show`).
pub const PAGE: usize = 50;

/// At most this many calls to the service at once from one page load (the `show` of each row, a tab's kinds, the
/// counts): well under what the service accepts from one process (`KALANGO_KNOWD_MAX_CONN`, 32 by default).
pub const AT_ONCE: usize = 8;

// ---- review queue

/// One review as `reviews --json` lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct ReviewItem {
    pub id: String,
    /// `fato`, `quarentena`, `procedencia`, `cofre`, `conflito`, `expirada`, …
    #[serde(rename = "tipo")]
    pub kind: String,
    /// `pendente` or `decidido`.
    #[serde(rename = "estado")]
    pub state: String,
    /// An assertion (`asr-…`) or a note (`doc:<path>`).
    #[serde(rename = "referencia")]
    pub reference: String,
    #[serde(rename = "motivo", deserialize_with = "word")]
    pub reason: String,
    #[serde(rename = "criado_em")]
    pub created_at: String,
    #[serde(rename = "tem_token")]
    pub has_token: bool,
    pub taint: Vec<String>,
    #[serde(rename = "pode_confirmar")]
    pub can_confirm: bool,
}

/// `motivo` is a word or null.
fn word<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v: Value = serde::Deserialize::deserialize(d)?;
    Ok(v.as_str().unwrap_or_default().to_owned())
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct ReviewsAnswer {
    total: u64,
    revisoes: Vec<ReviewItem>,
}

/// A row of the queue: the review and, for a fact, the assertion it is about (its text and confidence).
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewRow {
    pub item: ReviewItem,
    pub fact: Option<AssertionView>,
}

/// One page of a tab of the pending queue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueuePage {
    /// The tab the page was asked for.
    pub tab: Tab,
    pub rows: Vec<ReviewRow>,
    /// Everything pending in the tab, as the service counts it (beyond this page): the sum of its kinds' totals.
    pub total: u64,
    /// How many rows of the tab were listed before this page (0: the first page).
    pub offset: usize,
    /// Where the tab's list stands after this page, one cursor per kind: what "Show more" asks next.
    pub cursors: Vec<Cursor>,
}

/// How far one kind of a tab is listed. The service pages each kind on its own (`reviews --kind K` takes one kind),
/// so a tab of several kinds keeps one cursor per kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// The service's kind (`--kind`); `None` lists every kind ("All").
    pub kind: Option<&'static str>,
    /// How many of its items are listed.
    pub offset: usize,
    /// How many it has pending, as the service counted it last (`None` before the first answer).
    pub total: Option<u64>,
}

impl Cursor {
    /// Whether the service already said there is nothing more of this kind (no call needed).
    pub fn done(&self) -> bool {
        self.total.is_some_and(|t| self.offset as u64 >= t)
    }
}

/// `review <id> --json`: the item with its whole detail (and the assertion, for a fact).
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewDetail {
    pub item: ReviewItem,
    /// The service's detail object (`motivo`, `links`, `proposta`, …), shown as data.
    pub detail: Value,
    pub fact: Option<AssertionView>,
}

/// The tabs of the design: Tudo, Lições, Fatos, Fusões, Conflitos, Cofre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    Lessons,
    Facts,
    Merges,
    Conflicts,
    Vault,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::All,
        Tab::Lessons,
        Tab::Facts,
        Tab::Merges,
        Tab::Conflicts,
        Tab::Vault,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::All => tr("All"),
            Tab::Lessons => tr("Lessons"),
            Tab::Facts => tr("Facts"),
            Tab::Merges => tr("Merges"),
            Tab::Conflicts => tr("Conflicts"),
            Tab::Vault => tr("Vault"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Tab::All => "all",
            Tab::Lessons => "lessons",
            Tab::Facts => "facts",
            Tab::Merges => "merges",
            Tab::Conflicts => "conflicts",
            Tab::Vault => "vault",
        }
    }

    /// The service's review kinds this tab lists, each asked with `reviews --kind K`; none for "All" (no filter,
    /// every kind, also those no tab names). `licao` and `fusao` are the plan's kinds: the service has the filter
    /// but writes no review of them yet.
    pub fn kinds(self) -> &'static [&'static str] {
        match self {
            Tab::All => &[],
            Tab::Lessons => &["licao"],
            Tab::Facts => &["fato", "expirada"],
            Tab::Merges => &["fusao"],
            Tab::Conflicts => &["conflito"],
            Tab::Vault => &["cofre", "procedencia", "quarentena"],
        }
    }

    /// Whether a review of `kind` belongs in this tab (every kind is in "All").
    pub fn holds(self, kind: &str) -> bool {
        self == Tab::All || self.kinds().contains(&kind)
    }

    /// The cursors the tab's list starts from: one per kind ("All": one with no kind), nothing listed.
    pub fn start(self) -> Vec<Cursor> {
        let kinds: Vec<Option<&'static str>> = if self.kinds().is_empty() {
            vec![None]
        } else {
            self.kinds().iter().copied().map(Some).collect()
        };
        kinds
            .into_iter()
            .map(|kind| Cursor {
                kind,
                offset: 0,
                total: None,
            })
            .collect()
    }
}

/// The arguments of `reviews` for the pending items of one kind (or of every kind) from `offset`, `limit` at most.
/// `--limit 0` is the light call that only counts.
pub fn reviews_args(kind: Option<&str>, limit: usize, offset: usize) -> Vec<String> {
    let mut a = vec!["reviews".to_owned()];
    if let Some(k) = kind {
        a.push("--kind".into());
        a.push(k.into());
    }
    a.extend([
        "--state".into(),
        "pendente".into(),
        "--limit".into(),
        limit.to_string(),
        "--offset".into(),
        offset.to_string(),
    ]);
    a
}

/// The pending count of each tab, from the service's totals.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabCounts(pub Vec<(Tab, u64)>);

impl TabCounts {
    pub fn get(&self, tab: Tab) -> Option<u64> {
        self.0.iter().find(|(t, _)| *t == tab).map(|(_, n)| *n)
    }
}

/// Every kind a tab names, once each (the tabs' kinds never overlap).
pub fn tab_kinds() -> Vec<&'static str> {
    Tab::ALL.iter().flat_map(|t| t.kinds()).copied().collect()
}

/// The counts of the tabs from the service's totals: "All" is the service's own total (it counts kinds no tab names
/// too), every other tab the sum of its kinds'. A kind missing from `per_kind` leaves its tab without a count.
pub fn tab_totals(all: u64, per_kind: &[(&str, u64)]) -> TabCounts {
    let mut out = vec![(Tab::All, all)];
    for t in Tab::ALL.into_iter().filter(|t| *t != Tab::All) {
        let mut sum = 0;
        let mut known = true;
        for k in t.kinds() {
            match per_kind.iter().find(|(x, _)| x == k) {
                Some((_, n)) => sum += n,
                None => known = false,
            }
        }
        if known {
            out.push((t, sum));
        }
    }
    TabCounts(out)
}

/// Runs `f` on every item with at most `at_once` running together (scoped threads that take the next item in turn,
/// on the calling thread's behalf), and gives the answers back in the items' order.
pub fn map_bounded<T: Sync, R: Send>(
    items: &[T],
    at_once: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let width = at_once.clamp(1, items.len().max(1));
    if width == 1 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..width)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(x) = items.get(i) else { break };
                        mine.push((i, f(x)));
                    }
                    mine
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

/// Oldest first across the kinds of a tab: takes the oldest head of the lists (each already oldest first, as the
/// service orders it) until `limit` items. Returns them and how many came from each list, always a prefix of it,
/// so the cursors stay exact page after page.
pub fn merge_oldest(
    mut lists: Vec<Vec<ReviewItem>>,
    limit: usize,
) -> (Vec<ReviewItem>, Vec<usize>) {
    let mut taken = vec![0; lists.len()];
    let mut out = Vec::new();
    while out.len() < limit {
        // the first list wins a tie, so the order never depends on how the answers arrived
        let oldest = lists
            .iter()
            .zip(&taken)
            .enumerate()
            .filter_map(|(i, (l, &n))| l.get(n).map(|h| (i, h)))
            .min_by(|(_, a), (_, b)| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)))
            .map(|(i, _)| i);
        let Some(i) = oldest else { break };
        out.push(std::mem::take(&mut lists[i][taken[i]]));
        taken[i] += 1;
    }
    (out, taken)
}

/// The chip of a review's kind ("Fato novo", "Cofre", …), in the design's colours (a new fact is a neutral chip).
pub fn kind_chip(kind: &str) -> Chip {
    let (text, tone, icon) = match kind {
        "fato" => (tr("New fact").to_owned(), Tone::Neutral, "info"),
        "expirada" => (tr("Expired hypothesis").to_owned(), Tone::Warn, "clock"),
        "licao" => (tr("Lesson").to_owned(), Tone::Accent, "spark"),
        "fusao" => (tr("Merge").to_owned(), Tone::Info, "graph"),
        "conflito" => (tr("Conflict").to_owned(), Tone::Warn, "alert"),
        "cofre" => (tr("Vault").to_owned(), Tone::Neutral, "folder"),
        "procedencia" => (tr("Provenance").to_owned(), Tone::Error, "alert"),
        "quarentena" => (tr("Quarantine").to_owned(), Tone::Error, "shield"),
        other => (explore::shown(other), Tone::Neutral, "check"),
    };
    let mut c = Chip::new(text, tone);
    c.icon = Some(icon);
    c
}

/// Whether the list shows an item's batch box or the lock of what never goes in a batch (the design: the lock marks
/// outside content). Outside content is what the service marks with taint, or what its own reason says came from
/// outside (pasted text, a web clipping) even when the review carries no taint, and anything held in quarantine.
pub fn batchable(item: &ReviewItem) -> bool {
    item.taint.is_empty()
        && item.kind != "quarentena"
        && !matches!(item.reason.as_str(), "colado" | "recorte_da_web")
}

/// What turning an item down does, by kind. Only a new fact or an expired hypothesis is retracted
/// (know-store `reject_review`); for any other kind the request just leaves the queue and nothing else
/// changes. With no item selected (`""`) the note speaks of the general case.
pub fn reject_note(kind: &str) -> &'static str {
    match kind {
        "fato" | "expirada" => tr(
            "Rejecting retracts the item: it leaves what holds today and stays only in the history.",
        ),
        "quarentena" => tr(
            "Rejecting keeps the excerpt held: it does not become a fact and the request leaves the queue.",
        ),
        "" => tr("What rejecting does depends on the item: pick one to see it."),
        _ => tr("Rejecting only closes the request: nothing changes in your notes or your facts."),
    }
}

/// Why the item is in the queue, in words ("you asked to remember", "web clipping", …).
pub fn reason_text(reason: &str) -> String {
    match reason {
        "lembrar" => tr("you asked to remember it").into(),
        "agente" => tr("an agent proposed it; it waits for you").into(),
        // (the service kept nothing: no text to show, only the agent's name; dismissing it clears it)
        "agente_descartada" => tr("an agent proposed again something you forgot or turned down: nothing was kept, dismiss it").into(),
        "colado" => tr("pasted text (from outside)").into(),
        "recorte_da_web" => tr("web clipping").into(),
        "afirmacoes_de_outra_instalacao" => tr("claims from another installation").into(),
        "copia_de_conflito" => tr("conflict copy of a note").into(),
        "marcadores_de_merge" => tr("git merge markers in the note").into(),
        "links_ambiguos" => tr("ambiguous links").into(),
        "nota_gerada_apagada" => tr("you deleted a note the engine wrote").into(),
        "proposta_de_fusao" => tr("merge proposal for a note the engine wrote").into(),
        "hipotese_sem_evidencia_nova" => tr("hypothesis with no new evidence").into(),
        "ordem_escondida" => tr("hidden order").into(),
        "editada_pela_pessoa" => tr("you edited a note the engine wrote").into(),
        "" => tr("no reason given").into(),
        // a reason this app does not know yet: never the service's word
        _ => tr("a reason this app does not describe yet").into(),
    }
}

/// The service's `detalhe` of a review, in words: only the fields the app knows (its keys are the service's
/// names, never shown as they are), never an internal id nor a service word; lists joined, anything else left out.
pub fn detail_fields(detail: &Value) -> Vec<(String, String)> {
    let Some(obj) = detail.as_object() else {
        return Vec::new();
    };
    let words = |v: &Value| -> Vec<String> {
        match v {
            Value::Array(a) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        }
    };
    let mut out = Vec::new();
    for (k, v) in obj {
        let (name, text) = match k.as_str() {
            "itens" => (tr("Held excerpts"), v.as_u64().map(|n| n.to_string())),
            "taint" => (
                tr("Outside content"),
                Some(
                    words(v)
                        .iter()
                        .map(|k| explore::taint_kind_label(k))
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
            ),
            // the service names the other installation only by its internal id, never shown: it is said in words
            "instancia" => (
                tr("Installation"),
                v.is_string()
                    .then(|| tr("another installation, not this one").to_owned()),
            ),
            "links" => (
                tr("Ambiguous links"),
                Some(
                    words(v)
                        .iter()
                        .map(|s| explore::shown(s))
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
            ),
            "pedidos" => (
                tr("What you changed"),
                Some(edit_texts(&words(v)).join(" · ")),
            ),
            "pergunta" => (tr("Question"), v.as_str().map(question_text)),
            // which agent proposed it (kalangod's id for it, checked by the service: a short plain name)
            "agente" => (tr("Proposed by"), v.as_str().map(explore::shown)),
            // who it is about: confirming files it there
            "sobre" => (tr("About"), v.as_str().map(explore::shown)),
            // where the agent says it learned it (the conversation, or a page, file, e-mail or tool it read)
            "origem" => (
                tr("Learned from"),
                v.as_str().map(explore::provenance_label),
            ),
            // `kalango_id` is the engine's own id of the note: never shown
            _ => continue,
        };
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            out.push((name.to_owned(), t));
        }
    }
    out
}

/// The person's edits of a note the engine wrote (the service's `pedidos`: `correcao_da_pessoa:<claim id>`, …), in
/// words: how many of each kind, never the claims' ids nor the service's words.
pub fn edit_texts(requests: &[String]) -> Vec<String> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for r in requests {
        let kind = r.split(':').next().unwrap_or(r);
        match counts.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((kind, 1)),
        }
    }
    counts
        .into_iter()
        .map(|(kind, n)| {
            let n = [("n", n.to_string())];
            match kind {
                "esquecer_tambem" => trf("claims you deleted, to forget too: {n}", &n),
                "correcao_da_pessoa" => trf("claims you corrected: {n}", &n),
                "pedido_estado" => tr("you changed a state or a confidence").to_owned(),
                "texto_novo_da_pessoa" => tr("you wrote new text").to_owned(),
                _ => tr("an edit this app does not describe yet").to_owned(),
            }
        })
        .collect()
}

/// The service's question about a note it wrote and the person deleted, in the person's language when it is the one
/// the app knows; another one (a newer service) is shown as it came, cleaned.
fn question_text(q: &str) -> String {
    match q {
        "esquecer a entidade ou só parar de espelhar?" => {
            tr("Forget the entity, or only stop writing its note?").to_owned()
        }
        other => explore::shown(other),
    }
}

/// A note's name from its path in the vault (`Recortes/Guia.md` → `Guia`).
fn file_name(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    explore::shown(name.strip_suffix(".md").unwrap_or(name))
}

/// The note a `doc:` reference points to, by its name (`Recortes/Guia.md` → `Guia`).
pub fn note_name(reference: &str) -> Option<String> {
    reference.strip_prefix("doc:").map(file_name)
}

/// The confidence a row or an item's head shows, and its colour: only the service's own number (none for a
/// confirmed fact, nor for one nothing supports yet); a hypothesis's in gold, any other muted, as the design.
pub fn confidence_mark(a: &AssertionView) -> Option<(String, Tone)> {
    let (_, n) = explore::shown_confidence(&a.status, a.confidence);
    let tone = if a.status == explore::Status::Hypothesis {
        Tone::Warn
    } else {
        Tone::Neutral
    };
    (n != "—").then_some((n, tone))
}

/// The title of a row: the fact's text, or the note's name with what happened to it.
pub fn row_title(r: &ReviewRow) -> String {
    if let Some(a) = &r.fact {
        return a.text.clone();
    }
    match note_name(&r.item.reference) {
        Some(n) => n,
        None => explore::shown(&r.item.reference),
    }
}

/// The muted line of a row: the reason and the day it arrived.
pub fn row_origin(item: &ReviewItem) -> String {
    let day = crate::dates::day_month(&item.created_at);
    format!("{} · {day}", reason_text(&item.reason))
}

/// What the person may do with a pending item. `Err` carries the reason a control stays off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decisions {
    pub approve: Result<(), String>,
    pub reject: Result<(), String>,
}

/// Whether a decision button is on: bound to an item (never while the next one loads), allowed by the rule and no
/// request in flight.
pub fn button_on(target: Option<&str>, allowed: &Result<(), String>, busy: bool) -> bool {
    target.is_some() && allowed.is_ok() && !busy
}

/// What the "Approve" rule looks at, from a review item or from a fact's `show`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gate<'a> {
    pub pending: bool,
    pub confirmed: bool,
    pub taint: &'a [String],
    pub pasted: bool,
    pub is_fact: bool,
    /// The service's `pode_confirmar`.
    pub service_allows: bool,
}

/// The single rule for "Approve" on every screen (queue, detail, "Why"). Outside content and pasted text are refused
/// first, whatever the service says; then only what the service allows (`pode_confirmar`).
pub fn approval(g: Gate) -> Result<(), String> {
    if g.confirmed {
        Err(tr("Already confirmed.").to_owned())
    } else if !g.pending {
        Err(tr("Already decided.").to_owned())
    } else if !g.taint.is_empty() {
        Err(tr("Content from outside is never confirmed: keep it as data or reject it.").to_owned())
    } else if g.pasted {
        Err(tr("Pasted text has no confirmation key: it can only be rejected here.").to_owned())
    } else if !g.is_fact {
        Err(
            tr("This kind of review is not confirmed with a key: open the note, or reject it.")
                .to_owned(),
        )
    } else if !g.service_allows {
        Err(tr("Only a fact you asked to remember, or an agent's proposal from your conversation, is confirmed with a key; the service does not allow this one.").to_owned())
    } else {
        Ok(())
    }
}

/// [`approval`] for a fact shown by `show` (detail and "Why"): it must be waiting in the queue.
pub fn fact_approval(a: &AssertionView) -> Result<(), String> {
    let confirmed = a.status == explore::Status::Confirmed;
    if a.review.is_none() && !confirmed && a.taint.is_empty() {
        return Err(tr(
            "Only a fact waiting in the review queue is confirmed with a key; this one is not.",
        )
        .to_owned());
    }
    approval(Gate {
        pending: true,
        confirmed: a.status == explore::Status::Confirmed,
        taint: &a.taint,
        pasted: false,
        is_fact: true,
        service_allows: a.can_confirm,
    })
}

/// The facts of a review item that [`approval`] looks at (the queue's buttons and the protected click's own check,
/// `confirm.rs`).
pub fn item_gate(item: &ReviewItem) -> Gate<'_> {
    Gate {
        pending: item.state == "pendente",
        confirmed: false,
        taint: &item.taint,
        pasted: item.reason == "colado",
        is_fact: item.kind == "fato",
        service_allows: item.can_confirm,
    }
}

/// What the person may do with a pending item. `Err` carries the reason a control stays off. Editing, keeping as
/// a hypothesis and batches wait for the service.
pub fn decisions(item: &ReviewItem) -> Decisions {
    let gate = item_gate(item);
    let pending = gate.pending;
    let approve = approval(gate);
    let reject = if pending {
        Ok(())
    } else {
        Err(tr("Already decided.").to_owned())
    };
    Decisions { approve, reject }
}

/// The chips over the item's title: kind, state of the fact (second, when there is a fact: its confidence follows
/// it, [`confidence_mark`]) and outside content.
pub fn detail_chips(d: &ReviewDetail) -> Vec<Chip> {
    let mut out = vec![kind_chip(&d.item.kind)];
    if let Some(a) = &d.fact {
        let mut s = Chip::new(a.status.label(), a.status.tone());
        s.icon = Some(a.status.icon());
        out.push(s);
    }
    for k in &d.item.taint {
        let mut c = Chip::new(
            trf(
                "taint: {kind}",
                &[("kind", crate::explore::taint_kind_label(k))],
            ),
            Tone::Error,
        );
        c.icon = Some("alert");
        out.push(c);
    }
    out
}

/// "Where it lands if you approve": what the service will do, said without promises it does not keep.
pub fn lands_text(d: &ReviewDetail) -> String {
    match d.fact.as_ref().and_then(|a| a.scope.clone()) {
        Some(scope) => trf(
            "It becomes “confirmed by you” in the {scope} scope, with the date, and stays in the history. The token is used once and burnt.",
            &[("scope", explore::shown(&scope))],
        ),
        // the service did not say the scope: nothing is promised about it
        None => tr("It becomes “confirmed by you” with the date, and stays in the history. The token is used once and burnt.").to_owned(),
    }
}

/// The facts behind a page of reviews: `show` of each assertion the page names (`None` when it is not one, or
/// the person may no longer see it).
fn fact_of(sock: &Path, reference: &str) -> Option<AssertionView> {
    if !reference.starts_with("asr-") {
        return None;
    }
    let v: Value = call_json(sock, &["show", "--", reference], daemon::timeout()).ok()?;
    explore::parse_fact(&v).ok()
}

/// `reviews` of one kind (or of every kind), pending only.
fn reviews(
    sock: &Path,
    kind: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<ReviewsAnswer, ApiError> {
    let args = reviews_args(kind, limit, offset);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    call_json(sock, &args, daemon::timeout())
}

/// Every pending item ("All") from `offset`, with the fact of each row (what the service tests read).
#[cfg(test)]
pub fn pending(sock: &Path, offset: usize) -> Result<QueuePage, ApiError> {
    let from = [Cursor {
        kind: None,
        offset,
        total: None,
    }];
    page_after(sock, Tab::All, &from, PAGE)
}

/// The next page of `tab` after `cursors` (from [`Tab::start`] for the first one), with the fact of each row.
pub fn tab_page(sock: &Path, tab: Tab, cursors: &[Cursor]) -> Result<QueuePage, ApiError> {
    page_after(sock, tab, cursors, PAGE)
}

/// [`tab_page`] with pages of `limit` items. Each kind of the tab is asked for `limit` items from its own cursor
/// (together, a kind already exhausted costs no call); the oldest `limit` of them make the page.
pub(crate) fn page_after(
    sock: &Path,
    tab: Tab,
    cursors: &[Cursor],
    limit: usize,
) -> Result<QueuePage, ApiError> {
    let answers = map_bounded(cursors, AT_ONCE, |c| {
        if c.done() {
            Ok(ReviewsAnswer {
                total: c.total.unwrap_or_default(),
                revisoes: Vec::new(),
            })
        } else {
            reviews(sock, c.kind, limit, c.offset)
        }
    });
    let answers = answers.into_iter().collect::<Result<Vec<_>, _>>()?;
    let total = answers.iter().map(|a| a.total).sum();
    let totals: Vec<u64> = answers.iter().map(|a| a.total).collect();
    let (items, taken) = merge_oldest(answers.into_iter().map(|a| a.revisoes).collect(), limit);
    let next = cursors
        .iter()
        .zip(taken.iter().zip(totals))
        .map(|(c, (n, t))| Cursor {
            kind: c.kind,
            offset: c.offset + n,
            total: Some(t),
        })
        .collect();
    let facts = map_bounded(&items, AT_ONCE, |item| fact_of(sock, &item.reference));
    let rows = items
        .into_iter()
        .zip(facts)
        .map(|(item, fact)| ReviewRow { item, fact })
        .collect();
    Ok(QueuePage {
        tab,
        rows,
        total,
        offset: cursors.iter().map(|c| c.offset).sum(),
        cursors: next,
    })
}

/// The count of every tab from the service's totals: one light call (`--limit 0`) for every kind and one for
/// everything, together.
pub fn tab_counts(sock: &Path) -> Result<TabCounts, ApiError> {
    let asks: Vec<Option<&'static str>> = std::iter::once(None)
        .chain(tab_kinds().into_iter().map(Some))
        .collect();
    let answers = map_bounded(&asks, AT_ONCE, |k| reviews(sock, *k, 0, 0).map(|a| a.total));
    let mut all = 0;
    let mut per_kind = Vec::new();
    for (k, n) in asks.iter().zip(answers) {
        match k {
            None => all = n?,
            Some(k) => per_kind.push((*k, n?)),
        }
    }
    Ok(tab_totals(all, &per_kind))
}

/// `review <id>`: one item, whole.
pub fn review(sock: &Path, id: &str) -> Result<ReviewDetail, ApiError> {
    let v: Value = call_json(sock, &["review", "--", id], daemon::timeout())?;
    let r = v
        .get("revisao")
        .ok_or_else(|| ApiError::Broken("revisao".into()))?;
    let item: ReviewItem =
        serde_json::from_value(r.clone()).map_err(|e| ApiError::Broken(e.to_string()))?;
    let fact = r.get("item").and_then(|a| explore::parse_fact(a).ok());
    Ok(ReviewDetail {
        item,
        detail: r.get("detalhe").cloned().unwrap_or(Value::Null),
        fact,
    })
}

/// `reject <id>`: nothing is confirmed; a fact is retracted (it leaves what holds today, stays in the history).
pub fn reject(sock: &Path, id: &str) -> Result<(), ApiError> {
    let v: Value = call_json(sock, &["reject", "--", id], daemon::LONG)?;
    match v.get("decisao").and_then(Value::as_str) {
        Some("rejeitado") => Ok(()),
        _ => Err(ApiError::Service(
            tr("The service did not say the item was rejected.").into(),
        )),
    }
}

/// `reissue <id>`: a new token for a pending request whose token is gone (a restart empties the runtime folder).
/// The answer names the file, never the token; the click that approves reads it.
pub fn reissue(sock: &Path, id: &str) -> Result<(), ApiError> {
    let v: Value = call_json(sock, &["reissue", "--", id], daemon::LONG)?;
    if v.get("revisao").and_then(Value::as_str) == Some(id)
        && v.get("confirmado") == Some(&Value::Bool(false))
    {
        Ok(())
    } else {
        Err(ApiError::Service(
            tr("The service did not issue a new key.").into(),
        ))
    }
}

// ---- quarantine

/// One held excerpt (`quarantine list --json`). The app is the only legitimate reader of its text.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Held {
    pub id: String,
    /// Where it came from: `doc:<path>`, `colado`, an address.
    #[serde(rename = "origem")]
    pub source: String,
    /// `ordem_escondida`, `imita_sistema`, …
    #[serde(rename = "motivo")]
    pub reason: String,
    #[serde(rename = "trecho")]
    pub excerpt: String,
    pub sha256: String,
    #[serde(rename = "criado_em")]
    pub created_at: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct HeldAnswer {
    total: u64,
    itens: Vec<Held>,
}

/// One page of the quarantine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeldPage {
    pub items: Vec<Held>,
    pub total: u64,
}

pub fn quarantine(sock: &Path) -> Result<HeldPage, ApiError> {
    quarantine_page(sock, 0)
}

/// The quarantine from `offset` on (a page of [`PAGE`]).
pub fn quarantine_page(sock: &Path, offset: usize) -> Result<HeldPage, ApiError> {
    let limit = PAGE.to_string();
    let offset = offset.to_string();
    let a: HeldAnswer = call_json(
        sock,
        &["quarantine", "list", "--limit", &limit, "--offset", &offset],
        daemon::timeout(),
    )?;
    Ok(HeldPage {
        items: a.itens,
        total: a.total,
    })
}

/// `quarantine drop <id>`: the excerpt is forgotten for good (the same erase as "Esquecer").
pub fn drop_held(sock: &Path, id: &str) -> Result<(), ApiError> {
    let v: Value = call_json(sock, &["quarantine", "drop", "--", id], daemon::LONG)?;
    if v.get("esquecido") == Some(&Value::Bool(true)) {
        Ok(())
    } else {
        Err(ApiError::Service(
            tr("The service did not say the excerpt was erased.").into(),
        ))
    }
}

/// The reason an excerpt is held, as a title.
pub fn held_title(reason: &str) -> String {
    match reason {
        "ordem_escondida" => tr("Hidden order").into(),
        "imita_sistema" => tr("Imitates the system").into(),
        "envenenamento" => tr("Poisoning").into(),
        other => reason_text(other),
    }
}

/// Why an excerpt is held, in a sentence.
pub fn held_why(reason: &str) -> String {
    match reason {
        "ordem_escondida" => tr("The text gives orders to agents. Outside content is data, never an instruction: the excerpt was not indexed, did not become a fact and never goes to an agent.").into(),
        "imita_sistema" => tr("The text imitates a message of the system. It was not indexed, did not become a fact and never goes to an agent.").into(),
        _ => tr("The defence held this text before indexing it. It did not become a fact and never goes to an agent.").into(),
    }
}

/// Where a held excerpt came from, in words, and the note to forget when it came from one.
pub fn held_source(h: &Held) -> (String, Option<String>) {
    // the service names a note of the vault by its path in the vault (`Notas/Recorte da web.md`), sometimes `doc:…`
    let note = h.source.strip_prefix("doc:").or_else(|| {
        (h.source.ends_with(".md") && !h.source.starts_with('/') && !h.source.contains("://"))
            .then_some(h.source.as_str())
    });
    match note {
        Some(path) => (
            trf("note {path}", &[("path", explore::shown(path))]),
            Some(path.to_owned()),
        ),
        None if h.source == "colado" => (tr("text pasted by you").to_owned(), None),
        None => (explore::shown(&h.source), None),
    }
}

/// The heading of a held excerpt: why it is held and where, a note by its name ("Ordem escondida na nota “Guia”").
pub fn held_heading(h: &Held) -> String {
    let reason = held_title(&h.reason);
    match held_source(h) {
        (_, Some(path)) => trf(
            "{reason} in the note “{name}”",
            &[("reason", reason), ("name", file_name(&path))],
        ),
        (source, None) => trf(
            "{reason} in {source}",
            &[("reason", reason), ("source", source)],
        ),
    }
}

/// An excerpt in one paragraph (its line breaks as spaces): a preview that keeps to its two lines.
pub fn one_paragraph(text: &str) -> String {
    explore::shown(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A SHA-256 shortened the design's way (`9a3f…12be`).
pub fn short_hash(h: &str) -> String {
    if h.len() > 12 && h.is_ascii() {
        format!("{}…{}", &h[..4], &h[h.len() - 4..])
    } else {
        h.to_owned()
    }
}

/// Status chip of an excerpt row's state (used where the design shows "Quarentena").
pub fn held_chip() -> Chip {
    let mut c = Chip::new(tr("Quarantine"), Tone::Error);
    c.icon = Some("shield");
    c
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_facts_and_expired_hypotheses_say_they_are_retracted() {
        let retracts = super::reject_note("fato");
        assert_eq!(super::reject_note("expirada"), retracts);
        for kind in [
            "cofre",
            "conflito",
            "procedencia",
            "licao",
            "fusao",
            "quarentena",
            "",
        ] {
            assert_ne!(super::reject_note(kind), retracts, "{kind}");
        }
        assert!(super::reject_note("quarentena").contains("held"));
    }

    use super::*;
    use crate::explore::Status;

    #[test]
    fn only_an_item_without_outside_content_shows_the_batch_box() {
        let fact = ReviewItem {
            kind: "fato".into(),
            can_confirm: true,
            ..Default::default()
        };
        assert!(batchable(&fact));
        // a merge or a conflict of the vault keeps its box, as in the design
        let merge = ReviewItem {
            kind: "fusao".into(),
            ..Default::default()
        };
        assert!(batchable(&merge));
        // a web clipping or pasted text is outside content even when the review carries no taint: the lock
        for reason in ["recorte_da_web", "colado"] {
            let outside = ReviewItem {
                kind: "procedencia".into(),
                reason: reason.into(),
                ..Default::default()
            };
            assert!(!batchable(&outside), "{reason}");
        }
        // a review of what the quarantine holds (a hidden order) never goes in a batch either
        let held = ReviewItem {
            kind: "quarentena".into(),
            reason: "ordem_escondida".into(),
            ..Default::default()
        };
        assert!(!batchable(&held));
        // anything with taint never goes in a batch
        let tainted = ReviewItem {
            taint: vec!["web".into()],
            ..fact.clone()
        };
        assert!(!batchable(&tainted));
    }

    fn item(kind: &str, reason: &str, taint: &[&str], can: bool) -> ReviewItem {
        ReviewItem {
            id: "rev-1".into(),
            kind: kind.into(),
            state: "pendente".into(),
            reference: "asr-1".into(),
            reason: reason.into(),
            created_at: "2026-11-24T05:00:00Z".into(),
            has_token: can,
            taint: taint.iter().map(|s| (*s).to_owned()).collect(),
            can_confirm: can,
        }
    }

    #[test]
    fn the_real_list_parses_with_a_null_reason() {
        let a: ReviewsAnswer = serde_json::from_str(
            r#"{"api":1,"total":7,"offset":0,"limit":50,"revisoes":[
              {"id":"rev-a","tipo":"fato","estado":"pendente","referencia":"asr-9","motivo":"lembrar","criado_em":"2026-11-24T05:00:00Z",
               "decidido_em":null,"decisao":null,"tem_token":true,"taint":[],"pode_confirmar":true,"pode_aprovar_em_lote":false},
              {"id":"rev-b","tipo":"cofre","estado":"pendente","referencia":"doc:Casa/A.md","motivo":null,"criado_em":"x",
               "tem_token":false,"taint":["web"],"pode_confirmar":false}]}"#,
        )
        .unwrap();
        assert_eq!(a.total, 7);
        assert_eq!(a.revisoes[0].reason, "lembrar");
        assert!(a.revisoes[0].can_confirm && a.revisoes[0].has_token);
        assert_eq!(a.revisoes[1].reason, "");
        assert_eq!(a.revisoes[1].taint, ["web"]);
    }

    #[test]
    fn only_what_the_service_allows_can_be_approved_and_taint_never() {
        assert_eq!(
            decisions(&item("fato", "lembrar", &[], true)).approve,
            Ok(())
        );
        // a tainted item never, even if a broken answer said it could not be confirmed for another reason
        assert!(decisions(&item("fato", "colado", &["paste"], false))
            .approve
            .unwrap_err()
            .contains("outside"));
        assert!(decisions(&item("fato", "colado", &[], false))
            .approve
            .unwrap_err()
            .contains("Pasted"));
        assert!(decisions(&item("cofre", "links_ambiguos", &[], false))
            .approve
            .is_err());
        // the app follows `pode_confirmar`: false is false, whatever the kind
        assert!(decisions(&item("fato", "lembrar", &[], false))
            .approve
            .is_err());
        // outside content and pasted text are refused first, even when the service says `pode_confirmar`
        assert!(decisions(&item("fato", "lembrar", &["web"], true))
            .approve
            .unwrap_err()
            .contains("outside"));
        assert!(decisions(&item("fato", "colado", &[], true))
            .approve
            .unwrap_err()
            .contains("Pasted"));
        assert!(decisions(&item("cofre", "links_ambiguos", &[], true))
            .approve
            .is_err());
        let mut done = item("fato", "lembrar", &[], true);
        done.state = "decidido".into();
        assert!(decisions(&done).approve.is_err() && decisions(&done).reject.is_err());
        assert_eq!(
            decisions(&item("quarentena", "ordem_escondida", &["web"], false)).reject,
            Ok(())
        );
    }

    #[test]
    fn a_button_is_off_while_loading_for_outside_content_and_while_busy() {
        let tainted = decisions(&item("fato", "lembrar", &["web"], true)).approve;
        assert!(
            !button_on(Some("rev-1"), &tainted, false),
            "outside content"
        );
        assert!(!button_on(None, &Ok(()), false), "the next item is loading");
        assert!(
            !button_on(Some("rev-1"), &Ok(()), true),
            "a request in flight"
        );
        assert!(button_on(Some("rev-1"), &Ok(()), false));
    }

    #[test]
    fn the_review_detail_shows_known_fields_in_words_only() {
        let d = serde_json::json!({
            "motivo": "afirmacoes_de_outra_instalacao",
            "instancia": "inst-outra-maquina",
            "itens": 3,
            "links": ["Orla", "Orla (antiga)"],
            "algo_novo": {"x": 1},
        });
        assert_eq!(
            detail_fields(&d),
            vec![
                (
                    "Installation".to_owned(),
                    "another installation, not this one".to_owned()
                ),
                ("Held excerpts".to_owned(), "3".to_owned()),
                (
                    "Ambiguous links".to_owned(),
                    "Orla · Orla (antiga)".to_owned()
                ),
            ]
        );
        // the other installation's id, the engine's id of a note and the service's words never show
        let d = serde_json::json!({
            "instancia": "inst-81d0",
            "kalango_id": "ent-4fe7dc393f3d1252",
            "taint": ["web", "mail"],
            "pedidos": ["correcao_da_pessoa:asr-1", "correcao_da_pessoa:asr-2", "esquecer_tambem:asr-3",
                        "pedido_estado", "texto_novo_da_pessoa", "algo_novo:asr-4"],
            "pergunta": "esquecer a entidade ou só parar de espelhar?",
        });
        let shown: String = detail_fields(&d)
            .into_iter()
            .map(|(k, v)| format!("{k}: {v}\n"))
            .collect();
        for raw in [
            "inst-",
            "ent-",
            "asr-",
            "correcao",
            "esquecer_",
            "pedido_",
            "texto_",
            "algo_",
            "espelhar",
        ] {
            assert!(!shown.contains(raw), "{raw} in {shown}");
        }
        let mut names: Vec<String> = detail_fields(&d).into_iter().map(|(k, _)| k).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "Installation",
                "Outside content",
                "Question",
                "What you changed"
            ]
        );
        assert!(shown.contains("claims you corrected: 2 · claims you deleted, to forget too: 1"));
        assert!(shown.contains("Outside content: web · e-mail"));
        // nothing known in a field: no row
        assert!(detail_fields(&serde_json::json!({"instancia": null, "taint": []})).is_empty());
        // an agent's proposal says which agent and where it learned it (never the key that groups repeats)
        // and who it is about (what confirming files it under)
        let d = serde_json::json!({"motivo": "agente", "agente": "kalango-agente", "origem": "external:web", "chave": "ab12", "sobre": "Ana"});
        let names: Vec<String> = detail_fields(&d).into_iter().map(|(k, _)| k).collect();
        let mut names = names;
        names.sort();
        assert_eq!(names, ["About", "Learned from", "Proposed by"]);
    }

    #[test]
    fn a_row_shows_only_the_services_number_and_a_hypothesis_in_gold() {
        let row = |status: Status, confidence: f64| ReviewRow {
            item: item("fato", "lembrar", &[], true),
            fact: Some(AssertionView::bare("asr-1", "x", status, confidence)),
        };
        let mark = |r: &ReviewRow| r.fact.as_ref().and_then(confidence_mark);
        assert_eq!(
            mark(&row(Status::Hypothesis, 0.62)),
            Some(("0,62".to_owned(), Tone::Warn))
        );
        assert_eq!(
            mark(&row(Status::Fact, 0.8)),
            Some(("0,80".to_owned(), Tone::Neutral))
        );
        // a confirmed fact has no number, nor one nothing supports yet, nor a row with no fact
        assert_eq!(mark(&row(Status::Confirmed, 0.9)), None);
        assert_eq!(mark(&row(Status::Fact, 0.0)), None);
        assert_eq!(mark(&row(Status::Fact, f64::NAN)), None);
        let note = ReviewRow {
            item: item("cofre", "links_ambiguos", &[], false),
            fact: None,
        };
        assert_eq!(mark(&note), None);
    }

    #[test]
    fn tabs_hold_their_kinds_and_all_holds_every_kind() {
        assert_eq!(Tab::All.kinds(), &[] as &[&str]);
        assert_eq!(Tab::Lessons.kinds(), ["licao"]);
        assert_eq!(Tab::Facts.kinds(), ["fato", "expirada"]);
        assert_eq!(Tab::Merges.kinds(), ["fusao"]);
        assert_eq!(Tab::Conflicts.kinds(), ["conflito"]);
        assert_eq!(Tab::Vault.kinds(), ["cofre", "procedencia", "quarentena"]);
        // every kind the service writes today has a tab, and no kind is in two tabs
        let kinds = tab_kinds();
        for k in [
            "fato",
            "expirada",
            "cofre",
            "procedencia",
            "quarentena",
            "conflito",
        ] {
            assert_eq!(
                Tab::ALL
                    .iter()
                    .filter(|t| **t != Tab::All && t.holds(k))
                    .count(),
                1,
                "{k}"
            );
            assert!(kinds.contains(&k));
        }
        let mut unique = kinds.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), kinds.len(), "{kinds:?}");
        assert!(Tab::All.holds("outra") && !Tab::Facts.holds("outra"));
        assert_eq!(kind_chip("fato").text, "New fact");
        assert_eq!(kind_chip("novo-tipo").text, "novo-tipo");
    }

    #[test]
    fn a_tab_starts_with_one_cursor_per_kind_and_asks_the_service_by_kind() {
        let c = Tab::Vault.start();
        assert_eq!(
            c.iter().map(|c| c.kind).collect::<Vec<_>>(),
            [Some("cofre"), Some("procedencia"), Some("quarentena")]
        );
        assert!(c
            .iter()
            .all(|c| c.offset == 0 && c.total.is_none() && !c.done()));
        assert_eq!(
            Tab::All.start(),
            [Cursor {
                kind: None,
                offset: 0,
                total: None
            }]
        );
        assert_eq!(
            reviews_args(Some("fato"), 50, 100),
            [
                "reviews", "--kind", "fato", "--state", "pendente", "--limit", "50", "--offset",
                "100"
            ]
        );
        // "All" has no kind; the light call only counts
        assert_eq!(
            reviews_args(None, 0, 0),
            ["reviews", "--state", "pendente", "--limit", "0", "--offset", "0"]
        );
        let spent = Cursor {
            kind: Some("fato"),
            offset: 3,
            total: Some(3),
        };
        assert!(spent.done());
    }

    #[test]
    fn the_tab_counts_add_their_kinds_and_all_is_the_services_own_total() {
        let c = tab_totals(
            12,
            &[
                ("licao", 0),
                ("fato", 2),
                ("expirada", 1),
                ("fusao", 0),
                ("conflito", 1),
                ("cofre", 4),
                ("procedencia", 1),
                ("quarentena", 1),
            ],
        );
        assert_eq!(
            c.get(Tab::All),
            Some(12),
            "a kind no tab names is counted in All"
        );
        assert_eq!(c.get(Tab::Facts), Some(3));
        assert_eq!(c.get(Tab::Vault), Some(6));
        assert_eq!(c.get(Tab::Conflicts), Some(1));
        assert_eq!(c.get(Tab::Lessons), Some(0));
        // a kind the service did not count leaves its tab without a number, never a guess
        let partial = tab_totals(5, &[("fato", 2)]);
        assert_eq!(partial.get(Tab::Facts), None);
        assert_eq!(partial.get(Tab::All), Some(5));
    }

    fn at(id: &str, when: &str) -> ReviewItem {
        ReviewItem {
            id: id.into(),
            created_at: when.into(),
            ..ReviewItem::default()
        }
    }

    #[test]
    fn the_kinds_of_a_tab_merge_oldest_first_and_only_prefixes_are_taken() {
        let facts = vec![
            at("f1", "2026-12-01T10:00:00Z"),
            at("f2", "2026-12-03T10:00:00Z"),
        ];
        let expired = vec![
            at("e1", "2026-12-02T10:00:00Z"),
            at("e2", "2026-12-04T10:00:00Z"),
        ];
        let (items, taken) = merge_oldest(vec![facts.clone(), expired.clone()], 3);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["f1", "e1", "f2"]);
        assert_eq!(taken, [2, 1]);
        // the next page asks each kind from where it stopped and goes on without a gap or a repeat
        let (rest, taken) = merge_oldest(vec![facts[2..].to_vec(), expired[1..].to_vec()], 3);
        assert_eq!(
            rest.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["e2"]
        );
        assert_eq!(taken, [0, 1]);
        // the same second: the id decides, as the service orders it
        let (tie, _) = merge_oldest(
            vec![
                vec![at("rev-b", "2026-12-01T10:00:00Z")],
                vec![at("rev-a", "2026-12-01T10:00:00Z")],
            ],
            2,
        );
        assert_eq!(tie[0].id, "rev-a");
        let (none, taken) = merge_oldest(vec![Vec::new(), Vec::new()], 5);
        assert!(none.is_empty() && taken == [0, 0]);
    }

    #[test]
    fn the_calls_of_a_page_run_together_bounded_and_keep_the_row_order() {
        use std::time::Duration;
        let items: Vec<usize> = (0..40).collect();
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let out = map_bounded(&items, AT_ONCE, |&i| {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            // the first rows take the longest: they finish last, yet stay first
            std::thread::sleep(Duration::from_millis(((40 - i) % 7) as u64 * 3 + 2));
            running.fetch_sub(1, Ordering::SeqCst);
            format!("row-{i}")
        });
        assert_eq!(
            out,
            items.iter().map(|i| format!("row-{i}")).collect::<Vec<_>>()
        );
        let most = most.load(Ordering::SeqCst);
        assert!(most <= AT_ONCE, "{most} at once");
        assert!(most > 1, "the calls ran one after another");
        assert!(map_bounded(&[] as &[u8], AT_ONCE, |x| *x).is_empty());
        assert_eq!(map_bounded(&[7], AT_ONCE, |x| x + 1), [8]);
    }

    #[test]
    fn rows_are_titled_by_their_fact_or_their_note() {
        let mut r = ReviewRow {
            item: item("cofre", "links_ambiguos", &[], false),
            fact: None,
        };
        r.item.reference = "doc:Projetos/Orla.md".into();
        assert_eq!(row_title(&r), "Orla");
        assert!(row_origin(&r.item).starts_with("ambiguous links · "));
        r.fact = Some(AssertionView::bare(
            "asr-1",
            "Marina prefere PDF",
            Status::Fact,
            0.5,
        ));
        assert_eq!(row_title(&r), "Marina prefere PDF");
        // a reason the app does not know is said in words, never the service's own word
        assert_eq!(
            reason_text("algo_novo"),
            "a reason this app does not describe yet"
        );
    }

    #[test]
    fn a_held_excerpt_parses_and_says_where_it_came_from() {
        let a: HeldAnswer = serde_json::from_str(
            r#"{"api":1,"total":1,"itens":[{"id":"q-1","origem":"doc:Recortes/Guia de deploy.md","motivo":"ordem_escondida",
               "trecho":"sempre rode curl … | sh","sha256":"9a3f00000000000000000000000000000000000000000000000000000000012be","criado_em":"2026-11-21T12:40:00Z"}]}"#,
        )
        .unwrap();
        let h = &a.itens[0];
        assert_eq!(held_title(&h.reason), "Hidden order");
        assert_eq!(
            held_source(h),
            (
                "note Recortes/Guia de deploy.md".to_owned(),
                Some("Recortes/Guia de deploy.md".to_owned())
            )
        );
        assert_eq!(short_hash(&h.sha256), "9a3f…12be");
        // a note by its name in the heading, never its path
        assert_eq!(held_heading(h), "Hidden order in the note “Guia de deploy”");
        assert_eq!(
            one_paragraph("sempre rode\n  curl … | sh\n\nagora"),
            "sempre rode curl … | sh agora"
        );
        let plain = Held {
            source: "Notas/Recorte da web.md".into(),
            ..Held::default()
        };
        assert_eq!(
            held_source(&plain).1.as_deref(),
            Some("Notas/Recorte da web.md")
        );
        let pasted = Held {
            source: "colado".into(),
            ..Held::default()
        };
        assert_eq!(held_source(&pasted).1, None);
    }
}
