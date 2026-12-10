//! "Esquecer e exportar": the pure part. What the person typed becomes a target, the service's preview becomes the
//! cascade rows, the answer of `forget --yes` becomes a sentence, and the export options become the arguments of
//! `vault export`. No GTK here, so every rule is tested without a window.
//!
//! Forgetting is irreversible and only a click of the person does it: [`Previewed`] is the only way to build the
//! arguments of `forget --yes` ([`Previewed::confirm_args`]), and it can only be built from the service's own
//! preview answer, so no code path forgets something that was not shown first.

use crate::api::ApiError;
use crate::i18n::{tr, trf};

/// The four tabs of the screen, in the design's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// A note, an entity or an assertion (what `forget` takes today).
    Item,
    Source,
    Person,
    Everything,
}

impl Scope {
    pub const ALL: [Scope; 4] = [Scope::Item, Scope::Source, Scope::Person, Scope::Everything];

    pub fn title(self) -> &'static str {
        match self {
            Scope::Item => tr("One item"),
            Scope::Source => tr("One source"),
            Scope::Person => tr("One person"),
            Scope::Everything => tr("Everything"),
        }
    }

    /// Whether the service can do it. The others say so plainly instead of pretending.
    pub fn available(self) -> bool {
        self == Scope::Item
    }

    /// What the unavailable tabs say (the engine has no such target yet).
    pub fn unavailable_text(self) -> Option<&'static str> {
        match self {
            Scope::Item => None,
            Scope::Source => Some(tr(
                "The engine cannot forget a whole source yet. Forget its notes one at a time under “One item”.",
            )),
            Scope::Person => Some(tr(
                "The engine cannot forget a person by name yet. To forget what it keeps about someone, open them in the Explorer and use “Forget…”.",
            )),
            Scope::Everything => Some(tr(
                "The engine cannot forget everything in one go yet. Forget notes and entities one at a time under “One item”.",
            )),
        }
    }
}

/// What the typed target looks like (the service decides if it exists).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Entity,
    Assertion,
    Quarantine,
    Note,
}

impl TargetKind {
    pub fn of(target: &str) -> TargetKind {
        if target.starts_with("ent-") {
            TargetKind::Entity
        } else if target.starts_with("asr-") {
            TargetKind::Assertion
        } else if target.starts_with("qua-") {
            TargetKind::Quarantine
        } else {
            TargetKind::Note
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TargetKind::Entity => tr("Entity"),
            TargetKind::Assertion => tr("Assertion"),
            TargetKind::Quarantine => tr("Quarantined excerpt"),
            TargetKind::Note => tr("Note"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            TargetKind::Entity => "brain",
            TargetKind::Assertion => "check",
            TargetKind::Quarantine => "alert",
            TargetKind::Note => "doc",
        }
    }
}

/// Why a typed target is not sent to the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetProblem {
    Empty,
    /// Starts with `-`: the service would read it as an option.
    LooksLikeAnOption,
}

impl TargetProblem {
    pub fn text(self) -> &'static str {
        match self {
            TargetProblem::Empty => {
                tr("Type the path of a note, or open an item in the Explorer and use “Forget…”.")
            }
            TargetProblem::LooksLikeAnOption => tr("A target cannot start with “-”."),
        }
    }
}

/// The target of the forget field. `picked` is a target handed over by another screen with the name the field
/// shows for it: while the field still reads that name, the target is the handed-over one (an id the person never
/// sees); anything else is read as typed.
pub fn field_target(text: &str, picked: Option<(&str, &str)>) -> Result<String, TargetProblem> {
    match picked {
        Some((target, name)) if !name.is_empty() && text == name => Ok(target.to_owned()),
        _ => normalize_target(text),
    }
}

/// How the target card names a target: the name it was handed over with, or what the person typed (a note's path,
/// shown as typed). The second value says it is typed text (drawn in monospace).
pub fn shown_target(target: &str, picked: Option<(&str, &str)>) -> (String, bool) {
    match picked {
        Some((t, name)) if t == target && !name.is_empty() => (name.to_owned(), false),
        _ => (target.to_owned(), true),
    }
}

