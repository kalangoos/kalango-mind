//! Typed calls the vault, settings and honest-shell screens make. Same wire as `api.rs` (one JSON line in, one out);
//! kept apart so the screens of this slice add no line to the shared client. Every call is made from the worker.

use std::path::Path;

use crate::api::ApiError;
use crate::daemon;

/// Asks the service and parses the answer (`--json` goes first). `timeout` is [`daemon::timeout`] for a quick read.
pub fn call_json<T: serde::de::DeserializeOwned>(
    sock: &Path,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<T, ApiError> {
    let a = daemon::request(sock, &daemon::json_args(args), timeout)?;
    if !a.ok {
        return Err(ApiError::Service(if a.err.is_empty() {
            a.out
        } else {
            a.err
        }));
    }
    serde_json::from_str(&a.out).map_err(|e| ApiError::Broken(e.to_string()))
}

/// `stats --json` with every count the screens read (the shared `api::Stats` keeps only what the shell needs).
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StatsFull {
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
    pub tags: u64,
    pub tainted_units: u64,
    pub tombstones: u64,
    pub secrets_discarded: u64,
    pub reviews_pending: u64,
    pub quarantine: u64,
    pub db_bytes: u64,
}

pub fn stats(sock: &Path) -> Result<StatsFull, ApiError> {
    call_json(sock, &["stats"], daemon::timeout())
}

/// What `vault sync` did (`{"import": {...}, "renamed": [[from, to]]}`).
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SyncReport {
    pub import: ImportCounts,
    pub renamed: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ImportCounts {
    pub added: u64,
    pub changed: u64,
    pub unchanged: u64,
    pub removed: u64,
    pub ignored: u64,
    pub assertions: u64,
    pub quarantined: u64,
    pub reviews: u64,
    /// `(path, message)` of every note that could not be read.
    pub errors: Vec<(String, String)>,
}

/// `vault sync`: brings the database up to date with every known vault. It waits until the service finishes (no
/// progress is reported while it runs).
pub fn vault_sync(sock: &Path) -> Result<SyncReport, ApiError> {
    call_json(sock, &["vault", "sync"], daemon::LONG)
}

/// One vault of `vaults --json` (docs/TELAS-PEDIDOS-SERVICO.md C1, as the trilha S delivered it).
#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct VaultInfo {
    #[serde(alias = "raiz")]
    pub root: String,
    /// `leitura`, `pasta_kalango` or `notas_da_pessoa`.
    #[serde(alias = "modo")]
    pub mode: String,
    /// `ok`, `atencao` (something waits in the queue or the quarantine), `sem_escaneamento` or `ausente`.
    #[serde(alias = "estado")]
    pub state: String,
    /// RFC 3339 (UTC) of the last scan, when there was one.
    #[serde(alias = "ultimo_escaneamento")]
    pub last_scan: Option<String>,
    #[serde(alias = "presente")]
    pub present: bool,
    /// The service watches the folder (it runs as a service and the folder exists).
    #[serde(alias = "vigiado")]
    pub watched: bool,
    #[serde(alias = "contagens")]
    pub counts: VaultCounts,
}

#[derive(Clone, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct VaultCounts {
    #[serde(alias = "notas")]
    pub notes: u64,
    #[serde(alias = "trechos")]
    pub excerpts: u64,
    #[serde(alias = "notas_com_taint")]
    pub tainted_notes: u64,
    #[serde(alias = "quarentena")]
    pub quarantine: u64,
    #[serde(alias = "revisoes_pendentes")]
    pub reviews_pending: u64,
}

#[derive(serde::Deserialize)]
struct VaultsAnswer {
    cofres: Vec<VaultInfo>,
}

/// `vaults`: the vaults with their folder, mode, state and counts (only the person may ask).
pub fn vaults(sock: &Path) -> Result<Vec<VaultInfo>, ApiError> {
    call_json::<VaultsAnswer>(sock, &["vaults"], daemon::timeout()).map(|a| a.cofres)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vault_listing_parses_with_the_portuguese_keys() {
        let v: VaultsAnswer = serde_json::from_str(
            r#"{"api":1,"cofres":[{"id":1,"raiz":"/n/Notas","modo":"pasta_kalango","instancia":"i","ultimo_escaneamento":"2026-11-24T05:00:00Z",
                "estado":"atencao","presente":true,"vigiado":false,"contagens":{"notas":51,"trechos":90,"notas_com_taint":2,
                "quarentena":1,"revisoes_pendentes":5},"novo":1}]}"#,
        )
        .unwrap();
        let v = &v.cofres[0];
        assert_eq!(
            (
                v.root.as_str(),
                v.state.as_str(),
                v.counts.notes,
                v.counts.reviews_pending
            ),
            ("/n/Notas", "atencao", 51, 5)
        );
        assert_eq!(v.last_scan.as_deref(), Some("2026-11-24T05:00:00Z"));
        assert!(v.present && !v.watched);
    }

    #[test]
    fn the_real_sync_report_parses() {
        let r: SyncReport = serde_json::from_str(
            r#"{"import":{"added":51,"assertions":31,"changed":2,"errors":[["a.md","bad"]],"ignored":6,
                "quarantined":1,"removed":0,"reviews":5,"skipped_tombstoned":0,"unchanged":3,"vault_id":1},
                "renamed":[["Casa/A.md","Casa/B/A.md"]]}"#,
        )
        .unwrap();
        assert_eq!(r.import.added, 51);
        assert_eq!(r.import.errors, vec![("a.md".to_owned(), "bad".to_owned())]);
        assert_eq!(r.renamed[0].1, "Casa/B/A.md");
    }

    #[test]
    fn stats_full_reads_the_extra_counts_and_ignores_the_rest() {
        let s: StatsFull =
            serde_json::from_str(r#"{"tags":19,"tainted_units":1,"db_bytes":380928,"novo":1}"#)
                .unwrap();
        assert_eq!((s.tags, s.tainted_units, s.db_bytes), (19, 1, 380_928));
        assert_eq!(s.documents, 0);
    }
}
