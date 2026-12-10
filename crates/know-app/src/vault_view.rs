//! View model of "Sincronização do cofre": what the service really answered, turned into text, tones and rows.
//! Pure functions, tested without GTK, and the one typed call that reads the conflicts ([`conflicts`]). Nothing is
//! invented: what the service does not tell (the two versions of a conflict side by side, which files changed, the
//! engine's own notes) is `None` or "—" and the screen says so (docs/TELAS-PEDIDOS-SERVICO.md).

use std::path::Path;

use crate::api::ApiError;
use crate::daemon;
use crate::i18n::{tr, trf};
use crate::queue::{self, ReviewItem, Tab};
use crate::service::{call_json, StatsFull, SyncReport, VaultInfo};
use crate::vm::{Chip, Tone};

/// The outcome of the last `vault sync` the person asked for in this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Last {
    pub report: SyncReport,
    /// `HH:MM`, taken by the screen when the answer arrived.
    pub at: String,
}

/// Everything the screen knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub stats: Option<StatsFull>,
    /// `Some` when the service answered `vaults`; `None` (an older service, or not asked yet) = "not available yet".
    pub vaults: Option<Vec<VaultInfo>>,
    pub last: Option<Last>,
    pub reading: bool,
    /// The message of a failed call (engine stopped, error from the service).
    pub failure: Option<String>,
    /// The conflicts as the review queue holds them: `None` before the first answer, `Err` with the reason when the
    /// service could not be read.
    pub conflicts: Option<Result<Conflicts, String>>,
}

impl Model {
    pub fn vault_count(&self) -> u64 {
        self.stats.as_ref().map_or(0, |s| s.vaults)
    }

    /// The conflicts, when the service answered.
    pub fn known_conflicts(&self) -> Option<&Conflicts> {
        self.conflicts.as_ref().and_then(|c| c.as_ref().ok())
    }
}

// ---- conflicts

/// The review reason the vault import gives a note with git merge markers (kind `cofre`).
pub const MERGE_MARKERS: &str = "marcadores_de_merge";
/// The review kind of a conflict copy (Syncthing, Dropbox, Obsidian Sync names).
pub const CONFLICT_COPY: &str = "conflito";
/// The service's largest page of `reviews` (know_store::view::MAX_LIMIT).
const PAGE: usize = 500;
/// The `cofre` pages read at most to find the merge markers (the service has no filter by reason).
const PAGES_AT_MOST: usize = 10;

/// The conflicts of the vaults: the pending conflict copies (`conflito`) and the pending notes with git merge markers
/// (`cofre` with the reason `marcadores_de_merge`), as `reviews` lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conflicts {
    /// Oldest first (at most one page of each kind).
    pub items: Vec<ReviewItem>,
    /// How many there are: the service's own total of conflict copies plus the merge markers found.
    pub total: u64,
    /// `false` when not every `cofre` page was read: `total` is then the least there are.
    pub complete: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct ReviewsAnswer {
    total: u64,
    revisoes: Vec<ReviewItem>,
}

fn pending_of(sock: &Path, kind: &str, offset: usize) -> Result<ReviewsAnswer, ApiError> {
    let args = queue::reviews_args(Some(kind), PAGE, offset);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    call_json(sock, &args, daemon::timeout())
}

/// Reads the conflicts from the service: one page of conflict copies (their total is the service's) and the `cofre`
/// reviews page by page, keeping those with merge markers.
pub fn conflicts(sock: &Path) -> Result<Conflicts, ApiError> {
    let copies = pending_of(sock, CONFLICT_COPY, 0)?;
    let mut vault = Vec::new();
    let mut complete = false;
    for _ in 0..PAGES_AT_MOST {
        let a = pending_of(sock, "cofre", vault.len())?;
        let got = a.revisoes.len();
        vault.extend(a.revisoes);
        if got == 0 || vault.len() as u64 >= a.total {
            complete = true;
            break;
        }
    }
    Ok(gather(copies.total, copies.revisoes, &vault, complete))
}

