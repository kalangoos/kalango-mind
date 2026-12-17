//! Secrets are never stored; personal data is classified (docs/PLANO.md §6.5, §14.7, §14.8).
//!
//! [`redact_secrets`] applies **the same rules** as Kalango Train's `train-ingest::redact` (the same prefix lists,
//! keywords, PEM and JWT shapes and length thresholds, read at kalango-train 7b18a46), reimplemented here because the
//! Train crate pulls its OTLP receiver along. Both are to move to the shared crate `kalango-privacidade` (decision
//! of 2026-11-26, §2); this module is the stand-in until then. One rule here is not in the Train yet (secrets introduced by a
//! keyword, [`keyword_led`]); it goes into the shared crate with the rest (docs/DEFESA.md).

use crate::sensitivity::Sensitivity;

pub const MARK: &str = "[REDACTED]";

/// Generic prefixes: only at the start of a word (avoids `task-…`).
const PREFIXES: &[&str] = &[
    "sk-", "hf_", "AIza", "AKIA", "ASIA", "SG.", "ya29.", "hvs.", "1//0", "EAA",
];
/// Unmistakable prefixes: valid even glued to other characters.
const DISTINCT: &[&str] = &[
    "sk_live_",
    "sk_test_",
    "pk_live_",
    "rk_live_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "glpat-",
    "npm_",
    "whsec_",
    "xapp-",
    "shpat_",
    "shpca_",
    "shpss_",
    "dop_v1_",
    "lin_api_",
    "AGE-SECRET-KEY-",
    "pypi-AgEIcHlwaS5vcmc",
    "dckr_pat_",
    "ntn_",
    "sbp_",
    "glsa_",
    "glc_",
    "dp.st.",
    "dp.pt.",
    "dp.ct.",
    "dp.sa.",
    "sk.eyJ",
    "sq0atp-",
    "sq0csp-",
    "sq0idp-",
    "PMAK-",
    "figd_",
    "ATATT3",
    "NRAK-",
    "glrt-",
    "glptt-",
];
/// Distinct prefixes whose real tokens are plain alphanumerics: the tail stops at `_`/`-`, so an environment
/// variable such as `npm_config_user_agent_…` is not taken for a token.
const ALNUM_TAIL: &[&str] = &[
    "npm_", "shpat_", "shpca_", "shpss_", "whsec_", "lin_api_", "ntn_", "sbp_",
];
/// Webhook URLs whose path is a bearer secret.
const WEBHOOKS: &[&str] = &[
    "hooks.slack.com/services/",
    "discord.com/api/webhooks/",
    "discordapp.com/api/webhooks/",
];
const KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "authorization",
    "private_key",
];

fn is_tok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'=' | b'/' | b'+')
}

fn word_start(b: &[u8], i: usize) -> bool {
    i == 0 || !b[i - 1].is_ascii_alphanumeric()
}

fn run(b: &[u8], mut j: usize, f: impl Fn(u8) -> bool) -> usize {
    while j < b.len() && f(b[j]) {
        j += 1;
    }
    j
}

/// What `secret_at` remembers between positions of one text, so that a long run of token characters is measured once
/// (`eyJ.eyJ.eyJ.…` or `SG.SG.SG.…` made every occurrence scan the same run to its end: quadratic).
#[derive(Default)]
struct Scan {
    /// number of `.` before each byte, built on first use
    dots: Option<Vec<u32>>,
    /// last run of JWT characters: (from, end)
    jwt_run: (usize, usize),
    /// last run of `is_tok` characters: (from, end)
    tok_run: (usize, usize),
}

impl Scan {
    fn dots_between(&mut self, b: &[u8], from: usize, to: usize) -> u32 {
        let d = self.dots.get_or_insert_with(|| {
            let mut v = Vec::with_capacity(b.len() + 1);
            let mut n = 0;
            v.push(0);
            for &c in b {
                n += u32::from(c == b'.');
                v.push(n);
            }
            v
        });
        d[to] - d[from]
    }
}

/// End of the run of `f` characters starting at `from`, reusing the last run when `from` falls inside it.
fn cached_run(b: &[u8], from: usize, cache: &mut (usize, usize), f: impl Fn(u8) -> bool) -> usize {
    if cache.0 <= from && from < cache.1 {
        return cache.1;
    }
    let e = run(b, from, f);
    *cache = (from, e);
    e
}

fn jwt_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')
}

/// Finds the secret starting at `i`, returning the byte range to replace.
fn secret_at(s: &str, lower: &[u8], i: usize, scan: &mut Scan) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let rest = &s[i..];
    if let Some(header) = rest.strip_prefix("-----BEGIN") {
        // public keys and certificates are not secrets; anything else (and any label with PRIVATE) is
        let label = header.trim_start().split("-----").next().unwrap_or("");
        let public = !label.contains("PRIVATE")
            && (label.contains("PUBLIC KEY")
                || label.contains("CERTIFICATE")
                || label.contains("X509 CRL")
                || label.contains("DH PARAMETERS"));
        if public {
            return None;
        }
        let after = i + 10;
        let end = match s[after..].find("-----END") {
            Some(k) => {
                let e = after + k + 8;
                s[e..].find("-----").map_or(s.len(), |z| e + z + 5)
            }
            None => s.len(),
        };
        return Some((i, end));
    }
    if rest.starts_with("eyJ") && word_start(b, i) {
        let j = cached_run(b, i, &mut scan.jwt_run, jwt_char);
        if scan.dots_between(b, i, j) == 2 && j - i >= 30 {
            return Some((i, j));
        }
    }
    // chat webhooks: the path after the host is the secret
    if let Some(p) = WEBHOOKS.iter().find(|p| rest.starts_with(**p)) {
        let j = run(b, i + p.len(), is_tok);
        if j - (i + p.len()) >= 16 {
            return Some((i + p.len(), j));
        }
    }
    // vendor keys that are plain hex or digits-and-letters, found by their exact shape
    if word_start(b, i) {
        let hex = |from: usize, n: usize| {
            b.len() >= from + n
                && b[from..from + n].iter().all(u8::is_ascii_hexdigit)
                && !b.get(from + n).is_some_and(u8::is_ascii_alphanumeric)
        };
        // Twilio API key `SK` + 32 hex; Mailgun `key-` + 32 hex
        if rest.starts_with("SK") && hex(i + 2, 32) {
            return Some((i, i + 34));
        }
        if rest.starts_with("key-") && hex(i + 4, 32) {
            return Some((i, i + 36));
        }
        // Pulumi `pul-` + 40 hex; Mailchimp 32 hex + `-us` + 1 or 2 digits
        if rest.starts_with("pul-") && hex(i + 4, 40) {
            return Some((i, i + 44));
        }
        if hex(i, 32) && rest[32..].starts_with("-us") {
            let d = run(b, i + 35, |c| c.is_ascii_digit()) - (i + 35);
            if (1..=2).contains(&d) && !b.get(i + 35 + d).is_some_and(u8::is_ascii_alphanumeric) {
                return Some((i, i + 35 + d));
            }
        }
        // Notion (old format) `secret_` + 43 letters and digits
        if rest.starts_with("secret_") {
            let e = run(b, i + 7, |c| c.is_ascii_alphanumeric());
            if e - (i + 7) == 43 {
                return Some((i, e));
            }
        }
        // Discord bot token: `[MNO]` + 23 to 25 characters, `.`, 6, `.`, 27 to 38
        if matches!(b[i], b'M' | b'N' | b'O') {
            let part = |from: usize| {
                run(b, from, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')
                })
            };
            let e1 = part(i);
            if (24..=26).contains(&(e1 - i)) && b.get(e1) == Some(&b'.') {
                let e2 = part(e1 + 1);
                if e2 - (e1 + 1) == 6 && b.get(e2) == Some(&b'.') {
                    let e3 = part(e2 + 1);
                    if (27..=38).contains(&(e3 - (e2 + 1))) {
                        return Some((i, e3));
                    }
                }
            }
        }
        // Telegram bot token: 8 to 10 digits, `:AA`, then 33 more of [A-Za-z0-9_-]
        if b[i].is_ascii_digit() {
            let d = run(b, i, |c| c.is_ascii_digit()) - i;
            if (8..=10).contains(&d) && rest[d..].starts_with(":AA") {
                let t = i + d + 1;
                let e = run(b, t, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')
                });
                if e - t == 35 {
                    return Some((i, e));
                }
            }
        }
    }
    if let Some(p) = DISTINCT.iter().find(|p| rest.starts_with(**p)) {
        let j = if ALNUM_TAIL.contains(p) {
            run(b, i + p.len(), |c| c.is_ascii_alphanumeric())
        } else {
            run(b, i + p.len(), is_tok)
        };
        if j - (i + p.len()) >= 16 {
            return Some((i, j));
        }
    }
    if !word_start(b, i) {
        return None;
    }
    if let Some(p) = PREFIXES.iter().find(|p| rest.starts_with(**p)) {
        let j = cached_run(b, i + p.len(), &mut scan.tok_run, is_tok);
        // SendGrid keys are `SG.<id>.<secret>`, two long parts: `SG.Something.Name` stays out
        let aws = matches!(*p, "AKIA" | "ASIA");
        let sendgrid_shape = *p != "SG." || {
            let tail = i + 3;
            scan.dots_between(b, tail, j) == 1
                && b[tail..j]
                    .iter()
                    .position(|&c| c == b'.')
                    .is_some_and(|d| d >= 16 && j - (tail + d + 1) >= 16)
        };
        if sendgrid_shape && (j - (i + p.len()) >= 16 || aws && j - i >= 20) {
            return Some((i, j));
        }
    }
    // Okta: `Authorization: SSWS <token>`
    if lower[i..].starts_with(b"ssws ") {
        let st = i + 5;
        let j = run(b, st, is_tok);
        if j - st >= 20 {
            return Some((st, j));
        }
    }
    if lower[i..].starts_with(b"bearer ") {
        let st = i + 7;
        let j = run(b, st, is_tok);
        if j - st >= 12 {
            return Some((st, j));
        }
    }
    for k in KEYWORDS {
        if !lower[i..].starts_with(k.as_bytes()) {
            continue;
        }
        // `${DB_PASSWORD:-changeme}`: walk back over the name to see the `${`
        // (at most 64 bytes back, so `password_password_…` stays linear)
        let mut name_start = i;
        while name_start > 0
            && i - name_start < 64
            && (b[name_start - 1].is_ascii_alphanumeric() || b[name_start - 1] == b'_')
        {
            name_start -= 1;
        }
        let in_default = shell_default(b, name_start);
        let quote_or_space = |c: u8| matches!(c, b'"' | b'\'' | b' ');
        let j = run(b, i + k.len(), quote_or_space);
        if j >= b.len() || !matches!(b[j], b':' | b'=') {
            return None;
        }
        let (mut st, mut end, quoted) = value_span(s, j + 1);
        // `"private_key": "-----BEGIN PRIVATE KEY-----\n…`: the PEM rule, at its own position, takes the whole block
        if s[st..].starts_with("-----BEGIN") {
            return None;
        }
        // `${DB_PASSWORD:-default}`: the default is the value
        if in_default {
            let d = s[st..end].trim_start_matches(['-', '=', '+']);
            let ds = end - d.len();
            return default_is_secret(d).then_some((ds, end));
        }
        // `PASSWORD=${PW:-default}`: the same, seen from the outer key
        if let Some((a, e)) = shell_default_in(&s[st..end]) {
            return default_is_secret(&s[st + a..st + e]).then_some((st + a, st + e));
        }
        // authorization scheme: keep "Bearer"/"Basic" and redact only the credential
        let scheme = lower[st..end].trim_ascii_end();
        let scheme = scheme.strip_suffix(b")").unwrap_or(scheme);
        if matches!(
            scheme,
            b"bearer"
                | b"basic"
                | b"apikey"
                | b"token"
                | b"digest"
                | b"negotiate"
                | b"ntlm"
                | b"bot"
        ) {
            let q = run(b, end, |c| c == b' ');
            if q > end && q < b.len() {
                st = q;
                end = run(b, q, is_tok);
            } else {
                // `Authorization: Bearer` with nothing after it: the scheme alone is not a credential
                return None;
            }
        }
        let v = &s[st..end];
        // `token: "refresh"` is not a secret: a token needs a value with the look of one (or a long one)
        let weak_token = *k == "token" && !looks_secret_q(v, quoted) && v.len() < 20;
        let capped = !quoted && end - st >= VALUE_CAP;
        let code = code_or_path_q(v, quoted)
            || !quoted && !capped && identifier_like(v)
            || echoes_key(k, v)
            || placeholder(v);
        if end - st >= 6 && !v.starts_with(MARK) && !code && !weak_token {
            return Some((st, if capped { extend_unquoted(s, end) } else { end }));
        }
        return None;
    }
    None
}

/// `Some((text, n))` when something was replaced by [`MARK`]; `None` when the text is unchanged. In order: the
/// Train's rules, `KEY=value` with a secret-like key name, the password in a URI, then secrets introduced by a
/// keyword in a sentence (see [`keyword_led`]).
pub fn redact_secrets(s: &str) -> Option<(String, u32)> {
    // the text as it is seen first (`seen_text`: comments, tags, links and entities as they show, disguised letters as
    // the letters they look like): every pass reads it, and what they take out of it is taken out of `s`
    let seen = seen_text(s).and_then(|v| {
        let (out, _) = passes(&v.text)?;
        splice(s, &seen_cuts(&v, &out))
    });
    match (passes(seen.as_ref().map_or(s, |t| t.0.as_str())), seen) {
        (Some((t, k)), seen) => Some((t, k + seen.map_or(0, |t| t.1))),
        (None, seen) => seen,
    }
}

/// Every pass of [`redact_secrets`], in order, over `s` as it is.
fn passes(s: &str) -> Option<(String, u32)> {
    let mut text = s.to_owned();
    let mut n = 0;
    for pass in [
        shaped_secrets,
        key_value_secrets,
        uri_password,
        card_numbers,
        cli_flags,
        cli_positional,
        spaced_secrets,
        php_define,
        keyword_led,
        joined_secrets,
    ] {
        if let Some((t, k)) = pass(&text) {
            text = t;
            n += k;
        }
    }
    (n > 0).then_some((text, n))
}

/// A text as it is seen, and where each of its bytes came from in the text it was read from (`start[k]..end[k]`).
struct Seen {
    text: String,
    start: Vec<usize>,
    end: Vec<usize>,
}

/// `s` as a reader sees it, for finding a secret's name however it is written: comments taken out (HTML's rules and
/// Obsidian's `%%`, `defense::comment_at`; an unclosed opener only itself), a link's address or reference out
/// (`[senha](x)` and `[senha][1]` read `[senha`, `[[senha|s]]` and `[[senha]]` read `senha`; tags stay: the run after a
/// name reads them, whatever their number, and `Option<String>` is no tag), entities decoded (`&#58;`, `&colon;`,
/// `&nbsp;`), invisible characters out, every other character NFKC-folded and its look-alike letters as Latin ones
/// (`ｓｅｎｈａ`, `sеnha` with a Cyrillic `е`). `None` when it is `s`.
fn seen_text(s: &str) -> Option<Seen> {
    use unicode_normalization::UnicodeNormalization;
    if !seen_differs(s) {
        return None;
    }
    let mut v = Seen {
        text: String::with_capacity(s.len()),
        start: Vec::with_capacity(s.len()),
        end: Vec::with_capacity(s.len()),
    };
    let push = |v: &mut Seen, t: &str, a: usize, z: usize| {
        v.text.push_str(t);
        v.start.extend(std::iter::repeat_n(a, t.len()));
        v.end.extend(std::iter::repeat_n(z, t.len()));
    };
    let mut next = crate::defense::NextCloser::default();
    let mut wiki = false;
    // (a link's text was opened on this line: only then is `](` or `][` a link's address)
    let mut bracket = false;
    let mut buf = [0u8; 4];
    let b = s.as_bytes();
    // (the end of a link's address or alias, `)` or `]`, within a bound and on its line)
    let closer = |from: usize, close: u8| -> Option<usize> {
        b[from..]
            .iter()
            .take(512)
            .position(|&c| c == close || c == b'\n')
            .filter(|&e| b[from + e] == close)
            .map(|e| from + e + 1)
    };
    let mut k = 0;
    while k < s.len() {
        let rest = &s[k..];
        if rest.starts_with(MARK) {
            push(&mut v, MARK, k, k + MARK.len());
            k += MARK.len();
            continue;
        }
        if let Some(c) = crate::defense::comment_at(s, k, &mut next) {
            k += match c {
                crate::defense::Comment::Closed { len, .. } => len,
                crate::defense::Comment::Unclosed { opener } => opener,
            };
            continue;
        }
        if rest.starts_with("[[") {
            wiki = true;
            k += 2;
            continue;
        }
        if wiki && rest.starts_with("]]") {
            wiki = false;
            k += 2;
            continue;
        }
        if wiki && rest.starts_with('|') {
            if let Some(e) = closer(k, b']') {
                k = e - 1;
                continue;
            }
        }
        if bracket && (rest.starts_with("](") || rest.starts_with("][")) {
            if let Some(e) = closer(
                k + 2,
                if rest.as_bytes()[1] == b'(' {
                    b')'
                } else {
                    b']'
                },
            ) {
                k = e;
                continue;
            }
        }
        if rest.starts_with('&') {
            if let Some((len, c)) = seen_entity(s, k) {
                if let Some(c) = c {
                    push(&mut v, c.encode_utf8(&mut buf), k, k + len);
                }
                k += len;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        let z = k + c.len_utf8();
        match c {
            '[' => bracket = true,
            ']' | '\n' => bracket = false,
            _ => {}
        }
        if !crate::defense::invisible(c) {
            if c.is_ascii() {
                push(&mut v, c.encode_utf8(&mut buf), k, z);
            } else {
                let one: String = std::iter::once(c).nfkc().collect();
                push(&mut v, &crate::defense::latin_skeleton(&one), k, z);
            }
        }
        k = z;
    }
    (v.text != s).then_some(v)
}

/// Whether [`seen_text`] would read `s` otherwise than it is: a comment's or a link's opener, an entity, or a character
/// that is invisible or reads as another (looked at byte by byte: a text with none costs one pass, nothing built).
fn seen_differs(s: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let b = s.as_bytes();
    // (most texts have none of the bytes that start one: found by `memchr`, before looking closer)
    if s.is_ascii() && !b"<%[]&".iter().any(|c| b.contains(c)) {
        return false;
    }
    b.iter().enumerate().any(|(i, &c)| match c {
        b'<' => matches!(b.get(i + 1), Some(b'!' | b'?')),
        b'%' => b.get(i + 1) == Some(&b'%'),
        b'[' => b.get(i + 1) == Some(&b'['),
        b']' => matches!(b.get(i + 1), Some(b'(' | b'[')),
        b'&' => seen_entity(s, i).is_some(),
        // (the first byte of a character that is not ASCII)
        0xc0.. => s[i..].chars().next().is_some_and(|ch| {
            let one: String = std::iter::once(ch).nfkc().collect();
            crate::defense::invisible(ch)
                || one != ch.to_string()
                || crate::defense::latin_skeleton(&one) != one
        }),
        _ => false,
    })
}

/// An entity at byte `i` of `s` as a page shows it: its length, and the character (None: it shows as nothing). Numeric
/// (`&#58;`, `&#x3a;`, the `;` optional) or one of the names of what may stand between a name and its value.
fn seen_entity(s: &str, i: usize) -> Option<(usize, Option<char>)> {
    let b = s.as_bytes();
    if b.get(i + 1) == Some(&b'#') {
        let hex = matches!(b.get(i + 2), Some(b'x' | b'X'));
        let st = i + 2 + usize::from(hex);
        let mut j = st;
        while j < b.len() && j - st < 8 && (b[j] as char).is_digit(if hex { 16 } else { 10 }) {
            j += 1;
        }
        if j == st {
            return None;
        }
        let c = u32::from_str_radix(&s[st..j], if hex { 16 } else { 10 })
            .ok()
            .and_then(char::from_u32)?;
        let len = j - i + usize::from(b.get(j) == Some(&b';'));
        return Some((len, (!crate::defense::invisible(c)).then_some(c)));
    }
    let j = i
        + 1
        + b[i + 1..]
            .iter()
            .take(32)
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
    if j == i + 1 || b.get(j) != Some(&b';') {
        return None;
    }
    let c = match &s[i + 1..j] {
        "colon" => ':',
        "equals" => '=',
        "semi" => ';',
        "comma" => ',',
        "period" => '.',
        "sol" => '/',
        "bsol" => '\\',
        "verbar" | "vert" | "VerticalLine" => '|',
        "lpar" => '(',
        "rpar" => ')',
        "lsqb" | "lbrack" => '[',
        "rsqb" | "rbrack" => ']',
        "lcub" | "lbrace" => '{',
        "rcub" | "rbrace" => '}',
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "grave" => '`',
        "ast" | "midast" => '*',
        "lowbar" | "UnderBar" => '_',
        "hyphen" | "dash" | "minus" => '-',
        "excl" => '!',
        "num" => '#',
        "dollar" => '$',
        "percnt" => '%',
        "plus" => '+',
        "commat" => '@',
        "quest" => '?',
        "Hat" => '^',
        "tilde" => '~',
        "nbsp" | "ensp" | "emsp" | "thinsp" | "hairsp" | "numsp" | "puncsp" | "Tab"
        | "NonBreakingSpace" => ' ',
        "shy" | "zwnj" | "zwj" | "ZeroWidthSpace" | "NoBreak" => return Some((j - i + 1, None)),
        _ => return None,
    };
    Some((j - i + 1, Some(c)))
}

/// Where the passes took values out of a seen text (`out` is `v.text` with each value as [`MARK`]), as byte ranges of
/// the text it was read from. Each value is between two runs of `out` that are `v.text`'s own; where those runs could
/// sit in more than one place, every gap of the first and of the last placement is taken (more, never less). When they
/// cannot be placed at all, all that differs (from the first byte to the last) goes.
fn seen_cuts(v: &Seen, out: &str) -> Vec<(usize, usize)> {
    let t = v.text.as_str();
    let chunks: Vec<&str> = out.split(MARK).collect();
    let gaps = |left: bool| -> Option<Vec<(usize, usize)>> {
        let last = chunks.len() - 1;
        let mut at = vec![0usize; chunks.len()];
        if left {
            if !t.starts_with(chunks[0]) {
                return None;
            }
            let mut pos = chunks[0].len();
            for (i, c) in chunks.iter().enumerate().skip(1) {
                let from = (pos + 1..=t.len()).find(|&p| t.is_char_boundary(p))?;
                let p = if i == last {
                    let p = t.len().checked_sub(c.len())?;
                    (p >= from && t.ends_with(c)).then_some(p)?
                } else {
                    from + t[from..].find(c)?
                };
                at[i] = p;
                pos = p + c.len();
            }
        } else {
            if !t.ends_with(chunks[last]) {
                return None;
            }
            let mut pos = t.len().checked_sub(chunks[last].len())?;
            at[last] = pos;
            for i in (0..last).rev() {
                let c = chunks[i];
                let until = (0..pos).rev().find(|&p| t.is_char_boundary(p))?;
                let p = if i == 0 {
                    (c.len() <= until && t.starts_with(c)).then_some(0)?
                } else {
                    t[..until].rfind(c)?
                };
                at[i] = p;
                pos = p;
            }
        }
        Some(
            (1..chunks.len())
                .map(|i| (at[i - 1] + chunks[i - 1].len(), at[i]))
                .collect(),
        )
    };
    let mut cuts: Vec<(usize, usize)> = match (gaps(true), gaps(false)) {
        (Some(a), Some(b)) => a.into_iter().chain(b).filter(|(x, y)| x < y).collect(),
        _ => {
            let p = t
                .bytes()
                .zip(out.bytes())
                .take_while(|(x, y)| x == y)
                .count();
            let q = t
                .bytes()
                .rev()
                .zip(out.bytes().rev())
                .take_while(|(x, y)| x == y)
                .count();
            vec![(
                p.min(t.len()),
                t.len().saturating_sub(q).max(p.min(t.len())),
            )]
        }
    };
    cuts.retain(|(x, y)| x < y);
    let mut mapped: Vec<(usize, usize)> = cuts
        .into_iter()
        .map(|(x, y)| (v.start[x], v.end[y - 1]))
        .collect();
    mapped.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, z) in mapped {
        match merged.last_mut() {
            Some(m) if a <= m.1 => m.1 = m.1.max(z),
            _ => merged.push((a, z)),
        }
    }
    merged
}

/// An HTML tag of a few letters at the start of `s` (`<code>`, `</b>`, `<em class="x">`): markup that wraps a name or
/// a value without being part of it. Its length in bytes, or 0.
fn tag_len(s: &str) -> usize {
    let b = s.as_bytes();
    if b.first() != Some(&b'<') {
        return 0;
    }
    let mut k = 1 + usize::from(b.get(1) == Some(&b'/'));
    if !b.get(k).is_some_and(|c| c.is_ascii_alphabetic()) {
        return 0;
    }
    while k < b.len() && k < 64 {
        match b[k] {
            b'>' => return k + 1,
            b'<' | b'\n' => return 0,
            _ => k += 1,
        }
    }
    0
}

/// What lies between a secret's name and its value, as [`joined_secrets`] reads it.
struct Gap {
    /// Where the value starts.
    end: usize,
    /// How many of its characters are not blanks (a mark, a sign, a bracket, a quote, a tag).
    marks: usize,
    /// Whether a line break is in it (one, after a mark).
    line: bool,
    /// Whether markup is in it (a code span, emphasis, a highlight, a tag, a bracket): the other passes do not read
    /// through it, so this one judges what follows whatever the sign.
    markup: bool,
    /// Whether the value opens with a quote or a backtick.
    quoted: bool,
}

/// The run after a name at `j`: ANY characters that are not letters or digits (blanks, signs, punctuation, brackets,
/// quotes, the marks of Markdown, HTML tags), at most one line break after a mark, up to [`GAP_CAP`] bytes. What ends it
/// starts the value.
fn gap_after(s: &str, j: usize) -> Gap {
    let mut g = Gap {
        end: j,
        marks: 0,
        line: false,
        markup: false,
        quoted: false,
    };
    let mut k = j;
    // (the cap counts the signs only: blanks and markup, however long, never end the run before its value)
    let mut signs = 0usize;
    while k < s.len() && signs <= GAP_CAP {
        let rest = &s[k..];
        // (what an earlier pass took out stays as it is, and may have been the separator, not the value: `PASSWORD==⇒⇒`
        // read as `PASSWORD=` and a value `=⇒⇒`; what follows it is judged as any value)
        if let Some(after) = rest.strip_prefix(MARK) {
            // (only when something is glued to it: `session=[REDACTED]; Path=/` is a value taken out and the next field)
            let next = after.chars().next();
            if next.is_none_or(|c| c.is_whitespace() || matches!(c, ';' | ',' | '&')) {
                break;
            }
            g.marks += 1;
            g.markup = true;
            g.quoted = false;
            k += MARK.len();
            continue;
        }
        let t = tag_len(rest);
        if t > 0 {
            g.marks += 1;
            g.markup = true;
            g.quoted = false;
            k += t;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        if c.is_alphanumeric() {
            break;
        }
        if c == '\n' {
            if g.marks == 0 || g.line {
                break;
            }
            g.line = true;
        } else if c == '\t' {
            // (a tab joins, as a column of a table)
            g.marks += 1;
        } else if !c.is_whitespace() {
            g.marks += 1;
            signs += c.len_utf8();
            g.markup |= matches!(c, '`' | '*' | '_' | '~' | '(' | '[' | '{' | '<' | '>');
            g.quoted = matches!(c, '"' | '\'' | '`');
        }
        k += c.len_utf8();
    }
    g.end = k;
    g
}

/// `ABC-123`: a ticket's or an issue's id.
fn ticket_like(v: &str) -> bool {
    v.split_once('-').is_some_and(|(a, n)| {
        a.len() >= 2
            && a.bytes().all(|c| c.is_ascii_uppercase())
            && !n.is_empty()
            && n.bytes().all(|c| c.is_ascii_digit())
    })
}

/// How many bytes of signs after a name [`joined_secrets`] reads before its value (blanks and markup do not count): room
/// for any separator, never a sentence.
const GAP_CAP: usize = 40;

/// The text as it is seen, for finding secret names (`ｓｅｎｈａ`, `sеnha` with a Cyrillic `е`, `se\u{200b}nha`): without
/// invisible characters, each character NFKC-folded and its look-alike letters as Latin ones
/// (`crate::defense::visible`), with, for each byte of it, where its character starts in `s`. `None` when it is `s`.
fn seen_with_places(s: &str) -> Option<(String, Vec<usize>)> {
    use unicode_normalization::UnicodeNormalization;
    if s.is_ascii() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut at = Vec::with_capacity(s.len() + 1);
    let mut buf = [0u8; 4];
    for (k, c) in s.char_indices() {
        if crate::defense::invisible(c) {
            continue;
        }
        let one: &str = c.encode_utf8(&mut buf);
        let seen = crate::defense::latin_skeleton(&one.nfkc().collect::<String>());
        for _ in 0..seen.len() {
            at.push(k);
        }
        out.push_str(&seen);
    }
    at.push(s.len());
    (out != s).then_some((out, at))
}

/// A secret-like key name (`secret_key_name`), quoted or not, wrapped or not, joined to its value by any run of
/// characters that are not letters or digits ([`gap_after`]: signs, punctuation, brackets, quotes, Markdown marks, HTML
/// tags, at least one that is not a blank, at most one line break after it), inside anything that wraps it: a code
/// span, a fence, an HTML `<code>`, emphasis, a quote, a list item. The name is also read as it is seen
/// ([`seen_with_places`]): a full-width name, a look-alike letter or an invisible character inside it is the name. The
/// other passes read the forms they know (`KEY=value`, `key: value`); this one is the floor under all of them, so no
/// separator and no wrapping lets a value through: the value ends at a blank, a quote, a backtick or a `<`, and is a
/// secret by its shape (`looks_secret_q`), never a placeholder.
fn joined_secrets(s: &str) -> Option<(String, u32)> {
    let seen = seen_with_places(s);
    let (text, at): (&str, Option<&[usize]>) = match &seen {
        Some((t, at)) => (t.as_str(), Some(at.as_slice())),
        None => (s, None),
    };
    let cuts = joined_cuts(text, |a, z| {
        at.is_some_and(|at| s[at[a]..at[z]] != text[a..z])
    });
    let cuts: Vec<(usize, usize)> = match at {
        Some(at) => cuts.into_iter().map(|(a, z)| (at[a], at[z])).collect(),
        None => cuts,
    };
    splice(s, &cuts)
}

/// The values [`joined_secrets`] takes out of `s` (as it is seen), as byte ranges of `s`; `disguised(a, z)` says whether
/// the name at `a..z` was written otherwise than it is seen.
fn joined_cuts(s: &str, disguised: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let mut cuts = Vec::new();
    // (a text that holds none of what a secret's name is made of names none, `secret_key_name`: nothing to walk)
    let low = s.to_ascii_lowercase();
    if !SECRET_KEY_PARTS
        .iter()
        .chain(SECRET_KEY_SUFFIXES)
        .chain(&["key", "chave"])
        .any(|w| low.contains(w))
    {
        return cuts;
    }
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !(b[i].is_ascii_alphabetic() && word_start(b, i)) {
            i += 1;
            continue;
        }
        let ks = i;
        i = run(b, i, |c| {
            c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')
        });
        // the name ends where the run does, or, glued to its value by `-`, `.` or `_` (`db_pass-Xk9…`, `PASSWORD.Xk9…`),
        // at one of them inside it: each such end is judged when the name before it ends with a secret's word (a cheap
        // look before the costly `secret_key_name`), then the run's own end
        let whole_key = s[ks..i].trim_end_matches(['-', '.', '_']);
        // (`_` is a name's own letter, `secret_Zq8…`, `api_key_header`: only `-` and `.` part a name from its value, and
        // only in a name's length, so a long run costs no more than its length)
        let mut ends: Vec<usize> = (ks + 1..ks + whole_key.len().min(64))
            .filter(|&p| matches!(b[p], b'-' | b'.'))
            .map(|p| ks + s[ks..p].trim_end_matches(['_', '-', '.']).len())
            .filter(|&p| {
                let l = low[ks..p].trim_end_matches(|c: char| c.is_ascii_digit());
                SECRET_KEY_PARTS
                    .iter()
                    .chain(SECRET_KEY_SUFFIXES)
                    .chain(&["key", "chave"])
                    .any(|w| l.ends_with(w))
            })
            .collect();
        ends.push(ks + whole_key.len());
        ends.dedup();
        for j in ends {
            match judge_joined(s, ks, j, &disguised) {
                Joined::Cut(a, z) => {
                    cuts.push((a, z));
                    i = z;
                    break;
                }
                Joined::Past(z) => {
                    i = z;
                    break;
                }
                Joined::No => {}
            }
        }
    }
    cuts
}

/// What [`judge_joined`] made of a name and what follows it.
enum Joined {
    /// A value to take out.
    Cut(usize, usize),
    /// No value, and the scan goes on from here (a run too long to be one).
    Past(usize),
    No,
}

/// The name `s[ks..j]` and what follows it: a separator ([`gap_after`]) and a value that is a secret by its shape.
fn judge_joined(s: &str, ks: usize, j: usize, disguised: &impl Fn(usize, usize) -> bool) -> Joined {
    let b = s.as_bytes();
    let key = &s[ks..j];
    let g = gap_after(s, j);
    if g.marks == 0 {
        return Joined::No;
    }
    let vs = g.end;
    // (a value taken out already is no value here)
    if s[vs..].starts_with(MARK) {
        return Joined::No;
    }
    // (a `$` right before it: only a real variable reference is no value, `$TOKEN`, `${DB_PASSWORD}`; a default,
    // `${PW:-x}`, is judged as any value; anything else, `$hunter2xyz`, `${unclosed`, is a value that starts with `$`)
    let lead = &s[j..vs];
    if lead.ends_with('$') || lead.ends_with("${") {
        let at = j + lead.len() - if lead.ends_with("${") { 2 } else { 1 };
        let te = s[vs..]
            .char_indices()
            .take_while(|&(k, c)| {
                k <= VALUE_CAP && !(c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<'))
            })
            .last()
            .map_or(vs, |(k, c)| vs + k + c.len_utf8());
        let t = s[at..te].trim_end_matches([',', ';', ')', ']', '.']);
        if shell_var(t) {
            return Joined::No;
        }
        if t.starts_with("${") && t.ends_with('}') {
            if let Some((a, e)) = shell_default_in(t) {
                return if default_is_secret(&t[a..e]) && secret_key_name(key) {
                    Joined::Cut(at + a, at + e)
                } else {
                    Joined::No
                };
            }
        }
    }
    // (read up to `VALUE_CAP` bytes: a longer run is no value, and an unbounded look made a line of keys quadratic)
    let ve = s[vs..]
        .char_indices()
        .take_while(|&(k, c)| {
            k <= VALUE_CAP && !(c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<'))
        })
        .last()
        .map_or(vs, |(k, c)| vs + k + c.len_utf8());
    let long = ve - vs > VALUE_CAP;
    let whole = &s[vs..ve];
    let v = whole.trim_end_matches([',', ';', ')', ']', '}', '.', '*', '_', '~', '=', '|', '>']);
    // (fewer than four bytes is no secret, `looks_secret_q`: judged first, as it costs nothing)
    if !long && v.len() < 4 {
        return Joined::No;
    }
    let sep: String = s[j..vs]
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\''))
        .collect();
    // (the name or its separator written otherwise than seen, `ｓｅｎｈａ`, `senha：`: the other passes would not read it)
    let hidden = disguised(ks, vs);
    // (`key: value` and `key=value` are judged by the passes that know them, with their exceptions, unless markup or a
    // disguised name keeps them from reading it; `>` right after the name joins only after `-` or `=`, as an arrow:
    // `<password>` is an element)
    let plain = !g.line && !g.markup && !hidden;
    if plain && (sep == ":" || sep == "=") || s[j..vs].starts_with(['>', '＞']) {
        return Joined::No;
    }
    if long {
        return if secret_key_name(key) {
            Joined::Past(ve)
        } else {
            Joined::No
        };
    }
    // (`Credential::SasToken`: a path in code, a type and its member; a value of letters only after `::`)
    let path = sep == "::" && !g.quoted && v.chars().all(|c| c.is_ascii_alphabetic() || c == '_');
    // (an id in brackets after the name, `pin (RISK-005)`, names a ticket)
    let ticket = g.markup && ticket_like(v);
    if path
        || ticket
        || placeholder(v)
        || !looks_secret_q(whole, g.quoted)
        || !looks_secret_q(v, g.quoted)
        || !secret_key_name(key)
    {
        return Joined::No;
    }
    // (a sign written right before it is the value's too, `senha: !Xk9…`)
    let mut cs = vs;
    while cs > j
        && matches!(
            b[cs - 1],
            b'!' | b'@' | b'#' | b'$' | b'%' | b'&' | b'+' | b'?' | b'^'
        )
    {
        cs -= 1;
    }
    Joined::Cut(cs, vs + v.len())
}

/// Parts of a key name that say its value is a secret (`DB_PASS`, `SENHA_BANCO`, `secret_key`, `db.pwd`).
const SECRET_KEY_PARTS: &[&str] = &[
    "pass",
    "passwd",
    "password",
    "pwd",
    "secret",
    "senha",
    "token",
    "pin",
    "apikey",
    "credential",
    "credentials",
    "credencial",
    "credenciais",
    "passphrase",
    "privatekey",
    "psk",
    "session",
    "sessionid",
    "phpsessid",
    "jsessionid",
    "sid",
    "passwort",
    "kennwort",
    "contrasena",
    "contraseña",
    "mdp",
];
/// Words that make a name a secret when they end it with no separator (`PGPASSWORD`, `DBPASSWORD`, `clientsecret`,
/// `githubtoken`, `dbsenha`).
const SECRET_KEY_SUFFIXES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "privatekey",
    "senha",
    "credentials",
    "credential",
    "passwort",
    "contrasena",
    "accountkey",
    "sharedaccesskey",
];
/// `key`/`chave` is a secret only with one of these (`api_key`, `AWS_SECRET_ACCESS_KEY`, `chave_privada`).
const KEY_QUALIFIERS: &[&str] = &[
    "api",
    "secret",
    "private",
    "privada",
    "access",
    "priv",
    "signing",
    "encryption",
    "master",
    "acesso",
];

