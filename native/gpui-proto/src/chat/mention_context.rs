//! String envelopes shared by draft persistence and submission (no wire field).

use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub token: String,
    pub item: Value,
}

impl Entry {
    pub(super) fn applies_to(&self, text: &str) -> bool {
        self.item["kind"] == "conversation" || active(text, &self.token)
    }
}

const V2: &str = "[ThreadTerm draft v2]\n";
const COPY: &str = "[ThreadTerm copied conversation v1]\n";

pub(super) fn active(text: &str, token: &str) -> bool {
    let cjk = |c: char| matches!(c, '\u{2e80}'..='\u{312f}' | '\u{31a0}'..='\u{31bf}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}');
    !token.is_empty()
        && text.match_indices(token).any(|(start, _)| {
            text[..start].chars().next_back().is_none_or(|c| c.is_whitespace() || cjk(c) || "([{\"'“‘（【「《".contains(c))
                && text[start + token.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || cjk(c) || ".,;:!?)}]\"'”’）】」》".contains(c))
        })
}

pub(super) fn copied(entries: &[Entry]) -> bool {
    entries.iter().any(|e| e.item["kind"] == "conversation")
}

pub(super) fn encode_draft(text: &str, entries: &[Entry]) -> String {
    let mentions: Vec<_> =
        entries.iter().filter(|e| active(text, &e.token)).map(|e| json!({"token":e.token,"item":e.item})).collect();
    let copied = entries
        .iter()
        .find(|e| e.item["kind"] == "conversation")
        .map(|e| json!({"copiedAt":e.item["copiedAt"],"transcript":e.item["text"]}));
    if mentions.is_empty() {
        return match copied {
            Some(mut value) => {
                value["text"] = json!(text);
                format!("{COPY}{value}")
            }
            None => text.to_owned(),
        };
    }
    let mut value = json!({"text":text,"mentions":mentions});
    if let Some(copied) = copied {
        value["copiedConversation"] = copied;
    }
    format!("{V2}{value}")
}

pub(super) fn decode_draft(raw: &str) -> (String, Vec<Entry>) {
    let fallback = || (raw.to_owned(), Vec::new());
    let Some(payload) = raw.strip_prefix(V2).or_else(|| raw.strip_prefix(COPY)) else { return fallback() };
    let Ok(value) = serde_json::from_str::<Value>(payload) else { return fallback() };
    let Some(text) = value["text"].as_str() else { return fallback() };
    let mut entries: Vec<_> = value["mentions"]
        .as_array()
        .into_iter()
        .flatten()
        .take(64)
        .filter_map(|row| {
            let token = row["token"].as_str()?;
            let item = &row["item"];
            (token.starts_with('@')
                && token.encode_utf16().count() <= 64
                && !token.contains(['\r', '\n'])
                && item["id"].as_str().is_some()
                && matches!(item["kind"].as_str()?, "file" | "commit" | "session" | "agent" | "skill"))
            .then(|| Entry { token: token.to_owned(), item: item.clone() })
        })
        .collect();
    let copied = if raw.starts_with(COPY) { Some(&value) } else { value.get("copiedConversation") };
    if let Some(copy) = copied {
        let (Some(at), Some(transcript)) = (copy["copiedAt"].as_str(), copy["transcript"].as_str()) else { return fallback() };
        if at.is_empty() || at.contains(['\r', '\n']) || transcript.len() > 64 * 1024 {
            return fallback();
        }
        entries.insert(
            0,
            Entry {
                token: String::new(),
                item: json!({"kind":"conversation","id":"fork-context","copiedAt":at,"text":transcript}),
            },
        );
    }
    (text.to_owned(), entries)
}

