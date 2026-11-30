use super::Database;
use rusqlite::Connection;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn old_fixture(root: &Path) -> PathBuf {
    let fixture = root.join("fixture.sqlite");
    let conn = Connection::open(&fixture).unwrap();
    conn.execute_batch(include_str!("../tests/fixtures/schema-v0.sql"))
        .unwrap();
    drop(conn);
    let path = root.join("copy.sqlite");
    std::fs::copy(fixture, &path).unwrap();
    path
}

fn backups(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root.join("backups"))
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sqlite"))
        .collect()
}

fn value(conn: &Connection, key: &str) -> String {
    conn.query_row("SELECT value FROM metadata WHERE key=?", [key], |row| {
        row.get(0)
    })
    .unwrap()
}

#[test]
fn schema_empty_first_creation_has_no_upgrade_data_to_back_up() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fresh.sqlite");
    drop(Database::open(&path).unwrap());
    assert!(backups(root.path()).is_empty());
    let conn = Connection::open(path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
    let history: Value = serde_json::from_str(&value(&conn, "schema.history")).unwrap();
    assert!(history[0]["backupFile"].is_null());
}

#[test]
fn schema_migration_three_creates_review_draft_tables_and_reopens() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("review-drafts.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    for table in [
        "review_drafts",
        "review_draft_assets",
        "review_draft_imports",
    ] {
        assert!(
            conn.query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
                [table],
                |_| Ok(()),
            )
            .is_ok(),
            "missing {table}"
        );
    }
    drop(conn);
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
}

