//! Kimi Desktop step-end compatibility is adapted from cc-switch, MIT.

use crate::usage_ledger::facts::{number, text, timestamp, Buckets, Fact, Parsed, ReaderState};
use serde_json::Value;

fn journal_session(state: &ReaderState) -> (String, bool) {
    let child = state.data["kimiSubagent"].as_bool() == Some(true);
    let independent = state.data["kimiIndependent"].as_bool() == Some(true);
    let session = match (child || independent, state.data["kimiAgentId"].as_str()) {
        (true, Some(agent)) => format!("{}:agent:{agent}", state.session_id),
        _ => state.session_id.clone(),
    };
    (session, child)
}

fn precedes_fork(state: &ReaderState, occurred_at: &str) -> bool {
    state.data["kimiForkCreatedAt"]
        .as_i64()
        .is_some_and(|created| {
            chrono::DateTime::parse_from_rfc3339(occurred_at)
                .is_ok_and(|time| time.timestamp_millis() < created)
        })
}

/// Parses Kimi Code 2.x `usage.record` journal entries.  The scanner supplies
/// the physical journal coordinate, which is the only stable request identity
/// Kimi persists for these records.
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    let mut parsed = Parsed::default();
    if matches!(
        text(value, &["type"]),
        Some("agent.switched" | "agent.turn.started")
    ) || (text(value, &["type"]) == Some("context.append_loop_event")
        && value.pointer("/event/type").and_then(Value::as_str) == Some("step.begin"))
    {
        if let Some(object) = state.data.as_object_mut() {
            object.remove("kimiPendingUsage");
        }
    }
    // Kimi Desktop v4.0.40 writes a step-end wire record instead of the
    // previous usage.record projection. The message id is stable across the
    // two formats, so its key prevents duplicate accounting when both exist.
    if text(value, &["type"]) == Some("context.append_loop_event")
        && value.pointer("/event/type").and_then(Value::as_str) == Some("step.end")
    {
        let event = &value["event"];
        let usage = match event.get("usage") {
            Some(usage) => usage,
            None => return parsed,
        };
        let Some(parent) = (!state.session_id.is_empty()).then(|| state.session_id.clone()) else {
            parsed
                .problems
                .push("kimi step.end has no native session metadata".into());
            return parsed;
        };
        let Some(occurred_at) = value.get("time").and_then(timestamp) else {
            return parsed;
        };
        let Some(id) = event.get("messageId").and_then(Value::as_str) else {
            return parsed;
        };
        let (session, child) = journal_session(state);
        if precedes_fork(state, &occurred_at) {
            parsed.covered_sessions.push(session);
            return parsed;
        }
        let mut fact = Fact::new(
            "kimi",
            &session,
            &format!("{session}:message:{id}"),
            &occurred_at,
        );
        fact.parent_native_session_id = child.then_some(parent);
        fact.subagent = child;
        fact.cwd = state.cwd.clone();
        let signature = format!(
            "{}:{}:{}:{}",
            number(usage, &["inputOther"]).unwrap_or(-1),
            number(usage, &["inputCacheRead"]).unwrap_or(-1),
            number(usage, &["inputCacheCreation"]).unwrap_or(-1),
            number(usage, &["output"]).unwrap_or(-1)
        );
        let pending = state.data["kimiPendingUsage"][signature.as_str()]
            .as_array_mut()
            .and_then(|entries| (!entries.is_empty()).then(|| entries.remove(0)));
        fact.model = event
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                pending
                    .as_ref()
                    .and_then(|entry| entry.get("model"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| state.model.clone());
        fact.buckets = Buckets {
            input: number(usage, &["inputOther"]),
            cache_read: number(usage, &["inputCacheRead"]),
            cache_write_unknown: number(usage, &["inputCacheCreation"]),
            output: number(usage, &["output"]),
            ..Default::default()
        };
        if let Some(key) = pending
            .as_ref()
            .and_then(|entry| entry.get("key"))
            .and_then(Value::as_str)
        {
            parsed.replaced_keys.push(key.to_owned());
        }
        fact.source = format!("native:{file_id}@{offset}");
        parsed.covered_sessions.push(session);
        parsed.facts.push(fact);
        return parsed;
    }
    if text(value, &["type"]) != Some("usage.record") {
        return parsed;
    }
    if let Some(problem) = state
        .data
        .get("sourceMetadataProblem")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        if state.data["sourceMetadataProblemReported"].as_bool() != Some(true) {
            parsed.problems.push(problem);
        }
        state.data["sourceMetadataProblemReported"] = Value::Bool(true);
        return parsed;
    }
    let Some(usage) = value.get("usage") else {
        parsed
            .problems
            .push("kimi usage.record has no usage object".into());
        return parsed;
    };
    let Some(occurred_at) = value.get("time").and_then(timestamp) else {
        parsed
            .problems
            .push("kimi usage.record has no usable time".into());
        return parsed;
    };
    let parent = state.session_id.clone();
    if parent.is_empty() {
        parsed
            .problems
            .push("kimi usage.record has no native session metadata".into());
        return parsed;
    }
    // Kimi records carry an agent ID, but it is the journal scope plus the
    // session metadata that identifies a child.  Treating every agentId as a
    // child wrongly splits the primary `main` journal.
    let agent = state.data.get("kimiAgentId").and_then(Value::as_str);
    if let (Some(agent), Some(record_agent)) = (agent, text(value, &["agentId"])) {
        if agent != record_agent {
            parsed
                .problems
                .push("foreign_agent_usage_in_journal".into());
            return parsed;
        }
    }
    let (session, child) = journal_session(state);
    if precedes_fork(state, &occurred_at) {
        parsed.covered_sessions.push(session);
        return parsed;
    }
    let mut fact = Fact::new(
        "kimi",
        &session,
        &format!("{session}:journal:{offset}"),
        &occurred_at,
    );
    // A v4 wire can retain several legacy projections before their step-end
    // events. Queue every exact key by counters so same-sized calls pair FIFO.
    if !state.data.is_object() {
        state.data = serde_json::json!({});
    }
    let signature = format!(
        "{}:{}:{}:{}",
        number(usage, &["inputOther"]).unwrap_or(-1),
        number(usage, &["inputCacheRead"]).unwrap_or(-1),
        number(usage, &["inputCacheCreation"]).unwrap_or(-1),
        number(usage, &["output"]).unwrap_or(-1)
    );
    let pending = state
        .data
        .as_object_mut()
        .expect("reader state object")
        .entry("kimiPendingUsage")
        .or_insert_with(|| serde_json::json!({}));
    let pending = pending.as_object_mut().expect("pending usage object");
    if pending.len() >= 64 && !pending.contains_key(&signature) {
        pending.clear();
    }
    let entries = pending
        .entry(signature)
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .expect("pending usage array");
    if entries.len() >= 8 {
        entries.remove(0);
    }
    let pending_model = text(value, &["model"]).filter(|model| model.len() <= 1024);
    entries.push(serde_json::json!({"model":pending_model,"key":fact.key}));
    fact.parent_native_session_id = child.then_some(parent);
    fact.subagent = child;
    fact.model = text(value, &["model"])
        .map(str::to_owned)
        .or_else(|| state.model.clone());
    fact.cwd = state.cwd.clone();
    fact.source = format!("native:{file_id}@{offset}");
    fact.buckets = Buckets {
        input: number(usage, &["inputOther", "input_other"]),
        cache_read: number(usage, &["inputCacheRead", "input_cache_read"]),
        cache_write5m: None,
        cache_write1h: None,
        cache_write_unknown: number(usage, &["inputCacheCreation", "input_cache_creation"]),
        output: number(usage, &["output"]),
        reasoning: None,
        ..Default::default()
    };
    if fact.buckets.total() == 0
        && [
            fact.buckets.input,
            fact.buckets.cache_read,
            fact.buckets.cache_write5m,
            fact.buckets.output,
        ]
        .iter()
        .all(Option::is_none)
    {
        parsed
            .problems
            .push("kimi usage.record has no token buckets".into());
        return parsed;
    }
    parsed.covered_sessions.push(fact.native_session_id.clone());
    parsed.facts.push(fact);
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn journal_offset_keeps_both_kimi_scopes_without_splitting_main_agent() {
        let mut state = ReaderState {
            session_id: "root".into(),
            data: json!({"kimiAgentId":"main", "kimiSubagent":false}),
            ..Default::default()
        };
        let turn = parse(
            &json!({"type":"usage.record","time":1,"usageScope":"turn","model":"fixture-kimi-model","usage":{"inputOther":1,"inputCacheRead":2,"inputCacheCreation":3,"output":4}}),
            10,
            "wire",
            &mut state,
        );
        let session = parse(
            &json!({"type":"usage.record","time":2,"usageScope":"session","agentId":"main","usage":{"inputOther":5,"output":6}}),
            20,
            "wire",
            &mut state,
        );
        assert_eq!(turn.facts[0].buckets.total(), 10);
        assert_eq!(session.facts[0].native_session_id, "root");
        assert!(!session.facts[0].subagent);
    }

    #[test]
    fn foreign_agent_rows_are_not_attached_to_the_journal_owner() {
        let mut state = ReaderState {
            session_id: "root".into(),
            data: json!({"kimiAgentId":"main", "kimiSubagent":false}),
            ..Default::default()
        };
        let parsed = parse(
            &json!({"type":"usage.record","time":1,"agentId":"other","usage":{"inputOther":1,"output":2}}),
            10,
            "wire",
            &mut state,
        );
        assert!(parsed.facts.is_empty());
        assert_eq!(parsed.problems, vec!["foreign_agent_usage_in_journal"]);
    }

    #[test]
    fn nested_scope_uses_metadata_root_agent_classification() {
        let mut state = ReaderState {
            session_id: "root".into(),
            data: json!({"kimiAgentId":"child", "kimiSubagent":true}),
            ..Default::default()
        };
        let parsed = parse(
            &json!({"type":"usage.record","time":1,"model":"fixture-kimi-model","usage":{"inputOther":1,"output":2}}),
            10,
            "wire",
            &mut state,
        );
        assert_eq!(parsed.facts[0].native_session_id, "root:agent:child");
        assert_eq!(
            parsed.facts[0].parent_native_session_id.as_deref(),
            Some("root")
        );
        assert!(parsed.facts[0].subagent);
    }

    #[test]
    fn v440_step_end_uses_the_message_identity() {
        let mut state = ReaderState {
            session_id: "root".into(),
            ..Default::default()
        };
        let parsed = parse(
            &json!({"type":"context.append_loop_event","time":1,"event":{"type":"step.end","messageId":"m","usage":{"inputOther":1,"output":2}}}),
            7,
            "wire",
            &mut state,
        );
        assert_eq!(parsed.facts[0].key, "kimi:root:message:m");
    }

    #[test]
    fn v440_step_replaces_its_legacy_usage_projection() {
        let mut state = ReaderState {
            session_id: "root".into(),
            ..Default::default()
        };
        let legacy = parse(
            &json!({"type":"usage.record","time":1,"model":"m","usage":{"inputOther":1,"output":2}}),
            9,
            "wire",
            &mut state,
        );
        let step = parse(
            &json!({"type":"context.append_loop_event","time":2,"event":{"type":"step.end","messageId":"m","usage":{"inputOther":1,"output":2}}}),
            10,
            "wire",
            &mut state,
        );
        assert_eq!(step.replaced_keys, vec![legacy.facts[0].key.clone()]);
    }
}
