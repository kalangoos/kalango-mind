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
        let mut st = self.conn.prepare(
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
            .query_row(
                &format!("{DOC_SELECT} WHERE vault_id = ?1 AND path = ?2"),
                params![vault_id, path],
                document_row,
            )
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

    /// What the engine last wrote at `path` (decompressed), the base of the three-way merge.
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
    fn conn(&self) -> &Connection {
        self.t
    }

    fn clean_opt(&self, s: &Option<String>) -> Result<Option<String>> {
        s.as_deref().map(|x| self.clean(x)).transpose()
    }

    /// Secret redaction at the single choke point of every text column.
    fn clean(&self, s: &str) -> Result<String> {
        let (out, n) = clean_for_storage(s);
        if n > 0 {
            self.conn().execute(
                "INSERT INTO meta(key, value) VALUES ('secrets_discarded', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + ?1 AS TEXT)",
                [n.to_string()],
            )?;
        }
        Ok(out)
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
        if let Some(old) = self.document_id(d.vault_id, &d.path)? {
            forget::cascade(self.conn(), &[NodeRef::Document(old)], false, &[])?;
        }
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
                d.sha256,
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
        for p in &d.properties {
            self.conn().execute(
                "INSERT INTO properties(document_id, key, ord, type, value_json, span_start, span_end)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, p.key, p.ord as i64, p.ptype, self.clean(&p.value_json)?, p.span.0 as i64, p.span.1 as i64],
            )?;
        }
        for b in &d.blocks {
            self.conn().execute(
                "INSERT INTO blocks(document_id, block_ref, heading_path, kind, span_start, span_end, sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, self.clean_opt(&b.block_ref)?, self.clean(&b.heading_path)?, b.kind, b.span.0 as i64, b.span.1 as i64, b.sha256],
            )?;
        }
        for l in &d.links {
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
        for t in &d.tags {
            self.conn().execute(
                "INSERT INTO tags(document_id, tag, tag_norm, source, span_start) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, self.clean(&t.tag)?, self.clean(&t.tag_norm)?, t.source, t.span_start.map(|x| x as i64)],
            )?;
        }
        let now = now_ns();
        for u in &d.units {
            // what the person forgot is not indexed again, even when a copy is still in the vault
            if self.is_tombstoned("unit", &know_core::norm(&u.body))? && !u.body.trim().is_empty() {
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
            let ex = self.clean(&q.excerpt)?;
            // an excerpt the person forgot is not kept again
            if self.is_tombstoned("quarantine", &know_core::norm(&ex))? {
                continue;
            }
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

    /// Creates or updates an entity (stable `id`), its aliases and its name index.
    pub fn upsert_entity(&self, id: &str, e: &NewEntity) -> Result<()> {
        let now = now_ns();
        let name = self.clean(&e.name)?;
        self.conn().execute(
            "INSERT INTO entities(id, kind, name, scope, sensitivity, taint, prov_rank, created_ns, updated_ns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
             ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, name = excluded.name, scope = excluded.scope,
                sensitivity = max(sensitivity, excluded.sensitivity), taint = taint | excluded.taint,
                prov_rank = max(prov_rank, excluded.prov_rank), updated_ns = excluded.updated_ns",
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
                e.source_sha256,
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
            params![id, kind, self.clean(reference)?, self.clean(&detail.to_string())?, now_ns()],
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
            "DELETE FROM reviews WHERE ref = ?1",
            [format!("doc:{path}")],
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

    /// Records what the engine wrote at `path` (the next three-way merge base).
    pub fn record_vault_write(&self, vault_id: i64, path: &str, bytes: &[u8]) -> Result<()> {
        let blob = zstd::encode_all(bytes, 3)?;
        self.conn().execute(
            "INSERT INTO vault_writes(vault_id, path, base_sha256, base_blob, written_ns) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(vault_id, path) DO UPDATE SET base_sha256 = excluded.base_sha256,
                base_blob = excluded.base_blob, written_ns = excluded.written_ns",
            params![vault_id, path, know_core::sha256_hex(bytes), blob, now_ns()],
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
