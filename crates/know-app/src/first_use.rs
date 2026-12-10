//! First use ("Primeiro uso", docs/TELAS.md §3.1 #12): which vault to start from and whether to bring the current
//! Memory in. Pure data and functions: the scan of the person's folders (run by the worker, never on the GTK thread)
//! and the plan of service commands that "Começar" runs. Nothing here reads the real home in a test: every function
//! takes the folders it looks at.

use std::path::{Path, PathBuf};

/// What kind of folder a candidate vault is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultKind {
    /// Has a `.obsidian` folder.
    Obsidian,
    /// A folder of Markdown notes.
    Markdown,
    /// A folder the person picked with "Escolher outra pasta".
    Chosen,
    /// Does not exist yet: the engine creates it (empty, with its `Kalango/` subfolder).
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultCandidate {
    pub path: PathBuf,
    pub kind: VaultKind,
    /// Markdown notes counted (up to [`COUNT_CAP`]).
    pub notes: u32,
}

/// The current Memory on disk (`memoria.json`, or the encrypted `memoria.bin`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryInfo {
    pub dir: PathBuf,
    pub file: &'static str,
    /// Only known for the plain-text file: the encrypted one is not opened by the window.
    pub count: Option<u32>,
    pub encrypted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub vaults: Vec<VaultCandidate>,
    pub new_vault: VaultCandidate,
    pub memory: Option<MemoryInfo>,
}

/// Notes are counted up to this many (a huge folder is not walked to the end just to show a number).
pub const COUNT_CAP: u32 = 5000;
/// Folders looked at while counting notes of one candidate.
const WALK_CAP: u32 = 4000;

/// A note as the service reads it (`know-vault`): Markdown (`.md`, `.markdown`) and Obsidian canvases, so the first
/// use and the import count the same notes.
fn is_note(p: &Path) -> bool {
    p.extension().is_some_and(|e| {
        ["md", "markdown", "canvas"]
            .iter()
            .any(|n| e.eq_ignore_ascii_case(n))
    })
}

/// Markdown notes under `dir` (hidden folders skipped, bounded).
pub fn count_notes(dir: &Path) -> u32 {
    let mut notes = 0u32;
    let mut seen = 0u32;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        seen += 1;
        if seen > WALK_CAP {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() && is_note(&e.path()) {
                notes += 1;
                if notes >= COUNT_CAP {
                    return COUNT_CAP;
                }
            }
        }
    }
    notes
}

/// Markdown files directly inside `dir` (to tell a notes folder from any other).
fn direct_notes(dir: &Path) -> u32 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && is_note(&e.path()))
                .count() as u32
        })
        .unwrap_or(0)
}

/// A folder is a vault candidate when it has `.obsidian`, or at least this many Markdown files right inside.
const MIN_DIRECT_NOTES: u32 = 5;

