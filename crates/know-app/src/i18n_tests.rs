//! The catalogs against the sources: every `tr("…")` / `trf("…", …)` literal has a pt-BR entry, no entry is
//! orphaned, and the placeholders survive the translation (docs/TELAS.md §8.1).

/// The string literals passed to `tr("…")` / `trf("…", …)` in the sources.
fn translatable_strings() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut found = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with("tests.rs") || name == "icon_data.rs" || name == "i18n.rs" {
            continue;
        }
        let src = std::fs::read_to_string(&f).unwrap();
        let b = src.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let Some(rest) = src.get(i..) else {
                i += 1;
                continue;
            };
            let hit = ["tr(", "trf("].iter().find(|p| rest.starts_with(**p));
            let prev_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
            if let (Some(p), true) = (hit, prev_ok) {
                let after = rest[p.len()..].trim_start();
                if let Some(body) = after.strip_prefix('"') {
                    let mut s = String::new();
                    let mut chars = body.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => match chars.next() {
                                Some('n') => s.push('\n'),
                                Some('\n') => {
                                    // a line continuation swallows the next line's indentation
                                    let mut peek = chars.clone();
                                    while peek.next().is_some_and(|c| c == ' ') {
                                        chars.next();
                                    }
                                }
                                Some(o) => s.push(o),
                                None => break,
                            },
                            c => s.push(c),
                        }
                    }
                    found.push((name.clone(), s));
                }
                i += p.len();
            } else {
                i += 1;
            }
        }
    }
    found
}

#[test]
fn every_translatable_string_has_a_pt_br_entry() {
    let catalog = crate::i18n::catalog(Some("pt_BR"));
    let found = translatable_strings();
    assert!(found.len() > 30, "the scan found only {}", found.len());
    let missing: Vec<_> = found
        .iter()
        .filter(|(_, s)| !catalog.contains_key(s))
        .collect();
    assert!(missing.is_empty(), "no pt-BR translation for: {missing:#?}");
}

#[test]
fn the_catalog_has_no_entry_nobody_uses() {
    let used: std::collections::HashSet<String> = translatable_strings()
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    let catalog = crate::i18n::catalog(Some("pt_BR"));
    let unused: Vec<_> = catalog.keys().filter(|k| !used.contains(*k)).collect();
    assert!(
        unused.is_empty(),
        "catalog entries without a tr(): {unused:#?}"
    );
}

#[test]
fn placeholders_survive_the_translation() {
    for (k, v) in crate::i18n::catalog(Some("pt_BR")) {
        let ph = |s: &str| {
            let mut p: Vec<String> = s
                .split('{')
                .skip(1)
                .filter_map(|x| x.split('}').next())
                .map(str::to_owned)
                .collect();
            p.sort();
            p
        };
        assert_eq!(ph(&k), ph(&v), "placeholders differ in {k:?}");
    }
}