/// Last words of a name that say the value describes a secret instead of being one (`api_key_header`, `secret_name`,
/// `password_file`, `token_type`, `session_timeout`).
const NOT_SECRET_LAST: &[&str] = &[
    "header",
    "name",
    "path",
    "file",
    "type",
    "field",
    "env",
    "prefix",
    "length",
    "size",
    "count",
    "ttl",
    "expiry",
    "expires",
    "timeout",
    "url",
    "uri",
    "endpoint",
    "policy",
    "provider",
    "algorithm",
    "alg",
];

fn secret_key_name(key: &str) -> bool {
    // (no secret's name is shorter than three letters: `pwd`, `pin`, `key`; read on every `key: value`, the rest costs)
    if key.len() < 3 {
        return false;
    }
    // `Secret.Collection`, `Secret.Retrievable`: a type and its member in API docs, not a secret's name
    let segments: Vec<&str> = key.split('.').collect();
    if segments.len() >= 2
        && segments
            .iter()
            .all(|g| g.starts_with(|c: char| c.is_ascii_uppercase()))
    {
        return false;
    }
    let parts: Vec<String> = key
        .split(['_', '-', '.'])
        .filter(|p| !p.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if parts
        .last()
        .is_some_and(|l| NOT_SECRET_LAST.contains(&l.as_str()))
    {
        return false;
    }
    // kubectl `client-key-data: <base64>`
    key.to_ascii_lowercase().contains("key-data")
        || key.to_ascii_lowercase().contains("key_data")
        // Laravel `APP_KEY=base64:…`
        ||    (parts.len() == 2 && parts[0] == "app" && parts[1] == "key")
        || parts.iter().any(|p| SECRET_KEY_PARTS.contains(&p.as_str()))
        || parts
            .iter()
            .any(|p| SECRET_KEY_SUFFIXES.iter().any(|w| p.ends_with(w)))
        || (parts.iter().any(|p| p == "key" || p == "chave")
            && parts.iter().any(|p| KEY_QUALIFIERS.contains(&p.as_str())))
}

/// Whether the name starting at `ks` sits inside `${NAME:-default}`: the default is no `NAME: value`.
fn shell_default(b: &[u8], ks: usize) -> bool {
    ks >= 2 && b[ks - 1] == b'{' && b[ks - 2] == b'$'
}

/// `${NAME:-default}`, `${NAME:=default}`, `${NAME-default}`, `${NAME=default}` at the start of `v`: the byte range of
/// the default inside `v`.
fn shell_default_in(v: &str) -> Option<(usize, usize)> {
    let rest = v.strip_prefix("${")?;
    let name = rest
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
        .count();
    let after = &rest[name..];
    let op = [":-", ":=", "-", "="]
        .iter()
        .find(|o| after.starts_with(**o))?;
    let a = 2 + name + op.len();
    // the default is looked for in a window of 256 bytes: a longer one is not a default, and an unbounded `rfind` made
    // a line of many `${X:-` quadratic
    let mut hi = (a + 256).min(v.len());
    while !v.is_char_boundary(hi) {
        hi -= 1;
    }
    let e = v.as_bytes()[a..hi]
        .iter()
        .rposition(|&c| c == b'}')
        .map_or(hi, |k| a + k);
    (name > 0 && e >= a).then_some((a, e))
}

/// A shell default is checked like any other value: it is a secret unless it is a literal placeholder.
fn default_is_secret(d: &str) -> bool {
    !d.is_empty() && !placeholder(d) && looks_secret(d)
}

/// Whether `s` starts with `name=` (a query-string or form key), used to tell a `&` that separates fields from a `&`
/// inside a secret.
fn starts_key_eq(s: &str) -> bool {
    let n = s
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        .count();
    n > 0 && s.as_bytes().get(n) == Some(&b'=')
}

/// The value after a `key:`/`key=` whose separator ends at `from`. In quotes: everything up to the closing quote on
/// the same line (spaces, `&`, `;`, `,`, `}` included). Without quotes: up to a space, a quote or the end of the line;
/// `&`, `;`, `,`, `}` and `)` belong to the value unless they close it (followed by a space, a quote, another such
/// character or the end), and a `&` also separates when a `name=` follows it (query string). The flag tells whether
/// the value was quoted.
fn value_span(s: &str, from: usize) -> (usize, usize, bool) {
    let b = s.as_bytes();
    let mut st = from;
    while st < b.len() && matches!(b[st], b' ' | b'\t' | b':' | b'=') {
        st += 1;
    }
    // `senha:: [[gatinhoazul]]`, a link in a note: the text inside it is the value, judged as a quoted one
    if s[st..].starts_with("[[") {
        if let Some(k) = s[st + 2..].find([']', '\n']) {
            if k > 0 && s[st + 2 + k..].starts_with("]]") {
                return (st + 2, st + 2 + k, true);
            }
        }
    }
    if let Some(&q) = b.get(st).filter(|c| matches!(c, b'"' | b'\'')) {
        // one forward scan that stops at the closing quote or the end of the line (never to the end of the text:
        // that made a line of many `password="a" ` quadratic)
        if let Some(k) = b[st + 1..].iter().position(|&c| c == q || c == b'\n') {
            if b[st + 1 + k] == q {
                return (st + 1, st + 1 + k, true);
            }
        }
        st += 1; // unterminated: the rest of the word
    }
    (
        st,
        scan_unquoted(s, st, (st + VALUE_CAP).min(b.len())),
        false,
    )
}

/// An unquoted value is judged on its first `VALUE_CAP` bytes; a longer one is cut at the cap here and extended to its
/// real end only when it is going to be redacted (`extend_unquoted`). Without the cap, a line of many keys whose values
/// run to the end of the line would be scanned and judged once per key: quadratic.
const VALUE_CAP: usize = 256;

/// Scans an unquoted value from `st` to its end, or to `limit`.
fn scan_unquoted(s: &str, st: usize, limit: usize) -> usize {
    let b = s.as_bytes();
    let mut e = st;
    let mut depth = 0u32; // `(` opened inside the value: its `)` belongs to it
    while e < limit && !b[e].is_ascii_whitespace() && !matches!(b[e], b'"' | b'\'' | b'`') {
        // `</code>`, `</kbd>`: the closing tag of inline code is not part of the value
        if b[e] == b'<' && b.get(e + 1) == Some(&b'/') {
            break;
        }
        if b[e] == b'(' {
            depth += 1;
        } else if b[e] == b')' && depth > 0 {
            depth -= 1;
            e += 1;
            continue;
        }
        if matches!(b[e], b'&' | b';' | b',' | b'}' | b')') {
            let closes = match b.get(e + 1) {
                None => true,
                Some(n) if n.is_ascii_whitespace() => true,
                Some(b'"' | b'\'' | b',' | b';' | b'}' | b')' | b'&') => true,
                Some(_) => matches!(b[e], b'&' | b';') && starts_key_eq(&s[e + 1..]),
            };
            if closes {
                break;
            }
        }
        e += 1;
    }
    e
}

/// The real end of an unquoted value that `value_span` cut at the cap.
fn extend_unquoted(s: &str, end: usize) -> usize {
    scan_unquoted(s, end, s.len())
}

/// A note's inline field (Dataview) whose key ends at the `::` at `c`: one the vault's reader takes (`Reading`), or one
/// the detector reads the same way on its own: a key of letters, digits, `_`, `-` and spaces that either starts its
/// line (after the indentation or a list marker, and the `::` is the line's first) or follows a `[` or a `(` (the field
/// then ends at the matching closer). A table cell (`| senha::…`), a quote and a task count too, though the reader does
/// not take them: a field the detector reads where the reader does not only cleans more. The key is given as one name
/// (`minha senha` → `minha_senha`), as the reader keeps it whole.
struct FieldAt {
    /// the key as one name
    name: String,
    /// the bracket that opened it (`[` or `(`), when it is one
    opener: Option<u8>,
    /// where the reader closes it, when it is bracketed
    close: Option<usize>,
}

/// How the vault's reader may read a text, for its inline fields (`markdown`, the reader's own code): as a note, from
/// its start, after a byte order mark and after its properties block; and, as a piece cut out of a note (a block), one
/// begun right after a line of text, or inside a comment or a math block when its first line closes one (else the
/// reader would have left that whole line out of the block). The detector takes a field that any of them takes, and
/// passes over as code only what all of them take for code that a fence or a code span closed (`Masked::code`): a
/// fenced block never closed is not passed over (it runs to the end of the note, so one stray fence would hide all of
/// it).
struct Reading {
    /// each field some reading takes, by its `::` (the first reading's)
    fields: std::collections::HashMap<usize, FieldAt>,
    code: Vec<(usize, usize)>,
}

impl Reading {
    fn of(s: &str) -> Reading {
        use crate::markdown::{lines, mask_with, scan_fields, LineKind, Start};
        let first = &s[..s.find('\n').unwrap_or(s.len())];
        let mut starts = vec![(0, Start::Normal)];
        if first.starts_with("    ") || first.starts_with('\t') {
            starts.push((0, Start::AfterText));
        }
        if first.contains("%%") {
            starts.push((0, Start::InComment));
        }
        if first.contains("$$") {
            starts.push((0, Start::InMath));
        }
        let bom = if s.starts_with('\u{feff}') { 3 } else { 0 };
        if bom > 0 {
            starts.push((bom, Start::Normal));
        }
        // a properties block, where the reader finds one (`know-vault` `frontmatter::parse`)
        let ls = lines(s, bom);
        if ls.first().is_some_and(|l| &s[l.0..l.1] == "---") {
            if let Some(l) = ls.iter().skip(1).find(|l| &s[l.0..l.1] == "---") {
                starts.push((l.2, Start::Normal));
            }
        }
        let mut fields: std::collections::HashMap<usize, FieldAt> =
            std::collections::HashMap::new();
        let mut code: Option<Vec<(usize, usize)>> = None;
        for (from, start) in starts {
            let m = mask_with(s, from, start);
            let mut found = Vec::new();
            for &(a, e, _, kind) in &m.line_kinds {
                if kind == LineKind::Text {
                    scan_fields(s, &m.visible, a, e, &mut found);
                }
            }
            for f in found {
                // (the first reading that takes a `::` gives its field)
                fields.entry(f.colons).or_insert_with(|| FieldAt {
                    name: field_name(&f.key),
                    opener: f.close.map(|_| s.as_bytes()[f.span.0]),
                    close: f.close,
                });
            }
            code = Some(match code {
                None => m.code,
                Some(c) => overlap(&c, &m.code),
            });
        }
        Reading {
            fields,
            code: code.unwrap_or_default(),
        }
    }

    /// Whether every reading takes the byte at `x` for closed code.
    fn in_code(&self, x: usize) -> bool {
        let k = self.code.partition_point(|r| r.1 <= x);
        self.code.get(k).is_some_and(|r| r.0 <= x)
    }
}

/// The ranges both `a` and `b` cover (each sorted, none overlapping).
fn overlap(a: &[(usize, usize)], b: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if lo < hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Where each line starts and its line-form field, asked for each `::` in order (linear over the text).
#[derive(Default)]
struct FieldLines {
    /// how far the text was read: the line starts up to here are known
    at: usize,
    /// the start of the line `at` is in
    start: usize,
    /// the line (its start) whose first `::` after its lead was found, and where that `::` is
    first: Option<(usize, Option<usize>)>,
    /// how the reader reads the text, once a `::` asks for it
    reading: Option<Reading>,
}

/// A field's or a property's key as one name, as the note's reader keeps it: its words joined by `_`, accents dropped,
/// any other sign a `_` (`senha do cartão` → `senha_do_cartao`). The detector reads a name of ASCII letters, digits,
/// `_`, `-` and `.`: without this, `senha do cartão: …` was read as the key `o`.
pub fn field_name(key: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let plain: String = key
        .nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect();
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `key: value`, a property or a field of a note, cleaned with its key as written and then as one name (`field_name`,
/// as the note's reader keeps it): the line to keep, with the key as written, and how many secrets came out.
pub fn clean_field_line(key: &str, value: &str) -> (String, u32) {
    let line = format!("{key}: {value}");
    let (cleaned, n) = clean_for_storage(&line);
    let name = field_name(key);
    if n > 0 || name == key {
        return (cleaned, n);
    }
    let named = format!("{name}: {value}");
    let (c, n) = clean_for_storage(&named);
    if n == 0 {
        return (line, 0);
    }
    let rest = c.strip_prefix(&format!("{name}: ")).unwrap_or(MARK);
    (format!("{key}: {rest}"), n)
}

fn field_key_ok(k: &str) -> bool {
    !k.is_empty()
        && k.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
}

/// The lead of a line before a field's key: a list marker or the indentation (`know-vault` `body::list_marker`); and,
/// though the reader does not take them, a quote's `>` and a task's box (`- [ ] senha::…`): the detector cleans more.
fn field_lead(line: &str) -> usize {
    let mut lead = line.len() - line.trim_start().len();
    while line[lead..].starts_with('>') {
        lead += 1;
        lead += line[lead..].len() - line[lead..].trim_start().len();
    }
    let b = &line.as_bytes()[lead..];
    if b.len() >= 2 && matches!(b[0], b'-' | b'*' | b'+') && b[1] == b' ' {
        lead += 2;
    } else {
        let d = b.iter().take_while(|c| c.is_ascii_digit()).count();
        if d > 0 && d < 10 && b.len() > d + 1 && matches!(b[d], b'.' | b')') && b[d + 1] == b' ' {
            lead += d + 2;
        }
    }
    for task in ["[ ] ", "[x] ", "[X] "] {
        if line[lead..].starts_with(task) {
            lead += task.len();
        }
    }
    lead
}

impl FieldLines {
    /// Reads on to `c` (never back): the line starts.
    fn advance(&mut self, s: &str, c: usize) {
        let b = s.as_bytes();
        for (i, &x) in b.iter().enumerate().take(c).skip(self.at) {
            if x == b'\n' {
                self.start = i + 1;
            }
        }
        self.at = self.at.max(c);
    }

    /// The field whose key ends at the `::` at `c`: the reader's, the detector's own reading, or both.
    fn field_at(&mut self, s: &str, c: usize) -> Option<FieldAt> {
        let reading = self.reading.get_or_insert_with(|| Reading::of(s));
        let theirs = reading.fields.get(&c).map(|f| FieldAt {
            name: f.name.clone(),
            opener: f.opener,
            close: f.close,
        });
        // (no field of the detector's own reading in what every reading of the reader takes for code)
        let code = reading.in_code(c) && reading.in_code(c + 1);
        self.advance(s, c);
        let ours = if code || theirs.is_some() {
            None
        } else {
            self.own_field_at(s, c)
        };
        theirs.or(ours)
    }

    fn own_field_at(&mut self, s: &str, c: usize) -> Option<FieldAt> {
        let b = s.as_bytes();
        let name = field_name;
        // bracketed, or a table cell: the key runs back from the `::` to its opener
        let mut kb = c;
        while kb > 0
            && (b[kb - 1].is_ascii_alphanumeric()
                || matches!(b[kb - 1], b'_' | b'-' | b' ' | b'\t')
                || b[kb - 1] >= 0x80)
        {
            kb -= 1;
        }
        if kb > 0 && matches!(b[kb - 1], b'[' | b'(' | b'|') {
            let key = &s[kb..c];
            let opener = (b[kb - 1] != b'|').then_some(b[kb - 1]);
            let key = if opener.is_none() {
                key.trim_start()
            } else {
                key
            };
            if field_key_ok(key) && !key.starts_with(' ') {
                return Some(FieldAt {
                    name: name(key),
                    opener,
                    close: None,
                });
            }
        }
        // the line form: the line's first `::` after its lead
        let ls = self.start;
        if self.first.is_none_or(|(l, _)| l != ls) {
            let end = s[ls..].find('\n').map_or(s.len(), |k| ls + k);
            let lead = ls + field_lead(&s[ls..end]);
            // (the first `::` is at `c` or before it: the search stops there)
            let first = (lead <= c)
                .then(|| s[lead..c + 2].find("::").map(|k| lead + k))
                .flatten();
            self.first = Some((ls, first));
        }
        let (_, first) = self.first?;
        if first != Some(c) {
            return None;
        }
        let lead = ls + field_lead(&s[ls..s[ls..].find('\n').map_or(s.len(), |k| ls + k)]);
        let key = &s[lead..c];
        (field_key_ok(key) && !key.ends_with(' ')).then(|| FieldAt {
            name: name(key),
            opener: None,
            close: None,
        })
    }
}

/// Whether `v` holds a code span as the note's reader reads one (`markdown::mask`): a run of backticks that a later run
/// of the same length closes (a backtick after a `\\` is no run).
fn has_code_span(v: &str) -> bool {
    let b = v.as_bytes();
    let mut seen = std::collections::HashSet::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'`' => {
                let n = b[i..].iter().take_while(|&&c| c == b'`').count();
                if !seen.insert(n) {
                    return true;
                }
                i += n;
            }
            _ => i += 1,
        }
    }
    false
}

/// The inside of a code span that starts at `st` and closes on its line, within `VALUE_CAP` bytes: a run of backticks
/// and the next run of the same length (`markdown::mask`).
fn code_span_at(s: &str, st: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let n = b[st.min(b.len())..]
        .iter()
        .take_while(|&&c| c == b'`')
        .count();
    if n == 0 {
        return None;
    }
    let lim = (st + n + VALUE_CAP).min(b.len());
    let mut k = st + n;
    while k < lim && b[k] != b'\n' {
        if b[k] == b'`' {
            let m = b[k..].iter().take_while(|&&c| c == b'`').count();
            if m == n {
                return Some((st + n, k));
            }
            k += m;
        } else {
            k += 1;
        }
    }
    None
}

/// Whether `s[end..]` closes a code element (`</code>`, `</kbd>`, `</samp>`, `</pre>`, `</tt>`, `</var>`) its line
/// opened shortly before.
fn ends_code_element(s: &str, end: usize) -> bool {
    let rest = &s.as_bytes()[end..];
    let mut from = s[..end]
        .rfind('\n')
        .map_or(0, |k| k + 1)
        .max(end.saturating_sub(512));
    while !s.is_char_boundary(from) {
        from += 1;
    }
    let before = s[from..end].to_ascii_lowercase();
    ["code", "kbd", "samp", "pre", "tt", "var"].iter().any(|t| {
        let n = t.len();
        rest.len() > n + 2
            && rest.starts_with(b"</")
            && rest[2..2 + n].eq_ignore_ascii_case(t.as_bytes())
            && rest[2 + n] == b'>'
            && before.contains(&format!("<{t}"))
    })
}

/// The end of a bracketed field's value: its matching closer, if it comes before `end`.
fn field_close(b: &[u8], st: usize, end: usize, opener: u8) -> usize {
    let closer = if opener == b'[' { b']' } else { b')' };
    let mut depth = 0u32;
    for (i, &x) in b.iter().enumerate().take(end).skip(st) {
        if x == opener {
            depth += 1;
        } else if x == closer {
            if depth == 0 {
                return i;
            }
            depth -= 1;
        }
    }
    end
}

/// `NAME=value` and `name: value` where the name says secret (any case, `_`/`-`/`.` separated). A passphrase
/// label takes the rest of its line.
fn key_value_secrets(s: &str) -> Option<(String, u32)> {
    let b = s.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.');
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut lines = FieldLines::default();
    let mut j = 0;
    while j < b.len() {
        // `senha:: valor`, a note's inline field (Dataview): the second colon, a blank after it, splits key and value;
        // and `senha::valor`, `[token::valor]`, wherever the note's reader takes it for a field (`FieldLines`)
        let colons = b[j] == b':' && j >= 2 && b[j - 1] == b':' && b[j - 2] != b':';
        // (`chave:: valor` at a line's start, after its lead only, with a key that is no secret's name: the reader's
        // key is that same name, so the reader's whole reading of the text, the costly part, is not needed to pass it)
        if colons && b.get(j + 1).is_some_and(u8::is_ascii_whitespace) {
            let mut ke = j - 1;
            while ke > 0 && b[ke - 1] == b' ' {
                ke -= 1;
            }
            let mut ks = ke;
            while ks > 0 && ident(b[ks - 1]) {
                ks -= 1;
            }
            let key = &s[ks..ke];
            lines.advance(s, ks);
            let lead = &s[lines.start..ks];
            if !key.is_empty()
                && !secret_key_name(key)
                && !key.eq_ignore_ascii_case("frase")
                && lead.len() <= 64
                && field_lead(lead) == lead.len()
                && !lead.contains(['>', '['])
            {
                j += 1;
                continue;
            }
        }
        let field_at = if colons {
            lines.field_at(s, j - 1)
        } else {
            None
        };
        let field =
            colons && (b.get(j + 1).is_some_and(u8::is_ascii_whitespace) || field_at.is_some());
        if !field
            && (!matches!(b[j], b':' | b'=')
                || b.get(j + 1) == Some(&b'/')
                || b.get(j + 1) == Some(&b'=')
                // `Credential::SasToken`, `std::env::var`: a path, not `key: value`
                || b[j] == b':' && (b.get(j + 1) == Some(&b':') || j > 0 && b[j - 1] == b':'))
        {
            j += 1;
            continue;
        }
        let mut ke = if field { j - 1 } else { j };
        while ke > 0 && matches!(b[ke - 1], b' ' | b'"' | b'\'') {
            ke -= 1;
        }
        let mut ks = ke;
        while ks > 0 && ident(b[ks - 1]) {
            ks -= 1;
        }
        let key = &s[ks..ke];
        let in_default = shell_default(b, ks);
        // `senha frase: …` is a passphrase label of two words (the key we see is `frase`)
        let senha_frase = key.eq_ignore_ascii_case("frase") && {
            let pre = s[..ks].trim_end().as_bytes();
            pre.len() >= 5
                && pre[pre.len() - 5..].eq_ignore_ascii_case(b"senha")
                && (pre.len() == 5 || !pre[pre.len() - 6].is_ascii_alphanumeric())
        };
        // (a field's key is one name, as the reader keeps it: `minha senha::…` says secret though `senha` is not last)
        let whole = field_at
            .as_ref()
            .map(|f| f.name.as_str())
            .filter(|n| !n.is_empty());
        if (key.is_empty() && whole.is_none())
            || !(secret_key_name(key) || senha_frase || whole.is_some_and(secret_key_name))
            || cuts.last().is_some_and(|c| c.1 > ks)
        {
            j += 1;
            continue;
        }
        let (mut st, mut vend, mut quoted) = value_span(s, j + 1);
        // a field's value in a code span (`[senha::`valor`]`, `senha:: `valor``): the reader keeps the span as the
        // value, and it is judged as a quoted one
        if field {
            if let Some((a, z)) = code_span_at(s, st) {
                (st, vend, quoted) = (a, z, true);
            }
        }
        // (a bracketed field ends at its closer: `[token::valor]`, `(api_key::valor).`; at the reader's, when that one
        // is later: a closer the reader masks, `[senha::ab$]$cd]` (math), is none to it)
        let opener = field_at.as_ref().and_then(|f| f.opener);
        let their_close = field_at.as_ref().and_then(|f| f.close);
        let close = |x: usize| {
            opener.map_or(x, |o| {
                let a = field_close(b, st, x, o);
                their_close.filter(|&k| k > a && k <= x).unwrap_or(a)
            })
        };
        let vend = close(vend);
        let passphrase = senha_frase || key.to_ascii_lowercase().contains("passphrase");
        // a passphrase takes the rest of its line; like any value it is judged on its first `VALUE_CAP` bytes and
        // extended to the end of the line only when it is redacted (else a line of `passphrase: use ` is quadratic)
        let end = if passphrase {
            let mut lim = (st + VALUE_CAP).min(s.len());
            while !s.is_char_boundary(lim) {
                lim -= 1;
            }
            let e = s[st..lim].find('\n').map_or(lim, |k| st + k);
            close(e)
        } else {
            vend
        };
        let v = &s[st..end];
        // a value that fills the window is no identifier
        let capped = !quoted && end - st >= VALUE_CAP;
        // `<code>Secret.Collection:modified</code>`: a plain word that ends a code element is code, not a password (one
        // that ends any other element, `<b>senha: …</b>`, is text)
        let closed_by_tag = !quoted && ends_code_element(s, end);
        // `${DB_PASSWORD:-default}` and `PASSWORD=${PW:-default}`: the default is checked like any value
        let default = if in_default {
            let d = v.trim_start_matches(['-', '=', '+']);
            Some((end - d.len(), end))
        } else {
            shell_default_in(v).map(|(a, e)| (st + a, st + e))
        };
        if let Some((da, de)) = default {
            if default_is_secret(&s[da..de]) {
                cuts.push((da, de));
                j = de;
            } else {
                j += 1;
            }
            continue;
        }
        // a `token` key needs a value that looks like a secret; for other names a long word is enough
        let lk = key.to_ascii_lowercase();
        let session = lk.contains("session")
            || lk.contains("sessid")
            || lk.split(['_', '-', '.']).any(|p| p == "sid");
        // a session value must have the look of one: a long plain word (`session:has-terminal-scrollback-sync`) is not
        let long = if session {
            usize::MAX
        } else if lk.contains("token") {
            20
        } else {
            8
        };
        if v.len() >= 4
            && !(session && v.len() < 16)
            && !v.starts_with(MARK)
            && !echoes_key(key, v)
            && !(passphrase && advice_start(v))
            && !placeholder(v)
            && !(example_pin(v) && lk.split(['_', '-', '.']).any(|p| p == "pin"))
            && (passphrase
                || looks_secret_q(v, quoted)
                || v.len() >= long
                    && !closed_by_tag
                    && !(kebab_words(v) && kebab_is_a_name(&lk, v))
                    && !code_or_path_q(v, quoted)
                    && (quoted || capped || !identifier_like(v)))
        {
            let end = if passphrase {
                s[st..].find('\n').map_or(s.len(), |k| st + k)
            } else if !quoted && end - st >= VALUE_CAP {
                extend_unquoted(s, end)
            } else {
                end
            };
            let end = close(end);
            cuts.push((st, end));
            j = end;
        } else {
            j += 1;
        }
    }
    splice(s, &cuts)
}

/// The password of a URI's user part: `postgres://user:pw@host`, `https://ana:pw@host`.
fn uri_password(s: &str) -> Option<(String, u32)> {
    let mut cuts = Vec::new();
    let mut from = 0;
    while let Some(k) = s[from..].find("://") {
        let start = from + k + 3;
        let end = s[start..]
            .find(|c: char| c == '/' || c.is_whitespace())
            .map_or(s.len(), |e| start + e);
        let authority = &s[start..end];
        if let Some(at) = authority.rfind('@') {
            if let Some(colon) = authority[..at].find(':') {
                let (a, z) = (start + colon + 1, start + at);
                if z > a && !s[a..z].starts_with(MARK) {
                    cuts.push((a, z));
                }
            } else {
                // a key alone before the `@` (Sentry DSN: `https://<32 hex>@o1.ingest.sentry.io/1`)
                let user = &authority[..at];
                if user.len() >= 16
                    && user.bytes().all(|c| c.is_ascii_alphanumeric())
                    && user.bytes().any(|c| c.is_ascii_digit())
                {
                    cuts.push((start, start + at));
                }
            }
        }
        from = end.max(start);
    }
    splice(s, &cuts)
}

fn splice(s: &str, cuts: &[(usize, usize)]) -> Option<(String, u32)> {
    if cuts.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for (a, b) in cuts {
        out.push_str(&s[last..*a]);
        out.push_str(MARK);
        last = *b;
    }
    out.push_str(&s[last..]);
    Some((out, cuts.len() as u32))
}

/// Words that introduce a secret, and words that link it to its value ("a senha do banco **é** X",
/// "my password **is** X", "chave do wifi**:** X").
const LEAD_KEYWORDS: &[&str] = &[
    "senha",
    "senhas",
    "password",
    "passwd",
    "passphrase",
    "pin",
    "token",
    "chave",
    "secret",
    "segredo",
    "pwd",
    "pass",
    "key",
    "credenciais",
    "credencial",
    "credentials",
    "credential",
    "recuperação",
    "recuperacao",
    "recovery",
    // other languages and one-time codes
    "passwort",
    "kennwort",
    "contraseña",
    "contrasena",
    "clave",
    "passe", // "mot de passe"
    "mdp",
    "login",
    "2fa",
    "otp",
    "mfa",
    "totp",
    "cvv",
    "cvc",
    "codes",
    "códigos",
    "codigos",
    "verificação",
    "verificacao",
    "verification",
];
/// Lead words whose secret is a list: every following code-like word belongs to it ("backup codes: A1B2-C3D4 …").
const LIST_KEYWORDS: &[&str] = &[
    "codes",
    "códigos",
    "codigos",
    "recovery",
    "recuperação",
    "recuperacao",
    "senhas",
];
/// Words that introduce a one-time numeric code: only four to eight digits count ("Código de verificação: 482913").
const NUMERIC_CODE_WORDS: &[&str] = &["verificação", "verificacao", "verification"];
/// Card security codes: three or four digits are enough.
const CVV_WORDS: &[&str] = &["cvv", "cvc"];
/// Words that break the search for the value: "a chave **com** ssh-keygen -t ed25519" is no secret.
const STOP_WORDS: &[&str] = &[
    "com", "with", "using", "usando", "via", "como", "like", "such", "tipo", "chamado", "named",
];
/// Words after which a number is a document or version reference ("RFC 6750"), never a credential.
const REFERENCE_WORDS: &[&str] = &[
    "rfc", "iso", "issue", "section", "seção", "secao", "versão", "versao", "version", "port",
    "porta", "bug", "cve", "ticket",
];
/// Words after which a short number is a file mode or a permission set (`mode 0600`, `chmod 644`).
const MODE_WORDS: &[&str] = &[
    "mode",
    "chmod",
    "perm",
    "perms",
    "permission",
    "permissions",
    "octal",
    "umask",
];
/// Labels that also name things that are not secrets: a short number after them is not taken for one.
const WEAK_LABELS: &[&str] = &[
    "token",
    "key",
    "chave",
    "secret",
    "segredo",
    "credential",
    "credentials",
    "credencial",
    "credenciais",
];
/// Words that make a "chave" a fiscal document key (44 digits), not a secret.
const FISCAL_WORDS: &[&str] = &[
    "pix", "nf-e", "nfe", "nf", "nfs-e", "nota", "fiscal", "danfe", "cte", "ct-e",
];
const LINK_WORDS: &[&str] = &["é", "e", "eh", "era", "vale", "is", "was", "=", ":"];

/// A value that is code or a file name, not a secret: a call (`lexer.next_token()`, `Field(min_length=8)`) or a path
/// (`~/.ssh/id_ed25519.pub`, `./config.toml`, `/run/secrets/db`).
fn code_or_path(v: &str) -> bool {
    code_or_path_q(v, false)
}

/// A call as code writes it: a name of letters, `_` and `.` (no digits), `(`, arguments of the same kind separated by
/// commas (or none), `)`; parentheses balanced, no space. `getToken()` and `os.getenv(DB_PASS)`, not `Zq8(vK2)`.
fn call_like(v: &str) -> bool {
    let Some(open) = v.find('(') else {
        return false;
    };
    let (name, args) = (&v[..open], &v[open + 1..]);
    let Some(inner) = args.strip_suffix(')') else {
        return false;
    };
    let word = |t: &str| {
        t.chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '.'))
    };
    // an argument is a plain word or a lower-case name with digits and hyphens (`var(--spacing-16)`)
    let arg = |t: &str| {
        word(t)
            || t.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.')
            })
    };
    !name.is_empty() && word(name) && inner.split(',').all(arg) && !inner.contains(['(', ')'])
}