pub(super) fn serialize_submission(text: &str, entries: &[Entry]) -> String {
    let active: Vec<_> =
        entries.iter().filter(|entry| entry.applies_to(text)).collect();
    if active.is_empty() {
        return text.trim().to_owned();
    }
    let blocks: Vec<_> = active
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let mut header = format!("[ThreadTerm context {}/{}] {}", index + 1, active.len(), item_header(&entry.item));
            if let Some(body) =
                entry.item.get("summary").or_else(|| entry.item.get("text")).and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                let longest = body.split(|c| c != '\x60').map(str::len).max().unwrap_or(0);
                let fence = "\x60".repeat(4.max(longest + 1));
                header.push_str(&format!("\n{fence}text\n{body}\n{fence}"));
            }
            header
        })
        .collect();
    let map: serde_json::Map<String, Value> =
        active.iter().enumerate().filter(|(_, e)| !e.token.is_empty()).map(|(i, e)| (e.token.clone(), json!(i + 1))).collect();
    let marker = if map.is_empty() {
        "[ThreadTerm message]".to_owned()
    } else {
        format!("[ThreadTerm message; mentions v1 {}]", Value::Object(map))
    };
    format!("{}\n{marker}\n{}", blocks.join("\n"), text.trim())
}

fn item_header(item: &Value) -> String {
    match item.get("kind").and_then(Value::as_str) {
        Some("file") => format!("File: {}", item.get("path").and_then(Value::as_str).unwrap_or_default()),
        Some("commit") => format!(
            "Commit {} — {}",
            item.get("sha").and_then(Value::as_str).unwrap_or_default(),
            item.get("subject").and_then(Value::as_str).unwrap_or_default()
        ),
        Some("conversation") => format!("Conversation up to {} (copied)", item["copiedAt"].as_str().unwrap_or_default()),
        Some("session") => format!(
            "Session {}: {} ({}). {}",
            item.get("sessionId").and_then(Value::as_str).unwrap_or_default(),
            item.get("title").and_then(Value::as_str).unwrap_or_default(),
            item.get("provider").and_then(Value::as_str).unwrap_or_default(),
            if item["summary"].as_str().is_some() {
                "Summary attached; session_info unavailable."
            } else {
                "Call session_info with this id."
            }
        ),
        Some("agent") => format!(
            "Agent: delegate the following task to {} with delegate_start.",
            item.get("provider").and_then(Value::as_str).unwrap_or_default()
        ),
        Some("skill") => format!(
            "Skill: {} (invoke: {})",
            item.get("name").and_then(Value::as_str).unwrap_or_default(),
            item.get("invocation").and_then(Value::as_str).unwrap_or_default()
        ),
        _ => "File: unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_compatible_session_envelope_is_exact() {
        let out = serialize_submission(
            "@other hi",
            &[Entry {
                token: "@other".into(),
                item: json!({"kind":"session","id":"session:s1","sessionId":"s1","title":"Other","provider":"codex"}),
            }],
        );
        assert_eq!(
            out,
            "[ThreadTerm context 1/1] Session s1: Other (codex). Call session_info with this id.\n[ThreadTerm message; mentions v1 {\"@other\":1}]\n@other hi"
        );
    }
    #[test]
    fn draft_v2_round_trips_typed_entries() {
        let saved = encode_draft(
            "@readme",
            &[Entry { token: "@readme".into(), item: json!({"kind":"file","id":"file:README.md","path":"README.md"}) }],
        );
        let (text, entries) = decode_draft(&saved);
        assert_eq!(text, "@readme");
        assert_eq!(entries[0].item["path"], "README.md");
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::{active, copied, decode_draft, encode_draft, serialize_submission};
    #[test]
    fn a_copied_fork_keeps_its_transcript_when_edited_or_sent() {
        let (body, entries) = decode_draft(
            "[ThreadTerm copied conversation v1]\n{\"copiedAt\":\"today\",\"transcript\":\"hello\",\"text\":\"draft\"}",
        );
        assert!(copied(&entries));
        assert_eq!(body, "draft");
        assert_eq!(decode_draft(&encode_draft("updated", &entries)).0, "updated");
        assert!(serialize_submission(&body, &entries).contains("[ThreadTerm context 1/1] Conversation up to today (copied)"));
        assert!(!active("see @libtest", "@lib"));
        assert!(active("试试@lib。", "@lib"));
    }
}
