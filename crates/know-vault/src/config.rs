//! `.obsidian/` configuration, read if present and **never written** (docs/OBSIDIAN.md §2).

use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct VaultConfig {
    pub user_ignore_filters: Vec<String>,
    pub new_link_format: String,
    pub use_markdown_links: bool,
    pub attachment_folder: Option<String>,
    pub templates_folder: Option<String>,
    pub types: HashMap<String, String>,
    /// Files open (or last open) in Obsidian, from `workspace.json` (format not verified): a hint not to write. Read
    /// fresh at each scan and never stored with the vault (`vaults.config_json`): it names notes, a forgotten one too.
    #[serde(skip)]
    pub open_files: BTreeSet<String>,
}

fn read_json(p: &Path) -> Option<Value> {
    let b = std::fs::read(p).ok()?;
    serde_json::from_slice(&b).ok()
}

fn collect_files(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if k == "file" {
                    if let Some(s) = x.as_str() {
                        out.insert(s.to_owned());
                    }
                }
                collect_files(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_files(x, out)),
        _ => {}
    }
}

impl VaultConfig {
    pub fn read(root: &Path) -> Self {
        let dir = root.join(".obsidian");
        let mut c = VaultConfig {
            new_link_format: "shortest".into(),
            ..Default::default()
        };
        if let Some(app) = read_json(&dir.join("app.json")) {
            if let Some(a) = app.get("userIgnoreFilters").and_then(Value::as_array) {
                c.user_ignore_filters = a
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect();
            }
            if let Some(f) = app.get("newLinkFormat").and_then(Value::as_str) {
                c.new_link_format = f.to_owned();
            }
            c.use_markdown_links = app
                .get("useMarkdownLinks")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            c.attachment_folder = app
                .get("attachmentFolderPath")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if let Some(t) = read_json(&dir.join("templates.json")) {
            c.templates_folder = t
                .get("folder")
                .and_then(Value::as_str)
                .map(|s| s.trim_matches('/').to_owned())
                .filter(|s| !s.is_empty());
        }
        if let Some(t) = read_json(&dir.join("types.json")) {
            if let Some(o) = t.get("types").and_then(Value::as_object) {
                for (k, v) in o {
                    if let Some(s) = v.as_str() {
                        c.types.insert(k.clone(), s.to_owned());
                    }
                }
            }
        }
        if let Some(w) = read_json(&dir.join("workspace.json")) {
            if let Some(main) = w.get("main") {
                collect_files(main, &mut c.open_files);
            }
            if let Some(a) = w.get("lastOpenFiles").and_then(Value::as_array) {
                c.open_files
                    .extend(a.iter().filter_map(|x| x.as_str().map(str::to_owned)));
            }
        }
        c
    }

    /// `userIgnoreFilters`: a folder or file prefix, or `/regex/` (only plain prefixes are supported; a regex
    /// filter is ignored with no effect: not verified against Obsidian's matcher).
    pub fn user_ignored(&self, rel: &str) -> bool {
        self.user_ignore_filters.iter().any(|f| {
            !f.starts_with('/')
                && !f.is_empty()
                && (rel.starts_with(f.as_str()) || rel == f.trim_end_matches('/'))
        })
    }

    pub fn in_templates(&self, rel: &str) -> bool {
        self.templates_folder
            .as_deref()
            .is_some_and(|t| rel.starts_with(&format!("{t}/")))
    }
}