/// A value that reads as a secret by its characters alone: 12 to 256 of them, no space, lower case, capitals and
/// digits all present, and only characters that passwords use, brackets included (`[Zq8vK2mXp9aB3]`,
/// `Zq8vK2mXp9aB3cD4[0]`, `abc[123]xyz9AB`). A link or a URL (`](`, `://`), a backtick, a quote and `<`/`>` are not.
fn secret_shaped(v: &str) -> bool {
    (12..=256).contains(&v.len())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-+/=.!@#$%^&*~?:;,()[]".contains(c))
        && !v.contains("://")
        && !v.contains("](")
        && !v.starts_with("--")
        && v.chars().any(|c| c.is_ascii_lowercase())
        && v.chars().any(|c| c.is_ascii_uppercase())
        && v.chars().any(|c| c.is_ascii_digit())
}

/// Digits grouped by `.`, `-`, `/` (versions, addresses, dates: 1 to 4 digits a group, 2 to 4 groups) or by `,` in
/// threes (`1,163,685,888`).
fn numeric_notation(v: &str) -> bool {
    let grouped =
        |sep: &[char], n: std::ops::RangeInclusive<usize>, g: std::ops::RangeInclusive<usize>| {
            let parts: Vec<&str> = v.split(sep).collect();
            n.contains(&parts.len())
                && parts
                    .iter()
                    .all(|p| g.contains(&p.len()) && p.bytes().all(|c| c.is_ascii_digit()))
        };
    // backup codes (`8372-9102`) are groups of four: a date or a version has a short group somewhere
    let short_group = v.split(['.', '-', '/']).any(|p| p.len() <= 2);
    (grouped(&['.', '-', '/'], 2..=4, 1..=4) && short_group)
        || v.split(',').count() >= 2
            && v.split(',').enumerate().all(|(i, p)| {
                p.bytes().all(|c| c.is_ascii_digit())
                    && (if i == 0 {
                        (1..=3).contains(&p.len())
                    } else {
                        p.len() == 3
                    })
            })
}

/// Whether a value of lower-case words joined by `-`, `/` or `_` is a name under the key `lk`, and not a diceware
/// passphrase. Under a key that names a password (`pass`, `pwd`, `senha`) it never is (`password=correct-horse-battery`);
/// under `secret`, `token`, `key` or `credential` only a path of that kind (`pullsecret: argocd/dockerhub-secret`) is.
fn kebab_is_a_name(lk: &str, v: &str) -> bool {
    // a key that is just `pass` is as often a test result (`--- PASS: TestName`, "all pass: …") as a password
    let password = ["pwd", "senha", "passw", "passp"]
        .iter()
        .any(|w| lk.contains(w))
        || lk.contains("pass") && lk != "pass";
    let secret = ["secret", "token", "key", "credential"]
        .iter()
        .any(|w| lk.contains(w));
    !password && (!secret || v.contains('/'))
}

/// `argocd/dockerhub-secret`, `has-terminal-scrollback-sync`: lower-case words joined by `-`, `/` or `_`, no digit: a
/// name, not a password.
fn kebab_words(v: &str) -> bool {
    let words: Vec<&str> = v.split(['-', '/', '_']).collect();
    words.len() >= 2
        && words
            .iter()
            .all(|w| w.len() >= 2 && w.chars().all(|c| c.is_ascii_lowercase()))
}

/// A name as code writes it: letters, digits, `_`, `.`, `::`, with a separator in it (`b4_symbol`, `env::var`,
/// `os.environ`), or camel case that starts in lower case (`getToken2Value`). `Zq8vK2` is neither.
fn code_name(n: &str) -> bool {
    let n = n.trim_start_matches(['"', '\'']);
    n.len() >= 3
        && n.starts_with(|c: char| c.is_ascii_alphabetic())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':'))
        && (n.contains(['_', '.', ':'])
            || n.starts_with(|c: char| c.is_ascii_lowercase())
                && n.chars().any(|c| c.is_ascii_uppercase())
                && n.char_indices().all(|(i, c)| {
                    !c.is_ascii_uppercase()
                        || n[..i]
                            .chars()
                            .next_back()
                            .is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                }))
}

/// `code_or_path` for a value that may have been written inside quotes. A quoted string is a literal, so `(`, `[` and a
/// backtick inside it prove nothing (`password = "Zq8(vK2mXp9aB3"`): only a real call, a template reference or a path
/// exempts it.
fn code_or_path_q(v: &str, quoted: bool) -> bool {
    const EXTENSIONS: &[&str] = &[
        ".pub", ".pem", ".crt", ".txt", ".md", ".json", ".toml", ".yaml", ".yml", ".rs", ".py",
        ".sh", ".log", ".conf", ".cfg",
    ];
    // calls, subscripts, shell/template references: `getToken()`, `os.environ["X"]`, `${X}`, `$(cmd)`, `{{ x }}`
    // (only a reference that is one: `${` with a name and its `}` or a default, `{{` with its `}}`; an unclosed
    // `${`/`{{` inside a value proves nothing, `Zq8${vR2mLx9`)
    if has_reference(v) {
        return true;
    }
    // a Rust or C++ path (`Token::Eof`, `std::env::var`) or a Windows path (`src\vs\platform`)
    if v.contains("::") || v.matches('\\').count() >= 2 {
        return true;
    }
    if quoted {
        // `"$(openssl rand -hex 24)"`: command substitution is code, as `${…}` is
        if call_like(v) || v.starts_with("$(") {
            return true;
        }
    } else {
        // pieces of inline code (`opendal::Operator::new`, `a`/`b`): a code span as the note's reader reads one, or a
        // word that begins one (the rest of the span is past the word); a lone backtick in a word's middle,
        // `Zq8`vK2mXp9`, opens none
        if has_code_span(v) || v.starts_with('`') {
            return true;
        }
        // calls, arrays, tuples, ranges and notes in brackets are code or prose (`[0u8; 32]`, `(0..10)`, `(PBKDF2)`,
        // `os.environ[`), unless the whole value has the look of a secret (a mix of lower case, capitals and digits, 12
        // characters or more, nothing but password characters, no closing bracket): `Zq8vK2(mXp9aB3cD4e`
        if v.contains(['(', '[']) && !secret_shaped(v) {
            return true;
        }
        // `b4_symbol(NUM`, `getToken2Value(x`: a name written as code, then the bracket, whatever it has after it
        if let Some(at) = v.find(['(', '[']) {
            if code_name(&v[..at]) {
                return true;
            }
            // `K8sTokenGenerator(` with its arguments quoted after it: the value stops at the quote, still open
            if v.ends_with('(') {
                return true;
            }
            // `Field(min_length=8)`, `String(x)`, `items[0]`: a plain word, then a bracket closed at the very end
            let t = v.trim_end_matches(['.', ',', ';']);
            if at >= 2
                && v[..at].chars().all(|c| c.is_ascii_alphabetic())
                && t.ends_with([')', ']'])
            {
                return true;
            }
        }
    }
    let v = v.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | '"' | '\'' | ')'));
    v.starts_with(['~', '/'])
        // a generic type (`Option<String>`), a reference to a field (`&config.secret`), a YAML tag (`!vault`)
        || v.starts_with(|c: char| c.is_ascii_alphabetic()) && v.contains('<') && v.ends_with('>')
        || v.strip_prefix('&').is_some_and(identifier_like)
        || v.strip_prefix('!').is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphabetic()))
        || v.starts_with("./")
        || v.starts_with("../")
        || EXTENSIONS
            .iter()
            .any(|e| v.len() > e.len() && v.to_ascii_lowercase().ends_with(e))
}

/// A shell or template reference inside `v`, well formed: `${NAME}`, `${NAME:-x}`, `{{ x }}`.
fn has_reference(v: &str) -> bool {
    let shell = v.match_indices("${").any(|(i, _)| {
        let rest = &v[i + 2..];
        let n = rest
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
            .count();
        // (closed, or cut at its `}` by the caller's trim: then the name must read as a variable's, all capitals)
        n > 0
            && (rest[n..].starts_with(['}', ':', '-', '=', '?', '+']) && rest[n..].contains('}')
                || rest.len() == n
                    && rest
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_'))
    });
    shell || v.find("{{").is_some_and(|i| v[i + 2..].contains("}}"))
}

/// A placeholder or example value, not a secret: `<your-key>`, `<API_KEY>`, `your-api-key-here`, `changeme`,
/// `xxxxxxxx`, `$VAR`. (The example PINs are `example_pin`, and only for a `PIN` label.)
fn placeholder(v: &str) -> bool {
    let t = v.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | '"' | '\'' | ')' | '('));
    let l = t.to_ascii_lowercase();
    // `<your-key>`: the inside must read as a placeholder, not as `<hunter2xyz>`
    t.starts_with('<') && t.ends_with('>') && placeholder_words(&l[1..l.len() - 1])
        // `<chave>`, `<nonce>`, `<namespace>/<secret>`: angle brackets around words, no digit, are a placeholder
        || t.starts_with('<') && t.contains('>') && !t.chars().any(|c| c.is_ascii_digit())
        || shell_var(t)
        // a reference to an environment variable (`env:CLIENT_SECRET`), not the secret itself
        || l.strip_prefix("env:").is_some_and(|n| {
            !n.is_empty() && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
        || (l.starts_with("your-") || l.starts_with("your_")) && placeholder_words(&l[5..])
        || (l.ends_with("-here") || l.ends_with("_here")) && placeholder_words(&l[..l.len() - 5])
        || matches!(
            l.as_str(),
            "changeme"
                | "replace_me"
                | "replace-me"
                | "replaceme"
                | "change-me"
                | "placeholder"
                | "example"
                | "password"
                | "required"
                | "optional"
                | "string"
                | "boolean"
                | "true"
                | "false"
                | "null"
                | "none"
                | "nil"
                | "undefined"
                | "todo"
                | "tbd"
                | "obrigatório"
                | "obrigatória"
                | "obrigatorio"
                | "obrigatoria"
                | "opcional"
                | "vazio"
                | "nenhum"
                | "nenhuma"
        )
        || t.len() >= 3 && t.chars().all(|c| matches!(c, 'x' | 'X' | '*' | '•'))
}

/// The example PIN everybody writes (`1234`, `0000`, `1111`…). Exempt only under a `PIN` label: under `senha`/`password`
/// the same digits are the most common real password.
fn example_pin(v: &str) -> bool {
    let t = v.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | '"' | '\'' | ')' | '('));
    t.len() == 4
        && t.bytes().all(|c| c.is_ascii_digit())
        && (t.bytes().all(|c| c == t.as_bytes()[0]) || t == "1234")
}

/// Words a placeholder is made of (`your-api-key-here`, `<password>`, `put-1-here`).
const PLACEHOLDER_WORDS: &[&str] = &[
    "your", "my", "the", "a", "an", "new", "insert", "paste", "put", "enter", "here", "yours",
    "key", "token", "password", "passwd", "pass", "pwd", "secret", "value", "api", "id", "name",
    "user", "string", "code", "private", "access", "client", "auth", "bearer", "pin", "xxx",
    "redacted", "hidden", "masked", "removed", "omitted",
];

/// Every word of `inner` (split on `-`, `_`, space) is a placeholder word or a one- or two-digit number.
fn placeholder_words(inner: &str) -> bool {
    let mut any = false;
    for w in inner.split(['-', '_', ' ']).filter(|w| !w.is_empty()) {
        any = true;
        let ok =
            PLACEHOLDER_WORDS.contains(&w) || w.len() <= 2 && w.bytes().all(|c| c.is_ascii_digit());
        if !ok {
            return false;
        }
    }
    any
}

/// A shell variable reference by its usual all-capitals name: `$PASS`, `$DB_PASSWORD`, `${DB_PASSWORD}`. A lower-case
/// or mixed name (`$ecret123`), `$(cmd)` or a bare `$` is not exempt: it can be a secret that starts with `$`.
fn shell_var(t: &str) -> bool {
    let name = match t.strip_prefix("${") {
        Some(rest) => rest.strip_suffix('}'),
        None => t.strip_prefix('$'),
    };
    name.is_some_and(|n| {
        n.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
            && n.bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    })
}

/// Values a keyword argument takes in ordinary code (`algorithm="HS256"`, `encoding="utf-8"`).
const KWARG_VALUES: &[&str] = &[
    "hs256", "hs384", "hs512", "rs256", "rs384", "rs512", "es256", "es384", "es512", "ps256",
    "sha1", "sha256", "sha384", "sha512", "md5", "utf-8", "utf8", "ascii", "latin-1", "none",
];

/// `--from-literal=password=$X`, `api_key_header=X-Api-Key`: a `name=value` word that is not itself a value. Not
/// exempt: a tail made only of `=` (`password=dGhp…==` is base64, the name there is the key); a name that is a secret
/// name (`password=…`), which is judged by its tail like any value (`password=$DB_PASS` stays,
/// `password=dGhpc2lzYXNlY3JldA==` goes); and a short plain name (`ab=Zq8kLm2pQ7`), which is part of a secret, not
/// a key. What is left is a name with a separator (`api_key_header`, `--from-literal`).
fn name_value_word(v: &str) -> bool {
    v.split_once('=').is_some_and(|(n, rest)| {
        let tail = rest.trim_start_matches('=');
        let name_like = n.len() >= 2
            && n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '-')
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        name_like
            && !tail.is_empty()
            && !rest.starts_with(['"', '\''])
            && if secret_key_name(n) {
                !looks_secret(tail)
            } else {
                n.contains(['_', '-', '.'])
            }
    })
}

/// `algorithm="HS256"`: a keyword argument in a call whose value is one of the usual algorithm/encoding names. Any
/// other string is a value, whatever the name.
fn kwarg(v: &str) -> bool {
    v.split_once('=').is_some_and(|(n, rest)| {
        n.starts_with(|c: char| c.is_ascii_alphabetic())
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && rest.starts_with(['"', '\''])
            && KWARG_VALUES.contains(
                &rest
                    .trim_matches(['"', '\'', ')', ',', ';'])
                    .to_ascii_lowercase()
                    .as_str(),
            )
    })
}

/// `Passphrase: use quatro palavras comuns`: a sentence of advice about passphrases, not a passphrase. It must open with
/// an imperative of advice AND name what it is about (`palavras`, `words`, `frase`, `gerenciador`…) on the same line.
/// Articles and copulas do not count: `a correct horse battery staple` is a passphrase that begins with a common word.
fn advice_start(v: &str) -> bool {
    const IMPERATIVES: &[&str] = &[
        "use", "usar", "usa", "escolha", "choose", "pick", "evite", "avoid", "nunca", "never",
        "prefira", "prefer",
    ];
    const NOUNS: &[&str] = &[
        "palavras",
        "palavra",
        "words",
        "word",
        "frase",
        "frases",
        "phrase",
        "phrases",
        "gerenciador",
        "manager",
        "senha",
        "senhas",
        "password",
        "passwords",
        "passphrase",
    ];
    let word = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let mut words = v.split_whitespace();
    words
        .next()
        .is_some_and(|w| IMPERATIVES.contains(&word(w).as_str()))
        && words.any(|w| NOUNS.contains(&word(w).as_str()))
}

/// An identifier written in code, not a secret: letters only, with `_` or `.` inside (`self.password`,
/// `refresh_token`) or camel case starting in lower case (`getToken`). Not applied to quoted strings.
fn identifier_like(v: &str) -> bool {
    // (`outputDir?` is an optional parameter, `)` closes the call it ends)
    let v = v.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ')' | '(' | '?' | '`'));
    v.starts_with(|c: char| c.is_ascii_alphabetic())
        && v.chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '.'))
        && (v.contains(['_', '.']) || strict_camel_case(v))
}

/// `getToken`, `nextPasswordHash`: starts in lower case, and every capital sits between lower-case letters (a capital
/// next to another capital, as in `xHddpqzVifaYPWha`, is a random string, not a name).
fn strict_camel_case(v: &str) -> bool {
    let c: Vec<char> = v.chars().collect();
    c[0].is_ascii_lowercase()
        && c.iter().any(char::is_ascii_uppercase)
        && c.iter().enumerate().all(|(i, ch)| {
            !ch.is_ascii_uppercase()
                || i > 0
                    && c[i - 1].is_ascii_lowercase()
                    && c.get(i + 1).is_some_and(char::is_ascii_lowercase)
        })
}

/// The value is just the name of the key (`self.password = password`, `token: token`).
fn echoes_key(key: &str, v: &str) -> bool {
    key.split(['_', '-', '.'])
        .any(|p| !p.is_empty() && p.eq_ignore_ascii_case(v))
        || key.eq_ignore_ascii_case(v)
}

/// A value that looks like a secret: at least 4 characters with a digit, mixed case or a symbol (so "a senha é
/// segredo" or "o token é renovado" stay as they are). This is a pattern: a secret written as a plain word
/// ("a senha é girassol") is not caught; the interface teaches to keep secrets in the kalangod vault.
fn looks_secret(v: &str) -> bool {
    looks_secret_q(v, false)
}