/// The conflicts out of what `reviews` answered: the conflict copies and, of the `cofre` reviews, only the merge
/// markers; oldest first.
pub fn gather(
    copies_total: u64,
    copies: Vec<ReviewItem>,
    vault: &[ReviewItem],
    complete: bool,
) -> Conflicts {
    let mut items: Vec<ReviewItem> = copies
        .into_iter()
        .filter(|i| i.kind == CONFLICT_COPY)
        .collect();
    let markers: Vec<ReviewItem> = vault
        .iter()
        .filter(|i| i.kind == "cofre" && i.reason == MERGE_MARKERS)
        .cloned()
        .collect();
    let total = copies_total.max(items.len() as u64) + markers.len() as u64;
    items.extend(markers);
    items.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Conflicts {
        items,
        total,
        complete,
    }
}

/// The number of conflicts as the screen writes it: `3`, or `5 000+` when not every page was read.
pub fn conflicts_count(c: &Conflicts) -> String {
    if c.complete {
        group(c.total)
    } else {
        format!("{}+", group(c.total))
    }
}

/// One row of the "Conflitos" card: the note, why it is a conflict and where the review queue holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictRow {
    /// The review's id (what the queue opens).
    pub id: String,
    /// The queue's tab that lists it.
    pub tab: Tab,
    /// The note's path in the vault.
    pub title: String,
    /// The reason in words and the day it arrived.
    pub detail: String,
    /// Gold for a conflict copy, coral for merge markers (the design's warning icons).
    pub tone: Tone,
}

/// The rows of the card, oldest first, `at_most` of them.
pub fn conflict_rows(c: &Conflicts, at_most: usize) -> Vec<ConflictRow> {
    c.items
        .iter()
        .take(at_most)
        .map(|i| ConflictRow {
            id: i.id.clone(),
            tab: Tab::ALL
                .into_iter()
                .find(|t| *t != Tab::All && t.holds(&i.kind))
                .unwrap_or(Tab::All),
            title: match i.reference.strip_prefix("doc:") {
                Some(path) => crate::explore::shown(path),
                None => crate::explore::shown(&i.reference),
            },
            detail: queue::row_origin(i),
            tone: if i.kind == CONFLICT_COPY {
                Tone::Warn
            } else {
                Tone::Error
            },
        })
        .collect()
}

/// The line under the card's rows when it does not show them all ("2 more in the review queue").
pub fn more_conflicts(c: &Conflicts, shown: usize) -> Option<String> {
    let rest = c.total.saturating_sub(shown as u64);
    if rest == 0 {
        return None;
    }
    let n = if c.complete {
        group(rest)
    } else {
        format!("{}+", group(rest))
    };
    Some(if rest == 1 && c.complete {
        tr("1 more in the review queue").to_owned()
    } else {
        trf("{n} more in the review queue", &[("n", n)])
    })
}

