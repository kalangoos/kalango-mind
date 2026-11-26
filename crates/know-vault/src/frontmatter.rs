//! Properties block (docs/OBSIDIAN.md §3, §4): a YAML block between `---` on line 1 (after the BOM) and the next
//! `---` line. Parsed by a small reader of the YAML subset Obsidian writes (scalars, block and flow lists, block
//! scalars), keeping each key's byte span so edits are range swaps. Anything outside that subset (anchors,
//! aliases, type tags, duplicate keys, tabs in indentation, nested maps) is read as far as possible and marks the
//! block `nao_editavel`.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FmState {
    Ok,
    Absent,
    /// Opened with `---` and never closed: there are no properties, the whole text is body.
    Open,
    NotEditable,
}

impl FmState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Absent => "ausente",
            Self::Open => "aberto",
            Self::NotEditable => "nao_editavel",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub key: String,
    pub ord: usize,
    /// `text`, `list`, `number`, `checkbox`, `date`, `datetime`, `null`, `object`.
    pub ptype: &'static str,
    pub value: Value,
    /// Bytes of the key's lines in the file (key line through its last continuation line, with the line break).
    pub span: (usize, usize),
}

#[derive(Clone, Debug)]
pub struct Frontmatter {
    pub state: FmState,
    /// Whole block, from the opening `---` through the closing line and its break.
    pub span: Option<(usize, usize)>,
    /// Start of the inner lines and of the closing `---` line (where new keys are appended).
    pub inner_start: usize,
    pub closing_start: usize,
    pub body_start: usize,
    pub props: Vec<Property>,
}

