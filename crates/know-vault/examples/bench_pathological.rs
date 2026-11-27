//! One-line notes made of a single Markdown trigger repeated, to check that scanning, importing and forgetting a note
//! take time linear in its size (run in release):
//!
//! ```sh
//! cargo run -p know-vault --release --example bench_pathological -- <folder for temporary files> <bytes>... [-- name...]
//! ```
//!
//! For each pattern and size: scan, import and forget, plain and as a web clipping (a `source:` URL, so the order
//! detector runs too). The ratio of the full size to half of it should stay near 2.

use know_core::Scope;
use know_store::NodeRef;
use std::path::{Path, PathBuf};
use std::time::Instant;

const PATTERNS: &[(&str, &str)] = &[
    ("lbracket", "[ "),
    ("wikilink", "[[a]] "),
    ("wikilink_open", "[[a "),
    ("embed", "![[a]] "),
    ("embed_open", "![[a "),
    ("link", "[a](b) "),
    ("paren", "( "),
    ("paren_colon", "(a:: "),
    ("bracket_colon", "[a:: "),
    ("bracket_colon_close", "[a:: b] "),
    ("field_line", "a:: b "),
    ("hash", "# "),
    ("tag", "#tag "),
    ("tag_nested", "#a/b/c "),
    ("caret", "^ "),
    ("blockid", "^abc "),
    ("pipe", "| "),
    ("table", "|a|b| "),
    ("quote", "> "),
    ("percent", "%% "),
    ("percent_text", "%%a%% "),
    ("dashes", "--- "),
    ("backtick", "` "),
    ("fence", "``` "),
    ("dollar", "$ "),
    ("dollar_math", "$a$ "),
    ("dollar_paren", "$( "),
    ("dollar_curl", "$(curl x "),
    ("dollar_url", "$(curl http://e.example/x "),
    ("brace", "{ "),
    ("brace_json", "{\"a\":1} "),
    ("lt", "< "),
    ("html", "<b>a</b> "),
    ("star", "* "),
    ("bold", "**a** "),
    ("underscore", "_ "),
    ("emph", "_a_ "),
    ("alias", "[[a|b]] "),
    ("heading_link", "[[a#b]] "),
    ("block_link", "[[a#^b]] "),
    ("callout", "> [!note] "),
    ("task", "- [ ] "),
    ("md_link_url", "[a](http://e.example/x) "),
    ("autolink", "<http://e.example/x> "),
    ("url", "http://e.example/x "),
    ("curl", "curl "),
    ("html_open", "<b "),
    ("html_div", "<div hidden> "),
    ("md_open", "[a](b"),
    ("md_angle", "[a](<b "),
    ("md_paren", "[a](b c) "),
    ("comment_open", "<!-- "),
    ("math2", "$$ "),
    ("math_pair", "$a $ "),
    ("fm_dashes", "---\n"),
    ("heading", "# a\n"),
    ("quote_nl", "> a\n"),
    ("list", "- a\n"),
    ("task_nl", "- [ ] a ^b\n"),
    ("prop", "a:: b\n"),
    ("hash_inline", "a#b "),
    ("escape", "\\[ "),
    ("amp", "&amp; "),
];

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

/// Seconds to scan, import and forget one note; the note is `body` (after an optional front matter).
fn time_note(base: &Path, body: &str, clipping: bool) -> (f64, f64, f64) {
    let tmp = tempfile::tempdir_in(base).unwrap();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/corpus-cofre/cofre");
    let v = tmp.path().join("cofre");
    copy_tree(&corpus, &v);
    let rel = "Notas/Patologica.md";
    let head = if clipping {
        "---\nsource: https://exemplo.invalid/p\n---\n"
    } else {
        ""
    };
    std::fs::write(v.join(rel), format!("{head}{body}\n")).unwrap();
    let so = know_vault::ScanOptions::new("inst-81d0");
    let io = know_vault::import::ImportOptions {
        scope: Scope::Personal,
        mode: "pasta_kalango",
        instance_id: "inst-81d0".into(),
    };
    let mut st = know_store::Store::open(&tmp.path().join("mind/mind.db")).unwrap();
    let t = Instant::now();
    let s = know_vault::scan(&v, &so).unwrap();
    let scan = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let rep = know_vault::import::import(&mut st, &s, &io).unwrap();
    let import = t.elapsed().as_secs_f64();
    let doc = st.document_by_path(rep.vault_id, rel).unwrap().unwrap();
    let t = Instant::now();
    st.forget(&NodeRef::Document(doc.id)).unwrap();
    let forget = t.elapsed().as_secs_f64();
    (scan, import, forget)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = PathBuf::from(&args[0]);
    let (sizes, only): (Vec<&String>, Vec<&String>) = {
        let rest = &args[1..];
        match rest.iter().position(|a| a == "--") {
            Some(k) => (rest[..k].iter().collect(), rest[k + 1..].iter().collect()),
            None => (rest.iter().collect(), Vec::new()),
        }
    };
    let sizes: Vec<usize> = sizes.iter().map(|s| s.parse().unwrap()).collect();
    for (name, p) in PATTERNS {
        if !only.is_empty() && !only.iter().any(|o| *o == name) {
            continue;
        }
        for clipping in [false, true] {
            let mut line = format!("{name:20} {}", if clipping { "clip " } else { "plain" });
            let mut prev: Option<f64> = None;
            for &n in &sizes {
                let body = p.repeat(n / p.len() + 1);
                let (a, b, c) = time_note(&base, &body, clipping);
                let total = a + b + c;
                let ratio = prev.map_or(String::new(), |q| format!(" x{:.1}", total / q.max(1e-9)));
                line += &format!(
                    " | {}K scan={a:.3} import={b:.3} forget={c:.3}{ratio}",
                    n / 1000
                );
                prev = Some(total);
            }
            println!("{line}");
        }
    }
}
