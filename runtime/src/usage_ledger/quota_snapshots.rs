//! Compact, provider-owned quota snapshots for the Usage page.
//!
//! Provider status cards are durable chat items. Keeping their newest quota
//! payload separately avoids decoding every historical chat item when Usage
//! opens, while leaving the chat item as the canonical observation.

use anyhow::Result;
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

use crate::domain::ChatItem;

#[derive(Debug)]
struct Snapshot {
    provider: String,
    observed_at: String,
    created_at: String,
    item_id: String,
    account: Value,
    limits: Value,
}

pub fn initialize(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS usage_quota_snapshots (
            provider TEXT PRIMARY KEY,
            observed_at TEXT NOT NULL,
            created_at TEXT NOT NULL,
            item_id TEXT NOT NULL,
            account TEXT NOT NULL,
            limits TEXT NOT NULL
        );",
    )?;
    Ok(())
}

/// Stores a new status-card observation only when it outranks the cached one.
/// The order exactly preserves the previous query's `observedAt`, creation time
/// and item-id tie breakers, so late callbacks cannot replace newer snapshots.
pub fn record_item(tx: &Transaction<'_>, session_id: &str, item: &ChatItem) -> Result<()> {
    if !item.parts.iter().any(is_quota_candidate) {
        return Ok(());
    }
    let provider: Option<String> = tx
        .query_row(
            "SELECT provider FROM sessions WHERE id=?",
            [session_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(provider) = provider else {
        return Ok(());
    };
    for snapshot in snapshots_for_item(&provider, item) {
        tx.execute(
            "INSERT INTO usage_quota_snapshots(provider,observed_at,created_at,item_id,account,limits)
             VALUES(?,?,?,?,?,?)
             ON CONFLICT(provider) DO UPDATE SET
                observed_at=excluded.observed_at,
                created_at=excluded.created_at,
                item_id=excluded.item_id,
                account=excluded.account,
                limits=excluded.limits
             WHERE (COALESCE(julianday(excluded.observed_at), -9223372036854775808), excluded.observed_at,
                    excluded.created_at, excluded.item_id)
                 >= (COALESCE(julianday(usage_quota_snapshots.observed_at), -9223372036854775808), usage_quota_snapshots.observed_at,
                     usage_quota_snapshots.created_at, usage_quota_snapshots.item_id)",
            params![
                snapshot.provider,
                snapshot.observed_at,
                snapshot.created_at,
                snapshot.item_id,
                serde_json::to_string(&snapshot.account)?,
                serde_json::to_string(&snapshot.limits)?,
            ],
        )?;
    }
    Ok(())
}

/// Replays historical status cards once during the additive main-schema
/// migration. The query uses SQLite JSON to retain the old reader's accepted
/// shapes without deserializing arbitrary historical chat payloads in Rust.
pub fn backfill(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "WITH snapshots AS (
             SELECT s.provider, i.id AS item_id, i.created_at,
                    part.value,
                    COALESCE(json_extract(part.value,'$.data.observedAt'), i.created_at) observed_at
             FROM chat_items i
             JOIN sessions s ON s.id=i.session_id
             JOIN json_each(CASE WHEN json_valid(i.data) THEN i.data ELSE NULL END,'$.parts') part
             WHERE part.type='object' AND (
                 (s.provider='codex' AND json_extract(part.value,'$.data.rateLimitsLoaded')=1)
                 OR (s.provider IN ('kimi','grok')
                     AND json_extract(part.value,'$.data.kind')='plan'
                     AND json_array_length(part.value,'$.data.rows') > 0)
             )
         ), ranked AS (
             SELECT *, ROW_NUMBER() OVER (
                 PARTITION BY provider
                 ORDER BY julianday(observed_at) DESC, observed_at DESC, created_at DESC, item_id DESC
             ) ordinal
             FROM snapshots
         )
         INSERT INTO usage_quota_snapshots(provider,observed_at,created_at,item_id,account,limits)
         SELECT provider, observed_at, created_at, item_id,
                CASE WHEN provider='codex'
                     THEN COALESCE(json_extract(value,'$.data.account'),'null')
                     ELSE 'null' END,
                CASE WHEN provider='codex'
                     THEN COALESCE(json_extract(value,'$.data.rateLimits'),'[]')
                     ELSE COALESCE(json_extract(value,'$.data.rows'),'[]') END
         FROM ranked WHERE ordinal=1
         ON CONFLICT(provider) DO UPDATE SET
             observed_at=excluded.observed_at,
             created_at=excluded.created_at,
             item_id=excluded.item_id,
             account=excluded.account,
             limits=excluded.limits
         WHERE (COALESCE(julianday(excluded.observed_at), -9223372036854775808), excluded.observed_at,
                excluded.created_at, excluded.item_id)
             >= (COALESCE(julianday(usage_quota_snapshots.observed_at), -9223372036854775808), usage_quota_snapshots.observed_at,
                 usage_quota_snapshots.created_at, usage_quota_snapshots.item_id);",
    )?;
    Ok(())
}