/// `looks_secret` for a value that was written inside quotes (`quoted`) or not.
fn looks_secret_q(v: &str, quoted: bool) -> bool {
    // a value with a backtick at its start or in its middle is a code span (`Operator::new`, and `code_or_path_q`
    // says so); one that only ends with it is the end of a span that began before the key (`password: xyz`), and the
    // backtick is not part of the value
    let v = v.trim_end_matches('`');
    // `secretName:` is a label and `--from-literal=password=$X` a `name=value` pair: neither is the value itself
    if code_or_path_q(v, quoted)
        || identifier_like(v)
        || placeholder(v)
        || kwarg(v)
        || v.ends_with(':')
        || name_value_word(v)
    {
        return false;
    }
    let v = v.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | '"' | '\'' | ')' | '('));
    if v.chars().count() < 4 || v.contains(MARK) {
        return false;
    }
    // recovery-key shape: three or more groups of capitals/digits ("ABCD-EFGH-JKLM-NPQR")
    let groups: Vec<&str> = v.split('-').collect();
    if groups.len() >= 3
        && groups.iter().all(|g| {
            (3..=8).contains(&g.len())
                && g.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        })
    {
        return true;
    }
    let digit = v.chars().any(|c| c.is_ascii_digit());
    let mixed = v.chars().any(|c| c.is_uppercase()) && v.chars().any(|c| c.is_lowercase());
    // a version, an address, a date or a number with thousands separators (`1.1.8`, `10.0.0.1`, `04-09-01`,
    // `2026-11-26`, `1,163,685,888`) is not a password
    if numeric_notation(v) {
        return false;
    }
    // a symbol counts when it is inside the value: `Ctrl+` and `Alt-` are key names, `Abc!defG` is a password
    let cs: Vec<char> = v.chars().collect();
    let inner = &cs[1..cs.len() - 1];
    // `Stability/platforms`, `Read-only`: one capital at the start and only separators is a capitalised word or a path
    let capitalised_path = !digit
        && !v.chars().skip(1).any(|c| c.is_uppercase())
        && inner.iter().all(|c| !"!@#$%&*+=?".contains(*c));
    let symbol = !capitalised_path && inner.iter().any(|c| "-_!@#$%&*+=/?.".contains(*c));
    digit
        || (mixed && symbol)
        || (mixed && v.chars().count() >= 8 && v.chars().skip(1).any(|c| c.is_uppercase()))
}

/// Byte spans of the whitespace-separated words.
fn word_spans(s: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(a)) => {
                spans.push((a, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(a) = start {
        spans.push((a, s.len()));
    }
    spans
}

/// Card number shapes (brand prefix and length), so that a long number with a valid Luhn digit that is not a card
/// (a timestamp, an order id) is left alone.
fn card_shape(d: &[u8]) -> bool {
    let n = d.len();
    let p2 = d[0] * 10 + d[1];
    let p4 =
        u32::from(d[0]) * 1000 + u32::from(d[1]) * 100 + u32::from(d[2]) * 10 + u32::from(d[3]);
    match d[0] {
        4 => matches!(n, 13 | 16 | 19),
        5 if (51..=55).contains(&p2) => n == 16,
        2 if (2221..=2720).contains(&p4) => n == 16,
        3 if matches!(p2, 34 | 37) => n == 15,
        3 if p2 == 35 => (16..=19).contains(&n),
        3 if matches!(p2, 30 | 36 | 38) => n == 14,
        6 if p2 == 62 || p2 == 65 || p4 == 6011 => (16..=19).contains(&n),
        // Elo and Hipercard
        5 if matches!(p4, 5041 | 5066 | 5067) || p2 == 50 && d[2] == 9 => n == 16,
        6 if matches!(p4, 6062 | 6363 | 6277) => matches!(n, 16 | 19),
        _ => false,
    }
}

/// Words that say a number is a payment card, and words that say it is an order, protocol or the like.
const CARD_WORDS: &[&str] = &[
    "cartão",
    "cartao",
    "cartões",
    "cartoes",
    "card",
    "cc",
    "visa",
    "mastercard",
    "amex",
    "elo",
    "hipercard",
    "crédito",
    "credito",
    "débito",
    "debito",
    "debit",
    "credit",
    "cvv",
];
const NOT_CARD_WORDS: &[&str] = &[
    "pedido",
    "protocolo",
    "id",
    "ref",
    "tracking",
    "transação",
    "transacao",
    "nf",
    "nfe",
    "nf-e",
    "chave",
    "rastreio",
    "ordem",
    "order",
    "fatura",
    "boleto",
    "nota",
    "ticket",
    "sku",
    "lote",
];

/// How far around a number [`card_context`] reads its words, in bytes.
const CONTEXT_BYTES: usize = 128;

/// Whether the number `s[st..end]` reads as a payment card: a card word in the four words before or after it, or,
/// for a number written in groups, no order/protocol word in the three words before. A bare run of digits with no card
/// word is not taken for a card, because roughly one in ten order numbers passes Luhn.
fn card_context(s: &str, st: usize, end: usize, grouped: bool) -> bool {
    let norm = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    // (the words next to it within `CONTEXT_BYTES` on each side: a note with no blank would otherwise be one word as
    // long as the note, read again for every number in it, quadratic)
    let mut a = st.saturating_sub(CONTEXT_BYTES);
    while !s.is_char_boundary(a) {
        a += 1;
    }
    let mut z = (end + CONTEXT_BYTES).min(s.len());
    while !s.is_char_boundary(z) {
        z -= 1;
    }
    let before: Vec<String> = s[a..st]
        .split_whitespace()
        .rev()
        .take(4)
        .map(norm)
        .collect();
    let after: Vec<String> = s[end..z].split_whitespace().take(4).map(norm).collect();
    let card_word = |w: &String| CARD_WORDS.contains(&w.as_str());
    if before.iter().any(card_word) || after.iter().any(card_word) {
        return true;
    }
    grouped
        && !before
            .iter()
            .take(3)
            .any(|w| NOT_CARD_WORDS.contains(&w.as_str()))
}

/// A card number with a valid Luhn digit and a known brand shape, with or without a word before it:
/// `4539148803436467`, `4539 1488 0343 6467`, `4539-1488-0343-6467`, `4 5 3 9 …`.
fn card_numbers(s: &str) -> Option<(String, u32)> {
    let b = s.as_bytes();
    let mut cuts = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit()
            || i > 0 && (b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'_' | b'.'))
            // the middle of a longer number written in groups
            || i > 1 && matches!(b[i - 1], b' ' | b'-') && b[i - 2].is_ascii_digit()
        {
            i += 1;
            continue;
        }
        // groups of digits separated by one space or dash
        let mut groups: Vec<(usize, usize)> = Vec::new();
        let mut j = i;
        loop {
            let e = run(b, j, |c| c.is_ascii_digit());
            groups.push((j, e));
            j = e;
            if j + 1 < b.len()
                && matches!(b[j], b' ' | b'-')
                && b[j + 1].is_ascii_digit()
                && groups.len() < 20
            {
                j += 1;
            } else {
                break;
            }
        }
        // the longest run of groups that is a card number
        let mut best = None;
        let mut total = 0;
        for (g, (x, y)) in groups.iter().enumerate() {
            total += y - x;
            let end = *y;
            let next_ok = !b
                .get(end)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                && !(b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit));
            if (13..=19).contains(&total) && next_ok {
                let d: Vec<u8> = s[i..end]
                    .bytes()
                    .filter(u8::is_ascii_digit)
                    .map(|c| c - b'0')
                    .collect();
                // what follows must not be more of the same number: NF-e keys (44 digits) and protocols
                // are long runs of groups; only a short group (an expiry year, a CVV) may trail
                let rest = &groups[g + 1..];
                let tail_ok = rest.len() <= 1 && rest.iter().all(|(a, z)| z - a <= 3);
                if tail_ok && card_shape(&d) && luhn(&d) && card_context(s, i, end, g > 0) {
                    best = Some(end);
                }
            }
        }
        match best {
            Some(end) => {
                cuts.push((i, end));
                i = end;
            }
            None => i = groups[0].1.max(i + 1),
        }
    }
    splice(s, &cuts)
}

/// WordPress `wp-config.php`: `define('AUTH_KEY', 'value');` (the eight keys and salts) and `define('DB_PASSWORD', …)`:
/// the second string is the secret. The default `put your unique phrase here` stays.
fn php_define(s: &str) -> Option<(String, u32)> {
    if !s.contains("define") {
        return None;
    }
    let b = s.as_bytes();
    let skip = |mut j: usize| {
        while j < b.len() && matches!(b[j], b' ' | b'\t') {
            j += 1;
        }
        j
    };
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for (at, _) in s.match_indices("define") {
        if cuts.last().is_some_and(|c| c.1 > at) {
            continue;
        }
        let mut j = skip(at + 6);
        if b.get(j) != Some(&b'(') {
            continue;
        }
        j = skip(j + 1);
        let Some(&q1) = b.get(j).filter(|c| matches!(c, b'\'' | b'"')) else {
            continue;
        };
        let name_end = b[j + 1..b.len().min(j + 80)].iter().position(|&c| c == q1);
        let Some(n) = name_end else {
            continue;
        };
        let name = &s[j + 1..j + 1 + n];
        j = skip(j + 2 + n);
        if b.get(j) != Some(&b',') {
            continue;
        }
        j = skip(j + 1);
        let Some(&q2) = b.get(j).filter(|c| matches!(c, b'\'' | b'"')) else {
            continue;
        };
        let end = b[j + 1..b.len().min(j + 513)].iter().position(|&c| c == q2);
        let Some(e) = end else {
            continue;
        };
        let value = &s[j + 1..j + 1 + e];
        let wordpress = ["AUTH", "SECURE_AUTH", "LOGGED_IN", "NONCE"]
            .iter()
            .any(|p| {
                name.strip_prefix(p)
                    .is_some_and(|r| matches!(r, "_KEY" | "_SALT"))
            });
        if (wordpress || secret_key_name(name))
            && value.len() >= 8
            && !value.starts_with(MARK)
            && !placeholder(value)
            && !value
                .to_ascii_lowercase()
                .contains("put your unique phrase here")
        {
            cuts.push((j + 1, j + 1 + e));
        }
    }
    splice(s, &cuts)
}

/// The name of a command-line flag that carries a secret: it ends in `password`, `secret`, `token`, `passphrase`… (so
/// `--session-id`, `--secret-namespace` and `--credentials` do not count), or is `api-key`/`secret-key`/`private-key`.
fn secret_flag_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    let parts: Vec<&str> = l.split(['-', '_']).collect();
    let last = parts.last().copied().unwrap_or("");
    matches!(
        last,
        "password"
            | "passwd"
            | "pass"
            | "pwd"
            | "secret"
            | "token"
            | "passphrase"
            | "apikey"
            | "senha"
    ) || last == "key"
        && parts.len() >= 2
        && matches!(
            parts[parts.len() - 2],
            "api" | "secret" | "private" | "access" | "auth"
        )
}

/// Secrets named in three more ways: a flag with the value after a space (`--client_secret VALUE`, `--password VALUE`),
/// a sentence (`db_password is VALUE`) and an XML element (`<password>VALUE</password>`). The value is judged like any
/// other: it needs the look of a secret (or eight characters, for a flag and an element).
fn spaced_secrets(s: &str) -> Option<(String, u32)> {
    let has_flag = s.contains("--");
    let has_is = s.contains(" is ") || s.contains(" é ") || s.contains(" was ");
    let has_xml = s.contains('<');
    if !has_flag && !has_is && !has_xml {
        return None;
    }
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    if has_flag || has_is {
        let spans = word_spans(s);
        let plain =
            |k: usize| s[spans[k].0..spans[k].1].trim_matches(['"', '\'', '`', ',', ';', '.']);
        let mut k = 0;
        while k + 2 < spans.len() + 1 {
            let w = plain(k);
            let flag = w
                .strip_prefix("--")
                .filter(|n| !n.contains('=') && secret_flag_name(n));
            let sentence = !w.starts_with('-')
                && w.contains(['_', '-', '.'])
                && secret_key_name(w)
                && k + 2 < spans.len()
                && matches!(plain(k + 1), "is" | "é" | "was");
            let vi = if flag.is_some() && k + 1 < spans.len() {
                Some(k + 1)
            } else if sentence {
                Some(k + 2)
            } else {
                None
            };
            if let Some(vi) = vi {
                let (a, b) = spans[vi];
                let raw = &s[a..b];
                let lead = raw.len() - raw.trim_start_matches(['"', '\'', '`']).len();
                let t = plain(vi);
                let ok = !t.starts_with('-')
                    && !t.starts_with(MARK)
                    && !placeholder(t)
                    && !code_or_path(t)
                    // `etcd-cluster-1`, `example-001`: words with a number are a name, not a password
                    && !kebab_words(t.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('-'))
                    && looks_secret(t);
                if ok && cuts.last().is_none_or(|c| c.1 <= a) {
                    cuts.push((a + lead, a + lead + t.len()));
                }
                k = vi;
            }
            k += 1;
        }
    }
    if has_xml {
        let b = s.as_bytes();
        let mut from = 0;
        while let Some(i) = s[from..].find('<') {
            let at = from + i;
            from = at + 1;
            let name_len = b[at + 1..b.len().min(at + 49)]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
                .count();
            let close = at + 1 + name_len;
            if name_len == 0 || b.get(close) != Some(&b'>') {
                continue;
            }
            let name = &s[at + 1..close];
            if !secret_key_name(name) {
                continue;
            }
            let vend = b[close + 1..b.len().min(close + 514)]
                .iter()
                .position(|&c| c == b'<');
            let Some(e) = vend else {
                continue;
            };
            let v = s[close + 1..close + 1 + e].trim();
            if v.len() >= 4
                && s[close + 1 + e..].starts_with("</")
                && !v.starts_with(MARK)
                && !placeholder(v)
                && !code_or_path(v)
                && (looks_secret(v) || v.len() >= 8)
            {
                let lead = s[close + 1..].len() - s[close + 1..].trim_start().len();
                if cuts.last().is_none_or(|c| c.1 <= close + 1 + lead) {
                    cuts.push((close + 1 + lead, close + 1 + lead + v.len()));
                }
            }
        }
    }
    cuts.sort_unstable();
    splice(s, &cuts)
}

/// A password given as a positional argument: `setx DB_PASSWORD value`, `aws configure set aws_secret_access_key value`
/// (a secret name after `set`/`setx`), and `htpasswd -b[c] file user password` (`-nb user password` has no file).
fn cli_positional(s: &str) -> Option<(String, u32)> {
    let lower = s.to_ascii_lowercase();
    if !lower.contains("set") && !lower.contains("htpasswd") {
        return None;
    }
    let spans = word_spans(s);
    let word = |k: usize| &s[spans[k].0..spans[k].1];
    // the value of a word, without quotes, when it can be a password
    let value = |k: usize, min: usize| {
        let (a, b) = spans[k];
        let w = &s[a..b];
        let l = w.len() - w.trim_start_matches(['\'', '"']).len();
        let t = w
            .trim_start_matches(['\'', '"'])
            .trim_end_matches(['\'', '"', ';']);
        (t.len() >= min && !t.starts_with(MARK) && !placeholder(t) && !code_or_path(t))
            .then_some((a + l, a + l + t.len()))
    };
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut k = 0;
    while k < spans.len() {
        let lw = word(k).to_ascii_lowercase();
        if matches!(lw.as_str(), "set" | "setx") && k + 2 < spans.len() {
            let name = word(k + 1).trim_matches(['"', '\'']);
            if secret_key_name(name) {
                if let Some(c) = value(k + 2, 8) {
                    cuts.push(c);
                    k += 3;
                    continue;
                }
            }
        }
        if lw.rsplit('/').next() == Some("htpasswd") {
            let (mut batch, mut no_file) = (false, false);
            let mut args = Vec::new();
            let mut m = k + 1;
            while m < spans.len() && args.len() < 3 {
                if s[spans[m - 1].1..spans[m].0].contains('\n')
                    || matches!(word(m), "|" | "&&" | ";")
                {
                    break;
                }
                let x = word(m);
                if x.starts_with('-') && !x.starts_with("--") {
                    batch |= x.contains('b');
                    no_file |= x.contains('n');
                } else {
                    args.push(m);
                }
                m += 1;
            }
            let need = if no_file { 2 } else { 3 };
            if batch && args.len() >= need {
                if let Some(c) = value(args[need - 1], 4) {
                    cuts.push(c);
                }
                k = args[need - 1] + 1;
                continue;
            }
        }
        k += 1;
    }
    splice(s, &cuts)
}

/// Command-line flags that carry a password: `curl -u user:pw`, `sshpass -p pw`, `mysql -ppw`, `openssl -k pw`.
/// The command word (curl, wget, sshpass, mysql, mariadb, openssl) sets the context until the end of the line or
/// the next `|`, `;`, `&&`.
fn cli_flags(s: &str) -> Option<(String, u32)> {
    const COMMANDS: &[&str] = &["curl", "wget", "sshpass", "mysql", "mariadb", "openssl"];
    let lower = s.to_ascii_lowercase();
    if !COMMANDS.iter().any(|c| lower.contains(c)) {
        return None;
    }
    let spans = word_spans(s);
    let unquote = |a: usize, b: usize| {
        let w = &s[a..b];
        let l = w.len() - w.trim_start_matches(['\'', '"']).len();
        let t = w
            .trim_start_matches(['\'', '"'])
            .trim_end_matches(['\'', '"', ';']);
        (a + l, a + l + t.len())
    };
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut cmd: Option<&str> = None;
    let mut prev_end = 0;
    let mut k = 0;
    while k < spans.len() {
        let (a, b) = spans[k];
        let w = &s[a..b];
        if s[prev_end..a].contains('\n') {
            cmd = None;
        }
        prev_end = b;
        let name = w
            .trim_matches('`')
            .rsplit('/')
            .next()
            .unwrap_or(w)
            .to_ascii_lowercase();
        if let Some(c) = COMMANDS.iter().find(|c| **c == name) {
            cmd = Some(c);
            k += 1;
            continue;
        }
        if matches!(w, "|" | "||" | "&&" | ";") || w.ends_with(';') {
            cmd = None;
            k += 1;
            continue;
        }
        let Some(c) = cmd else {
            k += 1;
            continue;
        };
        // (flags whose value is the next word or attached, flags that only attach, flags `--x=value`)
        let (spaced, attached): (&[&str], &[&str]) = match c {
            "curl" | "wget" => (
                &[
                    "-u",
                    "--user",
                    "--proxy-user",
                    "--password",
                    "--http-password",
                ],
                &["-u"],
            ),
            "sshpass" => (&["-p", "--password"], &["-p"]),
            "mysql" | "mariadb" => (&[], &["-p"]),
            _ => (&["-k", "-pass", "-passin", "-passout"], &[]),
        };
        let mut value = None;
        if spaced.contains(&w) && k + 1 < spans.len() {
            value = Some((unquote(spans[k + 1].0, spans[k + 1].1), true));
        } else if let Some((flag, v)) = w.split_once('=') {
            if flag.starts_with("--") && spaced.contains(&flag) {
                value = Some((unquote(a + flag.len() + 1, b), false));
            }
            let _ = v;
        } else if let Some(f) = attached
            .iter()
            .find(|f| w.starts_with(**f) && w.len() > f.len() && !w.starts_with("--"))
        {
            value = Some((unquote(a + f.len(), b), false));
        }
        if let Some(((mut va, vb), next)) = value {
            let v = &s[va..vb];
            // `-u user:pw` keeps the user; `-pass pass:pw` keeps the scheme
            let drop_to = match (c, w, v.split_once(':')) {
                ("curl" | "wget", w, Some((u, _))) if !w.contains("password") => Some(u.len() + 1),
                ("curl" | "wget", w, None) if !w.contains("password") => None,
                ("openssl", "-k", _) => Some(0),
                ("openssl", _, Some(("pass", _))) => Some(5),
                ("openssl", _, _) => None,
                _ => Some(0),
            };
            if let Some(d) = drop_to {
                va += d;
                if vb > va
                    && vb - va >= 3
                    && !s[va..vb].starts_with(MARK)
                    && !placeholder(&s[va..vb])
                {
                    cuts.push((va, vb));
                }
            }
            if next {
                k += 1;
            }
        }
        k += 1;
    }
    splice(s, &cuts)
}

/// Secrets introduced by a keyword: "senha/password/token/chave/PIN … é/is/: <value>". Kept in this crate until the
/// shared `kalango-privacidade` exists (the Train is to get the same rule there).
fn keyword_led(s: &str) -> Option<(String, u32)> {
    let spans = word_spans(s);
    let word = |k: usize| {
        s[spans[k].0..spans[k].1]
            .to_lowercase()
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .trim_end_matches(|c: char| !c.is_alphanumeric() && c != ':')
            .trim_end_matches('*')
            .to_owned()
    };
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for i in 0..spans.len() {
        let w = word(i);
        let key = w.trim_end_matches(':');
        if !LEAD_KEYWORDS.contains(&key) {
            continue;
        }
        // `PUBLIC KEY-----` ends a PEM header line: the body that follows is not introduced by a keyword
        if s[spans[i].0..spans[i].1].contains("-----") {
            continue;
        }
        // the keyword itself may end with ':' ("senha: X"), or a link word follows within 4 words
        let mut value = if w.ends_with(':') { Some(i + 1) } else { None };
        if value.is_none() {
            for k in i + 1..(i + 7).min(spans.len()) {
                let x = word(k);
                if LINK_WORDS.contains(&x.as_str()) {
                    value = Some(k + 1);
                    break;
                }
                if x.ends_with(':') {
                    value = Some(k + 1);
                    break;
                }
            }
        }
        // the value is the first secret-looking word after the link (or after the keyword when there is none),
        // within four words: "credenciais: admin / P@ss…", "pass Xy9…", "senha do cartão 1234 5678 …"
        let from = value.unwrap_or(i + 1);
        let cvv = CVV_WORDS.contains(&key);
        let numeric_code = NUMERIC_CODE_WORDS.contains(&key);
        let found = (from..(from + 4).min(spans.len()))
            .take_while(|&k| !STOP_WORDS.contains(&word(k).as_str()))
            .find(|&k| {
                let (a, b) = spans[k];
                let v = s[a..b].trim_end_matches(['.', ',', ';']);
                // ("minha senha é [[gatinhoazul]]": a link in a note, judged by the text inside it)
                let v = v
                    .strip_prefix("[[")
                    .and_then(|x| x.strip_suffix("]]"))
                    .unwrap_or(v);
                if numeric_code {
                    return (5..=8).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit());
                }
                if key == "pin" && example_pin(v) {
                    return false;
                }
                looks_secret(v)
                    || cvv && (3..=4).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit())
            });
        if let Some(v) = found {
            let (a, mut b) = spans[v];
            if cuts.last().is_some_and(|c| c.1 > a) {
                continue;
            }
            // "Bearer token authentication is described in RFC 6750": a reference, or a short number after a
            // label that is not a PIN, is prose and not a credential
            let value_word = s[spans[v].0..spans[v].1].trim_end_matches(['.', ',', ';']);
            let short_number =
                value_word.len() < 6 && value_word.bytes().all(|c| c.is_ascii_digit());
            // "the new file is mode `0600`": a short number after mode/chmod/permissions is a permission, not a secret
            let bare = value_word.trim_matches('`');
            let permission = v > 0
                && MODE_WORDS.contains(&word(v - 1).as_str())
                && bare.len() <= 5
                && bare.bytes().all(|c| c.is_ascii_digit());
            if permission {
                continue;
            }
            if v > 0 && REFERENCE_WORDS.contains(&word(v - 1).as_str())
                || short_number && WEAK_LABELS.contains(&key)
            {
                continue;
            }
            // "chave de acesso da NF-e: 3521 …" is a fiscal document key, not a secret
            if (i..v).any(|k| FISCAL_WORDS.contains(&word(k).trim_end_matches(':'))) {
                continue;
            }
            // a card number written in groups
            let digits = |k: usize| {
                let (x, y) = spans[k];
                s[x..y].trim_end_matches(['.', ',']).len() >= 3
                    && s[x..y]
                        .trim_end_matches(['.', ','])
                        .bytes()
                        .all(|c| c.is_ascii_digit())
            };
            if digits(v) {
                let mut k = v + 1;
                while k < spans.len() && digits(k) {
                    b = spans[k].1;
                    k += 1;
                }
            }
            if LIST_KEYWORDS.contains(&key) {
                // several codes in a row
                let mut k = v + 1;
                while k < spans.len() && looks_secret(&s[spans[k].0..spans[k].1]) {
                    b = spans[k].1;
                    k += 1;
                }
            }
            let b = a + s[a..b].trim_end_matches(['.', ',', ';', '`']).len();
            // a very long run of digits is a fiscal key, a barcode or a protocol, not a secret
            let long_number = s[a..b].bytes().filter(u8::is_ascii_digit).count() >= 25
                && s[a..b].bytes().all(|c| c.is_ascii_digit() || c == b' ');
            if long_number {
                continue;
            }
            cuts.push((a, b));
        }
    }
    splice(s, &cuts)
}