/// The chip at the page's top right; None when there is no vault yet.
pub fn status_chip(m: &Model) -> Option<Chip> {
    if m.reading {
        let mut c = Chip::new(tr("Reading…"), Tone::Accent);
        c.icon = Some("spark");
        return Some(c);
    }
    if let Some(f) = &m.failure {
        let mut c = Chip::new(tr("Could not read"), Tone::Error);
        c.icon = Some("alert");
        c.tooltip = Some(f.clone());
        return Some(c);
    }
    if let Some(list) = &m.vaults {
        if list.iter().any(|v| !v.present) {
            let mut c = Chip::new(tr("Folder not found"), Tone::Error);
            c.icon = Some("alert");
            return Some(c);
        }
        let waiting: u64 = list
            .iter()
            .map(|v| v.counts.quarantine + v.counts.reviews_pending)
            .sum();
        if waiting > 0 {
            let mut c = Chip::new(
                trf("{n} waiting for you", &[("n", group(waiting))]),
                Tone::Warn,
            );
            c.icon = Some("alert");
            c.tooltip = Some(tr("Items in the review queue or in the quarantine").to_owned());
            return Some(c);
        }
        if list.iter().any(|v| v.last_scan.is_none()) {
            return Some(Chip::new(tr("Never read"), Tone::Muted));
        }
        if !list.is_empty() {
            let mut c = Chip::new(tr("Up to date"), Tone::Ok);
            c.icon = Some("check");
            return Some(c);
        }
    }
    if let Some(l) = &m.last {
        if !l.report.import.errors.is_empty() {
            let mut c = Chip::new(
                trf(
                    "{n} notes with an error",
                    &[("n", l.report.import.errors.len().to_string())],
                ),
                Tone::Warn,
            );
            c.icon = Some("alert");
            return Some(c);
        }
        let mut c = Chip::new(tr("Up to date"), Tone::Ok);
        c.icon = Some("check");
        c.tooltip = Some(trf("Read at {time}", &[("time", l.at.clone())]));
        return Some(c);
    }
    if m.vault_count() > 0 {
        return Some(Chip::new(tr("Imported"), Tone::Info));
    }
    None
}

/// The line under the title.
pub fn subtitle(m: &Model) -> String {
    match m.vault_count() {
        0 => tr("No vault imported yet.").to_owned(),
        1 => tr("Reads your notes without requiring Obsidian. The person's version always wins.").to_owned(),
        n => trf(
            "{n} vaults. Reads your notes without requiring Obsidian. The person's version always wins.",
            &[("n", n.to_string())],
        ),
    }
}

/// A folder the way the design writes it: the home folder as `~`.
pub fn tilde(path: &str, home: Option<&str>) -> String {
    match home.filter(|h| h.len() > 1) {
        Some(h) if path == h => "~".to_owned(),
        Some(h) => match path.strip_prefix(h).and_then(|r| r.strip_prefix('/')) {
            Some(rest) => format!("~/{rest}"),
            None => path.to_owned(),
        },
        None => path.to_owned(),
    }
}

/// How the engine uses a vault, in words (the service's `modo`).
pub fn mode_text(mode: &str, watched: bool) -> String {
    let m = match mode {
        "pasta_kalango" => tr("Your notes read only · the engine writes in Kalango/"),
        "leitura" => tr("Read only"),
        "notas_da_pessoa" => tr("Your notes, with kalango-* properties"),
        _ => tr("Vault folder"),
    };
    if watched {
        trf("{mode} · watching for changes", &[("mode", m.to_owned())])
    } else {
        m.to_owned()
    }
}

/// How the engine uses a vault, from its mode (`leitura`, `pasta_kalango`, `notas_da_pessoa`): your notes read only,
/// writes in `Kalango/`, `kalango-*` properties in your notes. `None` when the mode is not one the app knows.
pub fn policy(mode: &str) -> Option<[bool; 3]> {
    match mode {
        "leitura" => Some([true, false, false]),
        "pasta_kalango" => Some([true, true, false]),
        "notas_da_pessoa" => Some([false, true, true]),
        _ => None,
    }
}

/// The narrow window's line under "Cofre": the folder (or how many) and the state in words.
pub fn short_line(m: &Model) -> String {
    let n = m.vault_count();
    let one_root = m
        .vaults
        .as_ref()
        .filter(|v| v.len() == 1)
        .map(|v| v[0].root.clone())
        .filter(|r| !r.is_empty());
    let home = std::env::var("HOME").ok();
    let head = match (n, one_root) {
        (0, _) => return tr("No vault imported yet").to_owned(),
        (1, Some(root)) => tilde(&root, home.as_deref()),
        (1, None) => tr("1 vault").to_owned(),
        (n, _) => trf("{n} vaults", &[("n", n.to_string())]),
    };
    let mut out = match status_chip(m) {
        Some(c) => format!("{head} · {}", c.text.to_lowercase()),
        None => head,
    };
    // the design's "· 3 conflitos", only from the service's answer
    if let Some(c) = m.known_conflicts().filter(|c| c.total > 0) {
        let words = if c.total == 1 && c.complete {
            tr("1 conflict").to_owned()
        } else {
            trf("{n} conflicts", &[("n", conflicts_count(c))])
        };
        out = format!("{out} · {words}");
    }
    out
}