/// Reject the normal text, tool, and delta path before paying for a session
/// lookup. Provider-specific validation remains in `snapshot_for_part`.
fn is_quota_candidate(part: &Value) -> bool {
    let Some(data) = part.get("data") else {
        return false;
    };
    data.get("rateLimitsLoaded").and_then(Value::as_bool) == Some(true)
        || (data.get("kind").and_then(Value::as_str) == Some("plan")
            && data
                .get("rows")
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty()))
}

fn snapshots_for_item(provider: &str, item: &ChatItem) -> Vec<Snapshot> {
    item.parts
        .iter()
        .filter_map(|part| snapshot_for_part(provider, item, part))
        .collect()
}

fn snapshot_for_part(provider: &str, item: &ChatItem, part: &Value) -> Option<Snapshot> {
    let data = part.get("data")?;
    let (account, limits) = if provider == "codex"
        && data.get("rateLimitsLoaded").and_then(Value::as_bool) == Some(true)
    {
        (
            data.get("account").cloned().unwrap_or(Value::Null),
            data.get("rateLimits").cloned().unwrap_or_else(|| json!([])),
        )
    } else if matches!(provider, "kimi" | "grok")
        && data.get("kind").and_then(Value::as_str) == Some("plan")
        && data
            .get("rows")
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.is_empty())
    {
        (
            Value::Null,
            data.get("rows").cloned().unwrap_or_else(|| json!([])),
        )
    } else {
        return None;
    };
    Some(Snapshot {
        provider: provider.to_owned(),
        observed_at: data
            .get("observedAt")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(&item.created_at)
            .to_owned(),
        created_at: item.created_at.clone(),
        item_id: item.id.clone(),
        account,
        limits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    fn item(id: &str, created_at: &str, data: Value) -> ChatItem {
        ChatItem {
            id: id.into(),
            role: "assistant".into(),
            parts: vec![json!({"type":"status","data":data})],
            created_at: created_at.into(),
            turn_id: None,
            elapsed_ms: None,
            turn_status: None,
            turn_origin: None,
            fork_anchor: None,
            turn_model: None,
            turn_usage: None,
            turn_review: None,
        }
    }

    #[test]
    fn later_observation_wins_and_a_stale_callback_cannot_replace_it() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE sessions(id TEXT PRIMARY KEY, provider TEXT NOT NULL);")
            .unwrap();
        initialize(&conn).unwrap();
        conn.execute("INSERT INTO sessions VALUES('s','codex')", [])
            .unwrap();
        let recent = item(
            "recent",
            "2026-11-30T12:00:00Z",
            json!({"observedAt":"2026-11-30T12:00:00Z","rateLimitsLoaded":true,"rateLimits":[{"primary":{"usedPercent":10}}]}),
        );
        let stale = item(
            "stale",
            "2026-11-30T12:01:00Z",
            json!({"observedAt":"2026-11-30T11:59:00Z","rateLimitsLoaded":true,"rateLimits":[{"primary":{"usedPercent":99}}]}),
        );
        let tx = conn.transaction().unwrap();
        record_item(&tx, "s", &recent).unwrap();
        record_item(&tx, "s", &stale).unwrap();
        tx.commit().unwrap();
        let limits: String = conn
            .query_row(
                "SELECT limits FROM usage_quota_snapshots WHERE provider='codex'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&limits).unwrap()[0]["primary"]["usedPercent"],
            10
        );
    }
}
