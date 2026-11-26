//! FTS measurements for docs/DESEMPENHO.md (run in release):
//!
//! ```sh
//! cargo run -p know-store --release --example bench_fts -- <units> <folder for the temporary database>
//! ```
//!
//! Synthetic Portuguese-like text (Zipf-distributed vocabulary of 5 000 invented words, 60 words per unit, 10 units
//! per document), 1 000 queries of 1–3 terms drawn from the same distribution, limit 10, person scope. Prints
//! insertion time, size, search p50/p95/p99/max, forget latency and RSS (VmRSS/VmHWM from /proc/self/status).

use know_core::{Provenance, Scope, ScopeFilter, Sensitivity, Taint};
use know_store::{NewDocument, NewUnit, NodeRef, Store};
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn vocab(n: usize, r: &mut Rng) -> Vec<String> {
    const SYL: &[&str] = &[
        "ba", "ca", "da", "fa", "ga", "la", "ma", "na", "pa", "ra", "sa", "ta", "va", "ção", "ões",
        "lhe", "nho", "que", "gui", "bre", "cri", "dro", "fla", "glo", "pla", "tri", "vor", "zen",
        "mar", "sol", "ter", "por", "des", "con", "pro",
    ];
    let mut v: Vec<String> = Vec::with_capacity(n);
    let mut seen = std::collections::HashSet::new();
    while v.len() < n {
        let k = 2 + (r.next() % 3) as usize;
        let w: String = (0..k)
            .map(|_| SYL[(r.next() % SYL.len() as u64) as usize])
            .collect();
        if seen.insert(w.clone()) {
            v.push(w);
        }
    }
    v
}

/// Zipf(s = 1) by inverse CDF over precomputed weights.
struct Zipf(Vec<f64>);
impl Zipf {
    fn new(n: usize) -> Self {
        let mut acc = 0.0;
        let mut c = Vec::with_capacity(n);
        for i in 1..=n {
            acc += 1.0 / i as f64;
            c.push(acc);
        }
        let t = acc;
        Zipf(c.into_iter().map(|x| x / t).collect())
    }
    fn sample(&self, r: &mut Rng) -> usize {
        let u = r.unit();
        self.0.partition_point(|&x| x < u).min(self.0.len() - 1)
    }
}

