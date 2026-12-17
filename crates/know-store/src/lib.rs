//! Kalango Mind store: one SQLite file (docs/PLANO.md §5.3).
//!
//! - `$XDG_DATA_HOME/kalango/mind/mind.db`, folder 0700, files 0600 (the WAL and SHM inherit the file's mode).
//! - WAL, `secure_delete=ON`, foreign keys; numbered migrations (`migrations/NNNN_*.sql`).
//! - FTS5 (`unicode61 remove_diacritics 2` for text, `trigram` for names), both with the `secure-delete` option.
//! - Every text written goes through the secret redactor first ([`know_core::privacy`]): secrets are never stored,
//!   only counted.
//! - `confirmed` is written only by [`Tx::confirm`] from a [`know_core::Confirmation`]; reading it back
//!   revalidates the proof ([`know_core::ApprovalProof::revalidate`]), and SQL `CHECK`s mirror the rules.
//! - [`Store::forget`] deletes a node and everything derived only from it in one transaction, then truncates the
//!   WAL ([`forget`]).
//!
//! ```compile_fail
//! // A producer cannot hand the store a confirmed assertion: `NewAssertion::status` is `Unconfirmed`.
//! use know_core::{model::*, *};
//! fn f(tx: &know_store::Tx, a: NewAssertion) {
//!     let a = NewAssertion { status: Status::Confirmed, ..a };
//!     let _ = tx.insert_assertion(&a, &[], &[]);
//! }
//! ```

pub mod forget;
pub mod graph;
pub mod memory;
mod records;
pub mod retention;
pub mod search;
pub mod view;

pub use records::*;

use know_core::confidence::{self, EvidenceInput, Volatility};
use know_core::evidence::{clip_quote, NewEvidence};
use know_core::model::{NewAssertion, NewEntity, Object};
use know_core::privacy::clean_for_storage;
use know_core::time::now_ns;
use know_core::{
    ApprovalProof, AssertionKind, Candidate, Confirmation, Nanos, Provenance, RestoreError,
    Sensitivity, Status, Taint,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::HashSet;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("stored confirmed item fails revalidation: {0}")]
    Restore(#[from] RestoreError),
    #[error("confirmation refused: {0}")]
    Confirm(#[from] know_core::ConfirmError),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("refused: {0}")]
    Refused(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_entity_names.sql")),
    (3, include_str!("../migrations/0003_fk_indexes.sql")),
    (4, include_str!("../migrations/0004_vocab_memory.sql")),
    (
        5,
        include_str!("../migrations/0005_review_token_mirror_entity.sql"),
    ),
    (6, include_str!("../migrations/0006_assertions_scope.sql")),
    (7, include_str!("../migrations/0007_memoria_pending.sql")),
    (8, include_str!("../migrations/0008_review_vault.sql")),
    (9, include_str!("../migrations/0009_reach_fts.sql")),
];

/// `$XDG_DATA_HOME/kalango/mind/mind.db` (falls back to `~/.local/share`).
pub fn default_db_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            home.join(".local/share")
        });
    base.join("kalango").join("mind").join("mind.db")
}

pub struct Store {
    conn: Connection,
    path: PathBuf,
}

/// [`know_core::Scope::openness`] in SQL, over the scope column `col`.
fn scope_openness_sql(col: &str) -> String {
    format!("(CASE {col} WHEN 'compartilhado' THEN 3 WHEN 'pessoal' THEN 2 WHEN 'pendente' THEN 0 ELSE 1 END)")
}

impl Store {
    /// Opens (creating if needed) the database. The folder is made 0700 and the file 0600; a symlink is refused.
    pub fn open(path: &Path) -> Result<Self> {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // the folder is made private only when this call creates it, or when it is the default data folder
        // (`…/kalango/mind`, ours): someone else's folder keeps its mode
        let existed = dir.exists();
        std::fs::create_dir_all(dir)?;
        let ours = default_db_path().parent() == Some(dir);
        if !existed || ours {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        match std::fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(StoreError::Refused(format!(
                    "{} is a symlink",
                    path.display()
                )))
            }
            Ok(_) => std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?,
            Err(_) => {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc_o_nofollow())
                    .open(path)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // temporary tables (the tombstone key) stay in memory, never in a temp file
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut s = Self {
            conn,
            path: path.to_owned(),
        };
        s.migrate()?;
        let tomb = s.checked_tomb_key(path)?;
        s.conn
            .execute_batch("CREATE TEMP TABLE kalango_tomb_key (k BLOB NOT NULL)")?;
        s.conn
            .execute("INSERT INTO temp.kalango_tomb_key(k) VALUES (?1)", [tomb])?;
        // (once, with the key: the hashes the earlier versions kept plain)
        if s.meta("file_hashes_keyed")?.is_none() {
            let tx = s.conn.transaction()?;
            key_file_hashes(&tx)?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('file_hashes_keyed', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )?;
            tx.commit()?;
        }
        // (once: the identities of imported memories an earlier version kept as written)
        if s.meta("memory_sources_keyed")?.is_none() {
            let tx = s.conn.transaction()?;
            memory::key_memory_sources(&tx)?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('memory_sources_keyed', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )?;
            tx.commit()?;
        }
        // (once: what the earlier versions kept of what she forgot, and of a secret, in places this one cleans)
        if s.meta("earlier_versions_swept")?.is_none() {
            let tx = s.conn.transaction()?;
            sweep_earlier_versions(&tx)?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('earlier_versions_swept', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )?;
            tx.commit()?;
        }
        // (once per detector: what an earlier detector let out, classified by this one, as an import of this version
        // classifies it; before the texts are cleaned again, so what is classified is what the import read)
        let detector = know_core::privacy::DETECTOR.to_string();
        if s.meta("classified_with")?.as_deref() != Some(detector.as_str()) {
            let tx = s.conn.transaction()?;
            reclassify(&tx)?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('classified_with', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [&detector],
            )?;
            tx.commit()?;
        }
        // (once per cleaner: what an earlier cleaner left in what is stored, as this one takes it out)
        let cleaner = know_core::privacy::CLEANER.to_string();
        if s.meta("cleaned_with")?.as_deref() != Some(cleaner.as_str()) {
            let tx = s.conn.transaction()?;
            reclean_stored_texts(&tx)?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('cleaned_with', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [&cleaner],
            )?;
            tx.commit()?;
        }
        Ok(s)
    }

    /// The tombstone key, checked against the check value the database keeps (an HMAC of a fixed text with the
    /// key). A missing key is refused once anything was forgotten, a key that does not match is always refused, and
    /// a fresh key is made only for a database that has forgotten nothing yet: otherwise a backup restored without
    /// its key would silently learn back what the person forgot.
    fn checked_tomb_key(&mut self, db: &Path) -> Result<Vec<u8>> {
        const CHECK: &[u8] = b"kalango-mind tombstone key check v1";
        let refuse = || {
            StoreError::Refused(know_core::i18n::trf(
                "The forgetting key of this database ({path}.tombkey) is missing or is not the one it was made with (a backup restored without its key?). Kalango Mind does not open it: with another key, what you forgot could come back. Put the original key file next to the database.",
                &[("path", db.display().to_string())],
            ))
        };
        let stored = self.meta("tombkey_check")?;
        let forgotten: i64 = self
            .conn
            .query_row("SELECT count(*) FROM tombstones", [], |r| r.get(0))?;
        let (key, fresh) = match read_tomb_key(db)? {
            Some(k) => (k, false),
            // nothing was ever forgotten: a new key loses nothing
            None if forgotten == 0 => (create_tomb_key(db)?, true),
            None => return Err(refuse()),
        };
        let check = know_core::hmac_sha256_hex(&key, CHECK);
        match stored.filter(|_| !fresh) {
            Some(c) if c != check => Err(refuse()),
            Some(_) => Ok(key),
            None => {
                self.conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('tombkey_check', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [check],
                )?;
                Ok(key)
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn migrate(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_ns INTEGER NOT NULL) STRICT;",
        )?;
        for (v, sql) in MIGRATIONS {
            let done: Option<i64> = self
                .conn
                .query_row(
                    "SELECT version FROM schema_migrations WHERE version = ?1",
                    [v],
                    |r| r.get(0),
                )
                .optional()?;
            if done.is_some() {
                continue;
            }
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            if *v == 7 {
                reclassify(&tx)?;
            }
            tx.execute(
                "INSERT INTO schema_migrations(version, applied_ns) VALUES (?1, ?2)",
                params![v, now_ns()],
            )?;
            tx.pragma_update(None, "user_version", v)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    /// Runs `f` in one transaction.
    pub fn tx<T>(&mut self, f: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        let t = self.conn.transaction()?;
        let out = f(&Tx { t: &t })?;
        t.commit()?;
        Ok(out)
    }

    /// Read access for queries that have no typed function yet (tests, stats). Writes must go through [`Tx`].
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Moves every WAL frame into the database and truncates the WAL to zero bytes.
    pub fn checkpoint_truncate(&self) -> Result<()> {
        let (busy, _, _): (i64, i64, i64) =
            self.conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        if busy != 0 {
            return Err(StoreError::Refused("checkpoint blocked by a reader".into()));
        }
        Ok(())
    }

    pub fn vault_by_root(&self, root: &str) -> Result<Option<VaultRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, root, instance_id, config_json, mode, last_scan_ns FROM vaults WHERE root = ?1",
                [root],
                vault_row,
            )
            .optional()?)
    }

