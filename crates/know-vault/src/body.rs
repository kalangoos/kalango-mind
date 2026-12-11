//! Note body (docs/OBSIDIAN.md §3): headings, blocks and block ids, links, tags, tasks, inline fields.
//!
//! The first pass builds a *visible* copy of the text with the same length, where everything the syntax ignores is
//! replaced by spaces: fenced and indented code, inline code, math (`$…$`, `$$…$$`), comments (`%%…%%`) and raw
//! HTML. Every later scan runs over the visible copy, so byte offsets are file offsets and nothing inside code,
//! math, comments or HTML becomes a link, tag or block id.

use crate::frontmatter::lines;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Text,
    /// Inside (or a delimiter of) fenced or indented code.
    Code,
}

pub struct Masked {
    pub visible: Vec<u8>,
    pub line_kinds: Vec<(usize, usize, usize, LineKind)>,
    /// Lines whose visible content is empty because a comment covers them (`%%` blocks).
    pub comment_lines: Vec<bool>,
}

fn blank(v: &mut [u8], a: usize, b: usize) {
    for x in &mut v[a..b] {
        if *x != b'\n' {
            *x = b' ';
        }
    }
}

/// The next position at or after `from` where `find` succeeds, asked for again and again with a growing `from` on the same
/// line: an answer that still lies ahead is kept, so a line of hundreds of thousands of `$(`, `[[` or `<b` costs one scan
/// and not one per opener. Each rescan starts past the last answer, so the scans never overlap.
struct Ahead {
    asked: usize,
    found: Option<usize>,
    primed: bool,
}

impl Ahead {
    fn new() -> Self {
        Ahead {
            asked: 0,
            found: None,
            primed: false,
        }
    }

    fn at(&mut self, from: usize, find: impl FnOnce(usize) -> Option<usize>) -> Option<usize> {
        if self.primed && from >= self.asked {
            match self.found {
                None => return None,
                Some(r) if r >= from => return Some(r),
                Some(_) => {}
            }
        }
        self.primed = true;
        self.asked = from;
        self.found = find(from);
        self.found
    }
}

fn fence_open(line: &[u8]) -> Option<(u8, usize)> {
    let lead = line.iter().take_while(|&&c| c == b' ').count();
    if lead > 3 || lead >= line.len() {
        return None;
    }
    let c = line[lead];
    if c != b'`' && c != b'~' {
        return None;
    }
    let n = line[lead..].iter().take_while(|&&x| x == c).count();
    if n < 3 {
        return None;
    }
    if c == b'`' && line[lead + n..].contains(&b'`') {
        return None;
    }
    Some((c, n))
}

fn fence_close(line: &[u8], c: u8, n: usize) -> bool {
    let lead = line.iter().take_while(|&&x| x == b' ').count();
    if lead > 3 {
        return false;
    }
    let run = line[lead..].iter().take_while(|&&x| x == c).count();
    run >= n && line[lead + run..].iter().all(|x| x.is_ascii_whitespace())
}

const VOID: &[&str] = &["br", "hr", "img", "input", "meta", "link", "wbr", "source"];

