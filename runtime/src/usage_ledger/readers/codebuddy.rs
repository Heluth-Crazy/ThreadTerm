//! CodeBuddy reader, adapted from cc-switch (MIT).
use crate::usage_ledger::facts::{number, text, timestamp, Fact, Parsed, ReaderState};
use serde_json::Value;
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    parse_record("codebuddy", value, offset, file_id, state)
}
pub(crate) fn parse_record(
    provider: &str,
    value: &Value,
    offset: u64,
    file_id: &str,
    state: &mut ReaderState,
) -> Parsed {
    let mut result = Parsed::default();
    let Some(kind) = text(value, &["type"]) else {
        return result;
    };
    if !matches!(kind, "message" | "function_call") {
        return result;
    };
    if kind == "message" && text(value, &["role"]) != Some("assistant") {
        return result;
    }
    if state.data["buddySubagent"].as_bool() != Some(true) {
        if let Some(s) = text(value, &["sessionId", "session_id"]).filter(|s| !s.is_empty()) {
            state.session_id = s.into()
        }
    }
    if let Some(cwd) = text(value, &["cwd"]).filter(|cwd| !cwd.is_empty()) {
        state.cwd = Some(cwd.into());
    }
    let data = value.get("providerData").unwrap_or(value);
    let raw = data.get("rawUsage").filter(|usage| usage.is_object());
    let usage = raw.or_else(|| (kind == "message").then(|| data.get("usage")).flatten());
    let Some(usage) = usage else { return result };
    let Some(id) = text(value, &["id"]).filter(|s| !s.is_empty()) else {
        result
            .problems
            .push(format!("{provider} usage has no record id"));
        return result;
    };
    let Some(session) = (!state.session_id.is_empty()).then(|| state.session_id.clone()) else {
        result
            .problems
            .push(format!("{provider} usage has no session id"));
        return result;
    };
    let Some(at) = value.get("timestamp").and_then(timestamp) else {
        return result;
    };
    let prompt = number(usage, &["prompt_tokens", "inputTokens"]);
    let sum_details = |key: &str, name: &str| {
        usage[key].as_array().and_then(|details| {
            details
                .iter()
                .filter_map(|detail| number(detail, &[name]))
                .reduce(i64::saturating_add)
        })
    };
    let read = [
        number(
            usage,
            &[
                "prompt_cache_hit_tokens",
                "cache_read_input_tokens",
                "cached_tokens",
            ],
        ),
        number(&usage["prompt_tokens_details"], &["cached_tokens"]),
        sum_details("inputTokensDetails", "cached_tokens"),
    ]
    .into_iter()
    .flatten()
    .max();
    let write = number(usage, &["prompt_cache_write_tokens"]);
    let write = write.max(number(usage, &["cache_creation_input_tokens"]));
    let input = prompt.map(|n| {
        n.saturating_sub(read.unwrap_or(0))
            .saturating_sub(write.unwrap_or(0))
    });
    let output = number(usage, &["completion_tokens", "outputTokens"]);
    if [input, read, write, output].iter().all(Option::is_none) {
        return result;
    }
    let step = match (
        data.get("messageId").and_then(Value::as_str),
        data.get("stepSeq").and_then(Value::as_i64),
    ) {
        (Some(message), Some(step)) if provider == "codebuddy" => {
            Some(format!("{session}:{message}:{step}"))
        }
        _ => None,
    };
    let mut fact = Fact::new(provider, &session, step.as_deref().unwrap_or(id), &at);
    fact.model = text(
        data,
        if provider == "workbuddy" {
            &["model", "requestModelId"]
        } else {
            &["requestModelId", "model"]
        },
    )
    .map(str::trim)
    .filter(|model| !model.is_empty())
    .map(|model| {
        model
            .strip_prefix("custom-local:")
            .unwrap_or(model)
            .to_owned()
    });
    fact.buckets.input = input;
    fact.buckets.cache_read = read;
    fact.buckets.cache_write_unknown = write;
    fact.buckets.output = output;
    fact.buckets.reasoning = number(usage, &["completion_thinking_tokens", "reasoning_tokens"])
        .max(number(
            &usage["completion_tokens_details"],
            &["reasoning_tokens"],
        ))
        .max(sum_details("outputTokensDetails", "reasoning_tokens"));
    fact.subagent = state.data["buddySubagent"].as_bool() == Some(true);
    fact.parent_native_session_id = fact
        .subagent
        .then(|| state.parent_session_id.clone())
        .flatten();
    fact.cwd = state.cwd.clone();
    fact.source = format!("native:{file_id}@{offset}");
    result.covered_sessions.push(session);
    result.facts.push(fact);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn raw_usage_separates_cache_from_prompt() {
        let mut state = ReaderState::default();
        let parsed = parse(
            &json!({"type":"message","role":"assistant","id":"m","sessionId":"s","timestamp":1,"providerData":{"model":"m","rawUsage":{"prompt_tokens":100,"prompt_cache_hit_tokens":70,"cache_creation_input_tokens":10,"completion_tokens":5}}}),
            0,
            "f",
            &mut state,
        );
        assert_eq!(parsed.facts[0].buckets.input, Some(20));
        assert_eq!(parsed.facts[0].buckets.cache_read, Some(70));
    }

    #[test]
    fn subagent_keeps_its_identity_and_two_step_events_share_a_key() {
        let value = json!({"type":"function_call","id":"event-a","sessionId":"ignored","cwd":"/child","timestamp":1,"providerData":{"messageId":"message","stepSeq":4,"rawUsage":{"prompt_tokens":1}}});
        let mut child = ReaderState {
            session_id: "child".into(),
            parent_session_id: Some("parent".into()),
            data: json!({"buddySubagent":true}),
            ..Default::default()
        };
        let first = parse(&value, 0, "f", &mut child);
        let second = parse(
            &json!({"type":"message","role":"assistant","id":"event-b","timestamp":2,"providerData":{"messageId":"message","stepSeq":4,"rawUsage":{"prompt_tokens":1}}}),
            1,
            "f",
            &mut child,
        );
        assert_eq!(first.facts[0].native_session_id, "child");
        assert_eq!(
            first.facts[0].parent_native_session_id.as_deref(),
            Some("parent")
        );
        assert_eq!(first.facts[0].cwd.as_deref(), Some("/child"));
        assert_eq!(first.facts[0].key, second.facts[0].key);
    }
}
