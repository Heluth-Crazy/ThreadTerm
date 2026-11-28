//! Desktop-compatible composer `@` and `/` catalogues.

use super::ChatView;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) const LIMIT: usize = 8;

#[derive(Clone, Debug)]
pub(super) struct Item {
    pub group: &'static str,
    pub group_total: usize,
    pub label: String,
    pub detail: String,
    pub data: Value,
}

#[cfg(test)]
pub(super) fn mention_query(text: &str) -> Option<(usize, String)> {
    mention_query_at(text, text.len())
}

pub(super) fn mention_query_at(text: &str, caret: usize) -> Option<(usize, String)> {
    if caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let text = &text[..caret];
    let at = text.rfind('@')?;
    let query = &text[at + 1..];
    (at == 0 || text[..at].ends_with(char::is_whitespace))
        .then_some(())
        .filter(|_| !query.contains(char::is_whitespace))
        .map(|_| (at, query.to_owned()))
}

pub(super) fn slash_score(name: &str, detail: &str, query: &str) -> Option<u16> {
    let q = query.trim_start_matches('/').trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let name = name.to_lowercase();
    if name == q {
        Some(0)
    } else if name.starts_with(&q) {
        Some(1)
    } else if name.split(['-', '_', ':', '.', '/']).any(|word| word.starts_with(&q)) {
        Some(2)
    } else if name.contains(&q) {
        Some(3)
    } else if detail.to_lowercase().contains(&q) {
        Some(5)
    } else {
        let mut at = 0;
        for c in q.chars() {
            let found = name[at..].find(c)?;
            at += found + c.len_utf8();
        }
        Some(8)
    }
}

impl ChatView {
    pub(super) fn mention_query(&self, cx: &App) -> Option<(usize, String)> {
        let composer = self.composer.read(cx);
        mention_query_at(&composer.value(), composer.cursor())
    }

