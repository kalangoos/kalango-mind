#![allow(dead_code)]

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const INSTANCE: &str = "inst-81d0";

pub fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/corpus-cofre")
}

pub fn copy_tree(src: &Path, dst: &Path) {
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

/// A copy of the corpus vault in a temporary folder (tests never touch the repository's files).
pub fn vault() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let v = d.path().join("cofre");
    copy_tree(&corpus().join("cofre"), &v);
    (d, v)
}

/// Bytes and mtime of every file under `root`.
pub fn snapshot(root: &Path) -> BTreeMap<String, (Vec<u8>, i64, i64)> {
    let mut out = BTreeMap::new();
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, (Vec<u8>, i64, i64)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                walk(root, &p, out);
            } else if m.is_file() {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.insert(rel, (std::fs::read(&p).unwrap(), m.mtime(), m.mtime_nsec()));
            }
        }
    }
    walk(root, root, &mut out);
    out
}

pub fn store(dir: &Path) -> know_store::Store {
    know_store::Store::open(&dir.join("mind/mind.db")).unwrap()
}

pub fn import_opts() -> know_vault::import::ImportOptions {
    know_vault::import::ImportOptions {
        scope: know_core::Scope::Personal,
        mode: "pasta_kalango",
        instance_id: INSTANCE.into(),
    }
}
