//! MiniMax Code's committed SQLite usage projection, adapted from cc-switch, MIT.
use super::db_snapshot;
use super::opencode::DatabaseRead;
use crate::usage_ledger::facts::{Buckets, Fact};
use anyhow::Result;
use rusqlite::{params, Connection};
use std::{
    collections::HashSet,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub fn read_database(
    path: &Path,
    emit: &mut dyn FnMut(Fact) -> Result<()>,
    cancelled: &AtomicBool,
) -> Result<DatabaseRead> {
    let (dir, snapshot, bytes_read) = db_snapshot::snapshot(path, "mcode")?;
    let result = (|| {
        let db = Connection::open(snapshot)?;
        db.pragma_update(None, "query_only", "ON")?;
        let mut q = db.prepare(
            "SELECT id, session_id, model, ts, input_tokens, output_tokens, reasoning_tokens,
                    cache_read_tokens, cache_write_tokens, cost_usd
             FROM local_runtime_token_usage ORDER BY id",
        )?;
        let mut turn = db
            .prepare("SELECT turn_id FROM local_runtime_token_usage WHERE id = ?1")
            .ok();
        let timing_sql =
            "SELECT created_at_ms, json_extract(data_json, '$.usage.request_duration_ms'),
                                 json_extract(data_json, '$.usage.decode_duration_ms')
                          FROM local_runtime_message_rows
                          WHERE session_id = ?1 AND role = 'assistant'
                            AND created_at_ms BETWEEN ?2 AND ?2 + 10000000
                            AND json_extract(data_json, '$.usage.input_tokens') = ?3
                            AND json_extract(data_json, '$.usage.output_tokens') = ?4";
        let mut timing = db
            .prepare(&format!(
                "{timing_sql} AND (?5 IS NULL OR turn_id = ?5) ORDER BY created_at_ms LIMIT 8"
            ))
            .or_else(|_| {
                db.prepare(&format!(
                    "{timing_sql} AND ?5 IS NULL ORDER BY created_at_ms LIMIT 8"
                ))
            })
            .ok();
        let mut models = db
            .prepare(
                "SELECT json_extract(data_json, '$.model') FROM local_runtime_pi_history_rows
             WHERE session_id = ?1 AND created_at_ms = ?2 AND role = 'assistant'
               AND length(trim(json_extract(data_json, '$.model'))) > 0 LIMIT 1",
            )
            .ok();
        // Only legacy facts missing a model consult this projection. SQLite returns
        // one model string without sending a whole session history to the reader.
        let mut legacy = db
            .prepare(
                "SELECT json_extract(message.value, '$.model')
             FROM local_runtime_messages, json_each(pi_history_json) AS message
             WHERE session_id = ?1 AND json_valid(pi_history_json)
               AND json_extract(message.value, '$.role') = 'assistant'
               AND json_extract(message.value, '$.timestamp') = ?2
               AND length(trim(json_extract(message.value, '$.model'))) > 0 LIMIT 1",
            )
            .ok();
        let mut used_timing = HashSet::new();
        let mut rows = q.query([])?;
        let mut out = DatabaseRead {
            bytes_read,
            ..Default::default()
        };
        while let Some(row) = rows.next()? {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            let id: i64 = row.get(0)?;
            let session: String = row.get(1)?;
            let ts: i64 = row.get(3)?;
            // MiniMax Code stores Unix milliseconds, including small test values.
            let Some(at) = timestamp_millis(ts) else {
                continue;
            };
            let mut f = Fact::new("mcode", &session, &format!("{session}:{id}"), &at);
            // Namespaced custom-provider models are provider-native identities.
            // Keep them intact so separate routed models never collapse.
            f.model = row
                .get::<_, Option<String>>(2)?
                .filter(|model| !model.trim().is_empty())
                .or_else(|| {
                    models
                        .as_mut()?
                        .query_row(params![session, ts], |row| row.get(0))
                        .ok()
                })
                .or_else(|| {
                    legacy
                        .as_mut()?
                        .query_row(params![session, ts], |row| row.get(0))
                        .ok()
                });
            f.source = format!("native:mcode.db@{id}");
            let raw_output: Option<i64> = row.get(5)?;
            let reasoning: Option<i64> = row.get(6)?;
            f.buckets = Buckets {
                input: row.get(4)?,
                output: raw_output.map(|value| value.saturating_add(reasoning.unwrap_or(0))),
                reasoning,
                cache_read: row.get(7)?,
                cache_write_unknown: row.get(8)?,
                ..Default::default()
            };
            f.reported_cost = row
                .get::<_, Option<f64>>(9)?
                .filter(|v| v.is_finite() && *v > 0.0);
            if let (Some(input), Some(output), Some(statement)) =
                (f.buckets.input, raw_output, timing.as_mut())
            {
                let turn_id = turn.as_mut().and_then(|statement| {
                    statement
                        .query_row([id], |row| row.get::<_, Option<String>>(0))
                        .ok()
                        .flatten()
                });
                let found = statement
                    .query_map(params![session, ts, input, output, turn_id], |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<f64>>(1)?,
                            row.get::<_, Option<f64>>(2)?,
                        ))
                    })
                    .ok()
                    .and_then(|rows| {
                        rows.filter_map(|value| value.ok())
                            .find(|(created, _, _)| used_timing.insert((session.clone(), *created)))
                    });
                if let Some((_, Some(request), decode)) = found.filter(|(_, request, _)| {
                    request.is_some_and(|value| {
                        value.is_finite() && value > 0.0 && value <= 10_000_000.0
                    })
                }) {
                    let total = request.round() as i64;
                    let first = decode
                        .filter(|value| value.is_finite() && *value >= 0.0 && *value <= request)
                        .map(|value| (request - value).round() as i64)
                        .unwrap_or(0);
                    if let Some(start) =
                        chrono::DateTime::from_timestamp_millis(ts.saturating_add(first))
                    {
                        f.started_at =
                            Some(start.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                    }
                    if let Some(end) =
                        chrono::DateTime::from_timestamp_millis(ts.saturating_add(total))
                    {
                        f.ended_at = Some(end.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                    }
                }
            }
            emit(f)?;
            out.facts += 1;
        }
        Ok(out)
    })();
    let _ = fs::remove_dir_all(dir);
    result
}
fn timestamp_millis(value: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(value)
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    #[test]
    fn preserves_namespaced_models_and_unknown_zero_cost() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("mcode.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE local_runtime_token_usage(id INTEGER,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,cache_write_tokens INTEGER,cost_usd REAL); CREATE TABLE local_runtime_message_rows(session_id TEXT,role TEXT,created_at_ms INTEGER,data_json TEXT); INSERT INTO local_runtime_token_usage VALUES(1,'s','custom:route/vendor/model',100000,1,2,3,4,5,0); INSERT INTO local_runtime_message_rows VALUES('s','assistant',100000,'{\"usage\":{\"input_tokens\":1,\"output_tokens\":2,\"request_duration_ms\":100,\"decode_duration_ms\":80}}');").unwrap();
        drop(db);
        let mut facts = Vec::new();
        read_database(
            &path,
            &mut |fact| {
                facts.push(fact);
                Ok(())
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(facts[0].model.as_deref(), Some("custom:route/vendor/model"));
        assert_eq!(facts[0].occurred_at, "1970-01-01T00:01:40.000Z");
        assert_eq!(facts[0].buckets.output, Some(5));
        assert_eq!(facts[0].reported_cost, None);
        assert_eq!(
            facts[0].started_at.as_deref(),
            Some("1970-01-01T00:01:40.020Z")
        );
        assert_eq!(
            facts[0].ended_at.as_deref(),
            Some("1970-01-01T00:01:40.100Z")
        );
    }

    #[test]
    fn recovers_missing_models_from_current_and_legacy_history() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("mcode.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(r#"
          CREATE TABLE local_runtime_token_usage(id INTEGER,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,cache_write_tokens INTEGER,cost_usd REAL);
          CREATE TABLE local_runtime_pi_history_rows(session_id TEXT,role TEXT,created_at_ms INTEGER,data_json TEXT);
          CREATE TABLE local_runtime_messages(session_id TEXT,pi_history_json TEXT);
          INSERT INTO local_runtime_token_usage VALUES(1,'s',NULL,100000,1,2,0,NULL,NULL,NULL),(2,'s',NULL,200000,1,2,0,NULL,NULL,NULL);
          INSERT INTO local_runtime_pi_history_rows VALUES('s','assistant',100000,'{"model":"MiniMax-M2.5"}');
          INSERT INTO local_runtime_messages VALUES('s','[{"role":"assistant","timestamp":200000,"model":"MiniMax-M2.7"}]');
        "#).unwrap();
        drop(db);
        let mut models = Vec::new();
        read_database(
            &path,
            &mut |fact| {
                models.push(fact.model);
                Ok(())
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            models,
            [Some("MiniMax-M2.5".into()), Some("MiniMax-M2.7".into())]
        );
    }
}
