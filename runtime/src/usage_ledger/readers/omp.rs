//! Oh My Pi reader, adapted from cc-switch (MIT).
//!
//! Discovery owns the first-line title-slot check when Pi and Oh My Pi share a
//! session root. This parser accepts only the documented title-prefixed OMP
//! files and reuses Pi's bounded JSONL representation.
use crate::usage_ledger::facts::{number, text, timestamp, Fact, Parsed, ReaderState};
use serde_json::Value;
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    if !state.data.is_object() {
        state.data = serde_json::json!({});
    }
    state.data["provider"] = Value::String("omp".into());
    if text(value, &["type"]) == Some("session") {
        if let Some(parent) = text(value, &["parentSession"])
            .filter(|parent| !parent.contains('/') && !parent.contains('\\'))
        {
            state.parent_session_id = Some(parent.to_owned());
            state.data["ompChild"] = Value::Bool(true);
        }
    }
    if text(value, &["type"]) == Some("model_usage") || text(value, &["type"]) == Some("compaction")
    {
        let Some(id) = text(value, &["id"]) else {
            return Parsed::default();
        };
        let Some(at) = value.get("timestamp").and_then(timestamp) else {
            return Parsed::default();
        };
        let session = (!state.session_id.is_empty())
            .then(|| state.session_id.clone())
            .unwrap_or_else(|| format!("file:{file_id}"));
        let usage = value.get("usage").unwrap_or(value);
        let mut f = Fact::new("omp", &session, &format!("{session}:{id}"), &at);
        f.model = text(value, &["model"]).map(str::to_owned);
        f.buckets.input = number(usage, &["input"]);
        f.buckets.cache_read = number(usage, &["cacheRead"]);
        f.buckets.cache_write_unknown = number(usage, &["cacheWrite"]);
        f.buckets.output = number(usage, &["output"]);
        f.source = format!("native:{file_id}@{offset}");
        return Parsed {
            facts: vec![f],
            covered_sessions: vec![session],
            ..Default::default()
        };
    }
    crate::usage_ledger::readers::pi::parse(value, offset, file_id, state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn top_level_model_usage_is_omp() {
        let mut s = ReaderState {
            session_id: "s".into(),
            ..Default::default()
        };
        let p = parse(
            &json!({"type":"model_usage","id":"m","timestamp":1,"model":"x","usage":{"input":1,"output":2}}),
            0,
            "f",
            &mut s,
        );
        assert_eq!(p.facts[0].provider, "omp");
    }

    #[test]
    fn child_journal_credits_its_plain_parent_id() {
        let mut state = ReaderState::default();
        parse(
            &json!({"type":"session","id":"child","parentSession":"parent"}),
            0,
            "f",
            &mut state,
        );
        let parsed = parse(
            &json!({"type":"message","id":"m","timestamp":1,"message":{"role":"assistant","usage":{"input":1}}}),
            1,
            "f",
            &mut state,
        );
        assert_eq!(parsed.facts[0].native_session_id, "parent");
    }
}
