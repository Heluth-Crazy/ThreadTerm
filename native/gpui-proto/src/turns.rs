//! Chat items → turns, the minimal subset of the renderer's `turnSegments.ts` and `toolActivity.ts` the pilot needs:
//! one turn per user message; its process parts (thinking, tool calls, commentary, approvals) fold into one summary
//! row; its answer prose renders as Markdown after the fold.
//!
//! Answer rule (as `turnSegments.ts`): Codex marks prose with `phase`, so `final_answer` text is the answer. Without
//! phases, the text after the last process part is the answer; when all prose precedes the tools (one growing item,
//! as Claude, pi and Grok record it), the last assistant text item is the answer and is shown after the fold.

use std::collections::HashSet;

use threadterm_client::protocol::{ChatItem, ChatPart};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fold {
    /// Delegates started (`delegate_start`) and other delegation calls (status, wait, result...).
    pub delegates: usize,
    pub followed_delegates: usize,
    pub explored: usize,
    pub searched: usize,
    pub ran: usize,
    pub edited: usize,
    pub other: usize,
    pub failed: usize,
    pub thinking: usize,
    pub commentary: usize,
    pub running: bool,
}

impl Fold {
    /// `查看 3 个文件 · 搜索 2 次 · 运行 1 条命令 · 修改 1 个文件`, as `toolSummarySegments` words it.
    pub fn label(&self, zh: bool) -> String {
        let mut segments: Vec<String> = Vec::new();
        if self.delegates == 0 && self.followed_delegates > 0 {
            segments.push(if zh { "跟进委派".into() } else { "Followed delegates".into() });
        }
        let mut push = |count: usize, en: &str, cn: &str| {
            if count > 0 {
                segments.push(if zh { cn.replace("{}", &count.to_string()) } else { en.replace("{}", &count.to_string()) });
            }
        };
        push(self.delegates, "Started {} delegates", "启动 {} 个委派");
        push(self.explored, "Explored {} files", "查看 {} 个文件");
        push(self.searched, "Searched {}", "搜索 {} 次");
        push(self.ran, "Ran {} commands", "运行 {} 条命令");
        push(self.edited, "Edited {} files", "修改 {} 个文件");
        push(self.other, "Used {} tools", "使用 {} 项工具");
        if segments.len() > 4 {
            let more = segments.len() - 4;
            segments.truncate(4);
            segments.push(if zh { format!("另有 {more} 类") } else { format!("+{more} more") });
        }
        if segments.is_empty() && self.thinking + self.commentary > 0 {
            segments.push(if zh { "思考".into() } else { "Thought".into() });
        }
        segments.join(" · ")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// Stable across updates: the user item's id, or the first item's.
    pub key: String,
    pub user: Option<String>,
    pub fold: Option<Fold>,
    pub answer: String,
    pub errors: Vec<String>,
    pub elapsed_ms: Option<f64>,
    pub model: Option<String>,
    /// `inProgress` while the agent works on it.
    pub status: Option<String>,
    /// `turnFooter.ts`: `111k 输入 · 335 输出 · 15 tok/s · 110.5k 缓存`.
    pub usage: Vec<String>,
}

/// `chatPresentation.ts::formatChatDuration`: `用时 31s`, `用时 1m 10s`.
pub fn duration(ms: f64, zh: bool) -> String {
    let total = (ms.max(0.) / 1000.).round() as u64;
    let (minutes, seconds) = (total / 60, total % 60);
    match (minutes, zh) {
        (0, true) => format!("用时 {seconds}s"),
        (0, false) => format!("{seconds}s"),
        (_, true) => format!("用时 {minutes}m {seconds}s"),
        (_, false) => format!("{minutes}m {seconds}s"),
    }
}

/// `turnFooter.ts::compactTokens`.
fn compact_tokens(value: f64) -> String {
    if value < 1000. {
        format!("{value}")
    } else {
        let k = (value / 100.).round() / 10.;
        if k.fract() == 0. { format!("{k:.0}k") } else { format!("{k:.1}k") }
    }
}

/// The footer's token segments, from the turn's saved usage or its last usage part.
fn usage_segments(items: &[ChatItem], zh: bool) -> Vec<String> {
    let saved = items.iter().rev().find_map(|item| item.turn_usage.clone());
    let part = items.iter().flat_map(|item| &item.parts).filter(|part| part.kind == "usage").last().and_then(|part| part.data.clone());
    let number = |value: &serde_json::Value, keys: &[&str]| keys.iter().find_map(|key| value.get(*key).and_then(|v| v.as_f64())).filter(|v| *v >= 0.);
    let (usage, keys_in, keys_out, keys_read, keys_write): (serde_json::Value, &[&str], &[&str], &[&str], &[&str]) = match (saved, part) {
        (Some(saved), _) => (saved, &["inputTokens"], &["outputTokens"], &["cacheReadTokens"], &["cacheWriteTokens"]),
        (None, Some(raw)) => (
            raw,
            &["inputTokens", "input_tokens", "prompt_tokens"],
            &["outputTokens", "output_tokens", "completion_tokens"],
            &["cacheReadTokens", "cache_read_input_tokens", "cached_input_tokens"],
            &["cacheWriteTokens", "cache_creation_input_tokens"],
        ),
        (None, None) => return Vec::new(),
    };
    let mut segments = Vec::new();
    if let Some(input) = number(&usage, keys_in) {
        segments.push(format!("{} {}", compact_tokens(input), if zh { "输入" } else { "in" }));
    }
    let output = number(&usage, keys_out);
    if let Some(output) = output {
        let estimated = usage.get("outputTokensEstimated").and_then(|v| v.as_bool()) == Some(true);
        segments.push(format!("{}{} {}", if estimated { "≈ " } else { "" }, compact_tokens(output), if zh { "输出" } else { "out" }));
    }
    // `turnSpeed.ts`: output tokens over generation time, when both are known.
    if let (Some(output), Some(ms)) = (output, number(&usage, &["generationMs"]))
        && output >= 1.
        && ms >= 250.
    {
        segments.push(format!("{} tok/s", (output / (ms / 1000.)).round()));
    }
    let (read, write) = (number(&usage, keys_read), number(&usage, keys_write));
    if read.is_some() || write.is_some() {
        segments.push(format!("{} {}", compact_tokens(read.unwrap_or(0.) + write.unwrap_or(0.)), if zh { "缓存" } else { "cache" }));
    }
    segments
}

impl Turn {
    pub fn live(&self) -> bool {
        self.status.as_deref() == Some("inProgress") || self.fold.as_ref().is_some_and(|fold| fold.running)
    }
}

/// `codexTranscript.ts::isTurnBoundary`: a user or system record, or one carrying a status part.
fn is_boundary(item: &ChatItem) -> bool {
    item.role == "user" || item.role == "system" || item.parts.iter().any(|part| part.kind == "status")
}

fn is_user(item: &ChatItem) -> bool {
    item.role == "user"
}

/// Where each turn starts in `items`, as `groupCodexTranscript` groups them: a boundary record starts a turn, and so
/// does a record whose `turnId` differs from the turn's agent records (or that has none). Unlike the app, a user
/// message and the agent records that answer it are one turn here, so its bubble and its work stay one list item.
pub fn turn_starts(items: &[ChatItem]) -> Vec<usize> {
    let mut starts: Vec<usize> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(&start) = starts.last() else {
            starts.push(index);
            continue;
        };
        if is_boundary(item) {
            starts.push(index);
            continue;
        }
        // The turn's first agent record decides its turnId; a user record that opened it does not.
        let first_agent = if is_user(&items[start]) { start + 1 } else { start };
        let joins = first_agent == index
            || (item.turn_id.is_some() && items.get(first_agent).is_some_and(|first| !is_boundary(first) && first.turn_id == item.turn_id));
        if !joins {
            starts.push(index);
        }
    }
    starts
}

