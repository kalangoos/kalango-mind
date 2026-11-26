//! Epistemic state (docs/PLANO.md §6.2): record, fact, hypothesis and confirmed never mix.
//!
//! ```text
//!  producers (vault import, extraction, reflection, the system)
//!      │ create only `Unconfirmed` = Record | Fact | Hypothesis
//!      ▼
//!  Fact / Hypothesis ──Approval::apply(PersonAction)──► Confirmation ──store.confirm──► status = confirmed
//!  Record ──────────── never confirmed (an action the agent ran is a record, not a fact about the world)
//! ```
//!
//! **Invariant**: a `confirmed` assertion exists only if a [`PersonAction`] (the person's click in the review queue
//! or her own typed "lembre que…") went through [`Approval::apply`]. It is enforced by the types, as Kalango Train's
//! `PersonApproval`/`Item<Approved>`:
//!
//! - producers receive [`Unconfirmed`], which has no `Confirmed` variant;
//! - [`Confirmation`] has private fields and no public constructor: [`Approval::apply`] is the only way to get one;
//! - [`PersonAction`] does not implement `Default`, `Clone` nor `Deserialize`: one action confirms one item, and it
//!   cannot be read from a file, a note or a model output;
//! - reading a `confirmed` row back revalidates the stored proof ([`ApprovalProof::revalidate`]), mirrored by SQL
//!   `CHECK`s in `know-store`.
//!
//! Honest limit: the types guarantee the *path*, not that whoever calls [`PersonAction::approve_in_queue`] is a
//! person; that call must exist only in the app's click handler and in the interactive CLI (which checks a TTY).
//!
//! ```
//! use know_core::epistemic::*;
//! let _: serde_json::Value = serde_json::from_str("{}").unwrap();
//! let a = PersonAction::approve_in_queue("x", 0, ActionOrigin::Ui).unwrap();
//! let _ = Approval::new(a, "t");
//! ```
//!
//! What does not compile (tested as doctests):
//!
//! ```compile_fail
//! use know_core::epistemic::*;
//! // Producers cannot ask for `Confirmed`.
//! let _ = Unconfirmed::Confirmed;
//! ```
//!
//! ```compile_fail
//! use know_core::epistemic::*;
//! // A Confirmation cannot be built outside this module.
//! fn f(p: ApprovalProof) -> Confirmation { Confirmation { assertion_id: "asr-1".into(), proof: p } }
//! ```
//!
//! ```compile_fail
//! use know_core::epistemic::*;
//! // There is no default person action.
//! let _ = PersonAction::default();
//! ```
//!
//! ```compile_fail
//! use know_core::epistemic::*;
//! // One action cannot confirm two items.
//! fn f(a: PersonAction) { let b = a.clone(); }
//! ```
//!
//! ```compile_fail
//! use know_core::epistemic::*;
//! // A person action cannot come from text (a note, a page, a model).
//! let _: PersonAction = serde_json::from_str("{}").unwrap();
//! ```
//!
//! ```compile_fail
//! use know_core::epistemic::*;
//! // PersonAction's fields are private.
//! let _ = PersonAction { by: "x".into(), at_ns: 0, origin: ActionOrigin::Ui, kind: ActionKind::ApprovedInQueue };
//! ```

use crate::provenance::{Provenance, Taint};
use crate::time::Nanos;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Status {
    /// That something happened (an episode, an action the agent ran).
    Record,
    /// What a source states, with direct evidence.
    Fact,
    /// What the model deduced.
    Hypothesis,
    /// What the person approved (only through [`Approval::apply`]).
    Confirmed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Fact => "fact",
            Self::Hypothesis => "hypothesis",
            Self::Confirmed => "confirmed",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "record" => Self::Record,
            "fact" => Self::Fact,
            "hypothesis" => Self::Hypothesis,
            "confirmed" => Self::Confirmed,
            _ => return None,
        })
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The only statuses a producer may create.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Unconfirmed {
    Record,
    Fact,
    Hypothesis,
}

impl From<Unconfirmed> for Status {
    fn from(u: Unconfirmed) -> Self {
        match u {
            Unconfirmed::Record => Status::Record,
            Unconfirmed::Fact => Status::Fact,
            Unconfirmed::Hypothesis => Status::Hypothesis,
        }
    }
}

/// What an assertion is about. Rules, preferences, procedures and lessons **direct agents** (§6.1).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AssertionKind {
    Fact,
    Link,
    Mention,
    Summary,
    Episode,
    Lesson,
    Rule,
    Preference,
    Procedure,
}