fn rss() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|x| x.parse().ok())
            .unwrap_or(0)
    };
    (kb("VmRSS:"), kb("VmHWM:"))
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn idle(db: &str) {
    let (before, _) = rss();
    let st = Store::open(std::path::Path::new(db)).unwrap();
    let f = ScopeFilter::person(vec![Scope::Personal]);
    let t = Instant::now();
    let words = vocab(5_000, &mut Rng(0x9e37_79b9_7f4a_7c15));
    let n = st.search(&words[0], &f, 10).unwrap().len()
        + st.search(&format!("{} {}", words[1], words[2]), &f, 10)
            .unwrap()
            .len();
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let (after, hwm) = rss();
    println!("fresh process: RSS before open {before} KiB, after open + 2 queries {after} KiB (peak {hwm}); cold queries {ms:.2} ms ({n} hits)");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--idle") {
        return idle(&args[2]);
    }
    let units: usize = args.get(1).and_then(|x| x.parse().ok()).unwrap_or(100_000);
    let base = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_else(|| ".".into()));
    let dir = tempfile::tempdir_in(&base).unwrap();
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let words = vocab(5_000, &mut r);
    let z = Zipf::new(words.len());
    let (rss0, _) = rss();
    let mut st = Store::open(&dir.path().join("mind/mind.db")).unwrap();
    let (rss_open, _) = rss();
    let per_doc = 10;
    let t = Instant::now();
    let docs = units / per_doc;
    st.tx(|tx| {
        let v = tx.ensure_vault("/bench", "inst-bench", "{}", "pasta_kalango")?;
        for d in 0..docs {
            let units = (0..per_doc)
                .map(|_| {
                    let body: Vec<&str> =
                        (0..60).map(|_| words[z.sample(&mut r)].as_str()).collect();
                    NewUnit {
                        block_ref: None,
                        title: format!("Nota {d}"),
                        body: body.join(" "),
                        sensitivity: Sensitivity::Common,
                        span: None,
                        taint: Taint::NONE,
                        foreign: false,
                    }
                })
                .collect();
            tx.put_document(&NewDocument {
                vault_id: v,
                path: format!("n/{d}.md"),
                path_norm: format!("n/{d}.md"),
                inode: d as u64,
                size: 0,
                mtime_ns: 0,
                sha256: format!("{d:064}"),
                line_ending: "lf",
                bom: false,
                final_newline: true,
                frontmatter_state: "ausente",
                kind: "nota",
                provenance: Provenance::VaultOwn,
                writer: "pessoa".into(),
                taint: Taint::NONE,
                scope: Scope::Personal,
                sensitivity: Sensitivity::Common,
                flags: vec![],
                in_facts: true,
                properties: vec![],
                blocks: vec![],
                links: vec![],
                tags: vec![],
                units,
                quarantine: vec![],
            })?;
        }
        Ok(())
    })
    .unwrap();
    let insert_s = t.elapsed().as_secs_f64();
    st.checkpoint_truncate().unwrap();
    let size = std::fs::metadata(st.path()).unwrap().len();
    let (rss_ins, hwm_ins) = rss();
    // reopen: a fresh process view of the file
    drop(st);
    let st0 = Instant::now();
    let mut st = Store::open(&dir.path().join("mind/mind.db")).unwrap();
    let reopen_ms = st0.elapsed().as_secs_f64() * 1e3;
    let f = ScopeFilter::person(vec![Scope::Personal]);
    let t0 = Instant::now();
    let first = st.search(&words[3], &f, 10).unwrap().len();
    let first_ms = t0.elapsed().as_secs_f64() * 1e3;
    let (rss_idle, _) = rss();
    let mut lat = Vec::with_capacity(1000);
    let mut hits = 0usize;
    let mut recent = 0usize;
    for _ in 0..1000 {
        let k = 1 + (r.next() % 3) as usize;
        let q: Vec<&str> = (0..k).map(|_| words[z.sample(&mut r)].as_str()).collect();
        let q = q.join(" ");
        let t = Instant::now();
        let h = st.search(&q, &f, 10).unwrap();
        lat.push(t.elapsed().as_secs_f64() * 1e3);
        if h.first().is_some_and(|x| x.ranking == "recentes") {
            recent += 1;
        }
        hits += h.len();
    }
    let (rss_q, hwm_q) = rss();
    let mean = lat.iter().sum::<f64>() / lat.len() as f64;
    let (p50, p95, p99, max) = (
        pct(&mut lat, 0.5),
        pct(&mut lat, 0.95),
        pct(&mut lat, 0.99),
        pct(&mut lat, 1.0),
    );
    // forget 10 documents (10 units each), one transaction + optimize + checkpoint each
    let mut fl = Vec::new();
    for d in 0..10 {
        let id: i64 = st
            .conn()
            .query_row(
                "SELECT id FROM documents WHERE path = ?1",
                [format!("n/{}.md", (d * 97) % docs)],
                |r| r.get(0),
            )
            .unwrap();
        let t = Instant::now();
        st.forget(&NodeRef::Document(id)).unwrap();
        fl.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let (f50, fmax) = (pct(&mut fl, 0.5), pct(&mut fl, 1.0));
    println!("units={units} docs={docs} vocab=5000 words_per_unit=60");
    println!(
        "insert: {insert_s:.2} s ({:.0} units/s); db size after checkpoint: {:.1} MiB",
        units as f64 / insert_s,
        size as f64 / 1048576.0
    );
    println!(
        "reopen: {reopen_ms:.1} ms; first query after reopen: {first_ms:.2} ms ({first} hits)"
    );
    println!("search x1000 (1-3 terms, limit 10): mean {mean:.3} ms, p50 {p50:.3} ms, p95 {p95:.3} ms, p99 {p99:.3} ms, max {max:.3} ms; total hits {hits}; {recent} queries ordered by recency (all terms frequent)");
    println!("forget x10 (10 units each, with FTS optimize + WAL truncate): p50 {f50:.1} ms, max {fmax:.1} ms");
    drop(st);
    let out = std::process::Command::new(&args[0])
        .args(["--idle", &dir.path().join("mind/mind.db").to_string_lossy()])
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&out.stdout));
    println!(
        "RSS KiB (this process): start {rss0}, after open {rss_open}, after insert {rss_ins} (peak {hwm_ins}), reopened idle {rss_idle}, after queries {rss_q} (peak {hwm_q})"
    );
}
