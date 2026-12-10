//! What producers hand to the store, and what reads return.

use know_core::{AssertionKind, Nanos, Provenance, Scope, Sensitivity, Status, Taint};

/// A node of the knowledge graph or of the vault index, as the forgetting cascade and derivations see it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeRef {
    Document(i64),
    Entity(String),
    Assertion(String),
    Unit(i64),
    Evidence(String),
    /// A quarantined excerpt (only the person sees it; she can forget it).
    Quarantine(String),
}

impl NodeRef {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Document(_) => "document",
            Self::Entity(_) => "entity",
            Self::Assertion(_) => "assertion",
            Self::Unit(_) => "unit",
            Self::Evidence(_) => "evidence",
            Self::Quarantine(_) => "quarantine",
        }
    }
    pub fn id(&self) -> String {
        match self {
            Self::Document(n) | Self::Unit(n) => n.to_string(),
            Self::Entity(s) | Self::Assertion(s) | Self::Evidence(s) | Self::Quarantine(s) => {
                s.clone()
            }
        }
    }
    pub fn from_parts(kind: &str, id: &str) -> Option<Self> {
        Some(match kind {
            "document" => Self::Document(id.parse().ok()?),
            "unit" => Self::Unit(id.parse().ok()?),
            "entity" => Self::Entity(id.to_owned()),
            "assertion" => Self::Assertion(id.to_owned()),
            "evidence" => Self::Evidence(id.to_owned()),
            "quarantine" => Self::Quarantine(id.to_owned()),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct NewProperty {
    pub key: String,
    pub ord: usize,
    pub ptype: String,
    pub value_json: String,
    pub span: (usize, usize),
}

#[derive(Clone, Debug)]
pub struct NewBlock {
    pub block_ref: Option<String>,
    pub heading_path: String,
    pub kind: String,
    pub span: (usize, usize),
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct NewLink {
    pub raw: String,
    pub kind: &'static str,
    pub target_path: Option<String>,
    pub heading: Option<String>,
    pub block_ref: Option<String>,
    pub display: Option<String>,
    pub state: &'static str,
    pub span: (usize, usize),
}

#[derive(Clone, Debug)]
pub struct NewTag {
    pub tag: String,
    pub tag_norm: String,
    pub source: &'static str,
    pub span_start: Option<usize>,
}

/// A text unit (one block of a note). Scope, taint and provenance come from its document.
#[derive(Clone, Debug)]
pub struct NewUnit {
    pub block_ref: Option<String>,
    pub title: String,
    pub body: String,
    pub sensitivity: Sensitivity,
    pub span: Option<(usize, usize)>,
    /// Taint of this unit on top of its document's (a mirror line carries its claim's).
    pub taint: Taint,
    /// Knowledge of another installation (a `^c-` line of its generated note): provenance `unknown`, outside facts.
    pub foreign: bool,
}

#[derive(Clone, Debug)]
pub struct NewQuarantine {
    pub reason: &'static str,
    pub excerpt: String,
}

/// One vault file as the index stores it (docs/OBSIDIAN.md §6).
#[derive(Clone, Debug)]
pub struct NewDocument {
    pub vault_id: i64,
    pub path: String,
    pub path_norm: String,
    pub inode: u64,
    pub size: u64,
    pub mtime_ns: Nanos,
    pub sha256: String,
    pub line_ending: &'static str,
    pub bom: bool,
    pub final_newline: bool,
    pub frontmatter_state: &'static str,
    pub kind: &'static str,
    pub provenance: Provenance,
    pub writer: String,
    pub taint: Taint,
    pub scope: Scope,
    pub sensitivity: Sensitivity,
    /// Warnings and marks (`frontmatter_aberto`, `marcadores_de_merge`, `sincronizado`, `quarentena`…).
    pub flags: Vec<String>,
    /// Units are outside the facts (conflict copies until the person resolves them).
    pub in_facts: bool,
    pub properties: Vec<NewProperty>,
    pub blocks: Vec<NewBlock>,
    pub links: Vec<NewLink>,
    pub tags: Vec<NewTag>,
    pub units: Vec<NewUnit>,
    pub quarantine: Vec<NewQuarantine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentRow {
    pub id: i64,
    pub vault_id: i64,
    pub path: String,
    pub path_norm: String,
    pub inode: u64,
    pub size: u64,
    pub mtime_ns: Nanos,
    pub sha256: String,
    pub kind: String,
    pub frontmatter_state: String,
    pub provenance: String,
    pub writer: String,
    pub taint: Taint,
    pub sensitivity: Sensitivity,
    pub flags: Vec<String>,
    pub entity_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct VaultRow {
    pub id: i64,
    pub root: String,
    pub instance_id: String,
    pub config_json: String,
    pub mode: String,
    pub last_scan_ns: Option<Nanos>,
}

#[derive(Clone, Debug)]
pub struct EvidenceRow {
    pub id: String,
    pub source_kind: String,
    pub source_ref: String,
    pub quote: String,
    pub provenance: String,
    pub taint: Taint,
    pub captured_ns: Nanos,
    pub weight: f64,
    pub quote_sha256: String,
    pub source_sha256: String,
    pub support: f64,
    pub expires_ns: Option<Nanos>,
}

/// An assertion read back. A `confirmed` row is only returned after its proof was revalidated.
#[derive(Clone, Debug)]
pub struct StoredAssertion {
    pub id: String,
    pub subject_id: String,
    pub predicate: String,
    pub object_id: Option<String>,
    pub object_value: Option<String>,
    pub text: String,
    pub status: Status,
    pub kind: AssertionKind,
    pub confidence: f64,
    pub scope: String,
    pub sensitivity: Sensitivity,
    pub taint: Taint,
    pub recorded_ns: Nanos,
    pub retracted_ns: Option<Nanos>,
    pub valid_from: Option<Nanos>,
    pub valid_to: Option<Nanos>,
    pub approved_ns: Option<Nanos>,
    pub superseded_by: Option<String>,
    pub label: Option<String>,
    pub confirmed_by: Option<String>,
    pub evidence: Vec<EvidenceRow>,
}

#[derive(Clone, Debug)]
pub struct EntityRow {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub scope: String,
    pub sensitivity: Sensitivity,
    pub taint: Taint,
}

#[derive(Clone, Debug)]
pub struct ReviewRow {
    pub id: String,
    pub kind: String,
    pub reference: String,
    pub detail_json: String,
    pub state: String,
}

#[derive(Clone, Debug)]
pub struct QuarantineRow {
    pub id: String,
    pub source_ref: String,
    pub reason: String,
    pub excerpt: String,
}
