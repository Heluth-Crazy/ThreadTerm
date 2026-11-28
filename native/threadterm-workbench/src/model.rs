use serde::{Deserialize, Serialize};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use threadterm_client::protocol::RuntimeEvent;

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
}

impl Scope {
    pub(crate) fn params(&self, mut extra: Value) -> Value {
        let scope = serde_json::to_value(self).expect("scope serializes");
        extra
            .as_object_mut()
            .expect("RPC parameters")
            .extend(scope.as_object().unwrap().clone());
        extra
    }
    pub(crate) fn touched(&self, event: &RuntimeEvent, sessions: &HashSet<String>) -> bool {
        let data = &event.data;
        let member = data["sessionId"]
            .as_str()
            .is_some_and(|id| sessions.contains(id));
        match (event.event.as_str(), data["kind"].as_str()) {
            ("state.changed", Some("git")) => {
                data["projectId"].as_str() == Some(&self.project_id)
                    && data["worktreePath"].as_str().unwrap_or("")
                        == self.worktree_path.as_deref().unwrap_or("")
            }
            ("state.changed", Some("chat.turn.completed" | "chat.error")) => member,
            ("session.status", _) => {
                member
                    && matches!(
                        data["status"].as_str(),
                        Some("idle" | "exited" | "interrupted" | "error")
                    )
            }
            _ => false,
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct Entry {
    pub name: String,
    pub path: String,
    pub kind: String,
}
impl Entry {
    pub fn directory(&self) -> bool {
        self.kind == "directory"
    }
}
#[derive(Default)]
pub(crate) struct Tree {
    pub children: HashMap<String, Vec<Entry>>,
    pub expanded: HashSet<String>,
    pub selected: Option<String>,
}
impl Tree {
    pub fn insert(&mut self, dir: String, mut entries: Vec<Entry>) {
        entries.retain(|e| e.name != ".git");
        entries.sort_by_cached_key(|e| (!e.directory(), e.name.to_lowercase()));
        self.children.insert(dir, entries);
    }
    pub fn rows(&self) -> Vec<(usize, Entry)> {
        fn walk(tree: &Tree, dir: &str, depth: usize, rows: &mut Vec<(usize, Entry)>) {
            for e in tree.children.get(dir).into_iter().flatten() {
                rows.push((depth, e.clone()));
                if e.directory() && tree.expanded.contains(&e.path) {
                    walk(tree, &e.path, depth + 1, rows);
                }
            }
        }
        let mut rows = vec![];
        walk(self, "", 0, &mut rows);
        rows
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Group {
    Conflicts,
    Staged,
    Changes,
    Untracked,
}
pub(crate) const GROUPS: [Group; 4] = [
    Group::Conflicts,
    Group::Staged,
    Group::Changes,
    Group::Untracked,
];
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub path: String,
    pub original_path: Option<String>,
    pub index_status: String,
    pub worktree_status: String,
    pub untracked: bool,
}
impl Change {
    pub fn groups(&self) -> Vec<Group> {
        if matches!(
            format!("{}{}", self.index_status, self.worktree_status).as_str(),
            "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU"
        ) {
            return vec![Group::Conflicts];
        }
        if self.untracked {
            return vec![Group::Untracked];
        }
        let mut groups = vec![];
        if !matches!(self.index_status.as_str(), " " | "?") {
            groups.push(Group::Staged)
        }
        if !matches!(self.worktree_status.as_str(), " " | "?") {
            groups.push(Group::Changes)
        }
        groups
    }
    pub fn letter(&self, group: Group) -> &str {
        match group {
            Group::Conflicts => "!",
            Group::Untracked => "U",
            Group::Staged => &self.index_status,
            Group::Changes => &self.worktree_status,
        }
    }
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: usize,
    #[serde(default)]
    pub behind: usize,
    pub selected_commit: Option<Value>,
    pub changes: Vec<Change>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Branch {
    pub name: String,
    pub current: bool,
    pub remote: bool,
    pub worktree_path: Option<String>,
}
#[derive(Deserialize)]
pub(crate) struct Branches {
    pub branches: Vec<Branch>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hit {
    pub line: u32,
    pub column: u32,
    pub preview: String,
    pub preview_column: usize,
    pub length: usize,
}
impl Hit {
    pub fn fragments(&self) -> (&str, &str, &str) {
        let byte_at = |units| {
            let mut pos = 0;
            for (i, c) in self.preview.char_indices() {
                if pos >= units {
                    return i;
                }
                pos += c.len_utf16();
            }
            self.preview.len()
        };
        let start = byte_at(self.preview_column);
        let end = byte_at(self.preview_column.saturating_add(self.length));
        (
            self.preview[..start].trim_start(),
            &self.preview[start..end],
            &self.preview[end..],
        )
    }
}
#[derive(Deserialize)]
pub(crate) struct SearchFile {
    pub path: String,
    pub matches: Vec<Hit>,
}
#[derive(Deserialize)]
pub(crate) struct SearchResult {
    pub files: Vec<SearchFile>,
    pub truncated: bool,
}
impl SearchResult {
    pub fn count(&self) -> usize {
        self.files.iter().map(|f| f.matches.len()).sum()
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pair {
    pub old_text: String,
    pub new_text: String,
    pub binary: bool,
}
pub(crate) struct DiffRow {
    pub tag: ChangeTag,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}
impl Pair {
    pub fn rows(&self) -> Vec<DiffRow> {
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(250))
            .diff_lines(&self.old_text, &self.new_text);
        let mut rows = Vec::new();
        for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
            rows.push(DiffRow {
                tag: ChangeTag::Equal,
                old: None,
                new: None,
                text: hunk.header().to_string(),
            });
            rows.extend(hunk.iter_changes().map(|c| DiffRow {
                tag: c.tag(),
                old: c.old_index().map(|i| i + 1),
                new: c.new_index().map(|i| i + 1),
                text: c.value().trim_end_matches(['\r', '\n']).to_owned(),
            }));
        }
        rows
    }
}
#[derive(Deserialize)]
pub(crate) struct Document {
    pub content: String,
    pub fingerprint: String,
    pub readonly: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub content: String,
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub change_token: String,
    pub starts_mid_line: bool,
    pub ends_mid_line: bool,
}
pub(crate) const PAGE_SIZE: u64 = 256 * 1024;
#[derive(Deserialize)]
pub(crate) struct Asset {
    pub mime: String,
    pub data: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fingerprints {
    pub fingerprints: HashMap<String, Option<String>>,
    pub index_fingerprints: HashMap<String, Option<String>>,
}
#[derive(Deserialize)]
pub(crate) struct Checkpoint {
    pub id: String,
    pub label: Option<String>,
    pub status: String,
    pub kind: String,
    #[serde(rename = "turnId")]
    pub turn_id: Option<String>,
    pub error: Option<String>,
}
#[derive(Deserialize)]
pub(crate) struct Review {
    pub available: bool,
    pub reason: Option<String>,
    pub checkpoints: Vec<Checkpoint>,
}
impl Review {
    /// Checkpoints are newest first. Each older ready checkpoint ends at the next ready one.
    pub fn end_of(&self, from: &str) -> Option<&str> {
        let mut newer = None;
        for checkpoint in self.checkpoints.iter().filter(|c| c.status == "ready") {
            if checkpoint.id == from {
                return newer;
            }
            newer = Some(checkpoint.id.as_str());
        }
        None
    }
}
#[derive(Deserialize)]
pub(crate) struct ReviewFile {
    pub path: String,
    pub status: String,
    pub added: Option<usize>,
    pub removed: Option<usize>,
    pub binary: Option<bool>,
}
#[derive(Deserialize)]
pub(crate) struct ReviewFiles {
    pub files: Vec<ReviewFile>,
}

pub(crate) fn language(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "tsx" => "tsx",
        "ts" | "mts" | "cts" => "typescript",
        "js" | "cjs" | "mjs" | "jsx" => "javascript",
        "json" | "jsonc" | "json5" => "json",
        "html" | "htm" => "html",
        "css" => "css",
        "py" | "pyw" | "pyi" => "python",
        "toml" => "toml",
        "bash" | "sh" => "bash",
        _ => "text",
    }
}
