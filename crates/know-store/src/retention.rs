//! Retention (docs/PLANO.md §6.2 rule 5, §6.7): expired evidence goes, unconfirmed hypotheses without new evidence
//! expire into the review bin, the context log keeps 30 days. Confirmed items never expire on their own.

use crate::{recompute_confidence, Result, Store};
use know_core::time::DAY;
use know_core::Nanos;
use rusqlite::params;

#[derive(Clone, Copy, Debug)]
pub struct RetentionPolicy {
    pub hypothesis_ttl_ns: Nanos,
    pub context_log_ttl_ns: Nanos,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            hypothesis_ttl_ns: 60 * DAY,
            context_log_ttl_ns: 30 * DAY,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct RetentionReport {
    pub expired_evidence: usize,
    pub expired_hypotheses: usize,
    pub context_log_deleted: usize,
}

impl Store {
    pub fn apply_retention(&mut self, now: Nanos, p: RetentionPolicy) -> Result<RetentionReport> {
        let rep = self.tx(|tx| {
            let c = tx.query_conn();
            let mut rep = RetentionReport::default();
            let mut st = c.prepare("SELECT DISTINCT assertion_id FROM evidence WHERE expires_ns IS NOT NULL AND expires_ns <= ?1")?;
            let touched: Vec<String> = st.query_map([now], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
            rep.expired_evidence =
                c.execute("DELETE FROM evidence WHERE expires_ns IS NOT NULL AND expires_ns <= ?1", [now])?;
            for a in &touched {
                recompute_confidence(c, a)?;
            }
            let cutoff = now - p.hypothesis_ttl_ns;
            // (an agent's proposal waiting for the person, in the pending scope, does not expire: it waits for her
            // in the queue, as one she discarded or forgot does — its facade never expires — and an agent that
            // proposes it again after the time must not tell the two apart. The pending limit per agent bounds them.)
            let mut st = c.prepare(
                "SELECT id FROM assertions a WHERE status = 'hypothesis' AND retracted_ns IS NULL AND recorded_ns <= ?1
                   AND scope <> ?2
                   AND NOT EXISTS (SELECT 1 FROM evidence e WHERE e.assertion_id = a.id AND e.captured_ns > ?1)",
            )?;
            let expired: Vec<String> = st
                .query_map(params![cutoff, know_core::Scope::Pending.to_string()], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            for id in &expired {
                c.execute("UPDATE assertions SET retracted_ns = ?2 WHERE id = ?1", params![id, now])?;
                tx.add_review("expirada", id, &serde_json::json!({ "motivo": "hipotese_sem_evidencia_nova" }))?;
            }
            rep.expired_hypotheses = expired.len();
            rep.context_log_deleted =
                c.execute("DELETE FROM context_log WHERE created_ns <= ?1", [now - p.context_log_ttl_ns])?;
            Ok(rep)
        })?;
        if rep.expired_evidence + rep.context_log_deleted > 0 {
            self.checkpoint_truncate()?;
        }
        Ok(rep)
    }
}