/// The text of the field as a target: spaces and a pair of quotes around a pasted path go away.
pub fn normalize_target(input: &str) -> Result<String, TargetProblem> {
    let mut t = input.trim();
    for q in ['"', '\''] {
        if t.len() >= 2 && t.starts_with(q) && t.ends_with(q) {
            t = t[1..t.len() - 1].trim();
        }
    }
    if t.is_empty() {
        Err(TargetProblem::Empty)
    } else if t.starts_with('-') {
        Err(TargetProblem::LooksLikeAnOption)
    } else {
        Ok(t.to_owned())
    }
}

/// The kinds of node a cascade can hold, in the order the screen lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Entity,
    Assertion,
    Evidence,
    Unit,
    Quarantine,
}

impl NodeKind {
    const ORDER: [NodeKind; 6] = [
        NodeKind::Entity,
        NodeKind::Assertion,
        NodeKind::Evidence,
        NodeKind::Unit,
        NodeKind::Document,
        NodeKind::Quarantine,
    ];

    fn from_key(k: &str) -> Option<NodeKind> {
        Some(match k {
            "document" => NodeKind::Document,
            "entity" => NodeKind::Entity,
            "assertion" => NodeKind::Assertion,
            "evidence" => NodeKind::Evidence,
            "unit" => NodeKind::Unit,
            "quarantine" => NodeKind::Quarantine,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            NodeKind::Document => tr("Notes"),
            NodeKind::Entity => tr("Entities"),
            NodeKind::Assertion => tr("Assertions"),
            NodeKind::Evidence => tr("Evidence"),
            NodeKind::Unit => tr("Text excerpts"),
            NodeKind::Quarantine => tr("Quarantined excerpts"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            NodeKind::Document => tr("indexed notes"),
            NodeKind::Entity => tr("people, projects, places"),
            NodeKind::Assertion => tr("facts, hypotheses and records"),
            NodeKind::Evidence => tr("where each assertion came from"),
            NodeKind::Unit => tr("indexed text"),
            NodeKind::Quarantine => tr("held for your review"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            NodeKind::Document => "doc",
            NodeKind::Entity => "brain",
            NodeKind::Assertion => "check",
            NodeKind::Evidence => "eye",
            NodeKind::Unit => "database",
            NodeKind::Quarantine => "alert",
        }
    }
}

/// One line of the cascade: how many nodes of a kind go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CascadeRow {
    pub kind: NodeKind,
    pub count: usize,
}

/// The `itens` of `forget --preview` (`"assertion:asr-…"`) as rows: one per kind that has something, in a fixed
/// order. Kinds this version does not know are not invented; they only count in [`Cascade::unknown`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cascade {
    pub rows: Vec<CascadeRow>,
    pub unknown: usize,
}

impl Cascade {
    pub fn from_items(items: &[String]) -> Cascade {
        let mut counts = [0usize; 6];
        let mut unknown = 0;
        for item in items {
            let kind = item
                .split_once(':')
                .and_then(|(k, _)| NodeKind::from_key(k));
            match kind {
                Some(k) => counts[NodeKind::ORDER.iter().position(|o| *o == k).unwrap_or(0)] += 1,
                None => unknown += 1,
            }
        }
        let rows = NodeKind::ORDER
            .iter()
            .zip(counts)
            .filter(|(_, n)| *n > 0)
            .map(|(k, n)| CascadeRow { kind: *k, count: n })
            .collect();
        Cascade { rows, unknown }
    }

