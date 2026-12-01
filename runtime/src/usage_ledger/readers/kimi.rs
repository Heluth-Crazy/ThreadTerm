//! Kimi Desktop step-end compatibility is adapted from cc-switch, MIT.

use crate::usage_ledger::facts::{number, text, timestamp, Buckets, Fact, Parsed, ReaderState};
use serde_json::{json, Map, Value};

/// The scanner's cursor revision for Kimi journals; a new one reads them again. 2: cursors from the build that
/// crashed on 11-30 can hold a `null` pairing queue mid-file. 3: `step.end` carries its generation timing.
pub const STATE_REVISION: &str = "kimi-step-timing-3";

/// `usage.record`s waiting for their `step.end`.
const PENDING_RECORDS: &str = "kimiPendingUsage";
/// `step.end`s that came before their `usage.record` (about a fifth of them in real journals).
const PENDING_ENDS: &str = "kimiPendingEnds";

/// A call's counters; same-sized calls pair first in, first out.
fn signature(usage: &Value) -> String {
    format!(
        "{}:{}:{}:{}",
        number(usage, &["inputOther", "input_other"]).unwrap_or(-1),
        number(usage, &["inputCacheRead", "input_cache_read"]).unwrap_or(-1),
        number(usage, &["inputCacheCreation", "input_cache_creation"]).unwrap_or(-1),
        number(usage, &["output"]).unwrap_or(-1)
    )
}

fn buckets(usage: &Value) -> Buckets {
    Buckets {
        input: number(usage, &["inputOther", "input_other"]),
        cache_read: number(usage, &["inputCacheRead", "input_cache_read"]),
        cache_write_unknown: number(usage, &["inputCacheCreation", "input_cache_creation"]),
        output: number(usage, &["output"]),
        ..Default::default()
    }
}

/// The value as an object; any other shape (a cursor written by an earlier build) starts empty.
fn object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    match value {
        Value::Object(map) => map,
        _ => unreachable!("replaced by an object above"),
    }
}

/// Queues an entry under a signature: at most 64 signatures of 8 entries.
fn enqueue(state: &mut ReaderState, queue: &str, signature: &str, entry: Value) {
    let queues = object(object(&mut state.data).entry(queue).or_insert(Value::Null));
    if queues.len() >= 64 && !queues.contains_key(signature) {
        queues.clear();
    }
    let entries = queues.entry(signature).or_insert(Value::Null);
    if !entries.is_array() {
        *entries = Value::Array(Vec::new());
    }
    let Value::Array(entries) = entries else {
        unreachable!("replaced by an array above")
    };
    if entries.len() >= 8 {
        entries.remove(0);
    }
    entries.push(entry);
}