pub fn segment(items: &[ChatItem], zh: bool) -> Vec<Turn> {
    let starts = turn_starts(items);
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| build_turn(&items[start..starts.get(n + 1).copied().unwrap_or(items.len())], zh))
        .collect()
}

fn text_of(part: &ChatPart) -> Option<&str> {
    (part.kind == "text").then_some(part.text.as_deref()).flatten().filter(|text| !text.trim().is_empty())
}

/// A plan-usage card is a text part with `data.kind == "plan"`; it is not prose.
fn is_card(part: &ChatPart) -> bool {
    part.data.as_ref().and_then(|data| data.get("kind")).and_then(|kind| kind.as_str()) == Some("plan")
}

pub fn build_turn(items: &[ChatItem], zh: bool) -> Turn {
    let first = &items[0];
    let user = is_user(first).then(|| {
        first.parts.iter().filter_map(text_of).collect::<Vec<_>>().join("\n")
    });
    let body = if user.is_some() { &items[1..] } else { items };

    let mut fold = Fold::default();
    let mut process = false;
    let mut read = HashSet::new();
    let mut edited = HashSet::new();
    let mut errors = Vec::new();
    let phased = body.iter().flat_map(|item| &item.parts).any(|part| part.phase.is_some());
    // (item index, text) of every assistant prose part, and the index of the last process part.
    let mut prose: Vec<(usize, &str, Option<&str>)> = Vec::new();
    let mut last_process: Option<usize> = None;
    for (index, item) in body.iter().enumerate() {
        for part in &item.parts {
            match part.kind.as_str() {
                "tool" => {
                    process = true;
                    last_process = Some(index);
                    count_tool(part, &mut fold, &mut read, &mut edited);
                }
                "thinking" => {
                    process = true;
                    fold.thinking += 1;
                    last_process = Some(index);
                }
                "approval" => {
                    process = true;
                    last_process = Some(index);
                }
                "error" => errors.extend(part.text.clone().filter(|text| !text.trim().is_empty())),
                "text" if item.role == "assistant" && !is_card(part) => {
                    if let Some(text) = text_of(part) {
                        prose.push((index, text, part.phase.as_deref()));
                    }
                }
                _ => {}
            }
        }
    }
    fold.explored += read.len();
    fold.edited = edited.len();

    let answer_parts: Vec<&str> = if phased {
        let finals: Vec<&str> = prose.iter().filter(|(_, _, phase)| *phase == Some("final_answer")).map(|(_, text, _)| *text).collect();
        fold.commentary += prose.len() - finals.len();
        finals
    } else {
        let after: Vec<&str> = prose.iter().filter(|(index, _, _)| last_process.is_none_or(|last| *index > last)).map(|(_, text, _)| *text).collect();
        if !after.is_empty() {
            fold.commentary += prose.len() - after.len();
            after
        } else if let Some(&(last_item, _, _)) = prose.last() {
            // All prose precedes the tools: the last prose item is the answer, seated after the fold.
            let seated: Vec<&str> = prose.iter().filter(|(index, _, _)| *index == last_item).map(|(_, text, _)| *text).collect();
            fold.commentary += prose.len() - seated.len();
            seated
        } else {
            Vec::new()
        }
    };

    let settled = body.iter().rev().find(|item| item.turn_status.is_some());
    let status = settled.and_then(|item| item.turn_status.clone());
    fold.running = status.as_deref() == Some("inProgress");
    Turn {
        key: first.id.clone(),
        user,
        fold: (process || fold.commentary > 0).then_some(fold),
        answer: answer_parts.join("\n\n"),
        errors,
        elapsed_ms: body.iter().rev().find_map(|item| item.elapsed_ms),
        model: body.iter().find_map(|item| item.turn_model.clone()),
        status,
        usage: usage_segments(body, zh),
    }
}

