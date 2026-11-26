//! Import measurements for docs/DESEMPENHO.md (run in release):
//!
//! ```sh
//! cargo run -p know-vault --release --example bench_import -- <synthetic notes> <folder for temporary files> [% web clippings]
//! ```
//!
//! 1. The corpus `testes/corpus-cofre/cofre` scanned and imported into a fresh database, 20 times.
//! 2. A synthetic vault of N notes (frontmatter with tags, 3 paragraphs, 5 wikilinks, block ids): first import,
//!    a re-sync with nothing changed, a re-sync after editing 1 % of the notes, then 1 000 searches. With a third
//!    argument, that share of the notes are web clippings (a `source:` URL), so the order detector runs on them.

use know_core::{Scope, ScopeFilter};
use std::path::{Path, PathBuf};
use std::time::Instant;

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

fn copy_tree(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), &to).unwrap();
        }
    }
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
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

fn opts(inst: &str) -> (know_vault::ScanOptions, know_vault::import::ImportOptions) {
    (
        know_vault::ScanOptions::new(inst),
        know_vault::import::ImportOptions {
            scope: Scope::Personal,
            mode: "pasta_kalango",
            instance_id: inst.into(),
        },
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args.get(1).and_then(|x| x.parse().ok()).unwrap_or(10_000);
    let base = PathBuf::from(args.get(2).cloned().unwrap_or_else(|| ".".into()));
    let clip_pct: usize = args.get(3).and_then(|x| x.parse().ok()).unwrap_or(0);
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/corpus-cofre/cofre");
    let (so, io) = opts("inst-81d0");

    // 1. corpus
    let (mut scan_ms, mut import_ms) = (Vec::new(), Vec::new());
    let mut files = 0;
    for i in 0..20 {
        let v = tmp.path().join(format!("corpus{i}"));
        copy_tree(&corpus, &v);
        let mut st = know_store::Store::open(&tmp.path().join(format!("db{i}/mind.db"))).unwrap();
        let t = Instant::now();
        let s = know_vault::scan(&v, &so).unwrap();
        scan_ms.push(t.elapsed().as_secs_f64() * 1e3);
        files = s.files.len();
        let t = Instant::now();
        know_vault::import::import(&mut st, &s, &io).unwrap();
        import_ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let (_, hwm_corpus) = rss();
    println!(
        "corpus ({files} files) x20: scan p50 {:.2} ms max {:.2} ms; import p50 {:.2} ms max {:.2} ms; peak RSS {hwm_corpus} KiB",
        pct(&mut scan_ms.clone(), 0.5),
        pct(&mut scan_ms, 1.0),
        pct(&mut import_ms.clone(), 0.5),
        pct(&mut import_ms, 1.0)
    );

    // 2. synthetic vault
    let root = tmp.path().join("sintetico");
    let mut r = Rng(0x2545_f491_4f6c_dd1d);
    let w = |r: &mut Rng, k: usize| -> String {
        (0..k)
            .map(|_| WORDS[(r.next() % WORDS.len() as u64) as usize])
            .collect::<Vec<_>>()
            .join(" ")
    };
    let t = Instant::now();
    for i in 0..n {
        let dir = root.join(format!("pasta{:02}", i % 50));
        std::fs::create_dir_all(&dir).unwrap();
        let links: Vec<String> = (0..5)
            .map(|_| format!("[[Nota {}]]", r.next() as usize % n))
            .collect();
        let text = format!(
            "---\n{}tags: [sintetica, {}]\nprazo: 2026-12-{:02}\n---\n# Nota {i}\n\n{} {}. ^p{i}\n\n{} {} #{}\n\n- {} {}\n- {}\n",
            if i % 100 < clip_pct {
                format!("source: https://exemplo.invalid/artigo/{i}\n")
            } else {
                String::new()
            },
            WORDS[i % WORDS.len()],
            1 + i % 28,
            w(&mut r, 40),
            links[0],
            w(&mut r, 30),
            links[1..3].join(" "),
            WORDS[(i * 7) % WORDS.len()],
            w(&mut r, 12),
            links[3],
            links[4]
        );
        std::fs::write(dir.join(format!("Nota {i}.md")), text).unwrap();
    }
    let gen_s = t.elapsed().as_secs_f64();
    let mut st = know_store::Store::open(&tmp.path().join("dbs/mind.db")).unwrap();
    let (rss_before, _) = rss();
    let t = Instant::now();
    let r1 = know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    let first_s = t.elapsed().as_secs_f64();
    let (rss_after, hwm) = rss();
    let size = std::fs::metadata(st.path()).unwrap().len();
    let t = Instant::now();
    let r2 = know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    let noop_s = t.elapsed().as_secs_f64();
    for i in (0..n).step_by(100) {
        let p = root.join(format!("pasta{:02}/Nota {i}.md", i % 50));
        let mut s = std::fs::read_to_string(&p).unwrap();
        s.push_str("\nLinha nova da pessoa.\n");
        std::fs::write(&p, s).unwrap();
    }
    let t = Instant::now();
    let r3 = know_vault::sync::sync(&mut st, &root, &so, &io).unwrap();
    let edit_s = t.elapsed().as_secs_f64();
    let f = ScopeFilter::person(vec![Scope::Personal]);
    let mut lat = Vec::new();
    let mut hits = 0;
    for _ in 0..1000 {
        let k = 1 + (r.next() % 2) as usize;
        let q = w(&mut r, k);
        let t = Instant::now();
        hits += st.search(&q, &f, 10).unwrap().len();
        lat.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let stats = st.stats().unwrap();
    println!("synthetic vault: {n} notes ({clip_pct} % web clippings) generated in {gen_s:.1} s");
    println!(
        "first import: {first_s:.2} s ({:.0} notes/s), {} units, {} link facts; db {:.1} MiB; RSS {rss_before} → {rss_after} KiB (peak {hwm})",
        n as f64 / first_s,
        stats.units,
        r1.import.assertions,
        size as f64 / 1048576.0
    );
    println!(
        "re-sync with nothing changed: {noop_s:.2} s (unchanged {})",
        r2.import.unchanged
    );
    println!(
        "re-sync after editing {} notes: {edit_s:.2} s (changed {})",
        n / 100,
        r3.import.changed
    );
    println!(
        "search x1000 on the synthetic vault: p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms, max {:.3} ms ({hits} hits)",
        pct(&mut lat, 0.5),
        pct(&mut lat, 0.95),
        pct(&mut lat, 0.99),
        pct(&mut lat, 1.0)
    );
}