/// One of the four numbers of the left card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileData {
    pub name: &'static str,
    pub title: String,
    pub value: String,
    pub note: String,
    pub tone: Tone,
}

fn dash() -> String {
    "—".to_owned()
}

/// Files read (real, from `stats`: notes and attachments), new and changed in this session's last read, the conflicts (from the review
/// queue) and the engine's own notes ("not available yet": the service does not count them).
pub fn tiles(m: &Model) -> [TileData; 4] {
    let notes = m.stats.as_ref().map(|s| group(s.documents));
    let news = m
        .last
        .as_ref()
        .map(|l| l.report.import.added + l.report.import.changed);
    let (c_value, c_note, c_tone) = match &m.conflicts {
        Some(Ok(c)) => (
            conflicts_count(c),
            if c.total > 0 {
                tr("to resolve")
            } else {
                tr("none waiting")
            },
            if c.total > 0 {
                Tone::Warn
            } else {
                Tone::Neutral
            },
        ),
        Some(Err(_)) => (dash(), tr("could not read"), Tone::Muted),
        None => (dash(), tr("not read yet"), Tone::Muted),
    };
    [
        TileData {
            name: "tile-notes",
            // the service counts every file it read (notes, canvases, attachments) and does not tell the notes
            // apart (TELAS-PEDIDOS-SERVICO N16): the tile says files, as the first use's sentence does
            title: tr("Files").to_owned(),
            value: notes.unwrap_or_else(dash),
            note: tr("notes and attachments read").to_owned(),
            tone: Tone::Neutral,
        },
        TileData {
            name: "tile-new",
            title: tr("New and changed").to_owned(),
            value: news.map_or_else(dash, group),
            note: if news.is_some() {
                tr("in the last read")
            } else {
                tr("no read in this session")
            }
            .to_owned(),
            tone: Tone::Neutral,
        },
        TileData {
            name: "tile-conflicts",
            title: tr("Conflicts").to_owned(),
            value: c_value,
            note: c_note.to_owned(),
            tone: c_tone,
        },
        TileData {
            name: "tile-engine",
            title: tr("From the engine").to_owned(),
            value: dash(),
            note: tr("not available yet").to_owned(),
            tone: Tone::Muted,
        },
    ]
}

/// `1 284`: groups of three with a thin space, as the design writes numbers.
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// A row of "Última leitura": a tag, a title and what happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRow {
    pub tag: Chip,
    pub title: String,
    pub detail: String,
}

fn plural(n: u64, one: &str, many: &str) -> String {
    // `one` and `many` come already translated (each call site wraps them in `tr`)
    if n == 1 {
        one.to_owned()
    } else {
        many.replace("{n}", &group(n))
    }
}

