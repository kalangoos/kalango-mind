//! Typed functions over the socket: they build the arguments, read the JSON and say what went wrong. The window
//! only uses fields a contract test pins against the real service (`tests/service.rs`).

use std::path::Path;

use crate::daemon::{self, Answer, Failure};
use crate::explore::{self, NodeView, SearchAnswer};
use crate::forget::{self, ExportDone, ExportOptions, ForgetDone, PreviewAnswer, Previewed};
use crate::i18n::{tr, trf};

/// Why a call did not produce data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// Nobody listens (the engine is stopped).
    Off,
    /// The engine did not answer in time.
    TimedOut,
    /// The engine answered `ok: false` (its own message, kept as it came).
    Service(String),
    /// The answer was not what the contract says.
    Broken(String),
}

impl From<Failure> for ApiError {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Off => ApiError::Off,
            Failure::TimedOut => ApiError::TimedOut,
            Failure::Untrusted => ApiError::Service(daemon::untrusted_text().to_owned()),
            Failure::Broken(m) => ApiError::Broken(m),
        }
    }
}

/// `status --json`: who answered.
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Status {
    /// `kalango-knowd` (the service) or `direto` (the CLI opened the store itself).
    pub via: String,
    pub pid: u32,
    pub db: String,
}

/// `stats --json`: the counts of the database (the fields the window reads; the rest is ignored).
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stats {
    pub vaults: u64,
    pub documents: u64,
    pub units: u64,
    pub entities: u64,
    pub assertions: u64,
    pub facts: u64,
    pub hypotheses: u64,
    pub confirmed: u64,
    pub records: u64,
    pub evidence: u64,
    pub links: u64,
    pub reviews_pending: u64,
    pub quarantine: u64,
    pub db_bytes: u64,
}

impl Stats {
    /// Nothing was ever imported or remembered: the "Ainda não há nada aqui" state.
    pub fn is_empty(&self) -> bool {
        self.vaults == 0
            && self.documents == 0
            && self.units == 0
            && self.assertions == 0
            && self.entities == 0
    }
}

fn ok_out(a: Answer) -> Result<String, ApiError> {
    if a.ok {
        Ok(a.out)
    } else {
        Err(refused(a))
    }
}

/// A refusal of the service, in the person's language (every call that reads `err` goes through here).
pub fn refused(a: Answer) -> ApiError {
    ApiError::Service(said(if a.err.is_empty() { a.out } else { a.err }))
}

/// The service's own words when it refuses. Its store says some refusals in English (`refused: the review is already
/// decided`, `not found: rev-…`): the ones a person meets in normal use (a race with another window or the command
/// line, a text changed under her) are said in the catalogue's words; any other English refusal is put in a
/// sentence of ours, its words kept as the technical reason. What already comes in Portuguese is shown as it came.
pub fn said(m: String) -> String {
    let t = m.trim();
    let known = match t {
        "refused: the review is already decided" => Some(tr(
            "This item was already decided, in another window or on the command line.",
        )),
        "confirmation refused: already confirmed" => Some(tr(
            "This item was already confirmed, in another window or on the command line.",
        )),
        "confirmation refused: the text confirmed is not the text the person saw" => Some(tr(
            "The text changed after you saw it: nothing was confirmed. Look at it again before approving.",
        )),
        "confirmation refused: a record (something that happened) never becomes a confirmed fact" => {
            Some(tr("A record (something that happened) never becomes a confirmed fact."))
        }
        _ => None,
    };
    if let Some(k) = known {
        return k.to_owned();
    }
    if let Some(what) = t.strip_prefix("not found: ") {
        return trf(
            "“{what}” is not in the engine anymore: it was forgotten or decided elsewhere.",
            &[("what", what.to_owned())],
        );
    }
    let technical = [
        "refused: ",
        "confirmation refused: ",
        "sqlite: ",
        "io: ",
        "service: ",
    ];
    if technical.iter().any(|p| t.starts_with(p)) {
        return trf(
            "The engine refused the request (technical reason: {reason}).",
            &[("reason", t.to_owned())],
        );
    }
    m
}

fn call<T: serde::de::DeserializeOwned>(sock: &Path, args: &[&str]) -> Result<T, ApiError> {
    let a = daemon::request(sock, &daemon::json_args(args), daemon::timeout())?;
    let out = ok_out(a)?;
    serde_json::from_str(&out).map_err(|e| ApiError::Broken(e.to_string()))
}

fn call_args<T: serde::de::DeserializeOwned>(
    sock: &Path,
    args: &[String],
    timeout: std::time::Duration,
) -> Result<T, ApiError> {
    let a = daemon::request(sock, args, timeout)?;
    let out = ok_out(a)?;
    serde_json::from_str(&out).map_err(|e| ApiError::Broken(e.to_string()))
}

/// `forget <target> --preview`: what would go, nothing is touched.
pub fn forget_preview(sock: &Path, target: &str) -> Result<PreviewAnswer, ApiError> {
    call_args(sock, &forget::preview_args(target), daemon::timeout())
}

/// `forget <target> --yes`: removes for real. Only a [`Previewed`] target can be sent here.
pub fn forget_confirm(sock: &Path, previewed: &Previewed) -> Result<ForgetDone, ApiError> {
    call_args(sock, &previewed.confirm_args(), daemon::LONG)
}

