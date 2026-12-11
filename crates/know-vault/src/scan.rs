//! Reading a vault (docs/OBSIDIAN.md §2, §9): walk, ignore rules, per-file analysis. Reading never changes a byte
//! nor a `mtime` (files are opened read-only; nothing is written).

use crate::body::{self, Body, RawLink};
use crate::config::VaultConfig;
use crate::frontmatter::{self, FmState, Frontmatter};
use crate::resolve::{FileIndex, LinkState, Resolution};
use know_core::{ExternalKind, Provenance, Sensitivity, Taint};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub const MAX_NOTE_BYTES: u64 = 2 * 1024 * 1024;

/// Most records one note can leave in the database. Past a ceiling the note is not rejected: the units after the last one
/// kept go together into a single unit, the other records past it are dropped, and the note carries the flag
/// `limite_de_registros` (plus one `limite_*` flag for each ceiling it passed). Forgetting the note removes all of it as
/// usual.
pub const MAX_UNITS: usize = 10_000;
/// Units past `MAX_UNITS - UNIT_TAIL_ROOM` go together in groups of at most this many bytes (a unit is never cut: two
/// terms of the same block, or of two neighbouring lines in a group, are found together by the search).
pub const GROUP_MAX_BYTES: usize = 64 * 1024;
const UNIT_TAIL_ROOM: usize = 1_500;
/// Rows of the `blocks` table (and headings) per note.
pub const MAX_BLOCKS: usize = 20_000;
/// Links of the body, of the properties and of the inline fields, together.
pub const MAX_LINKS: usize = 20_000;
/// Tags per note.
pub const MAX_TAGS: usize = 5_000;
/// Block ids (`^id`) per note, and inline fields.
pub const MAX_BLOCK_IDS: usize = 5_000;
pub const MAX_FIELDS: usize = 5_000;
/// Aliases (names the note answers to) per note.
pub const MAX_ALIASES: usize = 5_000;
/// Quarantine items per note: the rest is joined into one.
pub const MAX_QUARANTINE: usize = 1_000;
pub const MAX_NOTES: usize = 20_000;
pub const KALANGO_DIR: &str = "Kalango/";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IgnoreReason {
    Config,
    Trash,
    UserIgnore,
    Templates,
    Hidden,
    OutsideSymlink,
    /// A symlinked folder whose target was already walked (a cycle or a second path to it).
    SymlinkAlreadyWalked,
    UnsupportedEncoding,
    /// The file name holds something shaped like a secret: never stored, not even its name.
    SecretInName,
}

impl IgnoreReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Config => "configuracao",
            Self::Trash => "lixeira",
            Self::UserIgnore => "userIgnoreFilters",
            Self::Templates => "pasta de modelos",
            Self::Hidden => "oculto",
            Self::OutsideSymlink => "link_simbolico_externo",
            Self::SymlinkAlreadyWalked => "link_simbolico_repetido",
            Self::UnsupportedEncoding => "codificacao_nao_suportada",
            Self::SecretInName => "nome_com_segredo",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    Note,
    Generated,
    Attachment,
    Canvas,
    Excalidraw,
    ConflictCopy,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "nota",
            Self::Generated => "gerada",
            Self::Attachment => "anexo",
            Self::Canvas => "canvas",
            Self::Excalidraw => "excalidraw",
            Self::ConflictCopy => "copia_de_conflito",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// This installation's id (`kalango-instancia` of the notes it generates).
    pub instance_id: String,
    /// The person confirmed indexing a vault with more than [`MAX_NOTES`] notes.
    pub allow_large: bool,
    pub max_notes: usize,
    pub max_note_bytes: u64,
}

