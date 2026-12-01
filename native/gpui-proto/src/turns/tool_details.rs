//! Provider-tolerant projection for the details behind one tool activity row.
//!
//! Provider `data` is intentionally opaque on the wire. Keep its aliases and
//! unsafe payload handling here so the chat drawing code only renders a bounded,
//! display-ready model.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use threadterm_client::protocol::ChatPart;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolKind {
    Command,
    FileChange,
    Image,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OutputState {
    Waiting,
    Empty,
    Present,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToolFile {
    pub path: String,
    pub operation: Option<String>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    /// A patch included by this call. A turn checkpoint is deliberately not
    /// represented here, because it is a separate, frozen source of truth.
    pub patch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToolImageRef {
    pub item_id: String,
    pub part: usize,
    pub index: usize,
    pub mime: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ToolImage {
    /// Kept opaque to text/JSON rendering and handed only to the existing image decoder.
    Inline(String),
    Stored(ToolImageRef),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToolDetails {
    pub kind: ToolKind,
    pub redacted: bool,
    pub arguments: Option<String>,
    pub command: Option<String>,
    pub output: Option<String>,
    pub output_state: OutputState,
    pub exit_code: Option<i64>,
    pub files: Vec<ToolFile>,
    pub images: Vec<ToolImage>,
    /// Scalar fields are useful before a user elects to open the full JSON.
    pub fields: Vec<(String, String)>,
    /// Readable JSON for structured and unknown results. Binary data is omitted.
    pub json: Option<String>,
}

const OUTPUT_KEYS: &[&str] = &[
    "result",
    "aggregatedOutput",
    "output",
    "rawOutput",
    "content",
];
const INPUT_KEYS: &[&str] = &["input", "arguments", "rawInput", "args"];

pub(crate) fn project_tool_details(part: &ChatPart) -> ToolDetails {
    let null = Value::Null;
    let data = part.data.as_ref().unwrap_or(&null);
    if is_redacted_data(part, data) {
        return ToolDetails {
            kind: ToolKind::Other,
            redacted: true,
            arguments: None,
            command: None,
            output: data
                .pointer("/browserActivity/outcome")
                .and_then(Value::as_str)
                .filter(|outcome| {
                    matches!(
                        *outcome,
                        "allowed"
                            | "completed"
                            | "running"
                            | "inProgress"
                            | "failed"
                            | "cancelled"
                            | "outcome_unknown"
                    )
                })
                .map(str::to_owned),
            output_state: OutputState::Present,
            exit_code: None,
            files: Vec::new(),
            images: data
                .pointer("/browserActivity/thumbnail")
                .and_then(Value::as_str)
                .filter(|url| url.starts_with("data:image/jpeg;base64,"))
                .map(|url| ToolImage::Inline(url.to_owned()))
                .into_iter()
                .collect(),
            fields: Vec::new(),
            json: None,
        };
    }

    let images = image_refs(data);
    let kind = tool_kind(part, data, !images.is_empty());
    let command = find_text(data, &["command", "cmd", "script"]).or_else(|| {
        (kind == ToolKind::Command)
            .then(|| first(data, INPUT_KEYS).and_then(text_value))
            .flatten()
    });
    let output_value = if is_running(part) {
        data.get("partialResult")
            .filter(|value| !value.is_null())
            .or_else(|| first(data, OUTPUT_KEYS))
    } else {
        first(data, OUTPUT_KEYS)
            .or_else(|| data.get("partialResult").filter(|value| !value.is_null()))
    }
    .or_else(|| {
        data.pointer("/state/output")
            .filter(|value| !value.is_null())
    });
    let output = output_value
        .map(|value| {
            if kind == ToolKind::Command
                && let Some(text) = command_output(value, 0)
            {
                return text;
            }
            display_value(value)
        })
        .or_else(|| {
            part.text
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .filter(|text| !is_binary_text(text))
                .map(strip_ansi)
        });
    let output_state = match output.as_deref() {
        Some(text) if !text.trim().is_empty() => OutputState::Present,
        _ if is_running(part) => OutputState::Waiting,
        _ => OutputState::Empty,
    };
    let json_value = output_value.filter(|value| !value.is_string()).or_else(|| {
        (kind == ToolKind::Other && output_value.is_none() && part.text.is_none())
            .then(|| data)
            .filter(|value| {
                value.as_object().is_some_and(|map| !map.is_empty())
                    || value.as_array().is_some_and(|items| !items.is_empty())
            })
    });

    ToolDetails {
        kind,
        redacted: false,
        arguments: first(data, INPUT_KEYS)
            .map(display_value)
            .or_else(|| command.clone()),
        command,
        output,
        output_state,
        exit_code: (kind == ToolKind::Command)
            .then(|| exit_code(data))
            .flatten(),
        files: files(data, &part.file_references),
        images,
        fields: scalar_fields(json_value.unwrap_or(data)),
        json: json_value.map(display_value),
    }
}

fn command_output(value: &Value, depth: usize) -> Option<String> {
    if depth >= 6 {
        return None;
    }
    let collect = |values: Vec<&Value>| {
        let output: Vec<_> = values
            .into_iter()
            .filter_map(|value| command_output(value, depth + 1))
            .collect();
        (!output.is_empty()).then(|| output.join("\n"))
    };
    match value {
        Value::String(text) => Some(if is_binary_text(text) {
            String::new()
        } else {
            strip_ansi(text)
        }),
        Value::Array(values) => collect(values.iter().collect()),
        Value::Object(_) => {
            let text = first(value, &["text", "content", "output"]);
            if let Some(text) = text {
                return command_output(text, depth + 1);
            }
            collect(
                ["stdout", "stderr"]
                    .iter()
                    .filter_map(|key| value.get(*key))
                    .collect(),
            )
        }
        _ => None,
    }
}

pub(super) fn exit_code(data: &Value) -> Option<i64> {
    first(data, &["exitCode", "exit_code", "code"])
        .or_else(|| data.pointer("/state/metadata/exit"))
        .or_else(|| {
            data.get("result")
                .and_then(|value| first(value, &["exitCode", "exit_code"]))
        })
        .and_then(Value::as_i64)
}

/// Collapse stale repeats of the same `toolId` without moving a tool row.
/// The first occurrence determines the row's position and the final occurrence
/// supplies its state and data. Parts without an id remain distinct.
#[cfg(test)]
fn folded_tool_parts(parts: &[ChatPart]) -> Vec<&ChatPart> {
    folded_tool_part_indices(parts)
        .into_iter()
        .map(|(_, final_index)| &parts[final_index])
        .collect()
}

/// Returns `(row_index, current_index)` for unique tool rows. The first index
/// remains the stable disclosure key while the second identifies the latest
/// persisted part to draw and expand.
pub(crate) fn folded_tool_part_indices(parts: &[ChatPart]) -> Vec<(usize, usize)> {
    let mut last = HashMap::new();
    for (index, part) in parts.iter().enumerate() {
        if part.kind == "tool" {
            if let Some(id) = part.tool_id.as_deref().filter(|id| !id.is_empty()) {
                last.insert(id, index);
            }
        }
    }
    let mut emitted = HashSet::new();
    let mut out = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        if part.kind != "tool" {
            continue;
        }
        let Some(id) = part.tool_id.as_deref().filter(|id| !id.is_empty()) else {
            out.push((index, index));
            continue;
        };
        if emitted.insert(id) {
            out.push((index, last[id]));
        }
    }
    out
}

/// Detect redaction before collapsed-row labels or details can read unsafe data.
pub(super) fn is_redacted(part: &ChatPart) -> bool {
    is_redacted_data(part, part.data.as_ref().unwrap_or(&Value::Null))
}

fn is_redacted_data(part: &ChatPart, data: &Value) -> bool {
    data.get("resultRedacted").and_then(Value::as_bool) == Some(true)
        || part
            .tool_name
            .as_deref()
            .is_some_and(|name| name.starts_with("mcp__threadterm__browser_"))
        || (data.get("server").and_then(Value::as_str) == Some("threadterm")
            && data
                .get("tool")
                .and_then(Value::as_str)
                .is_some_and(|tool| tool.starts_with("browser_")))
}

fn tool_kind(part: &ChatPart, data: &Value, has_images: bool) -> ToolKind {
    let name = part
        .tool_name
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.contains("command")
        || name.contains("bash")
        || name.contains("shell")
        || name == "exec"
        || find_text(data, &["command", "cmd", "script"]).is_some()
    {
        ToolKind::Command
    } else if name.contains("patch")
        || name.contains("edit")
        || name.contains("write")
        || name == "filechange"
        || [
            data,
            &data["partialResult"],
            &data["result"],
            &data["output"],
            &data["content"],
        ]
        .into_iter()
        .any(|scope| {
            scope.get("changes").is_some_and(Value::is_array)
                || scope.get("edits").is_some_and(Value::is_array)
                || scope
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["type"] == "diff"))
        })
        || data.get("files").is_some_and(Value::is_array)
    {
        ToolKind::FileChange
    } else if has_images {
        ToolKind::Image
    } else {
        ToolKind::Other
    }
}

fn is_running(part: &ChatPart) -> bool {
    matches!(
        part.status.as_deref(),
        Some("running" | "inProgress" | "pending" | "started")
    )
}

fn first<'a>(data: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|key| data.get(*key).filter(|value| !value.is_null()))
}

