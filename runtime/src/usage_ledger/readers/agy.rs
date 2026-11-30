//! Antigravity transcript reader, adapted from cc-switch, MIT.
//!
//! The durable transcript is JSONL. Conversation SQLite files only enrich model
//! and timing there, so this reader deliberately treats transcript counters as
//! authoritative and never opens a provider database from the line scanner.
use super::db_snapshot;
use crate::usage_ledger::facts::{number, text, timestamp, Buckets, Fact, Parsed, ReaderState};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub fn initial_state(path: &Path) -> ReaderState {
    let session_id = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .or_else(|| path.file_stem().and_then(|v| v.to_str()))
        .filter(|v| !v.is_empty())
        .unwrap_or_default()
        .to_owned();
    ReaderState {
        session_id,
        ..Default::default()
    }
}

fn companion_database(transcript: &Path, session: &str) -> Option<PathBuf> {
    let brain = transcript.parent()?.parent()?.parent()?.parent()?;
    if brain.file_name().and_then(|v| v.to_str()) != Some("brain") {
        return None;
    }
    let base = brain.parent()?;
    let path = base.join("conversations").join(format!("{session}.db"));
    (path.is_file()
        && path
            .canonicalize()
            .ok()?
            .starts_with(base.canonicalize().ok()?))
    .then_some(path)
}
pub fn summary_database(transcript: &Path) -> Option<PathBuf> {
    let brain = transcript.parent()?.parent()?.parent()?.parent()?;
    if brain.file_name().and_then(|v| v.to_str()) != Some("brain") {
        return None;
    }
    let path = brain.parent()?.join("conversation_summaries.db");
    path.is_file().then_some(path)
}
pub struct SummaryIndex {
    db: Option<Connection>,
    temp_dir: PathBuf,
}
impl Drop for SummaryIndex {
    fn drop(&mut self) {
        drop(self.db.take());
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}
impl SummaryIndex {
    pub fn open(path: &Path) -> Option<Self> {
        let (dir, snapshot, _) = db_snapshot::snapshot(path, "agy-summary").ok()?;
        let result = (|| {
            let db = Connection::open(snapshot).ok()?;
            db.pragma_update(None, "query_only", "ON").ok()?;
            Some(Self {
                db: Some(db),
                temp_dir: dir.clone(),
            })
        })();
        if result.is_none() {
            let _ = fs::remove_dir_all(dir);
        }
        result
    }
    pub fn parent(&self, session: &str) -> Option<String> {
        self.db.as_ref()?.query_row("SELECT parent_conversation_id FROM conversation_summaries WHERE conversation_id=?1",[session],|row|row.get::<_,Option<String>>(0)).optional().ok()?.flatten().filter(|id| id != session && !id.trim().is_empty() && id.len() <= 512)
    }
}
fn normalize_model(model: String) -> String {
    if model.contains(' ') {
        model
            .to_ascii_lowercase()
            .replace(" (", "-")
            .replace(['(', ')'], "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
    } else {
        model
    }
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *bytes.get(*at)?;
        *at += 1;
        out |= u64::from(b & 127) << shift;
        if b & 128 == 0 {
            return Some(out);
        }
    }
    None
}
fn field(bytes: &[u8], wanted: u32) -> Option<Vec<u8>> {
    let mut at = 0;
    while at < bytes.len() {
        let tag = varint(bytes, &mut at)?;
        let wire = tag & 7;
        let id = (tag >> 3) as u32;
        match wire {
            0 => {
                varint(bytes, &mut at)?;
            }
            1 => {
                at = at.checked_add(8)?;
                bytes.get(at - 8..at)?;
            }
            2 => {
                let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
                let end = at.checked_add(len)?;
                let value = bytes.get(at..end)?;
                at = end;
                if id == wanted {
                    return Some(value.to_vec());
                }
            }
            5 => {
                at = at.checked_add(4)?;
                bytes.get(at - 4..at)?;
            }
            _ => return None,
        }
    }
    None
}
fn duration_millis(bytes: &[u8]) -> Option<i64> {
    let seconds = field_varint(bytes, 1).unwrap_or(0) as i64;
    let nanos = field_varint(bytes, 2).unwrap_or(0) as i64;
    seconds
        .checked_mul(1_000)?
        .checked_add(nanos / 1_000_000)
        .filter(|value| *value >= 0)
}
fn field_varint(bytes: &[u8], wanted: u32) -> Option<u64> {
    let mut at = 0;
    while at < bytes.len() {
        let tag = varint(bytes, &mut at)?;
        let id = (tag >> 3) as u32;
        match tag & 7 {
            0 => {
                let value = varint(bytes, &mut at)?;
                if id == wanted {
                    return Some(value);
                }
            }
            1 => at = at.checked_add(8)?,
            2 => {
                let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
                at = at.checked_add(len)?
            }
            5 => at = at.checked_add(4)?,
            _ => return None,
        };
        if at > bytes.len() {
            return None;
        }
    }
    None
}
pub struct Enrichment {
    db: Option<Connection>,
    temp_dir: PathBuf,
}
impl Drop for Enrichment {
    fn drop(&mut self) {
        drop(self.db.take());
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}
pub fn companion_revision(transcript: &Path) -> String {
    let session = transcript
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    let Some(path) = companion_database(transcript, session) else {
        return "none".into();
    };
    [
        path.clone(),
        path.with_file_name(format!(
            "{}-wal",
            path.file_name()
                .and_then(|v| v.to_str())
                .unwrap_or_default()
        )),
    ]
    .into_iter()
    .filter_map(|path| fs::metadata(path).ok())
    .map(|meta| {
        format!(
            "{}:{}",
            meta.len(),
            meta.modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )
    })
    .collect::<Vec<_>>()
    .join(":")
}
pub fn load_enrichment(transcript: &Path) -> Option<Enrichment> {
    let session = transcript
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())?;
    let path = companion_database(transcript, session)?;
    let (dir, snapshot, _) = db_snapshot::snapshot(&path, "agy").ok()?;
    let db = Connection::open(snapshot).ok()?;
    db.pragma_update(None, "query_only", "ON").ok()?;
    Some(Enrichment {
        db: Some(db),
        temp_dir: dir,
    })
}
impl Enrichment {
    fn lookup(&self, step: u64) -> Option<(Option<String>, Option<(i64, i64)>)> {
        (|| {
            let step: i64 = step.try_into().ok()?;
            let db = self.db.as_ref()?;
            let metadata = db
                .prepare_cached("SELECT metadata FROM steps WHERE idx=?1 AND step_type=15")
                .ok()?
                .query_row([step], |r| r.get::<_, Option<Vec<u8>>>(0))
                .optional()
                .ok()?
                .flatten()?;
            let reference = field(&metadata, 20)?;
            // Protobuf omits the default value for generation index zero.
            let generation: i64 = field_varint(&reference, 3).unwrap_or(0).try_into().ok()?;
            let data: Vec<u8> = db
                .prepare_cached("SELECT data FROM gen_metadata WHERE idx=?1")
                .ok()?
                .query_row([generation], |r| r.get(0))
                .optional()
                .ok()??;
            let response = field(&data, 1)?;
            let model = field(&response, 21)
                .or_else(|| field(&response, 19))
                .and_then(|v| String::from_utf8(v).ok())
                .filter(|v| !v.trim().is_empty() && !v.eq_ignore_ascii_case("unknown"))
                .map(normalize_model);
            let timing = (|| {
                let first = duration_millis(&field(&response, 11)?)?;
                let stream = duration_millis(&field(&response, 12)?)?;
                (stream > 0)
                    .then(|| first.checked_add(stream).map(|end| (first, end)))
                    .flatten()
            })();
            Some((model, timing))
        })()
    }
    pub fn apply(&self, parsed: &mut Parsed) {
        for fact in &mut parsed.facts {
            let Some(step) = fact.key.rsplit(':').next().and_then(|s| s.parse().ok()) else {
                continue;
            };
            let Some((model, timing)) = self.lookup(step) else {
                continue;
            };
            if fact
                .model
                .as_deref()
                .is_none_or(|model| model.eq_ignore_ascii_case("unknown"))
            {
                fact.model = model
            }
            if let Some((first, total)) = timing {
                if let Ok(at) = chrono::DateTime::parse_from_rfc3339(&fact.occurred_at) {
                    fact.started_at = at
                        .checked_add_signed(chrono::Duration::milliseconds(first))
                        .map(|time| {
                            time.with_timezone(&chrono::Utc)
                                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                        });
                    fact.ended_at = at
                        .checked_add_signed(chrono::Duration::milliseconds(total))
                        .map(|time| {
                            time.with_timezone(&chrono::Utc)
                                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                        });
                }
            }
        }
    }
}

/// Every completed planner response has stable `(session, step_index)` identity.
/// A rewritten line therefore replaces its earlier fact rather than double counts.
pub fn parse(value: &Value, offset: u64, file_id: &str, state: &mut ReaderState) -> Parsed {
    let mut parsed = Parsed::default();
    if text(value, &["type"]) != Some("PLANNER_RESPONSE")
        || text(value, &["status"]) != Some("DONE")
    {
        return parsed;
    }
    let Some(step) = value.get("step_index").and_then(Value::as_u64) else {
        parsed
            .problems
            .push("antigravity completed response has no step index".into());
        return parsed;
    };
    let Some(at) = value
        .get("created_at")
        .or_else(|| value.get("timestamp"))
        .and_then(timestamp)
    else {
        parsed
            .problems
            .push("antigravity completed response has no timestamp".into());
        return parsed;
    };
    if state.session_id.is_empty() {
        parsed
            .problems
            .push("antigravity transcript has no session id".into());
        return parsed;
    }
    let input = number(value, &["input_tokens"]);
    let output = number(value, &["output_tokens"]);
    let cache_read = number(value, &["cache_read_tokens"]);
    let cache_write = number(value, &["cache_write_tokens"]);
    if [input, output, cache_read, cache_write]
        .iter()
        .all(Option::is_none)
    {
        return parsed;
    }
    if [input, output, cache_read, cache_write]
        .into_iter()
        .flatten()
        .all(|value| value == 0)
    {
        return parsed;
    }
    let session = state.session_id.clone();
    let mut fact = Fact::new("agy", &session, &format!("{session}:{step}"), &at);
    fact.model = text(value, &["model"])
        .filter(|m| !m.trim().is_empty())
        .map(str::to_owned)
        .map(normalize_model)
        .filter(|model| !model.eq_ignore_ascii_case("unknown"));
    fact.buckets = Buckets {
        input,
        output,
        cache_read,
        cache_write_unknown: cache_write,
        ..Default::default()
    };
    fact.quality = "exact".into();
    fact.source = format!("native:{file_id}@{offset}");
    fact.parent_native_session_id = state.parent_session_id.clone();
    fact.subagent = fact.parent_native_session_id.is_some();
    parsed.covered_sessions.push(session);
    parsed.facts.push(fact);
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;
    #[test]
    fn completed_steps_have_stable_keys_and_disjoint_cache() {
        let mut state = ReaderState {
            session_id: "s".into(),
            ..Default::default()
        };
        let p = parse(
            &json!({"type":"PLANNER_RESPONSE","status":"DONE","step_index":1,"created_at":"2026-01-01T00:00:00Z","model":"gemini-4","input_tokens":80,"cache_read_tokens":20,"output_tokens":12}),
            0,
            "f",
            &mut state,
        );
        assert_eq!(p.facts[0].key, "agy:s:1");
        assert_eq!(p.facts[0].buckets.input, Some(80));
        assert_eq!(p.facts[0].buckets.cache_read, Some(20));
    }
    #[test]
    fn companion_snapshot_backfills_unknown_model() {
        let root = tempfile::tempdir().unwrap();
        let transcript = root
            .path()
            .join("brain/s/.system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, b"").unwrap();
        std::fs::create_dir(root.path().join("conversations")).unwrap();
        let db = Connection::open(root.path().join("conversations/s.db")).unwrap();
        db.execute_batch("CREATE TABLE steps(idx INTEGER,step_type INTEGER,metadata BLOB); CREATE TABLE gen_metadata(idx INTEGER,data BLOB);").unwrap();
        // Omitted scalar index means generation zero. The response contains
        // wait and generation duration messages followed by the model.
        db.execute("INSERT INTO steps VALUES(1,15,?1)", [vec![0xA2_u8, 1, 0]])
            .unwrap();
        db.execute(
            "INSERT INTO gen_metadata VALUES(0,?1)",
            [vec![
                0x0A, 13, 0x5A, 2, 8, 1, 0x62, 2, 8, 2, 0x9A, 1, 2, b'm', b'1',
            ]],
        )
        .unwrap();
        drop(db);
        let mut state = initial_state(&transcript);
        let mut parsed = parse(
            &json!({"type":"PLANNER_RESPONSE","status":"DONE","step_index":1,"created_at":"2026-01-01T00:00:00Z","model":"unknown","input_tokens":1}),
            0,
            "t",
            &mut state,
        );
        load_enrichment(&transcript).unwrap().apply(&mut parsed);
        assert_eq!(parsed.facts[0].model.as_deref(), Some("m1"));
        assert_eq!(
            parsed.facts[0].started_at.as_deref(),
            Some("2026-01-01T00:00:01.000Z")
        );
        assert_eq!(
            parsed.facts[0].ended_at.as_deref(),
            Some("2026-01-01T00:00:03.000Z")
        );
    }
}