/// Takes the oldest entry queued under a signature. A lookup never creates a queue: indexing a
/// `Value` mutably inserts `null`, which is what crashed the 11-30 sync.
fn dequeue(state: &mut ReaderState, queue: &str, signature: &str) -> Option<Value> {
    let entries = state
        .data
        .get_mut(queue)?
        .get_mut(signature)?
        .as_array_mut()?;
    (!entries.is_empty()).then(|| entries.remove(0))
}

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
            object.remove(PENDING_RECORDS);
            object.remove(PENDING_ENDS);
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
        let key = format!("{session}:message:{id}");
        let mut fact = Fact::new("kimi", &session, &key, &occurred_at);
        fact.parent_native_session_id = child.then_some(parent);
        fact.subagent = child;
        fact.cwd = state.cwd.clone();
        fact.buckets = buckets(usage);
        // Kimi measures the stream after the first token; output speed uses that interval, as Pi's does.
        if let Some(generation) = ["llmServerDecodeMs", "llmStreamDurationMs"]
            .iter()
            .find_map(|name| event.get(*name).and_then(Value::as_f64))
            .filter(|ms| ms.is_finite() && *ms > 0.)
        {
            fact.ended_at = Some(occurred_at.clone());
            fact.started_at = chrono::DateTime::parse_from_rfc3339(&occurred_at)
                .ok()
                .and_then(|end| {
                    end.checked_sub_signed(
                        chrono::Duration::milliseconds(generation.round() as i64),
                    )
                })
                .map(|start| start.to_rfc3339());
        }
        let signature = signature(usage);
        let record = dequeue(state, PENDING_RECORDS, &signature);
        let event_model = event
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match record {
            // The record came first and was counted under its journal offset: this replaces it.
            Some(record) => {
                fact.model = event_model
                    .or_else(|| {
                        record
                            .get("model")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .or_else(|| state.model.clone());
                if let Some(record_key) = record.get("key").and_then(Value::as_str) {
                    parsed.replaced_keys.push(record_key.to_owned());
                }
            }
            // The record comes later and adds its model to this key, so no model is guessed here.
            None => {
                fact.model = event_model;
                enqueue(
                    state,
                    PENDING_ENDS,
                    &signature,
                    json!({"session": session.as_str(), "key": key, "at": occurred_at.as_str()}),
                );
            }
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
    let signature = signature(usage);
    let model = text(value, &["model"])
        .map(str::to_owned)
        .or_else(|| state.model.clone());
    // Its step.end came first and is already counted under the message id. This is a second
    // observation of that key that adds the model; observations merge by bucket maximum.
    if let Some(end) = dequeue(state, PENDING_ENDS, &signature) {
        if let (Some(end_session), Some(key), Some(at)) = (
            end["session"].as_str(),
            end["key"].as_str(),
            end["at"].as_str(),
        ) {
            let mut fact = Fact::new("kimi", end_session, key, at);
            fact.parent_native_session_id = child.then_some(parent);
            fact.subagent = child;
            fact.model = model;
            fact.cwd = state.cwd.clone();
            fact.source = format!("native:{file_id}@{offset}");
            fact.buckets = buckets(usage);
            parsed.covered_sessions.push(end_session.to_owned());
            parsed.facts.push(fact);
            return parsed;
        }
    }
    let mut fact = Fact::new(
        "kimi",
        &session,
        &format!("{session}:journal:{offset}"),
        &occurred_at,
    );
    // A v4 wire can retain several legacy projections before their step-end
    // events. Queue every exact key by counters so same-sized calls pair FIFO.
    let pending_model = text(value, &["model"]).filter(|model| model.len() <= 1024);
    enqueue(
        state,
        PENDING_RECORDS,
        &signature,
        json!({"model": pending_model, "key": fact.key}),
    );
    fact.parent_native_session_id = child.then_some(parent);
    fact.subagent = child;
    fact.model = model;
    fact.cwd = state.cwd.clone();
    fact.source = format!("native:{file_id}@{offset}");
    fact.buckets = buckets(usage);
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

    fn step_end(time: i64, id: &str, usage: Value) -> Value {
        json!({"type":"context.append_loop_event","time":time,"event":{"type":"step.end","messageId":id,"usage":usage}})
    }

    fn record(time: i64, model: &str, usage: Value) -> Value {
        json!({"type":"usage.record","time":time,"model":model,"usage":usage})
    }

    #[test]
    fn step_end_before_its_record_counts_once_and_takes_the_record_model() {
        let mut state = ReaderState {
            session_id: "root".into(),
            ..Default::default()
        };
        let usage = json!({"inputOther":1,"inputCacheRead":5,"output":2});
        let end = parse(&step_end(1, "m", usage.clone()), 10, "wire", &mut state);
        assert_eq!(end.facts[0].key, "kimi:root:message:m");
        assert_eq!(end.facts[0].model, None);
        // The 11-30 crash: the next record with the same counters met a `null` queue.
        let later = parse(&record(2, "kimi-k3", usage.clone()), 20, "wire", &mut state);
        assert_eq!(later.facts.len(), 1);
        assert_eq!(later.facts[0].key, "kimi:root:message:m");
        assert_eq!(later.facts[0].occurred_at, end.facts[0].occurred_at);
        assert_eq!(later.facts[0].model.as_deref(), Some("kimi-k3"));
        assert_eq!(later.facts[0].buckets.total(), end.facts[0].buckets.total());
        assert!(later.replaced_keys.is_empty());
        // The pair is consumed: a later call of the same size is a request of its own.
        let next = parse(&record(3, "kimi-k3", usage), 30, "wire", &mut state);
        assert_eq!(next.facts[0].key, "kimi:root:journal:30");
    }

    #[test]
    fn mixed_orders_pair_first_in_first_out() {
        let mut state = ReaderState {
            session_id: "root".into(),
            ..Default::default()
        };
        let usage = json!({"inputOther":4,"output":4});
        let first = parse(&record(1, "a", usage.clone()), 1, "wire", &mut state);
        let first_end = parse(&step_end(2, "m1", usage.clone()), 2, "wire", &mut state);
        assert_eq!(first_end.replaced_keys, vec![first.facts[0].key.clone()]);
        assert_eq!(first_end.facts[0].model.as_deref(), Some("a"));
        let second_end = parse(&step_end(3, "m2", usage.clone()), 3, "wire", &mut state);
        let second = parse(&record(4, "b", usage), 4, "wire", &mut state);
        assert_eq!(second.facts[0].key, second_end.facts[0].key);
        assert_eq!(second.facts[0].model.as_deref(), Some("b"));
    }

    #[test]
    fn step_reset_drops_an_unpaired_end() {
        let mut state = ReaderState {
            session_id: "root".into(),
            ..Default::default()
        };
        let usage = json!({"inputOther":1,"output":2});
        parse(&step_end(1, "m", usage.clone()), 1, "wire", &mut state);
        parse(
            &json!({"type":"context.append_loop_event","time":2,"event":{"type":"step.begin"}}),
            2,
            "wire",
            &mut state,
        );
        let later = parse(&record(3, "k", usage), 3, "wire", &mut state);
        assert_eq!(later.facts[0].key, "kimi:root:journal:3");
    }

    #[test]
    fn queues_saved_in_another_shape_do_not_panic() {
        let usage = json!({"inputOther":1,"output":2});
        let signature = signature(&usage);
        for saved in [
            json!({ PENDING_RECORDS: { signature.as_str(): null } }),
            json!({ PENDING_RECORDS: [], PENDING_ENDS: { signature.as_str(): "end" } }),
            json!({ PENDING_RECORDS: { signature.as_str(): [1] }, PENDING_ENDS: [] }),
            json!([]),
        ] {
            let mut state = ReaderState {
                session_id: "root".into(),
                data: saved,
                ..Default::default()
            };
            let journal = parse(&record(1, "k", usage.clone()), 5, "wire", &mut state);
            assert_eq!(journal.facts[0].key, "kimi:root:journal:5");
            let end = parse(&step_end(2, "m", usage.clone()), 6, "wire", &mut state);
            assert_eq!(end.facts[0].key, "kimi:root:message:m");
        }
    }

    #[test]
    fn step_end_carries_its_decode_interval() {
        let mut state = ReaderState {
            session_id: "root".into(),
            ..Default::default()
        };
        let parsed = parse(
            &json!({"type":"context.append_loop_event","time":"2026-01-02T03:04:05Z","event":{
                "type":"step.end","messageId":"m","llmServerDecodeMs":2000,"llmStreamDurationMs":2010,
                "llmFirstTokenLatencyMs":900,"usage":{"inputOther":1,"output":150}}}),
            7,
            "wire",
            &mut state,
        );
        let fact = &parsed.facts[0];
        let start =
            chrono::DateTime::parse_from_rfc3339(fact.started_at.as_deref().unwrap()).unwrap();
        let end = chrono::DateTime::parse_from_rfc3339(fact.ended_at.as_deref().unwrap()).unwrap();
        assert_eq!((end - start).num_milliseconds(), 2000);
    }
}