#[test]
fn schema_migration_four_preserves_legacy_phone_credentials() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("phone-v3.sqlite");
    drop(Database::open(&path).unwrap());
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TABLE device_pairings; DROP TABLE paired_devices;
            CREATE TABLE device_pairings (id TEXT PRIMARY KEY, secret_hash BLOB NOT NULL,
                permission TEXT NOT NULL, created_at TEXT NOT NULL, expires_at TEXT NOT NULL,
                failed_attempts INTEGER NOT NULL DEFAULT 0, consumed_at TEXT);
            CREATE TABLE paired_devices (id TEXT PRIMARY KEY, name TEXT NOT NULL,
                token_hash BLOB NOT NULL UNIQUE, permission TEXT NOT NULL, created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL, last_seen_at TEXT, revoked_at TEXT);
            INSERT INTO paired_devices VALUES ('phone','Phone',X'1234','readonly',
                '2026-11-01T00:00:00Z','2026-11-02T00:00:00Z',NULL,NULL);
            INSERT INTO device_pairings VALUES ('offer',X'5678','fullcontrol',
                '2026-11-01T00:00:00Z','2026-11-01T00:05:00Z',0,NULL);
            UPDATE metadata SET value='3' WHERE key IN ('schema.version','schema.minReader');")
            .unwrap();
    }
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
    let device: (String, Vec<u8>, Option<String>) = conn.query_row(
        "SELECT profile,token_hash,last_address FROM paired_devices WHERE id='phone'", [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(device, ("phone".into(), vec![0x12, 0x34], None));
    let offer: String = conn.query_row("SELECT profile FROM device_pairings WHERE id='offer'", [], |row| row.get(0)).unwrap();
    assert_eq!(offer, "phone");
    drop(conn);
    drop(Database::open(&path).unwrap());
    assert!(backups(root.path()).is_empty(), "additive migration needs no backup");
}

#[test]
fn schema_old_copy_is_backed_up_verified_and_migrated_only_once() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    drop(Database::open(&path).unwrap());
    let files = backups(root.path());
    assert_eq!(files.len(), 1, "destructive upgrade must leave a backup");
    let backup = Connection::open(&files[0]).unwrap();
    assert_eq!(
        backup
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        backup
            .query_row("SELECT name FROM presets", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "Daily"
    );
    let conn = Connection::open(&path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
    assert_eq!(value(&conn, "schema.minReader"), "7");
    let history: Value = serde_json::from_str(&value(&conn, "schema.history")).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 8);
    assert_eq!(history[0]["version"], 1);
    assert!(history[0]["appliedAt"].as_str().is_some());
    assert_eq!(history[0]["appVersion"], crate::RUNTIME_VERSION);
    assert_eq!(
        Path::new(history[0]["backupFile"].as_str().unwrap()),
        files[0]
    );
    assert!(conn.prepare("SELECT * FROM presets").is_err());
    conn.execute_batch("CREATE TABLE presets(id INTEGER); INSERT INTO presets VALUES(7);")
        .unwrap();
    drop(Database::open(&path).unwrap());
    assert_eq!(
        conn.query_row("SELECT id FROM presets", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
    assert_eq!(backups(root.path()), files);
    assert_eq!(
        serde_json::from_str::<Value>(&value(&conn, "schema.history")).unwrap(),
        history
    );
}

/// Most installed databases already lost `presets` on an earlier open; the
/// upgrade then retires only rebuildable usage tables and must not copy a
/// large database on the startup path.
#[test]
fn schema_unversioned_database_without_presets_upgrades_without_a_backup() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE presets;
             CREATE TABLE usage_facts(fact TEXT); INSERT INTO usage_facts VALUES('legacy usage');",
        )
        .unwrap();
    }
    drop(Database::open(&path).unwrap());
    assert!(
        backups(root.path()).is_empty(),
        "nothing unrecoverable to back up"
    );
    let conn = Connection::open(&path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
    let history: Value = serde_json::from_str(&value(&conn, "schema.history")).unwrap();
    assert!(history[0]["backupFile"].is_null());
    assert!(conn.prepare("SELECT * FROM usage_facts").is_err());
    let ledger = crate::usage_ledger::ledger_db::test_connection(&path).unwrap();
    assert_eq!(
        ledger
            .query_row(
                "SELECT value FROM usage_ledger_state WHERE key='ledger-rescan-required'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "1"
    );
}

#[test]
fn schema_backup_failure_keeps_legacy_rows_and_version_zero() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    // A file in place of the directory fails consistently even with admin rights.
    std::fs::write(root.path().join("backups"), "blocked").unwrap();
    let error = Database::open(&path)
        .err()
        .expect("backup failure must stop startup");
    assert!(format!("{error:#}").contains("schema_backup_failed"));
    let conn = Connection::open(path).unwrap();
    assert_eq!(
        conn.query_row("SELECT name FROM presets", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "Daily"
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM metadata WHERE key LIKE 'schema.%'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn schema_future_reader_is_rejected_before_any_writes() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("INSERT INTO metadata VALUES('schema.version','999'); INSERT INTO metadata VALUES('schema.minReader','999');").unwrap();
    let before = std::fs::read(&path).unwrap();
    let error = Database::open(&path)
        .err()
        .expect("future reader must refuse startup");
    assert!(format!("{error:#}").contains("schema_too_new"));
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(backups(root.path()).is_empty());
}

#[test]
fn schema_pre_upgrade_retention_keeps_three_including_new_backup() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    std::fs::create_dir(root.path().join("backups")).unwrap();
    for day in 1..=4 {
        std::fs::write(
            root.path().join(format!(
                "backups/pre-upgrade-v0-to-v1-2000010{day}T000000000000000Z.sqlite"
            )),
            "old",
        )
        .unwrap();
    }
    let manual = root.path().join("backups/manual.sqlite");
    std::fs::write(&manual, "keep").unwrap();
    drop(Database::open(&path).unwrap());
    let files = backups(root.path());
    assert_eq!(
        files.len(),
        4,
        "three pre-upgrade backups plus the manual backup"
    );
    assert!(manual.is_file());
    let current = files
        .iter()
        .find(|p| !p.file_name().unwrap().to_string_lossy().contains("200001") && **p != manual)
        .unwrap();
    let conn = Connection::open(current).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn schema_usage_ledger_stamps_and_rejects_future_writer_and_reader() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = crate::usage_ledger::ledger_db::test_connection(&path).unwrap();
    let version = super::schema::LEDGER_VERSION.to_string();
    assert_eq!(value(&conn, "schema.version"), version);
    assert_eq!(value(&conn, "schema.minReader"), version);
    conn.execute(
        "UPDATE metadata SET value='999' WHERE key='schema.minReader'",
        [],
    )
    .unwrap();
    assert!(format!(
        "{:#}",
        crate::usage_ledger::ledger_db::test_connection(&path).unwrap_err()
    )
    .contains("schema_too_new"));
    assert!(format!(
        "{:#}",
        crate::usage_ledger::ledger_db::reader(&path).unwrap_err()
    )
    .contains("schema_too_new"));
}

#[test]
fn schema_online_backup_includes_uncheckpointed_wal_and_legacy_usage() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        UPDATE presets SET name='In WAL';
        CREATE TABLE usage_facts(fact TEXT); INSERT INTO usage_facts VALUES('legacy usage');",
    )
    .unwrap();
    assert!(path.with_extension("sqlite-wal").is_file());
    drop(Database::open(&path).unwrap());
    let files = backups(root.path());
    let backup = Connection::open(&files[0]).unwrap();
    assert_eq!(
        backup
            .query_row("SELECT name FROM presets", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "In WAL"
    );
    assert_eq!(
        backup
            .query_row("SELECT fact FROM usage_facts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "legacy usage"
    );
    assert!(conn
        .query_row("SELECT COUNT(*) FROM usage_facts", [], |r| r
            .get::<_, i64>(0))
        .is_err());
    let ledger = crate::usage_ledger::ledger_db::test_connection(&path).unwrap();
    assert_eq!(
        ledger
            .query_row(
                "SELECT value FROM usage_ledger_state WHERE key='ledger-rescan-required'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "1"
    );
}

#[test]
fn schema_failed_migration_rolls_back_data_and_version_together() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE preset_references(id TEXT REFERENCES presets(id) ON DELETE RESTRICT);
        INSERT INTO preset_references VALUES('legacy');",
    )
    .unwrap();
    assert!(Database::open(&path).is_err());
    assert_eq!(
        conn.query_row("SELECT name FROM presets", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "Daily"
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM metadata WHERE key LIKE 'schema.%'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    let files = backups(root.path());
    assert_eq!(files.len(), 1);
    assert_eq!(
        Connection::open(&files[0])
            .unwrap()
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn schema_external_write_after_backup_blocks_destructive_migration() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    let mut conn = Connection::open(&path).unwrap();
    let backup = super::schema::prepare_main(&conn, &path).unwrap();
    let writer = Connection::open(&path).unwrap();
    writer
        .execute("UPDATE presets SET name='Written after backup'", [])
        .unwrap();
    let error = super::schema::migrate_main(&mut conn, backup).unwrap_err();
    assert!(format!("{error:#}").contains("schema_backup_failed"));
    assert_eq!(
        conn.query_row("SELECT name FROM presets", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "Written after backup"
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM metadata WHERE key='schema.version'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn schema_failed_main_migration_does_not_clear_existing_ledger_facts() {
    let root = tempfile::tempdir().unwrap();
    let path = old_fixture(root.path());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE usage_facts(fact TEXT); INSERT INTO usage_facts VALUES('old main usage');
        CREATE TABLE preset_references(id TEXT REFERENCES presets(id) ON DELETE RESTRICT);
        INSERT INTO preset_references VALUES('legacy');",
    )
    .unwrap();
    let ledger = crate::usage_ledger::ledger_db::test_connection(&path).unwrap();
    ledger.execute_batch("INSERT INTO usage_facts(fact_key,provider,occurred_at,local_day,native_session_id,subagent,quality,source,parser_version)
        VALUES('survives','codex','2026-01-01T00:00:00Z','2026-01-01','fixture',0,'exact','native:fixture',1);").unwrap();
    assert!(Database::open(&path).is_err());
    let worker = crate::usage_ledger::ledger_db::open_worker(&path).unwrap();
    assert_eq!(
        worker
            .query_row("SELECT fact_key FROM usage_facts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "survives"
    );
    assert_eq!(
        conn.query_row("SELECT fact FROM usage_facts", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "old main usage"
    );
}

#[test]
fn schema_committed_rescan_handoff_retries_on_reopen() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO metadata VALUES('schema.usageRescanRequired','1')",
        [],
    )
    .unwrap();
    let before = backups(root.path());
    drop(Database::open(&path).unwrap());
    assert_eq!(backups(root.path()), before);
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM metadata WHERE key='schema.usageRescanRequired'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    let ledger = crate::usage_ledger::ledger_db::test_connection(&path).unwrap();
    assert_eq!(
        ledger
            .query_row(
                "SELECT value FROM usage_ledger_state WHERE key='ledger-rescan-required'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "1"
    );
}

#[test]
fn schema_first_reader_stamps_an_existing_unversioned_ledger() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.sqlite");
    drop(Database::open(&path).unwrap());
    let legacy = Connection::open(crate::usage_ledger::ledger_db::path_for(&path)).unwrap();
    legacy
        .execute_batch("CREATE TABLE retained(value TEXT); INSERT INTO retained VALUES('keep');")
        .unwrap();
    let reader = crate::usage_ledger::ledger_db::reader(&path).unwrap();
    let reader = reader.lock().unwrap();
    let version = super::schema::LEDGER_VERSION.to_string();
    assert_eq!(value(&reader, "schema.version"), version);
    assert_eq!(value(&reader, "schema.minReader"), version);
    assert_eq!(
        reader
            .query_row("SELECT value FROM retained", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "keep"
    );
}

#[test]
fn schema_migration_five_preserves_listener_preferences_and_defaults_policy_off() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote-v4.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("DROP TABLE remote_access_state;
        CREATE TABLE remote_access_state(singleton INTEGER PRIMARY KEY, enabled INTEGER NOT NULL, port INTEGER, last_error TEXT);
        INSERT INTO remote_access_state VALUES(1,1,12345,'retained');
        UPDATE metadata SET value='4' WHERE key IN ('schema.version','schema.minReader');").unwrap();
    drop(conn);
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    let row: (bool,u16,String,bool) = conn.query_row("SELECT enabled,port,last_error,tailscale_only FROM remote_access_state", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).unwrap();
    assert_eq!(row,(true,12345,"retained".into(),false));
    assert_eq!(value(&conn,"schema.version"),"8");
}

#[test]
fn schema_migration_six_adds_cross_network_settings_off_and_the_device_key_column() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote-v5.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("DROP TABLE remote_access_state;
        CREATE TABLE remote_access_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1), enabled INTEGER NOT NULL,
            port INTEGER, last_error TEXT, tailscale_only INTEGER NOT NULL DEFAULT 0 CHECK(tailscale_only IN (0,1)));
        INSERT INTO remote_access_state VALUES(1,1,23456,NULL,1);
        ALTER TABLE paired_devices DROP COLUMN iroh_endpoint_id;
        UPDATE metadata SET value='5' WHERE key IN ('schema.version','schema.minReader');").unwrap();
    drop(conn);
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    let row: (bool, u16, bool, bool, Option<String>) = conn.query_row(
        "SELECT enabled,port,tailscale_only,iroh_enabled,iroh_relay_url FROM remote_access_state", [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))).unwrap();
    assert_eq!(row, (true, 23456, true, false, None), "existing settings kept; crossing networks starts off");
    let mut columns = conn.prepare("PRAGMA table_info(paired_devices)").unwrap();
    let columns: Vec<String> = columns.query_map([], |row| row.get(1)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert!(columns.iter().any(|column| column == "iroh_endpoint_id"));
    assert_eq!(value(&conn, "schema.version"), "8");
}

#[test]
fn schema_migration_seven_backfills_timeline_without_rewriting_chat_rows() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("timeline-v6.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO sessions(
             id,title,provider,mode,status,created_at,updated_at,followed,read_only,released
         ) VALUES ('chat','Timeline','codex','chat','idle','session-created','session-updated',0,0,0);
         INSERT INTO chat_items(id,session_id,turn_id,kind,data,created_at,timeline_seq)
         VALUES ('z','chat','turn-z','message','{\"id\":\"z\",\"payload\":\"first\"}','same',7),
                ('a','chat','turn-a','message','{\"id\":\"a\",\"payload\":\"second\"}','same',9);
         DROP TRIGGER chat_items_timeline_insert;
         DROP INDEX chat_items_timeline;
         ALTER TABLE chat_items DROP COLUMN timeline_seq;
         UPDATE metadata SET value='6' WHERE key='schema.version';
         UPDATE metadata SET value='6' WHERE key='schema.minReader';",
    )
    .unwrap();
    let before = conn
        .prepare("SELECT id,turn_id,kind,data,created_at FROM chat_items ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    drop(conn);

    drop(Database::open(&path).unwrap());
    assert!(backups(root.path()).is_empty(), "timeline migration is additive");
    let conn = Connection::open(&path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
    assert_eq!(value(&conn, "schema.minReader"), "7");
    let after = conn
        .prepare("SELECT id,turn_id,kind,data,created_at FROM chat_items ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(after, before, "migration preserves every preexisting chat field");
    let ordered = conn
        .prepare("SELECT id,timeline_seq FROM chat_items WHERE session_id='chat' ORDER BY timeline_seq,id")
        .unwrap()
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        ordered,
        vec![
            ("a".to_owned(), crate::db::CHAT_TIMELINE_STRIDE),
            ("z".to_owned(), crate::db::CHAT_TIMELINE_STRIDE * 2),
        ]
    );

    conn.execute(
        "INSERT INTO chat_items(id,session_id,turn_id,kind,data,created_at)
         VALUES ('tail','chat','turn-tail','message','{\"id\":\"tail\"}','later')",
        [],
    )
    .unwrap();
    let tail_seq: i64 = conn
        .query_row("SELECT timeline_seq FROM chat_items WHERE id='tail'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tail_seq, crate::db::CHAT_TIMELINE_STRIDE * 3);
    conn.execute(
        "INSERT INTO chat_items(id,session_id,turn_id,kind,data,created_at)
         VALUES ('z','chat','turn-z','message','changed','changed')
         ON CONFLICT(id) DO UPDATE SET data=excluded.data,turn_id=excluded.turn_id",
        [],
    )
    .unwrap();
    let retained: i64 = conn
        .query_row("SELECT timeline_seq FROM chat_items WHERE id='z'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(retained, crate::db::CHAT_TIMELINE_STRIDE * 2);
}

#[test]
fn schema_migration_eight_backfills_latest_quota_snapshots() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("quota-v7.sqlite");
    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO sessions(id,title,provider,mode,status,created_at,updated_at,followed,read_only,released)
         VALUES ('codex','Codex','codex','chat','idle','2026-11-30T00:00:00Z','2026-11-30T00:00:00Z',0,0,0),
                ('grok','Grok','grok','chat','idle','2026-11-30T00:00:00Z','2026-11-30T00:00:00Z',0,0,0);
         INSERT INTO chat_items(id,session_id,kind,data,created_at) VALUES
           ('codex-recent','codex','message','{\"parts\":[{\"type\":\"status\",\"data\":{\"observedAt\":\"2026-11-30T12:00:00Z\",\"rateLimitsLoaded\":true,\"account\":{\"type\":\"chatgpt\"},\"rateLimits\":[{\"primary\":{\"usedPercent\":10}}]}}]}','2026-11-30T12:00:00Z'),
           ('codex-stale','codex','message','{\"parts\":[{\"type\":\"status\",\"data\":{\"observedAt\":\"2026-11-30T11:00:00Z\",\"rateLimitsLoaded\":true,\"rateLimits\":[{\"primary\":{\"usedPercent\":99}}]}}]}','2026-11-30T12:01:00Z'),
           ('grok-plan','grok','message','{\"parts\":[{\"type\":\"text\",\"data\":{\"kind\":\"plan\",\"rows\":[{\"label\":\"Weekly\",\"percent\":60}]}}]}','2026-11-30T12:02:00Z'),
           ('malformed','grok','message','{not-json','2026-11-30T12:03:00Z');
         DELETE FROM usage_quota_snapshots;
         UPDATE metadata SET value='7' WHERE key IN ('schema.version','schema.minReader');",
    )
    .unwrap();
    drop(conn);

    drop(Database::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    assert_eq!(value(&conn, "schema.version"), "8");
    let codex: String = conn
        .query_row(
            "SELECT limits FROM usage_quota_snapshots WHERE provider='codex'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&codex).unwrap()[0]["primary"]["usedPercent"],
        10
    );
    let grok: String = conn
        .query_row(
            "SELECT limits FROM usage_quota_snapshots WHERE provider='grok'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&grok).unwrap()[0]["percent"], 60);
}
