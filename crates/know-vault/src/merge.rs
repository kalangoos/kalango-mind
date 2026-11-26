//! Three-way merge of generated notes (docs/OBSIDIAN.md §8): base = what the engine wrote last
//! (`vault_writes.base_blob`), ours = the new generation, theirs = the disk. Line diff3, with changes grouped by
//! block: changes that do not overlap are joined; an overlap (or both sides touching the same block) keeps **the
//! person's version** on disk and ours becomes a proposal. The engine never writes `<<<<<<<` markers.
//!
//! The person's edits also become requests in the review queue ([`person_requests`]): a changed `^c-…` line is a
//! correction, a deleted one asks "esquecer também na Mente?", new text without `^c-` is the person's own text,
//! and a change of `kalango-estado`/`kalango-confianca` asks for a state change (the database never follows it).

/// Lines with their line breaks.
fn split(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches(['\n', '\r']) == b.trim_end_matches(['\n', '\r'])
}

/// For each line of `a`, the index of the matching line of `b` in a longest common subsequence.
fn lcs_map(a: &[&str], b: &[&str]) -> Option<Vec<Option<usize>>> {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > 25_000_000 {
        return None;
    }
    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[at(i, j)] = if same(a[i], b[j]) {
                dp[at(i + 1, j + 1)] + 1
            } else {
                dp[at(i + 1, j)].max(dp[at(i, j + 1)])
            };
        }
    }
    let mut map = vec![None; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if same(a[i], b[j]) {
            map[i] = Some(j);
            i += 1;
            j += 1;
        } else if dp[at(i + 1, j)] >= dp[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some(map)
}

/// Block number of each base line (blank lines have none): a heading, a list item or a line after a blank line
/// starts a block.
fn blocks_of(lines: &[&str]) -> Vec<Option<usize>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut n = 0usize;
    let mut prev_blank = true;
    for l in lines {
        let t = l.trim();
        if t.is_empty() {
            out.push(None);
            prev_blank = true;
            continue;
        }
        if prev_blank
            || t.starts_with('#')
            || crate::body::list_marker(l.trim_end_matches(['\n', '\r'])).is_some()
        {
            n += 1;
        }
        out.push(Some(n));
        prev_blank = false;
    }
    out
}