/// The rows of what the last read did, from the service's own counts (it does not list the files: a request).
pub fn change_rows(r: &SyncReport) -> Vec<ChangeRow> {
    let i = &r.import;
    let mut rows = Vec::new();
    if i.added > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("new"), Tone::Ok),
            title: plural(i.added, tr("1 new note"), tr("{n} new notes")),
            detail: if i.assertions > 0 {
                trf("{n} links read as facts", &[("n", group(i.assertions))])
            } else {
                tr("read and indexed").to_owned()
            },
        });
    }
    if i.changed > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("changed"), Tone::Info),
            title: plural(i.changed, tr("1 changed note"), tr("{n} changed notes")),
            detail: tr("indexed again").to_owned(),
        });
    }
    if i.removed > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("deleted"), Tone::Neutral),
            title: plural(i.removed, tr("1 deleted note"), tr("{n} deleted notes")),
            detail: tr("their claims left the database").to_owned(),
        });
    }
    for (from, to) in &r.renamed {
        rows.push(ChangeRow {
            tag: Chip::new(tr("moved"), Tone::Neutral),
            title: format!("{from} → {to}"),
            detail: tr("note written by the engine, renamed").to_owned(),
        });
    }
    if i.quarantined > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("quarantine"), Tone::Error),
            title: plural(
                i.quarantined,
                tr("1 excerpt in quarantine"),
                tr("{n} excerpts in quarantine"),
            ),
            detail: tr("never goes to an agent").to_owned(),
        });
    }
    if i.reviews > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("review"), Tone::Accent),
            title: plural(
                i.reviews,
                tr("1 item in the review queue"),
                tr("{n} items in the review queue"),
            ),
            detail: tr("waiting for you").to_owned(),
        });
    }
    for (path, why) in &i.errors {
        rows.push(ChangeRow {
            tag: Chip::new(tr("error"), Tone::Error),
            title: path.clone(),
            detail: why.clone(),
        });
    }
    if i.unchanged > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("same"), Tone::Muted),
            title: plural(
                i.unchanged,
                tr("1 note unchanged"),
                tr("{n} notes unchanged"),
            ),
            detail: tr("already up to date").to_owned(),
        });
    }
    if i.ignored > 0 {
        rows.push(ChangeRow {
            tag: Chip::new(tr("ignored"), Tone::Muted),
            title: plural(i.ignored, tr("1 file ignored"), tr("{n} files ignored")),
            detail: tr("not notes (attachments, hidden folders)").to_owned(),
        });
    }
    rows
}