    pub fn total(&self) -> usize {
        self.rows.iter().map(|r| r.count).sum::<usize>() + self.unknown
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

/// What `forget --preview --json` says.
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PreviewAnswer {
    pub resumo: String,
    pub itens: Vec<String>,
}

/// A target the service has shown the cascade of. The only door to `forget --yes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Previewed {
    target: String,
    pub cascade: Cascade,
}

impl Previewed {
    pub fn new(target: String, answer: &PreviewAnswer) -> Previewed {
        Previewed {
            cascade: Cascade::from_items(&answer.itens),
            target,
        }
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    /// The arguments of the destructive call. Built only here, and only the person's click asks for it.
    pub fn confirm_args(&self) -> Vec<String> {
        vec![
            "--json".into(),
            "forget".into(),
            self.target.clone(),
            "--yes".into(),
        ]
    }
}

/// The arguments of the preview.
pub fn preview_args(target: &str) -> Vec<String> {
    vec![
        "--json".into(),
        "forget".into(),
        target.to_owned(),
        "--preview".into(),
    ]
}

/// What `forget --yes --json` says (the fields the screen reads).
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ForgetDone {
    pub database: Removed,
    pub files_removed: Vec<String>,
    pub files_kept: Vec<String>,
    pub files_rewritten: Vec<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Removed {
    pub documents: usize,
    pub entities: usize,
    pub assertions: usize,
    pub evidence: usize,
    pub units: usize,
    pub recomputed: usize,
    pub tombstones: usize,
    pub cleanup_pending: bool,
}

impl ForgetDone {
    /// "2 afirmações, 9 evidências…": only what was really removed, nothing at zero.
    pub fn removed_text(&self) -> String {
        let d = &self.database;
        let mut parts = Vec::new();
        for (n, one, many) in [
            (d.documents, tr("1 note"), tr("{n} notes")),
            (d.entities, tr("1 entity"), tr("{n} entities")),
            (d.assertions, tr("1 assertion"), tr("{n} assertions")),
            (
                d.evidence,
                tr("1 piece of evidence"),
                tr("{n} pieces of evidence"),
            ),
            (d.units, tr("1 text excerpt"), tr("{n} text excerpts")),
        ] {
            match n {
                0 => {}
                1 => parts.push(one.to_owned()),
                _ => parts.push(many.replace("{n}", &n.to_string())),
            }
        }
        if parts.is_empty() {
            tr("Nothing was left to remove.").to_owned()
        } else {
            trf("{list} left the disk.", &[("list", join_pt(&parts))])
        }
    }

    /// The honest extras: the page cleanup that is still pending, the mirror notes left alone.
    pub fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.database.cleanup_pending {
            out.push(tr("The rows are deleted; the final cleanup of the database pages is still pending.").to_owned());
        }
        if !self.files_removed.is_empty() {
            out.push(trf(
                "{n} generated notes were removed from the vault.",
                &[("n", self.files_removed.len().to_string())],
            ));
        }
        if !self.files_kept.is_empty() {
            out.push(trf(
                "{n} generated notes you edited were kept: they are yours now.",
                &[("n", self.files_kept.len().to_string())],
            ));
        }
        out
    }
}

fn join_pt(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} {} {last}", init.join(", "), tr("and")),
    }
}

/// Where the "One item" flow is. The window draws exactly this and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Nothing asked yet (or the field changed after a preview).
    Idle,
    /// The preview was asked, the answer has not come.
    Previewing { target: String },
    /// The cascade is on the screen and waits for the person's click.
    Preview(Previewed),
    /// The person clicked: the service is deleting in one transaction.
    Confirming(Previewed),
    /// It is gone.
    Forgotten {
        previewed: Previewed,
        done: ForgetDone,
    },
    /// The service refused or could not answer; `target` lets the person look again.
    Failed { target: String, message: String },
}

/// What the person reads when a call did not produce data.
pub fn error_text(e: &ApiError) -> String {
    match e {
        ApiError::Off => tr("The engine is stopped. Start it and try again.").to_owned(),
        ApiError::TimedOut => tr("The engine took too long to answer.").to_owned(),
        ApiError::Service(m) => m.clone(),
        ApiError::Broken(_) => crate::explore::broken_text().to_owned(),
    }
}

/// The preview came back.
pub fn after_preview(target: &str, result: Result<PreviewAnswer, ApiError>) -> Phase {
    match result {
        Ok(a) => Phase::Preview(Previewed::new(target.to_owned(), &a)),
        Err(e) => Phase::Failed {
            target: target.to_owned(),
            message: error_text(&e),
        },
    }
}

