//! Time and bitemporal validity (docs/PLANO.md §6.3).

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// Nanoseconds since the Unix epoch, UTC.
pub type Nanos = i64;

pub const SECOND: Nanos = 1_000_000_000;
pub const DAY: Nanos = 86_400 * SECOND;

pub fn now_ns() -> Nanos {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as Nanos)
        .unwrap_or(0)
}

/// Four instants of an assertion. `valid_*` is world time ("when was it true"), `recorded`/`retracted` is
/// record time ("when did the engine believe it").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Validity {
    pub valid_from: Option<Nanos>,
    pub valid_to: Option<Nanos>,
    pub recorded_ns: Nanos,
    pub retracted_ns: Option<Nanos>,
}

impl Validity {
    pub fn recorded_now() -> Self {
        Self {
            recorded_ns: now_ns(),
            ..Self::default()
        }
    }
    /// "What was true at `t`?" (world time). Unknown bounds do not exclude.
    pub fn valid_at(&self, t: Nanos) -> bool {
        self.valid_from.is_none_or(|f| f <= t) && self.valid_to.is_none_or(|e| t < e)
    }
    /// "What did the system believe at `t`?" (record time).
    pub fn believed_at(&self, t: Nanos) -> bool {
        self.recorded_ns <= t && self.retracted_ns.is_none_or(|r| t < r)
    }
}

/// Days since the epoch for a civil date (Howard Hinnant's algorithm), for `AAAA-MM-DD` values read as local dates
/// without zone (docs/OBSIDIAN.md §4.1).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses `AAAA-MM-DD` into nanoseconds at 00:00 (no zone conversion).
pub fn parse_date_ns(s: &str) -> Option<Nanos> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // a year far from now does not fit in nanoseconds (before 1678 or after 2262): not a date, never an overflow
    days_from_civil(y, m, d).checked_mul(DAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitemporal_queries_are_independent() {
        let v = Validity {
            valid_from: parse_date_ns("2019-01-01"),
            valid_to: parse_date_ns("2024-01-01"),
            recorded_ns: parse_date_ns("2025-06-01").unwrap(),
            retracted_ns: None,
        };
        let mar_2025 = parse_date_ns("2025-03-01").unwrap();
        // in 03/2025 it was no longer true, and the system did not know about it yet
        assert!(!v.valid_at(mar_2025));
        assert!(!v.believed_at(mar_2025));
        assert!(v.valid_at(parse_date_ns("2020-05-05").unwrap()));
        assert!(v.believed_at(parse_date_ns("2025-07-01").unwrap()));
    }

    #[test]
    fn civil_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(parse_date_ns("2026-13-01"), None);
        assert_eq!(parse_date_ns("26-01-01"), None);
        // out of the range of nanoseconds in an i64: refused, not wrapped
        for far in [
            "9999-12-31",
            "2999-01-01",
            "0000-01-01",
            "2263-01-01",
            "1600-01-01",
        ] {
            assert_eq!(parse_date_ns(far), None, "{far}");
        }
        assert!(parse_date_ns("2262-01-01").is_some() && parse_date_ns("1700-01-01").is_some());
    }
}
