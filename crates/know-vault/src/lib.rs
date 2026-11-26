//! Obsidian vaults for Kalango Mind (docs/OBSIDIAN.md). The vault is a mirror, not the authority: epistemic state,
//! confidence, scope and taint live in the store.
//!
//! - [`scan`]: read a vault without changing a byte (walk, ignore rules, analysis, link resolution).
//! - [`frontmatter`] / [`body`]: the syntax (properties with byte spans, links, tags, blocks).
//! - [`import`]: put a scan into the store (documents, units, link assertions as facts, reviews, quarantine).
//! - [`write`]: safe writes (temp + rename with comparison, `O_NOFOLLOW`, no symlinks, only under `Kalango/`).
//! - [`merge`]: three-way merge of generated notes (the person's version wins on overlap).
//! - [`generate`]: generated notes (names, rendering, `kalango-*` range edits); [`export`] and [`sync`].

pub mod body;
pub mod config;
pub mod export;
pub mod forget;
pub mod frontmatter;
pub mod generate;
pub mod import;
pub mod merge;
pub mod resolve;
pub mod scan;
pub mod sync;
pub mod watch;
pub mod write;

pub use scan::{scan, Analysis, FileKind, ScanOptions, VaultScan};
