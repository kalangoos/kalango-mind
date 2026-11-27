//! The cost of a search does not depend on how many times the term repeats inside one unit, and a search has a
//! time budget.

mod common;

use common::*;
use know_core::{Scope, ScopeFilter, Taint};
use std::time::{Duration, Instant};

/// CPU time used so far by this thread (`/proc/thread-self/schedstat`), so that other processes on a loaded machine do
/// not make these timing tests fail; wall time since the first call where `/proc` has no per-thread statistics.
fn cpu_now() -> Duration {
    let ns = std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok());
    match ns {
        Some(ns) => Duration::from_nanos(ns),
        None => {
            static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
            START.get_or_init(Instant::now).elapsed()
        }
    }
}

fn with_notes(bodies: &[String]) -> (tempfile::TempDir, know_store::Store) {
    let (d, mut s) = store();
    s.tx(|tx| {
        let v = tx.ensure_vault("/c", "i", "{}", "pasta_kalango")?;
        for (i, b) in bodies.iter().enumerate() {
            tx.put_document(&doc(
                v,
                &format!("n{i}.md"),
                &[b],
                Scope::Personal,
                Taint::NONE,
            ))?;
        }
        Ok(())
    })
    .unwrap();
    (d, s)
}

#[test]
fn a_one_megabyte_note_with_the_term_repeated_is_searched_in_milliseconds() {
    // shapes the critic found quadratic in FTS5's snippet(), ~1 MB each
    let shapes = [
        "palavra a ",
        "> > > > > > > > [!note] a\n",
        "```\na\n```\n",
        "![[a]] ",
        "<!-- a -->\n",
        "[[a]] ",
        "a:: b\n",
        "|a|b|c|\n",
        "#a ",
    ];
    let bodies: Vec<String> = shapes
        .iter()
        .map(|p| p.repeat(1_000_000 / p.len()))
        .collect();
    let (_d, s) = with_notes(&bodies);
    let person = ScopeFilter::person(vec![Scope::Personal]);
    let t = cpu_now();
    // a long budget: this test measures the cost of the search in CPU time, and the default budget is wall time
    // (a machine under load could run it out)
    let hits = s
        .search_within("a", &person, 10, Duration::from_secs(600))
        .unwrap();
    let took = cpu_now() - t;
    eprintln!("search of {} notes of 1 MB: {took:?}", shapes.len());
    assert_eq!(hits.len(), shapes.len());
    assert!(
        took < Duration::from_secs(1),
        "{} notes of 1 MB: {took:?}",
        shapes.len()
    );
    assert!(hits.iter().all(|h| h.snippet.len() < 2000));
}

#[test]
fn a_search_that_runs_out_of_its_budget_stops_with_an_error() {
    let (_d, s) = with_notes(&["palavra a b c ".repeat(1000)]);
    let person = ScopeFilter::person(vec![Scope::Personal]);
    assert!(s
        .search_within("palavra", &person, 10, Duration::from_secs(5))
        .is_ok());
    // an exhausted budget refuses the search every time, however small it is
    for _ in 0..50 {
        let e = s
            .search_within("palavra", &person, 10, Duration::ZERO)
            .unwrap_err();
        let msg = e.to_string();
        assert!(
            msg.contains("took too long") || msg.contains("demorou demais"),
            "{e}"
        );
    }
    // and the store is not left interrupted
    // (a long budget: the default one is wall time, and this only checks that the store is usable again)
    let again = s
        .search_within("palavra", &person, 10, Duration::from_secs(600))
        .unwrap();
    assert_eq!(again.len(), 1);
}

/// 120 000 small units, a quarter of them with both words: scoring them all takes on the order of 100 ms.
fn big_corpus() -> (tempfile::TempDir, know_store::Store) {
    let (d, s) = store();
    s.conn()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 120000)
             INSERT INTO units(title, body, scope, sensitivity, provenance, created_ns)
             SELECT 't' || i,
                    CASE WHEN i % 4 = 0 THEN 'alfa beta gama ' || i ELSE 'delta eco ' || i END,
                    'pessoal', 0, 'vault_own', i FROM n;",
        )
        .unwrap();
    (d, s)
}

#[test]
fn a_budget_of_a_few_milliseconds_cuts_a_slow_query_short() {
    let (_d, s) = big_corpus();
    let person = ScopeFilter::person(vec![Scope::Personal]);
    let t = cpu_now();
    s.search_within("alfa beta", &person, 10, Duration::from_secs(60))
        .unwrap();
    let full = cpu_now() - t;
    eprintln!("the whole query: {full:?}");
    assert!(
        full > Duration::from_millis(40),
        "the corpus is too small to prove an interrupt: {full:?}"
    );
    for budget in [Duration::from_millis(1), Duration::from_millis(5)] {
        let t = cpu_now();
        let e = s
            .search_within("alfa beta", &person, 10, budget)
            .unwrap_err();
        let took = cpu_now() - t;
        eprintln!("budget {budget:?}: back in {took:?}");
        let msg = e.to_string();
        assert!(
            msg.contains("took too long") || msg.contains("demorou demais"),
            "{e}"
        );
        // interrupted inside the query, not after it ran to the end
        assert!(
            took < full / 2,
            "budget {budget:?}: back after {took:?} of {full:?}"
        );
    }
    // not left interrupted
    // (a long budget: the default one is wall time, and this only checks that the store is usable again)
    let again = s
        .search_within("alfa beta", &person, 10, Duration::from_secs(600))
        .unwrap();
    assert_eq!(again.len(), 10);
}

/// Half of 120 000 units hold both words (so the search takes the "recent" path: a cheap first query), but only a
/// tenth of them are visible to the person: the loop that filters the candidates runs tens of thousands of small
/// statements one after the other.
fn filtered_corpus() -> (tempfile::TempDir, know_store::Store) {
    let (d, s) = store();
    s.conn()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 120000)
             INSERT INTO units(title, body, scope, sensitivity, provenance, created_ns)
             SELECT 't' || i,
                    CASE WHEN i % 2 = 0 THEN 'alfa beta gama ' || i ELSE 'delta eco ' || i END,
                    CASE WHEN i % 10 = 0 THEN 'pessoal' ELSE 'espaco:outro' END, 0, 'vault_own', i FROM n;",
        )
        .unwrap();
    (d, s)
}

#[test]
fn the_interrupt_is_repeated_until_the_search_stops() {
    // a single interrupt that lands between two statements of the candidate loop is lost, so a search that only
    // interrupted once would run to the end in some of these tries
    let (_d, s) = filtered_corpus();
    let person = ScopeFilter::person(vec![Scope::Personal]);
    let t = cpu_now();
    s.search_within("alfa beta", &person, 4000, Duration::from_secs(60))
        .unwrap();
    let full = cpu_now() - t;
    eprintln!("whole search: {full:?}");
    assert!(full > Duration::from_millis(80), "too small: {full:?}");
    for i in 0..1200 {
        let t = cpu_now();
        let r = s.search_within("alfa beta", &person, 4000, Duration::from_millis(5));
        let took = cpu_now() - t;
        assert!(r.is_err(), "try {i}: finished inside 5 ms?");
        assert!(
            took < full / 3,
            "try {i}: back after {took:?}, the whole search takes {full:?}"
        );
    }
}
