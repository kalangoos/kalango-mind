//! `neighbors` measurements for docs/DESEMPENHO.md (run in release):
//!
//! ```sh
//! cargo run -p know-daemon --release --example bench_neighbors -- <synthetic notes> <folder for temporary files> [manter]
//! ```
//!
//! The synthetic vault of `know-vault`'s `bench_import` (frontmatter, 3 paragraphs, 5 wikilinks per note, the same
//! words and seed: the same notes and links), imported once; then the whole command (`neighbors <entity> --json`, parse to JSON text included, as the
//! service runs it) from random notes, for the requests the app makes: the Explorer's focus (2 hops, 50 nodes), an
//! expansion (1 hop, 50 nodes), the focus with the edge filters (state and confidence), and the largest the service
//! allows (3 hops, 500 nodes).

use clap::Parser;
use know_core::Scope;
use know_daemon::commands::{self, Cli, Ctx};
use std::path::PathBuf;
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

const WORDS: &[&str] = &[
    "projeto",
    "prazo",
    "mapa",
    "orla",
    "reunião",
    "estudo",
    "entrega",
    "equipe",
    "biblioteca",
    "relatório",
    "cooperativa",
    "terminal",
    "atalho",
    "nota",
    "pessoa",
    "cidade",
    "rio",
    "ponte",
    "verde",
    "azul",
    "orçamento",
    "contrato",
    "revisão",
    "desenho",
    "planta",
    "bairro",
    "praça",
    "calçada",
    "árvore",
    "chuva",
    "drenagem",
    "licença",
    "parecer",
    "vistoria",
    "medição",
    "cronograma",
    "fornecedor",
    "material",
    "concreto",
    "madeira",
    "aço",
    "pintura",
    "iluminação",
    "poste",
    "sinalização",
    "ciclovia",
    "ônibus",
    "parada",
    "acesso",
    "rampa",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args.get(1).and_then(|x| x.parse().ok()).unwrap_or(10_000);
    let base = PathBuf::from(args.get(2).cloned().unwrap_or_else(|| ".".into()));
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let root = tmp.path().join("sintetico");
    let mut r = Rng(0x2545_f491_4f6c_dd1d);
    let w = |r: &mut Rng, k: usize| -> String {
        (0..k)
            .map(|_| WORDS[(r.next() % WORDS.len() as u64) as usize])
            .collect::<Vec<_>>()
            .join(" ")
    };
    for i in 0..n {
        let dir = root.join(format!("pasta{:02}", i % 50));
        std::fs::create_dir_all(&dir).unwrap();
        let links: Vec<String> = (0..5)
            .map(|_| format!("[[Nota {}]]", r.next() as usize % n))
            .collect();
        let text = format!(
            "---\ntags: [sintetica, {}]\nprazo: 2026-12-{:02}\n---\n# Nota {i}\n\n{} {}. ^p{i}\n\n{} {}\n\n- {} {}\n- {}\n",
            WORDS[i % WORDS.len()],
            1 + i % 28,
            w(&mut r, 40),
            links[0],
            w(&mut r, 30),
            links[1..3].join(" "),
            w(&mut r, 12),
            links[3],
            links[4]
        );
        std::fs::write(dir.join(format!("Nota {i}.md")), text).unwrap();
    }
    let mut st = know_store::Store::open(&tmp.path().join("db/mind.db")).unwrap();
    let inst = "inst-b3n7";
    let so = know_vault::ScanOptions::new(inst);
    let io = know_vault::import::ImportOptions {
        scope: Scope::Personal,
        mode: "pasta_kalango",
        instance_id: inst.into(),
    };
    let t = Instant::now();
    let rep = know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    println!(
        "synthetic vault: {n} notes, {} link facts, imported in {:.1} s",
        rep.import.assertions,
        t.elapsed().as_secs_f64()
    );
    let ents: Vec<String> = {
        let mut s = st
            .conn()
            .prepare("SELECT id FROM entities ORDER BY id")
            .unwrap();
        let rows = s.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    // the parts: the person's filter (every scope in the database) and the walk alone
    let mut parts = (Vec::new(), Vec::new());
    for _ in 0..200 {
        let t = Instant::now();
        let scopes = st.all_scopes().unwrap();
        parts.0.push(t.elapsed().as_secs_f64() * 1e3);
        let f = know_core::ScopeFilter::person(scopes);
        let id = ents[(r.next() % ents.len() as u64) as usize].clone();
        let t = Instant::now();
        let q = know_store::graph::NeighborQuery {
            hops: 2,
            limit: 50,
            max_edges: 2000,
            offset: 0,
            ..Default::default()
        };
        st.neighbors(&[id], &q, &f).unwrap();
        parts.1.push(t.elapsed().as_secs_f64() * 1e3);
    }
    println!(
        "parts x200: the person's filter (all_scopes) p50 {:.2} ms; the walk alone (2 hops, 50 nodes) p50 {:.2} ms, p95 {:.2} ms",
        pct(&mut parts.0, 0.5),
        pct(&mut parts.1.clone(), 0.5),
        pct(&mut parts.1, 0.95)
    );
    let ctx = Ctx::served_person();
    let filtered: &[&str] = &["--status", "fact,confirmed", "--min-confidence", "0.5"];
    for (hops, limit, runs, extra) in [
        (1u8, 50usize, 1000usize, &[][..]),
        (2, 50, 1000, &[][..]),
        (2, 50, 1000, filtered),
        (2, 500, 300, &[][..]),
        (3, 500, 300, &[][..]),
    ] {
        let mut lat = Vec::new();
        let (mut nodes, mut edges, mut bytes) = (0usize, 0usize, 0usize);
        for _ in 0..runs {
            let id = &ents[(r.next() % ents.len() as u64) as usize];
            let (h, l) = (hops.to_string(), limit.to_string());
            let mut a = vec![
                "kalango-mind",
                "--json",
                "neighbors",
                id,
                "--hops",
                &h,
                "--limit",
                &l,
                "--max-edges",
                "2000",
            ];
            a.extend_from_slice(extra);
            let cli = Cli::try_parse_from(a).unwrap();
            let t = Instant::now();
            let o = commands::execute(&cli, &mut st, &ctx);
            lat.push(t.elapsed().as_secs_f64() * 1e3);
            assert!(o.ok, "{}", o.err);
            let j: serde_json::Value = serde_json::from_str(&o.out).unwrap();
            nodes += j["nos"].as_array().unwrap().len();
            edges += j["arestas"].as_array().unwrap().len();
            bytes += o.out.len();
        }
        println!(
            "neighbors --hops {hops} --limit {limit}{} x{runs}: p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, max {:.2} ms; mean {:.0} nodes, {:.0} edges, {:.0} KB of JSON",
            if extra.is_empty() {
                String::new()
            } else {
                format!(" {}", extra.join(" "))
            },
            pct(&mut lat, 0.5),
            pct(&mut lat, 0.95),
            pct(&mut lat, 0.99),
            pct(&mut lat, 1.0),
            nodes as f64 / runs as f64,
            edges as f64 / runs as f64,
            bytes as f64 / runs as f64 / 1024.0
        );
    }
    // `manter` as the third argument keeps the vault and the database (the app's frame measurement reads them)
    if args.get(3).map(String::as_str) == Some("manter") {
        drop(st);
        println!("kept: {}", tmp.keep().display());
    }
}