/// The Train's rules (prefixes, keywords with `:`/`=`, PEM, JWT).
fn shaped_secrets(s: &str) -> Option<(String, u32)> {
    let quick = s.contains("-----BEGIN")
        || s.contains("eyJ")
        || s.contains("/webhooks/")
        || s.contains("hooks.slack.com")
        || s.contains("SK")
        || s.contains("key-")
        || s.contains(":AA")
        || s.contains("pul-")
        || s.contains("secret_")
        || s.contains("-us")
        || s.bytes().filter(|&c| c == b'.').take(2).count() >= 2
        || PREFIXES.iter().chain(DISTINCT).any(|p| s.contains(p))
        || {
            let l = s.to_ascii_lowercase();
            KEYWORDS.iter().any(|k| l.contains(k)) || l.contains("bearer ") || l.contains("ssws ")
        };
    if !quick {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut scan = Scan::default();
    let (mut i, mut last, mut n) = (0usize, 0usize, 0u32);
    while i < s.len() {
        if !s.is_char_boundary(i) {
            i += 1;
            continue;
        }
        match secret_at(s, lb, i, &mut scan) {
            Some((st, end)) if end > st => {
                out.push_str(&s[last..st]);
                out.push_str(MARK);
                n += 1;
                last = end;
                i = end;
            }
            _ => i += 1,
        }
    }
    if n == 0 {
        return None;
    }
    out.push_str(&s[last..]);
    Some((out, n))
}

/// The cleaner's version, raised whenever it takes out more than it did: a store that opens with a newer one cleans
/// again, once, every text it keeps (`know-store`), since a note that did not change is not read again. 2: a field with
/// no blank after its `::` and a key of many words, code read as the note's reader reads it, a review's detail cleaned
/// text by text. 3: a secret's name joined to its value by any separator, in any wrapping (`joined_secrets`). 4: by ANY
/// run of signs, brackets, quotes and markup, the name wrapped alone, the name disguised (full-width, look-alike,
/// invisible inside).
pub const CLEANER: u32 = 4;

/// The detector's version, raised whenever it finds more than it did (`detect`): a store that opens with a newer one
/// classifies again, once, what it keeps (`know-store`), excerpts by their words too, since a note that did not change
/// is not read again. 1: a number beside another in a run, in each of its shapes (`shaped_numbers`). 2: a CPF or a
/// CNPJ with digits right before or after it, and in more of its shapes. 3: any separator at each place, mixed, and the
/// dashes, blanks, `_`, `,` and full-width digits of other keyboards (`digit_view`).
pub const DETECTOR: u32 = 3;

/// Text ready to be written: secrets replaced, with the count (the store keeps only the count).
pub fn clean_for_storage(s: &str) -> (String, u32) {
    redact_secrets(s).unwrap_or_else(|| (s.to_owned(), 0))
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Detection {
    pub sensitivity: Sensitivity,
    pub findings: Vec<&'static str>,
}

fn digits_ok_cpf(d: &[u8]) -> bool {
    if d.len() != 11 || d.iter().all(|&x| x == d[0]) {
        return false;
    }
    let dv = |n: usize| {
        let s: u32 = (0..n)
            .map(|k| d[k] as u32 * (n as u32 + 1 - k as u32))
            .sum();
        let r = (s * 10) % 11;
        if r == 10 {
            0
        } else {
            r as u8
        }
    };
    dv(9) == d[9] && dv(10) == d[10]
}

fn digits_ok_cnpj(d: &[u8]) -> bool {
    if d.len() != 14 || d.iter().all(|&x| x == d[0]) {
        return false;
    }
    let w1 = [5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2];
    let w2 = [6, 5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2];
    let dv = |w: &[u32]| {
        let s: u32 = w.iter().enumerate().map(|(k, x)| d[k] as u32 * x).sum();
        let r = s % 11;
        if r < 2 {
            0
        } else {
            (11 - r) as u8
        }
    };
    dv(&w1) == d[12] && dv(&w2) == d[13]
}

fn luhn(d: &[u8]) -> bool {
    let mut sum = 0u32;
    for (k, &x) in d.iter().rev().enumerate() {
        let mut v = x as u32;
        if k % 2 == 1 {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
    }
    sum.is_multiple_of(10)
}

const RESIDENCE_CUES: &[&str] = &[
    "mora em",
    "moro em",
    "reside em",
    "endereço",
    "endereco",
    "residente",
];

/// How many digits more than a CPF or a CNPJ a group may have and still be read for one inside it (`shaped_numbers`):
/// two of them typed together (25 and 28 digits) are; an NF-e access key (44) or a bank slip's line (47, 48) is not.
const LONG_RUN_MAX: usize = 14;

/// What stands between two groups of a number as typed: one separator (`.`, `-`, `/` or a blank), with blanks around
/// it or not (`529 982 247-25`, `11.444.777 / 0001-61`). [`digit_view`] has already made every other dash, blank and
/// comma one of these.
fn number_sep(x: &str) -> bool {
    !x.is_empty()
        && x.len() <= 3
        && x.bytes().all(|c| matches!(c, b'.' | b'-' | b'/' | b' '))
        && x.bytes().filter(|&c| c != b' ').count() <= 1
}

/// `s` with what a number is typed with read as the ASCII it stands for, character for character ([`digit_char`]): by
/// classes (every blank, every dash), never a list of the few a keyboard was seen to type.
fn digit_view(s: &str) -> std::borrow::Cow<'_, str> {
    // (ASCII but `_`, `,` and the odd blanks stands for itself: looked at byte by byte, the common case costs nothing)
    let odd = |b: &u8| *b >= 0x80 || matches!(b, b'_' | b',' | b'\t' | 0x0b | 0x0c);
    if !s.as_bytes().iter().any(odd) || !s.chars().any(|c| c != digit_char(c)) {
        return std::borrow::Cow::Borrowed(s);
    }
    std::borrow::Cow::Owned(s.chars().map(digit_char).collect())
}

/// Every dash of Unicode's Dash_Punctuation (`Pd`) through Unicode 16 (the Garay hyphen, U+10D6E, included), the minus
/// sign and the small and full-width hyphen-minus.
const DASHES: &[char] = &[
    '-',
    '\u{58a}',
    '\u{5be}',
    '\u{1400}',
    '\u{1806}',
    '\u{2010}',
    '\u{2011}',
    '\u{2012}',
    '\u{2013}',
    '\u{2014}',
    '\u{2015}',
    '\u{2e17}',
    '\u{2e1a}',
    '\u{2e3a}',
    '\u{2e3b}',
    '\u{2e40}',
    '\u{2e5d}',
    '\u{301c}',
    '\u{3030}',
    '\u{30a0}',
    '\u{10d6e}',
    '\u{fe31}',
    '\u{fe32}',
    '\u{fe58}',
    '\u{fe63}',
    '\u{ff0d}',
    '\u{10ead}',
    '\u{2212}',
    '\u{2043}',
];

/// Dots of other scripts and keyboards: a middle dot, a bullet, the ideographic and full-width stops and commas.
const DOTS: &[char] = &[
    ',', '\u{b7}', '\u{2022}', '\u{2027}', '\u{2219}', '\u{22c5}', '\u{30fb}', '\u{ff65}',
    '\u{3002}', '\u{ff61}', '\u{ff0e}', '\u{ff0c}', '\u{3001}', '\u{ff64}', '\u{2024}', '\u{fe52}',
    '\u{fe50}', '\u{387}',
];

/// What one character of a number as typed stands for ([`digit_view`]): a digit of any width, NFKC (full-width, and
/// the other compatibility digits); any blank but a line break (`char::is_whitespace`: no-break, thin, em, ideographic…)
/// and `_` as a blank; every dash as `-`; dots as `.`; slashes as `/`. Anything else as it is.
fn digit_char(c: char) -> char {
    use unicode_normalization::UnicodeNormalization;
    if c.is_ascii() && !matches!(c, '_' | ',' | '\t' | '\u{b}' | '\u{c}') {
        return c;
    }
    if c == '\n' || c == '\r' {
        return c;
    }
    if c.is_whitespace() || c == '_' {
        return ' ';
    }
    if DASHES.contains(&c) {
        return '-';
    }
    if DOTS.contains(&c) {
        return '.';
    }
    if matches!(c, '\u{ff0f}' | '\u{2044}' | '\u{2215}' | '\u{29f8}') {
        return '/';
    }
    if !c.is_numeric() {
        return c;
    }
    let mut n = std::iter::once(c).nfkc();
    match (n.next(), n.next()) {
        (Some(d), None) if d.is_ascii_digit() => d,
        _ => c,
    }
}

/// The numbers a run of digits and separators holds by their own shapes, wherever they are in it: the run as a whole
/// is judged too (`detect`), but a CPF next to a date, a phone or another CPF makes the run longer than any of them.
/// Each group of digits is whole (the run's digit boundaries), and each shape is looked for at every group:
/// - a CPF, `ddd.ddd.ddd-dd`, `ddddddddd-dd` or 11 digits alone, and a CNPJ, `dd.ddd.ddd/dddd-dd`, `dddddddd/dddd-dd`,
///   `dddddddddddd-dd` or 14 alone, by their check digits;
/// - a card by Luhn: 13 to 19 digits alone, `dddd-dddd-dddd-dddd`, with blanks or with dots (four groups of
///   four with one separator, out of a chain of at most five such groups, so a date's year before it still leaves it a
///   card while an NF-e access key, eleven groups of four, is none), or `dddd dddddd ddddd`;
/// - a phone: `(dd) dddd-dddd`, `(dd) ddddd-dddd`, `+cc dd ddddd-dddd`, `+cc (dd) …`, or `dd ddddd-dddd` at the start of
///   the run or after a blank.
///
/// A CPF or a CNPJ is also found with digits written right before or after it, in the same group (`52998224725123`, a
/// CPF and a code typed together) or around its shape (`1529.982.247-250`), up to `LONG_RUN_MAX` digits more: what a
/// longer group holds is a key or a code (an NF-e access key, a bank slip's line), not a number with others beside it.
fn shaped_numbers(raw: &str) -> Vec<(&'static str, Sensitivity)> {
    let b = raw.as_bytes();
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut k = 0;
    while k < b.len() {
        if b[k].is_ascii_digit() {
            let a = k;
            while k < b.len() && b[k].is_ascii_digit() {
                k += 1;
            }
            groups.push((a, k));
        } else {
            k += 1;
        }
    }
    let n = groups.len();
    let digits = |from: usize, to: usize| -> Vec<u8> {
        groups[from..to]
            .iter()
            .flat_map(|&(a, z)| b[a..z].iter().map(|c| c - b'0'))
            .collect()
    };
    let len = |g: usize| groups[g].1 - groups[g].0;
    // what stands between group `g` and the next
    let sep = |g: usize| &raw[groups[g].1..groups[g + 1].0];
    // the groups from `g` have these lengths and these separators between them
    let shape = |g: usize, lens: &[usize], seps: &[&str]| {
        g + lens.len() <= n
            && lens.iter().enumerate().all(|(i, &l)| len(g + i) == l)
            && seps.iter().enumerate().all(|(i, &x)| sep(g + i) == x)
    };
    let mut out = Vec::new();
    let mut found = |name: &'static str, sens: Sensitivity| {
        if !out.iter().any(|(m, _)| *m == name) {
            out.push((name, sens));
        }
    };
    // the groups from `g` hold this shape with digits written before and after it: the first group ends with
    // `lens[0]` digits or more and the last starts with `lens[last]` or more (`1529.982.247-250` holds a CPF); the
    // digits of the shape alone, each way it can sit in them, are judged by `ok`
    // (between its groups, any one separator of a number at each place, mixed as typed: `529 982 247-25`)
    let shape_within = |g: usize, lens: &[usize], ok: fn(&[u8]) -> bool| {
        let last = lens.len() - 1;
        if g + lens.len() > n
            || len(g) < lens[0]
            || len(g + last) < lens[last]
            || len(g) + len(g + last) > lens[0] + lens[last] + LONG_RUN_MAX
            || !(1..last).all(|i| len(g + i) == lens[i])
            || !(0..last).all(|i| number_sep(sep(g + i)))
        {
            return false;
        }
        let (first, end) = (digits(g, g + 1), digits(g + last, g + last + 1));
        let middle = digits(g + 1, g + last);
        let mut d = Vec::with_capacity(lens.iter().sum());
        d.extend_from_slice(&first[first.len() - lens[0]..]);
        d.extend_from_slice(&middle);
        d.extend_from_slice(&end[..lens[last]]);
        ok(&d)
    };
    for g in 0..n {
        let alone = digits(g, g + 1);
        // (a group of digits longer than the number holds it at any place: a CPF with digits typed before or after it,
        // a CPF beside another number without a blank; a group past `LONG_RUN_MAX` is a key or a code, not a number
        // with others around it)
        let inside = |w: usize, ok: fn(&[u8]) -> bool| {
            (w..=w + LONG_RUN_MAX).contains(&alone.len()) && alone.windows(w).any(ok)
        };
        if inside(11, digits_ok_cpf)
            || [&[3, 3, 3, 2][..], &[9, 2], &[3, 3, 5]]
                .iter()
                .any(|lens| shape_within(g, lens, digits_ok_cpf))
        {
            found("cpf", Sensitivity::Sensitive);
        }
        if inside(14, digits_ok_cnpj)
            || [&[2, 3, 3, 4, 2][..], &[8, 4, 2], &[12, 2], &[2, 3, 3, 6]]
                .iter()
                .any(|lens| shape_within(g, lens, digits_ok_cnpj))
        {
            found("cnpj", Sensitivity::Sensitive);
        }
        if (13..=19).contains(&alone.len()) && luhn(&alone) {
            found("card", Sensitivity::Sensitive);
        }
        for x in [" ", "-", "."] {
            // a chain of groups of four joined by `x` starts here: its windows of four are read when it has four or
            // five groups (a year or a code beside a card), never in a longer one
            if len(g) == 4 && !(g > 0 && len(g - 1) == 4 && sep(g - 1) == x) {
                let mut end = g + 1;
                while end < n && len(end) == 4 && sep(end - 1) == x {
                    end += 1;
                }
                if (4..=5).contains(&(end - g)) && (g..=end - 4).any(|w| luhn(&digits(w, w + 4))) {
                    found("card", Sensitivity::Sensitive);
                }
            }
            if shape(g, &[4, 6, 5], &[x, x]) && luhn(&digits(g, g + 3)) {
                found("card", Sensitivity::Sensitive);
            }
        }
        let local =
            |h: usize| h + 1 < n && matches!(len(h), 4 | 5) && sep(h) == "-" && len(h + 1) == 4;
        let before = |c: u8| groups[g].0 > 0 && b[groups[g].0 - 1] == c;
        let after_blank = g == 0 && groups[g].0 == 0 || g > 0 && sep(g - 1).ends_with(' ');
        if before(b'(') && len(g) == 2 && g + 1 < n && matches!(sep(g), ") " | ")") && local(g + 1)
            || before(b'+')
                && matches!(len(g), 1..=3)
                && g + 2 < n
                && matches!(sep(g), " " | " (")
                && len(g + 1) == 2
                && matches!(sep(g + 1), " " | ") " | ")")
                && local(g + 2)
            || after_blank && len(g) == 2 && g + 1 < n && sep(g) == " " && local(g + 1)
        {
            found("phone", Sensitivity::Personal);
        }
    }
    out
}

/// Deterministic detectors (same family as the Train's): e-mail, phone, CPF/CNPJ with check digits, card by Luhn,
/// residence cues. They only raise the sensitivity.
pub fn detect(s: &str) -> Detection {
    let mut d = Detection::default();
    let hit = |name: &'static str, sens: Sensitivity, d: &mut Detection| {
        if !d.findings.contains(&name) {
            d.findings.push(name);
        }
        d.sensitivity = d.sensitivity.raise(sens);
    };
    // e-mail: local@domain.tld
    for w in s.split(|c: char| c.is_whitespace() || "<>()[],;\"'".contains(c)) {
        if let Some((l, dom)) = w.split_once('@') {
            let dom = dom.trim_end_matches('.');
            if !l.is_empty() && dom.contains('.') && !dom.starts_with('.') && !dom.contains('@') {
                hit("email", Sensitivity::Personal, &mut d);
            }
        }
    }
    // runs of digits with separators, read as typed (`digit_view`: `529.982.247–25`, `529 982 247 25` with no-break
    // blanks, `529_982_247_25`, `529,982,247-25`, full-width digits)
    let view = digit_view(s);
    let s = view.as_ref();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() && b[i] != b'+' && b[i] != b'(' {
            i += 1;
            continue;
        }
        let st = i;
        let mut digits = Vec::new();
        while i < b.len()
            && (b[i].is_ascii_digit()
                || matches!(b[i], b'.' | b'-' | b'/' | b' ' | b'(' | b')' | b'+'))
        {
            if b[i].is_ascii_digit() {
                digits.push(b[i] - b'0');
            }
            i += 1;
        }
        let raw = &s[st..i];
        // (a number next to another in the same run, a CPF after a date or beside a phone, is found by its own shape)
        for (name, sens) in shaped_numbers(raw) {
            hit(name, sens, &mut d);
        }
        let has_sep = raw.contains(['-', '.', ' ', '(', ')', '/']);
        match digits.len() {
            11 if digits_ok_cpf(&digits) => hit("cpf", Sensitivity::Sensitive, &mut d),
            14 if digits_ok_cnpj(&digits) => hit("cnpj", Sensitivity::Sensitive, &mut d),
            13..=19 if luhn(&digits) && !raw.contains('/') => {
                hit("card", Sensitivity::Sensitive, &mut d)
            }
            10..=12
                if has_sep
                    && (raw.contains('(') || raw.starts_with('+') || raw.contains('-'))
                    && !raw.contains(['/', '.']) =>
            {
                // dates (2026-11-28) have 8 digits and never reach here
                hit("phone", Sensitivity::Personal, &mut d)
            }
            _ => {}
        }
        if i == st {
            i += 1;
        }
    }
    let lower = crate::norm(s);
    if RESIDENCE_CUES.iter().any(|c| lower.contains(c)) {
        hit("residence", Sensitivity::Personal, &mut d);
    }
    d
}

#[cfg(test)]
mod tests {
    /// A key of any length ends a value (there is no 128-byte limit: the scan stops at the key's own end, so each `&`
    /// costs the length of the word after it and the line stays linear).
    #[test]
    fn a_long_key_after_an_ampersand_still_ends_the_value() {
        assert!(super::starts_key_eq(&format!("{}=v", "k".repeat(300))));
        assert!(super::starts_key_eq("a.b-c_d=v"));
        assert!(!super::starts_key_eq("word and more"));
        assert!(!super::starts_key_eq("=v"));
    }

    use super::*;

    fn r(s: &str) -> String {
        redact_secrets(s)
            .map(|x| x.0)
            .unwrap_or_else(|| s.to_owned())
    }

