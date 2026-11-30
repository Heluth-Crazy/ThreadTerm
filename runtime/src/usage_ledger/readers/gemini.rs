//! Gemini CLI reader, adapted from cc-switch (MIT). The scanner supplies each JSONL message or a session document.
use crate::usage_ledger::facts::{number, text, timestamp, Fact, Parsed, ReaderState};
use serde_json::Value;
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    let mut result = Parsed::default();
    // Append-only sessions store header and collection resets in $set records.
    let value = value.get("$set").unwrap_or(value);
    if let Some(s) = text(value, &["sessionId", "session_id"]).filter(|s| !s.is_empty()) {
        state.session_id = s.into()
    }
    if let Some(messages) = value.get("messages").and_then(Value::as_array) {
        for (index, message) in messages.iter().enumerate() {
            let mut child = parse_message(message, offset + index as u64, file_id, state);
            result.facts.append(&mut child.facts);
            result.problems.append(&mut child.problems);
            result.covered_sessions.append(&mut child.covered_sessions)
        }
        return result;
    }
    parse_message(value, offset, file_id, state)
}
fn parse_message(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    let mut r = Parsed::default();
    if text(value, &["type"]) != Some("gemini") {
        return r;
    };
    let Some(tokens) = value.get("tokens") else {
        return r;
    };
    if ["input", "cached", "output", "thoughts"]
        .iter()
        .all(|name| number(tokens, &[*name]).unwrap_or(0) == 0)
    {
        return r;
    }
    let Some(id) = text(value, &["id", "messageId"]) else {
        r.problems.push("gemini usage has no message id".into());
        return r;
    };
    let Some(at) = value.get("timestamp").and_then(timestamp) else {
        return r;
    };
    let session = text(value, &["sessionId", "session_id"])
        .map(str::to_owned)
        .or_else(|| (!state.session_id.is_empty()).then(|| state.session_id.clone()))
        .unwrap_or_else(|| format!("file:{file_id}"));
    // Modern UUIDs are assigned at generation and preserved on copied branches.
    let key = if uuid::Uuid::parse_str(id).is_ok() {
        id.to_owned()
    } else {
        format!("{session}:{id}")
    };
    let mut f = Fact::new("gemini", &session, &key, &at);
    f.model = text(value, &["model"]).map(str::to_owned);
    f.buckets.input = number(tokens, &["input"]);
    f.buckets.cache_read = number(tokens, &["cached"]);
    f.buckets.reasoning = number(tokens, &["thoughts"]);
    f.buckets.output =
        number(tokens, &["output"]).map(|n| n.saturating_add(f.buckets.reasoning.unwrap_or(0)));
    f.source = format!("native:{file_id}@{offset}");
    r.covered_sessions.push(session);
    r.facts.push(f);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn set_header_and_archived_document_resolve_the_same_identity() {
        let mut current = ReaderState::default();
        let mut archive = ReaderState::default();
        parse(
            &json!({"$set":{"sessionId":"s"}}),
            0,
            "current",
            &mut current,
        );
        let message =
            json!({"type":"gemini","id":"m","timestamp":1,"tokens":{"input":9,"output":2}});
        let parsed = parse(&message, 1, "current", &mut current);
        let archived = parse(
            &json!({"sessionId":"s","messages":[message]}),
            0,
            "archive",
            &mut archive,
        );
        assert_eq!(parsed.facts[0].key, archived.facts[0].key);
    }
    #[test]
    fn document_uses_message_identity() {
        let mut state = ReaderState::default();
        let parsed = parse(
            &json!({"sessionId":"s","messages":[{"type":"gemini","id":"m","timestamp":1,"tokens":{"input":9,"cached":7,"output":2,"thoughts":3}}]}),
            0,
            "f",
            &mut state,
        );
        assert_eq!(parsed.facts[0].key, "gemini:s:m");
        assert_eq!(parsed.facts[0].buckets.output, Some(5));
        assert_eq!(parsed.facts[0].buckets.reasoning, Some(3));
    }

    #[test]
    fn non_gemini_and_zero_messages_are_ignored() {
        let mut state = ReaderState::default();
        assert!(parse(
            &json!({"type":"user","tokens":{"input":9}}),
            0,
            "f",
            &mut state
        )
        .facts
        .is_empty());
        assert!(parse(&json!({"type":"gemini","id":"m","timestamp":1,"tokens":{"input":0,"cached":0,"output":0,"thoughts":0}}), 0, "f", &mut state).facts.is_empty());
    }
}
