//! ZCode `model_usage` reader, adapted from cc-switch, MIT.
use super::db_snapshot;
use super::opencode::DatabaseRead;
use crate::usage_ledger::facts::{Buckets, Fact};
use anyhow::Result;
use rusqlite::Connection;
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub fn read_database(
    path: &Path,
    emit: &mut dyn FnMut(Fact) -> Result<()>,
    cancelled: &AtomicBool,
) -> Result<DatabaseRead> {
    let (dir, snapshot, bytes_read) = db_snapshot::snapshot(path, "zcode")?;
    let result = (|| {
        let db = Connection::open(snapshot)?;
        db.pragma_update(None, "query_only", "ON")?;
        let mut q = db.prepare("SELECT id, provider_id, model_id, COALESCE(input_tokens,0), COALESCE(output_tokens,0), COALESCE(reasoning_tokens,0), cache_read_input_tokens, cache_creation_input_tokens, started_at, session_id, duration_ms, time_to_first_token_ms FROM model_usage WHERE status IS NULL OR status != 'running'")?;
        let mut rows = q.query([])?;
        let mut out = DatabaseRead {
            bytes_read,
            ..Default::default()
        };
        while let Some(row) = rows.next()? {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            let id: String = row.get(0)?;
            let model: Option<String> = row.get(2)?;
            let started: Option<i64> = row.get(8)?;
            let session: Option<String> = row.get(9)?;
            let duration: Option<i64> = row.get(10)?;
            let first_token: Option<i64> = row.get(11)?;
            // ZCode stores Unix milliseconds even for small fixture values.
            let Some(occurred_at) = started.and_then(timestamp_millis) else {
                continue;
            };
            let session = session.unwrap_or_else(|| "zcode".into());
            let mut f = Fact::new("zcode", &session, &id, &occurred_at);
            f.model = model;
            f.source = format!("native:zcode.db@{id}");
            f.buckets = Buckets {
                input: Some(row.get(3)?),
                output: Some(row.get::<_, i64>(4)?.saturating_add(row.get(5)?)),
                reasoning: Some(row.get(5)?),
                cache_read: row.get(6)?,
                cache_write_unknown: row.get(7)?,
                ..Default::default()
            };
            f.started_at = first_token
                .filter(|value| *value >= 0)
                .and_then(|value| timestamp_millis(started.unwrap_or(0).saturating_add(value)));
            f.ended_at = duration
                .filter(|v| *v >= 0)
                .and_then(|v| timestamp_millis(started.unwrap_or(0).saturating_add(v)));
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
    use rusqlite::{params, Connection};
    #[test]
    fn imports_completed_usage_and_skips_running_rows() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("db.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE model_usage(id TEXT,provider_id TEXT,model_id TEXT,input_tokens INTEGER,output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_input_tokens INTEGER,cache_creation_input_tokens INTEGER,duration_ms INTEGER,status TEXT,started_at INTEGER,session_id TEXT,time_to_first_token_ms INTEGER);").unwrap();
        db.execute(
            "INSERT INTO model_usage VALUES (?1,'p','m',10,2,3,4,5,20,'completed',100000,'s',5)",
            params!["a"],
        )
        .unwrap();
        db.execute(
            "INSERT INTO model_usage VALUES ('b','p','m',1,1,0,0,0,0,'running',100000,'s',NULL)",
            [],
        )
        .unwrap();
        drop(db);
        let mut facts = Vec::new();
        let result = read_database(
            &path,
            &mut |fact| {
                facts.push(fact);
                Ok(())
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(result.facts, 1);
        assert_eq!(facts[0].buckets.output, Some(5));
        assert_eq!(facts[0].occurred_at, "1970-01-01T00:01:40.000Z");
    }
}