    pub fn vaults(&self) -> Result<Vec<VaultRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, root, instance_id, config_json, mode, last_scan_ns FROM vaults ORDER BY id",
        )?;
        let rows = st
            .query_map([], vault_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn documents(&self, vault_id: i64) -> Result<Vec<DocumentRow>> {
        let mut st = self
            .conn
            .prepare(&format!("{DOC_SELECT} WHERE vault_id = ?1 ORDER BY path"))?;
        let rows = st
            .query_map([vault_id], document_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn document_by_path(&self, vault_id: i64, path: &str) -> Result<Option<DocumentRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!("{DOC_SELECT} WHERE vault_id = ?1 AND path = ?2"))?
            .query_row(params![vault_id, path], document_row)
            .optional()?)
    }

    pub fn document(&self, id: i64) -> Result<Option<DocumentRow>> {
        Ok(self
            .conn
            .query_row(&format!("{DOC_SELECT} WHERE id = ?1"), [id], document_row)
            .optional()?)
    }

    pub fn entity(&self, id: &str) -> Result<Option<EntityRow>> {
        let e = self
            .conn
            .query_row(
                "SELECT id, kind, name, scope, sensitivity, taint FROM entities WHERE id = ?1",
                [id],
                |r| {
                    Ok(EntityRow {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        name: r.get(2)?,
                        aliases: Vec::new(),
                        scope: r.get(3)?,
                        sensitivity: sens(r.get(4)?),
                        taint: Taint::from_bits(r.get::<_, i64>(5)? as u8),
                    })
                },
            )
            .optional()?;
        let Some(mut e) = e else { return Ok(None) };
        let mut st = self
            .conn
            .prepare("SELECT alias FROM aliases WHERE entity_id = ?1 ORDER BY alias")?;
        e.aliases = st
            .query_map([id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(Some(e))
    }

    /// Reads an assertion back. A `confirmed` row must carry a valid proof, or this fails.
    pub fn assertion(&self, id: &str) -> Result<StoredAssertion> {
        let row = self
            .conn
            .query_row(
                "SELECT id, subject_id, predicate, object_id, object_value, text, status, kind, confidence, scope,
                        sensitivity, taint, recorded_ns, retracted_ns, approved_ns, approval_json, valid_from, valid_to,
                        superseded_by, label
                 FROM assertions WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, f64>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, i64>(10)?,
                        r.get::<_, i64>(11)?,
                        r.get::<_, i64>(12)?,
                        r.get::<_, Option<i64>>(13)?,
                        r.get::<_, Option<i64>>(14)?,
                        r.get::<_, Option<String>>(15)?,
                        r.get::<_, Option<i64>>(16)?,
                        r.get::<_, Option<i64>>(17)?,
                        r.get::<_, Option<String>>(18)?,
                        r.get::<_, Option<String>>(19)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        let status = Status::parse(&row.6).ok_or(RestoreError::BadProof("unknown status"))?;
        let kind = AssertionKind::parse(&row.7).ok_or(RestoreError::BadProof("unknown kind"))?;
        let taint = Taint::from_bits(row.11 as u8);
        let confirmed_by = if status == Status::Confirmed {
            let p = ApprovalProof::revalidate(row.15.as_deref(), row.14, &row.5, kind, taint)?;
            Some(p.by().to_owned())
        } else {
            None
        };
        let mut st = self.conn.prepare(
            "SELECT id, source_kind, source_ref, quote, provenance, taint, captured_ns, weight, quote_sha256,
                    source_sha256, support, expires_ns
             FROM evidence WHERE assertion_id = ?1 ORDER BY captured_ns, id",
        )?;
        let evidence = st
            .query_map([id], |r| {
                Ok(EvidenceRow {
                    id: r.get(0)?,
                    source_kind: r.get(1)?,
                    source_ref: r.get(2)?,
                    quote: r.get(3)?,
                    provenance: r.get(4)?,
                    taint: Taint::from_bits(r.get::<_, i64>(5)? as u8),
                    captured_ns: r.get(6)?,
                    weight: r.get(7)?,
                    quote_sha256: r.get(8)?,
                    source_sha256: r.get(9)?,
                    support: r.get(10)?,
                    expires_ns: r.get(11)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(StoredAssertion {
            id: row.0,
            subject_id: row.1,
            predicate: row.2,
            object_id: row.3,
            object_value: row.4,
            text: row.5,
            status,
            kind,
            confidence: row.8,
            scope: row.9,
            sensitivity: sens(row.10),
            taint,
            recorded_ns: row.12,
            retracted_ns: row.13,
            valid_from: row.16,
            valid_to: row.17,
            approved_ns: row.14,
            superseded_by: row.18,
            label: row.19,
            confirmed_by,
            evidence,
        })
    }

    /// Ids of the assertions about an entity (as subject or object).
    pub fn assertions_about(&self, entity_id: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM assertions WHERE subject_id = ?1 OR object_id = ?1 ORDER BY recorded_ns, id",
        )?;
        let v = st
            .query_map([entity_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(v)
    }

    pub fn reviews(&self) -> Result<Vec<ReviewRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, ref, detail_json, state FROM reviews ORDER BY created_ns, id",
        )?;
        let v = st
            .query_map([], |r| {
                Ok(ReviewRow {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    reference: r.get(2)?,
                    detail_json: r.get(3)?,
                    state: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(v)
    }

    pub fn review(&self, id: &str) -> Result<Option<ReviewRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, kind, ref, detail_json, state FROM reviews WHERE id = ?1",
                [id],
                |r| {
                    Ok(ReviewRow {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        reference: r.get(2)?,
                        detail_json: r.get(3)?,
                        state: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// The token hash recorded for a review, if the service issued one.
    pub fn review_token_sha(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT token_sha256 FROM reviews WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Generated notes the engine wrote for an entity: `(vault root, path, sha256 of what it wrote)`.
    pub fn mirror_writes(&self, entity_id: &str) -> Result<Vec<(String, String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT v.root, w.path, w.base_sha256 FROM vault_writes w JOIN vaults v ON v.id = w.vault_id
             WHERE w.entity_id = ?1",
        )?;
        let r = st
            .query_map([entity_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(r)
    }

    /// Whether `id` is held in the quarantine (by its key: never a pass over the whole table, whose time would tell
    /// its size to the agent that asks).
    pub fn quarantine_held(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM quarantine WHERE id = ?1", [id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn quarantine(&self) -> Result<Vec<QuarantineRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, source_ref, reason, excerpt FROM quarantine ORDER BY created_ns, id",
        )?;
        let v = st
            .query_map([], |r| {
                Ok(QuarantineRow {
                    id: r.get(0)?,
                    source_ref: r.get(1)?,
                    reason: r.get(2)?,
                    excerpt: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(v)
    }

    pub fn is_tombstoned(&self, kind: &str, key: &str) -> Result<bool> {
        let k = tombstone_key(&self.conn, kind, key)?;
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM tombstones WHERE key_sha256 = ?1",
                [k],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Whether the person forgot `name` (an entity's name or an alias): what any decision about a name asks.
    pub fn name_forgotten(&self, name: &str) -> Result<bool> {
        name_forgotten_in(&self.conn, name)
    }

    /// Whether `text` says a name the person forgot, as whole words (`names_forgotten_in_text`).
    pub fn names_forgotten_in_text(&self, text: &str) -> Result<bool> {
        names_forgotten_in_text(&self.conn, text)
    }

    /// Whether the person forgot `text` (as a fact, a note's excerpt or a quarantined one): what any decision about
    /// keeping a text that came from elsewhere asks.
    pub fn text_forgotten(&self, text: &str) -> Result<bool> {
        text_forgotten_in(&self.conn, text)
    }

    /// `key` keyed with this store's secret (as tombstones are): what a proposal's key is stored as, so it never
    /// tells what it was made from (a discarded proposal's is of something the person forgot).
    pub fn secret_key(&self, kind: &str, key: &str) -> Result<String> {
        tombstone_key(&self.conn, kind, key)
    }

    /// The SHA-256 of what the engine last wrote at `path` (as it wrote it: its merge base may have lost the lines of
    /// facts forgotten since), to tell whether the file is still exactly that.
    pub fn vault_write_sha(&self, vault_id: i64, path: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT base_sha256 FROM vault_writes WHERE vault_id = ?1 AND path = ?2",
                params![vault_id, path],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Whether the person forgot the fact whose line in a mirror has id `claim` (`c-…`): the next merge takes that
    /// line out of the file, which the base no longer has.
    pub fn claim_forgotten(&self, claim: &str) -> Result<bool> {
        self.is_tombstoned("claim", claim)
    }

    /// A note file's hash as it is kept (`documents.sha256`, `blocks.sha256`, `evidence.source_sha256`): keyed with
    /// this store's secret, so whoever holds the database cannot test guesses of a secret the note had (taken out of
    /// every stored text) against the file's plain hash.
    pub fn file_key(&self, sha256: &str) -> Result<String> {
        file_key_in(&self.conn, sha256)
    }

    /// What the engine last wrote at `path` (decompressed), the base of the three-way merge: with the secrets taken
    /// out, as every stored text (a line of it that held one reads as changed, and her version of it wins).
    pub fn vault_write_base(&self, vault_id: i64, path: &str) -> Result<Option<Vec<u8>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT base_blob FROM vault_writes WHERE vault_id = ?1 AND path = ?2",
                params![vault_id, path],
                |r| r.get(0),
            )
            .optional()?;
        match blob {
            None => Ok(None),
            Some(b) => Ok(Some(zstd::decode_all(&b[..])?)),
        }
    }

    pub fn stats(&self) -> Result<Stats> {
        let c = |t: &str| -> Result<i64> {
            Ok(self
                .conn
                .query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))?)
        };
        let by_status = |s: &str| -> Result<i64> {
            Ok(self.conn.query_row(
                "SELECT count(*) FROM assertions WHERE status = ?1",
                [s],
                |r| r.get(0),
            )?)
        };
        let page_count: i64 = self.conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        let page_size: i64 = self.conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        Ok(Stats {
            vaults: c("vaults")?,
            documents: c("documents")?,
            units: c("units")?,
            entities: c("entities")?,
            assertions: c("assertions")?,
            facts: by_status("fact")?,
            hypotheses: by_status("hypothesis")?,
            confirmed: by_status("confirmed")?,
            records: by_status("record")?,
            evidence: c("evidence")?,
            links: c("links")?,
            tags: c("tags")?,
            reviews_pending: self.conn.query_row(
                "SELECT count(*) FROM reviews WHERE state = 'pendente'",
                [],
                |r| r.get(0),
            )?,
            quarantine: c("quarantine")?,
            tombstones: c("tombstones")?,
            tainted_units: self.conn.query_row(
                "SELECT count(*) FROM units WHERE taint <> 0",
                [],
                |r| r.get(0),
            )?,
            secrets_discarded: self
                .conn
                .query_row(
                    "SELECT value FROM meta WHERE key = 'secrets_discarded'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            db_bytes: page_count * page_size,
        })
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Stats {
    pub vaults: i64,
    pub documents: i64,
    pub units: i64,
    pub entities: i64,
    pub assertions: i64,
    pub facts: i64,
    pub hypotheses: i64,
    pub confirmed: i64,
    pub records: i64,
    pub evidence: i64,
    pub links: i64,
    pub tags: i64,
    pub reviews_pending: i64,
    pub quarantine: i64,
    pub tombstones: i64,
    pub tainted_units: i64,
    pub secrets_discarded: i64,
    pub db_bytes: i64,
}

fn libc_o_nofollow() -> i32 {
    // refuse to open through a symlink
    libc::O_NOFOLLOW
}

pub(crate) fn sens(n: i64) -> Sensitivity {
    Sensitivity::from_level(n).unwrap_or(Sensitivity::Sensitive)
}

/// The key of a tombstone: HMAC-SHA-256 of `kind:key` with this installation's secret (`<db>.tombkey`, 0600,
/// outside the database file). A plain hash would let anyone holding a copy of the database test guesses ("was
/// this name ever forgotten?"); without the key file the tombstones say nothing.
/// Every kind of tombstone forgetting a name leaves: an entity's own name (`forget::tombstone_for`) and each of its
/// aliases (`forget::identity_tombstones`). [`name_forgotten_in`] tests them all, so forgetting and the checks that
/// a name may not come back never part.
pub const NAME_TOMBSTONES: &[&str] = &["entity", "alias"];

/// The tombstone forgetting a name also leaves of it and of each alias by its words (`ana mãe` for `Ana (mãe)`,
/// `forget::identity_tombstones`): how a text names it, whatever signs it says it with ([`names_forgotten_in_text`]).
pub const NAME_WORDS: &str = "name_words";

/// The forms a forgotten text or name is kept by, `v` first: by its words as they are seen (`know_core::words_form`:
/// without accents, signs and invisible characters, look-alike letters as Latin ones: a copy with a zero-width space
/// or a Cyrillic letter inside is the text she forgot), and a name also without its accents (search and the aliases
/// read `Jose Souza` as `José Souza`). Every lookup reads the words of what it is given ([`forgotten_as`],
/// [`names_forgotten_in_text`]). Any other kind (a hash, an id, a path) is kept as it is.
pub(crate) fn tombstone_forms(kind: &str, v: String) -> Vec<String> {
    let name = NAME_TOMBSTONES.contains(&kind) || kind == NAME_WORDS || kind == NAME_HEAD;
    let mut forms = vec![v];
    if name || TEXT_TOMBSTONES.contains(&kind) {
        // (by its words, as search reads it: `Fundacao de Saude` and `Fundação de Saúde.` say what she forgot)
        let words = know_core::words_form(&forms[0]);
        if !words.is_empty() && !forms.contains(&words) {
            forms.push(words);
        }
    }
    if name {
        for f in forms.clone() {
            let folded = know_core::fold(&f);
            if !forms.contains(&folded) {
                forms.push(folded);
            }
        }
    }
    forms
}

/// The longest run of words [`names_forgotten_in_text`] looks up as a name.
pub(crate) const LONGEST_NAME_RUN: usize = 8;

/// The tombstone forgetting a name of more than [`LONGEST_NAME_RUN`] words also leaves of its first ones, by its words
/// (`forget::identity_tombstones`): a text that says the whole name says them, and no run looked up is longer.
pub const NAME_HEAD: &str = "name_head";

/// Every kind of tombstone forgetting a text leaves: an assertion's text, an excerpt of a note (`unit`) and a
/// quarantined excerpt (`forget::tombstone_for`, `forget::cascade`). [`text_forgotten_in`] tests them all.
pub const TEXT_TOMBSTONES: &[&str] = &["assertion", "unit", "quarantine"];

/// The property a note the engine writes carries with the SHA-256 of its body as written (`know_vault::generate`): how
/// the engine tells whether she edited it. Read from the file, never stored ([`Tx::put_document`]).
pub const GENERATED_HASH: &str = "kalango-hash";

/// Whether `name` (folded) is a name the person forgot, as an entity's name or as an alias.
pub(crate) fn name_forgotten_in(conn: &Connection, name: &str) -> Result<bool> {
    forgotten_as(conn, NAME_TOMBSTONES, name)
}

/// Whether `text` says a name the person forgot (an entity's name or one of its aliases) as whole words: every run of
/// up to eight of its words, split at spaces and at any sign, is looked up as a forgotten name is, and by its words
/// ([`NAME_WORDS`], as `forget::naming` reads a name: `Ana (mãe),` says `Ana (mãe)`), and by the first words of a longer
/// name ([`NAME_HEAD`]). A run split at spaces is also
/// looked up with up to three of its signs taken from each end (`ana (mãe),` as `ana (mãe)`: a name forgotten before
/// its words were kept). What forgetting a name takes of what agents said, nothing they say later keeps. Every run is
/// looked up, found or not, so the time never tells which.
pub(crate) fn names_forgotten_in_text(conn: &Connection, text: &str) -> Result<bool> {
    const LONGEST: usize = LONGEST_NAME_RUN;
    const SIGNS: usize = 3;
    let folded = stored_form(text);
    let by_space: Vec<&str> = folded.split_whitespace().collect();
    let by_sign: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    // (and its words as they are seen, `know_core::seen_form`, read once for the whole text: every run of them is a
    // run's words as `tombstone_forms` keeps a name, without reading each run again)
    let seen_text = know_core::seen_form(&folded);
    let by_seen: Vec<&str> = seen_text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut runs = std::collections::BTreeSet::new();
    // (read when it differs: most texts are seen as they are split at signs)
    let lists = if by_seen == by_sign {
        vec![&by_space, &by_sign]
    } else {
        vec![&by_space, &by_sign, &by_seen]
    };
    for words in lists {
        for i in 0..words.len() {
            for j in i + 1..=(i + LONGEST).min(words.len()) {
                let run = words[i..j].join(" ");
                runs.insert(run.trim_matches(|c: char| !c.is_alphanumeric()).to_owned());
                // (the signs at each end, a few at a time: `ana (mãe),` → `ana (mãe)`, `ana s.,` → `ana s.`)
                let lead: Vec<usize> = run
                    .char_indices()
                    .take_while(|(_, c)| !c.is_alphanumeric())
                    .take(SIGNS)
                    .map(|(k, c)| k + c.len_utf8())
                    .collect();
                let trail: Vec<usize> = run
                    .char_indices()
                    .rev()
                    .take_while(|(_, c)| !c.is_alphanumeric())
                    .take(SIGNS)
                    .map(|(k, _)| k)
                    .collect();
                for &from in std::iter::once(&0).chain(&lead) {
                    for &to in std::iter::once(&run.len()).chain(&trail) {
                        if from < to {
                            runs.insert(run[from..to].to_owned());
                        }
                    }
                }
            }
        }
    }
    // (and each run without its invisible characters and without its accents, as a name is also kept:
    // `tombstone_forms`)
    for run in runs.clone() {
        let seen = know_core::defense::without_invisible(&run);
        runs.insert(know_core::fold(&seen));
        runs.insert(seen);
        runs.insert(know_core::fold(&run));
    }
    let mut found = false;
    for run in runs.iter().filter(|r| !r.trim().is_empty()) {
        for kind in NAME_TOMBSTONES.iter().chain([&NAME_WORDS, &NAME_HEAD]) {
            found |= conn
                .prepare_cached("SELECT 1 FROM tombstones WHERE key_sha256 = ?1")?
                .query_row([tombstone_key(conn, kind, run)?], |_| Ok(()))
                .optional()?
                .is_some();
        }
    }
    Ok(found)
}

/// `s` as stored ([`clean_for_storage`]), counting what was taken out (`meta.secrets_discarded`).
fn clean_in(conn: &Connection, s: &str) -> Result<String> {
    let (out, n) = clean_for_storage(s);
    if n > 0 {
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('secrets_discarded', ?1)
             ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + ?1 AS TEXT)",
            [n.to_string()],
        )?;
    }
    Ok(out)
}

/// A JSON text as kept (a review's detail): each text in it cleaned on its own, as it reads unescaped (a merge proposal
/// holds her note, whose lines a JSON string joins with `\n` escapes: `senha::…` at the start of one is a field only
/// there), each key too, then the whole on its own. Not JSON: cleaned as text.
fn clean_json_in(conn: &Connection, json: &str) -> Result<String> {
    fn walk(conn: &Connection, v: &mut serde_json::Value) -> Result<()> {
        match v {
            serde_json::Value::String(s) => *s = clean_in(conn, s)?,
            serde_json::Value::Array(xs) => {
                for x in xs {
                    walk(conn, x)?;
                }
            }
            serde_json::Value::Object(m) => {
                let old = std::mem::take(m);
                for (k, mut x) in old {
                    walk(conn, &mut x)?;
                    m.insert(clean_in(conn, &k)?, x);
                }
            }
            _ => {}
        }
        Ok(())
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(json) else {
        return clean_in(conn, json);
    };
    walk(conn, &mut v)?;
    clean_in(conn, &v.to_string())
}

/// A property's value as kept: each text or number in it cleaned with its key in front, as the line reads in the note
/// (`senha: gatinhoazul2024` is a secret only with its key), then the whole value on its own.
fn clean_property_value_in(conn: &Connection, key: &str, value_json: &str) -> Result<String> {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(value_json) else {
        return clean_in(conn, value_json);
    };
    clean_with_key_in(conn, key, &mut v)?;
    clean_in(conn, &v.to_string())
}

fn clean_with_key_in(conn: &Connection, key: &str, v: &mut serde_json::Value) -> Result<()> {
    use serde_json::Value;
    let leaf = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => {
            for x in a.iter_mut() {
                clean_with_key_in(conn, key, x)?;
            }
            return Ok(());
        }
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                clean_with_key_in(conn, k, x)?;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    // as the line reads in the note, then with the key as one name, as the note's reader keeps it (`senha do banco:
    // …` says secret though `banco` is its last word)
    let name = know_core::privacy::field_name(key);
    for k in [key, name.as_str()] {
        let line = format!("{k}: {leaf}");
        let cleaned = clean_in(conn, &line)?;
        if cleaned != line {
            // (the value's part of the cleaned line; when the key's part changed too, the whole value goes)
            let rest = cleaned
                .strip_prefix(&format!("{k}: "))
                .map(str::to_owned)
                .unwrap_or_else(|| know_core::privacy::MARK.to_owned());
            *v = Value::String(rest);
            return Ok(());
        }
        if name == key {
            break;
        }
    }
    Ok(())
}

/// The key a file's hash is kept under (empty for no hash).
pub(crate) fn file_key_in(conn: &Connection, sha256: &str) -> Result<String> {
    if sha256.is_empty() {
        return Ok(String::new());
    }
    tombstone_key(conn, "arquivo", sha256)
}

/// Whether `text` (folded) is a text the person forgot, as a fact, an excerpt of a note or a quarantined excerpt.
pub(crate) fn text_forgotten_in(conn: &Connection, text: &str) -> Result<bool> {
    forgotten_as(conn, TEXT_TOMBSTONES, text)
}

/// Whether `key` (a text as given, raw or stored) is forgotten as one of `kinds`, in any form a cleaner of this or an
/// earlier version stored it (`stored_forms`), also without its invisible characters (`Jo\u{200b}sé` says the `José`
/// she forgot, as it is read and shown, [`tombstone_forms`]), and a name also without its accents (`know_core::fold`:
/// search and the aliases read `Jose Souza` as `José Souza`).
fn forgotten_as(conn: &Connection, kinds: &[&str], key: &str) -> Result<bool> {
    let mut forms = stored_forms(key);
    let seen = know_core::defense::without_invisible(key);
    if seen != key {
        for f in stored_forms(&seen) {
            if !forms.contains(&f) {
                forms.push(f);
            }
        }
    }
    // (each also by its words, as `tombstone_forms` keeps a text forgotten from this version on)
    for f in forms.clone() {
        let words = know_core::words_form(&f);
        if !words.is_empty() && !forms.contains(&words) {
            forms.push(words);
        }
    }
    if kinds.iter().any(|k| NAME_TOMBSTONES.contains(k)) {
        for f in forms.clone() {
            let folded = know_core::fold(&f);
            if !forms.contains(&folded) {
                forms.push(folded);
            }
        }
    }
    // (every kind and every form is looked up, whatever an earlier one found: the time never tells which form she
    // forgot)
    let mut found = false;
    for n in &forms {
        for kind in kinds {
            let there = conn
                .prepare_cached("SELECT 1 FROM tombstones WHERE key_sha256 = ?1")?
                .query_row([tombstone_key(conn, kind, n)?], |_| Ok(()))
                .optional()?
                .is_some();
            found |= there;
        }
    }
    Ok(found)
}

/// What the earlier versions indexed, classified by the current rules without waiting for its file to change (a sync
/// reads again only what changed): schema 7's part in Rust, and again whenever the detector finds more
/// (`know_core::privacy::DETECTOR`, `meta.classified_with`). A note is as sensitive as its place and its properties; an
/// excerpt as its title, its words and its note's place (as an import reads it, `know_vault::scan`); an entity as the notes that stand for it, as its own name, kind and
/// aliases, and, when no note stands for it, as the fact that made it (the first one about it: `remember` makes an
/// entity as hidden as the fact that names it); a fact as its own words and as whom it is about; a link as what it
/// joins. Only raises.
fn reclassify(conn: &Connection) -> Result<()> {
    let detect = |t: &str| know_core::privacy::detect(t).sensitivity.level();
    let docs: Vec<(i64, String, i64)> = conn
        .prepare("SELECT id, path, sensitivity FROM documents")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut props =
        conn.prepare("SELECT key, value_json FROM properties WHERE document_id = ?1")?;
    let mut place_level = std::collections::HashMap::new();
    for (id, path, level) in docs {
        let place = detect(&path);
        place_level.insert(id, place);
        let mut new = level.max(place);
        for p in props.query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (k, v) = p?;
            new = new.max(detect(&format!("{k}: {v}")));
        }
        if new > level {
            conn.execute(
                "UPDATE documents SET sensitivity = ?2 WHERE id = ?1",
                params![id, new],
            )?;
        }
    }
    let units: Vec<(i64, Option<i64>, String, String, i64)> = conn
        .prepare("SELECT id, document_id, title, body, sensitivity FROM units")?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    for (id, doc, title, body, level) in units {
        let place = doc.and_then(|d| place_level.get(&d).copied()).unwrap_or(0);
        let new = level.max(detect(&title)).max(detect(&body)).max(place);
        if new > level {
            conn.execute(
                "UPDATE units SET sensitivity = ?2 WHERE id = ?1",
                params![id, new],
            )?;
        }
    }
    // (a note is as sensitive as its excerpts, and each excerpt as its note, as an import of this version keeps them
    // (`put_document`): a note hidden by a property or by one section hides all of its excerpts; an entity as the
    // note that stands for it, not as a mirror of it)
    conn.execute_batch(
        "UPDATE documents SET sensitivity = max(sensitivity,
             coalesce((SELECT max(u.sensitivity) FROM units u WHERE u.document_id = documents.id), 0));
         UPDATE units SET sensitivity = max(sensitivity,
             (SELECT d.sensitivity FROM documents d WHERE d.id = units.document_id))
           WHERE document_id IS NOT NULL;
         UPDATE entities SET sensitivity = max(sensitivity,
             coalesce((SELECT max(d.sensitivity) FROM documents d
                       WHERE d.entity_id = entities.id AND d.kind <> 'gerada'), 0));",
    )?;
    // a fact as its own words (what is not a link: a link's words are names, classified as its ends below)
    let facts: Vec<(String, String, i64)> = conn
        .prepare("SELECT id, text, sensitivity FROM assertions WHERE kind <> 'link'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, text, level) in facts {
        let new = level.max(detect(&text));
        if new > level {
            conn.execute(
                "UPDATE assertions SET sensitivity = ?2 WHERE id = ?1",
                params![id, new],
            )?;
        }
    }
    // an entity as its own face (its name, kind and aliases are shown with it), and, when no note stands for it, as
    // the first fact about it (the one that made it)
    let entities: Vec<(String, String, String, i64)> = conn
        .prepare("SELECT id, name, kind, sensitivity FROM entities")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut aliases = conn.prepare("SELECT alias FROM aliases WHERE entity_id = ?1")?;
    for (id, name, kind, level) in entities {
        let mut new = level.max(detect(&name)).max(detect(&kind));
        for a in aliases.query_map([&id], |r| r.get::<_, String>(0))? {
            new = new.max(detect(&a?));
        }
        let made_by: Option<i64> = conn
            .query_row(
                "SELECT a.sensitivity FROM assertions a WHERE a.subject_id = ?1 AND a.kind <> 'link'
                   AND NOT EXISTS (SELECT 1 FROM documents d WHERE d.entity_id = ?1 AND d.kind <> 'gerada')
                 ORDER BY a.recorded_ns, a.id LIMIT 1",
                [&id],
                |r| r.get(0),
            )
            .optional()?;
        new = new.max(made_by.unwrap_or(0));
        if new > level {
            conn.execute(
                "UPDATE entities SET sensitivity = ?2 WHERE id = ?1",
                params![id, new],
            )?;
        }
    }
    // a fact never more open than whom it is about; a link as both of its ends
    conn.execute_batch(
        "UPDATE assertions SET sensitivity = max(sensitivity,
             coalesce((SELECT e.sensitivity FROM entities e WHERE e.id = assertions.subject_id), 0))
           WHERE kind <> 'link';
         UPDATE assertions SET sensitivity = max(sensitivity,
             coalesce((SELECT e.sensitivity FROM entities e WHERE e.id = assertions.object_id), 0),
             coalesce((SELECT e.sensitivity FROM entities e WHERE e.id = assertions.subject_id), 0))
           WHERE kind = 'link';",
    )?;
    Ok(())
}

/// The note files' hashes the earlier versions kept plain, keyed (`Store::file_key`): once, when a database is first
/// opened with the key (`meta.file_hashes_keyed`).
fn key_file_hashes(conn: &Connection) -> Result<()> {
    for (table, key, column) in [
        ("documents", "id", "sha256"),
        ("blocks", "id", "sha256"),
        ("evidence", "id", "source_sha256"),
    ] {
        let rows: Vec<(rusqlite::types::Value, String)> = conn
            .prepare(&format!(
                "SELECT {key}, {column} FROM {table} WHERE {column} <> ''"
            ))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        for (k, sha) in rows {
            conn.execute(
                &format!("UPDATE {table} SET {column} = ?2 WHERE {key} = ?1"),
                params![k, file_key_in(conn, &sha)?],
            )?;
        }
    }
    Ok(())
}

/// Every text the store keeps, cleaned again by this version's cleaner (`know_core::privacy::CLEANER`, once per
/// version: `meta.cleaned_with`). A secret an earlier cleaner left (`senha::…` with no blank after the `::`, a field it
/// took for code) comes out of what is stored, not only of what is written from now on: a note that did not change is
/// not read again. Each text as it is stored ([`clean_in`]; a property's value with its key, a review's detail text by
/// text); a quote and an excerpt with their hashes, an alias with its folded form, and the names searched written again
/// from the cleaned ones.
fn reclean_stored_texts(conn: &Connection) -> Result<()> {
    const TEXTS: &[(&str, &str)] = &[
        ("units", "title"),
        ("units", "body"),
        ("assertions", "text"),
        ("assertions", "object_value"),
        ("entities", "name"),
        ("entities", "kind"),
        ("links", "raw"),
        ("links", "display"),
        ("tags", "tag"),
        ("tags", "tag_norm"),
        ("blocks", "block_ref"),
        ("blocks", "heading_path"),
        ("properties", "key"),
        ("evidence", "source_ref"),
        ("quarantine", "source_ref"),
        ("reviews", "ref"),
    ];
    let rows = |sql: &str| -> Result<Vec<(i64, String, String)>> {
        Ok(conn
            .prepare(sql)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    for (table, col) in TEXTS {
        for (rowid, v, _) in rows(&format!(
            "SELECT rowid, {col}, '' FROM {table} WHERE {col} IS NOT NULL"
        ))? {
            let c = clean_in(conn, &v)?;
            if c != v {
                conn.execute(
                    &format!("UPDATE OR REPLACE {table} SET {col} = ?2 WHERE rowid = ?1"),
                    params![rowid, c],
                )?;
            }
        }
    }
    for (rowid, key, v) in rows("SELECT rowid, key, value_json FROM properties")? {
        let c = clean_property_value_in(conn, &key, &v)?;
        if c != v {
            conn.execute(
                "UPDATE properties SET value_json = ?2 WHERE rowid = ?1",
                params![rowid, c],
            )?;
        }
    }
    for (rowid, d, _) in rows("SELECT rowid, detail_json, '' FROM reviews")? {
        let c = clean_json_in(conn, &d)?;
        if c != d {
            conn.execute(
                "UPDATE reviews SET detail_json = ?2 WHERE rowid = ?1",
                params![rowid, c],
            )?;
        }
    }
    for (rowid, q, _) in rows("SELECT rowid, quote, '' FROM evidence")? {
        let c = know_core::evidence::clip_quote(&clean_in(conn, &q)?);
        if c != q {
            conn.execute(
                "UPDATE evidence SET quote = ?2, quote_sha256 = ?3 WHERE rowid = ?1",
                params![rowid, c, know_core::sha256_hex(c.as_bytes())],
            )?;
        }
    }
    for (rowid, x, _) in rows("SELECT rowid, excerpt, '' FROM quarantine")? {
        let c = clean_in(conn, &x)?;
        if c != x {
            conn.execute(
                "UPDATE quarantine SET excerpt = ?2, excerpt_sha256 = ?3 WHERE rowid = ?1",
                params![rowid, c, know_core::sha256_hex(c.as_bytes())],
            )?;
        }
    }
    for (rowid, al, _) in rows("SELECT rowid, alias, '' FROM aliases")? {
        let c = clean_in(conn, &al)?;
        if c != al {
            conn.execute(
                "UPDATE OR REPLACE aliases SET alias = ?2, norm = ?3 WHERE rowid = ?1",
                params![rowid, c, know_core::fold(&c)],
            )?;
        }
    }
    // the names searched, as `upsert_entity` writes them: the name, then each alias
    conn.execute(
        "UPDATE entity_names SET names = (SELECT e.name || coalesce((SELECT group_concat(' | ' || a.alias, '')
            FROM aliases a WHERE a.entity_id = e.id), '') FROM entities e WHERE e.id = entity_names.entity_id)
         WHERE entity_id IN (SELECT id FROM entities)",
        [],
    )?;
    Ok(())
}

/// What the earlier versions kept, and this one cleans, taken out once (`meta.earlier_versions_swept`):
/// - a merge base kept what the engine wrote raw, after a merge the merged file (her lines and a secret she typed in
///   it, its check line a plain hash of that body), with its plain hash as "what was written"; and the lines of facts
///   forgotten since (each line's id leaves a key, as a forget now does: the next merge takes the line out of the file
///   too). Each base is now the engine's own text (`forget::engine_text_of`), keyed: taken as the engine's, her lines
///   would be overwritten by the next export and deleted with the file when she forgets the entity;
/// - a fusion proposal or a person-edit request kept the line of a fact no longer there;
/// - a link fact's evidence kept the quote of a paragraph forgotten with `forget unit:N` (an earlier forget did not
///   follow quotes): a quote of a forgotten text goes, and so does a clipped quote no excerpt has any more;
/// - a mirror she had edited (or renamed), of an entity forgotten since, was read again by the next sync as a note of
///   its own (its name, its heading, her lines) in every agent's reach: only she sees it now;
/// - the line of a fact forgotten while its mirror was open stayed indexed (only the fact went): a claim line of a
///   mirror whose fact is gone goes, and its id leaves a key;
/// - a merge base kept a paragraph forgotten since, and a forgotten paragraph's links, tags and block stayed;
/// - a mirror's `kalango-hash` (a plain hash of the body she may have typed a secret into), a property's name with a
///   secret in it and a property's value with a secret its key marks (`senha: …`, cleaned alone) were kept as typed, and the vault's settings kept the notes open in Obsidian (a forgotten one too)
///   and a secret in a property's name (Obsidian's `types.json`).
fn sweep_earlier_versions(conn: &Connection) -> Result<()> {
    let live: HashSet<String> = conn
        .prepare("SELECT id FROM assertions")?
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|a| a.map(|a| forget::claim_id(&a)))
        .collect::<std::result::Result<_, _>>()?;
    let now = now_ns();
    let tomb = |kind: &str, key: &str| -> Result<()> {
        conn.execute(
            "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, ?2, ?3)",
            params![tombstone_key(conn, kind, key)?, kind, now],
        )?;
        Ok(())
    };
    // (only she sees it from now on: the mirror is hers, but its name and heading are of an entity she forgot. Which
    // entity a mirror shows is its `kalango-id`, whatever the file is named)
    let mirrors: Vec<i64> = conn
        .prepare(
            "SELECT d.id FROM documents d JOIN properties p ON p.document_id = d.id AND p.key = 'kalango-id'
             WHERE d.kind = 'gerada' AND d.writer = 'agente:kalango-mind'
               AND NOT EXISTS (SELECT 1 FROM entities e
                               WHERE e.id = CASE WHEN json_valid(p.value_json) THEN json_extract(p.value_json, '$') END)",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for id in mirrors {
        conn.execute("UPDATE documents SET sensitivity = 2 WHERE id = ?1", [id])?;
        conn.execute(
            "UPDATE units SET sensitivity = 2 WHERE document_id = ?1",
            [id],
        )?;
    }
    let mut gone: Vec<NodeRef> = Vec::new();
    let lines: Vec<(i64, String)> = conn
        .prepare(
            "SELECT u.id, u.block_ref FROM units u JOIN documents d ON d.id = u.document_id
             WHERE d.kind = 'gerada' AND d.writer = 'agente:kalango-mind' AND u.block_ref LIKE 'c-%'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, claim) in lines {
        if !live.contains(&claim) {
            tomb("claim", &claim)?;
            gone.push(NodeRef::Unit(id));
        }
    }
    if !gone.is_empty() {
        forget::cascade(conn, &gone, false, &[])?;
    }
    let orphans: Vec<(i64, i64, i64)> = conn
        .prepare(
            "SELECT b.document_id, b.span_start, b.span_end FROM blocks b
             WHERE b.kind NOT IN ('cabecalho', 'comentario')
               AND NOT EXISTS (SELECT 1 FROM units u WHERE u.document_id = b.document_id AND u.span_start = b.span_start)
               AND NOT EXISTS (SELECT 1 FROM units u WHERE u.document_id = b.document_id AND u.span_start IS NULL
                               AND u.body <> '')",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (doc, start, end) in orphans {
        forget::drop_parse_of(conn, doc, start, end)?;
    }
    conn.execute("DELETE FROM properties WHERE key = ?1", [GENERATED_HASH])?;
    // a property's value an earlier version cleaned alone (`senha: gatinhoazul2024` kept the secret), cleaned as this
    // one keeps it, with its key (as it was stored: before the names below); an unchanged note is not read again
    let values: Vec<(i64, String, String)> = conn
        .prepare("SELECT rowid, key, value_json FROM properties")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (row, key, value) in values {
        let clean = clean_property_value_in(conn, &key, &value)?;
        if clean != value {
            conn.execute(
                "UPDATE properties SET value_json = ?2 WHERE rowid = ?1",
                params![row, clean],
            )?;
        }
    }
    let keys: Vec<String> = conn
        .prepare("SELECT DISTINCT key FROM properties")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for key in keys {
        let (clean, n) = know_core::privacy::clean_for_storage(&key);
        if n > 0 {
            conn.execute(
                "UPDATE properties SET key = ?2 WHERE key = ?1",
                params![key, clean],
            )?;
        }
    }
    conn.execute(
        "UPDATE vaults SET config_json = json_remove(config_json, '$.open_files') WHERE json_valid(config_json)",
        [],
    )?;
    let settings: Vec<(i64, String)> = conn
        .prepare("SELECT id, config_json FROM vaults")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (vault, json) in settings {
        let (clean, n) = know_core::privacy::clean_for_storage(&json);
        if n > 0 {
            conn.execute(
                "UPDATE vaults SET config_json = ?2 WHERE id = ?1",
                params![vault, clean],
            )?;
        }
    }
    let bases: Vec<(i64, String, Vec<u8>)> = conn
        .prepare("SELECT vault_id, path, base_blob FROM vault_writes")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (vault, path, blob) in bases {
        let text = zstd::decode_all(&blob[..])
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let mut kept = String::with_capacity(text.len());
        for line in without_forgotten(conn, &know_core::privacy::clean_for_storage(&text).0)?
            .split_inclusive('\n')
        {
            match forget::claim_of_line(line) {
                Some(id) if !live.contains(id) => {
                    conn.execute(
                        "INSERT OR IGNORE INTO tombstones(key_sha256, kind, created_ns) VALUES (?1, 'claim', ?2)",
                        params![tombstone_key(conn, "claim", id)?, now],
                    )?;
                }
                _ => kept.push_str(line),
            }
        }
        // (the engine's own text: what an earlier version kept after a merge was the merged file, her lines in it, and
        // what it wrote as that file's plain hash; neither is the engine's)
        let own = forget::engine_text_of(&kept);
        conn.execute(
            "UPDATE vault_writes SET base_sha256 = ?3, base_blob = ?4 WHERE vault_id = ?1 AND path = ?2",
            params![
                vault,
                path,
                file_key_in(conn, &know_core::sha256_hex(own.as_bytes()))?,
                zstd::encode_all(own.as_bytes(), 3)?
            ],
        )?;
    }
    let reviews: Vec<(String, String)> = conn
        .prepare("SELECT id, detail_json FROM reviews WHERE ref LIKE 'doc:%'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, detail) in reviews {
        if forget::claims_named(&detail)
            .iter()
            .any(|c| !live.contains(*c))
        {
            conn.execute("DELETE FROM reviews WHERE id = ?1", [id])?;
        }
    }
    let evidence: Vec<(String, String, String)> = conn
        .prepare("SELECT e.id, e.quote, a.kind FROM evidence e JOIN assertions a ON a.id = e.assertion_id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let clipped = know_core::evidence::MAX_QUOTE_CHARS;
    let excerpts: HashSet<String> = if evidence
        .iter()
        .any(|(_, q, k)| k == "link" && q.chars().count() == clipped)
    {
        conn.prepare("SELECT body FROM units")?
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|b| b.map(|b| know_core::evidence::clip_quote(&b)))
            .collect::<std::result::Result<_, _>>()?
    } else {
        HashSet::new()
    };
    let mut gone: Vec<NodeRef> = Vec::new();
    for (id, quote, kind) in evidence {
        let orphan =
            kind == "link" && quote.chars().count() == clipped && !excerpts.contains(&quote);
        if orphan || (!quote.trim().is_empty() && text_forgotten_in(conn, &quote)?) {
            gone.push(NodeRef::Evidence(id));
        }
    }
    if !gone.is_empty() {
        forget::cascade(conn, &gone, false, &[])?;
    }
    Ok(())
}

/// `text` without its paragraphs (between blank lines) and lines whose text was forgotten ([`text_forgotten_in`]).
fn without_forgotten(conn: &Connection, text: &str) -> Result<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim().is_empty() {
            out.push_str(lines[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < lines.len() && !lines[j].trim().is_empty() {
            j += 1;
        }
        if text_forgotten_in(conn, lines[i..j].concat().trim())? {
            // (and the blank line after it)
            if j < lines.len() {
                j += 1;
            }
        } else {
            for l in &lines[i..j] {
                if j - i == 1 || !text_forgotten_in(conn, l.trim())? {
                    out.push_str(l);
                }
            }
        }
        i = j;
    }
    Ok(out)
}

/// A text as a tombstone keeps it: as it was stored (secrets taken out, `clean_for_storage`) and folded. What forgetting
/// tombstones is the stored text; what a check is given is often the raw one (a note's paragraph, a Memória entry),
/// which with a secret in it would never match.
pub(crate) fn stored_form(text: &str) -> String {
    know_core::norm(&know_core::privacy::clean_for_storage(text).0)
}

/// Every form a cleaner of this or an earlier version may have stored `text` in, as a tombstone keeps it
/// ([`stored_form`]), this version's first. An earlier cleaner missed some of what this one takes out (a key with no
/// blank after it, a field in brackets): what it stored, and what forgetting keyed then, is the text with only some of
/// this cleaner's cuts made, the raw text among them. Forgetting keys only the stored text (the raw one is never kept),
/// so a check given a text (a note's paragraph, a proposal) looks each of them up: what she forgot before an upgrade of
/// the cleaner stays forgotten after it. Up to [`COMBINED_CUTS`] cuts are combined every way; past that, the text with
/// none, with all, and with all but one. (An earlier cleaner that cut a span this one cuts differently is not found.)
pub(crate) fn stored_forms(text: &str) -> Vec<String> {
    use know_core::privacy::MARK;
    let cleaned = know_core::privacy::clean_for_storage(text).0;
    let mut forms = vec![know_core::norm(&cleaned)];
    let mut add = |f: String| {
        if !forms.contains(&f) {
            forms.push(f);
        }
    };
    if cleaned == text {
        return forms;
    }
    // what this cleaner took out, in order: the text is the cleaned one's pieces with one cut between each two
    let pieces: Vec<&str> = cleaned.split(MARK).collect();
    let mut cuts: Vec<&str> = Vec::new();
    let mut at = pieces[0].len();
    let mut aligned = text.starts_with(pieces[0]);
    for (i, p) in pieces.iter().enumerate().skip(1) {
        if !aligned {
            break;
        }
        let found = if i + 1 == pieces.len() {
            // (the last piece ends the text)
            (text.ends_with(p) && text.len() - p.len() >= at).then(|| text.len() - p.len())
        } else {
            text[at..].find(p).map(|k| at + k)
        };
        match found {
            Some(k) => {
                cuts.push(&text[at..k]);
                at = k + p.len();
            }
            None => aligned = false,
        }
    }
    if !aligned {
        // (a cleaner that did more than cut: the raw text, as an earlier one that missed it all stored it)
        add(know_core::norm(text));
        return forms;
    }
    let n = cuts.len();
    let made: Vec<Vec<bool>> = if n <= COMBINED_CUTS {
        (0..1u32 << n)
            .map(|m| (0..n).map(|i| m >> i & 1 == 1).collect())
            .collect()
    } else {
        std::iter::once(vec![false; n])
            .chain((0..n).map(|skip| (0..n).map(|i| i != skip).collect()))
            .collect()
    };
    for made in made {
        let mut f = pieces[0].to_owned();
        for i in 0..n {
            f.push_str(if made[i] { MARK } else { cuts[i] });
            f.push_str(pieces[i + 1]);
        }
        add(know_core::norm(&f));
    }
    forms
}

/// How many of this cleaner's cuts in one text [`stored_forms`] combines every way (2^6 forms at most).
const COMBINED_CUTS: usize = 6;

pub(crate) fn tombstone_key(conn: &Connection, kind: &str, key: &str) -> Result<String> {
    let k: Vec<u8> = conn
        .prepare_cached("SELECT k FROM temp.kalango_tomb_key")?
        .query_row([], |r| r.get(0))?;
    // whitespace-only edits do not bring forgotten text back: runs of spaces fold to one, ends trimmed
    let key = key.split_whitespace().collect::<Vec<_>>().join(" ");
    Ok(know_core::hmac_sha256_hex(
        &k,
        format!("{kind}:{key}").as_bytes(),
    ))
}

fn tomb_key_path(db: &Path) -> PathBuf {
    let mut p = db.as_os_str().to_owned();
    p.push(".tombkey");
    PathBuf::from(p)
}

/// The tombstone key next to the database: exactly 32 bytes of a regular file, never through a symlink.
fn read_tomb_key(db: &Path) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let p = tomb_key_path(db);
    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)
    {
        Ok(mut f) => {
            let m = f.metadata()?;
            // a key readable by others is tightened through the open file (never through a path)
            if m.is_file() && m.permissions().mode() & 0o077 != 0 {
                f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            if !m.is_file() {
                return Err(StoreError::Refused(format!(
                    "{} is not a regular file",
                    p.display()
                )));
            }
            let mut k = Vec::new();
            f.read_to_end(&mut k)?;
            if k.len() != 32 {
                return Err(StoreError::Refused(format!(
                    "{} is not a tombstone key",
                    p.display()
                )));
            }
            Ok(Some(k))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            Err(StoreError::Refused(format!("{} is a symlink", p.display())))
        }
        Err(e) => Err(e.into()),
    }
}

/// 32 random bytes, 0600, created only if absent.
fn create_tomb_key(db: &Path) -> Result<Vec<u8>> {
    use std::io::{Read, Write};
    let mut k = vec![0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut k)?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(tomb_key_path(db))?;
    f.write_all(&k)?;
    f.sync_all()?;
    Ok(k)
}

const DOC_SELECT: &str =
    "SELECT id, vault_id, path, path_norm, inode, size, mtime_ns, sha256, kind, frontmatter_state,
    provenance, writer, taint, sensitivity, flags_json, entity_id FROM documents";

fn document_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentRow> {
    let flags: String = r.get(14)?;
    Ok(DocumentRow {
        id: r.get(0)?,
        vault_id: r.get(1)?,
        path: r.get(2)?,
        path_norm: r.get(3)?,
        inode: r.get::<_, i64>(4)? as u64,
        size: r.get::<_, i64>(5)? as u64,
        mtime_ns: r.get(6)?,
        sha256: r.get(7)?,
        kind: r.get(8)?,
        frontmatter_state: r.get(9)?,
        provenance: r.get(10)?,
        writer: r.get(11)?,
        taint: Taint::from_bits(r.get::<_, i64>(12)? as u8),
        sensitivity: sens(r.get(13)?),
        flags: serde_json::from_str(&flags).unwrap_or_default(),
        entity_id: r.get(15)?,
    })
}

fn vault_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<VaultRow> {
    Ok(VaultRow {
        id: r.get(0)?,
        root: r.get(1)?,
        instance_id: r.get(2)?,
        config_json: r.get(3)?,
        mode: r.get(4)?,
        last_scan_ns: r.get(5)?,
    })
}

/// Typed writes inside one transaction.
pub struct Tx<'a> {
    t: &'a Transaction<'a>,
}

impl Tx<'_> {
    /// What others see of an entity, if it exists: its name, its kind and its sensitivity level.
    pub fn entity_face(&self, id: &str) -> Result<Option<(String, String, i64)>> {
        Ok(self
            .query_conn()
            .query_row(
                "SELECT name, kind, sensitivity FROM entities WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    fn conn(&self) -> &Connection {
        self.t
    }

    fn clean_opt(&self, s: &Option<String>) -> Result<Option<String>> {
        s.as_deref().map(|x| self.clean(x)).transpose()
    }

    /// Secret redaction at the single choke point of every text column.
    fn clean(&self, s: &str) -> Result<String> {
        clean_in(self.conn(), s)
    }

    /// A property's value as kept ([`clean_property_value_in`]).
    fn clean_property_value(&self, key: &str, value_json: &str) -> Result<String> {
        clean_property_value_in(self.conn(), key, value_json)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn ensure_vault(
        &self,
        root: &str,
        instance_id: &str,
        config_json: &str,
        mode: &str,
    ) -> Result<i64> {
        self.conn().execute(
            "INSERT INTO vaults(root, instance_id, config_json, mode) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(root) DO UPDATE SET config_json = excluded.config_json",
            params![root, instance_id, config_json, mode],
        )?;
        Ok(self
            .conn()
            .query_row("SELECT id FROM vaults WHERE root = ?1", [root], |r| {
                r.get(0)
            })?)
    }

    pub fn set_vault_scanned(&self, vault_id: i64, at: Nanos) -> Result<()> {
        self.conn().execute(
            "UPDATE vaults SET last_scan_ns = ?2 WHERE id = ?1",
            params![vault_id, at],
        )?;
        Ok(())
    }

    pub fn document_id(&self, vault_id: i64, path: &str) -> Result<Option<i64>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id FROM documents WHERE vault_id = ?1 AND path = ?2",
                params![vault_id, path],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Inserts a document and its index rows. An existing document at the same path is first removed with
    /// everything derived from it (no tombstone: this is a re-read, not a forget).
    pub fn put_document(&self, d: &NewDocument) -> Result<i64> {
        // a name that holds a secret is refused: storing it under a cleaned name would break its identity
        if know_core::privacy::redact_secrets(&d.path).is_some() {
            return Err(StoreError::Refused("the file name holds a secret".into()));
        }
        // the excerpts she released from the note's quarantine stay hers when the note is read again: they follow it
        // to its new version (and go when it is forgotten)
        let mut released: Vec<String> = Vec::new();
        if let Some(old) = self.document_id(d.vault_id, &d.path)? {
            released = self
                .conn()
                .prepare(
                    "SELECT child_id FROM derivations
                     WHERE child_kind = 'unit' AND parent_kind = 'document' AND parent_id = ?1",
                )?
                .query_map([old.to_string()], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            self.conn().execute(
                "DELETE FROM derivations WHERE child_kind = 'unit' AND parent_kind = 'document' AND parent_id = ?1",
                [old.to_string()],
            )?;
            forget::cascade(self.conn(), &[NodeRef::Document(old)], false, &[])?;
        }
        // (the file's hash keyed: `Store::file_key`)
        let sha = file_key_in(self.conn(), &d.sha256)?;
        self.conn().execute(
            "INSERT INTO documents(vault_id, path, path_norm, inode, size, mtime_ns, sha256, line_ending, bom,
                final_newline, frontmatter_state, kind, provenance, writer, taint, scope, sensitivity, flags_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                d.vault_id,
                d.path,
                d.path_norm,
                d.inode as i64,
                d.size as i64,
                d.mtime_ns,
                sha,
                d.line_ending,
                d.bom,
                d.final_newline,
                d.frontmatter_state,
                d.kind,
                d.provenance.to_string(),
                d.writer,
                d.taint.bits() as i64,
                d.scope.to_string(),
                d.sensitivity.level(),
                serde_json::to_string(&d.flags).expect("flags"),
            ],
        )?;
        let id = self.conn().last_insert_rowid();
        for u in &released {
            self.conn().execute(
                "INSERT OR IGNORE INTO derivations(child_kind, child_id, parent_kind, parent_id)
                 VALUES ('unit', ?1, 'document', ?2)",
                params![u, id.to_string()],
            )?;
        }
        for p in &d.properties {
            // (the engine's check of a note it wrote, `kalango-hash`, is read from the file itself: never stored. It is
            // the plain SHA-256 of the body as the file has it, her edits of a merged mirror included, so stored it would
            // test a guess of a secret she typed, that every stored text has taken out)
            if p.key == GENERATED_HASH {
                continue;
            }
            self.conn().execute(
                "INSERT INTO properties(document_id, key, ord, type, value_json, span_start, span_end)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, self.clean(&p.key)?, p.ord as i64, p.ptype, self.clean_property_value(&p.key, &p.value_json)?, p.span.0 as i64, p.span.1 as i64],
            )?;
        }
        // the paragraphs she forgot are not indexed again, nor is what the parse found in them (a link, a tag, a block)
        let mut forgotten: Vec<(usize, usize)> = Vec::new();
        for u in &d.units {
            if let Some(span) = u.span {
                if !u.body.trim().is_empty() && forgotten_as(self.conn(), &["unit"], &u.body)? {
                    forgotten.push(span);
                }
            }
        }
        let in_forgotten = |s: usize, e: usize| forgotten.iter().any(|f| f.0 <= s && e <= f.1);
        for b in d
            .blocks
            .iter()
            .filter(|b| !in_forgotten(b.span.0, b.span.1))
        {
            self.conn().execute(
                "INSERT INTO blocks(document_id, block_ref, heading_path, kind, span_start, span_end, sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, self.clean_opt(&b.block_ref)?, self.clean(&b.heading_path)?, b.kind, b.span.0 as i64, b.span.1 as i64, file_key_in(self.conn(), &b.sha256)?],
            )?;
        }
        for l in d.links.iter().filter(|l| !in_forgotten(l.span.0, l.span.1)) {
            self.conn().execute(
                "INSERT INTO links(from_document, raw, kind, target_path, heading, block_ref, display, state,
                    span_start, span_end) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id,
                    self.clean(&l.raw)?,
                    l.kind,
                    self.clean_opt(&l.target_path)?,
                    self.clean_opt(&l.heading)?,
                    self.clean_opt(&l.block_ref)?,
                    l.display.as_deref().map(|s| self.clean(s)).transpose()?,
                    l.state,
                    l.span.0 as i64,
                    l.span.1 as i64
                ],
            )?;
        }
        for t in d
            .tags
            .iter()
            .filter(|t| !t.span_start.is_some_and(|s| in_forgotten(s, s)))
        {
            self.conn().execute(
                "INSERT INTO tags(document_id, tag, tag_norm, source, span_start) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, self.clean(&t.tag)?, self.clean(&t.tag_norm)?, t.source, t.span_start.map(|x| x as i64)],
            )?;
        }
        let now = now_ns();
        for u in &d.units {
            // what the person forgot is not indexed again, even when a copy is still in the vault
            if forgotten_as(self.conn(), &["unit"], &u.body)? && !u.body.trim().is_empty() {
                continue;
            }
            self.conn().execute(
                "INSERT INTO units(document_id, block_ref, title, body, scope, sensitivity, taint, provenance,
                    in_facts, span_start, span_end, created_ns) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    id,
                    self.clean_opt(&u.block_ref)?,
                    self.clean(&u.title)?,
                    self.clean(&u.body)?,
                    d.scope.to_string(),
                    u.sensitivity.raise(d.sensitivity).level(),
                    d.taint.union(u.taint).bits() as i64,
                    if u.foreign { "unknown".to_owned() } else { d.provenance.to_string() },
                    d.in_facts && !u.foreign,
                    u.span.map(|s| s.0 as i64),
                    u.span.map(|s| s.1 as i64),
                    now
                ],
            )?;
        }
        for q in &d.quarantine {
            // an excerpt the person forgot is not kept again (in any form a cleaner stored it: `stored_forms`)
            if forgotten_as(self.conn(), &["quarantine"], &q.excerpt)? {
                continue;
            }
            let ex = self.clean(&q.excerpt)?;
            self.conn().execute(
                "INSERT INTO quarantine(id, document_id, source_ref, reason, excerpt_sha256, excerpt, created_ns)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    know_core::ids::new_id("qua"),
                    id,
                    d.path,
                    q.reason,
                    know_core::sha256_hex(ex.as_bytes()),
                    ex,
                    now
                ],
            )?;
        }
        Ok(id)
    }

    /// A text unit that belongs to no vault document (a statement, an imported memory).
    pub fn insert_unit(
        &self,
        u: &NewUnit,
        scope: &know_core::Scope,
        provenance: Provenance,
        taint: Taint,
    ) -> Result<i64> {
        self.conn().execute(
            "INSERT INTO units(document_id, block_ref, title, body, scope, sensitivity, taint, provenance, in_facts,
                created_ns) VALUES (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
            params![
                self.clean_opt(&u.block_ref)?,
                self.clean(&u.title)?,
                self.clean(&u.body)?,
                scope.to_string(),
                u.sensitivity.level(),
                taint.bits() as i64,
                provenance.to_string(),
                now_ns()
            ],
        )?;
        Ok(self.conn().last_insert_rowid())
    }

    pub fn set_document_entity(&self, doc_id: i64, entity_id: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE documents SET entity_id = ?2 WHERE id = ?1",
            params![doc_id, entity_id],
        )?;
        Ok(())
    }

    /// Creates or updates an entity (stable `id`), its aliases and its name index. One that exists never becomes
    /// more open: its scope only narrows ([`know_core::Scope::narrower`]), its sensitivity and taint only grow.
    pub fn upsert_entity(&self, id: &str, e: &NewEntity) -> Result<()> {
        let now = now_ns();
        let name = self.clean(&e.name)?;
        self.conn().execute(
            &format!(
                "INSERT INTO entities(id, kind, name, scope, sensitivity, taint, prov_rank, created_ns, updated_ns)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, name = excluded.name,
                    scope = CASE WHEN {new} < {old} THEN excluded.scope ELSE scope END,
                    sensitivity = max(sensitivity, excluded.sensitivity), taint = taint | excluded.taint,
                    prov_rank = max(prov_rank, excluded.prov_rank), updated_ns = excluded.updated_ns",
                new = scope_openness_sql("excluded.scope"),
                old = scope_openness_sql("scope"),
            ),
            params![
                id,
                self.clean(&e.kind)?,
                name,
                e.scope.to_string(),
                e.sensitivity.level(),
                e.taint.bits() as i64,
                e.prov_rank as i64,
                now
            ],
        )?;
        self.conn()
            .execute("DELETE FROM aliases WHERE entity_id = ?1", [id])?;
        let mut names = vec![name];
        for a in &e.aliases {
            let a = self.clean(a)?;
            names.push(a.clone());
            self.conn().execute(
                "INSERT OR IGNORE INTO aliases(entity_id, alias, norm) VALUES (?1, ?2, ?3)",
                params![id, a, know_core::fold(&a)],
            )?;
        }
        self.conn()
            .prepare_cached(
                "INSERT INTO entity_names(entity_id, names) VALUES (?1, ?2)
                 ON CONFLICT(entity_id) DO UPDATE SET names = excluded.names WHERE names <> excluded.names",
            )?
            .execute(params![id, names.join(" | ")])?;
        Ok(())
    }

    /// How open a new fact about `entity` may be at most: the entity's scope when it is narrower than `scope`, its
    /// sensitivity when higher than `sensitivity` (a fact about someone kept apart is kept apart too). As given when
    /// the entity is not there.
    pub fn bounded_by_entity(
        &self,
        entity: &str,
        scope: &know_core::Scope,
        sensitivity: Sensitivity,
    ) -> Result<(know_core::Scope, Sensitivity)> {
        let row: Option<(String, i64)> = self
            .conn()
            .query_row(
                "SELECT scope, sensitivity FROM entities WHERE id = ?1",
                [entity],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((s, level)) => (
                match s.parse::<know_core::Scope>() {
                    Ok(there) => scope.narrower(&there),
                    // (a scope this build does not know: the narrowest)
                    Err(()) => know_core::Scope::Pending,
                },
                sensitivity.max(Sensitivity::from_level(level).unwrap_or(Sensitivity::Sensitive)),
            ),
            None => (scope.clone(), sensitivity),
        })
    }

    /// An agent's proposal that is not kept (it matches what the person forgot or turned down): only a review in
    /// her queue, with no text, that she dismisses (`agente_descartada`). To the agent it is like any proposal: an
    /// assertion-shaped id, counted in its limit and answered as a repeat until she reviews it. `(id, review)`.
    pub fn add_discarded_proposal(&self, agent: &str, key: &str) -> Result<(String, String)> {
        let id = know_core::ids::new_id("asr");
        let review = self.add_review(
            "fato",
            &id,
            &serde_json::json!({ "motivo": "agente_descartada", "agente": agent, "chave": key }),
        )?;
        Ok((id, review))
    }

    /// Creates the entity only when `id` is not there: one that exists (the person's) is never changed by it.
    /// Whether it was created.
    pub fn insert_entity_if_absent(&self, id: &str, e: &NewEntity) -> Result<bool> {
        let there: bool = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM entities WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if there {
            return Ok(false);
        }
        self.upsert_entity(id, e)?;
        Ok(true)
    }

    /// An agent's proposal the person is confirming (`confirmar`): out of [`know_core::Scope::Pending`] into `e.scope`, about
    /// `entity` (created when absent, never changed when there), and the pending stand-in it was about removed when
    /// nothing else refers to it.
    pub fn promote_proposal(&self, assertion: &str, entity: &str, e: &NewEntity) -> Result<()> {
        let pending = know_core::Scope::Pending.to_string();
        let (subject, scope, text, own_level): (String, String, String, i64) = self
            .conn()
            .query_row(
                "SELECT subject_id, scope, text, sensitivity FROM assertions WHERE id = ?1",
                [assertion],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(assertion.to_owned()))?;
        if scope != pending {
            return Err(StoreError::Refused(format!(
                "{assertion} is not a pending proposal"
            )));
        }
        // a name the person forgot never comes back through a proposal confirmed later, nor do words she forgot
        if self.name_forgotten(&e.name)? {
            return Err(StoreError::Refused(format!(
                "{assertion} is about a name the person forgot"
            )));
        }
        if self.text_forgotten(&text)? {
            return Err(StoreError::Refused(format!(
                "{assertion} says what the person forgot"
            )));
        }
        // a person's entity made by this confirmation is as hidden as the fact that makes it: one an agent may not
        // see would otherwise tell it, by its name alone, that a hidden fact about someone exists
        let mut made = e.clone();
        made.sensitivity = made
            .sensitivity
            .max(Sensitivity::from_level(own_level).unwrap_or(Sensitivity::Sensitive));
        self.insert_entity_if_absent(entity, &made)?;
        // (never more open than the person's entity it now is about)
        let (scope, level) = self.bounded_by_entity(entity, &e.scope, Sensitivity::Common)?;
        self.conn().execute(
            "UPDATE assertions SET subject_id = ?2, scope = ?3, sensitivity = max(sensitivity, ?4) WHERE id = ?1",
            params![assertion, entity, scope.to_string(), level.level()],
        )?;
        self.conn().execute(
            "DELETE FROM entities WHERE id = ?1 AND scope = ?2
               AND NOT EXISTS (SELECT 1 FROM assertions WHERE subject_id = ?1 OR object_id = ?1)",
            params![subject, pending],
        )?;
        Ok(())
    }

    /// An agent's proposal the person turned down: its text and its stand-in go (nothing the agent wrote is kept);
    /// its review keeps the decision, which stops the same proposal coming back. A confirmed one is left alone.
    pub fn drop_rejected_proposal(&self, assertion: &str) -> Result<()> {
        let pending = know_core::Scope::Pending.to_string();
        let subject: Option<String> = self
            .conn()
            .query_row(
                "SELECT subject_id FROM assertions WHERE id = ?1 AND scope = ?2",
                params![assertion, pending],
                |r| r.get(0),
            )
            .optional()?;
        let Some(subject) = subject else {
            return Ok(());
        };
        forget::cascade(
            self.conn(),
            &[NodeRef::Assertion(assertion.to_owned())],
            false,
            &[],
        )?;
        self.conn().execute(
            "DELETE FROM entities WHERE id = ?1 AND scope = ?2
               AND NOT EXISTS (SELECT 1 FROM assertions WHERE subject_id = ?1 OR object_id = ?1)",
            params![subject, pending],
        )?;
        Ok(())
    }

    pub fn add_derivation(&self, child: &NodeRef, parent: &NodeRef) -> Result<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO derivations(child_kind, child_id, parent_kind, parent_id) VALUES (?1, ?2, ?3, ?4)",
            params![child.kind(), child.id(), parent.kind(), parent.id()],
        )?;
        Ok(())
    }

    /// Inserts an assertion with its evidence; `parents` are the nodes it derives from. The taint is the union of
    /// its own, its evidence's and nothing less; the confidence is computed (§6.4).
    pub fn insert_assertion(
        &self,
        a: &NewAssertion,
        evidence: &[NewEvidence],
        parents: &[NodeRef],
    ) -> Result<String> {
        let id = know_core::ids::new_id("asr");
        // §14.4: the union of its own taint, its evidence's and its parents'
        let mut parent_taints = Vec::with_capacity(parents.len());
        for p in parents {
            parent_taints.push(node_taint(self.conn(), p)?);
        }
        let taint = know_core::provenance::derive_taint(
            a.taint,
            evidence.iter().map(|e| e.taint).chain(parent_taints),
        );
        let (object_id, object_value) = match &a.object {
            Object::Entity(e) => (Some(e.clone()), None),
            Object::Value(v) => (None, Some(self.clean(v)?)),
            Object::None => (None, None),
        };
        let sensitivity = a.sensitivity.raise(a.predicate.min_sensitivity());
        self.conn().execute(
            "INSERT INTO assertions(id, subject_id, predicate, label, object_id, object_value, text, status,
                confidence, valid_from, valid_to, recorded_ns, retracted_ns, scope, sensitivity, taint, kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                id,
                a.subject_id,
                a.predicate.as_str(),
                self.clean_opt(&a.label)?,
                object_id,
                object_value,
                self.clean(&a.text)?,
                Status::from(a.status).as_str(),
                a.validity.valid_from,
                a.validity.valid_to,
                if a.validity.recorded_ns == 0 { now_ns() } else { a.validity.recorded_ns },
                a.validity.retracted_ns,
                a.scope.to_string(),
                sensitivity.level(),
                taint.bits() as i64,
                a.kind.as_str()
            ],
        )?;
        for e in evidence {
            self.add_evidence(&id, e)?;
        }
        for p in parents {
            self.add_derivation(&NodeRef::Assertion(id.clone()), p)?;
        }
        recompute_confidence(self.conn(), &id)?;
        Ok(id)
    }

    pub fn add_evidence(&self, assertion_id: &str, e: &NewEvidence) -> Result<String> {
        let id = know_core::ids::new_id("evi");
        let quote = clip_quote(&self.clean(&e.quote)?);
        let w = confidence::weight(
            &EvidenceInput {
                source_key: e.source_ref.clone(),
                provenance: e.provenance,
                support: e.support,
                age_ns: 0,
            },
            Volatility::Stable,
        );
        self.conn().execute(
            "INSERT INTO evidence(id, assertion_id, source_kind, source_ref, quote, quote_sha256, source_sha256,
                provenance, taint, captured_ns, expires_ns, support, weight)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                assertion_id,
                e.source_kind.as_str(),
                self.clean(&e.source_ref)?,
                quote,
                know_core::sha256_hex(quote.as_bytes()),
                file_key_in(self.conn(), &e.source_sha256)?,
                e.provenance.to_string(),
                e.taint.bits() as i64,
                e.captured_ns,
                e.expires_ns,
                e.support,
                w
            ],
        )?;
        // the assertion's taint grows with its evidence
        self.conn().execute(
            "UPDATE assertions SET taint = taint | ?2 WHERE id = ?1",
            params![assertion_id, e.taint.bits() as i64],
        )?;
        Ok(id)
    }

    /// The candidate a person is shown before approving (read inside the transaction).
    pub fn candidate_parts(&self, id: &str) -> Result<(Status, AssertionKind, Taint, String)> {
        let (s, k, t, text): (String, String, i64, String) = self
            .conn()
            .query_row(
                "SELECT status, kind, taint, text FROM assertions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        Ok((
            Status::parse(&s).ok_or(RestoreError::BadProof("unknown status"))?,
            AssertionKind::parse(&k).ok_or(RestoreError::BadProof("unknown kind"))?,
            Taint::from_bits(t as u8),
            text,
        ))
    }

    /// Applies a person's approval to an assertion: the only write of `status = 'confirmed'`.
    pub fn approve(&self, id: &str, approval: know_core::Approval) -> Result<()> {
        let (status, kind, taint, text) = self.candidate_parts(id)?;
        let c = Candidate {
            id,
            status,
            kind,
            taint,
            text: &text,
        };
        let conf = approval.apply(&c)?;
        self.confirm(conf)
    }

    /// Writes a [`Confirmation`] (only [`know_core::Approval::apply`] makes one).
    pub fn confirm(&self, c: Confirmation) -> Result<()> {
        let (status, kind, taint, text) = self.candidate_parts(c.assertion_id())?;
        if !matches!(status, Status::Fact | Status::Hypothesis) {
            return Err(StoreError::Confirm(
                know_core::ConfirmError::AlreadyConfirmed,
            ));
        }
        // the proof must cover the text as stored now
        let p = c.proof();
        ApprovalProof::revalidate(Some(&p.to_json()), Some(p.at_ns()), &text, kind, taint)?;
        let n = self.conn().execute(
            "UPDATE assertions SET status = 'confirmed', approved_ns = ?2, approval_json = ?3
             WHERE id = ?1 AND status IN ('fact', 'hypothesis')",
            params![c.assertion_id(), p.at_ns(), p.to_json()],
        )?;
        if n != 1 {
            return Err(StoreError::NotFound(c.assertion_id().to_owned()));
        }
        Ok(())
    }

    /// "Lembre que…" typed by the person (§6.2 rule 4): the assertion is created as a fact and confirmed at once by
    /// her explicit request. `action` must come from [`know_core::PersonAction::remember_typed`], which already
    /// refused pasted or external content.
    pub fn remember(&self, action: know_core::PersonAction, a: &NewAssertion) -> Result<String> {
        if action.kind() != know_core::ActionKind::ExplicitRemember {
            return Err(StoreError::Refused(
                "remember needs the person's explicit request".into(),
            ));
        }
        let now = now_ns();
        let id = self.insert_assertion(
            a,
            &[NewEvidence {
                source_kind: know_core::evidence::SourceKind::PersonStatement,
                source_ref: "pessoa".into(),
                quote: a.text.clone(),
                source_sha256: know_core::sha256_hex(a.text.as_bytes()),
                provenance: Provenance::User,
                taint: Taint::NONE,
                captured_ns: now,
                expires_ns: None,
                support: 1.0,
            }],
            &[],
        )?;
        let (_, _, _, text) = self.candidate_parts(&id)?;
        self.approve(&id, know_core::Approval::new(action, &text))?;
        Ok(id)
    }

    pub fn add_review(
        &self,
        kind: &str,
        reference: &str,
        detail: &serde_json::Value,
    ) -> Result<String> {
        let id = know_core::ids::new_id("rev");
        self.conn().execute(
            "INSERT INTO reviews(id, kind, ref, detail_json, created_ns) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, kind, self.clean(reference)?, clean_json_in(self.conn(), &detail.to_string())?, now_ns()],
        )?;
        Ok(id)
    }

    /// A review about the note at `path` of vault `vault_id` (`doc:<path>`, with the vault: another vault can hold a
    /// note at the same path).
    pub fn add_doc_review(
        &self,
        kind: &str,
        vault_id: i64,
        path: &str,
        detail: &serde_json::Value,
    ) -> Result<String> {
        let id = self.add_review(kind, &format!("doc:{path}"), detail)?;
        self.conn().execute(
            "UPDATE reviews SET vault_id = ?2 WHERE id = ?1",
            params![id, vault_id],
        )?;
        Ok(id)
    }

    /// Records the SHA-256 of the confirmation token issued for a review (`None` clears it once used).
    pub fn set_review_token(&self, id: &str, token_sha256: Option<&str>) -> Result<()> {
        self.conn().execute(
            "UPDATE reviews SET token_sha256 = ?2 WHERE id = ?1",
            params![id, token_sha256],
        )?;
        Ok(())
    }

    /// The engine no longer has a note at `path`: its write record and the reviews that name it go.
    pub fn drop_vault_write(&self, vault_id: i64, path: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM reviews WHERE ref = ?1 AND (vault_id IS NULL OR vault_id = ?2)",
            params![format!("doc:{path}"), vault_id],
        )?;
        self.conn().execute(
            "DELETE FROM vault_writes WHERE vault_id = ?1 AND path = ?2",
            params![vault_id, path],
        )?;
        Ok(())
    }

    /// The entity a generated note written by the engine shows.
    pub fn set_vault_write_entity(&self, vault_id: i64, path: &str, entity_id: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE vault_writes SET entity_id = ?3 WHERE vault_id = ?1 AND path = ?2",
            params![vault_id, path, entity_id],
        )?;
        Ok(())
    }

    pub fn decide_review(&self, id: &str, decision: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE reviews SET state = 'decidido', decided_ns = ?2, decision = ?3 WHERE id = ?1",
            params![id, now_ns(), decision],
        )?;
        Ok(())
    }

    /// Text that gives orders, kept only for the person to see (never indexed, never sent to an agent).
    pub fn add_quarantine(
        &self,
        doc: Option<i64>,
        source_ref: &str,
        reason: &str,
        excerpt: &str,
    ) -> Result<String> {
        let id = know_core::ids::new_id("qua");
        let ex = self.clean(excerpt)?;
        self.conn().execute(
            "INSERT INTO quarantine(id, document_id, source_ref, reason, excerpt_sha256, excerpt, created_ns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, doc, self.clean(source_ref)?, reason, know_core::sha256_hex(ex.as_bytes()), ex, now_ns()],
        )?;
        Ok(id)
    }

    /// Records what the engine wrote at `path` (the next three-way merge base). A merged mirror holds her text, and
    /// with it maybe a secret she typed: the base keeps it with the secrets taken out, and the hash of what was
    /// written keyed (`Store::file_key`), so neither keeps the secret nor tests a guess of it.
    pub fn record_vault_write(&self, vault_id: i64, path: &str, bytes: &[u8]) -> Result<()> {
        let text = know_core::privacy::clean_for_storage(&String::from_utf8_lossy(bytes)).0;
        let blob = zstd::encode_all(text.as_bytes(), 3)?;
        let sha = file_key_in(self.conn(), &know_core::sha256_hex(bytes))?;
        self.conn().execute(
            "INSERT INTO vault_writes(vault_id, path, base_sha256, base_blob, written_ns) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(vault_id, path) DO UPDATE SET base_sha256 = excluded.base_sha256,
                base_blob = excluded.base_blob, written_ns = excluded.written_ns",
            params![vault_id, path, sha, blob, now_ns()],
        )?;
        Ok(())
    }

    pub fn move_vault_write(&self, vault_id: i64, from: &str, to: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE vault_writes SET path = ?3 WHERE vault_id = ?1 AND path = ?2",
            params![vault_id, from, to],
        )?;
        Ok(())
    }

    /// Removes a document that disappeared from the vault (no tombstone: the person deleted the file).
    pub fn remove_document(&self, doc_id: i64) -> Result<forget::ForgetReport> {
        forget::cascade(self.conn(), &[NodeRef::Document(doc_id)], false, &[])
    }

    /// [`Store::name_forgotten`] inside the transaction.
    pub fn name_forgotten(&self, name: &str) -> Result<bool> {
        name_forgotten_in(self.conn(), name)
    }

    /// [`Store::text_forgotten`] inside the transaction.
    pub fn text_forgotten(&self, text: &str) -> Result<bool> {
        text_forgotten_in(self.conn(), text)
    }

    pub fn is_tombstoned(&self, kind: &str, key: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_row(
                "SELECT 1 FROM tombstones WHERE key_sha256 = ?1",
                [tombstone_key(self.conn(), kind, key)?],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Raw access for the vault importer's own lookups inside the transaction (reads only).
    pub fn query_conn(&self) -> &Connection {
        self.conn()
    }
}

/// The taint of any node (0 when it has none or does not exist).
pub(crate) fn node_taint(conn: &Connection, n: &NodeRef) -> Result<Taint> {
    let (sql, id) = match n {
        NodeRef::Document(d) => ("SELECT taint FROM documents WHERE id = ?1", d.to_string()),
        NodeRef::Entity(e) => ("SELECT taint FROM entities WHERE id = ?1", e.clone()),
        NodeRef::Assertion(a) => ("SELECT taint FROM assertions WHERE id = ?1", a.clone()),
        NodeRef::Unit(u) => ("SELECT taint FROM units WHERE id = ?1", u.to_string()),
        NodeRef::Evidence(e) => ("SELECT taint FROM evidence WHERE id = ?1", e.clone()),
        NodeRef::Quarantine(_) => return Ok(Taint::NONE),
    };
    let t: Option<i64> = conn
        .prepare_cached(sql)?
        .query_row([id], |r| r.get(0))
        .optional()?;
    Ok(Taint::from_bits(t.unwrap_or(0) as u8))
}

/// Recomputes an assertion's confidence from its evidence (§6.4). Confirmed items keep their value.
pub(crate) fn recompute_confidence(conn: &Connection, id: &str) -> Result<()> {
    let status: String =
        conn.query_row("SELECT status FROM assertions WHERE id = ?1", [id], |r| {
            r.get(0)
        })?;
    let status = Status::parse(&status).unwrap_or(Status::Hypothesis);
    let now = now_ns();
    let mut st = conn.prepare_cached(
        "SELECT source_ref, provenance, support, captured_ns FROM evidence WHERE assertion_id = ?1",
    )?;
    let ev = st
        .query_map([id], |r| {
            let p: String = r.get(1)?;
            Ok(EvidenceInput {
                source_key: r.get(0)?,
                provenance: p.parse().unwrap_or(Provenance::Unknown),
                support: r.get(2)?,
                age_ns: now - r.get::<_, i64>(3)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let c = confidence::confidence(&ev, Volatility::Stable, 0.0, status).value;
    conn.execute(
        "UPDATE assertions SET confidence = ?2 WHERE id = ?1",
        params![id, c],
    )?;
    Ok(())
}
