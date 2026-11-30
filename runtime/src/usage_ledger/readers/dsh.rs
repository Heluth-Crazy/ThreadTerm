//! DeepSeek Harness reader, adapted from cc-switch (MIT). Zstd framing is handled by scanner.
use crate::usage_ledger::facts::{number, text, timestamp, Fact, Parsed, ReaderState};
use serde_json::Value;
use sha2::{Digest, Sha256};
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    let mut r = Parsed::default();
    if text(value, &["type"]) != Some("assistant/message") {
        return r;
    };
    let data = value.get("data").unwrap_or(value);
    let usage = data.get("usage").unwrap_or(data);
    let session = text(value, &["sessionId", "session_id"])
        .or_else(|| text(data, &["sessionId", "session_id"]))
        .map(str::to_owned)
        .or_else(|| (!state.session_id.is_empty()).then(|| state.session_id.clone()));
    let Some(session) = session else {
        return r;
    };
    state.session_id = session.clone();
    let id = data
        .pointer("/message/id")
        .and_then(Value::as_str)
        .or_else(|| text(data, &["id"]))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{:x}", Sha256::digest(value.to_string().as_bytes())));
    let Some(at) = value
        .get("time")
        .and_then(timestamp)
        .or_else(|| value.get("timestamp").and_then(timestamp))
    else {
        return r;
    };
    if [
        "inputTokens",
        "cacheReadTokens",
        "cacheWriteTokens",
        "outputTokens",
    ]
    .iter()
    .all(|name| number(usage, &[*name]).unwrap_or(0) == 0)
    {
        return r;
    }
    // DSH forks copy their parent prefix byte-for-byte. Its model-message id
    // is therefore global, and intentionally excludes the child session.
    let mut f = Fact::new("dsh", &session, &id, &at);
    f.model = data
        .pointer("/message/source/model")
        .and_then(Value::as_str)
        .map(str::to_owned);
    f.buckets.input = number(usage, &["inputTokens"]);
    f.buckets.cache_read = number(usage, &["cacheReadTokens"]);
    f.buckets.cache_write_unknown = number(usage, &["cacheWriteTokens"]);
    f.buckets.output = number(usage, &["outputTokens"]);
    // Output speed starts with the first output chunk. `step/start` includes
    // request setup and prefill, so it is not a generation interval.
    if let Some(start) = data.get("stream").and_then(first_stream_time) {
        if let (Some(start), Ok(end)) = (
            timestamp(&Value::from(start)),
            chrono::DateTime::parse_from_rfc3339(&at),
        ) {
            if chrono::DateTime::parse_from_rfc3339(&start).is_ok_and(|start| start <= end) {
                f.started_at = Some(start);
                f.ended_at = Some(at.clone());
            }
        }
    }
    f.source = format!("native:{file_id}@{offset}");
    r.covered_sessions.push(session);
    r.facts.push(f);
    r
}

fn first_stream_time(stream: &Value) -> Option<i64> {
    stream
        .as_array()?
        .iter()
        .flat_map(|entry| [entry.get("time"), entry.get("time0")])
        .flatten()
        .filter_map(Value::as_i64)
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn buckets_are_non_overlapping() {
        let mut state = ReaderState::default();
        let parsed = parse(
            &json!({"type":"assistant/message","time":1,"data":{"sessionId":"s","message":{"id":"m","source":{"model":"deepseek"}},"usage":{"inputTokens":1,"cacheReadTokens":2,"cacheWriteTokens":3,"outputTokens":4}}}),
            0,
            "f",
            &mut state,
        );
        assert_eq!(parsed.facts[0].buckets.total(), 10);
    }

    #[test]
    fn forked_copy_keeps_global_message_key_and_step_interval() {
        let start =
            json!({"type":"step/start","time":"2026-01-01T00:00:00Z","data":{"turn":1,"step":2}});
        let message = json!({"type":"assistant/message","time":"2026-01-01T00:00:02Z","data":{"sessionId":"child","turn":1,"step":2,"message":{"id":"global-message","source":{"model":"deepseek"}},"usage":{"inputTokens":1},"stream":[{"time":1767225601000_i64}]}});
        let mut parent = ReaderState {
            session_id: "parent".into(),
            ..Default::default()
        };
        parse(&start, 0, "parent", &mut parent);
        let first = parse(&message, 1, "parent", &mut parent);
        let mut child = ReaderState {
            session_id: "child".into(),
            ..Default::default()
        };
        let copied = parse(&message, 1, "child", &mut child);
        assert_eq!(first.facts[0].key, copied.facts[0].key);
        assert!(first.facts[0].started_at.is_some());
        assert!(first.facts[0].ended_at.is_some());
    }
}