/// The confirmed call came back. A failure never looks like success: nothing is shown as forgotten.
pub fn after_confirm(previewed: Previewed, result: Result<ForgetDone, ApiError>) -> Phase {
    match result {
        Ok(done) => Phase::Forgotten { previewed, done },
        Err(e) => Phase::Failed {
            target: previewed.target().to_owned(),
            message: error_text(&e),
        },
    }
}

/// "Esquecer de verdade" is offered only for a cascade that has something in it.
pub fn can_confirm(phase: &Phase) -> bool {
    matches!(phase, Phase::Preview(p) if !p.cascade.is_empty())
}

/// The two ways out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// Markdown notes in `Kalango/` of the default vault.
    Vault,
    /// A JSON file the person chooses (the service also refreshes `Kalango/`).
    Json,
}

/// What the export asks for. The default leaves out tainted and sensitive items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub include_tainted: bool,
    pub include_sensitive: bool,
    pub json_file: Option<std::path::PathBuf>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            format: ExportFormat::Vault,
            include_tainted: false,
            include_sensitive: false,
            json_file: None,
        }
    }
}

impl ExportOptions {
    /// JSON needs a file first; Markdown does not.
    pub fn ready(&self) -> bool {
        self.format == ExportFormat::Vault || self.json_file.is_some()
    }

    /// The arguments of `vault export` (the service's own flags).
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["--json".into(), "vault".into(), "export".into()];
        if self.format == ExportFormat::Json {
            if let Some(f) = &self.json_file {
                a.push("--json-file".into());
                a.push(f.to_string_lossy().into_owned());
            }
        }
        if self.include_tainted {
            a.push("--include-tainted".into());
        }
        if self.include_sensitive {
            a.push("--include-sensitive".into());
        }
        a
    }

    /// The warning under the switches, only when something risky is on.
    pub fn warning(&self) -> Option<&'static str> {
        match (self.include_tainted, self.include_sensitive) {
            (false, false) => None,
            (true, false) => Some(tr("Items with external content come along: they may carry instructions written by third parties.")),
            (false, true) => Some(tr("Sensitive items come along: the export will hold what you marked as private.")),
            (true, true) => Some(tr("Items with external content and sensitive items come along.")),
        }
    }
}

/// What `vault export --json` says (the fields the screen reads).
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ExportDone {
    pub written: Vec<String>,
    pub merged: Vec<String>,
    pub unchanged: usize,
    pub proposals: Vec<String>,
    pub deferred: Vec<(String, String)>,
    pub refused: Vec<(String, String)>,
    pub left_out_items: usize,
}