impl Frontmatter {
    pub fn get(&self, key: &str) -> Option<&Property> {
        self.props.iter().find(|p| p.key == key)
    }
    pub fn text(&self, key: &str) -> Option<String> {
        match &self.get(key)?.value {
            Value::String(s) => Some(s.clone()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    /// Values of a key as a list (a single text is one item; text with commas is **not** split).
    pub fn list(&self, key: &str) -> Vec<String> {
        match self.get(key).map(|p| &p.value) {
            Some(Value::Array(a)) => a.iter().filter_map(scalar_text).collect(),
            Some(v) => scalar_text(v).into_iter().collect(),
            None => Vec::new(),
        }
    }
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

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

fn strip_comment(v: &str) -> &str {
    // ` #` outside quotes starts a YAML comment
    let b = v.as_bytes();
    let (mut sq, mut dq) = (false, false);
    for i in 0..b.len() {
        match b[i] {
            b'\'' if !dq => sq = !sq,
            b'"' if !sq && (i == 0 || b[i - 1] != b'\\') => dq = !dq,
            b'#' if !sq && !dq && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') => {
                return v[..i].trim_end()
            }
            _ => {}
        }
    }
    v.trim_end()
}

fn unquote(s: &str) -> Option<String> {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::new();
        let mut it = inner.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return Some(s[1..s.len() - 1].replace("''", "'"));
    }
    None
}

fn is_number(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (mant, exp) = match s.find(['e', 'E']) {
        Some(k) => (&s[..k], Some(&s[k + 1..])),
        None => (s, None),
    };
    let mut parts = mant.splitn(2, '.');
    let int = parts.next().unwrap_or("");
    let frac = parts.next();
    let digits = |x: &str| x.bytes().all(|c| c.is_ascii_digit());
    let ok_mant = match frac {
        Some(f) => digits(int) && digits(f) && !(int.is_empty() && f.is_empty()),
        None => !int.is_empty() && digits(int),
    };
    let ok_exp = exp.is_none_or(|e| {
        let e = e.strip_prefix(['-', '+']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    ok_mant && ok_exp
}

fn is_date(s: &str) -> bool {
    know_core::time::parse_date_ns(s).is_some()
}

fn is_datetime(s: &str) -> bool {
    let Some((d, t)) = s.split_once('T') else {
        return false;
    };
    let tb = t.as_bytes();
    is_date(d)
        && (tb.len() == 5 || tb.len() == 8)
        && tb[2] == b':'
        && tb[..2].iter().all(u8::is_ascii_digit)
        && tb[3..5].iter().all(u8::is_ascii_digit)
        && (tb.len() == 5 || tb[5] == b':' && tb[6..8].iter().all(u8::is_ascii_digit))
}

/// Typed plain scalar.
fn scalar(raw: &str) -> (&'static str, Value) {
    if let Some(q) = unquote(raw) {
        return ("text", Value::String(q));
    }
    let s = raw.trim();
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return ("null", Value::Null),
        "true" | "True" | "TRUE" => return ("checkbox", Value::Bool(true)),
        "false" | "False" | "FALSE" => return ("checkbox", Value::Bool(false)),
        _ => {}
    }
    if is_number(s) {
        if let Ok(n) = s.parse::<f64>() {
            if let Some(n) = serde_json::Number::from_f64(n) {
                // integers stay integers in JSON
                let v = if n
                    .as_f64()
                    .is_some_and(|f| f.fract() == 0.0 && f.abs() < 1e15)
                    && !s.contains(['.', 'e', 'E'])
                {
                    Value::from(n.as_f64().unwrap_or(0.0) as i64)
                } else {
                    Value::Number(n)
                };
                return ("number", v);
            }
        }
    }
    if is_datetime(s) {
        return ("datetime", Value::String(s.into()));
    }
    if is_date(s) {
        return ("date", Value::String(s.into()));
    }
    ("text", Value::String(s.into()))
}

fn split_flow(inner: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut sq, mut dq, mut depth) = (false, false, 0i32);
    for c in inner.chars() {
        match c {
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            '[' | '{' if !sq && !dq => depth += 1,
            ']' | '}' if !sq && !dq => depth -= 1,
            ',' if !sq && !dq && depth == 0 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out.into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn item_value(raw: &str) -> Value {
    scalar(raw).1
}

/// Obsidian's `types.json` names to ours.
fn obsidian_type(t: &str) -> Option<&'static str> {
    Some(match t {
        "text" => "text",
        "multitext" | "aliases" | "tags" => "list",
        "number" => "number",
        "checkbox" => "checkbox",
        "date" => "date",
        "datetime" => "datetime",
        _ => return None,
    })
}

/// Parses the properties block of `text` starting at `start` (after the BOM). `types` comes from
/// `.obsidian/types.json`.
pub fn parse(text: &str, start: usize, types: &HashMap<String, String>) -> Frontmatter {
    let absent = Frontmatter {
        state: FmState::Absent,
        span: None,
        inner_start: start,
        closing_start: start,
        body_start: start,
        props: Vec::new(),
    };
    let ls = lines(text, start);
    let Some(first) = ls.first() else {
        return absent;
    };
    if &text[first.0..first.1] != "---" {
        return absent;
    }
    let Some(close_idx) = ls
        .iter()
        .skip(1)
        .position(|l| &text[l.0..l.1] == "---")
        .map(|k| k + 1)
    else {
        return Frontmatter {
            state: FmState::Open,
            ..absent
        };
    };
    let inner = &ls[1..close_idx];
    let close = ls[close_idx];
    let mut editable = true;
    let mut props: Vec<Property> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut i = 0;
    while i < inner.len() {
        let (s, e, _) = inner[i];
        let line = &text[s..e];
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            i += 1;
            continue;
        }
        if line.starts_with([' ', '\t']) || line.starts_with('-') {
            // continuation without a key, or a top-level sequence: not the subset we edit
            editable = false;
            i += 1;
            continue;
        }
        let Some(colon) = find_key_colon(line) else {
            editable = false;
            i += 1;
            continue;
        };
        let key_raw = line[..colon].trim();
        let key = unquote(key_raw).unwrap_or_else(|| key_raw.to_owned());
        let rest = strip_comment(line[colon + 1..].trim_start()).to_owned();
        // continuation lines: indented, or `- item` lines of a block list
        let mut j = i + 1;
        while j < inner.len() {
            let l = &text[inner[j].0..inner[j].1];
            let continues = l.starts_with([' ', '\t'])
                || l.starts_with("- ")
                || l == "-"
                || (l.trim().is_empty() && rest.starts_with(['|', '>']));
            if !continues {
                break;
            }
            j += 1;
        }
        // trailing blank lines do not belong to the key
        while j > i + 1 && text[inner[j - 1].0..inner[j - 1].1].trim().is_empty() {
            j -= 1;
        }
        let cont: Vec<&str> = inner[i + 1..j].iter().map(|l| &text[l.0..l.1]).collect();
        if cont
            .iter()
            .any(|l| l.starts_with('\t') || l.trim_start_matches(' ').starts_with('\t'))
        {
            editable = false;
        }
        if rest.starts_with(['&', '*', '!'])
            || cont.iter().any(|l| {
                let t = l.trim_start().trim_start_matches("- ").trim_start();
                t.starts_with(['&', '*'])
                    || t.starts_with("!!")
                    || t.contains(": &")
                    || t.contains(": *")
            })
        {
            editable = false;
        }
        let (ptype, value) = value_of(&rest, &cont, &mut editable);
        let ptype = types
            .get(&key)
            .and_then(|t| obsidian_type(t))
            .unwrap_or(ptype);
        if !seen.insert(key.clone()) {
            editable = false;
        }
        props.push(Property {
            key,
            ord: props.len(),
            ptype,
            value,
            span: (s, inner[j - 1].2),
        });
        i = j;
    }
    Frontmatter {
        state: if editable {
            FmState::Ok
        } else {
            FmState::NotEditable
        },
        span: Some((first.0, close.2)),
        inner_start: first.2,
        closing_start: close.0,
        body_start: close.2,
        props,
    }
}

/// The `:` that ends a key (followed by a space or the end), outside quotes.
fn find_key_colon(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    let (mut sq, mut dq) = (false, false);
    for i in 0..b.len() {
        match b[i] {
            b'\'' if !dq => sq = !sq,
            b'"' if !sq => dq = !dq,
            b':' if !sq && !dq && (i + 1 == b.len() || b[i + 1] == b' ' || b[i + 1] == b'\t') => {
                return Some(i)
            }
            _ => {}
        }
    }
    None
}

fn value_of(rest: &str, cont: &[&str], editable: &mut bool) -> (&'static str, Value) {
    let rest_noanchor = rest
        .strip_prefix('&')
        .map(|r| r.split_once(' ').map(|x| x.1).unwrap_or(""))
        .unwrap_or(rest)
        .trim();
    if rest_noanchor.starts_with('*') {
        // alias of an anchor: the value is elsewhere
        return ("text", Value::String(rest_noanchor.to_owned()));
    }
    if rest_noanchor.starts_with('[') {
        let mut all = rest_noanchor.to_owned();
        for c in cont {
            all.push(' ');
            all.push_str(strip_comment(c.trim()));
        }
        let inner = all.trim().trim_start_matches('[');
        let inner = inner.strip_suffix(']').unwrap_or(inner);
        return (
            "list",
            Value::Array(split_flow(inner).iter().map(|s| item_value(s)).collect()),
        );
    }
    if rest_noanchor.starts_with('{') {
        *editable = false;
        return ("object", Value::String(rest_noanchor.to_owned()));
    }
    if rest_noanchor.starts_with(['|', '>']) {
        let indent = cont
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        let ls: Vec<&str> = cont
            .iter()
            .map(|l| if l.len() >= indent { &l[indent..] } else { "" })
            .collect();
        let joined = if rest_noanchor.starts_with('|') {
            ls.join("\n")
        } else {
            ls.join(" ")
        };
        return ("text", Value::String(joined));
    }
    if rest_noanchor.is_empty() {
        if cont.is_empty() {
            return ("null", Value::Null);
        }
        let items: Vec<&str> = cont.iter().map(|l| l.trim_start()).collect();
        if items.iter().all(|l| l.starts_with("- ") || *l == "-") {
            let v = items
                .iter()
                .map(|l| item_value(strip_comment(l.trim_start_matches('-').trim())))
                .collect();
            return ("list", Value::Array(v));
        }
        // nested mapping: Obsidian does not show it as a property
        *editable = false;
        return (
            "object",
            Value::String(cont.iter().map(|l| l.trim()).collect::<Vec<_>>().join("; ")),
        );
    }
    if !cont.is_empty() {
        // plain multi-line scalar
        let mut s = rest_noanchor.to_owned();
        for c in cont {
            s.push(' ');
            s.push_str(c.trim());
        }
        return ("text", Value::String(s));
    }
    scalar(rest_noanchor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values() {
        let t = "---\na: \"x: y\"   # c\nb:\n  - um\n  - dois\nc: [tres, 'qu, atro']\nd: 3.5\ne: 48000\nf: true\ng: 2026-11-20\nh: 2026-11-20T14:30\ni:\nj: []\nk: |\n  l1\n  l2\nl: texto, com vírgula\n---\ncorpo";
        let f = parse(t, 0, &HashMap::new());
        assert_eq!(f.state, FmState::Ok);
        let ty: Vec<_> = f.props.iter().map(|p| (p.key.as_str(), p.ptype)).collect();
        assert_eq!(
            ty,
            vec![
                ("a", "text"),
                ("b", "list"),
                ("c", "list"),
                ("d", "number"),
                ("e", "number"),
                ("f", "checkbox"),
                ("g", "date"),
                ("h", "datetime"),
                ("i", "null"),
                ("j", "list"),
                ("k", "text"),
                ("l", "text")
            ]
        );
        assert_eq!(f.text("a").unwrap(), "x: y");
        assert_eq!(f.list("c"), vec!["tres", "qu, atro"]);
        assert_eq!(f.list("l"), vec!["texto, com vírgula"]);
        assert_eq!(f.text("k").unwrap(), "l1\nl2");
        assert_eq!(&t[f.body_start..], "corpo");
        // spans cover the key's lines exactly
        let b = f.get("b").unwrap();
        assert_eq!(&t[b.span.0..b.span.1], "b:\n  - um\n  - dois\n");
    }

    #[test]
    fn states() {
        let none = HashMap::new();
        assert_eq!(parse("# x\n---\n", 0, &none).state, FmState::Absent);
        assert_eq!(parse("\n---\nx\n---\n", 0, &none).state, FmState::Absent);
        assert_eq!(parse("---\na: 1\n\n# corpo", 0, &none).state, FmState::Open);
        assert_eq!(
            parse("---\na: &p\n  b: c\nd: *p\n---\n", 0, &none).state,
            FmState::NotEditable
        );
        assert_eq!(
            parse("---\na: 1\na: 2\n---\n", 0, &none).state,
            FmState::NotEditable
        );
        assert_eq!(
            parse("---\r\ntags:\r\n  - w\r\n---\r\n", 0, &none).props[0].value,
            serde_json::json!(["w"])
        );
    }
}
