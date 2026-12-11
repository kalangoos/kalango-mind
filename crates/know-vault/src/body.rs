//! Note body (docs/OBSIDIAN.md §3): headings, blocks and block ids, links, tags, tasks, inline fields.
//!
//! The first pass builds a *visible* copy of the text with the same length, where everything the syntax ignores is
//! replaced by spaces: fenced and indented code, inline code, math (`$…$`, `$$…$$`), comments (`%%…%%`) and raw
//! HTML. Every later scan runs over the visible copy, so byte offsets are file offsets and nothing inside code,
//! math, comments or HTML becomes a link, tag or block id.

use know_core::markdown::{blank, scan_fields, Ahead};
pub use know_core::markdown::{list_marker, mask, InlineField, LineKind, Masked};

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
