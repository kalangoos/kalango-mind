//! Confidence is computed, never declared by a model (docs/PLANO.md §6.4). Pure function; the steps of the
//! computation are returned so the "por quê?" can show them.
//!
//! ```text
//! weight(e)   = prior(provenance(e)) × support(e) × decay(age(e), volatility)
//! confidence  = 1 − Π (1 − weight(e))   over independent sources (the same source counts once: its best weight)
//!             × (1 − 0.5 × strongest still-valid contradiction)
//! caps        : hypothesis ≤ 0.85; only external sources ≤ 0.60
//! ```

use crate::epistemic::Status;
use crate::provenance::Provenance;
use crate::time::{Nanos, DAY};
use std::collections::BTreeMap;

pub const HYPOTHESIS_CAP: f64 = 0.85;
pub const EXTERNAL_ONLY_CAP: f64 = 0.60;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Volatility {
    /// No decay.
    Stable,
    /// Half-life 180 days (current project, job).
    Slow,
    /// Half-life 7 days (device state, recent routine).
    Fast,
}

impl Volatility {
    pub fn half_life_ns(self) -> Option<Nanos> {
        match self {
            Self::Stable => None,
            Self::Slow => Some(180 * DAY),
            Self::Fast => Some(7 * DAY),
        }
    }
}

#[derive(Clone, Debug)]
pub struct EvidenceInput {
    /// Identity of the source for independence (path of the note, URL, trace id…).
    pub source_key: String,
    pub provenance: Provenance,
    pub support: f64,
    pub age_ns: Nanos,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Explained {
    pub value: f64,
    pub steps: Vec<String>,
}

pub fn decay(age_ns: Nanos, v: Volatility) -> f64 {
    match v.half_life_ns() {
        None => 1.0,
        Some(h) => 0.5f64.powf(age_ns.max(0) as f64 / h as f64),
    }
}

pub fn weight(e: &EvidenceInput, v: Volatility) -> f64 {
    (e.provenance.prior() * e.support.clamp(0.0, 1.0) * decay(e.age_ns, v)).clamp(0.0, 1.0)
}

/// Confidence of an assertion. `contradiction` is the highest confidence among still-valid assertions that
/// contradict it (0 when none).
pub fn confidence(
    evidence: &[EvidenceInput],
    v: Volatility,
    contradiction: f64,
    status: Status,
) -> Explained {
    let mut steps = Vec::new();
    let mut best: BTreeMap<&str, f64> = BTreeMap::new();
    for e in evidence {
        let w = weight(e, v);
        steps.push(format!(
            "{}: prior {:.2} × support {:.2} × decay {:.2} = {:.3}",
            e.source_key,
            e.provenance.prior(),
            e.support,
            decay(e.age_ns, v),
            w
        ));
        let slot = best.entry(e.source_key.as_str()).or_insert(0.0);
        *slot = slot.max(w);
    }
    let miss: f64 = best.values().map(|w| 1.0 - w).product();
    let mut c = if best.is_empty() { 0.0 } else { 1.0 - miss };
    steps.push(format!(
        "{} independent source(s): 1 − Π(1 − w) = {c:.3}",
        best.len()
    ));
    if contradiction > 0.0 {
        c *= 1.0 - 0.5 * contradiction.clamp(0.0, 1.0);
        steps.push(format!(
            "contradiction {contradiction:.2}: × (1 − 0.5 × {contradiction:.2}) = {c:.3}"
        ));
    }
    if status == Status::Hypothesis && c > HYPOTHESIS_CAP {
        c = HYPOTHESIS_CAP;
        steps.push(format!("hypothesis cap {HYPOTHESIS_CAP}"));
    }
    if !evidence.is_empty()
        && evidence.iter().all(|e| e.provenance.is_external())
        && c > EXTERNAL_ONLY_CAP
    {
        c = EXTERNAL_ONLY_CAP;
        steps.push(format!("external-only cap {EXTERNAL_ONLY_CAP}"));
    }
    Explained {
        value: c.clamp(0.0, 1.0),
        steps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provenance::ExternalKind;

    fn ev(k: &str, p: Provenance, age_days: i64) -> EvidenceInput {
        EvidenceInput {
            source_key: k.into(),
            provenance: p,
            support: 1.0,
            age_ns: age_days * DAY,
        }
    }

    #[test]
    fn same_source_counts_once() {
        let one = confidence(
            &[ev("a", Provenance::VaultOwn, 0)],
            Volatility::Stable,
            0.0,
            Status::Fact,
        );
        let twice = confidence(
            &[
                ev("a", Provenance::VaultOwn, 0),
                ev("a", Provenance::VaultOwn, 0),
            ],
            Volatility::Stable,
            0.0,
            Status::Fact,
        );
        assert!((one.value - 0.80).abs() < 1e-9);
        assert_eq!(one.value, twice.value);
        let two = confidence(
            &[
                ev("a", Provenance::VaultOwn, 0),
                ev("b", Provenance::VaultOwn, 0),
            ],
            Volatility::Stable,
            0.0,
            Status::Fact,
        );
        assert!((two.value - 0.96).abs() < 1e-9);
    }

    #[test]
    fn caps_decay_and_contradiction() {
        let web = Provenance::External(ExternalKind::Web);
        let ext = confidence(
            &[ev("a", web, 0), ev("b", web, 0), ev("c", web, 0)],
            Volatility::Stable,
            0.0,
            Status::Fact,
        );
        assert_eq!(ext.value, EXTERNAL_ONLY_CAP);
        let hyp = confidence(
            &[ev("a", Provenance::User, 0), ev("b", Provenance::User, 0)],
            Volatility::Stable,
            0.0,
            Status::Hypothesis,
        );
        assert_eq!(hyp.value, HYPOTHESIS_CAP);
        // one half-life halves the weight
        let old = confidence(
            &[ev("a", Provenance::User, 7)],
            Volatility::Fast,
            0.0,
            Status::Fact,
        );
        assert!((old.value - 0.475).abs() < 1e-9);
        let contra = confidence(
            &[ev("a", Provenance::User, 0)],
            Volatility::Stable,
            1.0,
            Status::Fact,
        );
        assert!((contra.value - 0.475).abs() < 1e-9);
        assert!(contra.steps.iter().any(|s| s.contains("contradiction")));
        assert_eq!(
            confidence(&[], Volatility::Stable, 0.0, Status::Fact).value,
            0.0
        );
    }

    #[test]
    fn always_in_unit_interval() {
        let ps = [
            Provenance::User,
            Provenance::Unknown,
            Provenance::External(ExternalKind::Mail),
        ];
        for (i, p) in ps.iter().enumerate() {
            for s in [-1.0, 0.0, 0.5, 2.0] {
                for c in [-1.0, 0.0, 0.7, 3.0] {
                    let e = EvidenceInput {
                        source_key: i.to_string(),
                        provenance: *p,
                        support: s,
                        age_ns: -5,
                    };
                    let r = confidence(&[e], Volatility::Slow, c, Status::Fact).value;
                    assert!((0.0..=1.0).contains(&r));
                }
            }
        }
    }
}