impl AssertionKind {
    pub const ALL: [AssertionKind; 9] = [
        Self::Fact,
        Self::Link,
        Self::Mention,
        Self::Summary,
        Self::Episode,
        Self::Lesson,
        Self::Rule,
        Self::Preference,
        Self::Procedure,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Link => "link",
            Self::Mention => "mention",
            Self::Summary => "summary",
            Self::Episode => "episode",
            Self::Lesson => "lesson",
            Self::Rule => "rule",
            Self::Preference => "preference",
            Self::Procedure => "procedure",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
    pub fn directs_agents(self) -> bool {
        matches!(
            self,
            Self::Rule | Self::Preference | Self::Procedure | Self::Lesson
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActionOrigin {
    /// A click in the app's review queue.
    Ui,
    /// The interactive CLI (stdin is a terminal).
    InteractiveCli,
}

impl ActionOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ui => "ui",
            Self::InteractiveCli => "interactive_cli",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "ui" => Self::Ui,
            "interactive_cli" => Self::InteractiveCli,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActionKind {
    /// The person approved an item in the review queue.
    ApprovedInQueue,
    /// The person typed "lembre que…" herself, with no external content in the request (§6.2 rule 4).
    ExplicitRemember,
}

impl ActionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::ApprovedInQueue => "approved_in_queue",
            Self::ExplicitRemember => "explicit_remember",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "approved_in_queue" => Self::ApprovedInQueue,
            "explicit_remember" => Self::ExplicitRemember,
            _ => return None,
        })
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfirmError {
    #[error("the approver cannot be empty")]
    EmptyApprover,
    #[error("the request has external content (paste, web…) or is not the person's own text: it goes to the review queue")]
    GoesToQueue,
    #[error("a record (something that happened) never becomes a confirmed fact")]
    RecordNeverConfirmed,
    #[error("already confirmed")]
    AlreadyConfirmed,
    #[error("the text confirmed is not the text the person saw")]
    NotWhatWasSeen,
    #[error("an item with external content (taint) cannot become a confirmed rule, preference, procedure or lesson")]
    TaintedDirective,
}

/// An explicit action of a person. No `Default`, `Clone`, `Deserialize`: built only by the two functions below.
#[derive(Debug)]
pub struct PersonAction {
    by: String,
    at_ns: Nanos,
    origin: ActionOrigin,
    kind: ActionKind,
}

impl PersonAction {
    /// Only for the code handling the person's click/interactive command in the review queue.
    pub fn approve_in_queue(
        by: &str,
        at_ns: Nanos,
        origin: ActionOrigin,
    ) -> Result<Self, ConfirmError> {
        Self::new(by, at_ns, origin, ActionKind::ApprovedInQueue)
    }

    /// "Lembre que…" **typed** by the person. The request's provenance must be `user` with no taint; pasted or
    /// dictated external content (`external:paste`, any taint) goes to the queue instead (decision of 2026-11-26).
    pub fn remember_typed(
        by: &str,
        at_ns: Nanos,
        origin: ActionOrigin,
        request_provenance: Provenance,
        request_taint: Taint,
    ) -> Result<Self, ConfirmError> {
        if request_provenance != Provenance::User || !request_taint.is_empty() {
            return Err(ConfirmError::GoesToQueue);
        }
        Self::new(by, at_ns, origin, ActionKind::ExplicitRemember)
    }

    fn new(
        by: &str,
        at_ns: Nanos,
        origin: ActionOrigin,
        kind: ActionKind,
    ) -> Result<Self, ConfirmError> {
        if by.trim().is_empty() {
            return Err(ConfirmError::EmptyApprover);
        }
        Ok(Self {
            by: by.to_owned(),
            at_ns,
            origin,
            kind,
        })
    }

    pub fn kind(&self) -> ActionKind {
        self.kind
    }
}

/// The assertion as the approval sees it (read from the store).
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub id: &'a str,
    pub status: Status,
    pub kind: AssertionKind,
    pub taint: Taint,
    pub text: &'a str,
}

/// A person's action bound to what she saw.
#[derive(Debug)]
pub struct Approval {
    action: PersonAction,
    seen_sha256: String,
}

impl Approval {
    /// `seen_text` is exactly the assertion text the screen showed her.
    pub fn new(action: PersonAction, seen_text: &str) -> Self {
        Self {
            action,
            seen_sha256: crate::sha256_hex(seen_text.as_bytes()),
        }
    }