/// Builds the visible copy of `text[from..]` (bytes before `from`, the properties block, are blanked too).
pub fn mask(text: &str, from: usize) -> Masked {
    let b = text.as_bytes();
    let mut v = b.to_vec();
    blank(&mut v, 0, from);
    let ls = lines(text, from);
    let mut kinds = Vec::with_capacity(ls.len());
    let mut comment_lines = Vec::with_capacity(ls.len());
    let mut fence: Option<(u8, usize)> = None;
    let (mut in_comment, mut in_math) = (false, false);
    let mut prev_blank = true;
    let mut prev_list = false;
    for &(s, e, end) in &ls {
        let line = &b[s..e];
        let is_blank = line.iter().all(|c| c.is_ascii_whitespace());
        if let Some((c, n)) = fence {
            blank(&mut v, s, e);
            if fence_close(line, c, n) {
                fence = None;
            }
            kinds.push((s, e, end, LineKind::Code));
            comment_lines.push(false);
            prev_blank = false;
            continue;
        }
        if !in_comment && !in_math {
            if let Some(f) = fence_open(line) {
                fence = Some(f);
                blank(&mut v, s, e);
                kinds.push((s, e, end, LineKind::Code));
                comment_lines.push(false);
                prev_blank = false;
                continue;
            }
            let indented = line.starts_with(b"    ") || line.starts_with(b"\t");
            if indented && !is_blank && prev_blank && !prev_list {
                blank(&mut v, s, e);
                kinds.push((s, e, end, LineKind::Code));
                comment_lines.push(false);
                continue;
            }
        }
        let started_in_comment = in_comment;
        // per line: where the next `$` that closes inline math, the next `>`, the next closing tag of each name
        let mut dollar = Ahead::new();
        let mut gt_ahead = Ahead::new();
        let mut closers: std::collections::HashMap<String, Ahead> =
            std::collections::HashMap::new();
        let mut j = s;
        while j < e {
            if in_comment || in_math {
                let delim: &[u8] = if in_comment { b"%%" } else { b"$$" };
                match b[j..e].windows(2).position(|w| w == delim) {
                    Some(k) => {
                        blank(&mut v, j, j + k + 2);
                        j += k + 2;
                        in_comment = false;
                        in_math = false;
                    }
                    None => {
                        blank(&mut v, j, e);
                        j = e;
                    }
                }
                continue;
            }
            match b[j] {
                b'\\' => j += 2,
                b'`' => {
                    let n = b[j..e].iter().take_while(|&&c| c == b'`').count();
                    let mut k = j + n;
                    let mut closed = None;
                    while k < e {
                        if b[k] == b'`' {
                            let m = b[k..e].iter().take_while(|&&c| c == b'`').count();
                            if m == n {
                                closed = Some(k + m);
                                break;
                            }
                            k += m;
                        } else {
                            k += 1;
                        }
                    }
                    match closed {
                        Some(c) => {
                            blank(&mut v, j, c);
                            j = c;
                        }
                        None => j += n,
                    }
                }
                b'%' if j + 1 < e && b[j + 1] == b'%' => {
                    in_comment = true;
                    blank(&mut v, j, j + 2);
                    j += 2;
                }
                b'$' if j + 1 < e && b[j + 1] == b'$' => {
                    in_math = true;
                    blank(&mut v, j, j + 2);
                    j += 2;
                }
                b'$' => {
                    let ok_open = j + 1 < e && !b[j + 1].is_ascii_whitespace();
                    let close = if ok_open {
                        dollar.at(j + 2, |from| {
                            (from..e).find(|&k| {
                                b[k] == b'$' && !b[k - 1].is_ascii_whitespace() && b[k - 1] != b'\\'
                            })
                        })
                    } else {
                        None
                    };
                    match close {
                        Some(k) => {
                            blank(&mut v, j, k + 1);
                            j = k + 1;
                        }
                        None => j += 1,
                    }
                }
                // `](<dest>)` is a Markdown link destination, not HTML
                b'<' if j + 1 < e
                    && !(j >= 2 && &b[j - 2..j] == b"](")
                    && (b[j + 1].is_ascii_alphabetic() || b[j + 1] == b'!' || b[j + 1] == b'/') =>
                {
                    if b[j..e].starts_with(b"<!--") {
                        let k = b[j..e]
                            .windows(3)
                            .position(|w| w == b"-->")
                            .map(|k| j + k + 3)
                            .unwrap_or(e);
                        blank(&mut v, j, k);
                        j = k;
                        continue;
                    }
                    let name_start = j + 1 + usize::from(b[j + 1] == b'/');
                    let name_end = name_start
                        + b[name_start..e]
                            .iter()
                            .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-')
                            .count();
                    let Some(gt) = gt_ahead.at(name_end, |from| {
                        b[from..e].iter().position(|&c| c == b'>').map(|k| from + k)
                    }) else {
                        j += 1;
                        continue;
                    };
                    let name = std::str::from_utf8(&b[name_start..name_end])
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if name.is_empty() {
                        j += 1;
                        continue;
                    }
                    let tag_end = gt + 1;
                    let closing = format!("</{name}>");
                    let self_closing =
                        b[gt - 1] == b'/' || VOID.contains(&name.as_str()) || b[j + 1] == b'/';
                    let end_at = if self_closing {
                        tag_end
                    } else {
                        let cb = closing.as_bytes();
                        closers
                            .entry(name.clone())
                            .or_insert_with(Ahead::new)
                            .at(tag_end, |from| {
                                b[from..e]
                                    .windows(cb.len())
                                    .position(|w| w.eq_ignore_ascii_case(cb))
                                    .map(|k| from + k)
                            })
                            .map(|k| k + closing.len())
                            .unwrap_or(tag_end)
                    };
                    blank(&mut v, j, end_at);
                    j = end_at;
                }
                _ => j += 1,
            }
        }
        let vis_blank = v[s..e].iter().all(|c| c.is_ascii_whitespace());
        comment_lines.push(
            (started_in_comment || in_comment || line.windows(2).any(|w| w == b"%%"))
                && vis_blank
                && !is_blank,
        );
        kinds.push((s, e, end, LineKind::Text));
        if !is_blank {
            prev_list = list_marker(&text[s..e]).is_some() || (prev_list && line.starts_with(b" "));
        }
        prev_blank = is_blank;
    }
    Masked {
        visible: v,
        line_kinds: kinds,
        comment_lines,
    }
}

