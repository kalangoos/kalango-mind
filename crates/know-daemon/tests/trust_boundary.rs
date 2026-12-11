//! The agents' slice is the trust boundary between the agents and the person (docs/PLANO.md §5.2, 14.10). The
//! tests move it with `KALANGO_KNOWD_AGENT_SLICE`; a released binary must never honour it, or whoever starts
//! `kalango-knowd` (or runs `kalango-mind`) picks who counts as the person. These tests fail if the variable can
//! come back into production by either road: a read outside the `test-hooks` gate, or a normal (non-dev) build
//! that turns `test-hooks` on.

use std::path::{Path, PathBuf};
use std::process::Command;

const VAR: &str = "KALANGO_KNOWD_AGENT_SLICE";
/// The same for kalangod's unit (whose requests must name their agent).
const BROKER_VAR: &str = "KALANGO_KNOWD_BROKER_UNIT";
const GATE: &str = "#[cfg(feature = \"test-hooks\")]";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn is_fn_line(line: &str) -> bool {
    let t = line.trim_start();
    ["fn ", "pub fn ", "pub(crate) fn "]
        .iter()
        .any(|p| t.starts_with(p))
}

#[test]
fn only_a_test_hooks_build_reads_the_agent_slice_variable() {
    read_only_behind_the_gate(VAR);
}

#[test]
fn only_a_test_hooks_build_reads_the_broker_unit_variable() {
    read_only_behind_the_gate(BROKER_VAR);
}

fn read_only_behind_the_gate(var: &str) {
    let root = workspace_root();
    let mut files = vec![];
    for c in std::fs::read_dir(root.join("crates")).unwrap() {
        let src = c.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    assert!(
        files.len() > 10,
        "the scan found the sources ({} files)",
        files.len()
    );

    // every mention in code (not in comments) of the shipped sources
    let mut reads = vec![];
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        for (i, l) in lines.iter().enumerate() {
            if l.contains(var) && !l.trim_start().starts_with("//") {
                reads.push((
                    f.strip_prefix(&root).unwrap().to_path_buf(),
                    i,
                    lines.clone(),
                ));
            }
        }
    }
    let places: Vec<String> = reads
        .iter()
        .map(|(f, i, _)| format!("{}:{}", f.display(), i + 1))
        .collect();
    assert_eq!(
        reads.len(),
        1,
        "{var} is read only in peer.rs, behind {GATE}; found at {places:?}"
    );
    let (file, i, lines) = &reads[0];
    assert_eq!(
        file,
        Path::new("crates/know-daemon/src/peer.rs"),
        "{places:?}"
    );
    // the function that reads it exists only in a test-hooks build
    let f = (0..=*i)
        .rev()
        .find(|&k| is_fn_line(&lines[k]))
        .expect("the read sits inside a function");
    assert!(f > 0, "{places:?}");
    assert_eq!(
        lines[f - 1].trim(),
        GATE,
        "the function that reads {var} ({}) must be compiled only with test-hooks",
        lines[f].trim()
    );
}

fn tree_lines_of_the_daemon(edges: &str) -> Vec<String> {
    let manifest = workspace_root().join("Cargo.toml");
    let out = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--locked",
            "--offline",
            "--workspace",
            "--prefix",
            "none",
        ])
        .args(["-e", edges, "-f", "{p} [{f}]", "--manifest-path"])
        .arg(&manifest)
        .output()
        .expect("cargo tree runs");
    assert!(
        out.status.success(),
        "cargo tree -e {edges} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("know-daemon "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn released_binaries_are_built_without_test_hooks() {
    // what Cargo resolves for a build without dev-dependencies (kalango-knowd and kalango-mind as shipped)
    let shipped = tree_lines_of_the_daemon("no-dev");
    assert!(!shipped.is_empty(), "know-daemon is in the workspace tree");
    for l in &shipped {
        assert!(
            !l.contains("test-hooks"),
            "a normal build turns test-hooks on, so the released binaries would honour {VAR}: {l}"
        );
    }
    // control: the same probe sees the feature where the tests' dev-dependency turns it on
    let tests = tree_lines_of_the_daemon("normal,build,dev");
    assert!(
        tests.iter().any(|l| l.contains("test-hooks")),
        "the probe must see test-hooks in a test build: {tests:?}"
    );
}