    /// The only constructor of a [`Confirmation`].
    pub fn apply(self, c: &Candidate<'_>) -> Result<Confirmation, ConfirmError> {
        check_rules(c.status, c.kind, c.taint)?;
        if self.seen_sha256 != crate::sha256_hex(c.text.as_bytes()) {
            return Err(ConfirmError::NotWhatWasSeen);
        }
        let a = self.action;
        Ok(Confirmation {
            assertion_id: c.id.to_owned(),
            proof: ApprovalProof {
                by: a.by,
                at_ns: a.at_ns,
                origin: a.origin.as_str().to_owned(),
                kind: a.kind.as_str().to_owned(),
                seen_sha256: self.seen_sha256,
            },
        })
    }
}

fn check_rules(status: Status, kind: AssertionKind, taint: Taint) -> Result<(), ConfirmError> {
    match status {
        Status::Record => return Err(ConfirmError::RecordNeverConfirmed),
        Status::Confirmed => return Err(ConfirmError::AlreadyConfirmed),
        Status::Fact | Status::Hypothesis => {}
    }
    if kind == AssertionKind::Episode {
        return Err(ConfirmError::RecordNeverConfirmed);
    }
    if !taint.is_empty() && kind.directs_agents() {
        return Err(ConfirmError::TaintedDirective);
    }
    Ok(())
}

/// Proof that a person confirmed an item: what the store writes. Not constructible outside this module.
#[derive(Debug)]
pub struct Confirmation {
    assertion_id: String,
    proof: ApprovalProof,
}

impl Confirmation {
    pub fn assertion_id(&self) -> &str {
        &self.assertion_id
    }
    pub fn proof(&self) -> &ApprovalProof {
        &self.proof
    }
}

/// The stored proof (`assertions.approval_json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApprovalProof {
    by: String,
    at_ns: Nanos,
    origin: String,
    kind: String,
    seen_sha256: String,
}

