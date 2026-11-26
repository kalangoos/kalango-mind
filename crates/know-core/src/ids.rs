//! Random identifiers (`ent-…`, `asr-…`, `inst-…`). Not secrets: uniqueness only.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn random_u64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_i64(crate::time::now_ns());
    h.write_u32(std::process::id());
    h.finish()
}

/// `prefix-` + 16 hex digits.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}-{:016x}", random_u64())
}

/// Short id for generated block references (`c-` + 6 hex digits, as in docs/OBSIDIAN.md §7).
pub fn short_claim_id() -> String {
    format!("c-{:06x}", random_u64() & 0xff_ffff)
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_distinct() {
        let a: std::collections::HashSet<_> = (0..1000).map(|_| super::new_id("ent")).collect();
        assert_eq!(a.len(), 1000);
        assert!(super::new_id("ent").starts_with("ent-"));
    }
}