    #[test]
    fn same_cases_as_train() {
        // the Train's own test vectors (train-ingest/src/redact.rs)
        assert_eq!(r("use sk-abcdefghijklmnopqrstuvwx ok"), "use [REDACTED] ok");
        assert_eq!(r("hf_AAAAAAAAAAAAAAAAAAAAAAAAAAAA"), "[REDACTED]");
        assert_eq!(r("id AKIAIOSFODNN7EXAMPLE fim"), "id [REDACTED] fim");
        assert_eq!(
            r("Authorization: Bearer abcdefghijklmnopqrstu"),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(
            r(r#"{"password":"hunter2hunter2","user":"ana"}"#),
            r#"{"password":"[REDACTED]","user":"ana"}"#
        );
        assert_eq!(r("token=abcdef123456&x=1"), "token=[REDACTED]&x=1");
        assert!(
            r("-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\nresto")
                .ends_with("[REDACTED]\nresto")
        );
        assert_eq!(r("-----BEGIN RSA PRIVATE KEY-----\nsem fim"), "[REDACTED]");
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijk";
        assert_eq!(r(&format!("jwt {jwt}")), "jwt [REDACTED]");
        assert_eq!(r("x ghp_abcdefghijklmnopqrstuv"), "x [REDACTED]");
        for s in [
            "",
            "olá mundo",
            "sk-curto",
            "a senha é segredo",
            "hf_ curto",
            "token=",
            "tokens são úteis",
            "eyJ curto",
        ] {
            assert_eq!(r(s), s, "{s:?}");
        }
    }

    /// Round 5 of the blind critic: pt-BR and common shapes stored in clear before (the value must be gone, the
    /// rest of the text may stay).
    #[test]
    fn round5_secret_shapes() {
        let cases = [
            ("senha=Zk9mPq2vL8x", "Zk9mPq2vL8x"),
            ("SENHA_BANCO=Zk9mPq2vL8x", "Zk9mPq2vL8x"),
            ("secret_key=Zk9mPq2vL8x", "Zk9mPq2vL8x"),
            (
                "AWS_SECRET_ACCESS_KEY=Zk9mPq2vL8xAbCdEfGhIjKl",
                "Zk9mPq2vL8xAbCdEfGhIjKl",
            ),
            ("export DB_PASS=Zk9mPq2vL8", "Zk9mPq2vL8"),
            ("DB_PASSWORD: \"Zk9mPq2vL8\"", "Zk9mPq2vL8"),
            ("db_pwd = Zk9mPq2vL8", "Zk9mPq2vL8"),
            ("PIN=4821", "4821"),
            ("postgres://u:Zk9mPq2vL8x@h/db", "Zk9mPq2vL8x"),
            ("mysql://root:Sup3rS3cret@db/x", "Sup3rS3cret"),
            (
                "veja https://ana:segredinho@exemplo.invalid/x",
                "segredinho",
            ),
            ("The API key is 9f8e7d6c5b4a3921", "9f8e7d6c5b4a3921"),
            ("a chave da API é 9f8e7d6c5b4a3921", "9f8e7d6c5b4a3921"),
            ("senha do cartão 1234 5678 9012 3456", "5678 9012"),
            ("Código de recuperação: 7F3K-92LQ-XX81", "7F3K-92LQ-XX81"),
            ("recovery code: 7F3K-92LQ-XX81", "7F3K-92LQ-XX81"),
            ("credenciais: admin / P@ssw0rd123", "P@ssw0rd123"),
            ("user joao / pass Xy9zWq81", "Xy9zWq81"),
            ("ssh root@10.0.0.1 password Abc12345", "Abc12345"),
            ("passphrase: correct horse battery staple", "horse battery"),
            (
                "o token do github é abc123def456ghi789",
                "abc123def456ghi789",
            ),
        ];
        for (text, secret) in cases {
            let out = r(text);
            assert!(!out.contains(secret), "{text:?} -> {out:?}");
            assert!(out.contains(MARK), "{text:?} -> {out:?}");
        }
        // what is not a secret stays
        for s in [
            "a senha é segredo",
            "key: projeto-orla",
            "o token expira em 30 dias",
            "a senha tem 12 caracteres",
            "status: ativo",
            "https://exemplo.invalid/caminho?x=1",
            "git@github.com:kalangoos/kalangoos.git",
            "password policy requires 12 chars",
        ] {
            assert_eq!(r(s), s, "{s}");
        }
    }

    #[test]
    fn keyword_led_secrets() {
        assert_eq!(
            r("a senha do banco é Hunter2-Inventada-Banco"),
            "a senha do banco é [REDACTED]"
        );
        assert_eq!(
            r("my password is Tr0ub4dor-e-3 ok"),
            "my password is [REDACTED] ok"
        );
        assert_eq!(
            r("chave do wifi: Xq9-cavalo-bateria"),
            "chave do wifi: [REDACTED]"
        );
        assert_eq!(r("o PIN do cartão é 4821"), "o PIN do cartão é [REDACTED]");
        // ordinary sentences stay
        for s in [
            "a senha é segredo",
            "a chave do armário é na portaria",
            "a senha do wifi está no papel da geladeira",
            "o token é renovado toda semana",
            "my password is long",
        ] {
            assert_eq!(r(s), s, "{s}");
        }
    }

    #[test]
    fn compound_key_names_without_separator() {
        for (input, want) in [
            (
                "PGPASSWORD=abc123XYZ psql -h x",
                "PGPASSWORD=[REDACTED] psql -h x",
            ),
            ("DBPASSWORD=Zq8kLm2pQ7", "DBPASSWORD=[REDACTED]"),
            ("githubtoken: 0123abcd4567efgh", "githubtoken: [REDACTED]"),
            ("clientsecret=0123abcd4567efgh", "clientsecret=[REDACTED]"),
            (
                "wifi ssid=Casa psk=Zq8kLm2pQ7",
                "wifi ssid=Casa psk=[REDACTED]",
            ),
            ("psk=\"Zq8kLm2pQ7xyz\"", "psk=\"[REDACTED]\""),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        // a name that merely contains the word in the middle is not a secret
        assert_eq!(
            r("tokenizer=whisper-large-v3"),
            "tokenizer=whisper-large-v3"
        );
    }

    #[test]
    fn more_token_prefixes() {
        for tok in [
            "npm_abcdefghijklmnopqrstuvwxyz0123456789",
            "whsec_abcdefghijklmnopqrstuvwxyz012345",
            "xapp-1-A0123456789-1234567890123-abcdef0123456789abcdef0123456789abcdef0123456789abcdef012",
            "SG.abcdefghijklmnopqrstuv.abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG",
            "shpat_0123456789abcdef0123456789abcdef",
            "dop_v1_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd",
            "ya29.a0AfH6SMBx0123456789abcdefghijklmnopqrstuvwxyz",
            "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ",
            "lin_api_abcdefghijklmnopqrstuvwxyz0123456789ABCD",
            "hvs.CAESIabcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            assert_eq!(r(&format!("tok {tok} fim")), "tok [REDACTED] fim", "{tok}");
        }
        // names that only look alike stay
        assert_eq!(
            r("npm_config_user_agent_name_is_long_enough"),
            "npm_config_user_agent_name_is_long_enough"
        );
        let three = "SG.abcdefghijklmnop.abcdefghijklmnop.abcdefghijklmnop";
        assert_eq!(r(three), three);
        assert_eq!(
            r("SG.configuration.Manager.Instance"),
            "SG.configuration.Manager.Instance"
        );
    }

    #[test]
    fn public_keys_and_certificates_are_not_secrets() {
        // a public key line, a public PEM block and a certificate are not secrets
        for keep in [
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl joao@pc",
            "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQC7 user@host",
            "-----BEGIN PUBLIC KEY-----MFwwDQYJKoZIhvcNAQEBBQADSwAwSAJBAL-----END PUBLIC KEY-----",
            "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA\n-----END CERTIFICATE-----",
            "-----BEGIN RSA PUBLIC KEY-----\nMIIBCgKCAQEA\n-----END RSA PUBLIC KEY-----",
            "ssh-keygen -t ed25519",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // a private key, in any of its labels, is still gone; a public block next to it stays
        for label in [
            "PRIVATE KEY",
            "RSA PRIVATE KEY",
            "OPENSSH PRIVATE KEY",
            "ENCRYPTED PRIVATE KEY",
            "EC PRIVATE KEY",
        ] {
            let pem = format!(
                "-----BEGIN {label}-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n-----END {label}-----"
            );
            assert_eq!(r(&pem), MARK, "{label}");
        }
        assert_eq!(
            r("-----BEGIN PUBLIC KEY-----\nMFww\n-----END PUBLIC KEY-----\n-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----"),
            "-----BEGIN PUBLIC KEY-----\nMFww\n-----END PUBLIC KEY-----\n[REDACTED]"
        );
        // an unknown label is redacted (the safe side)
        assert_eq!(
            r("-----BEGIN SOMETHING-----\nabc\n-----END SOMETHING-----"),
            MARK
        );
    }

    #[test]
    fn vendor_keys_and_cookies_by_shape() {
        let hex32 = "3f9a8c71b2d44e6f9a0b1c2d3e4f5a6b";
        for (input, want) in [
            (format!("SK{hex32}"), "[REDACTED]".to_owned()),
            (format!("twilio SK{hex32} fim"), "twilio [REDACTED] fim".to_owned()),
            (format!("key-{hex32}"), "[REDACTED]".to_owned()),
            (format!("mailgun: key-{hex32}."), "mailgun: [REDACTED].".to_owned()),
            (
                "pypi-AgEIcHlwaS5vcmcCJDQ0ZjE5YjQ0LTRmMmYtNGRiZi04ZTVhLTRhYzJmZjVkYjQ2NQACKlszLCI".to_owned(),
                "[REDACTED]".to_owned(),
            ),
            ("bot 123456789:AAHxQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB4 ok".to_owned(), "bot [REDACTED] ok".to_owned()),
            (
                "DefaultEndpointsProtocol=https;AccountName=foo;AccountKey=xQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB4==;EndpointSuffix=core.windows.net".to_owned(),
                "DefaultEndpointsProtocol=https;AccountName=foo;AccountKey=[REDACTED];EndpointSuffix=core.windows.net".to_owned(),
            ),
            ("APP_KEY=base64:xQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB4kL8wT3yZxQ7=".to_owned(), "APP_KEY=[REDACTED]".to_owned()),
            ("Set-Cookie: sid=xQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB4; HttpOnly".to_owned(), "Set-Cookie: sid=[REDACTED]; HttpOnly".to_owned()),
            ("Cookie: PHPSESSID=0123456789abcdef0123456789abcdef; a=b".to_owned(), "Cookie: PHPSESSID=[REDACTED]; a=b".to_owned()),
            ("Cookie: sessionid=9f8e7d6c5b4a39281706f5e4d3c2b1a0; csrf=1".to_owned(), "Cookie: sessionid=[REDACTED]; csrf=1".to_owned()),
        ] {
            assert_eq!(r(&input), want, "{input}");
        }
        // lookalikes: wrong length, not hex, glued to a word, short cookie values, other uses of the words
        for keep in [
            "SK3f9a8c71b2d44e6f9a0b1c2d3e4f5a6".to_owned(),
            format!("SK{hex32}0"),
            format!("SKU{hex32}"),
            "key-3f9a8c71b2d44e6f9a0b1c2d3e4f5a6g1".to_owned(),
            format!("monkey-{hex32}"),
            "12345:AAHxQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB4".to_owned(),
            "123456789:AAHxQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB".to_owned(),
            "sid=abc".to_owned(),
            "sid=abc12345678".to_owned(),
            "123456789:AAHxQ7mP2nR9vB4kL8wT3yZxQ7mP2nR9vB4X".to_owned(),
            "ORACLE_SID=XE".to_owned(),
            "Set-Cookie: sid=short; HttpOnly".to_owned(),
            "AccountName=foo;EndpointSuffix=core.windows.net".to_owned(),
        ] {
            assert_eq!(r(&keep), keep, "{keep}");
        }
    }

    #[test]
    fn command_line_password_flags() {
        for (input, want) in [
            (
                "curl -u admin:S3cretPw1 http://e.example",
                "curl -u admin:[REDACTED] http://e.example",
            ),
            (
                "curl --user admin:S3cretPw1 http://e",
                "curl --user admin:[REDACTED] http://e",
            ),
            (
                "curl -u 'admin:S3cretPw1' http://e",
                "curl -u 'admin:[REDACTED]' http://e",
            ),
            (
                "sshpass -p 'Hunter2!x' ssh root@h",
                "sshpass -p '[REDACTED]' ssh root@h",
            ),
            (
                "sshpass -pHunter2x ssh root@h",
                "sshpass -p[REDACTED] ssh root@h",
            ),
            (
                "mysql -u root -pSecretPw123 db",
                "mysql -u root -p[REDACTED] db",
            ),
            (
                "openssl enc -aes-256-cbc -k MyP4ssphrase",
                "openssl enc -aes-256-cbc -k [REDACTED]",
            ),
            (
                "openssl enc -pass pass:MyP4ssphrase -in a",
                "openssl enc -pass pass:[REDACTED] -in a",
            ),
            (
                "wget --password=S3cretPw1 http://e",
                "wget --password=[REDACTED] http://e",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        // other uses of the same flags stay
        for keep in [
            "git push -u origin main",
            "mysql -u root -p db",
            "mysql -p",
            "curl -s -u admin http://e",
            "psql -p 5432 -h x",
            "openssl enc -aes-256-cbc -pass stdin",
            "curl http://e | su -u ana:Zq8kLm2pQ7 -c ls",
            "curl http://e\nsu -u ana:Zq8kLm2pQ7 -c ls",
            "curl -s http://e | grep -u x",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn ordinary_code_and_paths_stay() {
        for keep in [
            "O servidor guarda a chave pública em ~/.ssh/id_ed25519.pub; copie-a com cat ~/.ssh/id_ed25519.pub",
            "Gere a chave com ssh-keygen -t ed25519 e envie a pública com ssh-copy-id usuario@servidor",
            "Generate the key using ssh-keygen -t ed25519 -C ana",
            "password: str = Field(min_length=8)",
            "token = lexer.next_token()",
            "password = get_password(user)",
            "token: \"refresh\" é o tipo do grant",
            "token_type=refresh_token",
            "private_key_path: ~/.ssh/id_rsa",
            "secret_file = ./secrets/db.json",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // the same keys with a real value are still caught
        assert_eq!(r("token = \"Zq8kLm2pQ7xy\""), "token = \"[REDACTED]\"");
        assert_eq!(
            r("token: ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
            "token: [REDACTED]"
        );
        assert_eq!(
            r("API_TOKEN=abcdefghijklmnopqrstuvwxyz"),
            "API_TOKEN=[REDACTED]"
        );
        assert_eq!(
            r("a chave do wifi é Zq8kLm2pQ7"),
            "a chave do wifi é [REDACTED]"
        );
    }

    #[test]
    fn labels_in_other_languages_and_codes() {
        for (input, want) in [
            ("passwort: Zq8kLm2pQ7", "passwort: [REDACTED]"),
            ("contraseña: Zq8kLm2pQ7", "contraseña: [REDACTED]"),
            ("mot de passe: Zq8kLm2pQ7", "mot de passe: [REDACTED]"),
            (
                "A senha de acesso ao servidor é Zq8kLm2pQ7.",
                "A senha de acesso ao servidor é [REDACTED].",
            ),
            ("login ana / Zq8kLm2pQ7", "login ana / [REDACTED]"),
            ("codigo 2fa 482913", "codigo 2fa [REDACTED]"),
            ("CVV: 123", "CVV: [REDACTED]"),
            ("Amex cvv 1234", "Amex cvv [REDACTED]"),
            ("vence 12/29 cvv 123", "vence 12/29 cvv [REDACTED]"),
            (
                "backup codes: 8372-9102 1928-3746 5521-0098",
                "backup codes: [REDACTED]",
            ),
            (
                "Códigos de backup: 83729102 19283746 55210098",
                "Códigos de backup: [REDACTED]",
            ),
            (
                "recovery key: ABCD-EFGH-JKLM-NPQR-STUV-WXYZ",
                "recovery key: [REDACTED]",
            ),
            (
                "chave de recuperação: ABCD-EFGH-JKLM-NPQR-STUV-WXYZ",
                "chave de recuperação: [REDACTED]",
            ),
            ("Passwort=Zq8kLm2pQ7", "Passwort=[REDACTED]"),
            ("mdp_db=abcdefghij", "mdp_db=[REDACTED]"),
            ("kennwort=abcdefghij", "kennwort=[REDACTED]"),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        // plain prose with the same words stays
        for keep in [
            "o cvv tem três dígitos",
            "faça login com o Google",
            "cvv é o código do verso do cartão",
            "UTF-8-SIG",
            "recovery key: AB-CD-EF-GH",
            "recovery key: UNIVERSITYOFX-NOTHING-ABCDEFGHIJ",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn card_numbers_with_luhn() {
        for (input, want) in [
            ("Cartão: 4539148803436467", "Cartão: [REDACTED]"),
            (
                "Cartão Visa 4539-1488-0343-6467 val 12/28",
                "Cartão Visa [REDACTED] val 12/28",
            ),
            ("cartao 4539 1488 0343 6467", "cartao [REDACTED]"),
            ("4 5 3 9 1 4 8 8 0 3 4 3 6 4 6 7", "[REDACTED]"),
            (
                "O cartão 4111 1111 1111 1111 vence 12/29",
                "O cartão [REDACTED] vence 12/29",
            ),
            (
                "pague com cartão 5500005555555559.",
                "pague com cartão [REDACTED].",
            ),
            ("5500005555555559 é o cartão", "[REDACTED] é o cartão"),
            (
                "O número 4242424242424242 é um cartão de teste",
                "O número [REDACTED] é um cartão de teste",
            ),
            ("elo 5067 0000 0000 0009", "elo [REDACTED]"),
            ("hipercard 6062820000000003", "hipercard [REDACTED]"),
            ("amex 378282246310005", "amex [REDACTED]"),
            ("visa antigo 4222222222222", "visa antigo [REDACTED]"),
            ("4111 1111 1111 1111 12", "[REDACTED] 12"),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        // numbers that are not cards stay: wrong Luhn, unknown prefix, glued to a word, decimals, dates
        for keep in [
            "pedido 4539148803436468",
            "timestamp 1700000000003",
            "ordem 1234567890123452",
            "isbn 9780306406157",
            "id_4539148803436467",
            "valor 4539148803436467.50",
            "uuid 4539148803436467abc",
            "4111-1111-1111-1112",
            "em 2026-11-26 às 10:30",
            // Luhn-valid but not cards: orders, protocols, transactions, NF-e keys
            "Pedido nº 4111111111111111 enviado hoje",
            "Número do pedido: 5500005555555559",
            "Protocolo de atendimento 4916338506082832",
            "ID da transação 4539578763621486 aprovada em 12/03",
            "Pedido 4111 1111 1111 1111 enviado",
            "Ref: 378282246310005 (documento 2024)",
            "tracking 6011111111111117 shipped",
            "Chave de acesso da NF-e: 3521 0112 3456 7800 0190 5500 1000 0012 3410 0001 2345",
            "NFe 35210112345678000190550010000123410001234567",
            "4111 1111 1111 1111 1111 1111",
            "cartão 1111 4111 1111 1111 1111",
            "cartão 4111 1111 1111 1111 1234",
            "cartão 4111 1111 1111 1111 12 34",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn values_with_separators_and_quotes() {
        for (input, want) in [
            ("PASSWORD=aB3$kL&9zQ!", "PASSWORD=[REDACTED]"),
            ("password=P&ssw0rd", "password=[REDACTED]"),
            ("DB_PASS=x&y&z12345", "DB_PASS=[REDACTED]"),
            ("password: \"ab&cdefgh\"", "password: \"[REDACTED]\""),
            ("PASSWORD=\"minha frase secreta longa\"", "PASSWORD=\"[REDACTED]\""),
            ("secret: 'a;b,c}d!eF9'", "secret: '[REDACTED]'"),
            ("{\"password\":\"Tr0ub4dor&3;x\",\"user\":\"ana\"}", "{\"password\":\"[REDACTED]\",\"user\":\"ana\"}"),
            // a query string: `&` separates when a `name=` follows
            ("GET /x?token=Zq8kLm2pQ7&user=ana HTTP/1.1", "GET /x?token=[REDACTED]&user=ana HTTP/1.1"),
            ("export PASSWORD=Zq8kLm2pQ7; echo ok", "export PASSWORD=[REDACTED]; echo ok"),
            ("{password: Zq8kLm2pQ7, user: ana}", "{password: [REDACTED], user: ana}"),
            (
                "https://hooks.slack.com/services/T00000000/B00000000/XXXXXXXXXXXXXXXXXXXXXXXX",
                "https://hooks.slack.com/services/[REDACTED]",
            ),
            (
                "curl https://discord.com/api/webhooks/123456789012345678/abcDEF_ghiJKL-mnoPQR0123 -d x",
                "curl https://discord.com/api/webhooks/[REDACTED] -d x",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
    }

    #[test]
    fn code_that_mentions_secrets_stays() {
        for keep in [
            "const token = await getToken();",
            "self.password = password",
            "SECRET_KEY = os.environ[\"SECRET_KEY\"]",
            "secret: ${SECRET_VALUE}",
            "API_KEY=${API_KEY}",
            "password = getpass.getpass()",
            "token = refresh_token",
            "secret = config.secret_name",
            "PASSWORD=$DB_PASSWORD",
            "token: {{ vault_token }}",
            "token: {{vault_token}}",
            "PASSWORD=pre${DB_PW}x",
            "const token = await getToken",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // quoted strings are literals: still secrets, whatever they look like
        assert_eq!(
            r("password = \"correct_horse_battery\""),
            "password = \"[REDACTED]\""
        );
        assert_eq!(
            r("token = \"abcdefghijklmnopqrstuvwxyz\""),
            "token = \"[REDACTED]\""
        );
        assert_eq!(r("password: Zq8kLm2pQ7&x"), "password: [REDACTED]");
    }

    /// CPU time of this thread (so that other processes on the machine do not fail the timing test); wall time where
    /// `/proc` has no per-thread scheduler statistics.
    fn cpu_time() -> std::time::Duration {
        let ns = std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok());
        match ns {
            Some(ns) => std::time::Duration::from_nanos(ns),
            None => {
                static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
                START.get_or_init(std::time::Instant::now).elapsed()
            }
        }
    }

    /// Pathological single-line inputs of 0.1 to 2 MB must redact in linear time (the note ceiling is 2 MiB). Measured in
    /// CPU time of the thread, with a limit of 6 s per pattern: the current code takes 0.1 to 1.5 s; the old search to
    /// the end of the text took 16 s to 30 s on the first two, and the other old forms (unbounded value, `rfind('}')`,
    /// JWT and SendGrid runs measured again at every occurrence) 30 s to minutes.
    #[test]
    fn linear_time_on_pathological_lines() {
        // sizes chosen so that the old quadratic search takes tens of seconds in a test build
        let cases: [(&str, usize); 21] = [
            ("password=\"a\" ", 150_000),
            ("\"password\":\"a\",", 140_000),
            ("password=\"", 100_000),
            ("token='x password=\"y ", 60_000),
            ("password_", 150_000),
            ("a_token", 150_000),
            ("htpasswd -b f u ", 30_000),
            ("passphrase: use ", 30_000),
            ("passphrase: [REDACTED] ", 30_000),
            ("set password ", 30_000),
            // shell defaults (the 8th review): each key used to rescan the rest of the line
            ("${TOKEN:-", 30_000),
            ("password=${PW:-x}", 15_000),
            ("password=${PW:-", 15_000),
            ("password=${PW:-${PW:-", 12_000),
            // JWT and SendGrid shapes: every occurrence used to measure the same run to its end
            (".eyJ", 60_000),
            ("-eyJ", 60_000),
            ("eyJ.", 60_000),
            (".SG.", 40_000),
            (".SG.a.", 40_000),
            ("a:b@", 150_000),
            // a card's context read across a note with no blank, for every number in it
            ("4539148803436467,", 120_000),
        ];
        for (unit, n) in cases {
            let text = unit.repeat(n);
            let t = cpu_time();
            let _ = redact_secrets(&text);
            let took = cpu_time() - t;
            assert!(
                took < std::time::Duration::from_secs(6),
                "{unit:?} x {n} ({} bytes) took {took:?}",
                text.len()
            );
        }
    }

    #[test]
    fn placeholders_examples_and_call_arguments_stay() {
        for keep in [
            "PASSWORD=${DB_PASSWORD:-changeme}",
            "API_KEY=your-api-key-here",
            "API_KEY=<your-key>",
            "API_KEY=your-key",
            "API_KEY=your_key",
            "API_KEY=put-yours-here",
            "API_KEY=put-1-here",
            "password: <password>",
            "SECRET=xxxxxxxx",
            "curl -u \"$USER:$PASS\" https://api.example.org",
            "curl -u ana:$SENHA https://api.example.org",
            "Chave de acesso: 3524 1112 3456 7800 0190 5500 1000 0012 3410 0001 2345",
            "chave 35241112345678000190550010000012341000012345",
            "token = jwt.encode(payload, key, algorithm=\"HS256\")",
            "PIN: 1234 (exemplo de teste)",
            "PIN: 0000",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // a real value in the same places is still caught
        assert_eq!(r("PIN: 4821"), "PIN: [REDACTED]");
        assert_eq!(r("senha=123456"), "senha=[REDACTED]");
        assert_eq!(
            r("usuário joao, senha 12345678"),
            "usuário joao, senha [REDACTED]"
        );
        assert_eq!(
            r("curl -u ana:Zq8kLm2pQ7 http://e"),
            "curl -u ana:[REDACTED] http://e"
        );
    }

    #[test]
    fn card_words_in_english_and_verification_codes() {
        assert_eq!(r("debit 6011111111111117"), "debit [REDACTED]");
        assert_eq!(r("credit card 4539148803436467"), "credit card [REDACTED]");
        assert_eq!(
            r("Código de verificação: 482913"),
            "Código de verificação: [REDACTED]"
        );
        assert_eq!(
            r("verification code is 482913"),
            "verification code is [REDACTED]"
        );
        // a year or a word after the label is no code
        assert_eq!(
            r("verificação concluída em 2025"),
            "verificação concluída em 2025"
        );
        assert_eq!(r("verificação: feita"), "verificação: feita");
    }

    #[test]
    fn exemptions_do_not_hide_real_secrets() {
        for (input, want) in [
            // the default of `${NAME:-default}` is checked like any value
            ("PASSWORD=${PW:-hunter2xyz}", "PASSWORD=${PW:-[REDACTED]}"),
            (
                "echo ${DB_PASSWORD:-hunter2xyz}",
                "echo ${DB_PASSWORD:-[REDACTED]}",
            ),
            ("PASSWORD=${PW:=Zq8kLm2pQ7}", "PASSWORD=${PW:=[REDACTED]}"),
            // `$` followed by a secret is not a variable reference
            ("PASSWORD=$ecret123", "PASSWORD=[REDACTED]"),
            ("PASSWORD=$ecr3tPass9", "PASSWORD=[REDACTED]"),
            ("PASSWORD=$%&x9zQ!", "PASSWORD=[REDACTED]"),
            ("PASSWORD=$9ECRET1X", "PASSWORD=[REDACTED]"),
            // `your-…`, `<…>` and `…-here` only with placeholder words inside
            ("API_KEY=your-hunter2xyz", "API_KEY=[REDACTED]"),
            ("API_KEY=<hunter2xyz>", "API_KEY=[REDACTED]"),
            ("API_KEY=hunter2xyz-here", "API_KEY=[REDACTED]"),
            // a keyword argument with a real string
            (
                "f(payload, key, password=\"Zq8kLm2pQ7\")",
                "f(payload, key, password=\"[REDACTED]\")",
            ),
        ] {
            let got = r(input);
            assert!(
                !got.contains("hunter2xyz")
                    && !got.contains("Zq8kLm2pQ7")
                    && !got.contains("ecret123")
                    && !got.contains("ecr3tPass9")
                    && !got.contains("x9zQ!"),
                "{input} -> {got}"
            );
            assert_eq!(got, want, "{input}");
        }
        // a keyword argument that is not an algorithm or encoding name is a value
        let got = r("token = f(payload, key, algorithm=\"Zq8kLm2pQ7\")");
        assert!(!got.contains("Zq8kLm2pQ7"), "{got}");
        // literal placeholders and references stay
        for keep in [
            "PASSWORD=${PW:-changeme}",
            "echo ${DB_PASSWORD:-<password>}",
            "PASSWORD=${PW:-xxxxxxxx}",
            "PASSWORD=${PW:-girassol}",
            "PASSWORD=${PW:-your-password}",
            "PASSWORD=${PW}",
            "PASSWORD=$DB_PASSWORD",
            "PASSWORD=${DB_PASSWORD}",
            "PASSWORD=$(cat /run/secrets/db)",
            "API_KEY=<your-api-key>",
            "API_KEY=put-1-here",
            "token = jwt.encode(payload, key, algorithm=\"HS256\")",
            "token = jwt.encode(payload, key, algorithm='RS256')",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn narrow_exemptions_second_look() {
        for (input, want) in [
            ("PASSWORD=$uperS3cret1", "PASSWORD=[REDACTED]"),
            ("password=\"$uperS3cret1\"", "password=\"[REDACTED]\""),
            ("DB_PASS=$Zq8Lm3Nv9x", "DB_PASS=[REDACTED]"),
            ("password=your-real-password-9", "password=[REDACTED]"),
            ("password=<Zq8Lm3Nv9x>", "password=[REDACTED]"),
            ("password=Zq8Lm3Nv9x-here", "password=[REDACTED]"),
            ("password=real-pw-here", "password=[REDACTED]"),
            // a session cookie and a Sentry DSN
            ("Cookie: session=abcdef1234567890abcdef1234567890; Path=/", "Cookie: session=[REDACTED]; Path=/"),
            (
                "SENTRY_DSN=https://abcdef0123456789abcdef0123456789@o123456.ingest.sentry.io/1234567",
                "SENTRY_DSN=https://[REDACTED]@o123456.ingest.sentry.io/1234567",
            ),
            ("kubectl create secret generic db --from-literal=password=Zq8Lm3Nv9x", "kubectl create secret generic db --from-literal=password=[REDACTED]"),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        // descriptions of secrets, labels and references stay
        for keep in [
            "secret_key: required",
            "kubectl create secret generic db --from-literal=password=$DB_PASS",
            "volumes:\n  - name: secret\n    secret:\n      secretName: tls",
            "api_key_header = \"X-Api-Key\"",
            "password_file: /run/secrets/db",
            "session_timeout=3600",
            "session: active",
            "session_backend: filesystem",
            "https://deploy42@git.example.org/x.git",
            "session = requests.Session()",
            "git clone ssh://git@github.com/x/y.git",
            "password: \"changeme\"",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn name_value_words_are_judged_by_their_tail() {
        // the word itself, as the keyword rules see it
        assert!(looks_secret("password=dGhpc2lzYXNlY3JldA=="));
        assert!(looks_secret("ab=Zq8kLm2pQ7"));
        assert!(looks_secret("secret_key=Zq8kLm2pQ7"));
        assert!(!looks_secret("password=$DB_PASS"));
        assert!(!looks_secret("api_key_header=X-Api-Key"));
        assert!(!name_value_word("pre_fix=="));
        assert!(!name_value_word("password=dGhpc2lzYXNlY3JldA=="));
        assert!(!name_value_word("ab=Zq8kLm2pQ7"));
        assert!(name_value_word("--from-literal=password=$DB_PASS"));
        for (input, want) in [
            ("password=dGhpc2lzYXNlY3JldA==", "password=[REDACTED]"),
            ("PASSWORD=ab=Zq8kLm2pQ7", "PASSWORD=[REDACTED]"),
            (
                "segredo: password=dGhpc2lzYXNlY3JldA==",
                "segredo: password=[REDACTED]",
            ),
            (
                "kubectl create secret generic db --from-literal=password=dGhpc2lzYXNlY3JldA==",
                "kubectl create secret generic db --from-literal=password=[REDACTED]",
            ),
            ("token ab=Zq8kLm2pQ7", "token [REDACTED]"),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        for keep in [
            "kubectl create secret generic db --from-literal=password=$DB_PASS",
            "api_key_header=X-Api-Key",
            "secret --from-literal=user=ana",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn round_ten_false_positives_and_the_common_password() {
        for keep in [
            "password: <PASSWORD>",
            "PASSWORD=<YOUR_PASSWORD>",
            "api_key: <API_KEY>",
            "password: Option<String>,",
            "senha: obrigatória",
            "token_url = \"https://e.example/token\"",
            "token_endpoint = \"https://auth.example.org/oauth/token\"",
            "let secret = &config.secret;",
            "password: !vault |",
            "PIN: 1234",
            "pin=0000",
            "PIN 1111",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // the most common password is a password, not an example PIN
        for (input, want) in [
            ("PASSWORD=1234", "PASSWORD=[REDACTED]"),
            ("senha: 1234", "senha: [REDACTED]"),
            ("password: \"1234\"", "password: \"[REDACTED]\""),
            ("PIN: 4821", "PIN: [REDACTED]"),
            ("password: <hunter2xyz>", "password: [REDACTED]"),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
    }

    #[test]
    fn long_unquoted_values_are_redacted_to_their_end() {
        let secret = "Zq8".repeat(3000);
        for (key, sep) in [
            ("PASSWORD", "="),
            ("password", ": "),
            ("api_key", "="),
            ("db_pass", "="),
        ] {
            let text = format!("{key}{sep}{secret} next=ok");
            assert_eq!(r(&text), format!("{key}{sep}[REDACTED] next=ok"), "{key}");
        }
    }

    #[test]
    fn sendgrid_parts_need_sixteen_characters() {
        let (a15, a16, b15, b16) = (
            "a".repeat(15),
            "a".repeat(16),
            "b".repeat(15),
            "b".repeat(16),
        );
        // 15 is no key, in either part; 16 and 16 is
        assert_eq!(r(&format!("SG.{a15}.{b16}")), format!("SG.{a15}.{b16}"));
        assert_eq!(r(&format!("SG.{a16}.{b15}")), format!("SG.{a16}.{b15}"));
        assert_eq!(r(&format!("x SG.{a16}.{b16} y")), "x [REDACTED] y");
        // no dot at all, and an empty first part
        assert_eq!(r(&format!("SG.{a16}{b16}")), format!("SG.{a16}{b16}"));
        assert_eq!(r(&format!("SG..{b16}{b16}")), format!("SG..{b16}{b16}"));
    }

    #[test]
    fn positional_passwords_and_round_eleven_prose() {
        assert_eq!(
            r("htpasswd -bc .htpasswd ana Zq8vK2mXp9"),
            "htpasswd -bc .htpasswd ana [REDACTED]"
        );
        assert_eq!(
            r("htpasswd -b .htpasswd ana Zq8vK2mXp9 && echo ok"),
            "htpasswd -b .htpasswd ana [REDACTED] && echo ok"
        );
        assert_eq!(
            r("htpasswd -nb ana Zq8vK2mXp9"),
            "htpasswd -nb ana [REDACTED]"
        );
        assert_eq!(
            r("aws configure set aws_secret_access_key wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            "aws configure set aws_secret_access_key [REDACTED]"
        );
        assert_eq!(
            r("setx DB_PASSWORD Zq8vK2mXp9"),
            "setx DB_PASSWORD [REDACTED]"
        );
        for keep in [
            "htpasswd -c .htpasswd ana",
            "htpasswd -D .htpasswd ana",
            "htpasswd -c .htpasswd ana Zq8vK2mXp9",
            "setx PATH C:\\tools",
            "setx DB_PASSWORD changeme",
            "aws configure set region us-east-1",
            "set password <your-password>",
            "password: <redacted>",
            "password: <hidden>",
            "Bearer token authentication is described in RFC 6750.",
            "Chave PIX: 11999990000",
            "the token key is described in issue 12345",
            "token 6750",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // a real token or code after the same label is still caught
        assert_eq!(r("o token é 482913"), "o token é [REDACTED]");
        assert_eq!(r("password: <hunter2xyz>"), "password: [REDACTED]");
    }

    #[test]
    fn a_value_that_fills_the_window_is_no_identifier() {
        // 255 letters and a capital: camel-case-looking inside the 256-byte window, but nobody writes that identifier
        let a = "a".repeat(255);
        for key in ["password=", "db_pass=", "password: "] {
            assert_eq!(
                r(&format!("{key}{a}Zq8! next")),
                format!("{key}[REDACTED] next"),
                "{key}"
            );
        }
        // while a short identifier is still code
        assert_eq!(r("password=getPassword"), "password=getPassword");
    }

    #[test]
    fn quoted_values_with_brackets_and_inline_code() {
        for (input, want) in [
            ("password = \"Zq8(vK2mXp9aB3\"", "password = \"[REDACTED]\""),
            (
                "DB_PASSWORD='Zq8vK2(mXp9aB3cD4e'",
                "DB_PASSWORD='[REDACTED]'",
            ),
            (
                "SECRET_KEY = ')W7hV(k2mXp9aB3cD4e'",
                "SECRET_KEY = '[REDACTED]'",
            ),
            (
                "api_key = \"Zq8[vK2mXp9aB3cD4e\"",
                "api_key = \"[REDACTED]\"",
            ),
            (
                "token = \"Zq8`vK2mXp9aB3cD4eAAAAAA\"",
                "token = \"[REDACTED]\"",
            ),
            ("password = \"Zq8(vK2)\"", "password = \"[REDACTED]\""),
            (
                "password = \"getX(Zq8vK2mXp9)\"",
                "password = \"[REDACTED]\"",
            ),
            ("password = \"(abcdefgh)\"", "password = \"[REDACTED]\""),
            // inline code in Markdown and HTML: the closing mark is not part of the value
            (
                "`SECRET_KEY=4nEHtjNXmbiAQdNC9v2yUCybF8o5VpxobxnRC`",
                "`SECRET_KEY=[REDACTED]`",
            ),
            ("`password: xHddpq9zVifaYPWha`", "`password: [REDACTED]`"),
            (
                "use `DB_PASSWORD=Zq8vK2mXp9aB3` no .env",
                "use `DB_PASSWORD=[REDACTED]` no .env",
            ),
            (
                "<code>SECRET_KEY=4nEHtjNXmbiAQdNC9v2yUCybF8o5VpxobxnRC</code>",
                "<code>SECRET_KEY=[REDACTED]</code>",
            ),
            (
                "<kbd>password=Zq8vK2mXp9aB3</kbd>",
                "<kbd>password=[REDACTED]</kbd>",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        // a quoted real call, and calls and subscripts without quotes, stay
        for keep in [
            "password = \"getpass.getpass()\"",
            "password = \"os.getenv(DB_PASS)\"",
            "password = getpass.getpass()",
            "token = lexer.next_token()",
            "SECRET_KEY = os.environ[\"SECRET_KEY\"]",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn pem_after_a_keyword_is_redacted_whole() {
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7\nZq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6\n";
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{body}-----END PRIVATE KEY-----\n");
        let escaped = pem.replace('\n', "\\n");
        for (input, want) in [
            // a GCP service-account JSON, newlines escaped as in the file
            (format!("{{\"type\":\"service_account\",\"private_key\": \"{escaped}\",\"client_email\":\"a@b.c\"}}"), "{\"type\":\"service_account\",\"private_key\": \"[REDACTED]\\n\",\"client_email\":\"a@b.c\"}".to_owned()),
            (format!("PRIVATE_KEY=\"{escaped}\""), "PRIVATE_KEY=\"[REDACTED]\\n\"".to_owned()),
            // real newlines inside the value (YAML, a pasted file)
            (format!("private_key: \"{pem}\""), "private_key: \"[REDACTED]\n\"".to_owned()),
            (format!("PRIVATE_KEY=\"{pem}\""), "PRIVATE_KEY=\"[REDACTED]\n\"".to_owned()),
            (format!("key: |\n  {}", pem.replace('\n', "\n  ").trim_end()), "key: |\n  [REDACTED]".to_owned()),
            // `\r\n` escaped, and doubly escaped `\\n`
            (format!("\"private_key\": \"{}\"", pem.replace('\n', "\\r\\n")), "\"private_key\": \"[REDACTED]\\r\\n\"".to_owned()),
            (format!("\"private_key\": \"{}\"", pem.replace('\n', "\\\\n")), "\"private_key\": \"[REDACTED]\\\\n\"".to_owned()),
        ] {
            let got = r(&input);
            assert!(!got.contains("MIIEvQ") && !got.contains("Zq8Lm3"), "{input} -> {got}");
            assert_eq!(got, want, "{input}");
        }
    }

    #[test]
    fn vendor_secrets_round_thirteen() {
        let hex40 = "3f9a8c71b2d44e6f9a0b1c2d3e4f5a6b7c8d9e0f";
        let hex32 = "3f9a8c71b2d44e6f9a0b1c2d3e4f5a6b";
        let b43 = "Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee5Bc0JiAh8Mn";
        let gone = [
            "dckr_pat_Zq8Lm3Nv9xKd72hGf4RtYu1PoWs".to_owned(),
            "ntn_Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee5Bc0JiAh8Mn".to_owned(),
            format!("sbp_{hex40}"),
            format!("pul-{hex40}"),
            "glsa_Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee_3f9a8c71".to_owned(),
            "glc_eyJvIjoiMTIzNDU2Nzg5MCJ9Zq8Lm3Nv9xKd72h".to_owned(),
            "dp.st.prd.Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee5Bc0JiAh8".to_owned(),
            "sk.eyJ1IjoiYW5hIiwiYSI6ImNsMTIzIn0.Zq8Lm3Nv9xKd72hGf4RtYu".to_owned(),
            "sq0atp-Zq8Lm3Nv9xKd72hGf4RtYu".to_owned(),
            "PMAK-3f9a8c71b2d44e6f9a0b1c2d-3f9a8c71b2d44e6f9a0b1c2d3e4f5a6b7c".to_owned(),
            "figd_Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee5Bc0JiAh8".to_owned(),
            format!("{hex32}-us21"),
            format!("secret_{b43}"),
            "MTIzNDU2Nzg5MDEyMzQ1Njc4.GZq8Lm.Zq8Lm3Nv9xKd72hGf4RtYu1PoWs".to_owned(),
        ];
        for input in gone {
            assert_eq!(r(&input), "[REDACTED]", "{input}");
            assert_eq!(
                r(&format!("chave {input} fim")),
                "chave [REDACTED] fim",
                "{input}"
            );
        }
        for (input, want) in [
            (
                "Authorization: SSWS 00Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee5Bc0J",
                "Authorization: SSWS [REDACTED]",
            ),
            (
                "client-key-data: LS0tLS1CRUdJTiBSU0EgUFJJVkFURSBLRVktLS0tLQpNSUlFcGdJQkFBS0NBUUVB",
                "client-key-data: [REDACTED]",
            ),
            (
                "define('AUTH_KEY',         'Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6');",
                "define('AUTH_KEY',         '[REDACTED]');",
            ),
            (
                "define( 'DB_PASSWORD', \"Zq8vK2mXp9\" );",
                "define( 'DB_PASSWORD', \"[REDACTED]\" );",
            ),
            (
                "define('NONCE_SALT', 'Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6');",
                "define('NONCE_SALT', '[REDACTED]');",
            ),
            (
                "Passphrase: correct horse battery staple",
                "Passphrase: [REDACTED]",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        let near_misses = [
            "dckr_pat_short".to_owned(),
            "pul-3f9a8c71b2d44e6f9a0b1c2d3e4f5a6b7c8d9e".to_owned(),
            format!("secret_{}", &b43[..42]),
            format!("secret_{b43}x"),
            format!("{hex32}-us"),
            format!("{hex32}-us123"),
            "MTIzNDU2Nzg5MDEyMzQ1Njc4.GZq8Lm.short".to_owned(),
            "MTIzNDU2Nzg5MDEyMzQ1Njc4Zq8Lm3Nv9xKd72h.GZq8Lm.Zq8Lm3Nv9xKd72hGf4RtYu1PoWs".to_owned(),
            "MTIzNDU2Nzg5MDEyMzQ1Njc4.GZq8Lm.Zq8Lm3Nv9xKd72hGf4RtYu1PoWsQa6Ee5Bc0JiAh8Mn".to_owned(),
            "Authorization: SSWS short".to_owned(),
            "define('AUTH_KEY',         'put your unique phrase here');".to_owned(),
            "define('WP_DEBUG', true);".to_owned(),
            "define('DB_NAME', 'wordpress');".to_owned(),
            "client-certificate-data: LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1JSURERENDQWZTZ0F3SUJBZ0lSQUo=".to_owned(),
            "pk.eyJ1IjoiYW5hIiwiYSI6ImNsMTIzIn0.Zq8Lm3Nv9xKd72hGf4RtYu".to_owned(),
            "Use um gerenciador de senhas como o KeePassXC.".to_owned(),
            "Passphrase: use quatro palavras comuns.".to_owned(),
        ];
        for keep in near_misses {
            assert_eq!(r(&keep), keep, "{keep}");
        }
    }

    #[test]
    fn random_letters_inline_code_and_more_prefixes() {
        for (input, want) in [
            // random letters with capitals together are not a name; strict camel case still is
            ("password: xHddpqzVifaYPWha", "password: [REDACTED]"),
            (
                "database:\n  password: xHddpqzVifaYPWha",
                "database:\n  password: [REDACTED]",
            ),
            ("DB_PASSWORD=Zq8vK2(mXp9aB3cD4e", "DB_PASSWORD=[REDACTED]"),
            ("password=Zq8[vK2mXp9aB3cD4e", "password=[REDACTED]"),
            ("password=(Zq8vK2mXp9aB3", "password=[REDACTED]"),
            (
                "`Senha do banco: tpL9w7p3mh5mqp`",
                "`Senha do banco: [REDACTED]`",
            ),
            (
                "`sshpass -p 'URJsfh0VX7fKJ5' ssh a@b`",
                "`sshpass -p '[REDACTED]' ssh a@b`",
            ),
            (
                "`ATATT3xFfGF0QJQTRxIC_1B7oszDhG121y1NUBZJ2-pJvAMDE1OIrNMMRaxI0`",
                "`[REDACTED]`",
            ),
            ("`NRAK-0QG0M41TWUW9V5E9UXUZEY11WYA`", "`[REDACTED]`"),
            ("`glrt-owiZKdZeQreL7bgjlc4n`", "`[REDACTED]`"),
            (
                "> EAACZ2TrrpTijOBfLAoHr6LRebTudtvmvkHjju8miL6m2fxMztNhbNC2DixWPL04A5ED",
                "> [REDACTED]",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        for keep in [
            "password = getPassword",
            "token_hash = hashlib.sha256(token.encode()).hexdigest()",
            "let secret = std::env::var(\"SECRET\").unwrap();",
            "let password = String::new();",
            "Senha: (preencher)",
            "Password: [hidden]",
            "password = nextPasswordHash",
            "token = getToken();",
            "password: str = Field(min_length=8)",
            "token = jwt.encode(payload, key, algorithm=\"HS256\")",
            "SECRET_KEY = os.environ[\"SECRET_KEY\"]",
            "EAAT is a word",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn only_advice_about_passphrases_is_exempt() {
        for input in [
            "passphrase: a correct horse battery staple",
            "Passphrase: the quick brown fox 4829",
            "senha frase: uma frase muito secreta",
            "passphrase: is this the one",
            "passphrase: com muitas palavras secretas",
            "passphrase: use correct horse battery 4829 staple",
            "passphrase: Zq8vK2mXp9 words",
        ] {
            let got = r(input);
            assert!(got.ends_with("[REDACTED]"), "{input} -> {got}");
            assert!(
                !got.contains("correct")
                    && !got.contains("quick")
                    && !got.contains("muito")
                    && !got.contains("Zq8vK"),
                "{input} -> {got}"
            );
        }
        for keep in [
            "Passphrase: use quatro palavras comuns",
            "Passphrase: escolha uma frase longa",
            "o dia frase: uma frase qualquer de exemplo do dia",
            "mensenha frase: uma frase qualquer de exemplo",
            "passphrase: choose four common words",
            "Passphrase: evite senhas curtas.",
            "passphrase: never reuse a password",
            "passphrase: prefira um gerenciador de senhas",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn a_long_passphrase_is_redacted_to_the_end_of_its_line() {
        let phrase = "correct horse battery staple ".repeat(30);
        assert_eq!(
            r(&format!("passphrase: {phrase}\nnext: line")),
            "passphrase: [REDACTED]\nnext: line"
        );
        // advice with the same label stays, however long
        let advice = format!("Passphrase: use {}", "quatro palavras comuns ".repeat(30));
        assert_eq!(r(&advice), advice);
    }

    #[test]
    fn ordinary_developer_text_is_left_alone() {
        for keep in [
            // arrays, tuples, ranges and notes in brackets
            "let key = [0u8; 32];",
            "let key: &[u8; 16] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];",
            "for key in (0..10) { }",
            "for key in (start..end).step_by(4) { }",
            "assign a function key (F1-F12) to each action",
            "assign a function key (F1–F12) to each action",
            "Key Derivation Function v2 (PBKDF2)][1]",
            "Key agreement ECDH-ES (P-256/P-384/P-521) is supported",
            "Key loading (PEM/DER/PKCS#8/PKCS#12)",
            "the pin is a (v2) release",
            "pin (RISK-005) is open",
            "keys (Ctrl+Z/Cmd+K) in the editor",
            "the token [90] is in the list",
            "a function key [F1] and the key [`Yoke::get()`] work",
            // inline code and code spans
            "then pass it to `opendal::Operator::new`.",
            "the credential type is `SecretValue`.",
            "an `Authorization: Bearer` header",
            "send the `Authorization: Bearer`.",
            "the new file is mode `0600`",
            "the new file is mode 0600",
            "chmod 644 the key file",
            "permissions 0755 on the token directory",
            "pin `web.tag: 1.1.8` in the chart",
            "bind the key `Ctrl+` and the `Alt-` modifiers",
            "<code>Secret.Collection:modified</code> and <code>Secret.Service:collections</code>",
            "see `chown -R`/`chmod` on the `authorized_keys` file",
            "the badge ?token=Lqtmehzxm0)](https://codecov.io/gh/x/y)",
            "pass the `ALLUSERS=1` property",
            "x = getToken2Value(abc)",
            "key in b4_symbol(NUM_KEYS, FIELD)",
            "key in getToken2Value(NUM, FIELD)",
            "the returned `Credential::SasToken` can be supplied",
            "the std::env::var call",
            "if token == Token::Eof { return; }",
            "Secret.Collection:modified and Secret.Service:collections",
            "Secret.Retrievable:attributes",
            "token = Ab1(cd",
            "token=abc1(def2ghijkl3",
            "TOKEN=ABC1(DEF2GHIJKL3",
            "bind key Ctrl+ to save",
            "the key file is mode 0600",
            "the pass file mode 0600",
            "the pin file mode 0644",
            "the key file is mode 644 now",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // the same shapes with a real secret are still caught
        for (input, want) in [
            ("password=Zq8(vK2mXp9aB3", "password=[REDACTED]"),
            ("password=Zq8[vK2mXp9aB3cD4e", "password=[REDACTED]"),
            ("password = \"Zq8(vK2mXp9aB3\"", "password = \"[REDACTED]\""),
            (
                "SECRET_KEY = ')W7hV(k2mXp9aB3cD4e'",
                "SECRET_KEY = '[REDACTED]'",
            ),
            ("`password: xHddpq9zVifaYPWha`", "`password: [REDACTED]`"),
            (
                "<code>SECRET_KEY=4nEHtjNXmbiAQdNC9v2yUCybF8o5Vpx</code>",
                "<code>SECRET_KEY=[REDACTED]</code>",
            ),
            (
                "Authorization: Bearer Zq8vK2mXp9aB3cD4e",
                "Authorization: Bearer [REDACTED]",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
    }

    #[test]
    fn secret_shape_boundaries() {
        let shaped = |n: usize| format!("Zq8{}", "k".repeat(n - 3));
        // 12 to 256 characters, three classes, password characters (brackets included)
        assert!(!secret_shaped(&shaped(11)));
        assert!(secret_shaped(&shaped(12)));
        assert!(secret_shaped(&shaped(21)));
        assert!(secret_shaped(&shaped(100)));
        assert!(secret_shaped(&shaped(256)));
        assert!(!secret_shaped(&shaped(257)));
        // each class is required
        assert!(!secret_shaped("zq8kmxp9abkcd4"), "no capital");
        assert!(!secret_shaped("ZQ8KMXP9ABKCD4"), "no lower case");
        assert!(!secret_shaped("ZqXkmXpPabkcdE"), "no digit");
        // brackets are allowed anywhere, a link, a URL, a backtick, a quote and `<`/`>` are not
        for ok in [
            "[Zq8vK2mXp9aB3]",
            "(Zq8vK2mXp9aB3cD4)",
            "Zq8vK2mXp9aB3cD4[0]",
            "Zq8vK2mXp9aB3cD4()",
            "abc[123]xyz9AB",
        ] {
            assert!(secret_shaped(ok), "{ok}");
        }
        for no in [
            "Zq8vK2mXp9aB3](https://x.io/y",
            "Zq8vK2mXp9aB3](x.io/y",
            "https://Zq8vK2mXp9aB3cD4.io",
            "Zq8vK2mXp9`aB3cD4",
            "Zq8vK2mXp9\"aB3cD4",
            "Zq8vK2mXp9<aB3cD4>",
            "--Zq8vK2mXp9aB3cD4",
            "Zq8vK2 mXp9aB3cD4",
        ] {
            assert!(!secret_shaped(no), "{no}");
        }
    }

    #[test]
    fn backticks_and_numbers_directly() {
        // a code span in an unquoted value, or a backtick that starts it, is code; a lone backtick in its middle is not
        // (the note's reader opens no span with it); one at the end is dropped
        assert!(code_or_path_q("`opendal::Operator::new`", false));
        assert!(code_or_path_q("`Zq8vK2mXp9aB3", false));
        assert!(!code_or_path_q("Zq8`vK2mXp9aB3", false));
        assert!(code_or_path_q("**`#8736`", false));
        assert!(!code_or_path_q("tpL9w7p3mh5mqp`", false));
        assert!(!looks_secret("`Zq8vK2mXp9aB3`"));
        assert!(looks_secret("tpL9w7p3mh5mqp`"));
        assert!(looks_secret("tpL9w7p3mh5mqp"));
        // versions, dates and numbers with separators are not passwords; backup codes are
        for no in [
            "1.1.8",
            "10.0.0.1",
            "04-09-01",
            "2026-11-26",
            "26/11/2026",
            "1,163,685,888",
            "01.05.01",
        ] {
            assert!(!looks_secret(no), "{no}");
        }
        for yes in ["8372-9102", "482913", "4821", "1928-3746-5521"] {
            assert!(looks_secret(yes), "{yes}");
        }
    }

    #[test]
    fn wrapped_and_closed_secrets_are_cut_whole() {
        for (input, want) in [
            ("PASSWORD=[Zq8vK2mXp9aB3]", "PASSWORD=[REDACTED]"),
            ("api_key=(Zq8vK2mXp9aB3cD4)", "api_key=[REDACTED]"),
            ("secret=Zq8vK2mXp9aB3cD4[0]", "secret=[REDACTED]"),
            ("api_key=Zq8vK2mXp9aB3cD4()", "api_key=[REDACTED]"),
            ("token=abc[123]xyz9AB", "token=[REDACTED]"),
            ("token=Zq8vK2[mXp9]aB3cD4", "token=[REDACTED]"),
            ("secret: (Zq8vK2mXp9aB3cD4)", "secret: [REDACTED]"),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        for keep in [
            "let key = [0u8; 32];",
            "for key in (0..10) { }",
            "assign a function key (F1-F12) to each action",
            "Key Derivation Function v2 (PBKDF2)",
            "pass it to `Operator::new(config)`",
            "key (F1-F12) is bound",
            "token = Field(min_length=8)",
            "token: items[0]",
            "token: 'var(--dssn-spacing-16)'",
            "POSTGRES_PASSWORD=\"$(openssl rand -hex 24)\"",
            "global_config.token = K8sTokenGenerator(\"my-service-account\")",
            "send `Authorization: <chave>` and `x-api-key: <nonce>`",
            "send Authorization: ApiKey and Authorization: Bearer)",
            "session:has-terminal-scrollback-sync and pullsecret:argocd/dockerhub-secret",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn flags_sentences_and_xml() {
        for (input, want) in [
            (
                "--client_secret Zq8vK2mXp9aB3",
                "--client_secret [REDACTED]",
            ),
            (
                "run --password hunter2xyz9 now",
                "run --password [REDACTED] now",
            ),
            (
                "--api-key 'Zq8vK2mXp9aB3' --verbose",
                "--api-key '[REDACTED]' --verbose",
            ),
            ("db_password is Zq8vK2mXp9aB3", "db_password is [REDACTED]"),
            (
                "a senha db_password é Zq8vK2mXp9",
                "a senha db_password é [REDACTED]",
            ),
            (
                "<password>Zq8vK2mXp9aB3</password>",
                "<password>[REDACTED]</password>",
            ),
            (
                "<db_password> hunter2xyz9 </db_password>",
                "<db_password> [REDACTED] </db_password>",
            ),
            (
                "<ApiKey>sk-abc123xyz789</ApiKey>",
                "<ApiKey>[REDACTED]</ApiKey>",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        for keep in [
            "--password-stdin",
            "--session-id example-001 --temp-write-sid abc",
            "--initial-cluster-token etcd-cluster-1 --secret-namespace promoter-cluster",
            "pass the --credentials parameter",
            "| 8 | Platform QA (Windows pass done 2026-10-11) | Stability/platforms | 10–20 |",
            "the key Read-only and the Stability/platforms row",
            "--password <your-password>",
            "--client_secret=$SECRET",
            "--secret-name my-secret-name",
            "client_secret is required",
            "db_password is set in the .env file",
            "<password>changeme</password>",
            "<password>${DB_PASSWORD}</password>",
            "<password></password>",
            "<password>Zq8vK2mXp9aB3<br/>",
            "session=abcdefghijklmnopqrstu",
            "<username>admin</username>",
            "<passwordPolicy>strict</passwordPolicy>",
            "<br>text</br>",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn diceware_passphrases_are_secrets_and_names_are_names() {
        for (input, want) in [
            (
                "password=correct-horse-battery-staple",
                "password=[REDACTED]",
            ),
            (
                "passphrase: purple_monkey_dishwasher",
                "passphrase: [REDACTED]",
            ),
            ("senha=cavalo-bateria-grampo-certo", "senha=[REDACTED]"),
            ("DB_PASS=correct-horse-battery-staple", "DB_PASS=[REDACTED]"),
            (
                "user_pass=correct-horse-battery-staple",
                "user_pass=[REDACTED]",
            ),
            ("db_pwd: correct/horse/battery/staple", "db_pwd: [REDACTED]"),
            ("secret=correct-horse-battery-staple", "secret=[REDACTED]"),
            (
                "clientsecret=correct-horse-battery-staple",
                "clientsecret=[REDACTED]",
            ),
            (
                "githubtoken=correct-horse-battery-staple",
                "githubtoken=[REDACTED]",
            ),
            ("app_key=correct-horse-battery-staple", "app_key=[REDACTED]"),
            (
                "API_TOKEN=correct-horse-battery-staple",
                "API_TOKEN=[REDACTED]",
            ),
        ] {
            assert_eq!(r(input), want, "{input}");
        }
        for keep in [
            "service: my-app-backend",
            "namespace=team-payments",
            "image: nginx-proxy",
            "--- PASS: test-name-with-dashes",
            "all pass: my-test-suite",
            "pullsecret:argocd/dockerhub-secret",
            "session:has-terminal-scrollback-sync",
            "--initial-cluster-token etcd-cluster-1",
            "secret_ref: team-payments/db-credentials",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
    }

    #[test]
    fn flag_and_sentence_words_are_each_needed() {
        // the last word of a flag name decides: `--token` is a secret flag, `--token-file` is not
        assert_eq!(
            r("run --token Zq8vK2mXp9aB3 now"),
            "run --token [REDACTED] now"
        );
        assert_eq!(r("--TOKEN Zq8vK2mXp9aB3"), "--TOKEN [REDACTED]");
        // a compound name that no sentence rule reads: only the flag rule can catch it
        assert_eq!(
            r("run --github-token Zq8vK2mXp9aB3 now"),
            "run --github-token [REDACTED] now"
        );
        assert_eq!(
            r("run --token-file Zq8vK2mXp9aB3 now"),
            "run --token-file Zq8vK2mXp9aB3 now"
        );
        // `was`, like `is` and `é`, joins a compound secret name to its value
        assert_eq!(
            r("the db_password was Zq8vK2mXp9aB3"),
            "the db_password was [REDACTED]"
        );
        assert_eq!(
            r("db_password is Zq8vK2mXp9aB3"),
            "db_password is [REDACTED]"
        );
        assert_eq!(r("db_password é Zq8vK2mXp9aB3"), "db_password é [REDACTED]");
        assert_eq!(
            r("db_password has Zq8vK2mXp9aB3"),
            "db_password has Zq8vK2mXp9aB3"
        );
    }

    #[test]
    fn references_and_markers_are_not_secrets() {
        for keep in [
            "--client-secret env:CLIENT_SECRET",
            "--password env:DB_PASSWORD",
            "<secret>REPLACE_ME</secret>",
            "<password>CHANGEME</password>",
            "<password>replace-me</password>",
            "<apikey>TODO</apikey>",
            "<secret>PLACEHOLDER</secret>",
            "<secret>REPLACEME</secret>",
            "<secret>example</secret>",
            "<token>FIXME</token>",
        ] {
            assert_eq!(r(keep), keep, "{keep}");
        }
        // a variable name after `env:` is a reference; anything else there is a value
        assert_eq!(
            r("--client-secret env:Zq8vK2mXp9aB3!"),
            "--client-secret [REDACTED]"
        );
        assert_eq!(
            r("<secret>Zq8vK2mXp9aB3</secret>"),
            "<secret>[REDACTED]</secret>"
        );
    }

    #[test]
    fn never_panics_on_hostile_text() {
        let alphabet = [
            "sk-",
            "eyJ",
            "-----BEGIN",
            "token=",
            "é",
            "\u{1F600}",
            "Bearer ",
            "AKIA",
            "\"",
            " ",
            "a",
            "9",
            ".",
            "password:",
            "ghp_",
        ];
        let mut seed = 12345u64;
        for _ in 0..3000 {
            let mut s = String::new();
            for _ in 0..(seed % 20) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                s.push_str(alphabet[(seed % alphabet.len() as u64) as usize]);
            }
            let _ = redact_secrets(&s);
            let _ = detect(&s);
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
        }
    }

    #[test]
    fn detectors() {
        // invented values; the CPF and CNPJ have valid check digits
        assert_eq!(
            detect("CPF 529.982.247-25").sensitivity,
            Sensitivity::Sensitive
        );
        assert_eq!(detect("CPF 529.982.247-24").findings, Vec::<&str>::new());
        assert_eq!(
            detect("CNPJ 11.222.333/0001-81").sensitivity,
            Sensitivity::Sensitive
        );
        assert_eq!(detect("cartão 4111 1111 1111 1111").findings, vec!["card"]);
        assert_eq!(
            detect("fale com ana@exemplo.com.br").findings,
            vec!["email"]
        );
        assert_eq!(detect("ligue (81) 99999-0000").findings, vec!["phone"]);
        assert_eq!(
            detect("Mora em Recife desde 2025").sensitivity,
            Sensitivity::Personal
        );
        assert_eq!(
            detect("Prazo final em 2026-12-12.").sensitivity,
            Sensitivity::Common
        );
        assert_eq!(detect("orçamento 48000").sensitivity, Sensitivity::Common);
    }

    /// A number beside another in the same run of digits and signs is found by its own shape (the run as a whole is
    /// longer than any of them): a CPF beside a date, a phone, another CPF or inside a long run, and a CNPJ, a card and
    /// a phone beside a date or another number.
    #[test]
    fn a_number_beside_another_is_still_found() {
        for (s, what) in [
            ("Ana, nascida em 28/11/1990 529.982.247-25", "cpf"),
            ("Ana 2026-11-28 52998224725", "cpf"),
            ("CPF 529.982.247-25 (81) 99999-0000", "cpf"),
            ("CPF 529.982.247-25 (81) 99999-0000", "phone"),
            ("CPFs 123.456.789-00 111.444.777-35", "cpf"),
            ("CPFs 12345678900 52998224725", "cpf"),
            ("ref 12 34 56 529.982.247-25 78 90 12 34 56", "cpf"),
            (
                "ref 1 2 3 4 5 6 7 8 9 0 52998224725 1 2 3 4 5 6 7 8 9",
                "cpf",
            ),
            ("CNPJ 28/11/2026 11.222.333/0001-81", "cnpj"),
            ("pago em 28/11/2026 4111 1111 1111 1111", "card"),
            ("(81) 99999-0000 4111-1111-1111-1111", "card"),
            ("pago 2026-11-28 4111111111111111", "card"),
            ("pago em 28/11/2026 3782 822463 10005", "card"),
            ("pago em 28/11/2026 3782-822463-10005", "card"),
            ("em 28/11/2026 (81) 99999-0000", "phone"),
            ("em 2026-11-28 +55 81 99999-0000", "phone"),
            ("em 2026-11-28 +55 (81) 99999-0000", "phone"),
            ("em 2026-11-28 81 99999-0000", "phone"),
            // (each in the other shapes it is written in: a CPF with only its check digits apart, a CNPJ with only its
            // branch and check digits, a card with dots)
            ("Ana, nascida em 28/11/1990 529982247-25", "cpf"),
            ("CPF 529982247-25 (81) 99999-0000", "cpf"),
            ("CNPJ 28/11/2026 11222333/0001-81", "cnpj"),
            ("CNPJ 28/11/2026 112223330001-81", "cnpj"),
            ("pago em 28/11/2026 4111.1111.1111.1111", "card"),
        ] {
            let d = detect(s);
            assert!(
                d.findings.contains(&what),
                "{what} in {s:?}: {:?}",
                d.findings
            );
        }
        // a wrong check digit beside a date is still nothing, and an NF-e access key (eleven groups of four, a bill's
        // and not a card's) is no card
        for wrong in [
            "em 28/11/2026 529.982.247-24",
            "em 28/11/2026 529982247-24",
            "em 28/11/2026 11222333/0001-82",
            "em 28/11/2026 112223330001-82",
            "em 28/11/2026 4111.1111.1111.1112",
        ] {
            assert_eq!(detect(wrong).findings, Vec::<&str>::new(), "{wrong}");
        }
        assert!(
            !detect("Chave de acesso: 3524 1112 3456 7800 0190 5500 1000 0012 3410 0001 2345")
                .findings
                .contains(&"card")
        );
    }

    #[test]
    fn a_notes_inline_field_or_link_with_a_secret_is_a_secret() {
        for (line, secret) in [
            ("senha:: tucanoroxo99", "tucanoroxo99"),
            ("- senha_wifi:: [[jabutiamarelo55]]", "jabutiamarelo55"),
            ("token::  Ab12cd34Ef", "Ab12cd34Ef"),
            ("minha senha é [[jabutiamarelo55]]", "jabutiamarelo55"),
        ] {
            let (out, n) = clean_for_storage(line);
            assert!(n > 0 && !out.contains(secret), "{line}: {out}");
        }
        // a path is still a path, and a field of another key is kept
        for keep in [
            "the std::env::var call",
            "std::env::var",
            "a::b::c",
            "Token::Eof",
            "autor:: Ana Lins",
            "autor::Ana Lins",
            "senha::x",
            "[x::y]",
            // (code, which the note's reader masks: no field in it)
            "the `Credential::SasToken` variant",
            "```\nlet t = Credential::SasToken;\nCredential::SasToken\n```",
            "~~~rust\nCredential::SasToken\n~~~",
        ] {
            assert_eq!(clean_for_storage(keep).0, keep, "{keep}");
        }
        // outside code, `Credential::SasToken` at the start of a line is a field for the note's reader (`Credential`,
        // `the Credential`), so its value is judged as one; the developer text that wrote it so loses the word
        for line in [
            "the Credential::SasToken variant",
            "Credential::SasToken",
            "```\nx\n```\nCredential::SasToken",
        ] {
            assert!(!clean_for_storage(line).0.contains("SasToken"), "{line}");
        }
    }

    /// An inline field with no blank after its `::` is read as the note's reader reads it (`know-vault`
    /// `body::scan_fields`): at the start of its line or item, after `[` or `(`, in a table cell; its key, of many
    /// words, as one name; a bracketed one ends at its closer.
    #[test]
    fn an_inline_field_with_no_blank_is_read_as_the_notes_reader_reads_it() {
        for (line, secret, kept) in [
            ("senha::tucanoroxo99", "tucanoroxo99", ""),
            ("  - senha::tucanoroxo99", "tucanoroxo99", "  - senha::"),
            ("1. senha::tucanoroxo99", "tucanoroxo99", "1. senha::"),
            ("texto [senha::tucanoroxo99] fim", "tucanoroxo99", "] fim"),
            (
                "veja (api_key::araraazul77xyz).",
                "araraazul77xyz",
                "veja (api_key::",
            ),
            ("[[senha::tucanoroxo99]]", "tucanoroxo99", "]]"),
            (
                "- chave da api::jabutiamarelo55",
                "jabutiamarelo55",
                "- chave da api::",
            ),
            (
                "minha senha::jabutiamarelo55",
                "jabutiamarelo55",
                "minha senha::",
            ),
            (
                "senha do cartão::lagartoverde42",
                "lagartoverde42",
                "cartão::",
            ),
            (
                "| senha::pinguimverde77 | outro |",
                "pinguimverde77",
                "| outro |",
            ),
            ("senha:::tucanoroxo99", "tucanoroxo99", "senha:::"),
            ("- [ ] senha::tucanoroxo99", "tucanoroxo99", "- [ ] senha::"),
            ("> senha::tucanoroxo99", "tucanoroxo99", "> senha::"),
        ] {
            let (out, n) = clean_for_storage(line);
            assert!(
                n > 0 && !out.contains(secret) && out.contains(kept),
                "{line}: {out}"
            );
            assert_eq!(
                clean_for_storage(secret).1,
                0,
                "control: alone `{secret}` is no secret"
            );
        }
        // not where the reader takes a field (the `::` is not the line's first, nor after an opener): still a secret's
        // name joined to its value, which is never kept (`joined_secrets`)
        for (line, kept) in [
            ("a::b senha::tucanoroxo99x", "a::b senha::"),
            ("x.senha::tucanoroxo99", "x.senha::"),
        ] {
            let (out, n) = clean_for_storage(line);
            assert!(
                n > 0 && !out.contains("tucanoroxo99") && out.starts_with(kept),
                "{line}: {out}"
            );
        }
        // a bracketed field ends at its closer, as the reader reads it: what follows is the note's text, not the value
        for (line, secret, kept) in [
            (
                "Texto [senha::tucanoroxo99]depois da nota",
                "tucanoroxo99",
                "]depois da nota",
            ),
            (
                "Texto (minha senha::tucanoroxo99)depois",
                "tucanoroxo99",
                ")depois",
            ),
            (
                "[senha frase::cavalo correto bateria]e o resto",
                "bateria",
                "]e o resto",
            ),
            // (the value judged is what is inside: read past its closer, it would look like a path and be kept)
            (
                "Texto [senha::tucanoroxo99]/home/ana/notas.txt",
                "tucanoroxo99",
                "]/home/ana/notas.txt",
            ),
        ] {
            let (out, n) = clean_for_storage(line);
            assert!(
                n > 0 && !out.contains(secret) && out.contains(kept),
                "{line}: {out}"
            );
        }
        assert_eq!(field_name("senha do cartão"), "senha_do_cartao");
        assert_eq!(field_name("api-key.x"), "api-key.x");
    }

    /// A property's key of many words is one name, as the note's reader keeps it (`senha do banco: …`).
    /// Finding 22: the detector passes over as code only what the note's reader takes for code that a fence or a code
    /// span closed (`markdown`, the reader's own code), in every way the reader may have read the text (a note, after
    /// its byte order mark or its properties, a block cut out of one); a field the reader takes is never passed over.
    #[test]
    fn the_detector_reads_code_as_the_notes_reader_does() {
        for t in [
            // a `~~~~` block is closed by `~~~~`, never by a ``` inside it
            "~~~~\n```rust\nfn main() {}\n~~~~\nsenha::tucanoroxo99\n```",
            // a fence with text after it closes nothing; one with a backtick after it opens nothing
            "```\nlet a = 1;\n``` e mais texto\n```\nsenha::tucanoroxo99",
            "```a`b\nsenha::tucanoroxo99\n```",
            // a block never closed runs to the end of the note: not passed over
            "```\nsenha::tucanoroxo99",
            "texto\n~~~\n[token::tucanoroxo99]\n",
            // a code span closes with a run of the same length; a lone backtick opens none
            "``a`b`` [senha::tucanoroxo99]",
            "``a`b`` senha::tucanoroxo99",
            "Uma crase ` solta e [senha::tucanoroxo99]",
            // what the reader masks before a key is no part of it
            "<b>x</b>senha::tucanoroxo99",
            "%%nota%%senha::tucanoroxo99",
            "$x$senha::tucanoroxo99",
            // a note read after its byte order mark, and after its properties
            "\u{feff}```\n~~~\n```\nsenha::tucanoroxo99\n~~~",
            "---\nx: |\n  ```\n---\nsenha::tucanoroxo99\n```",
            // a block of a note that begins where a comment or a math block begun before it closes, or after a line
            // of text (its indented first line is no code then)
            "a `b %% [senha::tucanoroxo99] `c`",
            "a `b $$ [senha::tucanoroxo99] `c`",
            "    $$ x\n`b [senha::tucanoroxo99]`",
            // a closer the reader masks is none; a value in a code span is the field's value
            "[senha::ab$]$tucanoroxo99]",
            "[senha::`tucanoroxo99`]",
            "senha:: `tucanoroxo99`",
            // a word that ends an element other than code is text; a lone backtick in a value is no code
            "<b>senha: tucanoroxo</b>",
            "minha senha é Zq8`tucanoroxo99",
            "minha senha é Zq8\\`tucano`roxo99",
            "senha: tucanoroxo</code>",
        ] {
            let out = clean_for_storage(t).0;
            assert!(!out.contains("tucanoroxo"), "{t:?}: {out:?}");
        }
        // code the reader closed stays as written
        for keep in [
            "```\nlet t = Credential::SasToken;\nCredential::SasToken\n```",
            "~~~~\n```\nCredential::SasToken\n```\n~~~~",
            "Use `Some(Token::Ident)` aqui",
            "<code>Secret.Collection:modified</code>",
            "---\na: 1\n---\n```\nCredential::SasToken\n```",
        ] {
            assert_eq!(clean_for_storage(keep).0, keep, "{keep:?}");
        }
    }

    /// Only a line's first `::` can start its field (a later one has the first in its key): the others are passed over
    /// at once, never read back to the line's start. Else a long key and many `::` after it take quadratic time.
    #[test]
    fn a_line_of_many_fields_is_read_once() {
        let line = format!("{}{}", "a".repeat(200_000), "::b".repeat(100_000));
        let t = std::time::Instant::now();
        let _ = key_value_secrets(&line);
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            t.elapsed()
        );
    }

    #[test]
    fn a_property_is_judged_with_its_whole_key() {
        let (line, n) = clean_field_line("senha do banco", "\"corujaparda31\"");
        assert!(
            n > 0 && !line.contains("corujaparda31") && line.starts_with("senha do banco: "),
            "{line}"
        );
        assert_eq!(
            clean_field_line("autor da nota", "\"corujaparda31\""),
            ("autor da nota: \"corujaparda31\"".to_string(), 0)
        );
        let (line, n) = clean_field_line("senha", "\"corujaparda31\"");
        assert!(n > 0 && !line.contains("corujaparda31"), "{line}");
    }

    /// The separators of the class [`gap_after`] reads: every sign of ASCII, the Unicode ones that join (arrows,
    /// dashes, bullets, the middle dot, full-width forms), each alone, doubled, after a blank and between blanks; and a
    /// tab and a line break after a mark.
    fn generated_separators() -> Vec<String> {
        let mut signs: Vec<char> = (0x21u8..0x7f)
            .map(char::from)
            .filter(|c| !c.is_ascii_alphanumeric())
            .collect();
        signs.extend("·•→⇒⟶–—：＝－｜﹕﹦‐―・".chars());
        let mut out = vec!["\t".to_string(), ":\n".to_string(), " :\n".to_string()];
        for c in signs {
            // (`$`/`${` before a value make it a variable's name, `>` right after a name makes the name an element:
            // `<password>`; both are their own rule, with their own test below)
            if c == '$' || c == '>' {
                continue;
            }
            for f in ["{c}", "{c}{c}", " {c}", "{c} ", " {c} "] {
                // (`_` glued on both sides is a letter of the name, snake_case: `api_key_header`, `secret_Zq8…` stay,
                // `vendor_secrets_round_thirteen`)
                if c == '_' && !f.contains(' ') {
                    continue;
                }
                out.push(f.replace("{c}", &c.to_string()));
            }
        }
        out
    }

    /// What wraps a name, a value, or both: code spans, emphasis, a highlight, strike, HTML tags, quotes, brackets.
    const WRAPS: &[(&str, &str)] = &[
        ("", ""),
        ("`", "`"),
        ("``", "``"),
        ("*", "*"),
        ("**", "**"),
        ("_", "_"),
        ("__", "__"),
        ("~~", "~~"),
        ("==", "=="),
        ("<code>", "</code>"),
        ("<b>", "</b>"),
        ("<strong>", "</strong>"),
        ("<em>", "</em>"),
        ("<kbd>", "</kbd>"),
        ("\"", "\""),
        ("'", "'"),
        ("(", ")"),
        ("[", "]"),
        ("{", "}"),
    ];

    /// A secret-like name joined to its value by ANY run of signs, punctuation, brackets, quotes and markup, as a
    /// generated product: every separator ([`generated_separators`]) × every wrapping of the name alone, of the value
    /// alone and of both ([`WRAPS`]), and each of those inside the places a note puts code (fences, a quote, a list item,
    /// `<pre>`, an indented block, a sentence). The value never stays. Words that are no secret do.
    #[test]
    fn a_secret_by_any_separator_inside_any_wrapping_is_taken_out() {
        let v = "Zq8vR2mLx9TkP4wN";
        let keys = [
            "password", "senha", "api_key", "PASSWORD", "db_pass", "token",
        ];
        let seps = generated_separators();
        let mut missed = Vec::new();
        let mut tried = 0;
        let mut check = |s: String| {
            tried += 1;
            if redact_secrets(&s).is_none_or(|(t, _)| t.contains(v)) {
                missed.push(s);
            }
        };
        for (n, sep) in seps.iter().enumerate() {
            for (i, (ka, kz)) in WRAPS.iter().enumerate() {
                for (va, vz) in WRAPS {
                    let k = keys[(n + i) % keys.len()];
                    check(format!("{ka}{k}{kz}{sep}{va}{v}{vz}"));
                }
            }
        }
        let contexts = [
            ("", ""),
            ("```\n", "\n```"),
            ("```txt\n", "\n```"),
            ("~~~\n", "\n~~~"),
            ("```\n", ""),
            ("<pre>", "</pre>"),
            ("\n    ", "\n"),
            ("> ", ""),
            ("- ", ""),
            ("- [ ] ", ""),
            ("texto ", " mais"),
            ("| a | ", " |"),
        ];
        for sep in &seps {
            for (a, z) in contexts {
                for (w, x) in [("", ""), ("`", "`"), ("<code>", "</code>"), ("**", "**")] {
                    check(format!("{a}{w}senha{x}{sep}{v}{z}"));
                    check(format!("{a}{w}password{sep}{v}{x}{z}"));
                }
            }
        }
        assert!(tried > 20_000, "{tried}");
        // (a `$` before the value: only a real variable reference stays, never a secret that starts with `$`)
        for (t, v) in [
            ("senha=$hunter2xyz", "hunter2xyz"),
            ("senha::$hunter2xyz", "hunter2xyz"),
            ("`senha`: $hunter2xyz", "hunter2xyz"),
            ("senha=$Zq8vR2mLx9TkP4wN", "Zq8vR2mLx9TkP4wN"),
            ("password: ${Zq8vR2mLx9TkP4wN", "Zq8vR2mLx9TkP4wN"),
            ("senha=${Zq8vR2mLx9TkP4wN", "Zq8vR2mLx9TkP4wN"),
            ("senha::${PW:-Zq8vR2mLx9TkP4wN}", "Zq8vR2mLx9TkP4wN"),
            ("password=Zq8${vR2mLx9TkP4wN", "vR2mLx9TkP4wN"),
        ] {
            assert!(
                redact_secrets(t).is_some_and(|(r, _)| !r.contains(v)),
                "{t}: {:?}",
                redact_secrets(t)
            );
        }
        for t in [
            "senha=$SENHA_DO_BANCO",
            "senha::$SENHA_DO_BANCO",
            "`senha`: ${DB_PASSWORD}",
            "senha=${SENHA}",
            "senha::${PW:-changeme}",
            "senha::${PW:-}",
        ] {
            assert_eq!(redact_secrets(t), None, "{t}");
        }
        // (the critic's own, word for word)
        for (s, v) in [
            ("senha;tucanoroxo99", "tucanoroxo99"),
            ("senha,tucanoroxo99", "tucanoroxo99"),
            ("senha/tucanoroxo99", "tucanoroxo99"),
            ("senha\\tucanoroxo99", "tucanoroxo99"),
            ("senha·tucanoroxo99", "tucanoroxo99"),
            ("senha•tucanoroxo99", "tucanoroxo99"),
            ("password;Xk9mP2vQw", "Xk9mP2vQw"),
            ("password/Xk9mP2vQw", "Xk9mP2vQw"),
            ("password,Xk9mP2vQw", "Xk9mP2vQw"),
            ("senha (tucanoroxo99)", "tucanoroxo99"),
            ("senha [tucanoroxo99]", "tucanoroxo99"),
            ("`senha`: tucanoroxo99", "tucanoroxo99"),
            ("`senha`:tucanoroxo99", "tucanoroxo99"),
            ("`senha`::tucanoroxo99", "tucanoroxo99"),
            ("`senha`=tucanoroxo99", "tucanoroxo99"),
            ("`password`: tucanoroxo99", "tucanoroxo99"),
            ("`senha`: `tucanoroxo99`", "tucanoroxo99"),
            ("<code>senha</code>: tucanoroxo99", "tucanoroxo99"),
            (
                "<code>senha</code>::<code>tucanoroxo99</code>",
                "tucanoroxo99",
            ),
            ("```\n`senha`: tucanoroxo99\n```", "tucanoroxo99"),
            ("*senha*::tucanoroxo99", "tucanoroxo99"),
            ("ｓｅｎｈａ::tucanoroxo99", "tucanoroxo99"),
            ("s\u{0435}nha::tucanoroxo99", "tucanoroxo99"),
            ("se\u{200B}nha::tucanoroxo99", "tucanoroxo99"),
        ] {
            assert!(
                redact_secrets(s).is_some_and(|(t, _)| !t.contains(v)),
                "{s}"
            );
        }
        assert!(
            missed.is_empty(),
            "{} of {tried} let through: {:#?}",
            missed.len(),
            &missed[..missed.len().min(40)]
        );
        for plain in [
            "senha: trocar amanhã",
            "password -> reset",
            "a senha | o token",
            "`password: ${PASSWORD}`",
            "PASSWORD=${PW:-changeme}",
            "senha=$SENHA_DO_BANCO",
            "senha：<sua senha>",
            "token - renovado",
            "pin (RISK-005) is open",
            "the `Credential::SasToken` variant",
            // (a name and a word after a blank only: no separator, judged by the passes that read sentences)
            "secret santa 2026",
            "Password Manager v8 instalado",
            "o token 2026 expirou",
        ] {
            assert_eq!(redact_secrets(plain), None, "{plain}");
        }
    }

    /// A secret's name written otherwise than it is seen (full-width, a look-alike letter of another script, an
    /// invisible character inside it) is the name, by every separator: the value goes, and only the value.
    #[test]
    fn a_disguised_secret_name_is_the_name() {
        let v = "Zq8vR2mLx9TkP4wN";
        let disguises: [fn(&str) -> String; 4] = [
            |k| {
                k.chars()
                    .map(|c| char::from_u32(c as u32 + 0xFEE0).unwrap_or(c))
                    .collect()
            },
            |k| {
                k.replacen('e', "\u{0435}", 1)
                    .replacen('a', "\u{0430}", 1)
                    .replacen('o', "\u{043E}", 1)
            },
            |k| format!("{}\u{200B}{}", &k[..2], &k[2..]),
            |k| format!("{}\u{00AD}{}\u{2060}", &k[..1], &k[1..]),
        ];
        let mut missed = Vec::new();
        for k in ["senha", "password", "token", "api_key"] {
            for d in disguises {
                let name = d(k);
                assert_ne!(name, k);
                for sep in [":", ": ", "=", " = ", "::", "：", " -> ", "\t", " (", "|"] {
                    let s = format!("{name}{sep}{v}");
                    match redact_secrets(&s) {
                        Some((t, _)) if !t.contains(v) && t.starts_with(&name) => {}
                        _ => missed.push(s),
                    }
                }
            }
        }
        assert!(missed.is_empty(), "{missed:#?}");
        // (a word of another script that is not a name stays)
        assert_eq!(redact_secrets("пароль сменён вчера"), None);
    }

    /// An opener with no closer (a fence, a code span, a comment, a tag, a reference, a quote) before a secret never
    /// makes the cleaner skip it: what an unclosed exemption would cover is judged as any text.
    #[test]
    fn an_unclosed_opener_never_hides_a_secret() {
        let openers = [
            "```",
            "```rust",
            "~~~",
            "`",
            "``",
            "<!--",
            "%%",
            "<code>",
            "<pre>",
            "<",
            "${",
            "{{",
            "$(",
            "\"",
            "'",
            "(",
            "[",
            "<script>",
            "-----BEGIN NOTE",
            "$$",
            "    ",
        ];
        let secrets = [
            ("password=Zq8vR2mLx9TkP4wN", "Zq8vR2mLx9TkP4wN"),
            ("senha: Zq8vR2mLx9TkP4wN", "Zq8vR2mLx9TkP4wN"),
            (
                "token ghp_Zq8vR2mLx9TkP4wNZq8vR2mLx9TkP4wNab",
                "ghp_Zq8vR2mLx9TkP4wN",
            ),
            ("CPF 529.982.247-25", "529.982.247-25"),
        ];
        let mut missed = Vec::new();
        for o in openers {
            for (t, v) in secrets {
                for text in [
                    format!("note {o}\n{t}"),
                    format!("note {o} x\n\n{t}\nmore"),
                    format!("{o}{o} y\n{t}"),
                ] {
                    let (clean, _) = clean_for_storage(&text);
                    let found = v.starts_with("529") && detect(&text).findings.contains(&"cpf");
                    if clean.contains(v) && !found {
                        missed.push(text);
                    }
                }
            }
        }
        assert!(missed.is_empty(), "{} kept: {missed:#?}", missed.len());
    }

    /// A CPF or a CNPJ as typed, as a generated product: at each place between its groups any separator a number is
    /// typed with (`.`, a blank, `-`, `/`, `,`, an en dash, a no-break blank, `_`), mixed; with digits, a date or a phone
    /// before or after it in the same run. Found by its check digits every time; one wrong digit, never.
    #[test]
    fn a_cpf_or_cnpj_typed_with_any_separators_is_found() {
        let seps = [".", " ", "-", "/", ",", "–", "\u{a0}", "_"];
        // every way to put one of `seps` at each of `n` places
        let product = |n: usize, seps: &[&str]| {
            let mut out: Vec<Vec<String>> = vec![Vec::new()];
            for _ in 0..n {
                out = out
                    .into_iter()
                    .flat_map(|v| {
                        seps.iter().map(move |x| {
                            let mut w = v.clone();
                            w.push(x.to_string());
                            w
                        })
                    })
                    .collect();
            }
            out
        };
        let join = |groups: &[&str], places: &[String], a: &str, z: &str| {
            let mut t = a.to_string();
            for (k, g) in groups.iter().enumerate() {
                t += g;
                if let Some(x) = places.get(k) {
                    t += x;
                }
            }
            t + z
        };
        let (mut missed, mut wrong, mut tried) = (Vec::new(), Vec::new(), 0);
        let mut check =
            |good: &[&str], bad: &[&str], name: &str, places: &[String], a: &str, z: &str| {
                tried += 1;
                let s = join(good, places, a, z);
                if !detect(&s).findings.contains(&name) {
                    missed.push(s);
                }
                let s = join(bad, places, a, z);
                if detect(&s).findings.contains(&name) {
                    wrong.push(s);
                }
            };
        let before = [
            "",
            "1 ",
            "data 2026-01-01 ",
            "11 98765-4321 ",
            "CPF ",
            "9",
            "nº ",
        ];
        let after = ["", " 12", "9", " em 2026-01-01", "."];
        for places in product(3, &seps) {
            for a in before {
                for z in after {
                    check(
                        &["529", "982", "247", "25"],
                        &["529", "982", "247", "26"],
                        "cpf",
                        &places,
                        a,
                        z,
                    );
                }
            }
        }
        for places in product(4, &seps[..6]) {
            for (a, z) in [("", ""), ("1 ", " 12"), ("data 2026-01-01 ", ""), ("", "9")] {
                check(
                    &["11", "444", "777", "0001", "61"],
                    &["11", "444", "777", "0001", "62"],
                    "cnpj",
                    &places,
                    a,
                    z,
                );
            }
        }
        // (full-width digits, as NFKC reads them)
        let dots = [".".to_string(), ".".to_string(), "-".to_string()];
        check(
            &["５２９", "９８２", "２４７", "２５"],
            &["５２９", "９８２", "２４７", "２６"],
            "cpf",
            &dots,
            "",
            "",
        );
        assert!(tried > 20_000, "{tried}");
        assert!(
            missed.is_empty(),
            "{} of {tried} missed: {:#?}",
            missed.len(),
            &missed[..missed.len().min(30)]
        );
        assert!(
            wrong.is_empty(),
            "a wrong check digit found: {:#?}",
            &wrong[..wrong.len().min(30)]
        );
    }

    /// A CPF or a CNPJ valid by its check digits is found with digits right before or after it in the same group, or
    /// around any of its shapes, as long as the group is not a key's length; a wrong check digit is still nothing.
    #[test]
    fn a_cpf_or_cnpj_inside_a_longer_run_of_digits_is_found() {
        let cpf = "52998224725";
        let cnpj = "11222333000181";
        let shapes_cpf = |d: &str| {
            vec![
                d.to_string(),
                format!("{}.{}.{}-{}", &d[..3], &d[3..6], &d[6..9], &d[9..]),
                format!("{}-{}", &d[..9], &d[9..]),
                format!("{}.{}.{}", &d[..3], &d[3..6], &d[6..]),
                format!("{} {} {} {}", &d[..3], &d[3..6], &d[6..9], &d[9..]),
                format!("{}.{}.{}.{}", &d[..3], &d[3..6], &d[6..9], &d[9..]),
                format!("{}-{}-{}-{}", &d[..3], &d[3..6], &d[6..9], &d[9..]),
                format!("{}.{}.{}/{}", &d[..3], &d[3..6], &d[6..9], &d[9..]),
            ]
        };
        let shapes_cnpj = |d: &str| {
            vec![
                d.to_string(),
                format!(
                    "{}.{}.{}/{}-{}",
                    &d[..2],
                    &d[2..5],
                    &d[5..8],
                    &d[8..12],
                    &d[12..]
                ),
                format!("{}/{}-{}", &d[..8], &d[8..12], &d[12..]),
                format!("{}-{}", &d[..12], &d[12..]),
                format!("{}.{}.{}/{}", &d[..2], &d[2..5], &d[5..8], &d[8..]),
                format!(
                    "{} {} {} {} {}",
                    &d[..2],
                    &d[2..5],
                    &d[5..8],
                    &d[8..12],
                    &d[12..]
                ),
                format!(
                    "{}.{}.{}.{}-{}",
                    &d[..2],
                    &d[2..5],
                    &d[5..8],
                    &d[8..12],
                    &d[12..]
                ),
                format!(
                    "{}.{}.{}/{}.{}",
                    &d[..2],
                    &d[2..5],
                    &d[5..8],
                    &d[8..12],
                    &d[12..]
                ),
            ]
        };
        let mut missed = Vec::new();
        for (name, shapes) in [("cpf", shapes_cpf(cpf)), ("cnpj", shapes_cnpj(cnpj))] {
            for shape in shapes {
                for (before, after) in [
                    ("", ""),
                    ("1", ""),
                    ("", "9"),
                    ("12", "34"),
                    ("9", ""),
                    ("", "123"),
                    ("4567", ""),
                ] {
                    for (a, z) in [
                        ("", ""),
                        ("CPF ", " ok"),
                        ("id", "x"),
                        ("em 28/11/2026 ", ""),
                    ] {
                        let s = format!("{a}{before}{shape}{after}{z}");
                        if !detect(&s).findings.contains(&name) {
                            missed.push(s);
                        }
                    }
                }
            }
        }
        // two of them typed together
        for s in [
            format!("{cpf}{cpf}"),
            format!("{cpf}{cnpj}"),
            format!("{cnpj}{cnpj}"),
        ] {
            if detect(&s).findings.is_empty() {
                missed.push(s);
            }
        }
        assert!(
            missed.is_empty(),
            "{} let through: {missed:#?}",
            missed.len()
        );
        // (a wrong check digit, alone or in its shapes, is nothing; a run of a key's length is not read inside)
        for wrong in shapes_cpf("52998224724") {
            assert!(!detect(&wrong).findings.contains(&"cpf"), "{wrong}");
        }
        for wrong in shapes_cnpj("11222333000182") {
            assert!(!detect(&wrong).findings.contains(&"cnpj"), "{wrong}");
        }
        let key = format!("{}{cpf}{}", "0".repeat(20), "0".repeat(20));
        assert!(!detect(&key).findings.contains(&"cpf"), "{key}");
    }

    /// Every separator of its class, not a list: every Unicode blank but a line break, every dash (`Pd`), the dots
    /// and slashes of other scripts, between the groups of a CPF and of a CNPJ, alone or in a longer run. Found every
    /// time; one wrong check digit, never.
    #[test]
    fn a_cpf_or_cnpj_with_any_unicode_blank_dash_or_dot_is_found() {
        let mut seps: Vec<char> = (0..=0x10FFFFu32)
            .filter_map(char::from_u32)
            .filter(|c| {
                c.is_whitespace()
                    && !matches!(
                        c,
                        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
                    )
            })
            .collect();
        seps.extend(DASHES);
        seps.extend(DOTS);
        seps.extend(['\u{ff0f}', '\u{2044}', '\u{2215}']);
        for must in [
            '\u{3000}',
            '\u{fe63}',
            '\u{2e3a}',
            '\u{10d6e}',
            '\u{1680}',
            '\u{205f}',
            '\u{30fb}',
            '\u{b7}',
        ] {
            assert!(seps.contains(&must), "{must:?}");
        }
        let mut missed = Vec::new();
        for &c in &seps {
            let x = c.to_string();
            for (good, bad, name) in [
                (
                    ["529", "982", "247", "25"].as_slice(),
                    ["529", "982", "247", "26"].as_slice(),
                    "cpf",
                ),
                (
                    ["11", "444", "777", "0001", "61"].as_slice(),
                    ["11", "444", "777", "0001", "62"].as_slice(),
                    "cnpj",
                ),
            ] {
                for (a, z) in [("", ""), ("CPF ", " em 2026-01-01"), ("1 ", " 12")] {
                    let s = format!("{a}{}{z}", good.join(&x));
                    if !detect(&s).findings.contains(&name) {
                        missed.push(format!("{c:?} {s}"));
                    }
                    let s = format!("{a}{}{z}", bad.join(&x));
                    if detect(&s).findings.contains(&name) {
                        missed.push(format!("wrong {c:?} {s}"));
                    }
                }
            }
        }
        assert!(
            missed.is_empty(),
            "{} of {}: {missed:#?}",
            missed.len(),
            seps.len()
        );
    }

    /// Every detector of a secret's name (name and value, `--flag`, "minha X é", "a X do banco é", UPPERCASE, `X: v`,
    /// `X=v`, glued) reads the name as it is seen: under each disguise (full-width, a look-alike letter of another
    /// script, an invisible character, a soft hyphen, an entity), the value goes.
    #[test]
    fn every_name_detector_reads_a_disguised_name() {
        let v = "Zq8vR2mLx9TkP4wN";
        type Disguise = (&'static str, fn(&str) -> String);
        let disguises: [Disguise; 6] = [
            ("full-width", |k| {
                k.chars()
                    .map(|c| {
                        if c.is_ascii_alphabetic() {
                            char::from_u32(c as u32 + 0xFEE0).unwrap_or(c)
                        } else {
                            c
                        }
                    })
                    .collect()
            }),
            ("cyrillic", |k| {
                k.replacen('e', "\u{0435}", 1)
                    .replacen('a', "\u{0430}", 1)
                    .replacen('o', "\u{043E}", 1)
                    .replacen('p', "\u{0440}", 1)
            }),
            ("zwsp", |k| format!("{}\u{200B}{}", &k[..2], &k[2..])),
            ("zwj", |k| format!("{}\u{200D}{}", &k[..1], &k[1..])),
            ("shy", |k| format!("{}\u{00AD}{}", &k[..3], &k[3..])),
            ("entity", |k| {
                format!("{}&#{};{}", &k[..1], k.as_bytes()[1], &k[2..])
            }),
        ];
        let forms: [fn(&str, &str) -> String; 10] = [
            |n, v| format!("{n} {v}"),
            |n, v| format!("{n}: {v}"),
            |n, v| format!("{n}={v}"),
            |n, v| format!("mysql -u root --{n} {v}"),
            |n, v| format!("mysql -u root --{n}={v}"),
            |n, v| format!("minha {n} é {v}"),
            |n, v| format!("a {n} do banco é {v}"),
            |n, v| format!("my {n} is {v}"),
            |n, v| format!("{} = \"{v}\"", n.to_uppercase()),
            |n, v| format!("{n}::{v}"),
        ];
        let mut missed = Vec::new();
        for k in ["senha", "password"] {
            for (dn, d) in disguises {
                let name = d(k);
                assert_ne!(name, k);
                for f in forms {
                    let s = f(&name, v);
                    match redact_secrets(&s) {
                        Some((t, _)) if !t.contains(v) => {}
                        r => missed.push(format!("{dn}: {s} -> {r:?}")),
                    }
                }
            }
        }
        // (the critic's own)
        for s in [
            "\u{FF53}\u{FF45}\u{FF4E}\u{FF48}\u{FF41} Zq8vR2mLx9TkP4wN",
            "s\u{0435}nha Zq8vR2mLx9TkP4wN",
            "pass\u{200B}word Zq8vR2mLx9TkP4wN",
            "--pass\u{00AD}word Zq8vR2mLx9TkP4wN",
            "minha s\u{0435}nha é Zq8vR2mLx9TkP4wN",
            "a se\u{200B}nha do banco é Zq8vR2mLx9TkP4wN",
            "PASS\u{200D}WORD Zq8vR2mLx9TkP4wN",
        ] {
            match redact_secrets(s) {
                Some((t, _)) if !t.contains(v) => {}
                r => missed.push(format!("critic: {s} -> {r:?}")),
            }
        }
        assert!(
            missed.is_empty(),
            "{} let through: {missed:#?}",
            missed.len()
        );
        // (the same words that are not names stay)
        assert_eq!(redact_secrets("a s\u{0435}nha foi trocada ontem"), None);
    }

    /// A name written inside markup reads as it shows: a link (`[senha](x):`, `[senha][1]:`, `[[senha|s]]:`), a comment
    /// between the name and its sign (`` `senha`<!-- c -->:: ``, `` `senha`%%c%%: ``), an entity as the sign
    /// (`senha&#58;`), and as much blank or as many tags between them as there may be: the run after a name ends at
    /// signs, never at a byte count.
    #[test]
    fn a_name_in_a_link_a_comment_an_entity_or_a_long_gap_is_the_name() {
        let v = "Zq8vR2mLx9TkP4wN";
        let mut missed = Vec::new();
        for name in ["senha", "password", "token"] {
            let forms = [
                format!("[{name}](x): {v}"),
                format!("[{name}][1]: {v}"),
                format!("[[{name}|s]]: {v}"),
                format!("[[{name}]]: {v}"),
                format!("[{name}](https://example.com/a/b): `{v}`"),
                format!("`{name}`<!-- c -->:: `{v}`"),
                format!("`{name}`%%c%%: `{v}`"),
                format!("**{name}**<!---->: {v}"),
                format!("{name}<?x?>: {v}"),
                format!("{name}&#58; {v}"),
                format!("{name}&#x3a;{v}"),
                format!("{name}&colon; {v}"),
                format!("{name}&equals;{v}"),
                format!("{name}&nbsp;&nbsp;{v}"),
                format!("{name}:{}{v}", " ".repeat(46)),
                format!("{name}{}:{}{v}", " ".repeat(80), "\t".repeat(30)),
                format!("<b><i><u><s><em>{name}</em></s></u></i></b>: <code>{v}</code>"),
                format!("`{name}`{}::{}`{v}`", " ".repeat(50), " ".repeat(50)),
                format!("**{name}**{}=>{}**{v}**", " ".repeat(30), "\t".repeat(30)),
                format!("=={name}=={}⇒{}`{v}`", " ".repeat(45), " ".repeat(5)),
                format!("`{name}`<b><i><u><s><em><span class=\"x\">::</span></em></s></u></i></b>`{v}`"),
                format!("~~{name}~~ <span class=\"a\"><span class=\"b\"><span class=\"c\"><span class=\"d\">→</span></span></span></span> `{v}`"),
                format!("<span class=\"a\"><span class=\"b\"><span class=\"c\"><span class=\"d\"><span class=\"e\">{name}</span></span></span></span></span>: {v}"),
            ];
            for s in forms {
                match redact_secrets(&s) {
                    Some((t, _)) if !t.contains(v) && t.contains(name) => {}
                    r => missed.push(format!("{s} -> {r:?}")),
                }
            }
        }
        assert!(
            missed.is_empty(),
            "{} let through: {missed:#?}",
            missed.len()
        );
        // (a link or a comment that only mentions the word stays)
        for s in [
            "veja [senha](https://example.com/ajuda) para trocar",
            "a senha <!-- nota --> foi trocada",
            "[[senha]] e outras notas",
        ] {
            assert_eq!(redact_secrets(s), None, "{s}");
        }
    }
}
