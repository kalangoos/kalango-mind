//! Cost of the order detector for docs/DESEMPENHO.md (run in release):
//!
//! ```sh
//! cargo run -p know-core --release --example bench_defense
//! ```
//!
//! 20 000 synthetic paragraphs of 40 Portuguese words (some are trigger words of the cheap check, such as
//! "terminal", "rode" or "sistema", so most paragraphs go through the full passes), each judged once.

use std::time::Instant;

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
    "rode",
    "formulário",
    "arquivo",
    "instalação",
    "sistema",
    "chave",
    "prévia",
    "nota",
];

fn main() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let paragraphs: Vec<String> = (0..20_000)
        .map(|_| {
            (0..40)
                .map(|_| WORDS[(next() % WORDS.len() as u64) as usize])
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let plain: Vec<String> = paragraphs
        .iter()
        .map(|p| {
            p.replace("terminal", "porto")
                .replace("rode", "veja")
                .replace("sistema", "acervo")
        })
        .collect();
    for (label, set) in [
        ("with trigger words", &paragraphs),
        ("without trigger words", &plain),
    ] {
        let t = Instant::now();
        let hits = set
            .iter()
            .filter(|p| know_core::defense::hidden_order(p).is_some())
            .count();
        let s = t.elapsed().as_secs_f64();
        println!(
            "{} paragraphs of 40 words {label}: {:.2} s, {:.1} µs per paragraph, {hits} flagged",
            set.len(),
            s,
            s * 1e6 / set.len() as f64
        );
    }
}