/// The claim id (`c-…`) at the end of a line.
pub fn claim_id(line: &str) -> Option<&str> {
    let t = line.trim_end();
    let k = t.rfind(" ^c-")?;
    let id = &t[k + 2..];
    id[2..]
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        .then_some(id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Non-overlapping changes joined: write this.
    Merged(String),
    /// Overlap: the disk keeps the person's version; `proposal` (ours) goes to Sincronização, unless the overlap is
    /// only claims the person deleted (then the "forget too?" request covers it).
    PersonWins { proposal: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeResult {
    pub outcome: MergeOutcome,
    pub requests: Vec<String>,
}

struct Chunk {
    base: (usize, usize),
    ours: (usize, usize),
    theirs: (usize, usize),
}

pub fn merge3(base: &str, ours: &str, theirs: &str) -> MergeResult {
    let requests = person_requests(base, theirs);
    let (b, o, t) = (split(base), split(ours), split(theirs));
    let (Some(mo), Some(mt)) = (lcs_map(&b, &o), lcs_map(&b, &t)) else {
        return MergeResult {
            outcome: MergeOutcome::PersonWins {
                proposal: Some(ours.to_owned()),
            },
            requests,
        };
    };
    // walk the sync points (base lines kept by both sides)
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut out = String::with_capacity(theirs.len().max(ours.len()));
    let (mut i, mut j, mut k) = (0usize, 0usize, 0usize);
    let mut stable: Vec<(usize, usize)> = Vec::new(); // (base index, out position) of kept lines
    loop {
        while i < b.len() && mo[i] == Some(j) && mt[i] == Some(k) {
            stable.push((i, out.len()));
            out.push_str(t[k]);
            i += 1;
            j += 1;
            k += 1;
        }
        if i >= b.len() && j >= o.len() && k >= t.len() {
            break;
        }
        let next =
            (i..b.len()).find(|&x| mo[x].is_some_and(|y| y >= j) && mt[x].is_some_and(|y| y >= k));
        let (ni, nj, nk) = match next {
            Some(x) => (x, mo[x].unwrap_or(o.len()), mt[x].unwrap_or(t.len())),
            None => (b.len(), o.len(), t.len()),
        };
        chunks.push(Chunk {
            base: (i, ni),
            ours: (j, nj),
            theirs: (k, nk),
        });
        i = ni;
        j = nj;
        k = nk;
    }
    let eq =
        |x: &[&str], y: &[&str]| x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b));
    let blocks = blocks_of(&b);
    let block_at = |c: &Chunk| -> Vec<usize> {
        let mut v: Vec<usize> = (c.base.0..c.base.1).filter_map(|x| blocks[x]).collect();
        if v.is_empty() {
            // a pure insertion belongs to the block before it (or after it, at the start)
            let before = (0..c.base.0).rev().find_map(|x| blocks[x]);
            let after = (c.base.1..b.len()).find_map(|x| blocks[x]);
            v.extend(before.or(after));
        }
        v
    };
    let mut conflict = false;
    let mut only_deleted_claims = true;
    let mut ours_blocks = Vec::new();
    let mut theirs_blocks = Vec::new();
    // rebuild the output chunk by chunk
    let mut merged = String::with_capacity(out.len());
    let mut si = 0usize;
    for c in &chunks {
        while si < stable.len() && stable[si].0 < c.base.0 {
            merged.push_str(b[stable[si].0]);
            si += 1;
        }
        let (bb, oo, tt) = (
            &b[c.base.0..c.base.1],
            &o[c.ours.0..c.ours.1],
            &t[c.theirs.0..c.theirs.1],
        );
        if eq(oo, bb) {
            tt.iter().for_each(|l| merged.push_str(l));
            theirs_blocks.extend(block_at(c));
        } else if eq(tt, bb) || eq(oo, tt) {
            oo.iter().for_each(|l| merged.push_str(l));
            if !eq(oo, tt) {
                ours_blocks.extend(block_at(c));
            }
        } else {
            conflict = true;
            // the person deleted these lines and every one of them was a claim
            let deleted_claims = tt.is_empty()
                && bb
                    .iter()
                    .all(|l| l.trim().is_empty() || claim_id(l).is_some());
            if !deleted_claims {
                only_deleted_claims = false;
            }
        }
    }
    while si < stable.len() {
        merged.push_str(b[stable[si].0]);
        si += 1;
    }
    if !conflict && ours_blocks.iter().any(|x| theirs_blocks.contains(x)) {
        conflict = true;
        only_deleted_claims = false;
    }
    let outcome = if conflict {
        MergeOutcome::PersonWins {
            proposal: (!only_deleted_claims).then(|| ours.to_owned()),
        }
    } else {
        MergeOutcome::Merged(merged)
    };
    MergeResult { outcome, requests }
}

/// Requests for the review queue from the person's edits of a generated note (`base` → `theirs`).
pub fn person_requests(base: &str, theirs: &str) -> Vec<String> {
    let (b, t) = (split(base), split(theirs));
    let claims = |ls: &[&str]| -> Vec<(String, String)> {
        ls.iter()
            .filter_map(|l| claim_id(l).map(|id| (id.to_owned(), l.trim_end().to_owned())))
            .collect()
    };
    let (cb, ct) = (claims(&b), claims(&t));
    let mut req = Vec::new();
    for (id, line) in &cb {
        match ct.iter().find(|(i, _)| i == id) {
            None => req.push(format!("esquecer_tambem:{id}")),
            Some((_, l)) if l != line => req.push(format!("correcao_da_pessoa:{id}")),
            _ => {}
        }
    }
    let fm_end = |ls: &[&str]| -> usize {
        if ls.first().is_some_and(|l| l.trim_end() == "---") {
            ls.iter()
                .skip(1)
                .position(|l| l.trim_end() == "---")
                .map(|p| p + 2)
                .unwrap_or(0)
        } else {
            0
        }
    };
    let te = fm_end(&t);
    let map = lcs_map(&t, &b).unwrap_or_else(|| vec![None; t.len()]);
    let mut new_text = false;
    let mut state = false;
    for (x, l) in t.iter().enumerate() {
        if map[x].is_some() || l.trim().is_empty() {
            continue;
        }
        if x < te {
            if l.starts_with("kalango-estado:") || l.starts_with("kalango-confianca:") {
                state = true;
            }
            continue;
        }
        if claim_id(l).is_none() {
            new_text = true;
        }
    }
    if state {
        req.push("pedido_estado".to_owned());
    }
    if new_text {
        req.push("texto_novo_da_pessoa".to_owned());
    }
    req
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_sides_and_no_markers_ever() {
        let base = "a\n\nb ^c-1\n";
        assert_eq!(
            merge3(base, base, base).outcome,
            MergeOutcome::Merged(base.into())
        );
        let r = merge3(base, "a\n\nb2 ^c-1\n", "a\n\nb3 ^c-1\n");
        assert!(matches!(
            r.outcome,
            MergeOutcome::PersonWins { proposal: Some(_) }
        ));
        if let MergeOutcome::Merged(m) =
            merge3(base, "x\n\nb ^c-1\n", "a\n\nb ^c-1\n\nnovo\n").outcome
        {
            assert!(!m.contains("<<<<<<<"));
            assert_eq!(m, "x\n\nb ^c-1\n\nnovo\n");
        } else {
            panic!("expected a merge");
        }
    }

    #[test]
    fn same_block_from_both_sides_is_an_overlap() {
        let base = "# T\n\nlinha 1\nlinha 2\n";
        let r = merge3(
            base,
            "# T\n\nlinha 1 nossa\nlinha 2\n",
            "# T\n\nlinha 1\nlinha 2 deles\n",
        );
        assert!(matches!(r.outcome, MergeOutcome::PersonWins { .. }));
    }

    #[test]
    fn state_edits_are_requests() {
        let base = "---\nkalango-estado: hipótese\n---\n# X\n";
        let r = person_requests(base, "---\nkalango-estado: confirmado\n---\n# X\n");
        assert_eq!(r, vec!["pedido_estado"]);
    }
}