fn find_text(data: &Value, keys: &[&str]) -> Option<String> {
    for scope in [
        Some(data),
        data.get("input"),
        data.get("arguments"),
        data.get("rawInput"),
        data.get("args"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(text) = first(scope, keys).and_then(text_value) {
            return Some(text);
        }
    }
    None
}

fn text_value(value: &Value) -> Option<String> {
    let text = if let Some(text) = value.as_str() {
        strip_ansi(text)
    } else {
        value
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?
            .join(" ")
    };
    (!text.trim().is_empty()).then_some(text)
}

fn files(data: &Value, references: &[threadterm_client::protocol::FileReference]) -> Vec<ToolFile> {
    let mut seen = HashMap::<String, usize>::new();
    let mut files = Vec::new();
    let push = |path: Option<&str>,
                source: Option<&Value>,
                files: &mut Vec<ToolFile>,
                seen: &mut HashMap<String, usize>| {
        let Some(path) = path.filter(|path| !path.trim().is_empty()) else {
            return;
        };
        let read = |keys: &[&str]| source.and_then(|value| first(value, keys));
        let file = ToolFile {
            path: path.to_owned(),
            operation: read(&["operation", "action", "kind", "type"])
                .and_then(|kind| {
                    kind.as_str()
                        .or_else(|| kind.get("type").and_then(Value::as_str))
                })
                .map(str::to_owned),
            additions: read(&["additions", "added", "linesAdded"]).and_then(Value::as_u64),
            deletions: read(&["deletions", "deleted", "removed", "linesDeleted"])
                .and_then(Value::as_u64),
            patch: read(&["patch", "diff"])
                .and_then(Value::as_str)
                .map(strip_ansi),
        };
        if let Some(index) = seen.get(path) {
            let saved = &mut files[*index];
            saved.operation = saved.operation.take().or(file.operation);
            saved.additions = saved.additions.or(file.additions);
            saved.deletions = saved.deletions.or(file.deletions);
            saved.patch = saved.patch.take().or(file.patch);
        } else {
            seen.insert(path.to_owned(), files.len());
            files.push(file);
        }
    };
    for reference in references {
        push(Some(&reference.path), None, &mut files, &mut seen);
    }
    for scope in std::iter::once(data).chain(
        ["partialResult", "result", "output", "content"]
            .into_iter()
            .filter_map(|key| data.get(key)),
    ) {
        if let Some(changes) = scope.as_array() {
            for change in changes
                .iter()
                .filter(|change| change.get("type").and_then(Value::as_str) == Some("diff"))
            {
                push(
                    change.get("path").and_then(Value::as_str),
                    Some(change),
                    &mut files,
                    &mut seen,
                );
            }
        }
        for key in ["changes", "files", "edits"] {
            if let Some(changes) = scope.get(key).and_then(Value::as_array) {
                for change in changes {
                    push(
                        first(
                            change,
                            &["path", "filePath", "file_path", "targetFile", "target_file"],
                        )
                        .and_then(Value::as_str),
                        Some(change),
                        &mut files,
                        &mut seen,
                    );
                }
            }
        }
        push(
            find_text(
                scope,
                &["path", "filePath", "file_path", "targetFile", "target_file"],
            )
            .as_deref(),
            Some(scope),
            &mut files,
            &mut seen,
        );
    }
    files
}

fn image_refs(data: &Value) -> Vec<ToolImage> {
    let mut images = Vec::new();
    let mut inline = HashSet::new();
    let mut stored = HashSet::new();
    for key in ["images", "imageRefs", "partialResult"]
        .into_iter()
        .chain(OUTPUT_KEYS.iter().copied())
    {
        if let Some(value) = data.get(key) {
            collect_images(value, 0, &mut images, &mut inline, &mut stored);
        }
    }
    images
}

fn collect_images(
    value: &Value,
    depth: usize,
    images: &mut Vec<ToolImage>,
    inline: &mut HashSet<String>,
    stored: &mut HashSet<(String, usize, usize)>,
) {
    if depth > 6 || images.len() >= 4 {
        return;
    }
    match value {
        Value::String(data_url)
            if data_url.starts_with("data:image/") && data_url.len() <= 7 * 1024 * 1024 =>
        {
            if inline.insert(data_url.clone()) {
                images.push(ToolImage::Inline(data_url.clone()));
            }
        }
        Value::Array(values) => values
            .iter()
            .for_each(|value| collect_images(value, depth + 1, images, inline, stored)),
        Value::Object(values) => {
            if values.get("type").and_then(Value::as_str) == Some("image")
                && let Some(mime) = values
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .filter(|mime| mime.starts_with("image/"))
                && let Some(bytes) = values
                    .get("data")
                    .and_then(Value::as_str)
                    .filter(|data| data.len() <= 7 * 1024 * 1024 && !data.starts_with("data:"))
            {
                let data_url = format!("data:{mime};base64,{bytes}");
                if inline.insert(data_url.clone()) {
                    images.push(ToolImage::Inline(data_url));
                }
                return;
            }
            if let (Some(item_id), Some(part), Some(index)) = (
                values.get("itemId").and_then(Value::as_str),
                values.get("part").and_then(Value::as_u64),
                values.get("index").and_then(Value::as_u64),
            ) {
                let key = (item_id.to_owned(), part as usize, index as usize);
                if stored.insert(key.clone()) {
                    images.push(ToolImage::Stored(ToolImageRef {
                        item_id: key.0,
                        part: key.1,
                        index: key.2,
                        mime: values
                            .get("mime")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    }));
                }
            }
            values
                .values()
                .for_each(|value| collect_images(value, depth + 1, images, inline, stored));
        }
        _ => {}
    }
}

fn scalar_fields(value: &Value) -> Vec<(String, String)> {
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    object
        .iter()
        .filter_map(|(key, value)| match value {
            Value::String(text) if !is_binary_key(key) && !is_binary_text(text) => {
                Some((key.clone(), strip_ansi(text)))
            }
            Value::Number(number) => Some((key.clone(), number.to_string())),
            Value::Bool(value) => Some((key.clone(), value.to_string())),
            _ => None,
        })
        .take(12)
        .collect()
}

fn display_value(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return if is_binary_text(text) {
            String::new()
        } else {
            strip_ansi(text)
        };
    }
    let mut clean = value.clone();
    clean_value(&mut clean);
    serde_json::to_string_pretty(&clean).unwrap_or_default()
}