fn count_tool(part: &ChatPart, fold: &mut Fold, read: &mut HashSet<String>, edited: &mut HashSet<String>) {
    if matches!(part.status.as_deref(), Some("failed" | "error")) {
        fold.failed += 1;
    }
    if matches!(part.status.as_deref(), Some("running" | "inProgress" | "pending" | "started")) {
        fold.running = true;
    }
    let name = part.tool_name.as_deref().unwrap_or_default().to_ascii_lowercase();
    let data = part.data.as_ref();
    let text = |value: Option<&serde_json::Value>, key: &str| value.and_then(|v| v.get(key)).and_then(|v| v.as_str()).map(str::to_owned);
    let normalize = |path: String| path.replace('\\', "/").to_ascii_lowercase();
    let argument = |keys: &[&str]| -> Option<String> {
        let data = data?;
        for scope in [Some(data), data.get("input"), data.get("arguments"), data.get("args")].into_iter().flatten() {
            for key in keys {
                if let Some(value) = scope.get(*key).and_then(|value| value.as_str()) {
                    return Some(normalize(value.to_owned()));
                }
            }
        }
        None
    };
    let path = || argument(&["file_path", "filePath", "path", "filename"]);

    // `delegation.ts::delegationTool`: ThreadTerm's own MCP delegation tools.
    let delegation = if text(data, "server").as_deref() == Some("threadterm") {
        text(data, "tool")
    } else {
        name.strip_prefix("mcp__").unwrap_or(&name).strip_prefix("threadterm__").map(str::to_owned)
    };
    if let Some(tool) = delegation.filter(|tool| tool.starts_with("delegate_")) {
        if tool == "delegate_start" {
            fold.delegates += 1;
        } else {
            fold.followed_delegates += 1;
        }
        return;
    }
    // `toolView.ts`: Codex parses a command into steps; reads and searches count as such, anything else as a command.
    if let Some(actions) = data.and_then(|d| d.get("commandActions")).and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
        let kind = |action: &serde_json::Value| action.get("type").and_then(|v| v.as_str()).unwrap_or_default().to_owned();
        if actions.iter().any(|action| !matches!(kind(action).as_str(), "read" | "search" | "listFiles")) {
            fold.ran += 1;
            return;
        }
        if actions.iter().any(|action| kind(action) == "search") {
            fold.searched += 1;
        }
        let looks: Vec<&serde_json::Value> = actions.iter().filter(|action| kind(action) != "search").collect();
        let mut named = false;
        for look in &looks {
            if let Some(target) = text(Some(look), "path").or_else(|| text(Some(look), "name")) {
                read.insert(normalize(target));
                named = true;
            }
        }
        if !looks.is_empty() && !named {
            fold.explored += 1;
        }
        return;
    }
    if name == "mcptoolcall" || data.is_some_and(|d| d.get("server").is_some()) {
        fold.other += 1;
    } else if name.contains("patch") || name.contains("edit") || name.contains("write") || name == "filechange" {
        match path() {
            Some(path) => {
                edited.insert(path);
            }
            None => {
                let files = data.and_then(|data| data.get("changes").or_else(|| data.get("files"))).and_then(|v| v.as_array()).map_or(0, Vec::len);
                for index in 0..files.max(1) {
                    edited.insert(format!("{}#{index}", part.tool_id.as_deref().unwrap_or_default()));
                }
            }
        }
    } else if name.contains("grep") || name.contains("glob") || name.contains("search") || name.starts_with("web") {
        fold.searched += 1;
    } else if name.contains("bash") || name.contains("command") || name.contains("shell") || name.contains("exec") || name.contains("terminal") {
        fold.ran += 1;
    } else if name.contains("read") || name == "view" || name == "open" {
        match path() {
            Some(path) => {
                read.insert(path);
            }
            None => fold.explored += 1,
        }
    } else {
        fold.other += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(value: serde_json::Value) -> ChatItem {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn codex_phases_pick_the_final_answer_and_tool_rows_fold() {
        let items = vec![
            item(json!({"id":"u1","role":"user","parts":[{"type":"text","text":"fix it"}]})),
            item(json!({"id":"a1","role":"assistant","turnId":"t1","parts":[{"type":"text","text":"Looking.","phase":"commentary"}]})),
            item(json!({"id":"t1","role":"tool","turnId":"t1","parts":[{"type":"tool","toolName":"commandExecution","status":"completed"}]})),
            item(json!({"id":"t2","role":"tool","turnId":"t1","parts":[{"type":"tool","toolName":"fileChange","status":"completed","data":{"changes":[{},{}]}}]})),
            item(json!({"id":"a2","role":"assistant","turnId":"t1","parts":[{"type":"text","text":"Done.","phase":"final_answer"}],"turnStatus":"completed","elapsedMs":61000.0})),
        ];
        let turns = segment(&items, true);
        assert_eq!(turns.len(), 1);
        let turn = &turns[0];
        assert_eq!(turn.user.as_deref(), Some("fix it"));
        assert_eq!(turn.answer, "Done.");
        let fold = turn.fold.as_ref().unwrap();
        assert_eq!((fold.ran, fold.edited, fold.commentary), (1, 2, 1));
        assert_eq!(fold.label(true), "运行 1 条命令 · 修改 2 个文件");
        assert!(!turn.live());
    }

    #[test]
    fn prose_before_the_tools_is_seated_after_the_fold() {
        let items = vec![
            item(json!({"id":"u1","role":"user","parts":[{"type":"text","text":"read"}]})),
            item(json!({"id":"a1","role":"assistant","parts":[{"type":"text","text":"Answer."},{"type":"tool","toolName":"Read","data":{"input":{"file_path":"a.rs"}}},{"type":"tool","toolName":"Read","data":{"input":{"file_path":"A.rs"}}}],"turnStatus":"inProgress"})),
        ];
        let turn = &segment(&items, true)[0];
        assert_eq!(turn.answer, "Answer.");
        assert_eq!(turn.fold.as_ref().unwrap().explored, 1);
        assert!(turn.live());
    }

    #[test]
    fn every_user_message_starts_a_turn() {
        let items = vec![
            item(json!({"id":"a0","role":"assistant","parts":[{"type":"text","text":"hello"}]})),
            item(json!({"id":"u1","role":"user","parts":[{"type":"text","text":"one"}]})),
            item(json!({"id":"u2","role":"user","parts":[{"type":"text","text":"two"}]})),
        ];
        let turns = segment(&items, true);
        assert_eq!(turns.iter().map(|turn| turn.key.as_str()).collect::<Vec<_>>(), ["a0", "u1", "u2"]);
        assert_eq!(turns[0].answer, "hello");
    }

    #[test]
    fn codex_command_steps_delegates_and_usage_read_like_the_app() {
        let items = vec![
            item(json!({"id":"u1","role":"user","parts":[{"type":"text","text":"go"}]})),
            item(json!({"id":"a1","role":"assistant","parts":[
                {"type":"tool","toolName":"commandExecution","data":{"commandActions":[{"type":"read","path":"a.rs"},{"type":"read","path":"b.rs"}]}},
                {"type":"tool","toolName":"commandExecution","data":{"commandActions":[{"type":"search","query":"x"}]}},
                {"type":"tool","toolName":"commandExecution","data":{"commandActions":[{"type":"unknown","command":"cargo test"}]}},
                {"type":"tool","toolName":"mcpToolCall","data":{"server":"threadterm","tool":"delegate_start"}},
                {"type":"text","text":"Done.","phase":"final_answer"}],
              "turnStatus":"completed","elapsedMs":70400.0,"turnModel":"gpt-6.1-sol",
              "turnUsage":{"inputTokens":111000,"outputTokens":335,"generationMs":22000,"cacheReadTokens":110500}})),
        ];
        let turn = &segment(&items, true)[0];
        let fold = turn.fold.as_ref().unwrap();
        assert_eq!(fold.label(true), "启动 1 个委派 · 查看 2 个文件 · 搜索 1 次 · 运行 1 条命令");
        assert_eq!(duration(turn.elapsed_ms.unwrap(), true), "用时 1m 10s");
        assert_eq!(duration(31_000., true), "用时 31s");
        assert_eq!(turn.usage, ["111k 输入", "335 输出", "15 tok/s", "110.5k 缓存"]);
    }

    #[test]
    fn a_record_of_another_turn_starts_its_own_turn() {
        let items = vec![
            item(json!({"id":"u1","role":"user","turnId":"t1","parts":[{"type":"text","text":"go"}]})),
            item(json!({"id":"a1","role":"assistant","turnId":"t1","parts":[{"type":"text","text":"Done."}],"turnUsage":{"outputTokens":552}})),
            item(json!({"id":"a2","role":"assistant","turnId":"t2","parts":[],"turnUsage":{"outputTokens":257}})),
        ];
        let turns = segment(&items, true);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].usage, ["552 输出"]);
        assert!(turns[1].user.is_none() && turns[1].answer.is_empty());
    }
}
