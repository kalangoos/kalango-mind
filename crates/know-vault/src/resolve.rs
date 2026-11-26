//! Link resolution (docs/OBSIDIAN.md §5): path from the vault root, relative (Markdown `./` `../`), file name
//! (case-insensitive, NFC), ambiguity by shortest path then alphabetical order, otherwise unresolved. Aliases do not
//! resolve links.

use crate::body::RawLink;
use know_core::norm;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkState {
    Resolved,
    Ambiguous,
    Unresolved,
    BrokenByCharacter,
}

impl LinkState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resolved => "resolvido",
            Self::Ambiguous => "ambiguo",
            Self::Unresolved => "nao_resolvido",
            Self::BrokenByCharacter => "quebrado_por_caractere",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub state: LinkState,
    pub target: Option<String>,
    pub candidates: Vec<String>,
}

/// Every file of the vault that links can reach.
#[derive(Default, Clone, Debug)]
pub struct FileIndex {
    by_path: HashMap<String, String>,
    /// notes by stem (`orla`), attachments by full name (`diagrama.png`)
    by_name: HashMap<String, Vec<String>>,
}

fn is_note(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    l.ends_with(".md") || l.ends_with(".markdown")
}

fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn stem(name: &str) -> &str {
    let l = name.to_ascii_lowercase();
    if l.ends_with(".markdown") {
        &name[..name.len() - 9]
    } else if l.ends_with(".md") {
        &name[..name.len() - 3]
    } else {
        name
    }
}

impl FileIndex {
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut ix = FileIndex::default();
        for p in paths {
            ix.add(p);
        }
        for v in ix.by_name.values_mut() {
            v.sort_by(|a, b| {
                a.chars()
                    .count()
                    .cmp(&b.chars().count())
                    .then_with(|| a.cmp(b))
            });
        }
        ix
    }

    fn add(&mut self, p: &str) {
        self.by_path.insert(norm(p), p.to_owned());
        let name = file_name(p);
        let key = if is_note(p) {
            norm(stem(name))
        } else {
            norm(name)
        };
        self.by_name.entry(key).or_default().push(p.to_owned());
        if is_note(p) {
            // `[[Orla.md]]` names the note with its extension
            self.by_name
                .entry(norm(name))
                .or_default()
                .push(p.to_owned());
        }
    }

    /// Note names already used in the vault (stems, NFC lowercase): generated notes never reuse one.
    pub fn name_taken(&self, stem_name: &str) -> bool {
        self.by_name
            .get(&norm(stem_name))
            .is_some_and(|v| v.iter().any(|p| is_note(p)))
    }

    pub fn contains_path(&self, p: &str) -> bool {
        self.by_path.contains_key(&norm(p))
    }

    fn by_root(&self, t: &str) -> Option<String> {
        let n = norm(t);
        self.by_path
            .get(&n)
            .or_else(|| self.by_path.get(&format!("{n}.md")))
            .cloned()
    }

    fn by_file_name(&self, t: &str) -> Vec<String> {
        let n = norm(file_name(t));
        self.by_name.get(&n).cloned().unwrap_or_default()
    }

    pub fn resolve(&self, l: &RawLink, from: &str) -> Resolution {
        let unresolved = Resolution {
            state: LinkState::Unresolved,
            target: None,
            candidates: Vec::new(),
        };
        if l.kind == "externo" {
            // a URL needs no vault resolution: it is what it says (not a note)
            return Resolution {
                state: LinkState::Resolved,
                ..unresolved
            };
        }
        let t = l.target.trim();
        if t.is_empty() {
            // `[[#Heading]]`: the note itself
            return Resolution {
                state: LinkState::Resolved,
                target: Some(from.to_owned()),
                candidates: Vec::new(),
            };
        }
        let r = self.resolve_name(t, from, l.relative);
        if r.state == LinkState::Unresolved
            && l.kind != "markdown"
            && l.inner_before_pipe.contains('#')
            && self.resolve_name(&l.inner_before_pipe, from, false).state != LinkState::Unresolved
        {
            // `[[Linguagens C#]]`: the `#` splits the name; Obsidian goes to `Linguagens C` (nonexistent)
            return Resolution {
                state: LinkState::BrokenByCharacter,
                target: None,
                candidates: Vec::new(),
            };
        }
        r
    }

    fn resolve_name(&self, t: &str, from: &str, relative: bool) -> Resolution {
        if relative {
            let dir = from.rsplit_once('/').map(|x| x.0).unwrap_or("");
            let mut parts: Vec<&str> = if dir.is_empty() {
                Vec::new()
            } else {
                dir.split('/').collect()
            };
            for seg in t.split('/') {
                match seg {
                    "." | "" => {}
                    ".." => {
                        parts.pop();
                    }
                    s => parts.push(s),
                }
            }
            if let Some(p) = self.by_root(&parts.join("/")) {
                return Resolution {
                    state: LinkState::Resolved,
                    target: Some(p),
                    candidates: Vec::new(),
                };
            }
            return Resolution {
                state: LinkState::Unresolved,
                target: None,
                candidates: Vec::new(),
            };
        }
        if t.contains('/') {
            if let Some(p) = self.by_root(t) {
                return Resolution {
                    state: LinkState::Resolved,
                    target: Some(p),
                    candidates: Vec::new(),
                };
            }
        }
        let mut c = self.by_file_name(t);
        c.dedup();
        match c.len() {
            0 => Resolution {
                state: LinkState::Unresolved,
                target: None,
                candidates: Vec::new(),
            },
            1 => Resolution {
                state: LinkState::Resolved,
                target: Some(c[0].clone()),
                candidates: Vec::new(),
            },
            _ => {
                let mut sorted = c.clone();
                sorted.sort();
                Resolution {
                    state: LinkState::Ambiguous,
                    target: Some(c[0].clone()),
                    candidates: sorted,
                }
            }
        }
    }
}