fn clean_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            *text = if is_binary_text(text) {
                String::new()
            } else {
                strip_ansi(text)
            }
        }
        Value::Array(values) => values.iter_mut().for_each(clean_value),
        Value::Object(values) => {
            if values.get("type").and_then(Value::as_str) == Some("image")
                || values.get("encoding").and_then(Value::as_str) == Some("base64")
            {
                values.remove("data");
            }
            values.retain(|key, value| {
                !is_binary_key(key) && !value.as_str().is_some_and(is_binary_text)
            });
            values.values_mut().for_each(clean_value);
        }
        _ => {}
    }
}

fn is_binary_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.contains("base64") || key == "binary" || key == "imagedata" || key == "image_data"
}

fn is_binary_text(text: &str) -> bool {
    let text = text.trim_start();
    if !text
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return false;
    }
    text.split_once(',').is_some_and(|(header, _)| {
        let header = header.to_ascii_lowercase();
        header.ends_with(";base64")
            || header.starts_with("data:image/")
            || header.starts_with("data:application/octet-stream")
    })
}

/// Strip CSI, control strings and escape sequences from plain tool output.
pub(crate) fn strip_ansi(text: &str) -> String {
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
                    if matches!(next, '\u{7}' | '\u{9c}')
                        || (next == '\u{1b}' && chars.next_if_eq(&'\\').is_some())
                    {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part(value: Value) -> ChatPart {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn aliases_old_history_and_updates_produce_one_command_row() {
        let parts = vec![
            part(
                json!({"type":"tool","toolId":"run","toolName":"commandExecution","status":"running","data":{"rawInput":{"cmd":"npm test"},"partialResult":"one"}}),
            ),
            part(
                json!({"type":"tool","toolId":"run","toolName":"commandExecution","status":"completed","data":{"arguments":{"command":"npm test"},"aggregatedOutput":"two","exitCode":0}}),
            ),
        ];
        let folded = folded_tool_parts(&parts);
        assert_eq!(folded.len(), 1);
        let details = project_tool_details(folded[0]);
        assert_eq!(details.kind, ToolKind::Command);
        assert_eq!(details.command.as_deref(), Some("npm test"));
        assert_eq!(details.output.as_deref(), Some("two"));
        assert_eq!(details.exit_code, Some(0));
    }

    #[test]
    fn command_strips_ansi_and_distinguishes_waiting_empty_and_failure() {
        let running = part(
            json!({"type":"tool","toolName":"command","status":"running","data":{"command":"run"}}),
        );
        assert_eq!(
            project_tool_details(&running).output_state,
            OutputState::Waiting
        );
        let failed = part(
            json!({"type":"tool","toolName":"command","status":"failed","data":{"command":"run","output":"\u{001b}[31mfailed\u{001b}[0m","exit_code":7}}),
        );
        let details = project_tool_details(&failed);
        assert_eq!(details.output.as_deref(), Some("failed"));
        assert_eq!(details.exit_code, Some(7));
        let empty = part(
            json!({"type":"tool","toolName":"command","status":"completed","data":{"command":"run"}}),
        );
        assert_eq!(
            project_tool_details(&empty).output_state,
            OutputState::Empty
        );
    }

    #[test]
    fn redaction_wins_before_all_other_projection() {
        let protected = part(
            json!({"type":"tool","toolName":"command","data":{"resultRedacted":true,"command":"secret","result":"secret","images":["data:image/png;base64,secret"],"imageRefs":[{"itemId":"foreign","part":0,"index":0}],"browserActivity":{"outcome":"allowed"}}}),
        );
        let details = project_tool_details(&protected);
        assert!(details.redacted);
        assert_eq!(details.output.as_deref(), Some("allowed"));
        assert!(details.command.is_none() && details.json.is_none());
        assert!(details.images.is_empty());
    }

    #[test]
    fn file_rows_keep_call_patch_and_omit_missing_targets() {
        let changed = part(
            json!({"type":"tool","toolName":"fileChange","data":{"changes":[{"path":"src/a.rs","operation":"update","additions":2,"deletions":1,"patch":"+ok"},{"path":"src/a.rs"}],"result":"done"}}),
        );
        let details = project_tool_details(&changed);
        assert_eq!(details.files.len(), 1);
        assert_eq!(details.files[0].patch.as_deref(), Some("+ok"));
        let nested = part(
            json!({"type":"tool","toolName":"mcpToolCall","data":{"result":{
                "changes":[{"path":"src/nested.rs","kind":{"type":"update"},"diff":"+nested"}]
            }}}),
        );
        let details = project_tool_details(&nested);
        assert_eq!(details.kind, ToolKind::FileChange);
        assert_eq!(details.files[0].operation.as_deref(), Some("update"));
        assert_eq!(details.files[0].patch.as_deref(), Some("+nested"));
        let targetless =
            part(json!({"type":"tool","toolName":"fileChange","data":{"changes":[{}]}}));
        assert!(project_tool_details(&targetless).files.is_empty());
    }

    #[test]
    fn image_and_unknown_results_are_safe_and_readable() {
        let image = part(
            json!({"type":"tool","data":{"imageRefs":[{"itemId":"i","part":2,"index":0,"mime":"image/png"}],"images":["data:image/png;base64,secret"]}}),
        );
        let image_details = project_tool_details(&image);
        assert_eq!(image_details.kind, ToolKind::Image);
        assert_eq!(image_details.images.len(), 2);
        assert!(
            image_details
                .images
                .iter()
                .any(|image| matches!(image, ToolImage::Inline(_)))
        );
        assert!(!image_details.json.unwrap_or_default().contains("base64"));
        let unknown = part(
            json!({"type":"tool","toolName":"mystery","data":{"result":{"answer":"\u{001b}[32mok\u{001b}[0m","count":2,"nested":{"x":true}}}}),
        );
        let details = project_tool_details(&unknown);
        assert!(
            details
                .json
                .as_deref()
                .is_some_and(|value| value.contains("ok"))
        );
        assert!(
            details
                .fields
                .iter()
                .any(|(key, value)| key == "answer" && value == "ok")
        );
        let binary = part(
            json!({"type":"tool","toolName":"mystery","data":{"result":{"base64":"AAAA","imageData":"data:image/png;base64,BBBB","attachment":"data:application/pdf;base64,BBBB","name":"preview"}}}),
        );
        let details = project_tool_details(&binary);
        assert_eq!(
            details.json.as_deref(),
            Some("{\n  \"name\": \"preview\"\n}")
        );
    }
}