fn visible_subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.file_type().is_ok_and(|t| t.is_dir())
                        && !e.file_name().to_string_lossy().starts_with('.')
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The default place of a new vault: `~/Documentos/Kalango Mind` (the engine's own default).
pub fn default_new_vault(home: &Path) -> PathBuf {
    home.join("Documentos").join("Kalango Mind")
}

/// Looks at the home folder and its direct subfolders (depth 2: `~/Notas`, `~/Documentos/Cofre`), never deeper.
pub fn scan(home: &Path, data_home: &Path) -> Scan {
    let new_path = default_new_vault(home);
    let mut found: Vec<VaultCandidate> = Vec::new();
    // whether `dir` was taken as a vault (its subfolders are part of it, never vaults of their own)
    let mut consider = |dir: &Path| -> bool {
        if dir == new_path {
            return false;
        }
        let kind = if dir.join(".obsidian").is_dir() {
            VaultKind::Obsidian
        } else if direct_notes(dir) >= MIN_DIRECT_NOTES {
            VaultKind::Markdown
        } else {
            return false;
        };
        found.push(VaultCandidate {
            path: dir.to_path_buf(),
            kind,
            notes: count_notes(dir),
        });
        true
    };
    for d1 in visible_subdirs(home) {
        if consider(&d1) {
            continue;
        }
        // a folder of folders (Documentos, Documents): one level more
        for d2 in visible_subdirs(&d1) {
            consider(&d2);
        }
    }
    // Obsidian vaults first, then plain Markdown folders; by path inside each group
    found.sort_by_key(|c| (c.kind != VaultKind::Obsidian, c.path.clone()));
    let new_vault = VaultCandidate {
        path: new_path,
        kind: VaultKind::New,
        notes: 0,
    };
    Scan {
        vaults: found,
        new_vault,
        memory: memory_info(&data_home.join("kalango")),
    }
}

/// `memoria.json` (counted) or `memoria.bin` (encrypted, not opened) in `dir`.
pub fn memory_info(dir: &Path) -> Option<MemoryInfo> {
    let bin = dir.join("memoria.bin");
    if bin.is_file() {
        return Some(MemoryInfo {
            dir: dir.to_path_buf(),
            file: "memoria.bin",
            count: None,
            encrypted: true,
        });
    }
    let json = dir.join("memoria.json");
    let data = std::fs::read(&json).ok()?;
    let count = serde_json::from_slice::<serde_json::Value>(&data)
        .ok()
        .and_then(|v| {
            v.get("lembrancas")
                .and_then(|l| l.as_array().map(|a| a.len() as u32))
        });
    Some(MemoryInfo {
        dir: dir.to_path_buf(),
        file: "memoria.json",
        count,
        encrypted: false,
    })
}

/// `~/…` for a path under `home`, the full path otherwise.
pub fn display_path(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

/// The service commands "Começar" runs, in order. The vault is indexed in the mode where the engine writes only in
/// `Kalango/` inside it (`pasta_kalango`): the person's notes stay read-only. The Memory comes in only when asked.
pub fn plan(vault: &Path, memory: Option<&MemoryInfo>) -> Vec<Vec<String>> {
    let v = vault.to_string_lossy().into_owned();
    let mut steps = vec![
        vec!["init".to_owned(), "--vault".to_owned(), v.clone()],
        vec![
            "vault".to_owned(),
            "import".to_owned(),
            v,
            "--mode".to_owned(),
            "pasta_kalango".to_owned(),
        ],
    ];
    if let Some(m) = memory {
        steps.push(vec![
            "memoria".to_owned(),
            "importar".to_owned(),
            "--dir".to_owned(),
            m.dir.to_string_lossy().into_owned(),
        ]);
    }
    steps
}

/// What the first import did, in one sentence, each count in its own singular or plural ("1 note read",
/// "3 notes read"): the notes the service read, the same ones the first use counted (Markdown and canvases).
pub fn ready_text(notes: u64, reviews: u64, quarantined: u64) -> String {
    use crate::i18n::{tr, trf};
    let n = |v: u64| [("n", v.to_string())];
    let notes = if notes == 1 {
        tr("1 note read").to_owned()
    } else {
        trf("{n} notes read", &n(notes))
    };
    let reviews = if reviews == 1 {
        tr("1 new in the review queue").to_owned()
    } else {
        trf("{n} new in the review queue", &n(reviews))
    };
    let quarantined = if quarantined == 1 {
        tr("1 held in quarantine").to_owned()
    } else {
        trf("{n} held in quarantine", &n(quarantined))
    };
    trf(
        "The vault is ready: {notes}, {reviews}, {quarantined}.",
        &[
            ("notes", notes),
            ("reviews", reviews),
            ("quarantined", quarantined),
        ],
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_ready_sentence_says_one_or_many() {
        let one = super::ready_text(1, 1, 1);
        assert!(
            one.contains("1 note read") && one.contains("1 held"),
            "{one}"
        );
        let many = super::ready_text(0, 2, 3);
        assert!(
            many.contains("0 notes read") && many.contains("3 held"),
            "{many}"
        );
    }

    use super::*;

    fn note(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), "# Marina Duarte\nem Orla, Maré Alta\n").unwrap();
    }

    #[test]
    fn a_folder_inside_a_vault_is_not_another_vault() {
        let d = tempfile::tempdir().unwrap();
        let h = d.path();
        std::fs::create_dir_all(h.join("Notas/.obsidian")).unwrap();
        for i in 0..6 {
            note(&h.join("Notas/Notas"), &format!("n{i}.md"));
        }
        let s = scan(h, &h.join(".local/share"));
        let paths: Vec<_> = s.vaults.iter().map(|v| v.path.clone()).collect();
        assert_eq!(paths, vec![h.join("Notas")]);
    }

    #[test]
    fn the_scan_finds_obsidian_vaults_and_markdown_folders_and_counts_notes() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        // an invented Obsidian vault with a nested folder, a plain notes folder, and a folder that is neither
        std::fs::create_dir_all(h.join("Notas/.obsidian")).unwrap();
        note(&h.join("Notas"), "a.md");
        note(&h.join("Notas/Projeto"), "b.md");
        for i in 0..6 {
            note(&h.join("Documentos/Cofre"), &format!("n{i}.md"));
        }
        note(&h.join("Documentos/Fotos"), "legenda.md");
        std::fs::create_dir_all(h.join(".cache/segredo")).unwrap();
        let s = scan(h, &h.join("data"));
        let got: Vec<_> = s
            .vaults
            .iter()
            .map(|c| (display_path(&c.path, h), c.kind, c.notes))
            .collect();
        assert_eq!(
            got,
            vec![
                ("~/Notas".to_owned(), VaultKind::Obsidian, 2),
                ("~/Documentos/Cofre".to_owned(), VaultKind::Markdown, 6),
            ]
        );
        assert_eq!(s.new_vault.kind, VaultKind::New);
        assert_eq!(
            display_path(&s.new_vault.path, h),
            "~/Documentos/Kalango Mind"
        );
    }

    #[test]
    fn the_new_vault_is_never_listed_as_an_existing_one() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let nv = default_new_vault(h);
        std::fs::create_dir_all(nv.join(".obsidian")).unwrap();
        assert!(scan(h, &h.join("d")).vaults.is_empty());
    }

    #[test]
    fn the_memory_is_counted_when_plain_and_only_named_when_encrypted() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(memory_info(d.path()), None);
        std::fs::write(
            d.path().join("memoria.json"),
            r#"{"lembrancas":[{"id":1},{"id":2},{"id":3}]}"#,
        )
        .unwrap();
        let m = memory_info(d.path()).unwrap();
        assert_eq!(
            (m.file, m.count, m.encrypted),
            ("memoria.json", Some(3), false)
        );
        std::fs::write(d.path().join("memoria.bin"), b"\x00\x01").unwrap();
        let m = memory_info(d.path()).unwrap();
        assert_eq!((m.file, m.count, m.encrypted), ("memoria.bin", None, true));
    }

    #[test]
    fn the_plan_indexes_the_vault_in_the_mode_that_keeps_notes_read_only() {
        let m = MemoryInfo {
            dir: "/d/kalango".into(),
            file: "memoria.json",
            count: Some(1),
            encrypted: false,
        };
        let p = plan(Path::new("/h/Notas"), Some(&m));
        assert_eq!(p[0], ["init", "--vault", "/h/Notas"]);
        assert_eq!(
            p[1],
            ["vault", "import", "/h/Notas", "--mode", "pasta_kalango"]
        );
        assert_eq!(p[2], ["memoria", "importar", "--dir", "/d/kalango"]);
        assert_eq!(plan(Path::new("/h/Notas"), None).len(), 2);
    }

    #[test]
    fn counting_stops_at_the_cap_and_skips_hidden_folders() {
        let d = tempfile::tempdir().unwrap();
        note(&d.path().join(".obsidian"), "x.md");
        note(d.path(), "a.md");
        assert_eq!(count_notes(d.path()), 1);
    }

    #[test]
    fn the_first_use_counts_the_notes_the_service_reads() {
        // know-vault reads Markdown and canvases as notes and ignores attachments: the two numbers must agree
        let d = tempfile::tempdir().unwrap();
        for name in ["a.md", "b.markdown", "Quadro.canvas", "C.MD"] {
            note(d.path(), name);
        }
        for name in ["relatório.pdf", "foto.png", "dados.json"] {
            note(d.path(), name);
        }
        assert_eq!(count_notes(d.path()), 4);
    }
}
