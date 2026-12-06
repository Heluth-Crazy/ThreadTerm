//! Desktop-compatible composer `@` and `/` catalogues.

use super::ChatView;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ops::Range;

pub(super) const LIMIT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlashAction {
    Complete,
    ConfigureReview,
    Stop,
    Fork,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SlashItem {
    pub id: String,
    pub group: &'static str,
    pub invocation: String,
    pub detail: String,
    pub runs_in: String,
    pub action: SlashAction,
    pub also_skill: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SlashQuery {
    pub word: Range<usize>,
    pub query: String,
    pub complete_word: String,
}

#[derive(Default)]
pub(super) struct SlashMenuState {
    pub selected_id: Option<String>,
    pub explicit_selection: bool,
    pub stop_turn: Option<String>,
    pub unbound_stop_draft: Option<String>,
    pub catalogue_changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalSlash<'a> {
    Stop(&'a str),
    Fork(&'a str),
    Review(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlashKeyIntent {
    Pass,
    Consume,
    Dismiss,
    Navigate,
    Complete,
    Activate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SubmitIntent {
    Send,
    Queue,
    Stop,
    Fork,
    ForkUnavailable,
    ConfigureReview,
}

pub(super) fn slash_key_intent(
    key: &str,
    held: bool,
    has_selection: bool,
    matches: usize,
) -> SlashKeyIntent {
    if matches == 0 {
        return if matches!(key, "escape" | "enter") {
            SlashKeyIntent::Dismiss
        } else {
            SlashKeyIntent::Pass
        };
    }
    match key {
        "up" | "down" => SlashKeyIntent::Navigate,
        "escape" => SlashKeyIntent::Dismiss,
        "tab" | "enter" if held && has_selection => SlashKeyIntent::Consume,
        "tab" if !held && has_selection => SlashKeyIntent::Complete,
        "enter" if !held && has_selection => SlashKeyIntent::Activate,
        "enter" if !held => SlashKeyIntent::Dismiss,
        _ => SlashKeyIntent::Pass,
    }
}

fn selection_after_refresh(selected: Option<&str>, ids: &[String]) -> (Option<String>, bool) {
    match selected {
        Some(selected) if ids.iter().any(|id| id == selected) => (Some(selected.to_owned()), false),
        Some(_) => (None, true),
        None => (None, false),
    }
}

fn chosen_stop_target(bound: Option<&str>, active: Option<&str>) -> Option<String> {
    bound
        .filter(|bound| Some(*bound) == active)
        .map(str::to_owned)
}

fn local_slash(text: &str) -> Option<LocalSlash<'_>> {
    let text = text.trim();
    let (command, arguments) = text
        .find(char::is_whitespace)
        .map(|index| (&text[..index], text[index..].trim()))
        .unwrap_or((text, ""));
    match command {
        "/stop" => Some(LocalSlash::Stop(arguments)),
        "/fork" => Some(LocalSlash::Fork(arguments)),
        "/code-review" => Some(LocalSlash::Review(arguments)),
        _ => None,
    }
}

fn submit_intent(text: &str, running: bool, queued: bool) -> SubmitIntent {
    match local_slash(text) {
        Some(LocalSlash::Stop("")) => SubmitIntent::Stop,
        Some(LocalSlash::Fork("")) if !fork_submission_allowed(running) => {
            SubmitIntent::ForkUnavailable
        }
        Some(LocalSlash::Fork("")) => SubmitIntent::Fork,
        Some(LocalSlash::Review(_)) => SubmitIntent::ConfigureReview,
        _ if queued => SubmitIntent::Queue,
        _ => SubmitIntent::Send,
    }
}

fn fork_submission_allowed(running: bool) -> bool {
    !running
}

fn catalogue_identity(source: &str, provider: &str, invocation: &str) -> String {
    let provider = if provider.is_empty() { "unknown" } else { provider };
    format!(
        "{}:{}:{}",
        source,
        provider.to_lowercase(),
        invocation.to_lowercase()
    )
}

pub(super) fn slash_hover_allowed(composing: bool, catalogue_changed: bool) -> bool {
    !composing && !catalogue_changed
}

pub(super) fn slash_click_allowed(composing: bool) -> bool {
    !composing
}

fn slash_parts(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let command = text.strip_prefix('/')?;
    let end = command.find(char::is_whitespace).unwrap_or(command.len());
    (!command[..end].is_empty()).then_some((&command[..end], command[end..].trim()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdapterSlashRule {
    OpenCodeCompact,
    CodexNoImages,
}

fn adapter_slash_rule(provider: &str, command: &str) -> Option<AdapterSlashRule> {
    if provider.eq_ignore_ascii_case("opencode")
        && matches!(command, "compact" | "summarize")
    {
        return Some(AdapterSlashRule::OpenCodeCompact);
    }
    if provider.eq_ignore_ascii_case("codex")
        && matches!(
            command,
            "diff"
                | "init"
                | "mcp"
                | "skills"
                | "memory"
                | "undo"
                | "help"
                | "model"
                | "plan"
                | "approvals"
                | "sandbox"
                | "status"
                | "usage"
                | "compact"
                | "review"
        )
    {
        return Some(AdapterSlashRule::CodexNoImages);
    }
    None
}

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

/// The slash catalogue is a command-prefix affordance. It follows the caret
/// inside the first word, but checks the whole word so paths such as `/usr/bin`
/// never become commands.
pub(super) fn slash_query_at(text: &str, caret: usize) -> Option<SlashQuery> {
    if caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let start = text[..caret]
        .char_indices()
        .rev()
        .find_map(|(index, ch)| ch.is_whitespace().then_some(index + ch.len_utf8()))
        .unwrap_or(0);
    if start != 0 {
        return None;
    }
    let end = text[caret..]
        .char_indices()
        .find_map(|(offset, ch)| ch.is_whitespace().then_some(caret + offset))
        .unwrap_or(text.len());
    let word = text.get(start..end)?;
    let query = text.get(start + 1..caret)?;
    if !word.starts_with('/') || word[1..].contains(['/', '\\']) || query.contains(['/', '\\']) {
        return None;
    }
    Some(SlashQuery {
        word: start..end,
        query: query.to_owned(),
        complete_word: word.to_owned(),
    })
}

pub(super) fn replace_slash_word(text: &str, query: &SlashQuery, invocation: &str) -> String {
    let mut next = text.to_owned();
    next.replace_range(query.word.clone(), invocation);
    if query.word.end == text.len() {
        next.push(' ');
    }
    next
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
        Some(4)
    } else {
        let mut at = 0;
        for c in q.chars() {
            let found = name[at..].find(c)?;
            at += found + c.len_utf8();
        }
        Some(5)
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
                            Err(error) => s.notice = Some(super::raw_notice(error.message)),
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

    pub(super) fn slash_query(&self, cx: &App) -> Option<SlashQuery> {
        let composer = self.composer.read(cx);
        slash_query_at(&composer.value(), composer.cursor())
    }

    fn slash_provider(&self, cx: &App) -> (String, String) {
        let store = self.store.read(cx);
        let provider_id = store
            .session(&self.session_id)
            .map(|session| session.provider.clone())
            .unwrap_or_default();
        let provider_name = store
            .providers
            .iter()
            .find(|candidate| candidate.id == provider_id)
            .map(|candidate| candidate.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                if provider_id.is_empty() {
                    if self.zh {
                        "当前智能体"
                    } else {
                        "Current agent"
                    }
                    .into()
                } else {
                    provider_id.clone()
                }
            });
        (provider_id, provider_name)
    }

    pub(super) fn slash_catalogue(&self, cx: &App) -> Vec<SlashItem> {
        let (provider_id, provider) = self.slash_provider(cx);
        let running = self.active_turn(cx).is_some();
        let mut items = vec![SlashItem {
            id: "app:code-review".into(),
            group: "app",
            invocation: "/code-review".into(),
            detail: if self.zh {
                "在新的代理中审查改动…"
            } else {
                "Review changes in a fresh agent…"
            }
            .into(),
            runs_in: "ThreadTerm".into(),
            action: SlashAction::ConfigureReview,
            also_skill: false,
        }];
        if let Some(turn_id) = self.active_turn(cx).and_then(|turn| turn.turn_id.clone()) {
            items.insert(
                0,
                SlashItem {
                    id: format!("app:stop:{turn_id}"),
                    group: "app",
                    invocation: "/stop".into(),
                    detail: if self.zh {
                        "停止此轮并暂停队列"
                    } else {
                        "Stop this turn and pause the queue"
                    }
                    .into(),
                    runs_in: "ThreadTerm".into(),
                    action: SlashAction::Stop,
                    also_skill: false,
                },
            );
        }
        let mut invocation_rows = std::collections::HashMap::<String, usize>::new();
        for (name, description) in &self.ui.commands {
            let name = name.trim().trim_start_matches('/');
            if name.is_empty() {
                continue;
            }
            let invocation = format!("/{name}");
            let key = invocation.to_lowercase();
            if items
                .iter()
                .any(|item| item.invocation.eq_ignore_ascii_case(&invocation))
            {
                continue;
            }
            invocation_rows.insert(key.clone(), items.len());
            items.push(SlashItem {
                id: catalogue_identity("agent", &provider_id, &key),
                group: "agent",
                action: if name.eq_ignore_ascii_case("fork") {
                    SlashAction::Fork
                } else {
                    SlashAction::Complete
                },
                invocation,
                detail: if name.eq_ignore_ascii_case("fork") && running {
                    if self.zh {
                        "当前回合结束后才能分叉"
                    } else {
                        "Available after the current turn ends"
                    }
                    .into()
                } else {
                    description.clone()
                },
                runs_in: provider.clone(),
                also_skill: false,
            });
        }
        for (name, invocation, detail) in &self.ui.skills {
            let invocation = invocation
                .split_whitespace()
                .next()
                .unwrap_or(invocation)
                .trim();
            if invocation.is_empty() {
                continue;
            }
            let invocation = if invocation.starts_with('/') {
                invocation.to_owned()
            } else {
                format!("/{invocation}")
            };
            let key = invocation.to_lowercase();
            if let Some(index) = invocation_rows.get(&key).copied() {
                items[index].also_skill = true;
                continue;
            }
            if items
                .iter()
                .any(|item| item.invocation.eq_ignore_ascii_case(&invocation))
            {
                continue;
            }
            items.push(SlashItem {
                id: catalogue_identity("skill", &provider_id, &key),
                group: "skill",
                invocation,
                detail: if detail.is_empty() {
                    name.clone()
                } else {
                    detail.clone()
                },
                runs_in: if self.zh {
                    format!("{provider} · 技能")
                } else {
                    format!("{provider} · Skill")
                },
                action: SlashAction::Complete,
                also_skill: false,
            });
        }
        items
    }

    pub(super) fn slash_matches(&self, cx: &App) -> Vec<SlashItem> {
        let Some(query) = self.slash_query(cx) else {
            return Vec::new();
        };
        let mut indexed: Vec<_> = self
            .slash_catalogue(cx)
            .into_iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let searchable = format!("{} {}", item.detail, item.runs_in);
                slash_score(
                    item.invocation.trim_start_matches('/'),
                    &searchable,
                    &query.query,
                )
                .map(|score| (score, index, item))
            })
            .collect();
        indexed.sort_by_key(|(score, index, _)| (*score, *index));
        indexed.into_iter().map(|(_, _, item)| item).collect()
    }

    pub(super) fn slash_draft_changed(&mut self, cx: &App) {
        self.slash.explicit_selection = false;
        let current = self.composer.read(cx).value().to_string();
        if !matches!(local_slash(&current), Some(LocalSlash::Stop(_))) {
            self.slash.unbound_stop_draft = None;
            self.slash.stop_turn = None;
        }
        let Some(query) = self.slash_query(cx) else {
            self.slash.selected_id = None;
            self.slash.catalogue_changed = false;
            self.menu_index = 0;
            return;
        };
        if self.slash.catalogue_changed {
            self.slash.selected_id = None;
            self.menu_index = usize::MAX;
            return;
        }
        if query.complete_word.eq_ignore_ascii_case("/stop")
            && current.trim() == "/stop"
            && self.slash.unbound_stop_draft.as_deref() != Some(current.as_str())
            && self.slash.stop_turn.is_none()
            && let Some(turn_id) = self.active_turn(cx).and_then(|turn| turn.turn_id.clone())
        {
            self.slash.stop_turn = Some(turn_id);
        }
        if query.query.is_empty() {
            self.slash.selected_id = None;
            self.menu_index = usize::MAX;
        } else {
            self.slash.selected_id = self.slash_matches(cx).first().map(|item| item.id.clone());
            self.menu_index = self.slash.selected_id.as_ref().map_or(usize::MAX, |_| 0);
        }
    }

    pub(super) fn mark_restored_slash_draft(&mut self, text: &str) {
        if text.trim() == "/stop" {
            self.slash.stop_turn = None;
            self.slash.unbound_stop_draft = Some(text.to_owned());
        }
    }

    pub(super) fn slash_catalogue_refreshed(&mut self, cx: &App) {
        let ids: Vec<_> = self
            .slash_catalogue(cx)
            .into_iter()
            .map(|item| item.id)
            .collect();
        let (selected, changed) = selection_after_refresh(self.slash.selected_id.as_deref(), &ids);
        self.slash.selected_id = selected.clone();
        if !changed {
            let Some(selected) = selected else { return };
            if let Some(index) = self
                .slash_matches(cx)
                .iter()
                .position(|item| item.id == selected)
            {
                self.menu_index = index;
            }
            return;
        }
        self.slash.explicit_selection = false;
        self.slash.stop_turn = None;
        self.slash.catalogue_changed = true;
        self.menu_index = usize::MAX;
    }

    pub(super) fn complete_slash(
        &mut self,
        item: SlashItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(query) = self.slash_query(cx) else {
            return false;
        };
        let text = self.composer.read(cx).value().to_string();
        let next = replace_slash_word(&text, &query, &item.invocation);
        let range = utf16_range(&text, query.word.start, query.word.end);
        let replacement = format!(
            "{}{}",
            item.invocation,
            if query.word.end == text.len() {
                " "
            } else {
                ""
            }
        );
        self.composer.update(cx, |composer, cx| {
            composer.replace_text_in_range(Some(range), &replacement, window, cx);
            composer.focus(window, cx);
        });
        self.menu_dismissed = Some(next.clone());
        self.slash.selected_id = Some(item.id);
        self.slash.explicit_selection = false;
        self.slash.catalogue_changed = false;
        self.slash.stop_turn = (item.action == SlashAction::Stop)
            .then(|| self.active_turn(cx).and_then(|turn| turn.turn_id.clone()))
            .flatten();
        self.slash.unbound_stop_draft = None;
        self.notice = None;
        self.status_message = Some(
            if self.zh {
                "已填入，提交后执行。"
            } else {
                "Completed. Submit to run it."
            }
            .into(),
        );
        cx.notify();
        true
    }

    pub(super) fn activate_slash(
        &mut self,
        item: SlashItem,
        explicit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fully_typed = self
            .slash_query(cx)
            .is_some_and(|query| query.complete_word.eq_ignore_ascii_case(&item.invocation));
        if item.action == SlashAction::ConfigureReview && (explicit || fully_typed) {
            if self.complete_slash(item, window, cx) {
                let focus_len = self
                    .composer
                    .read(cx)
                    .value()
                    .trim()
                    .strip_prefix("/code-review")
                    .map(str::trim)
                    .map(str::len)
                    .unwrap_or_default();
                if self.validate_local_slash_context(cx) && focus_len <= 4 * 1024 {
                    self.open_code_review_from_draft(cx);
                } else if focus_len > 4 * 1024 {
                    self.notice = Some(
                        if self.zh {
                            "审查重点不能超过 4 KiB。"
                        } else {
                            "The review focus cannot exceed 4 KiB."
                        }
                        .into(),
                    );
                    cx.notify();
                }
            }
            return;
        }
        self.complete_slash(item, window, cx);
    }

    pub(super) fn validate_local_slash_context(&mut self, cx: &mut Context<Self>) -> bool {
        let draft = self.composer.read(cx).value();
        if self.attachments.is_empty()
            && !self.mention_context.iter().any(|entry| entry.applies_to(&draft))
            && self.file_contexts.is_empty()
        {
            return true;
        }
        self.notice = Some(
            if self.zh {
                "此命令需要单独一条消息；附件和引用已保留。"
            } else {
                "Run this command in its own message. Attachments and references were kept."
            }
            .into(),
        );
        cx.notify();
        false
    }

    pub(super) fn submit_intent(&self, cx: &App) -> SubmitIntent {
        submit_intent(
            &self.composer.read(cx).value(),
            self.active_turn(cx).is_some(),
            self.should_queue(cx),
        )
    }

    /// Provider-native slash commands must be recognized before ThreadTerm
    /// prepends reference envelopes. Otherwise a valid command silently turns
    /// into an ordinary prompt and provider-specific attachment checks never run.
    pub(super) fn handle_native_slash_preflight(
        &mut self,
        raw_text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((command, arguments)) = slash_parts(raw_text) else {
            return false;
        };
        let invocation = format!("/{command}");
        let known = self.ui.commands.iter().any(|(name, _)| {
            name.trim_start_matches('/').eq_ignore_ascii_case(command)
        }) || self.ui.skills.iter().any(|(_, skill_invocation, _)| {
            skill_invocation
                .split_whitespace()
                .next()
                .is_some_and(|word| word.trim_start_matches('/').eq_ignore_ascii_case(command))
        });
        let (provider_id, _) = self.slash_provider(cx);
        let rule = adapter_slash_rule(&provider_id, command);
        if !known && rule.is_none() {
            return false;
        }

        if self.mention_context.iter().any(|entry| entry.applies_to(raw_text)) || !self.file_contexts.is_empty() {
            self.notice = Some(
                if self.zh {
                    format!("{invocation} 不能与引用一起提交；草稿和引用已保留。")
                } else {
                    format!("{invocation} cannot be submitted with references. The draft and references were kept.")
                },
            );
            cx.notify();
            return true;
        }

        match rule {
            Some(AdapterSlashRule::OpenCodeCompact) if !arguments.is_empty() => {
                self.notice = Some(
                    if self.zh {
                        "OpenCode /compact 不接受参数；草稿已保留。"
                    } else {
                        "OpenCode /compact does not accept arguments. The draft was kept."
                    }
                    .into(),
                );
            }
            Some(AdapterSlashRule::OpenCodeCompact) if !self.attachments.is_empty() => {
                self.notice = Some(
                    if self.zh {
                        "OpenCode /compact 不接受图片附件；草稿和附件已保留。"
                    } else {
                        "OpenCode /compact does not accept image attachments. The draft and attachments were kept."
                    }
                    .into(),
                );
            }
            Some(AdapterSlashRule::CodexNoImages) if !self.attachments.is_empty() => {
                self.notice = Some(
                    if self.zh {
                        format!("{invocation} 不接受图片附件；草稿和附件已保留。")
                    } else {
                        format!("{invocation} does not accept image attachments. The draft and attachments were kept.")
                    },
                );
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Local slash actions are recognized before mentions, file contexts or
    /// image envelopes can obscure the command's first word.
    pub(super) fn handle_local_slash_submission(
        &mut self,
        raw_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = local_slash(raw_text) else {
            return false;
        };
        if !self.validate_local_slash_context(cx) {
            return true;
        }
        match action {
            LocalSlash::Stop(arguments) => {
                if !arguments.is_empty() {
                    self.notice = Some(
                        if self.zh {
                            "/stop 不接受参数。"
                        } else {
                            "/stop does not accept arguments."
                        }
                        .into(),
                    );
                    cx.notify();
                    return true;
                }
                let selected = self.slash.stop_turn.clone();
                let active = self.active_turn(cx).and_then(|turn| turn.turn_id.clone());
                let target = chosen_stop_target(selected.as_deref(), active.as_deref());
                if target.is_none() {
                    self.notice = Some(
                        if self.zh {
                            "原回合已结束，请重新选择 /stop。"
                        } else {
                            "The selected turn has ended. Choose /stop again."
                        }
                        .into(),
                    );
                    cx.notify();
                    return true;
                }
                self.stop_turn(
                    target.expect("checked above"),
                    Some((
                        self.composer_generation,
                        self.composer.read(cx).value().to_string(),
                    )),
                    window,
                    cx,
                );
                true
            }
            LocalSlash::Fork(arguments) => {
                if !arguments.is_empty() {
                    self.notice = Some(
                        if self.zh {
                            "/fork 不接受参数。"
                        } else {
                            "/fork does not accept arguments."
                        }
                        .into(),
                    );
                    cx.notify();
                    return true;
                }
                if fork_submission_allowed(self.active_turn(cx).is_some()) {
                    self.fork(None, window, cx);
                    return true;
                }
                self.notice = Some(
                    if self.zh {
                        "当前回合结束后才能分叉；草稿已保留。"
                    } else {
                        "Fork is available after the current turn ends. The draft was kept."
                    }
                    .into(),
                );
                cx.notify();
                true
            }
            LocalSlash::Review(focus) => {
                if focus.len() > 4 * 1024 {
                    self.notice = Some(
                        if self.zh {
                            "审查重点不能超过 4 KiB。"
                        } else {
                            "The review focus cannot exceed 4 KiB."
                        }
                        .into(),
                    );
                    cx.notify();
                    return true;
                }
                self.open_code_review_from_draft(cx);
                true
            }
        }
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
    use super::{
        AdapterSlashRule, LocalSlash, SlashKeyIntent, SubmitIntent, adapter_slash_rule,
        catalogue_identity, chosen_stop_target, fork_submission_allowed, local_slash,
        mention_query, replace_slash_word, selection_after_refresh, slash_click_allowed,
        slash_hover_allowed, slash_key_intent, slash_query_at, slash_score, submit_intent,
        utf16_range,
    };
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
    fn slash_query_follows_the_caret_and_covers_the_whole_command_word() {
        let text = "/rev only Windows\n关注中文路径";
        let query = slash_query_at(text, 3).expect("first command word");
        assert_eq!(query.word, 0..4);
        assert_eq!(query.query, "re");
        assert_eq!(
            replace_slash_word(text, &query, "/review"),
            "/review only Windows\n关注中文路径"
        );
    }
    #[test]
    fn slash_query_does_not_claim_paths_or_later_lines() {
        assert!(slash_query_at("/usr/bin", 4).is_none());
        assert!(slash_query_at("notes\n/review", 13).is_none());
        assert!(slash_query_at("$HOME", 5).is_none());
    }
    #[test]
    fn completing_a_bare_command_adds_one_trailing_space() {
        let query = slash_query_at("/rev", 4).unwrap();
        assert_eq!(replace_slash_word("/rev", &query, "/review"), "/review ");
    }
    #[test]
    fn local_actions_are_exact_first_words() {
        assert_eq!(local_slash("/stop"), Some(LocalSlash::Stop("")));
        assert_eq!(local_slash("/fork later"), Some(LocalSlash::Fork("later")));
        assert_eq!(
            local_slash("/code-review  auth paths "),
            Some(LocalSlash::Review("auth paths"))
        );
        assert_eq!(local_slash("/stopping"), None);
    }
    #[test]
    fn slash_menu_guards_empty_selection_refresh_and_bound_turns() {
        assert_eq!(
            slash_key_intent("tab", false, false, 3),
            SlashKeyIntent::Pass
        );
        assert_eq!(
            slash_key_intent("enter", false, false, 0),
            SlashKeyIntent::Dismiss
        );
        let ids = vec!["app:other".to_owned()];
        assert_eq!(
            selection_after_refresh(Some("agent:/review"), &ids),
            (None, true)
        );
        assert_eq!(chosen_stop_target(Some("turn-a"), Some("turn-b")), None);
        assert_eq!(chosen_stop_target(None, Some("turn-b")), None);
        assert_eq!(
            chosen_stop_target(Some("turn-a"), Some("turn-a")),
            Some("turn-a".into())
        );
    }
    #[test]
    fn slash_menu_blocks_repeat_ime_pointer_and_stale_hover() {
        assert_eq!(
            slash_key_intent("enter", true, true, 3),
            SlashKeyIntent::Consume
        );
        assert_eq!(
            slash_key_intent("tab", true, true, 3),
            SlashKeyIntent::Consume
        );
        assert!(!slash_hover_allowed(true, false));
        assert!(!slash_hover_allowed(false, true));
        assert!(slash_hover_allowed(false, false));
        assert!(!slash_click_allowed(true));
        assert!(slash_click_allowed(false));
    }
    #[test]
    fn slash_identity_and_submit_intent_keep_provider_and_local_action() {
        assert_ne!(
            catalogue_identity("agent", "codex", "/review"),
            catalogue_identity("agent", "opencode", "/review")
        );
        assert_eq!(submit_intent("/stop", true, true), SubmitIntent::Stop);
        assert_eq!(
            submit_intent("/fork", true, true),
            SubmitIntent::ForkUnavailable
        );
        assert_eq!(submit_intent("/fork", false, false), SubmitIntent::Fork);
        assert!(!fork_submission_allowed(true));
        assert!(fork_submission_allowed(false));
        assert_eq!(
            submit_intent("/code-review auth", false, false),
            SubmitIntent::ConfigureReview
        );
    }
    #[test]
    fn adapter_native_validation_matches_verified_runtime_contracts() {
        assert_eq!(
            adapter_slash_rule("opencode", "compact"),
            Some(AdapterSlashRule::OpenCodeCompact)
        );
        assert_eq!(
            adapter_slash_rule("codex", "review"),
            Some(AdapterSlashRule::CodexNoImages)
        );
        assert_eq!(adapter_slash_rule("opencode", "review"), None);
    }
    #[test]
    fn utf16_range_handles_cjk_and_emoji_before_a_mention() {
        assert_eq!(utf16_range("你🙂 @src tail", 8, 12), 4..8);
    }
}