/// "17 mudanças" at the card's top right: new + changed + deleted + moved.
pub fn changes_total(r: &SyncReport) -> String {
    let n = r.import.added + r.import.changed + r.import.removed + r.renamed.len() as u64;
    plural(n, tr("1 change"), tr("{n} changes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::ImportCounts;

    fn stats(vaults: u64, documents: u64) -> StatsFull {
        StatsFull {
            vaults,
            documents,
            ..StatsFull::default()
        }
    }

    fn report(added: u64, changed: u64) -> SyncReport {
        SyncReport {
            import: ImportCounts {
                added,
                changed,
                ..ImportCounts::default()
            },
            renamed: vec![],
        }
    }

    #[test]
    fn the_policy_switches_follow_the_vault_mode() {
        assert_eq!(policy("pasta_kalango"), Some([true, true, false]));
        assert_eq!(policy("leitura"), Some([true, false, false]));
        assert_eq!(policy("notas_da_pessoa"), Some([false, true, true]));
        assert_eq!(policy(""), None);
    }

    #[test]
    fn without_a_vault_there_is_no_chip() {
        assert_eq!(status_chip(&Model::default()), None);
        let m = Model {
            stats: Some(stats(0, 0)),
            ..Model::default()
        };
        assert_eq!(status_chip(&m), None);
        assert_eq!(short_line(&m), "No vault imported yet");
    }

    #[test]
    fn a_folder_is_written_from_home_and_the_mode_in_words() {
        assert_eq!(tilde("/home/ana/Notas", Some("/home/ana")), "~/Notas");
        assert_eq!(tilde("/home/ana", Some("/home/ana")), "~");
        assert_eq!(
            tilde("/home/anabela/Notas", Some("/home/ana")),
            "/home/anabela/Notas"
        );
        assert_eq!(tilde("/srv/Notas", None), "/srv/Notas");
        assert_eq!(
            mode_text("pasta_kalango", true),
            "Your notes read only · the engine writes in Kalango/ · watching for changes"
        );
        assert_eq!(mode_text("outro", false), "Vault folder");
    }

    #[test]
    fn the_states_follow_what_really_happened() {
        let mut m = Model {
            stats: Some(stats(1, 51)),
            ..Model::default()
        };
        assert_eq!(status_chip(&m).unwrap().text, "Imported");
        m.last = Some(Last {
            report: report(1, 0),
            at: "02:00".into(),
        });
        let c = status_chip(&m).unwrap();
        assert_eq!((c.text.as_str(), c.tone), ("Up to date", Tone::Ok));
        m.last.as_mut().unwrap().report.import.errors = vec![("a.md".into(), "x".into())];
        assert_eq!(status_chip(&m).unwrap().tone, Tone::Warn);
        m.reading = true;
        assert_eq!(status_chip(&m).unwrap().text, "Reading…");
        m.reading = false;
        m.failure = Some("engine stopped".into());
        assert_eq!(status_chip(&m).unwrap().tone, Tone::Error);
    }

    #[test]
    fn the_service_s_vault_states_decide_the_chip() {
        use crate::service::VaultCounts;
        let vault = |present, scanned: bool, waiting| VaultInfo {
            present,
            last_scan: scanned.then(|| "2026-11-24T05:00:00Z".to_owned()),
            counts: VaultCounts {
                reviews_pending: waiting,
                ..VaultCounts::default()
            },
            ..VaultInfo::default()
        };
        let m = |v| Model {
            stats: Some(stats(1, 3)),
            vaults: Some(vec![v]),
            ..Model::default()
        };
        assert_eq!(
            status_chip(&m(vault(false, true, 0))).unwrap().text,
            "Folder not found"
        );
        assert_eq!(
            status_chip(&m(vault(true, true, 3))).unwrap().text,
            "3 waiting for you"
        );
        assert_eq!(
            status_chip(&m(vault(true, false, 0))).unwrap().text,
            "Never read"
        );
        assert_eq!(
            status_chip(&m(vault(true, true, 0))).unwrap().text,
            "Up to date"
        );
        // before the review queue answers, never a made-up number
        assert_eq!(tiles(&m(vault(true, true, 0)))[2].value, "—");
    }

    #[test]
    fn the_tiles_never_invent_a_number() {
        let m = Model {
            stats: Some(stats(1, 1284)),
            ..Model::default()
        };
        let t = tiles(&m);
        assert_eq!(t[0].value, "1\u{202f}284");
        assert_eq!(t[1].value, "—");
        assert_eq!(t[2].value, "—");
        assert_eq!(t[2].note, "not read yet");
        assert_eq!(t[3].value, "—");
        let m = Model {
            last: Some(Last {
                report: report(5, 2),
                at: "x".into(),
            }),
            ..m
        };
        assert_eq!(tiles(&m)[1].value, "7");
    }

    #[test]
    fn the_rows_come_from_the_counts_of_the_service() {
        let mut r = report(2, 1);
        r.import.removed = 1;
        r.import.quarantined = 1;
        r.import.errors = vec![("Casa/x.md".into(), "invalid utf-8".into())];
        r.renamed = vec![("A.md".into(), "B/A.md".into())];
        let rows = change_rows(&r);
        let tags: Vec<_> = rows.iter().map(|r| r.tag.text.as_str()).collect();
        assert_eq!(
            tags,
            ["new", "changed", "deleted", "moved", "quarantine", "error"]
        );
        r.import.unchanged = 40;
        assert_eq!(
            change_rows(&r)
                .iter()
                .filter(|x| x.tag.text == "same")
                .count(),
            1
        );
        r.import.unchanged = 0;
        assert_eq!(rows[0].title, "2 new notes");
        assert_eq!(rows[3].title, "A.md → B/A.md");
        assert_eq!(rows[5].detail, "invalid utf-8");
        assert_eq!(changes_total(&r), "5 changes");
        assert_eq!(changes_total(&report(1, 0)), "1 change");
        assert!(change_rows(&report(0, 0)).is_empty());
    }

    fn review(id: &str, kind: &str, reason: &str, at: &str, path: &str) -> ReviewItem {
        ReviewItem {
            id: id.into(),
            kind: kind.into(),
            state: "pendente".into(),
            reference: format!("doc:{path}"),
            reason: reason.into(),
            created_at: at.into(),
            ..ReviewItem::default()
        }
    }

    #[test]
    fn conflicts_are_the_conflict_copies_and_the_merge_markers_of_the_queue() {
        let copy = review(
            "rev-b",
            "conflito",
            "copia_de_conflito",
            "2026-11-24T10:12:00Z",
            "Trabalho/Orla.sync-conflict-20261124-101200-ABCDEFG.md",
        );
        let vault = [
            review(
                "rev-a",
                "cofre",
                "marcadores_de_merge",
                "2026-11-20T09:00:00Z",
                "Casa/Mudança.md",
            ),
            // other vault reviews are not conflicts
            review(
                "rev-c",
                "cofre",
                "links_ambiguos",
                "2026-11-19T09:00:00Z",
                "Casa/Links.md",
            ),
            review(
                "rev-d",
                "cofre",
                "afirmacoes_de_outra_instalacao",
                "2026-11-18T09:00:00Z",
                "Kalango/Orla.md",
            ),
        ];
        let c = gather(1, vec![copy], &vault, true);
        assert_eq!(c.total, 2);
        let ids: Vec<&str> = c.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["rev-a", "rev-b"], "oldest first");
        let rows = conflict_rows(&c, 10);
        assert_eq!(rows[0].title, "Casa/Mudança.md");
        assert_eq!(rows[0].tab, Tab::Vault);
        assert_eq!(rows[0].tone, Tone::Error);
        assert!(
            rows[0].detail.starts_with("git merge markers in the note"),
            "{}",
            rows[0].detail
        );
        assert_eq!(rows[1].tab, Tab::Conflicts);
        assert_eq!(rows[1].tone, Tone::Warn);
        assert!(rows[1].detail.starts_with("conflict copy of a note"));
        // the card shows some and says how many more the queue has
        assert_eq!(conflict_rows(&c, 1).len(), 1);
        assert_eq!(
            more_conflicts(&c, 1).as_deref(),
            Some("1 more in the review queue")
        );
        assert_eq!(more_conflicts(&c, 2), None);
        // the service's own total counts copies beyond the page it listed
        let many = gather(700, vec![], &[], true);
        assert_eq!(conflicts_count(&many), "700");
        // the vault pages were not all read: the least there are, never a closed number
        let partial = gather(0, vec![], &vault, false);
        assert_eq!(conflicts_count(&partial), "1+");
        assert_eq!(
            more_conflicts(&partial, 0).as_deref(),
            Some("1+ more in the review queue")
        );
    }

    #[test]
    fn the_conflicts_tile_and_the_short_line_come_from_the_service() {
        let mut m = Model {
            stats: Some(stats(1, 3)),
            ..Model::default()
        };
        assert_eq!(
            (tiles(&m)[2].value.as_str(), tiles(&m)[2].tone),
            ("—", Tone::Muted)
        );
        m.conflicts = Some(Err("engine stopped".into()));
        assert_eq!(tiles(&m)[2].value, "—");
        assert_eq!(tiles(&m)[2].note, "could not read");
        m.conflicts = Some(Ok(gather(0, vec![], &[], true)));
        assert_eq!(tiles(&m)[2].value, "0");
        assert_eq!(tiles(&m)[2].tone, Tone::Neutral);
        assert!(!short_line(&m).contains("conflict"));
        let copy = review("r1", "conflito", "copia_de_conflito", "x", "a.md");
        m.conflicts = Some(Ok(gather(3, vec![copy], &[], true)));
        let t = &tiles(&m)[2];
        assert_eq!(
            (t.value.as_str(), t.note.as_str(), t.tone),
            ("3", "to resolve", Tone::Warn)
        );
        assert!(
            short_line(&m).ends_with(" · 3 conflicts"),
            "{}",
            short_line(&m)
        );
    }

    #[test]
    fn numbers_group_in_threes() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(12345), "12\u{202f}345");
    }
}