    pub(super) fn mention_matches(&mut self, cx: &mut Context<Self>) -> Vec<Item> {
        let Some((_, query)) = self.mention_query(cx) else { return Vec::new() };
        if self.files.is_none() && !self.files_loading {
            self.load_files(cx);
        }
        if self.commits.is_none() && !self.commits_loading {
            self.load_commits(cx);
        }
        let mut sources = Vec::new();
        let mut add =
            |group, label: String, detail: String, data| sources.push(Item { group, group_total: 0, label, detail, data });
        if let Some(files) = &self.files {
            let mut seen = HashSet::new();
            let mut dirs = Vec::new();
            for path in files.iter().filter(|p| !p.is_empty() && p.len() <= 4096 && !p.contains(['\r', '\n'])) {
                if !seen.insert(path.clone()) {
                    continue;
                }
                add("files", filename(path), path.clone(), json!({"kind":"file","id":format!("file:{path}"),"path":path}));
                if let Some((dir, _)) = path.rsplit_once('/') {
                    let dir = format!("{dir}/");
                    if seen.insert(dir.clone()) {
                        dirs.push(dir);
                    }
                }
            }
            for dir in dirs {
                add(
                    "files",
                    format!("{}/", filename(dir.trim_end_matches('/'))),
                    dir.clone(),
                    json!({"kind":"file","id":format!("file:{dir}"),"path":dir}),
                );
            }
        }
        let store = self.store.read(cx);
        let current = store.session(&self.session_id);
        let project = current.and_then(|s| s.project_id.as_deref());
        let mut sessions: Vec<_> = store
            .sessions
            .iter()
            .filter(|s| {
                s.mode == "chat"
                    && s.id != self.session_id
                    && s.code_review.is_none()
                    && s.title.len() <= 4096
                    && !s.title.contains(['\r', '\n'])
            })
            .collect();
        sessions.sort_by_key(|s| (project.is_none() || s.project_id.as_deref() != project, std::cmp::Reverse(&s.updated_at)));
        for s in sessions {
            let title = if s.title.is_empty() { &s.id } else { &s.title };
            add(
                "sessions",
                title.clone(),
                s.provider.clone(),
                json!({"kind":"session","id":format!("session:{}", s.id),"sessionId":s.id,"provider":s.provider,"title":title}),
            );
        }
        if let Some(commits) = &self.commits {
            for (hash, subject, author) in commits {
                add(
                    "commits",
                    format!("{} {subject}", &hash[..7]),
                    author.clone(),
                    json!({"kind":"commit","id":format!("commit:{hash}"),"sha":hash,"subject":subject}),
                );
            }
        }
        if store.settings.extra.get("chatTools.delegation").and_then(Value::as_bool) != Some(false) {
            for provider in &store.providers {
                if provider.chat && provider.installed && current.is_none_or(|s| s.provider != provider.id) {
                    add(
                        "agents",
                        provider.name.clone(),
                        provider.id.clone(),
                        json!({"kind":"agent","id":format!("agent:{}",provider.id),"provider":provider.id}),
                    );
                }
            }
        }
        for (name, invocation, description) in &self.ui.skills {
            add(
                "skills",
                name.clone(),
                description.clone(),
                json!({"kind":"skill","id":format!("skill:{name}"),"name":name,"invocation":invocation}),
            );
        }
        let needle = query.to_lowercase();
        let mut output = Vec::new();
        for group in ["files", "sessions", "commits", "agents", "skills"] {
            let mut rows: Vec<_> = sources
                .iter()
                .filter(|row| {
                    row.group == group
                        && (needle.is_empty()
                            || row.label.to_lowercase().contains(&needle)
                            || row.detail.to_lowercase().contains(&needle))
                })
                .cloned()
                .collect();
            if !needle.is_empty() {
                rows.sort_by_key(|row| match row.label.to_lowercase().find(&needle) {
                    Some(0) => (0, 0),
                    Some(pos) => (1, pos),
                    None => (2, row.detail.to_lowercase().find(&needle).unwrap_or(0)),
                });
            }
            let total = rows.len();
            for row in &mut rows {
                row.group_total = total;
            }
            output.extend(rows.into_iter().take(LIMIT));
        }
        output
    }

