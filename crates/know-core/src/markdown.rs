//! The reading of a note's Markdown the vault's reader (`know-vault`) and the secret detector (`privacy`) share: what
//! is code, a comment, math or HTML (`mask`), and where an inline field is (`scan_fields`). The detector reads a text
//! as the reader reads it, so that a field the reader takes is never one the detector passes over as code.

/// A line: `(start, end_of_content, end_with_break)`; the content excludes `\r\n` / `\n`.
pub fn lines(text: &str, from: usize) -> Vec<(usize, usize, usize)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut s = from;
    while s < b.len() {
        let nl = b[s..].iter().position(|&c| c == b'\n').map(|k| s + k);
        let (content_end, end) = match nl {
            Some(k) => (if k > s && b[k - 1] == b'\r' { k - 1 } else { k }, k + 1),
            None => (b.len(), b.len()),
        };
        out.push((s, content_end, end));
        s = end;
    }
    out
}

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
    /// What the reader masks as code and closed, in order: a fenced block from its opening line to its closing one,
    /// an inline code span. Not an indented block, nor a fenced block that is never closed (the rest of the note).
    pub code: Vec<(usize, usize)>,
}

/// Where a text starts, to read a piece cut out of a note (a block) as the note's reader may have read it in place:
/// as a note starts (`Normal`), right after a line of text (an indented first line is no code then), or inside a
/// comment (`%%`) or a math block (`$$`) begun before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Start {
    Normal,
    AfterText,
    InComment,
    InMath,
}

/// Turns `v[a..b]` into spaces, keeping its line breaks.
pub fn blank(v: &mut [u8], a: usize, b: usize) {
    for x in &mut v[a..b] {
        if *x != b'\n' {
            *x = b' ';
        }
    }
}

/// The next position at or after `from` where `find` succeeds, asked for again and again with a growing `from` on the same
/// line: an answer that still lies ahead is kept, so a line of hundreds of thousands of `$(`, `[[` or `<b` costs one scan
/// and not one per opener. Each rescan starts past the last answer, so the scans never overlap.
pub struct Ahead {
    asked: usize,
    found: Option<usize>,
    primed: bool,
}

impl Default for Ahead {
    fn default() -> Self {
        Self::new()
    }
}

impl Ahead {
    pub fn new() -> Self {
        Ahead {
            asked: 0,
            found: None,
            primed: false,
        }
    }

    pub fn at(&mut self, from: usize, find: impl FnOnce(usize) -> Option<usize>) -> Option<usize> {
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
    mask_with(text, from, Start::Normal)
}

/// `mask`, for a text that starts as `start` says.
pub fn mask_with(text: &str, from: usize, start: Start) -> Masked {
    let b = text.as_bytes();
    let mut v = b.to_vec();
    blank(&mut v, 0, from);
    let ls = lines(text, from);
    let mut kinds = Vec::with_capacity(ls.len());
    let mut comment_lines = Vec::with_capacity(ls.len());
    let mut fence: Option<(u8, usize)> = None;
    let (mut fence_from, mut code) = (0, Vec::new());
    let (mut in_comment, mut in_math) = (start == Start::InComment, start == Start::InMath);
    let mut prev_blank = start != Start::AfterText;
    let mut prev_list = false;
    for &(s, e, end) in &ls {
        let line = &b[s..e];
        let is_blank = line.iter().all(|c| c.is_ascii_whitespace());
        if let Some((c, n)) = fence {
            blank(&mut v, s, e);
            if fence_close(line, c, n) {
                fence = None;
                code.push((fence_from, e));
            }
            kinds.push((s, e, end, LineKind::Code));
            comment_lines.push(false);
            prev_blank = false;
            continue;
        }
        if !in_comment && !in_math {
            if let Some(f) = fence_open(line) {
                fence = Some(f);
                fence_from = s;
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
                            code.push((j, c));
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
                            .or_default()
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
        code,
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
pub struct InlineField {
    pub key: String,
    pub value: String,
    pub span: (usize, usize),
    /// where its `::` is
    pub colons: usize,
    /// where a bracketed one closes (its `]` or `)`)
    pub close: Option<usize>,
}

/// Inline fields (Dataview): `key:: value` at the start of a line (after a list marker) and `[key:: value]`.
pub fn scan_fields(text: &str, vis: &[u8], s: usize, e: usize, out: &mut Vec<InlineField>) {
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
                            colons: k,
                            close: Some(j),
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
                colons: s + lead + k,
                close: None,
            });
        }
    }
}
