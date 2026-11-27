//! The cost of a search does not depend on how many times the term repeats inside one unit, and a search has a
//! time budget.

mod common;

use common::*;
use know_core::{Scope, ScopeFilter, Taint};
use std::time::{Duration, Instant};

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
    let t = Instant::now();
    let hits = s.search("a", &person, 10).unwrap();
    let took = t.elapsed();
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
    let e = s
        .search_within("palavra", &person, 10, Duration::ZERO)
        .unwrap_err();
    let msg = e.to_string();
    assert!(
        msg.contains("took too long") || msg.contains("demorou demais"),
        "{e}"
    );
    // and the store is not left interrupted
    assert_eq!(s.search("palavra", &person, 10).unwrap().len(), 1);
}