impl ExportDone {
    pub fn text(&self) -> String {
        trf(
            "Notes written: {written} · merged with your edits: {merged} · proposals in the review queue: {proposals} · items left out (external content or sensitive): {left}.",
            &[
                ("written", self.written.len().to_string()),
                ("merged", self.merged.len().to_string()),
                ("proposals", self.proposals.len().to_string()),
                ("left", self.left_out_items.to_string()),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_handed_over_target_is_shown_by_its_name_never_by_its_id() {
        let picked = Some(("ent-d2a0c7afc7e84298", "Tiago Ramos"));
        assert_eq!(
            super::field_target("Tiago Ramos", picked),
            Ok("ent-d2a0c7afc7e84298".to_owned())
        );
        let (shown, typed) = super::shown_target("ent-d2a0c7afc7e84298", picked);
        assert_eq!((shown.as_str(), typed), ("Tiago Ramos", false));
        assert!(!shown.contains("ent-"));
        // typing something else lets go of it: the text is the target, shown as typed
        assert_eq!(
            super::field_target("Mapas/Mapa de projetos.md", picked),
            Ok("Mapas/Mapa de projetos.md".to_owned())
        );
        assert_eq!(
            super::shown_target("Mapas/Mapa de projetos.md", picked),
            ("Mapas/Mapa de projetos.md".to_owned(), true)
        );
        assert_eq!(
            super::field_target("", None),
            Err(super::TargetProblem::Empty)
        );
    }

    use super::*;

    fn items(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn only_one_item_is_available_and_the_others_say_why() {
        assert!(Scope::Item.available());
        assert!(Scope::Item.unavailable_text().is_none());
        for s in [Scope::Source, Scope::Person, Scope::Everything] {
            assert!(!s.available());
            assert!(s.unavailable_text().is_some_and(|t| !t.is_empty()));
        }
    }

    #[test]
    fn a_typed_target_is_cleaned_and_never_an_option() {
        assert_eq!(normalize_target("  ent-123 "), Ok("ent-123".into()));
        assert_eq!(
            normalize_target("\"Pessoas/Ana Tavares.md\""),
            Ok("Pessoas/Ana Tavares.md".into())
        );
        assert_eq!(normalize_target("   "), Err(TargetProblem::Empty));
        assert_eq!(
            normalize_target("--yes"),
            Err(TargetProblem::LooksLikeAnOption)
        );
        assert_eq!(normalize_target("\"\""), Err(TargetProblem::Empty));
    }

    #[test]
    fn the_target_kind_follows_the_prefix() {
        assert_eq!(TargetKind::of("ent-1"), TargetKind::Entity);
        assert_eq!(TargetKind::of("asr-1"), TargetKind::Assertion);
        assert_eq!(TargetKind::of("qua-1"), TargetKind::Quarantine);
        assert_eq!(TargetKind::of("Notas/a.md"), TargetKind::Note);
    }

    #[test]
    fn the_cascade_counts_by_kind_in_a_fixed_order_and_drops_empty_kinds() {
        let c = Cascade::from_items(&items(&[
            "document:3",
            "entity:ent-1",
            "assertion:asr-1",
            "assertion:asr-2",
            "unit:9",
            "evidence:evi-1",
        ]));
        let got: Vec<(NodeKind, usize)> = c.rows.iter().map(|r| (r.kind, r.count)).collect();
        assert_eq!(
            got,
            vec![
                (NodeKind::Entity, 1),
                (NodeKind::Assertion, 2),
                (NodeKind::Evidence, 1),
                (NodeKind::Unit, 1),
                (NodeKind::Document, 1),
            ]
        );
        assert_eq!(c.total(), 6);
        assert!(!c.is_empty());
    }

    #[test]
    fn an_unknown_kind_is_counted_not_invented() {
        let c = Cascade::from_items(&items(&["gizmo:1", "sem-dois-pontos"]));
        assert!(c.rows.is_empty());
        assert_eq!(c.unknown, 2);
        assert_eq!(c.total(), 2);
    }

    #[test]
    fn an_empty_preview_is_an_empty_cascade() {
        assert!(Cascade::from_items(&[]).is_empty());
    }

    #[test]
    fn the_destructive_call_is_built_only_from_a_preview() {
        let ans = PreviewAnswer {
            resumo: String::new(),
            itens: items(&["entity:ent-1", "assertion:asr-1"]),
        };
        let p = Previewed::new("ent-1".into(), &ans);
        assert_eq!(p.confirm_args(), ["--json", "forget", "ent-1", "--yes"]);
        assert_eq!(
            preview_args("ent-1"),
            ["--json", "forget", "ent-1", "--preview"]
        );
        assert!(!preview_args("ent-1").contains(&"--yes".to_owned()));
        assert_eq!(p.cascade.total(), 2);
    }

    #[test]
    fn the_preview_answer_reads_the_service_json_and_ignores_the_rest() {
        let a: PreviewAnswer =
            serde_json::from_str(r#"{"resumo":"x","itens":["entity:ent-1"],"extra":1}"#).unwrap();
        assert_eq!(a.itens, ["entity:ent-1"]);
    }

    #[test]
    fn the_forgotten_sentence_lists_only_what_went() {
        let done = ForgetDone {
            database: Removed {
                assertions: 6,
                evidence: 1,
                units: 9,
                ..Removed::default()
            },
            ..ForgetDone::default()
        };
        assert_eq!(
            done.removed_text(),
            "6 assertions, 1 piece of evidence and 9 text excerpts left the disk."
        );
        assert_eq!(
            ForgetDone::default().removed_text(),
            "Nothing was left to remove."
        );
    }

    #[test]
    fn the_extras_are_honest_about_pending_cleanup_and_kept_notes() {
        let mut done = ForgetDone::default();
        assert!(done.notes().is_empty());
        done.database.cleanup_pending = true;
        done.files_kept = vec!["Kalango/x.md".into()];
        done.files_removed = vec!["Kalango/y.md".into(), "Kalango/z.md".into()];
        assert_eq!(done.notes().len(), 3);
    }

    #[test]
    fn the_default_export_leaves_out_tainted_and_sensitive_items() {
        let o = ExportOptions::default();
        assert_eq!(o.args(), ["--json", "vault", "export"]);
        assert!(o.ready());
        assert!(o.warning().is_none());
    }

    #[test]
    fn the_export_uses_the_service_flags() {
        let o = ExportOptions {
            format: ExportFormat::Json,
            include_tainted: true,
            include_sensitive: true,
            json_file: Some("/tmp/x/out.json".into()),
        };
        assert_eq!(
            o.args(),
            [
                "--json",
                "vault",
                "export",
                "--json-file",
                "/tmp/x/out.json",
                "--include-tainted",
                "--include-sensitive"
            ]
        );
        assert!(o.warning().is_some());
    }

    #[test]
    fn json_export_waits_for_a_file_and_markdown_ignores_a_stale_one() {
        let mut o = ExportOptions {
            format: ExportFormat::Json,
            ..ExportOptions::default()
        };
        assert!(!o.ready());
        o.json_file = Some("/tmp/a.json".into());
        assert!(o.ready());
        o.format = ExportFormat::Vault;
        assert!(!o.args().contains(&"--json-file".to_owned()));
    }

    #[test]
    fn the_export_answer_is_summarised_from_the_real_fields() {
        let d: ExportDone = serde_json::from_str(
            r#"{"written":["a","b"],"merged":[],"unchanged":3,"proposals":["p"],"deferred":[],"refused":[],"left_out_items":4}"#,
        )
        .unwrap();
        assert_eq!(
            d.text(),
            "Notes written: 2 · merged with your edits: 0 · proposals in the review queue: 1 · items left out (external content or sensitive): 4."
        );
    }

    #[test]
    fn confirm_is_offered_only_for_a_preview_with_something_in_it() {
        let full = PreviewAnswer {
            resumo: String::new(),
            itens: items(&["entity:ent-1"]),
        };
        let empty = PreviewAnswer::default();
        assert!(can_confirm(&after_preview("ent-1", Ok(full))));
        assert!(!can_confirm(&after_preview("ent-1", Ok(empty))));
        assert!(!can_confirm(&Phase::Idle));
        assert!(!can_confirm(&after_preview("x", Err(ApiError::Off))));
    }

    #[test]
    fn a_failed_confirm_is_a_failure_never_a_forgotten() {
        let ans = PreviewAnswer {
            resumo: String::new(),
            itens: items(&["entity:ent-1"]),
        };
        let p = Previewed::new("ent-1".into(), &ans);
        match after_confirm(p.clone(), Err(ApiError::Service("banco em uso".into()))) {
            Phase::Failed { target, message } => {
                assert_eq!(target, "ent-1");
                assert_eq!(message, "banco em uso");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            after_confirm(p, Ok(ForgetDone::default())),
            Phase::Forgotten { .. }
        ));
    }

    #[test]
    fn every_api_error_has_a_sentence() {
        assert!(!error_text(&ApiError::Off).is_empty());
        assert!(!error_text(&ApiError::TimedOut).is_empty());
        assert_eq!(
            error_text(&ApiError::Broken("broken pipe".into())),
            crate::explore::broken_text()
        );
    }
}