impl ScanOptions {
    pub fn new(instance_id: &str) -> Self {
        Self {
            instance_id: instance_id.to_owned(),
            allow_large: false,
            max_notes: MAX_NOTES,
            max_note_bytes: MAX_NOTE_BYTES,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedLink {
    pub link: RawLink,
    pub res: Resolution,
}

#[derive(Clone, Debug)]
pub struct GeneratedInfo {
    pub kalango_id: Option<String>,
    pub instance: Option<String>,
    pub own: bool,
    pub hash_ok: bool,
    pub claims: Vec<String>,
    /// `kalango-estado` as written on disk: a mirror, never read as state.
    pub mirrored_state: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct CanvasInfo {
    pub files: Vec<String>,
    pub external: Vec<String>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct UnitText {
    pub block_ref: Option<String>,
    pub title: String,
    pub body: String,
    pub sensitivity: Sensitivity,
    pub span: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct Analysis {
    pub path: String,
    pub kind: FileKind,
    pub size: u64,
    pub inode: u64,
    pub mtime_ns: i64,
    pub sha256: String,
    pub line_ending: &'static str,
    pub bom: bool,
    pub final_newline: bool,
    pub trailing_spaces: bool,
    pub nfd: bool,
    pub body_empty: bool,
    pub frontmatter: Option<Frontmatter>,
    pub body: Body,
    pub tags: Vec<(String, &'static str, Option<usize>)>,
    pub aliases: Vec<String>,
    pub links: Vec<ResolvedLink>,
    pub property_links: Vec<(String, ResolvedLink)>,
    pub field_links: Vec<(String, ResolvedLink)>,
    pub flags: Vec<String>,
    pub provenance: Provenance,
    pub taint: Taint,
    pub writer: String,
    pub quarantine: Vec<(&'static str, String)>,
    pub generated: Option<GeneratedInfo>,
    /// The entity a mirror of this installation shows (`kalango-id`), wherever the note is: one she moved or copied out
    /// of `Kalango/` is hers (never written by the engine), but is read as the database keeps that entity
    /// (`import::MirrorOf`), never as its words alone say.
    pub mirror_id: Option<String>,
    pub canvas: Option<CanvasInfo>,
    pub open_in_obsidian: bool,
    pub units: Vec<UnitText>,
    pub sensitivity: Sensitivity,
    /// Name of the entity this note stands for (`…` when the file name of external content gives orders).
    pub entity_name: String,
    /// Properties of external content that give orders: quarantined, never stored.
    pub blocked_properties: Vec<String>,
}

impl Analysis {
    pub fn fm_state(&self) -> FmState {
        self.frontmatter
            .as_ref()
            .map(|f| f.state)
            .unwrap_or(FmState::Absent)
    }
    /// The engine may edit `kalango-*` properties of this note (with the option on).
    pub fn properties_editable(&self) -> bool {
        matches!(self.kind, FileKind::Note | FileKind::Generated)
            && matches!(self.fm_state(), FmState::Ok | FmState::Absent)
            && !self.flags.iter().any(|f| f == "marcadores_de_merge")
    }
    /// Why the engine must never write this file, if so.
    pub fn never_write(&self) -> Option<&'static str> {
        if self.kind == FileKind::Excalidraw {
            return Some("dado_de_plugin");
        }
        if self.flags.iter().any(|f| f == "marcadores_de_merge") {
            return Some("marcadores_de_merge");
        }
        if self.generated.as_ref().is_some_and(|g| !g.own) {
            return Some("outra_instalacao");
        }
        if self.kind == FileKind::ConflictCopy {
            return Some("copia_de_conflito");
        }
        None
    }
    pub fn stem(&self) -> &str {
        let name = self.path.rsplit('/').next().unwrap_or(&self.path);
        name.strip_suffix(".md").unwrap_or(name)
    }
}

#[derive(Debug)]
pub struct VaultScan {
    pub root: PathBuf,
    pub config: VaultConfig,
    pub files: Vec<Analysis>,
    pub ignored: Vec<(String, IgnoreReason)>,
    /// Files that could not be read (permission, I/O): listed, the rest goes on.
    pub errors: Vec<(String, String)>,
    pub index: FileIndex,
}

impl VaultScan {
    pub fn file(&self, path: &str) -> Option<&Analysis> {
        self.files.iter().find(|f| f.path == path)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error(
        "the vault has {notes} notes (more than {max}): indexing needs the person's confirmation"
    )]
    NeedsConfirmation { notes: usize, max: usize },
    #[error("vault folder: {0}")]
    Io(#[from] std::io::Error),
}

fn is_note_path(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    l.ends_with(".md") || l.ends_with(".markdown")
}

/// Syncthing (`*.sync-conflict-AAAAMMDD-HHMMSS-*.md`), Dropbox-like `* (conflicted copy …).md` and Obsidian Sync
/// style `* (Conflict …).md` names (the last one not verified).
pub fn is_conflict_copy(name: &str) -> bool {
    if let Some(k) = name.find(".sync-conflict-") {
        let rest = &name[k + 15..];
        let b = rest.as_bytes();
        return b.len() > 16
            && b[..8].iter().all(u8::is_ascii_digit)
            && b[8] == b'-'
            && b[9..15].iter().all(u8::is_ascii_digit);
    }
    let l = name.to_lowercase();
    l.contains(" (conflicted copy") || l.contains(" (conflict ")
}

struct Walker<'a> {
    root: PathBuf,
    cfg: &'a VaultConfig,
    visited: HashSet<PathBuf>,
    files: Vec<(String, PathBuf)>,
    ignored: Vec<(String, IgnoreReason)>,
    errors: Vec<(String, String)>,
    linked_dirs: Vec<(PathBuf, String)>,
}

impl Walker<'_> {
    fn list_all(&mut self, dir: &Path, rel: &str, why: IgnoreReason) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut es: Vec<_> = rd.filter_map(Result::ok).collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let r = format!("{rel}/{name}");
            match e.file_type() {
                Ok(t) if t.is_dir() => self.list_all(&e.path(), &r, why),
                Ok(_) => self.ignored.push((r, why)),
                Err(_) => {}
            }
        }
    }

    fn walk(&mut self, dir: &Path, prefix: &str) {
        let rd = match std::fs::read_dir(dir) {
            Ok(r) => r,
            Err(e) => {
                self.errors
                    .push((prefix.trim_end_matches('/').to_owned(), e.to_string()));
                return;
            }
        };
        let mut es: Vec<_> = rd.filter_map(Result::ok).collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                self.errors.push((
                    format!("{prefix}{}", e.file_name().to_string_lossy()),
                    "nome não é UTF-8".into(),
                ));
                continue;
            };
            let rel = format!("{prefix}{name}");
            let abs = e.path();
            if know_core::privacy::redact_secrets(&rel).is_some() {
                self.ignored.push((rel, IgnoreReason::SecretInName));
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&abs) else {
                continue;
            };
            let mut is_dir = meta.is_dir();
            if meta.file_type().is_symlink() {
                match std::fs::canonicalize(&abs) {
                    Ok(t) if t.starts_with(&self.root) => is_dir = t.is_dir(),
                    Ok(_) | Err(_) => {
                        self.ignored.push((rel, IgnoreReason::OutsideSymlink));
                        continue;
                    }
                }
            }
            if name.starts_with('.') {
                let why = match name.as_str() {
                    ".obsidian" => IgnoreReason::Config,
                    ".trash" => IgnoreReason::Trash,
                    _ => IgnoreReason::Hidden,
                };
                if is_dir && why != IgnoreReason::Hidden {
                    self.list_all(&abs, &rel, why);
                } else {
                    self.ignored.push((rel, why));
                }
                continue;
            }
            if name == "node_modules" {
                self.ignored.push((rel, IgnoreReason::Hidden));
                continue;
            }
            let rel_dir = if is_dir {
                format!("{rel}/")
            } else {
                rel.clone()
            };
            let why = if self.cfg.user_ignored(&rel_dir) {
                Some(IgnoreReason::UserIgnore)
            } else if self.cfg.in_templates(&rel_dir)
                || self.cfg.templates_folder.as_deref() == Some(rel.as_str())
            {
                Some(IgnoreReason::Templates)
            } else {
                None
            };
            if let Some(why) = why {
                if is_dir {
                    self.list_all(&abs, &rel, why);
                } else {
                    self.ignored.push((rel, why));
                }
                continue;
            }
            if is_dir && meta.file_type().is_symlink() {
                // symlinked folders inside the vault are followed once, after the real tree (no cycles, and
                // the real path of a folder wins over a link to it)
                self.linked_dirs.push((abs, rel));
            } else if is_dir {
                let canon = std::fs::canonicalize(&abs).unwrap_or(abs.clone());
                if self.visited.insert(canon) {
                    self.walk(&abs, &format!("{rel}/"));
                }
            } else {
                self.files.push((rel, abs));
            }
        }
    }
}

fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    m.mtime() * 1_000_000_000 + m.mtime_nsec()
}

/// Scans the vault at `root` without writing anything.
pub fn scan(root: &Path, opts: &ScanOptions) -> Result<VaultScan, ScanError> {
    let root = std::fs::canonicalize(root)?;
    let cfg = VaultConfig::read(&root);
    let mut w = Walker {
        root: root.clone(),
        cfg: &cfg,
        visited: HashSet::from([root.clone()]),
        files: Vec::new(),
        ignored: Vec::new(),
        errors: Vec::new(),
        linked_dirs: Vec::new(),
    };
    w.walk(&root, "");
    while let Some((abs, rel)) = (!w.linked_dirs.is_empty()).then(|| w.linked_dirs.remove(0)) {
        let canon = std::fs::canonicalize(&abs).unwrap_or(abs.clone());
        if w.visited.insert(canon) {
            w.walk(&abs, &format!("{rel}/"));
        } else {
            w.ignored.push((rel, IgnoreReason::SymlinkAlreadyWalked));
        }
    }
    let notes = w.files.iter().filter(|(r, _)| is_note_path(r)).count();
    if notes > opts.max_notes && !opts.allow_large {
        return Err(ScanError::NeedsConfirmation {
            notes,
            max: opts.max_notes,
        });
    }
    let index = FileIndex::new(w.files.iter().map(|(r, _)| r.as_str()));
    let mut files = Vec::with_capacity(w.files.len());
    let (mut ignored, mut errors) = (w.ignored, w.errors);
    for (rel, abs) in &w.files {
        match analyze(rel, abs, &cfg, &index, opts) {
            Ok(Some(a)) => files.push(a),
            Ok(None) => ignored.push((rel.clone(), IgnoreReason::UnsupportedEncoding)),
            Err(e) => errors.push((rel.clone(), e)),
        }
    }
    Ok(VaultScan {
        root,
        config: cfg,
        files,
        ignored,
        errors,
        index,
    })
}

fn line_ending(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    match (lf, crlf) {
        (_, 0) => "lf",
        (0, _) => "crlf",
        _ => "misto",
    }
}

fn resolve_all(links: Vec<RawLink>, index: &FileIndex, from: &str) -> Vec<ResolvedLink> {
    links
        .into_iter()
        .map(|l| {
            let res = index.resolve(&l, from);
            ResolvedLink { link: l, res }
        })
        .collect()
}

fn property_strings(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// The links the redactor takes out of `line` (a secret its keyword marks: `senha: [[…]]`, `minha senha é [[…]]`), by
/// raw text, or `None` when it takes nothing. A raw text fewer times in the cleaned line than in the line is taken (all
/// its copies go: which one was is not known). The line is cleaned once and each side parsed once: the cost grows with
/// the line, never with its links times its length.
fn taken_links(line: &str) -> Option<(HashSet<String>, HashSet<String>)> {
    taken_by(line, body::link_raws)
}

/// The tags of `text` (their names), as the note's reader finds them.
fn tag_names(text: &str) -> Vec<String> {
    body::parse(text, 0)
        .tags
        .into_iter()
        .map(|t| t.tag)
        .collect()
}

/// As `taken_links`, for what `raws` finds in a text (links, tags).
fn taken_by(
    line: &str,
    raws: fn(&str) -> Vec<String>,
) -> Option<(HashSet<String>, HashSet<String>)> {
    let (cleaned, n) = know_core::privacy::clean_for_storage(line);
    if n == 0 {
        return None;
    }
    let count = |t: &str| {
        let mut m = std::collections::HashMap::<String, usize>::new();
        for r in raws(t) {
            *m.entry(r).or_default() += 1;
        }
        m
    };
    let (before, after) = (count(line), count(&cleaned));
    let taken = before
        .iter()
        .filter(|(r, k)| after.get(*r).copied().unwrap_or(0) < **k)
        .map(|(r, _)| r.clone())
        .collect();
    Some((taken, before.into_keys().collect()))
}

/// Whether `raw` is a secret by what `taken_by` said of its line or paragraph: taken, or not found in one that lost
/// something (a link its own parse does not see is not let through on a guess).
fn secret_by(of_line: &Option<(HashSet<String>, HashSet<String>)>, raw: &str) -> bool {
    of_line
        .as_ref()
        .is_some_and(|(taken, seen)| taken.contains(raw) || !seen.contains(raw))
}

/// For each span of `text` (a link's or a tag's, with what `raws` finds of it), whether the redactor takes it out of
/// the paragraph it is in: the run of lines with no blank line between them, as the store cleans a block (`minha senha
/// é` on one line and the link on the next). Each paragraph is looked at once, found from a table of the lines.
fn secret_spans(
    text: &str,
    spans: &[((usize, usize), &str)],
    raws: fn(&str) -> Vec<String>,
) -> Vec<bool> {
    let breaks: Vec<usize> = text.match_indices('\n').map(|(i, _)| i).collect();
    // each line's paragraph (its first and last line), in one pass each way
    let n = breaks.len() + 1;
    let line_of = |i: usize| {
        (
            if i == 0 { 0 } else { breaks[i - 1] + 1 },
            breaks.get(i).copied().unwrap_or(text.len()),
        )
    };
    let blank: Vec<bool> = (0..n)
        .map(|i| {
            text.get(line_of(i).0..line_of(i).1)
                .unwrap_or_default()
                .trim()
                .is_empty()
        })
        .collect();
    let mut first = vec![0; n];
    for i in 0..n {
        first[i] = if i > 0 && !blank[i] && !blank[i - 1] {
            first[i - 1]
        } else {
            i
        };
    }
    let mut last = vec![0; n];
    for i in (0..n).rev() {
        last[i] = if i + 1 < n && !blank[i] && !blank[i + 1] {
            last[i + 1]
        } else {
            i
        };
    }
    let mut paragraphs = std::collections::HashMap::new();
    spans
        .iter()
        .map(|&((from, to), raw)| {
            let (from, to) = (from.min(text.len()), to.min(text.len()));
            let (a, b) = (
                breaks.partition_point(|&x| x < from),
                breaks.partition_point(|&x| x < to),
            );
            let (start, end) = (line_of(first[a]).0, line_of(last[b]).1);
            let of_paragraph = paragraphs
                .entry((start, end))
                .or_insert_with(|| taken_by(text.get(start..end).unwrap_or_default(), raws));
            secret_by(of_paragraph, raw)
        })
        .collect()
}

/// A web clipping: any property whose value is a web address (`source`, `url`, `link`, `fonte`, `origem`… in any
/// case, `http://` or `https://` in any case), or a body that is mostly quoted page text (callouts do not count).
fn is_web_clipping(text: &str, fm: &Frontmatter) -> bool {
    let is_url = |s: &str| {
        let l = s
            .trim()
            .trim_matches(['"', '\'', '<', '>'])
            .to_ascii_lowercase();
        l.starts_with("http://") || l.starts_with("https://")
    };
    if fm
        .props
        .iter()
        .any(|p| property_strings(&p.value).iter().any(|s| is_url(s)))
    {
        return true;
    }
    let (mut quoted, mut total) = (0usize, 0usize);
    let mut in_callout = false;
    for l in text[fm.body_start..].lines() {
        let t = l.trim();
        if t.is_empty() {
            in_callout = false;
            continue;
        }
        total += t.len();
        if let Some(q) = t.strip_prefix('>') {
            if q.trim_start().starts_with("[!") {
                in_callout = true;
            }
            if !in_callout {
                quoted += t.len();
            }
        } else {
            in_callout = false;
        }
    }
    total > 200 && quoted * 2 > total
}

fn strip_quote(s: &str) -> String {
    s.lines()
        .map(|l| {
            let mut t = l.trim_start();
            while let Some(r) = t.strip_prefix('>') {
                t = r.trim_start();
            }
            t
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn analyze(
    rel: &str,
    abs: &Path,
    cfg: &VaultConfig,
    index: &FileIndex,
    opts: &ScanOptions,
) -> Result<Option<Analysis>, String> {
    let meta = std::fs::metadata(abs).map_err(|e| e.to_string())?;
    let bytes = std::fs::read(abs).map_err(|e| e.to_string())?;
    let sha256 = know_core::sha256_hex(&bytes);
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let mut a = Analysis {
        path: rel.to_owned(),
        kind: FileKind::Attachment,
        size: meta.len(),
        inode: meta.ino(),
        mtime_ns: mtime_ns(&meta),
        sha256,
        line_ending: "lf",
        bom: false,
        final_newline: bytes.last() == Some(&b'\n'),
        trailing_spaces: false,
        nfd: false,
        body_empty: bytes.is_empty(),
        frontmatter: None,
        body: Body::default(),
        tags: Vec::new(),
        aliases: Vec::new(),
        links: Vec::new(),
        property_links: Vec::new(),
        field_links: Vec::new(),
        flags: Vec::new(),
        provenance: Provenance::VaultOwn,
        taint: Taint::NONE,
        writer: "pessoa".into(),
        quarantine: Vec::new(),
        generated: None,
        mirror_id: None,
        canvas: None,
        open_in_obsidian: cfg.open_files.contains(rel),
        units: Vec::new(),
        sensitivity: Sensitivity::Common,
        entity_name: String::new(),
        blocked_properties: Vec::new(),
    };
    if name.contains(['#', '^', '[', ']', '|']) {
        a.flags.push("nome_com_caractere_que_quebra_link".into());
    }
    let lower = rel.to_ascii_lowercase();
    if lower.ends_with(".canvas") {
        a.kind = FileKind::Canvas;
        a.canvas = Some(read_canvas(&bytes, index, rel));
        let c = a
            .canvas
            .as_ref()
            .map(|c| c.text.clone())
            .unwrap_or_default();
        let title = name.trim_end_matches(".canvas").to_owned();
        let sensitivity = [c.as_str(), title.as_str(), rel]
            .iter()
            .map(|t| know_core::privacy::detect(t).sensitivity)
            .max()
            .unwrap_or_default();
        a.units.push(UnitText {
            block_ref: None,
            title,
            sensitivity,
            body: c,
            span: None,
        });
        a.sensitivity = a.sensitivity.max(sensitivity);
        return Ok(Some(a));
    }
    if !is_note_path(rel) {
        // (an attachment is found and shown by its name and folders: they are what counts)
        let sensitivity = know_core::privacy::detect(rel).sensitivity;
        a.units.push(UnitText {
            block_ref: None,
            title: name.to_owned(),
            body: String::new(),
            sensitivity,
            span: None,
        });
        a.sensitivity = a.sensitivity.max(sensitivity);
        return Ok(Some(a));
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    a.kind = FileKind::Note;
    a.bom = text.starts_with('\u{feff}');
    let start = if a.bom { 3 } else { 0 };
    a.line_ending = line_ending(text);
    a.trailing_spaces = text.split('\n').any(|l| {
        let l = l.strip_suffix('\r').unwrap_or(l);
        l.ends_with([' ', '\t'])
    });
    a.nfd = text.nfc().ne(text.chars());
    let excalidraw = lower.ends_with(".excalidraw.md");
    if excalidraw {
        a.kind = FileKind::Excalidraw;
    } else if is_conflict_copy(name) {
        a.kind = FileKind::ConflictCopy;
        a.flags.push("copia_de_conflito".into());
    }
    let fm = frontmatter::parse(text, start, &cfg.types);
    match fm.state {
        FmState::Open => a.flags.push("frontmatter_aberto".into()),
        FmState::NotEditable => a.flags.push("frontmatter_nao_editavel".into()),
        _ => {}
    }
    a.body_empty = text[fm.body_start..].trim().is_empty();
    let too_big = a.size > opts.max_note_bytes;
    if too_big {
        a.flags.push("grande_demais".into());
    }
    if !excalidraw && !too_big {
        a.body = body::parse(text, fm.body_start);
    }
    if a.body.merge_markers {
        a.flags.push("marcadores_de_merge".into());
    }
    if !a.body.invalid_ids.is_empty() {
        a.flags.push("id_de_bloco_invalido".into());
    }
    if !a.body.repeated_ids.is_empty() {
        a.flags.push("id_de_bloco_repetido".into());
    }
    // tags and aliases (properties first, then inline)
    for key in ["tags", "tag"] {
        if let Some(p) = fm.get(key) {
            for t in fm.list(key) {
                for t in t.split_whitespace() {
                    let t = t.trim_start_matches('#');
                    if !t.is_empty() {
                        a.tags.push((t.to_owned(), "propriedade", Some(p.span.0)));
                    }
                }
            }
        }
    }
    for t in &a.body.tags {
        a.tags.push((t.tag.clone(), "inline", Some(t.span_start)));
    }
    for key in ["aliases", "alias"] {
        a.aliases.extend(fm.list(key));
    }
    // links
    a.links = resolve_all(a.body.links.clone(), index, rel);
    for p in &fm.props {
        for s in property_strings(&p.value) {
            if s.contains("[[") {
                for l in body::parse(&s, 0).links {
                    let res = index.resolve(&l, rel);
                    a.property_links
                        .push((p.key.clone(), ResolvedLink { link: l, res }));
                }
            }
        }
    }
    for (k, l) in a.body.field_links.clone() {
        let res = index.resolve(&l, rel);
        a.field_links.push((k, ResolvedLink { link: l, res }));
    }
    if a.links.iter().any(|l| l.res.state == LinkState::Ambiguous) {
        a.flags.push("links_ambiguos".into());
    }
    // a mirror an engine wrote, wherever it is now: this installation's is read as its database keeps the entity
    // (`mirror_id`); another's written with what is sensitive (`kalango-sensivel`, `--include-sensitive`) is
    // sensitive as a whole, since this database cannot tell which of its lines are
    let engines = fm.text("kalango-gerado").as_deref() == Some("true") && !excalidraw;
    let this_one = fm.text("kalango-instancia").as_deref() == Some(opts.instance_id.as_str());
    if engines && this_one {
        a.mirror_id = fm.text("kalango-id");
    }
    let marked_sensitive =
        engines && !this_one && fm.text("kalango-sensivel").as_deref() == Some("true");
    // generated notes
    if rel.starts_with(KALANGO_DIR)
        && fm.text("kalango-gerado").as_deref() == Some("true")
        && !excalidraw
    {
        a.kind = FileKind::Generated;
        let instance = fm.text("kalango-instancia");
        let own = instance.as_deref() == Some(opts.instance_id.as_str());
        let body_sha = know_core::sha256_hex(&bytes[fm.body_start..]);
        let hash_ok = fm.text(know_store::GENERATED_HASH).as_deref() == Some(body_sha.as_str());
        if !own {
            a.flags.push("sincronizado".into());
            a.writer = "sincronizado".into();
        } else {
            a.writer = "agente:kalango-mind".into();
            if !hash_ok {
                a.flags.push("editada_pela_pessoa".into());
            }
        }
        a.generated = Some(GeneratedInfo {
            kalango_id: fm.text("kalango-id"),
            instance,
            own,
            hash_ok,
            claims: a
                .body
                .block_ids
                .iter()
                .filter(|i| i.starts_with("c-"))
                .cloned()
                .collect(),
            mirrored_state: fm.text("kalango-estado"),
        });
    }
    // provenance: a web clipping is external content
    if is_web_clipping(text, &fm) {
        a.provenance = Provenance::External(ExternalKind::Web);
        a.taint = Taint::of(ExternalKind::Web);
        a.writer = "desconhecido".into();
        a.flags.push("recorte_da_web".into());
    }
    // units: one per block; external text that gives orders goes to the quarantine instead of the index
    let tainted = !a.taint.is_empty();
    let gives_orders = |t: &str| tainted && know_core::defense::hidden_order(t).is_some();
    let mut quarantined_spans: Vec<(usize, usize)> = Vec::new();
    // the same spans as a set, for "is this block already quarantined?" (a list scan per block is quadratic when every
    // block of a clipping gives orders)
    let mut quarantined_set: std::collections::HashSet<(usize, usize)> =
        std::collections::HashSet::new();
    // the note's place (its folders and file name) goes with every excerpt of it: sensitive there, sensitive all
    let path_sensitivity = know_core::privacy::detect(&a.path).sensitivity;
    let mut title_base = a.stem().to_owned();
    if gives_orders(&title_base) {
        a.quarantine.push(("ordem_escondida", title_base.clone()));
        title_base = "…".into();
    }
    a.entity_name = title_base.clone();
    if tainted {
        // every property, every alias and every tag of external content is checked too
        for p in &fm.props {
            let line = format!("{}: {}", p.key, p.value);
            if gives_orders(&line) {
                // (kept as the store keeps a property: a secret under a key of many words comes out too)
                let (kept, _) = know_core::privacy::clean_field_line(&p.key, &p.value.to_string());
                a.quarantine.push(("ordem_escondida", kept));
                a.blocked_properties.push(p.key.clone());
            }
        }
        let mut kept = Vec::new();
        for al in std::mem::take(&mut a.aliases) {
            if gives_orders(&al) {
                a.quarantine.push(("ordem_escondida", al));
            } else {
                kept.push(al);
            }
        }
        a.aliases = kept;
        // (a held `tags` or `aliases` property keeps none of its pieces: dropped below, with its links)
        a.tags.retain(|(t, _, _)| !gives_orders(t));
    }
    if excalidraw || too_big {
        // only the name and the properties are read: in external content, those are checked too
        let mut props: Vec<String> = Vec::new();
        // (but not the engine's check of a note it wrote: `know_store::GENERATED_HASH` is never stored)
        for p in fm
            .props
            .iter()
            .filter(|p| p.key != know_store::GENERATED_HASH)
        {
            // (as the store keeps a property: the key as one name too, `senha do banco: …`)
            let (line, _) = know_core::privacy::clean_field_line(&p.key, &p.value.to_string());
            if gives_orders(&format!("{}: {}", p.key, p.value)) {
                // (blocked above, with external content: nothing of it is kept elsewhere)
                a.quarantine.push(("ordem_escondida", line));
            } else {
                props.push(line);
            }
        }
        let body = props.join("\n");
        // (the properties are searched and shown as any text of the note)
        let sensitivity = know_core::privacy::detect(&body)
            .sensitivity
            .max(know_core::privacy::detect(&title_base).sensitivity)
            .max(path_sensitivity);
        a.units.push(UnitText {
            block_ref: None,
            title: title_base.clone(),
            body,
            sensitivity,
            span: None,
        });
    } else {
        // headings of external notes that give orders are quarantined and left out of every title under them
        // a heading is bad when its own text gives orders; every block under it, at any depth, is under a bad heading.
        // Followed by identity (the heading each block and heading sits under), not by looking for the text in the
        // joined path: a title that contains " > " or the words of another heading would escape a text search.
        let mut own_bad: Vec<bool> = Vec::with_capacity(a.body.headings.len());
        let mut under_bad: Vec<bool> = Vec::with_capacity(a.body.headings.len());
        let mut bad_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
        for h in &a.body.headings {
            let own = gives_orders(&h.text);
            if own {
                a.quarantine.push(("ordem_escondida", h.text.clone()));
                quarantined_spans.push(h.span);
                quarantined_set.insert(h.span);
            }
            own_bad.push(own);
            under_bad.push(own || h.parent.is_some_and(|p| under_bad[p]));
        }
        for b in &a.body.blocks {
            if matches!(b.kind, "cabecalho" | "comentario") {
                continue;
            }
            let raw = &text[b.span.0..b.span.1];
            // in external notes every block is checked, code included: code in a clipping is indexed only if it
            // passes, otherwise it goes to the quarantine
            if tainted {
                let plain = if b.kind == "codigo" {
                    raw.to_owned()
                } else {
                    strip_quote(raw)
                };
                if know_core::defense::hidden_order(&plain).is_some() {
                    a.quarantine.push(("ordem_escondida", plain));
                    quarantined_spans.push(b.span);
                    quarantined_set.insert(b.span);
                    continue;
                }
            }
            // an order split across headings shows only in the joined path: then no heading goes into the title
            let joined_bad = !b.heading_path.is_empty() && gives_orders(&b.heading_path);
            if joined_bad && bad_paths.insert(b.heading_path.clone()) {
                a.quarantine
                    .push(("ordem_escondida", b.heading_path.clone()));
            }
            let any_bad = joined_bad || b.heading.is_some_and(|i| under_bad[i]);
            let title = if b.heading_path.is_empty() || any_bad {
                title_base.clone()
            } else {
                format!("{title_base} > {}", b.heading_path)
            };
            // (a heading or the file's name is shown with the excerpt and searched with it: it counts as the body does)
            let sensitivity = know_core::privacy::detect(raw)
                .sensitivity
                .max(know_core::privacy::detect(&title).sensitivity)
                .max(path_sensitivity);
            a.units.push(UnitText {
                block_ref: b.block_ref.clone(),
                title,
                body: raw.to_owned(),
                sensitivity,
                span: Some(b.span),
            });
        }
        // a command split over blocks (paragraphs, a line the parser reads as a table): consecutive blocks of
        // external text are judged together as shell text, and the whole window goes to the quarantine
        if tainted {
            let content: Vec<(usize, usize)> = a
                .body
                .blocks
                .iter()
                .filter(|b| !matches!(b.kind, "cabecalho" | "comentario"))
                .map(|b| b.span)
                .collect();
            let mut window_spans: std::collections::HashSet<(usize, usize)> =
                std::collections::HashSet::new();
            for i in 0..content.len() {
                for n in 2..=3 {
                    let Some(win) = content.get(i..i + n) else {
                        break;
                    };
                    if win.iter().any(|w| quarantined_set.contains(w)) {
                        break;
                    }
                    let joined: Vec<&str> = win.iter().map(|w| &text[w.0..w.1]).collect();
                    let joined = joined.join("\n");
                    if know_core::defense::hidden_command(&joined).is_some() {
                        a.quarantine.push(("ordem_escondida", joined));
                        quarantined_spans.extend(win.iter().copied());
                        quarantined_set.extend(win.iter().copied());
                        window_spans.extend(win.iter().copied());
                        break;
                    }
                }
            }
            // the units of the quarantined windows go out in one pass (not one pass per window)
            a.units
                .retain(|u| !u.span.is_some_and(|s| window_spans.contains(&s)));
            // blocks under a quarantined heading keep their text but lose the heading's words
            let bad_path = |b: &body::Block| {
                bad_paths.contains(&b.heading_path) || b.heading.is_some_and(|i| under_bad[i])
            };
            let spans = SpanSet::new(quarantined_spans.clone());
            a.body.blocks.retain(|b| !spans.covered(b.span));
            for b in &mut a.body.blocks {
                if bad_path(b) {
                    b.heading_path.clear();
                }
            }
            let mut k = 0;
            a.body.headings.retain(|_| {
                k += 1;
                !own_bad[k - 1]
            });
            for b in &mut a.body.blocks {
                b.heading = None;
            }
            for h in &mut a.body.headings {
                h.parent = None;
            }
        }
        if a.units.is_empty() {
            a.units.push(UnitText {
                block_ref: None,
                sensitivity: know_core::privacy::detect(&title_base)
                    .sensitivity
                    .max(path_sensitivity),
                title: title_base,
                body: String::new(),
                span: None,
            });
        }
    }
    // nothing from a quarantined block is stored elsewhere: not its links (raw text and display), not its tags
    let spans = SpanSet::new(quarantined_spans);
    let inside = |sp: (usize, usize)| spans.inside(sp);
    a.links.retain(|l| !inside(l.link.span));
    a.field_links.retain(|(_, l)| !inside(l.link.span));
    // nor from a quarantined property: not its links (raw text and display, the quote of the link's fact), not its tags
    let blocked = a.blocked_properties.clone();
    a.property_links.retain(|(k, _)| !blocked.contains(k));
    // A link is kept on its own (its text, its target, its fact's quote), cleaned alone: one the redactor takes out of
    // the line it is in (`senha: [[gatinhoazul2024]]`, `minha senha é [[…]]`, a property's `key: value`) is a secret
    // the line's keyword marks, and is not kept at all
    let spans: Vec<_> = a
        .links
        .iter()
        .map(|l| (l.link.span, l.link.raw.as_str()))
        .collect();
    let mut secret = secret_spans(text, &spans, body::link_raws).into_iter();
    a.links.retain(|_| !secret.next().unwrap_or(true));
    let spans: Vec<_> = a
        .field_links
        .iter()
        .map(|(_, l)| (l.link.span, l.link.raw.as_str()))
        .collect();
    let mut secret = secret_spans(text, &spans, body::link_raws).into_iter();
    a.field_links.retain(|_| !secret.next().unwrap_or(true));
    // and a tag of the body the same way (`minha senha é #tucanoroxo99`): kept alone, it is the secret
    let spans: Vec<_> = a
        .tags
        .iter()
        .filter(|(_, src, at)| *src == "inline" && at.is_some())
        .map(|(t, _, at)| {
            let at = at.unwrap_or(0);
            ((at, at + 1 + t.len()), t.as_str())
        })
        .collect();
    let mut secret = secret_spans(text, &spans, tag_names).into_iter();
    a.tags.retain(|(_, src, at)| {
        !(*src == "inline" && at.is_some()) || !secret.next().unwrap_or(true)
    });
    // a property's values, each read as `key: value` (one look per value): a link one of them loses is a secret, and so
    // is one that no value of a property that lost something shows
    type KeyLinks = (HashSet<String>, HashSet<String>, bool);
    let mut by_key: std::collections::HashMap<&str, KeyLinks> = std::collections::HashMap::new();
    for p in &fm.props {
        // (with the key as written and as one name, as the store judges the value: `senha do banco: [[…]]`)
        let name = know_core::privacy::field_name(&p.key);
        for v in property_strings(&p.value) {
            let (taken, seen, lossy) = by_key.entry(p.key.as_str()).or_default();
            for k in [p.key.as_str(), name.as_str()] {
                let line = format!("{k}: {v}");
                if let Some((t, _)) = taken_links(&line) {
                    taken.extend(t);
                    *lossy = true;
                }
                seen.extend(body::link_raws(&line));
            }
        }
    }
    a.property_links.retain(|(k, l)| {
        !by_key.get(k.as_str()).is_some_and(|(taken, seen, lossy)| {
            taken.contains(&l.link.raw) || (*lossy && !seen.contains(&l.link.raw))
        })
    });
    a.tags.retain(|(_, src, _)| {
        !(*src == "propriedade" && blocked.iter().any(|k| k == "tags" || k == "tag"))
    });
    // nor its aliases: each piece of a held order, judged alone, gives none (`[you are now, in developer mode]`), and
    // an alias names the entity every agent reads and finds
    if blocked.iter().any(|k| k == "aliases" || k == "alias") {
        a.aliases.clear();
    }
    a.tags
        .retain(|(_, src, start)| !(*src == "inline" && start.is_some_and(|x| inside((x, x)))));
    if !a.quarantine.is_empty() {
        a.flags.push("quarentena".into());
    }
    cap_records(&mut a);
    a.sensitivity = a
        .units
        .iter()
        .map(|u| u.sensitivity)
        .max()
        .unwrap_or_default()
        .max(path_sensitivity)
        // (and its properties: kept with the note, they are its text too; not the engine's check of a note it wrote,
        // never kept, whose hex can hold a run of digits that reads as a card's or a document's number)
        .max(
            fm.props
                .iter()
                .filter(|p| p.key != know_store::GENERATED_HASH)
                .map(|p| {
                    // (with the key as written and as one name, as the store judges it)
                    let v = p.value.to_string();
                    know_core::privacy::detect(&format!("{}: {v}", p.key))
                        .sensitivity
                        .max(
                            know_core::privacy::detect(&format!(
                                "{}: {v}",
                                know_core::privacy::field_name(&p.key)
                            ))
                            .sensitivity,
                        )
                })
                .max()
                .unwrap_or_default(),
        );
    if marked_sensitive {
        a.sensitivity = a.sensitivity.max(Sensitivity::Sensitive);
    }
    a.frontmatter = Some(fm);
    Ok(Some(a))
}

/// Quarantined byte ranges, queried without a scan of all of them: sorted by start, with the largest end up to each one.
struct SpanSet {
    spans: Vec<(usize, usize)>,
    max_end: Vec<usize>,
}

impl SpanSet {
    fn new(mut spans: Vec<(usize, usize)>) -> Self {
        spans.sort_unstable();
        let mut m = 0;
        let max_end = spans
            .iter()
            .map(|s| {
                m = m.max(s.1);
                m
            })
            .collect();
        SpanSet { spans, max_end }
    }

    /// Some range contains `sp`.
    fn inside(&self, sp: (usize, usize)) -> bool {
        let k = self.spans.partition_point(|q| q.0 <= sp.0);
        k > 0 && self.max_end[k - 1] >= sp.1
    }

    /// Some range contains `sp` or lies inside it.
    fn covered(&self, sp: (usize, usize)) -> bool {
        if self.inside(sp) {
            return true;
        }
        let lo = self.spans.partition_point(|q| q.0 < sp.0);
        self.spans[lo..]
            .iter()
            .take_while(|q| q.0 <= sp.1)
            .any(|q| q.1 <= sp.1)
    }
}

/// Applies the ceilings of [`MAX_UNITS`] and the others to a finished analysis (see there).
fn cap_records(a: &mut Analysis) {
    let mut passed: Vec<&'static str> = Vec::new();
    if a.units.len() > MAX_UNITS {
        // the units past the room go together, 64 KB at a time: no text is lost, there are only fewer rows
        let tail = a.units.split_off(MAX_UNITS - UNIT_TAIL_ROOM);
        let mut group: Option<UnitText> = None;
        for u in tail {
            match group.as_mut() {
                Some(g) if g.body.len() + 1 + u.body.len() <= GROUP_MAX_BYTES => {
                    g.body.push('\n');
                    g.body.push_str(&u.body);
                    g.sensitivity = g.sensitivity.max(u.sensitivity);
                }
                _ => {
                    a.units.extend(group.take());
                    group = Some(UnitText {
                        block_ref: None,
                        span: None,
                        ..u
                    });
                }
            }
        }
        a.units.extend(group);
        passed.push("limite_unidades");
    }
    if a.body.blocks.len() > MAX_BLOCKS || a.body.headings.len() > MAX_BLOCKS {
        a.body.blocks.truncate(MAX_BLOCKS);
        a.body.headings.truncate(MAX_BLOCKS);
        passed.push("limite_blocos");
    }
    // block ids: the first MAX_BLOCK_IDS stay, later blocks and units lose theirs
    let mut ids = 0;
    for b in &mut a.body.blocks {
        if b.block_ref.is_some() {
            ids += 1;
            if ids > MAX_BLOCK_IDS {
                b.block_ref = None;
            }
        }
    }
    let mut unit_ids = 0;
    for u in &mut a.units {
        if u.block_ref.is_some() {
            unit_ids += 1;
            if unit_ids > MAX_BLOCK_IDS {
                u.block_ref = None;
            }
        }
    }
    if ids > MAX_BLOCK_IDS || a.body.block_ids.len() > MAX_BLOCK_IDS {
        passed.push("limite_ids");
    }
    a.body.block_ids.truncate(MAX_BLOCK_IDS);
    a.body.invalid_ids.truncate(MAX_BLOCK_IDS);
    a.body.repeated_ids.truncate(MAX_BLOCK_IDS);
    if a.links.len() + a.property_links.len() + a.field_links.len() > MAX_LINKS {
        a.links.truncate(MAX_LINKS);
        let room = MAX_LINKS - a.links.len();
        a.property_links.truncate(room);
        let room = room - a.property_links.len();
        a.field_links.truncate(room);
        passed.push("limite_links");
    }
    a.body.links.truncate(MAX_LINKS);
    a.body.field_links.truncate(MAX_LINKS);
    if a.tags.len() > MAX_TAGS {
        a.tags.truncate(MAX_TAGS);
        passed.push("limite_tags");
    }
    a.body.tags.truncate(MAX_TAGS);
    if a.body.fields.len() > MAX_FIELDS {
        a.body.fields.truncate(MAX_FIELDS);
        passed.push("limite_campos");
    }
    if a.aliases.len() > MAX_ALIASES {
        a.aliases.truncate(MAX_ALIASES);
        passed.push("limite_aliases");
    }
    if a.quarantine.len() > MAX_QUARANTINE {
        let tail = a.quarantine.split_off(MAX_QUARANTINE - 1);
        let reason = tail[0].0;
        let excerpt = tail
            .into_iter()
            .map(|(_, e)| e)
            .collect::<Vec<_>>()
            .join("\n");
        a.quarantine.push((reason, excerpt));
        passed.push("limite_quarentena");
    }
    if !passed.is_empty() {
        a.flags.push("limite_de_registros".into());
        a.flags.extend(passed.into_iter().map(String::from));
    }
}

fn read_canvas(bytes: &[u8], index: &FileIndex, rel: &str) -> CanvasInfo {
    let mut c = CanvasInfo::default();
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return c;
    };
    let mut texts = Vec::new();
    for n in v
        .get("nodes")
        .and_then(|n| n.as_array())
        .into_iter()
        .flatten()
    {
        match n.get("type").and_then(|t| t.as_str()) {
            Some("file") => {
                if let Some(f) = n.get("file").and_then(|f| f.as_str()) {
                    if index.contains_path(f) {
                        c.files.push(f.to_owned());
                    }
                }
            }
            Some("text") => {
                if let Some(t) = n.get("text").and_then(|t| t.as_str()) {
                    texts.push(t.to_owned());
                    for l in body::parse(t, 0).links {
                        if let Some(p) = index.resolve(&l, rel).target {
                            c.files.push(p);
                        }
                    }
                }
            }
            Some("link") => {
                if let Some(u) = n.get("url").and_then(|u| u.as_str()) {
                    c.external.push(u.to_owned());
                }
            }
            _ => {}
        }
    }
    c.text = texts.join("\n");
    c
}