/// Length of a list marker (`- `, `* `, `+ `, `1. `, `1) `) after the indentation, if the line is a list item.
pub fn list_marker(line: &str) -> Option<usize> {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    let b = t.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'-' | b'*' | b'+') && b[1] == b' ' {
        return Some(lead + 2);
    }
    let d = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if d > 0 && d < 10 && b.len() > d + 1 && matches!(b[d], b'.' | b')') && b[d + 1] == b' ' {
        return Some(lead + d + 2);
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    /// Index in `Body::headings` of the heading this one sits under.
    pub parent: Option<usize>,
    pub level: usize,
    pub text: String,
    pub path: String,
    pub span: (usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// `paragrafo`, `item`, `cabecalho`, `citacao`, `tabela`, `codigo`, `comentario`.
    pub kind: &'static str,
    pub block_ref: Option<String>,
    pub heading_path: String,
    /// Index in `Body::headings` of the heading this block sits under (the innermost one).
    pub heading: Option<usize>,
    pub span: (usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawLink {
    pub raw: String,
    /// `wikilink`, `embed`, `markdown`, `externo`.
    pub kind: &'static str,
    /// Target as written (before `#` and `|`), backslash of an escaped pipe removed.
    pub target: String,
    pub heading: Option<String>,
    pub block_ref: Option<String>,
    pub display: Option<String>,
    pub page: Option<u32>,
    /// The inner text before `|` contained a `#` (the target may be a file whose name has one).
    pub inner_before_pipe: String,
    pub span: (usize, usize),
    /// Markdown links that start with `./` or `../` resolve relative to the note's folder.
    pub relative: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub tag: String,
    pub span_start: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlineField {
    pub key: String,
    pub value: String,
    pub span: (usize, usize),
}

#[derive(Clone, Debug, Default)]
pub struct Body {
    pub headings: Vec<Heading>,
    pub blocks: Vec<Block>,
    pub block_ids: Vec<String>,
    pub invalid_ids: Vec<String>,
    pub repeated_ids: Vec<String>,
    pub links: Vec<RawLink>,
    pub field_links: Vec<(String, RawLink)>,
    pub tags: Vec<Tag>,
    pub tasks: Vec<bool>,
    pub fields: Vec<InlineField>,
    pub merge_markers: bool,
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || c == '/' || ('\u{300}'..='\u{36f}').contains(&c)
}

fn is_block_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

/// `^id` at the end of a line: `(id, start of " ^id")`; invalid ids (`^com espaco`) reported separately.
fn trailing_id(line: &str) -> (Option<(String, usize)>, Option<String>) {
    let t = line.trim_end();
    if let Some(k) = t.rfind(" ^").or_else(|| t.starts_with('^').then_some(0)) {
        let st = if t[k..].starts_with(' ') {
            k + 2
        } else {
            k + 1
        };
        let id = &t[st..];
        if is_block_id(id) {
            return (Some((id.to_owned(), k)), None);
        }
        if !id.is_empty() && id.contains(' ') && id.split(' ').next().is_some_and(is_block_id) {
            return (None, Some(format!("^{id}")));
        }
    }
    (None, None)
}

/// Parses a wikilink's inner text.
fn wiki_parts(
    inner: &str,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u32>,
    String,
) {
    // split on the first `|`; an escaped `\|` (in tables) also separates
    let (before, display) = match inner.find('|') {
        Some(k) => (
            inner[..k].strip_suffix('\\').unwrap_or(&inner[..k]),
            Some(inner[k + 1..].to_owned()),
        ),
        None => (inner, None),
    };
    let (target, frag) = match before.find('#') {
        Some(k) => (&before[..k], Some(&before[k + 1..])),
        None => (before, None),
    };
    let (mut heading, mut block, mut page) = (None, None, None);
    if let Some(f) = frag {
        if let Some(b) = f.strip_prefix('^') {
            block = Some(b.to_owned());
        } else if let Some(p) = f.strip_prefix("page=") {
            page = p.trim().parse().ok();
        } else {
            heading = Some(f.trim().to_owned());
        }
    }
    (
        target.trim().to_owned(),
        heading,
        block,
        display,
        page,
        before.to_owned(),
    )
}

fn decode_percent(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            if let Ok(x) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn has_scheme(s: &str) -> bool {
    match s.find(':') {
        Some(k) if k > 1 => s[..k]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')),
        _ => false,
    }
}

/// Wikilinks, embeds and Markdown links in `vis[a..b]`.
fn scan_links(text: &str, vis: &[u8], a: usize, b: usize) -> Vec<RawLink> {
    let mut out = Vec::new();
    let mut taken = vec![false; b - a];
    let (mut close_ahead, mut nl_ahead, mut open_ahead) =
        (Ahead::new(), Ahead::new(), Ahead::new());
    let mut i = a;
    while i + 1 < b {
        if vis[i] == b'[' && vis[i + 1] == b'[' {
            let close = close_ahead.at(i + 2, |from| {
                vis[from..b]
                    .windows(2)
                    .position(|w| w == b"]]")
                    .map(|k| from + k)
            });
            if let Some(c) = close {
                // no line break and no `[[` inside (the first of each at or after the opener lies at or past the closer)
                let nl = nl_ahead.at(i + 2, |from| {
                    vis[from..b]
                        .iter()
                        .position(|&x| x == b'\n')
                        .map(|k| from + k)
                });
                let dbl = open_ahead.at(i + 2, |from| {
                    vis[from..b]
                        .windows(2)
                        .position(|w| w == b"[[")
                        .map(|k| from + k)
                });
                if nl.is_none_or(|k| k >= c) && dbl.is_none_or(|k| k + 2 > c) && c > i + 2 {
                    let embed = i > a && vis[i - 1] == b'!';
                    let st = if embed { i - 1 } else { i };
                    let inner = &text[i + 2..c];
                    let (target, heading, block_ref, display, page, before) = wiki_parts(inner);
                    out.push(RawLink {
                        raw: text[st..c + 2].to_owned(),
                        kind: if embed { "embed" } else { "wikilink" },
                        target,
                        heading,
                        block_ref,
                        display,
                        page,
                        inner_before_pipe: before,
                        span: (st, c + 2),
                        relative: false,
                    });
                    for t in &mut taken[st - a..c + 2 - a] {
                        *t = true;
                    }
                    i = c + 2;
                    continue;
                }
            }
        }
        i += 1;
    }
    // Markdown links [text](dest) outside wikilinks
    let (mut rb_ahead, mut gt_ahead, mut par_ahead) = (Ahead::new(), Ahead::new(), Ahead::new());
    let mut i = a;
    while i < b {
        if vis[i] != b'[' || taken[i - a] || (i + 1 < b && vis[i + 1] == b'^') {
            i += 1;
            continue;
        }
        let Some(rb) = rb_ahead.at(i + 1, |from| {
            vis[from..b]
                .iter()
                .position(|&c| c == b']' || c == b'\n' || c == b'[')
                .map(|k| from + k)
        }) else {
            break;
        };
        if vis[rb] != b']' || rb + 1 >= b || vis[rb + 1] != b'(' {
            i += 1;
            continue;
        }
        let ds = rb + 2;
        let (dest, end) = if ds < b && vis[ds] == b'<' {
            match gt_ahead.at(ds, |from| {
                vis[from..b]
                    .iter()
                    .position(|&c| c == b'>' || c == b'\n')
                    .map(|k| from + k)
            }) {
                Some(g) if vis[g] == b'>' && g + 1 < b && vis[g + 1] == b')' => {
                    (&text[ds + 1..g], g + 2)
                }
                _ => {
                    i += 1;
                    continue;
                }
            }
        } else {
            match par_ahead.at(ds, |from| {
                vis[from..b]
                    .iter()
                    .position(|&c| c == b')' || c == b' ' || c == b'\n')
                    .map(|k| from + k)
            }) {
                Some(p) if vis[p] == b')' && p > ds => (&text[ds..p], p + 1),
                _ => {
                    i += 1;
                    continue;
                }
            }
        };
        let st = if i > a && vis[i - 1] == b'!' {
            i - 1
        } else {
            i
        };
        let external = has_scheme(dest);
        let decoded = decode_percent(dest);
        let (target, frag) = match decoded.find('#') {
            Some(k) if !external => (decoded[..k].to_owned(), Some(decoded[k + 1..].to_owned())),
            _ => (decoded.clone(), None),
        };
        let (heading, block_ref) = match frag {
            Some(f) if f.starts_with('^') => (None, Some(f[1..].to_owned())),
            Some(f) if !f.is_empty() => (Some(f), None),
            _ => (None, None),
        };
        out.push(RawLink {
            raw: text[st..end].to_owned(),
            kind: if external { "externo" } else { "markdown" },
            relative: target.starts_with("./") || target.starts_with("../"),
            target,
            heading,
            block_ref,
            display: Some(text[i + 1..rb].to_owned()),
            page: None,
            inner_before_pipe: String::new(),
            span: (st, end),
        });
        i = end;
    }
    out.sort_by_key(|l| l.span.0);
    out
}

/// Inline fields (Dataview): `key:: value` at the start of a line (after a list marker) and `[key:: value]`.
fn scan_fields(text: &str, vis: &[u8], s: usize, e: usize, out: &mut Vec<InlineField>) {
    let line = std::str::from_utf8(&vis[s..e]).unwrap_or("");
    let key_ok = |k: &str| {
        !k.is_empty()
            && k.chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ' ')
    };
    // bracketed
    let b = vis;
    // one pass over the line: the next `::` after each position, and the matching closer of each `[` and `(`
    // (a note of one line can hold hundreds of thousands of them)
    let tb = text.as_bytes();
    let has_colons = text[s..e].contains("::");
    let colons = {
        let mut next = vec![usize::MAX; if has_colons { e - s + 1 } else { 0 }];
        let mut at = usize::MAX;
        for i in (s..e).rev().filter(|_| has_colons) {
            if tb[i] == b':' && tb.get(i + 1) == Some(&b':') && i + 1 < e {
                at = i;
            }
            next[i - s] = at;
        }
        next
    };
    let mut closer = vec![usize::MAX; if has_colons { e - s } else { 0 }];
    for (open, close) in [(b'[', b']'), (b'(', b')')] {
        if !has_colons {
            break;
        }
        let mut stack: Vec<usize> = Vec::new();
        for (i, &c) in b.iter().enumerate().take(e).skip(s) {
            if c == open {
                stack.push(i);
            } else if c == close {
                if let Some(o) = stack.pop() {
                    closer[o - s] = i;
                }
            }
        }
    }
    let mut i = s;
    while i < e {
        if b[i] == b'[' || b[i] == b'(' {
            let k = colons.get(i + 1 - s).copied().unwrap_or(usize::MAX);
            if k != usize::MAX {
                let key = &text[i + 1..k];
                if key_ok(key) && !key.starts_with(' ') && !key.contains('[') {
                    let j = closer[i - s];
                    if j != usize::MAX {
                        out.push(InlineField {
                            key: key.trim().to_owned(),
                            value: text[k + 2..j].trim().to_owned(),
                            span: (i, j + 1),
                        });
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    // line form
    let lead = list_marker(line).unwrap_or(line.len() - line.trim_start().len());
    let rest = &line[lead.min(line.len())..];
    if let Some(k) = rest.find("::") {
        let key = &rest[..k];
        // fields come in order: one on this line, if any, is the last (not a scan of every field of the note)
        let on_this_line = out.last().is_some_and(|f| f.span.0 >= s && f.span.0 < e);
        if key_ok(key) && !key.ends_with(' ') && !on_this_line {
            let vs = s + lead + k + 2;
            out.push(InlineField {
                key: key.to_owned(),
                value: text[vs..e].trim().to_owned(),
                span: (s + lead, e),
            });
        }
    }
}

/// Longest heading path kept on a block or a heading (bytes).
pub const HEADING_PATH_MAX: usize = 256;

/// Parses the body of a note. `text` is the whole file as UTF-8 (BOM included); `from` is where the body starts.
/// The raw text of every link in `line`, one line of plain text (nothing to mask), in order.
pub fn link_raws(line: &str) -> Vec<String> {
    scan_links(line, line.as_bytes(), 0, line.len())
        .into_iter()
        .map(|l| l.raw)
        .collect()
}

pub fn parse(text: &str, from: usize) -> Body {
    let m = mask(text, from);
    let vis = &m.visible;
    let vstr = |a: usize, b: usize| std::str::from_utf8(&vis[a..b]).unwrap_or("");
    let mut body = Body::default();

    // merge markers (outside code)
    let mut seen = [false; 3];
    for &(s, e, _, k) in &m.line_kinds {
        if k != LineKind::Text {
            continue;
        }
        let l = &text[s..e];
        if l.starts_with("<<<<<<<") {
            seen[0] = true;
        } else if l == "=======" {
            seen[1] = true;
        } else if l.starts_with(">>>>>>>") {
            seen[2] = true;
        }
    }
    body.merge_markers = seen.iter().all(|x| *x);

    // inline fields first: their ranges are not body links nor tags
    let mut fields = Vec::new();
    for &(s, e, _, k) in &m.line_kinds {
        if k == LineKind::Text {
            scan_fields(text, vis, s, e, &mut fields);
        }
    }
    let mut vis2 = vis.clone();
    for f in &fields {
        for l in scan_links(text, vis, f.span.0, f.span.1) {
            body.field_links.push((f.key.clone(), l));
        }
        blank(&mut vis2, f.span.0, f.span.1);
    }
    body.fields = fields;

    // headings, blocks, ids
    let mut stack: Vec<(usize, String, usize)> = Vec::new();
    // a heading path is kept to 256 bytes: each block carries a copy, and a heading as long as the note would make
    // the copies as large as the note times its blocks
    let path_of = |stack: &[(usize, String, usize)]| {
        let mut p = stack
            .iter()
            .map(|x| x.1.as_str())
            .collect::<Vec<_>>()
            .join(" > ");
        if p.len() > HEADING_PATH_MAX {
            // a secret in a heading is removed before the cut: cut in two it would match in neither half
            p = know_core::privacy::clean_for_storage(&p).0;
        }
        if p.len() > HEADING_PATH_MAX {
            let mut k = HEADING_PATH_MAX;
            while !p.is_char_boundary(k) {
                k -= 1;
            }
            p.truncate(k);
        }
        p
    };
    let mut cur: Option<Block> = None;
    let mut blocks: Vec<Block> = Vec::new();
    let mut ids_seen: Vec<String> = Vec::new();
    // sets next to the lists: "seen before?" must not scan the list (a note of unique ids)
    let mut seen_set: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rep_set: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut push_id =
        |id: String, ids_seen: &mut Vec<String>, rep: &mut Vec<String>| -> Option<String> {
            if seen_set.contains(&id) {
                if rep_set.insert(id.clone()) {
                    rep.push(id);
                }
                None
            } else {
                seen_set.insert(id.clone());
                ids_seen.push(id.clone());
                Some(id)
            }
        };
    let flush = |cur: &mut Option<Block>, blocks: &mut Vec<Block>| {
        if let Some(b) = cur.take() {
            blocks.push(b);
        }
    };
    let n = m.line_kinds.len();
    for idx in 0..n {
        let (s, e, _, kind) = m.line_kinds[idx];
        let raw = &text[s..e];
        let line = vstr(s, e);
        let is_blank = raw.trim().is_empty();
        if kind == LineKind::Code {
            match &mut cur {
                Some(b) if b.kind == "codigo" => b.span.1 = e,
                _ => {
                    flush(&mut cur, &mut blocks);
                    cur = Some(Block {
                        kind: "codigo",
                        block_ref: None,
                        heading_path: path_of(&stack),
                        heading: stack.last().map(|x| x.2),
                        span: (s, e),
                    });
                }
            }
            continue;
        }
        if is_blank {
            flush(&mut cur, &mut blocks);
            continue;
        }
        if m.comment_lines[idx] {
            match &mut cur {
                Some(b) if b.kind == "comentario" => b.span.1 = e,
                _ => {
                    flush(&mut cur, &mut blocks);
                    cur = Some(Block {
                        kind: "comentario",
                        block_ref: None,
                        heading_path: path_of(&stack),
                        heading: stack.last().map(|x| x.2),
                        span: (s, e),
                    });
                }
            }
            continue;
        }
        let t = line.trim_start();
        // ATX heading
        let hashes = t.bytes().take_while(|&c| c == b'#').count();
        if (1..=6).contains(&hashes)
            && line.len() - t.len() <= 3
            && (t.len() == hashes || t.as_bytes()[hashes] == b' ')
        {
            flush(&mut cur, &mut blocks);
            let mut h = t[hashes..].trim();
            let trimmed = h.trim_end_matches('#');
            if trimmed.len() < h.len() && (trimmed.is_empty() || trimmed.ends_with(' ')) {
                h = trimmed.trim_end();
            }
            stack.retain(|(l, _, _)| *l < hashes);
            let parent = stack.last().map(|x| x.2);
            let idx = body.headings.len();
            stack.push((hashes, h.to_owned(), idx));
            let p = path_of(&stack);
            body.headings.push(Heading {
                parent,
                level: hashes,
                text: h.to_owned(),
                path: p.clone(),
                span: (s, e),
            });
            blocks.push(Block {
                kind: "cabecalho",
                block_ref: None,
                heading_path: p,
                heading: stack.last().map(|x| x.2),
                span: (s, e),
            });
            continue;
        }
        // Setext heading: `===` / `---` under a paragraph line (CommonMark; not verified in Obsidian)
        let tt = t.trim_end();
        if !tt.is_empty()
            && (tt.bytes().all(|c| c == b'=') || tt.bytes().all(|c| c == b'-') && tt.len() >= 2)
        {
            if let Some(b) = cur
                .as_mut()
                .filter(|b| b.kind == "paragrafo" && b.block_ref.is_none())
            {
                let level = if tt.starts_with('=') { 1 } else { 2 };
                let h = text[b.span.0..b.span.1].trim().to_owned();
                if !h.contains('\n') {
                    stack.retain(|(l, _, _)| *l < level);
                    let parent = stack.last().map(|x| x.2);
                    let idx = body.headings.len();
                    stack.push((level, h.clone(), idx));
                    let p = path_of(&stack);
                    body.headings.push(Heading {
                        parent,
                        level,
                        text: h,
                        path: p.clone(),
                        span: (b.span.0, e),
                    });
                    cur = None;
                    blocks.push(Block {
                        kind: "cabecalho",
                        block_ref: None,
                        heading_path: p,
                        heading: stack.last().map(|x| x.2),
                        span: (s, e),
                    });
                    continue;
                }
            }
        }
        // `^id` alone on a line: belongs to the previous table, quote or list
        if tt.starts_with('^') && is_block_id(&tt[1..]) {
            let id = tt[1..].to_owned();
            let prev = cur.take().or_else(|| blocks.pop());
            match prev {
                Some(mut b)
                    if matches!(b.kind, "tabela" | "citacao" | "item") && b.block_ref.is_none() =>
                {
                    b.block_ref = push_id(id, &mut ids_seen, &mut body.repeated_ids);
                    blocks.push(b);
                }
                other => {
                    if let Some(b) = other {
                        blocks.push(b);
                    }
                    let r = push_id(id, &mut ids_seen, &mut body.repeated_ids);
                    blocks.push(Block {
                        kind: "paragrafo",
                        block_ref: r,
                        heading_path: path_of(&stack),
                        heading: stack.last().map(|x| x.2),
                        span: (s, e),
                    });
                }
            }
            continue;
        }
        let lk = if list_marker(line).is_some() {
            "item"
        } else if t.starts_with('>') {
            "citacao"
        } else if t.starts_with('|') {
            "tabela"
        } else {
            "paragrafo"
        };
        if lk == "item" {
            if let Some(rest) = t.get(2..) {
                if rest.starts_with("[ ] ") || rest == "[ ]" {
                    body.tasks.push(false);
                } else if rest.starts_with("[x] ") || rest.starts_with("[X] ") || rest == "[x]" {
                    body.tasks.push(true);
                }
            }
        }
        let continues = match &cur {
            Some(b) if b.block_ref.is_none() => match (b.kind, lk) {
                ("paragrafo", "paragrafo") | ("citacao", "citacao") | ("tabela", "tabela") => true,
                // an indented line under an item continues it
                ("item", "paragrafo") => line.starts_with([' ', '\t']),
                _ => false,
            },
            _ => false,
        };
        if continues {
            if let Some(b) = cur.as_mut() {
                b.span.1 = e;
            }
        } else {
            flush(&mut cur, &mut blocks);
            cur = Some(Block {
                kind: lk,
                block_ref: None,
                heading_path: path_of(&stack),
                heading: stack.last().map(|x| x.2),
                span: (s, e),
            });
        }
        // a trailing id closes the paragraph or item
        if matches!(lk, "paragrafo" | "item" | "citacao") {
            let (id, invalid) = trailing_id(line);
            if let Some(inv) = invalid {
                body.invalid_ids.push(inv);
            }
            if let Some((id, _)) = id {
                let r = push_id(id, &mut ids_seen, &mut body.repeated_ids);
                if let Some(b) = cur.as_mut() {
                    b.block_ref = r;
                }
                if lk != "citacao" {
                    flush(&mut cur, &mut blocks);
                }
            }
        }
    }
    flush(&mut cur, &mut blocks);
    body.block_ids = ids_seen;
    body.blocks = blocks;

    // links and tags over the visible text (fields removed)
    body.links = scan_links(text, &vis2, from, vis2.len());
    // block ids and link texts are not tags; links are taken out before scanning tags
    let mut vis3 = vis2.clone();
    for l in &body.links {
        blank(&mut vis3, l.span.0, l.span.1);
    }
    let vt = String::from_utf8_lossy(&vis3).into_owned();
    let vb = vt.as_bytes();
    let mut k = from;
    while k < vb.len() {
        if vb[k] == b'#' && (k == 0 || vb[k - 1].is_ascii_whitespace() || vb[k - 1] == b'(') {
            let rest = &vt[k + 1..];
            let len: usize = rest
                .chars()
                .take_while(|c| is_tag_char(*c))
                .map(char::len_utf8)
                .sum();
            let tag = &rest[..len];
            if len > 0 && !tag.chars().all(|c| c.is_ascii_digit()) && !tag.starts_with('/') {
                body.tags.push(Tag {
                    tag: tag.to_owned(),
                    span_start: k,
                });
            }
            k += 1 + len;
            continue;
        }
        k += 1;
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_inside_code_math_comments_html() {
        let t = "~~~\n[[a]] #b\n~~~\n\n    [[c]] #d\n\n`[[e]]` $[[f]]$ %% [[g]] %% <span>[[h]] #i</span>\n\n[[ok]] #sim\n";
        let b = parse(t, 0);
        assert_eq!(
            b.links.iter().map(|l| l.raw.as_str()).collect::<Vec<_>>(),
            vec!["[[ok]]"]
        );
        assert_eq!(
            b.tags.iter().map(|t| t.tag.as_str()).collect::<Vec<_>>(),
            vec!["sim"]
        );
    }

    #[test]
    fn link_parts() {
        let t = "[[Orla#^prazo|x]] ![[img.png|300]] [[doc.pdf#page=3]] [[#Local]] [a](<b c.md>) [d](e%20f.md#H) [s](https://x/y)\n";
        let b = parse(t, 0);
        let l = &b.links;
        assert_eq!(
            (
                l[0].target.as_str(),
                l[0].block_ref.as_deref(),
                l[0].display.as_deref()
            ),
            ("Orla", Some("prazo"), Some("x"))
        );
        assert_eq!((l[1].kind, l[1].target.as_str()), ("embed", "img.png"));
        assert_eq!(l[2].page, Some(3));
        assert_eq!(
            (l[3].target.as_str(), l[3].heading.as_deref()),
            ("", Some("Local"))
        );
        assert_eq!(l[4].target, "b c.md");
        assert_eq!(
            (l[5].target.as_str(), l[5].heading.as_deref()),
            ("e f.md", Some("H"))
        );
        assert_eq!(l[6].kind, "externo");
    }

    #[test]
    fn tags_rules() {
        let b = parse(
            "#a #2026 #2026-x C#d https://x/#y #reunião-semanal (#p) # h\n",
            0,
        );
        let v: Vec<_> = b.tags.iter().map(|t| t.tag.as_str()).collect();
        assert_eq!(v, vec!["a", "2026-x", "reunião-semanal", "p"]);
    }
}