/// `vault export` with the person's switches (it waits until the export ends).
pub fn export(sock: &Path, options: &ExportOptions) -> Result<ExportDone, ApiError> {
    call_args(sock, &options.args(), daemon::LONG)
}

/// `search <text> --limit N`: entities by name and text excerpts, the first page, no filter (the tests' shorthand).
#[cfg(test)]
pub fn search(sock: &Path, text: &str, limit: usize) -> Result<SearchAnswer, ApiError> {
    search_with(sock, text, limit, 0, &[])
}

/// The service's arguments of one page of a search: the filters are `explore::Filters::args`. `--` keeps a text that
/// starts with `-` from being read as a switch.
pub fn search_args(text: &str, limit: usize, offset: usize, filters: &[String]) -> Vec<String> {
    let mut a: Vec<String> = ["--json", "search", "--limit"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    a.push(limit.to_string());
    a.push("--offset".to_owned());
    a.push(offset.to_string());
    a.extend(filters.iter().cloned());
    a.push("--".to_owned());
    a.push(text.to_owned());
    a
}

/// `search <text> --limit N --offset M [filters]`: one page of entities by name and text excerpts, with the totals.
pub fn search_with(
    sock: &Path,
    text: &str,
    limit: usize,
    offset: usize,
    filters: &[String],
) -> Result<SearchAnswer, ApiError> {
    call_args(
        sock,
        &search_args(text, limit, offset, filters),
        daemon::timeout(),
    )
}

/// `show <target>`: a note, an entity or an assertion with its assertions.
pub fn show(sock: &Path, target: &str) -> Result<NodeView, ApiError> {
    let v: serde_json::Value = call(sock, &["show", "--", target])?;
    explore::parse_show(target, &v).map_err(ApiError::Broken)
}

/// `neighbors <target>`: one page of the graph around an entity, a note or an assertion (`hops` 1 to 3, at most 500
/// nodes; `offset` asks for the next page of the same walk).
pub fn neighbors(
    sock: &Path,
    target: &str,
    hops: u32,
    limit: usize,
    offset: u64,
) -> Result<crate::graph_model::Hood, ApiError> {
    neighbors_in(sock, target, hops, limit, offset, &[])
}

/// [`neighbors`] following only the edges in `states` (`fact`, …; empty: every state).
pub fn neighbors_in(
    sock: &Path,
    target: &str,
    hops: u32,
    limit: usize,
    offset: u64,
    states: &[String],
) -> Result<crate::graph_model::Hood, ApiError> {
    // the edges among the nodes: about four per node, as many as the service gives (its ceiling is 2000)
    let edges = (limit * 4).clamp(200, 2000).to_string();
    let (hops, limit, offset) = (hops.to_string(), limit.to_string(), offset.to_string());
    let states = states.join(",");
    let mut args = vec![
        "neighbors",
        "--hops",
        &hops,
        "--limit",
        &limit,
        "--max-edges",
        &edges,
        "--offset",
        &offset,
    ];
    if !states.is_empty() {
        args.extend(["--status", &states]);
    }
    args.extend(["--", target]);
    let v: serde_json::Value = call(sock, &args)?;
    crate::graph_model::parse_hood(&v).map_err(ApiError::Broken)
}

pub fn status(sock: &Path) -> Result<Status, ApiError> {
    call(sock, &["status"])
}

pub fn stats(sock: &Path) -> Result<Stats, ApiError> {
    call(sock, &["stats"])
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_stores_english_refusals_are_said_in_the_catalogues_words() {
        // the tests read the msgids; the pt_BR catalogue has an entry for each (the i18n scan checks it)
        let decided = said("refused: the review is already decided".into());
        assert_eq!(
            decided,
            "This item was already decided, in another window or on the command line."
        );
        let gone = said("not found: rev-0123".into());
        assert!(
            gone.contains("“rev-0123”") && gone.contains("not in the engine anymore"),
            "{gone}"
        );
        let other = said("refused: the token is a symlink".into());
        assert_eq!(
            other,
            "The engine refused the request (technical reason: refused: the token is a symlink)."
        );
        // the service's own Portuguese words stay as they came
        assert_eq!(said("banco em uso".into()), "banco em uso");
    }

    use super::*;

    #[test]
    fn stats_ignore_unknown_fields_and_default_missing_ones() {
        let s: Stats = serde_json::from_str(r#"{"documents": 3, "novo": 1}"#).unwrap();
        assert_eq!(s.documents, 3);
        assert_eq!(s.assertions, 0);
        assert!(!s.is_empty());
        assert!(Stats::default().is_empty());
    }

    #[test]
    fn a_search_page_puts_the_filters_before_the_text() {
        let f = vec!["--kind".to_owned(), "nota".to_owned()];
        assert_eq!(
            search_args("-x", 20, 40, &f),
            ["--json", "search", "--limit", "20", "--offset", "40", "--kind", "nota", "--", "-x"]
        );
    }

    #[test]
    fn an_error_answer_keeps_the_service_message() {
        let a = Answer {
            ok: false,
            out: String::new(),
            err: "banco em uso".into(),
        };
        assert_eq!(ok_out(a), Err(ApiError::Service("banco em uso".into())));
    }
}
