//! Chat items → turns, the minimal subset of the renderer's `turnSegments.ts` and `toolActivity.ts` the pilot needs:
//! one turn per user message; its process parts (thinking, tool calls, commentary, approvals) fold into one summary
//! row; its answer prose renders as Markdown after the fold.
//!
//! Answer rule (as `turnSegments.ts`): Codex marks prose with `phase`, so `final_answer` text is the answer. Without
//! phases, the text after the last process part is the answer; when all prose precedes the tools (one growing item,
//! as Claude, pi and Grok record it), the last assistant text item is the answer and is shown after the fold.

use std::collections::HashSet;

use threadterm_client::protocol::{ChatItem, ChatPart, ChatTurnReview, FileReference};

/// An image attached to a user message: inline (`data.images`) or kept by the runtime (`data.imageRefs`, read with
/// `chat.image.read`), as `chatImages.ts` describes.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageRef {
    Inline(String),
    Stored { item_id: String, part: usize, index: usize },
}

impl ImageRef {
    pub fn key(&self) -> String {
        match self {
            ImageRef::Inline(url) => format!("inline:{}:{}", url.len(), &url[url.len().saturating_sub(48)..]),
            ImageRef::Stored { item_id, part, index } => format!("{item_id}:{part}:{index}"),
        }
    }
}

fn images_of(item: &ChatItem) -> Vec<ImageRef> {
    let mut images = Vec::new();
    for part in &item.parts {
        let Some(data) = part.data.as_ref() else { continue };
        if let Some(inline) = data.get("images").and_then(|v| v.as_array()) {
            images.extend(inline.iter().filter_map(|v| v.as_str()).filter(|v| v.starts_with("data:image/")).map(|v| ImageRef::Inline(v.to_owned())));
        }
        if let Some(refs) = data.get("imageRefs").and_then(|v| v.as_array()) {
            images.extend(refs.iter().filter_map(|r| {
                Some(ImageRef::Stored {
                    item_id: r.get("itemId")?.as_str()?.to_owned(),
                    part: r.get("part")?.as_u64()? as usize,
                    index: r.get("index")?.as_u64()? as usize,
                })
            }));
        }
    }
    images
}

/// One row inside an opened activity fold.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// `thinking`, `commentary`, `command`, `read`, `search`, `edit`, `delegate`, `mcp`, `tool` or `approval`.
    pub kind: &'static str,
    pub title: String,
    pub detail: Option<String>,
    /// `running`, `completed`, `failed`, `cancelled` or none.
    pub status: Option<String>,
    /// Provider protocol name, shown in the collapsible tool row.
    pub tool_name: Option<String>,
    /// Resolve the full saved arguments and result only while a disclosure is open.
    pub tool_source: Option<(String, usize)>,
}

/// A request for the user (`ChatApprovalCard.tsx`): a permission with choices, or a question this client cannot answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub approval_id: String,
    pub turn_id: Option<String>,
    pub title: String,
    pub request_type: Option<String>,
    pub command: Option<String>,
    pub choices: Vec<Choice>,
    /// `pending`, `resolved`, `answered`, `dismissed`, `expired`, ….
    pub status: String,
    /// The persisted answer for a resolved question. The renderer keeps the
    /// title and the user's choice together in history.
    pub answer_summary: Option<String>,
    /// A form this client does not render yet (free-form fields, an external URL).
    pub unsupported: bool,
    /// `permission`, `question`, `plan`, `userInput`, `elicitation` or empty.
    pub interaction: String,
    /// A `questions` form (`ChatQuestionCard.tsx`): pick one or several options per question.
    pub questions: Vec<Question>,
    /// The plan text of a plan approval (`PlanApprovalCard.tsx`).
    pub plan: Option<String>,
}

/// A file in the immutable checkpoint range for one completed turn.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangedFile {
    pub path: String,
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

/// The bounded `review.changes` result used by a turn's transcript card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnChanges {
    pub files: Vec<ChangedFile>,
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

