//! WorkBuddy reader, adapted from cc-switch (MIT).
use crate::usage_ledger::facts::{Parsed, ReaderState};
use serde_json::Value;
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    crate::usage_ledger::readers::codebuddy::parse_record(
        "workbuddy",
        value,
        offset,
        file_id,
        state,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn assistant_sdk_token_details_and_event_identity() {
        let mut state = ReaderState::default();
        let mut event = json!({"type":"message","role":"assistant","id":"event-a","sessionId":"session","timestamp":1760000000000_i64,"providerData":{"messageId":"message","stepSeq":2,"usage":{"inputTokens":100,"outputTokens":12,"inputTokensDetails":[{"cached_tokens":30},{"cached_tokens":20}],"outputTokensDetails":[{"reasoning_tokens":3}]}}});
        let a = parse(&event, 0, "file", &mut state);
        event["id"] = json!("event-b");
        let b = parse(&event, 1, "file", &mut state);
        assert_ne!(a.facts[0].key, b.facts[0].key);
        let buckets = &a.facts[0].buckets;
        assert_eq!(buckets.input, Some(50));
        assert_eq!(buckets.cache_read, Some(50));
        assert_eq!(buckets.cache_write_unknown, None);
        assert_eq!(buckets.reasoning, Some(3));
    }
}
