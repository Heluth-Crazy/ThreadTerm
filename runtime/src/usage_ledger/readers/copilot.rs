//! GitHub Copilot CLI reader, adapted from cc-switch (MIT).
use crate::usage_ledger::facts::{number, text, timestamp, Fact, Parsed, ReaderState};
use serde_json::Value;

pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    let mut result = Parsed::default();
    if let Some(session) = text(value, &["sessionId", "session_id"]).filter(|s| !s.is_empty()) {
        state.session_id = session.into();
    }
    if value.get("type").and_then(Value::as_str) != Some("session.usage_record") {
        return result;
    }
    let data = value.get("data").unwrap_or(value);
    let usage = data.get("usage").unwrap_or(data);
    let Some(session) = (!state.session_id.is_empty()).then(|| state.session_id.clone()) else {
        result
            .problems
            .push("copilot usage has no session id".into());
        return result;
    };
    let id = text(value, &["id"])
        .map(str::to_owned)
        .or_else(|| {
            usage
                .pointer("/accounting/sequence")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            usage
                .pointer("/accounting/sequence")
                .and_then(Value::as_u64)
                .map(|value| format!("seq{value}"))
        });
    let Some(id) = id else {
        result
            .problems
            .push("copilot usage has no record id".into());
        return result;
    };
    let Some(at) = value.get("timestamp").and_then(timestamp) else {
        result
            .problems
            .push("copilot usage has no timestamp".into());
        return result;
    };
    let details = usage
        .pointer("/copilotUsage/tokenDetails")
        .and_then(Value::as_array);
    let detail = |kind| {
        details.and_then(|items| {
            items
                .iter()
                .find(|item| item.get("tokenType").and_then(Value::as_str) == Some(kind))
                .and_then(|item| number(item, &["tokenCount"]))
        })
    };
    let read = detail("cache_read").or_else(|| number(usage, &["cacheReadTokens"]));
    let write = detail("cache_write").or_else(|| number(usage, &["cacheWriteTokens"]));
    let fresh = detail("input").or_else(|| {
        number(usage, &["inputTokens"]).map(|n| {
            n.saturating_sub(read.unwrap_or(0))
                .saturating_sub(write.unwrap_or(0))
        })
    });
    let output = detail("output").or_else(|| number(usage, &["outputTokens"]));
    if [fresh, read, write, output].iter().all(Option::is_none) {
        return result;
    }
    let mut fact = Fact::new("copilot", &session, &format!("{session}:{id}"), &at);
    fact.model = text(usage, &["model"])
        .map(str::to_owned)
        .or_else(|| state.model.clone());
    fact.buckets.input = fresh;
    fact.buckets.cache_read = read;
    fact.buckets.cache_write_unknown = write;
    fact.buckets.output = output;
    fact.source = format!("native:{file_id}@{offset}");
    let duration = usage
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round() as i64);
    let ttft = usage
        .get("timeToFirstTokenMs")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round() as i64);
    if let (Some(duration), Some(ttft)) = (duration, ttft) {
        fact.ended_at = Some(at.clone());
        fact.started_at = chrono::DateTime::parse_from_rfc3339(&at)
            .ok()
            .and_then(|t| {
                t.checked_sub_signed(chrono::Duration::milliseconds(
                    duration.saturating_sub(ttft),
                ))
            })
            .map(|t| t.to_rfc3339());
    }
    result.covered_sessions.push(session);
    result.facts.push(fact);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn details_keep_fresh_input_separate() {
        let mut state = ReaderState::default();
        let parsed = parse(
            &json!({"type":"session.usage_record","id":"r","timestamp":1,"sessionId":"s","data":{"usage":{"inputTokens":100,"outputTokens":5,"copilotUsage":{"tokenDetails":[{"tokenType":"input","tokenCount":20},{"tokenType":"cache_read","tokenCount":70},{"tokenType":"cache_write","tokenCount":10}]}}}}),
            0,
            "f",
            &mut state,
        );
        assert_eq!(parsed.facts[0].buckets.input, Some(20));
        assert_eq!(parsed.facts[0].buckets.cache_read, Some(70));
    }
}