    pub(super) fn accept_mention(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, _)) = self.mention_query(cx) else { return };
        self.mention_ticket += 1;
        let ticket = self.mention_ticket;
        let generation = self.composer_generation;
        let cursor = self.composer.read(cx).cursor();
        if item.group == "sessions"
            && self.store.read(cx).settings.extra.get("chatTools.sessionInfo").and_then(Value::as_bool) == Some(false)
        {
            let req = self.store.read(cx).request("chat.snapshot", json!({"sessionId":item.data["sessionId"]}));
            cx.spawn_in(window, async move |this, cx| {
                let result = req.await;
                let _ = this.update_in(cx, |s, w, cx| {
                    if ticket != s.mention_ticket {
                        return;
                    }
                    if generation != s.composer_generation || cursor != s.composer.read(cx).cursor() {
                        s.notice = Some(
                            if s.zh {
                                "草稿已更改，未添加提及。"
                            } else {
                                "The mention was not added because the draft changed."
                            }
                            .into(),
                        );
                    } else {
                        match result {
                            Ok(v) => {
                                let summary = session_summary(&v["items"]);
                                if summary.is_empty() {
                                    s.notice = Some(
                                        if s.zh {
                                            "此会话没有可附加的对话记录。"
                                        } else {
                                            "This session has no readable transcript to attach."
                                        }
                                        .into(),
                                    );
                                } else {
                                    let mut pick = item;
                                    pick.data["summary"] = json!(summary);
                                    s.commit_mention(pick, at, cursor, w, cx);
                                }
                            }
                            Err(error) => s.notice = Some(error.message),
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.commit_mention(item, at, cursor, window, cx);
    }

    fn commit_mention(&mut self, item: Item, start: usize, end: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable(cx) || !self.draft_loaded {
            return;
        }
        let existing = self.mention_context.iter().find(|e| e.item["id"] == item.data["id"]);
        let token = if let Some(existing) = existing {
            existing.token.clone()
        } else {
            let label = match item.group {
                "agents" => item.detail.clone(),
                "commits" => item.data["sha"].as_str().unwrap_or_default().chars().take(7).collect(),
                _ => item.label.clone(),
            };
            let mut short = String::new();
            for c in label.chars() {
                if short.encode_utf16().count() + c.len_utf16() > 39 && label.encode_utf16().count() > 40 {
                    short.push('…');
                    break;
                }
                short.push(c);
            }
            let label = short.replace('"', "'");
            let quote = short.contains(char::is_whitespace)
                || short.contains('"')
                || short.ends_with(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '…']);
            (1..=66)
                .map(|i| {
                    let caption = if i == 1 { label.clone() } else { format!("{label}~{i}") };
                    if quote { format!("@\"{caption}\"") } else { format!("@{caption}") }
                })
                .find(|candidate| !self.mention_context.iter().any(|e| &e.token == candidate))
                .unwrap_or_default()
        };
        let text = self.composer.read(cx).value().to_string();
        let range = utf16_range(&text, start, end);
        let mut next = text.clone();
        next.replace_range(start..end, &format!("{token} "));
        let mut catalogue = self.mention_context.clone();
        if !catalogue.iter().any(|e| e.token == token) {
            catalogue.push(super::mention_context::Entry { token: token.clone(), item: item.data });
        }
        if token.is_empty()
            || catalogue.len() > 64
            || catalogue
                .iter()
                .filter(|e| super::mention_context::active(&next, &e.token) || e.item["kind"] == "conversation")
                .count()
                > 12
            || super::mention_context::serialize_submission(&next, &catalogue).len() > 128 * 1024
        {
            self.notice = Some(
                if self.zh {
                    "最多附加 12 个上下文项，总大小不能超过 128 KiB。"
                } else {
                    "Attach at most 12 context items, up to 128 KiB in total."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        self.mention_context = catalogue;
        self.composer.update(cx, |composer, cx| {
            composer.replace_text_in_range(Some(range), &format!("{token} "), window, cx);
            composer.focus(window, cx);
        });
        self.mention_matches_cached.clear();
        cx.notify();
    }

    fn load_commits(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.store.read(cx).session(&self.session_id).cloned() else { return };
        let Some(project) = session.project_id else { return };
        self.commits_loading = true;
        let mut scope = serde_json::json!({"projectId": project, "limit": 50});
        if let Some(path) = session.worktree_path {
            scope["worktreePath"] = serde_json::json!(path);
        }
        let request = self.store.read(cx).request("git.log", scope);
        cx.spawn(async move |this, cx| {
            let result =
                request.await.ok().and_then(|v| v.get("commits").and_then(|v| v.as_array()).cloned()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.commits_loading = false;
                this.commits = Some(
                    result
                        .iter()
                        .filter_map(|v| {
                            let hash = v.get("hash")?.as_str()?;
                            let subject = v.get("subject")?.as_str()?.trim();
                            (hash.len() >= 7
                                && hash.chars().all(|c| c.is_ascii_hexdigit())
                                && !subject.is_empty()
                                && !subject.contains(['\r', '\n']))
                            .then_some((
                                hash.to_owned(),
                                subject.to_owned(),
                                v.get("authorName").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                            ))
                        })
                        .collect(),
                );
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn slash_matches(&self, cx: &App) -> Vec<(String, String)> {
        let text = self.composer.read(cx).value();
        let Some(query) = text.strip_prefix('/') else { return Vec::new() };
        if query.contains(char::is_whitespace) {
            return Vec::new();
        }
        let mut commands: Vec<(String, String)> = vec![(
            "code-review".into(),
            if self.zh { "在新的代理中审查改动…".into() } else { "Review changes in a fresh agent…".into() },
        )];
        if self.active_turn(cx).is_some() {
            commands.insert(0, ("stop".into(), if self.zh { "停止此轮" } else { "Stop this turn" }.into()));
        }
        let mut seen: HashSet<String> = commands.iter().map(|(n, _)| n.to_lowercase()).collect();
        for (n, description) in &self.ui.commands {
            let n = n.trim_start_matches('/');
            if !n.is_empty() && seen.insert(n.to_lowercase()) {
                commands.push((n.to_owned(), description.clone()));
            }
        }
        for (name, invocation, detail) in &self.ui.skills {
            if !seen.contains(&invocation.trim_start_matches('/').to_lowercase()) && seen.insert(name.to_lowercase()) {
                commands.push((name.clone(), detail.clone()));
            }
        }
        commands.sort_by_key(|(name, detail)| slash_score(name, detail, query).unwrap_or(u16::MAX));
        commands.into_iter().filter(|(name, detail)| slash_score(name, detail, query).is_some()).collect()
    }

    pub(super) fn slash_group(&self, name: &str) -> &'static str {
        if matches!(name, "code-review" | "stop") {
            "app"
        } else if self.ui.skills.iter().any(|(skill, _, _)| skill == name)
            && !self.ui.commands.iter().any(|(n, _)| n.trim_start_matches('/') == name)
        {
            "skill"
        } else {
            "agent"
        }
    }

    pub(super) fn pick_slash(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if name == "fork" {
            self.fork(None, window, cx);
            return;
        }
        if name == "code-review" {
            self.composer.update(cx, |c, cx| c.set_value("", window, cx));
            self.open_code_review_picker(cx);
            return;
        }
        if name == "stop" && self.active_turn(cx).is_some() {
            self.composer.update(cx, |c, cx| c.set_value("", window, cx));
            self.stop(cx);
            return;
        }
        let text = self
            .ui
            .skills
            .iter()
            .find(|(skill, _, _)| self.slash_group(&name) == "skill" && skill == &name)
            .map(|(_, invocation, _)| invocation.clone())
            .unwrap_or_else(|| format!("/{name}"));
        self.composer.update(cx, |composer, cx| composer.set_value(format!("{text} "), window, cx));
        cx.notify();
    }
}

fn session_summary(items: &Value) -> String {
    let mut lines = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        let role = match item["role"].as_str() {
            Some("user") => "User",
            Some("assistant") => "Assistant",
            _ => continue,
        };
        let parts: Vec<_> = item["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["type"] == "text" && p["automatic"] != true)
            .filter_map(|p| p["text"].as_str())
            .collect();
        if !parts.is_empty() {
            lines.push(format!("{role}: {}", parts.join("\n")));
        }
    }
    let digest = lines.join("\n");
    let mut start = digest.len().saturating_sub(16 * 1024);
    while !digest.is_char_boundary(start) {
        start += 1;
    }
    digest[start..].to_owned()
}

fn filename(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
}

fn utf16_range(text: &str, start: usize, end: usize) -> std::ops::Range<usize> {
    let offset = |byte: usize| text.get(..byte).unwrap_or_default().encode_utf16().count();
    offset(start)..offset(end)
}

#[cfg(test)]
mod tests {
    use super::{mention_query, slash_score, utf16_range};
    #[test]
    fn mention_requires_a_boundary_and_keeps_the_query() {
        assert_eq!(mention_query("see @src"), Some((4, "src".into())));
        assert_eq!(mention_query("mail@host"), None);
    }
    #[test]
    fn slash_matches_descriptions_and_subsequences() {
        assert_eq!(slash_score("code-review", "Review changes", "rev"), Some(2));
        assert!(slash_score("deploy", "Ship staging", "st").is_some());
    }
    #[test]
    fn utf16_range_handles_cjk_and_emoji_before_a_mention() {
        assert_eq!(utf16_range("你🙂 @src tail", 8, 12), 4..8);
    }
}