impl TurnChanges {
    pub fn from_review(value: &serde_json::Value) -> Option<Self> {
        let files = value.get("files")?.as_array()?;
        let mut paths = HashSet::new();
        let files: Vec<_> = files
            .iter()
            .filter_map(|file| {
                let path = file.get("path")?.as_str()?;
                if path.is_empty() || !paths.insert(path) {
                    return None;
                }
                Some(ChangedFile {
                    path: path.to_owned(),
                    added: file.get("added").and_then(|v| v.as_u64()),
                    removed: file.get("removed").and_then(|v| v.as_u64()),
                })
            })
            .collect();
        let added = files
            .iter()
            .try_fold(0_u64, |total, file| file.added.map(|count| total + count));
        let removed = files
            .iter()
            .try_fold(0_u64, |total, file| file.removed.map(|count| total + count));
        Some(Self {
            files,
            added,
            removed,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<String>,
    pub multi: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// `allow`, `deny`, `cancel` or `other`.
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fold {
    pub steps: Vec<Step>,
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
    pub user_images: Vec<ImageRef>,
    /// Persisted references on the user's message, shown as explicit file chips.
    pub user_references: Vec<FileReference>,
    pub fold: Option<Fold>,
    pub answer: String,
    /// Persisted references on the assistant prose seated as the answer.
    pub answer_references: Vec<FileReference>,
    pub fork_item_id: Option<String>,
    /// A provider status payload, such as the response to Codex `/status`.
    pub status_card: Option<serde_json::Value>,
    pub errors: Vec<String>,
    pub elapsed_ms: Option<f64>,
    pub model: Option<String>,
    /// `inProgress` while the agent works on it.
    pub status: Option<String>,
    /// `turnFooter.ts`: `111k 输入 · 335 输出 · 15 tok/s · 110.5k 缓存`.
    pub usage: Vec<String>,
    /// The provider's turn id (what `chat.cancel` stops).
    pub turn_id: Option<String>,
    /// Captured checkpoints and file count for this turn's review.
    pub review: Option<ChatTurnReview>,
    /// Requests for the user still open in this turn, and decided ones (shown in the fold).
    pub approvals: Vec<Approval>,
}

fn approval(item: &ChatItem, part: &ChatPart, zh: bool) -> Option<Approval> {
    let data = part.data.as_ref()?;
    let text = |key: &str| data.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let approval_id = text("approvalId").or_else(|| data.get("approvalId").map(|v| v.to_string()))?;
    let choices: Vec<Choice> = data
        .get("choices")
        .and_then(|v| v.as_array())
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| {
                    Some(Choice {
                        id: choice.get("choiceId")?.as_str()?.to_owned(),
                        label: choice.get("label")?.as_str()?.to_owned(),
                        kind: choice.get("kind").and_then(|v| v.as_str()).unwrap_or("other").to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // `orderChoices`: allow first, then other, deny, cancel.
    let mut choices = choices;
    let rank = |kind: &str| match kind {
        "allow" => 0,
        "other" => 1,
        "deny" => 2,
        _ => 3,
    };
    choices.sort_by_key(|choice| rank(&choice.kind));
    let request_type = text("requestType");
    let title = text("title").filter(|title| Some(title) != request_type.as_ref()).unwrap_or_else(|| {
        let kind = request_type.clone().unwrap_or_default();
        let (en, cn) = if kind.contains("fileChange") {
            ("Approve file changes", "批准文件修改")
        } else if kind.contains("commandExecution") {
            ("Approve command", "批准命令")
        } else {
            ("Approval required", "需要批准")
        };
        (if zh { cn } else { en }).to_owned()
    });
    let interaction = text("interaction").unwrap_or_default();
    let command = data
        .get("details")
        .and_then(|d| d.get("command").or_else(|| d.get("cmd")))
        .or_else(|| data.get("command"))
        .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))));
    let form = data.get("form");
    let questions: Vec<Question> = form
        .filter(|form| form.get("kind").and_then(|v| v.as_str()) == Some("questions"))
        .and_then(|form| form.get("questions"))
        .and_then(|v| v.as_array())
        .map(|questions| {
            questions
                .iter()
                .filter_map(|q| {
                    Some(Question {
                        id: q.get("id")?.as_str()?.to_owned(),
                        header: q.get("header").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                        question: q.get("question").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                        options: q
                            .get("options")
                            .and_then(|v| v.as_array())
                            .map(|o| o.iter().filter_map(|o| o.get("label").and_then(|l| l.as_str()).map(str::to_owned)).collect())
                            .unwrap_or_default(),
                        multi: q.get("multiSelect").and_then(|v| v.as_bool()).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let form_kind = form.and_then(|f| f.get("kind")).and_then(|v| v.as_str()).unwrap_or_default();
    let unsupported = match interaction.as_str() {
        "plan" => false,
        "question" => form_kind != "questions" || questions.iter().any(|q| q.options.is_empty()),
        "userInput" | "elicitation" => true,
        _ => data.get("submittable").and_then(|v| v.as_bool()) == Some(false),
    };
    Some(Approval {
        approval_id,
        turn_id: item.turn_id.clone().or_else(|| text("turnId")),
        title,
        request_type,
        command,
        unsupported,
        plan: data.get("plan").and_then(|v| v.as_str()).map(str::to_owned),
        questions,
        interaction,
        choices,
        status: part.status.clone().unwrap_or_else(|| "pending".into()),
        answer_summary: data.get("answerSummary").and_then(|summary| {
            summary
                .as_str()
                .map(str::to_owned)
                .or_else(|| {
                    summary.as_object().map(|values| {
                        values
                            .values()
                            .filter_map(|value| value.as_str())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    })
                })
                .filter(|summary| !summary.is_empty())
        }),
    })
}

/// The two blocks behind a tool disclosure, read from the original persisted part.
pub fn tool_blocks(part: &ChatPart, zh: bool) -> Vec<(&'static str, String)> {
    let null = serde_json::Value::Null;
    let data = part.data.as_ref().unwrap_or(&null);
    if data["resultRedacted"].as_bool() == Some(true)
        || part.tool_name.as_deref().is_some_and(|name| name.starts_with("mcp__threadterm__browser_"))
        || (data["server"] == "threadterm" && data["tool"].as_str().is_some_and(|tool| tool.starts_with("browser_")))
    {
        return vec![(if zh { "页面数据" } else { "Page data" },
            data["browserActivity"]["outcome"].as_str().unwrap_or(if zh { "不可用" } else { "Unavailable" }).to_owned())];
    }
    let first = |keys: &[&str]| keys.iter().find_map(|key| data.get(*key).filter(|v| !v.is_null()));
    let output_keys = ["result", "aggregatedOutput", "output", "rawOutput", "content"];
    let args = first(&["input", "arguments", "rawInput", "args"]).cloned().or_else(|| {
        let mut map = data.as_object()?.clone();
        for key in output_keys.iter().chain(["status", "partialResult", "exitCode", "resultRedacted"].iter()) {
            map.remove(*key);
        }
        (!map.is_empty()).then(|| serde_json::Value::Object(map))
    });
    // Main strips control codes from plain transcript output. Use the same
    // policy for every provider's arguments and results, including JSON strings.
    let display = |value: &serde_json::Value| {
        if let Some(text) = value.as_str() {
            return strip_ansi(text);
        }
        fn clean(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::String(text) => *text = strip_ansi(text),
                serde_json::Value::Array(values) => values.iter_mut().for_each(clean),
                serde_json::Value::Object(values) => values.values_mut().for_each(clean),
                _ => {}
            }
        }
        let mut value = value.clone();
        clean(&mut value);
        serde_json::to_string_pretty(&value).unwrap_or_default()
    };
    let mut blocks = Vec::new();
    if let Some(args) = args { blocks.push((if zh { "参数" } else { "Arguments" }, display(&args))); }
    let result = first(&output_keys).or_else(|| data.get("partialResult")).map(display)
        .or_else(|| part.text.as_deref().filter(|v| !v.trim().is_empty()).map(strip_ansi));
    if let Some(result) = result { blocks.push((if zh { "结果" } else { "Result" }, result)); }
    blocks
}

/// Strip CSI, control strings and escape sequences from plain tool output.
fn strip_ansi(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let control = match ch {
            '\u{1b}' => chars.next(),
            '\u{9b}' => Some('['),
            '\u{9d}' => Some(']'),
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => Some('P'),
            _ => {
                clean.push(ch);
                continue;
            }
        };
        match control {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(next) = chars.next() {
                    if matches!(next, '\u{7}' | '\u{9c}') {
                        break;
                    }
                    if next == '\u{1b}' && chars.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            Some(' '..='/') => {
                while chars.next_if(|next| (' '..='/').contains(next)).is_some() {}
                chars.next_if(|next| ('0'..='~').contains(next));
            }
            Some(_) | None => {}
        }
    }
    clean
}

/// The fold row for a tool call: what it did and on what, as `toolActivity.ts::toolEntry` words it (a subset).
fn tool_step(part: &ChatPart, item_id: &str, part_index: usize, zh: bool) -> Step {
    let name = part.tool_name.clone().unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let data = part.data.as_ref();
    let find = |keys: &[&str]| -> Option<String> {
        let data = data?;
        for scope in [Some(data), data.get("input"), data.get("arguments"), data.get("args")].into_iter().flatten() {
            for key in keys {
                if let Some(value) = scope.get(*key) {
                    if let Some(text) = value.as_str() {
                        return Some(text.to_owned());
                    }
                    if let Some(items) = value.as_array() {
                        let joined = items.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" ");
                        if !joined.is_empty() {
                            return Some(joined);
                        }
                    }
                }
            }
        }
        None
    };
    let say = |en: &str, cn: &str| (if zh { cn } else { en }).to_owned();
    let status = part.status.clone().map(|s| match s.as_str() {
        "complete" | "completed" | "success" => "completed".to_owned(),
        "inProgress" | "running" | "pending" | "started" => "running".to_owned(),
        "error" | "failed" => "failed".to_owned(),
        other => other.to_owned(),
    });
    let short = |text: String| {
        let line = text.lines().next().unwrap_or_default().trim().to_owned();
        if line.chars().count() > 120 { format!("{}…", line.chars().take(120).collect::<String>()) } else { line }
    };
    let delegation = data
        .and_then(|d| {
            (d.get("server").and_then(|v| v.as_str()) == Some("threadterm"))
                .then(|| d.get("tool").and_then(|v| v.as_str()).map(str::to_owned))
                .flatten()
        })
        .or_else(|| {
            lower
                .strip_prefix("mcp__")
                .unwrap_or(&lower)
                .strip_prefix("threadterm__")
                .map(str::to_owned)
        });
    let (kind, title, detail) =
        if let Some(tool) = delegation.filter(|t| t.starts_with("delegate_")) {
            let title = match tool.as_str() {
                "delegate_start" => say("Start delegate", "启动委派"),
                "delegate_status" => say("Check delegates", "查看委派状态"),
                "delegate_wait" => say("Wait for delegates", "等待委派"),
                "delegate_result" => say("Read delegate result", "读取委派结果"),
                "delegate_respond" => say("Answer delegate", "答复委派"),
                "delegate_cancel" => say("Stop delegate", "停止委派"),
                _ => tool.clone(),
            };
            (
                "delegate",
                title,
                find(&["title", "task", "prompt"]).map(short),
            )
        } else if lower.contains("command")
            || lower.contains("bash")
            || lower.contains("shell")
            || lower == "exec"
        {
            (
                "command",
                say("Run", "运行"),
                find(&["command", "cmd"]).map(short),
            )
        } else if lower == "mcptoolcall" || data.is_some_and(|d| d.get("server").is_some()) {
            let server = find(&["server"]).unwrap_or_default();
            let tool = find(&["tool"]).unwrap_or(name.clone());
            (
                "mcp",
                if server.is_empty() {
                    tool
                } else {
                    format!("{server}: {tool}")
                },
                None,
            )
        } else if lower.contains("patch")
            || lower.contains("edit")
            || lower.contains("write")
            || lower == "filechange"
        {
            let files = data
                .and_then(|d| d.get("changes").or_else(|| d.get("files")))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.get("path").and_then(|p| p.as_str()).map(str::to_owned))
                        .collect::<Vec<_>>()
                });
            let detail = find(&["file_path", "filePath", "path"])
                .or_else(|| files.filter(|f| !f.is_empty()).map(|f| f.join(", ")));
            ("edit", say("Edit", "编辑"), detail.map(short))
        } else if lower.contains("grep")
            || lower.contains("glob")
            || lower.contains("search")
            || lower.starts_with("web")
        {
            (
                "search",
                say("Search", "搜索"),
                find(&["pattern", "query", "glob", "url"]).map(short),
            )
        } else if lower.contains("read") || lower == "view" || lower == "open" {
            (
                "read",
                say("Read", "读取"),
                find(&["file_path", "filePath", "target_file", "targetFile", "path"]).map(short),
            )
        } else {
            (
                "tool",
                name.clone(),
                find(&["title", "description"]).map(short),
            )
        };
    Step {
        kind,
        title,
        detail,
        status,
        tool_name: Some(name),
        tool_source: Some((item_id.to_owned(), part_index)),
    }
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
    let part = items.iter().flat_map(|item| &item.parts).rfind(|part| part.kind == "usage").and_then(|part| part.data.clone());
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

const MAX_FILE_REFERENCES: usize = 32;
const MAX_FILE_REFERENCE_PATH: usize = 16 * 1024;
const MAX_FILE_POSITION: u32 = 1_000_000;

fn persisted_file_references<'a>(parts: impl IntoIterator<Item = &'a ChatPart>) -> Vec<FileReference> {
    let mut references = Vec::new();
    for reference in parts
        .into_iter()
        .flat_map(|part| part.file_references.iter())
        .take(256)
    {
        let valid_position = |position: Option<u32>| position.is_none_or(|value| (1..=MAX_FILE_POSITION).contains(&value));
        if reference.path.trim().is_empty()
            || reference.path.len() > MAX_FILE_REFERENCE_PATH
            || reference.path.chars().any(char::is_control)
            || !valid_position(reference.line)
            || !valid_position(reference.column)
            || references.contains(reference)
        {
            continue;
        }
        references.push(reference.clone());
        if references.len() == MAX_FILE_REFERENCES {
            break;
        }
    }
    references
}

pub fn build_turn(items: &[ChatItem], zh: bool) -> Turn {
    let mut steps: Vec<Step> = Vec::new();
    let mut approvals: Vec<Approval> = Vec::new();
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
        for (part_index, part) in item.parts.iter().enumerate() {
            match part.kind.as_str() {
                "tool" => {
                    process = true;
                    last_process = Some(index);
                    count_tool(part, &mut fold, &mut read, &mut edited);
                    steps.push(tool_step(part, &item.id, part_index, zh));
                }
                "thinking" => {
                    process = true;
                    fold.thinking += 1;
                    last_process = Some(index);
                    if let Some(text) = part.text.as_deref().filter(|t| !t.trim().is_empty()) {
                        steps.push(Step { kind: "thinking", title: if zh { "思考".into() } else { "Thinking".into() }, detail: Some(text.trim().to_owned()), status: None, tool_name: None, tool_source: None });
                    }
                }
                "approval" => {
                    process = true;
                    last_process = Some(index);
                    if let Some(request) = approval(item, part, zh) {
                        approvals.retain(|old| old.approval_id != request.approval_id);
                        approvals.push(request);
                    }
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

    // Commentary (prose that is not the answer) is listed in the fold where it was said.
    let commentary_of = |answer: &[&str]| -> Vec<Step> {
        prose
            .iter()
            .filter(|(_, text, _)| !answer.contains(text))
            .map(|(_, text, _)| Step { kind: "commentary", title: if zh { "说明".into() } else { "Note".into() }, detail: Some(text.trim().to_owned()), status: None, tool_name: None, tool_source: None })
            .collect()
    };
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

    let status_card = body
        .iter()
        .flat_map(|item| item.parts.iter())
        .rev()
        .find(|part| part.kind == "status")
        .and_then(|part| part.data.clone());
    let settled = body.iter().rev().find(|item| item.turn_status.is_some());
    let status = settled.and_then(|item| item.turn_status.clone());
    fold.running = status.as_deref() == Some("inProgress");
    steps.extend(commentary_of(&answer_parts));
    fold.steps = steps;
    Turn {
        key: first.id.clone(),
        user_images: if is_user(first) { images_of(first) } else { Vec::new() },
        user_references: if is_user(first) {
            persisted_file_references(&first.parts)
        } else {
            Vec::new()
        },
        user,
        fold: (process || fold.commentary > 0).then_some(fold),
        fork_item_id: body.iter().rev().find(|item| {
            item.role == "assistant"
                && (status.as_deref() == Some("completed") || (status.is_none() && item.turn_origin.as_deref() == Some("history")))
                && !item.parts.iter().any(|p| matches!(p.status.as_deref(), Some("streaming" | "running" | "pending")))
                && item.parts.iter().any(|p| p.kind == "text" && p.phase.as_deref() != Some("commentary")
                    && p.text.as_deref().is_some_and(|text| answer_parts.contains(&text)))
        }).map(|item| item.id.clone()),
        answer: answer_parts.join("\n\n"),
        answer_references: persisted_file_references(
            body.iter()
                .filter(|item| item.role == "assistant")
                .flat_map(|item| item.parts.iter())
                .filter(|part| {
                    part.kind == "text"
                        && !is_card(part)
                        && part.text.as_deref().is_some_and(|text| answer_parts.contains(&text))
                }),
        ),
        status_card,
        errors,
        elapsed_ms: body.iter().rev().find_map(|item| item.elapsed_ms),
        model: body.iter().find_map(|item| item.turn_model.clone()),
        status,
        usage: usage_segments(body, zh),
        turn_id: body.iter().rev().find_map(|item| item.turn_id.clone()),
        review: body.iter().rev().find_map(|item| item.turn_review.clone()),
        approvals,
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

    #[test]
    fn approvals_and_steps_are_kept_for_the_card_and_the_open_fold() {
        let items = vec![
            item(json!({"id":"u1","role":"user","turnId":"t","parts":[{"type":"text","text":"run it"}]})),
            item(json!({"id":"a1","role":"assistant","turnId":"t","turnStatus":"inProgress","parts":[
                {"type":"tool","toolName":"commandExecution","status":"inProgress","data":{"command":"npm test"}},
                {"type":"approval","approvalId":"ap1","status":"pending","data":{"approvalId":"ap1","requestType":"commandExecution",
                  "choices":[{"choiceId":"deny","label":"Deny","kind":"deny","scope":"once"},{"choiceId":"ok","label":"Allow","kind":"allow","scope":"once"}]}}]})),
        ];
        let turn = &segment(&items, true)[0];
        assert_eq!(turn.turn_id.as_deref(), Some("t"));
        let request = &turn.approvals[0];
        assert_eq!((request.title.as_str(), request.status.as_str()), ("批准命令", "pending"));
        assert_eq!(request.choices.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["ok", "deny"]);
        let step = &turn.fold.as_ref().unwrap().steps[0];
        assert_eq!((step.kind, step.detail.as_deref(), step.status.as_deref()), ("command", Some("npm test"), Some("running")));
    }

    #[test]
    fn tool_disclosures_keep_arguments_and_results_and_respect_redaction() {
        let saved = item(json!({"id":"a","role":"assistant","parts":[{"type":"tool","toolName":"read_file","data":{"arguments":{"path":"README.md"},"result":"contents"}}]}));
        let mut part = saved.parts[0].clone();
        let blocks = super::tool_blocks(&part, false);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].1.contains("README.md"));
        assert_eq!(blocks[1], ("Result", "contents".to_owned()));
        part.data.as_mut().unwrap()["resultRedacted"] = json!(true);
        assert_eq!(super::tool_blocks(&part, false)[0], ("Page data", "Unavailable".to_owned()));
    }

    #[test]
    fn tool_disclosures_strip_terminal_escape_sequences_from_every_output_path() {
        let saved = item(json!({"id":"a","role":"assistant","parts":[
            {"type":"tool","toolName":"command","data":{"arguments":"\u{1b}[1mrun\u{1b}[0m","result":"\u{1b}[32mok\u{1b}[0m\n\u{1b}]0;title\u{7}done"}},
            {"type":"tool","toolName":"command","text":"\u{1b}[31mfailed\u{1b}[0m"}
        ]}));
        let first = super::tool_blocks(&saved.parts[0], false);
        assert_eq!(first[0].1, "run");
        assert_eq!(first[1].1, "ok\ndone");
        assert_eq!(super::tool_blocks(&saved.parts[1], false)[0].1, "failed");
        assert_eq!(super::strip_ansi("before\u{1b}["), "before");
    }

    #[test]
    fn tool_steps_use_an_action_and_target_instead_of_protocol_names() {
        let saved = item(json!({"id":"a","role":"assistant","parts":[
            {"type":"tool","toolName":"read_file","data":{"arguments":{"path":"README.md"}}},
            {"type":"tool","toolName":"commandExecution","data":{"command":"npm test"}},
            {"type":"tool","toolName":"fileChange","data":{"changes":[{"path":"auth.ts"}]}}
        ]}));
        let turns = segment(&[saved], true);
        let steps = &turns[0].fold.as_ref().unwrap().steps;
        assert_eq!((steps[0].title.as_str(), steps[0].detail.as_deref()), ("读取", Some("README.md")));
        assert_eq!((steps[1].title.as_str(), steps[1].detail.as_deref()), ("运行", Some("npm test")));
        assert_eq!((steps[2].title.as_str(), steps[2].detail.as_deref()), ("编辑", Some("auth.ts")));
    }

    #[test]
    fn grok_read_target_and_resolved_question_answer_are_preserved() {
        let saved = item(json!({"id":"a","role":"assistant","parts":[
            {"type":"tool","toolName":"Read","data":{"arguments":{"target_file":"README.md"}}},
            {"type":"approval","approvalId":"q","status":"answered","data":{"approvalId":"q","interaction":"question","answerSummary":{"q0":"浏览器 mock"},"form":{"kind":"questions","questions":[{"id":"q0","question":"选择模式","options":[{"label":"浏览器 mock"}]}]}}}
        ]}));
        let turn = &segment(&[saved], true)[0];
        assert_eq!(
            turn.fold.as_ref().unwrap().steps[0].detail.as_deref(),
            Some("README.md")
        );
        assert_eq!(
            turn.approvals[0].answer_summary.as_deref(),
            Some("浏览器 mock")
        );
    }

    #[test]
    fn turn_changes_preserve_unknown_line_totals() {
        let value = json!({"files":[
            {"path":"src/main.rs","added":4,"removed":1},
            {"path":"image.png","binary":true},
            {"path":"src/main.rs","added":4,"removed":1},
            {"path":"unknown.txt"}
        ]});
        let changes = TurnChanges::from_review(&value).unwrap();
        assert_eq!(changes.files.len(), 3);
        assert_eq!(changes.files[1].added, None);
        assert_eq!(changes.added, None);
        assert_eq!(changes.removed, None);
    }

    #[test]
    fn captured_turn_review_stays_with_its_turn() {
        let saved = item(json!({"id":"a","role":"assistant","turnId":"t","turnReview":{
            "from":"checkpoint-before","to":"checkpoint-after","fileCount":3
        },"parts":[]}));
        let turns = segment(&[saved], true);
        let review = turns[0].review.as_ref().unwrap();
        assert_eq!((review.from.as_str(), review.to.as_str(), review.file_count), ("checkpoint-before", "checkpoint-after", 3));
    }

    #[test]
    fn question_forms_and_plans_are_answerable_here() {
        let items = vec![
            item(json!({"id":"u1","role":"user","turnId":"t","parts":[{"type":"text","text":"ask me"}]})),
            item(json!({"id":"a1","role":"assistant","turnId":"t","parts":[
                {"type":"approval","approvalId":"q1","status":"pending","data":{"approvalId":"q1","interaction":"question","choices":[],
                  "form":{"kind":"questions","questions":[{"id":"color","question":"Which colour?","options":[{"label":"Red"},{"label":"Blue"}],"multiSelect":false,"allowOther":false,"secret":false}]}}},
                {"type":"approval","approvalId":"p1","status":"pending","data":{"approvalId":"p1","interaction":"plan","plan":"1. Do it","choices":[]}},
                {"type":"approval","approvalId":"f1","status":"pending","data":{"approvalId":"f1","interaction":"question","choices":[],"form":{"kind":"url","message":"Sign in","url":"https://x"}}}]})),
        ];
        let turn = &segment(&items, true)[0];
        let question = &turn.approvals[0];
        assert!(!question.unsupported);
        assert_eq!(question.questions[0].options, ["Red", "Blue"]);
        assert_eq!(turn.approvals[1].plan.as_deref(), Some("1. Do it"));
        assert!(turn.approvals[2].unsupported);
    }

    #[test]
    fn status_parts_are_retained_for_the_transcript_card() {
        let turns = segment(
            &[item(json!({
                "id":"status",
                "role":"assistant",
                "parts":[{"type":"status","data":{"model":"gpt-6.1-sol","rateLimits":[{"limitName":"Pro","primary":{"usedPercent":40}}]}}]
            }))],
            true,
        );
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].status_card.as_ref().unwrap()["model"], "gpt-6.1-sol");
    }

    #[test]
    fn fork_uses_the_final_completed_assistant_item() {
        let turns = segment(&[
            item(json!({"id":"user","role":"user","parts":[{"type":"text","text":"go"}]})),
            item(json!({"id":"draft","role":"assistant","turnId":"t","parts":[{"type":"text","text":"working","phase":"commentary"}]})),
            item(json!({"id":"final","role":"assistant","turnId":"t","turnStatus":"completed","parts":[{"type":"text","text":"done","phase":"final_answer"}]})),
        ], true);
        assert_eq!(turns[0].fork_item_id.as_deref(), Some("final"));
    }

    #[test]
    fn persisted_file_references_follow_user_and_final_answer_parts() {
        let turns = segment(&[
            item(json!({"id":"user","role":"user","parts":[{
                "type":"text","text":"Review the files.",
                "fileReferences":[{"path":"src/lib.rs","line":12},{"path":"src/lib.rs","line":12},{"path":"bad\u{0000}.rs"},{"path":"legacy.rs","line":"malformed"}]
            }]})),
            item(json!({"id":"answer","role":"assistant","turnStatus":"completed","parts":[
                {"type":"text","text":"I changed it.","phase":"final_answer","fileReferences":[{"path":"src/lib.rs","line":12},{"path":"src/main.rs","line":8,"column":3}]},
                {"type":"text","text":"A note.","phase":"commentary","fileReferences":[{"path":"notes.md","line":1}]}
            ]})),
        ], false);
        let turn = &turns[0];
        assert_eq!(turn.user_references.len(), 1);
        assert_eq!(turn.user_references[0].path, "src/lib.rs");
        assert_eq!(turn.answer_references.len(), 2);
        assert_eq!(turn.answer_references[1].column, Some(3));
    }
}