#[derive(Deserialize)]
struct ProofRecord {
    by: String,
    at_ns: Nanos,
    origin: String,
    kind: String,
    seen_sha256: String,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RestoreError {
    #[error("confirmed row without an approval proof: {0}")]
    MissingProof(&'static str),
    #[error("approval proof is malformed: {0}")]
    BadProof(&'static str),
    #[error("approval proof breaks a rule: {0}")]
    RuleBroken(ConfirmError),
}

impl ApprovalProof {
    pub fn by(&self) -> &str {
        &self.by
    }
    pub fn at_ns(&self) -> Nanos {
        self.at_ns
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("proof serializes")
    }

    /// Revalidates a `confirmed` row read from the store: the proof must parse, name a person, match
    /// `approved_ns`, cover exactly the stored text, and not break the taint rule.
    pub fn revalidate(
        json: Option<&str>,
        approved_ns: Option<Nanos>,
        text: &str,
        kind: AssertionKind,
        taint: Taint,
    ) -> Result<ApprovalProof, RestoreError> {
        let json = json.ok_or(RestoreError::MissingProof("approval_json"))?;
        let approved_ns = approved_ns.ok_or(RestoreError::MissingProof("approved_ns"))?;
        let r: ProofRecord =
            serde_json::from_str(json).map_err(|_| RestoreError::BadProof("not a proof"))?;
        if r.by.trim().is_empty() {
            return Err(RestoreError::BadProof("empty approver"));
        }
        if r.at_ns != approved_ns {
            return Err(RestoreError::BadProof("approved_ns differs"));
        }
        if ActionOrigin::parse(&r.origin).is_none() || ActionKind::parse(&r.kind).is_none() {
            return Err(RestoreError::BadProof("unknown origin or kind"));
        }
        if r.seen_sha256 != crate::sha256_hex(text.as_bytes()) {
            return Err(RestoreError::RuleBroken(ConfirmError::NotWhatWasSeen));
        }
        // the status before approval was fact/hypothesis; check the taint and episode rules again
        check_rules(Status::Fact, kind, taint).map_err(RestoreError::RuleBroken)?;
        Ok(ApprovalProof {
            by: r.by,
            at_ns: r.at_ns,
            origin: r.origin,
            kind: r.kind,
            seen_sha256: r.seen_sha256,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provenance::ExternalKind;

    fn cand<'a>(status: Status, kind: AssertionKind, taint: Taint, text: &'a str) -> Candidate<'a> {
        Candidate {
            id: "asr-1",
            status,
            kind,
            taint,
            text,
        }
    }

    fn act() -> PersonAction {
        PersonAction::approve_in_queue("ana", 42, ActionOrigin::Ui).unwrap()
    }

    #[test]
    fn approval_confirms_fact_and_hypothesis() {
        for s in [Status::Fact, Status::Hypothesis] {
            let c = cand(s, AssertionKind::Fact, Taint::NONE, "Prazo 12/12");
            let conf = Approval::new(act(), "Prazo 12/12").apply(&c).unwrap();
            assert_eq!(conf.assertion_id(), "asr-1");
            let back = ApprovalProof::revalidate(
                Some(&conf.proof().to_json()),
                Some(42),
                "Prazo 12/12",
                AssertionKind::Fact,
                Taint::NONE,
            )
            .unwrap();
            assert_eq!(&back, conf.proof());
        }
    }

    #[test]
    fn rules_of_transition() {
        let web = Taint::of(ExternalKind::Web);
        let t = "x";
        let e = |c: Candidate<'_>| Approval::new(act(), t).apply(&c).unwrap_err();
        assert_eq!(
            e(cand(Status::Record, AssertionKind::Fact, Taint::NONE, t)),
            ConfirmError::RecordNeverConfirmed
        );
        assert_eq!(
            e(cand(Status::Fact, AssertionKind::Episode, Taint::NONE, t)),
            ConfirmError::RecordNeverConfirmed
        );
        assert_eq!(
            e(cand(Status::Confirmed, AssertionKind::Fact, Taint::NONE, t)),
            ConfirmError::AlreadyConfirmed
        );
        for k in AssertionKind::ALL
            .into_iter()
            .filter(|k| k.directs_agents())
        {
            assert_eq!(
                e(cand(Status::Fact, k, web, t)),
                ConfirmError::TaintedDirective
            );
        }
        // tainted facts may be confirmed, keeping the taint (rule 3)
        assert!(Approval::new(act(), t)
            .apply(&cand(Status::Fact, AssertionKind::Fact, web, t))
            .is_ok());
        // the person must have seen exactly this text
        assert_eq!(
            Approval::new(act(), "outro")
                .apply(&cand(Status::Fact, AssertionKind::Fact, Taint::NONE, t))
                .unwrap_err(),
            ConfirmError::NotWhatWasSeen
        );
    }

    #[test]
    fn remember_typed_only_for_own_untainted_text() {
        let ok = PersonAction::remember_typed(
            "ana",
            1,
            ActionOrigin::InteractiveCli,
            Provenance::User,
            Taint::NONE,
        );
        assert_eq!(ok.unwrap().kind(), ActionKind::ExplicitRemember);
        let paste = Taint::of(ExternalKind::Paste);
        assert_eq!(
            PersonAction::remember_typed("ana", 1, ActionOrigin::Ui, Provenance::User, paste)
                .unwrap_err(),
            ConfirmError::GoesToQueue
        );
        for p in [
            Provenance::External(ExternalKind::Paste),
            Provenance::Agent,
            Provenance::VaultOwn,
            Provenance::Unknown,
        ] {
            assert_eq!(
                PersonAction::remember_typed("ana", 1, ActionOrigin::Ui, p, Taint::NONE)
                    .unwrap_err(),
                ConfirmError::GoesToQueue
            );
        }
        assert_eq!(
            PersonAction::approve_in_queue("  ", 1, ActionOrigin::Ui).unwrap_err(),
            ConfirmError::EmptyApprover
        );
    }

    #[test]
    fn revalidate_rejects_forged_rows() {
        let good = Approval::new(act(), "t")
            .apply(&cand(Status::Fact, AssertionKind::Fact, Taint::NONE, "t"))
            .unwrap();
        let j = good.proof().to_json();
        let r =
            |json: Option<&str>, ns: Option<Nanos>, text: &str, k: AssertionKind, taint: Taint| {
                ApprovalProof::revalidate(json, ns, text, k, taint)
            };
        assert_eq!(
            r(None, Some(42), "t", AssertionKind::Fact, Taint::NONE),
            Err(RestoreError::MissingProof("approval_json"))
        );
        assert_eq!(
            r(Some(&j), None, "t", AssertionKind::Fact, Taint::NONE),
            Err(RestoreError::MissingProof("approved_ns"))
        );
        assert!(r(Some("{}"), Some(42), "t", AssertionKind::Fact, Taint::NONE).is_err());
        assert!(r(Some(&j), Some(43), "t", AssertionKind::Fact, Taint::NONE).is_err());
        // text changed after the approval
        assert!(r(Some(&j), Some(42), "t2", AssertionKind::Fact, Taint::NONE).is_err());
        // a proof copied onto a tainted rule
        assert!(r(
            Some(&j),
            Some(42),
            "t",
            AssertionKind::Rule,
            Taint::of(ExternalKind::Web)
        )
        .is_err());
        let forged = j.replace("\"by\":\"ana\"", "\"by\":\" \"");
        assert!(r(
            Some(&forged),
            Some(42),
            "t",
            AssertionKind::Fact,
            Taint::NONE
        )
        .is_err());
    }
}
