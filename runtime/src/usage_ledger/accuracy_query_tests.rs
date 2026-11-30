use super::{discovery, facts::Fact, ledger_db, queries, quota_snapshots, scanner, store, time};
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, sync::atomic::AtomicBool};

fn scratch() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage-ledger-accuracy.sqlite");
    let database = crate::db::Database::open(&path).unwrap();
    drop(database);
    (dir, ledger_db::test_connection(&path).unwrap())
}

fn timestamp(millis: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(millis)
        .unwrap()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn native_fact(key: &str, occurred_at: String, input: i64) -> Fact {
    let mut fact = Fact::new("fixture", "native", key, &occurred_at);
    fact.model = Some("fixture-model".into());
    fact.buckets.input = Some(input);
    fact.source = format!("native:range@{key}");
    fact
}

#[test]
fn request_pages_select_the_same_native_and_live_scope_as_aggregates() {
    let (_dir, conn) = scratch();
    let at = "2026-10-03T12:00:00.000Z";
    ledger_db::fixture_main(&conn)
        .execute(
            "INSERT INTO sessions(id,title,provider,mode,status,created_at,updated_at,native_id)
         VALUES('inside-threadterm','Fixture','live-provider','chat','idle',?1,?1,'live-session')",
            [at],
        )
        .unwrap();
    let native = native_fact("outside", at.into(), 10);
    let mut live = Fact::new("live-provider", "live-session", "inside", at);
    live.source = "live:usage-record".into();
    live.threadterm_session_id = Some("inside-threadterm".into());
    live.buckets.input = Some(5);
    let mut unbound = Fact::new("unbound-provider", "old-session", "unbound", at);
    unbound.source = "live:usage-record".into();
    unbound.buckets.input = Some(25);
    store::upsert_facts(&conn, &[native, live, unbound]).unwrap();

    for (filters, requests) in [
        (json!({}), 3),
        (json!({"includeOutside":false}), 1),
        (json!({"scope":"outside"}), 2),
        (json!({"nativeProvidersDisabled":["fixture"]}), 2),
        (json!({"enabledProviders":["fixture"]}), 2),
        (
            json!({"scope":"outside","nativeProvidersDisabled":["fixture"]}),
            1,
        ),
    ] {
        let params = json!({"filters":filters});
        let summary = queries::query(&conn, "usage.ledger.summary", &params).unwrap();
        let page = queries::query(&conn, "usage.ledger.requests", &params).unwrap();
        assert_eq!(summary["requests"], requests, "{params}");
        assert_eq!(
            page["items"].as_array().unwrap().len(),
            requests as usize,
            "{params}"
        );
    }
}

#[test]
fn cache_hit_speed_outliers_request_paging_and_quota_snapshots_are_exact() {
    let (_dir, conn) = scratch();
    let mut accepted = native_fact("request-a", "2026-10-03T12:00:00.000Z".into(), 10);
    accepted.provider = "alpha".into();
    accepted.key = "alpha:request-a".into();
    accepted.native_session_id = "alpha-session".into();
    accepted.model = Some("model-a".into());
    accepted.buckets.cache_read = Some(90);
    accepted.buckets.output = Some(100);
    accepted.started_at = Some("2026-10-03T11:59:58.000Z".into());
    accepted.ended_at = Some("2026-10-03T12:00:00.000Z".into());

    let mut outlier = native_fact("request-b", "2026-10-03T12:00:00.000Z".into(), 20);
    outlier.provider = "beta".into();
    outlier.key = "beta:request-b".into();
    outlier.native_session_id = "beta-session".into();
    outlier.model = Some("model-b".into());
    outlier.buckets.cache_read = Some(80);
    outlier.buckets.output = Some(200);
    outlier.started_at = Some("2026-10-03T11:59:59.990Z".into());
    outlier.ended_at = Some("2026-10-03T12:00:00.000Z".into());
    store::upsert_facts(&conn, &[accepted, outlier]).unwrap();

    let summary = queries::query(&conn, "usage.ledger.summary", &json!({})).unwrap();
    assert_eq!(summary["cacheHit"]["readTokens"], 170);
    assert_eq!(summary["cacheHit"]["cacheableTokens"], 200);
    assert_eq!(summary["cacheHit"]["rate"], 0.85);
    assert_eq!(summary["outputSpeed"]["outputTokens"], 100);
    assert_eq!(summary["outputSpeed"]["requests"], 1);
    assert_eq!(summary["outputSpeed"]["excludedOutlierRequests"], 1);
    assert_eq!(
        summary["outputSpeed"]["exclusionReason"],
        "above_10000_tokens_per_second"
    );
    assert!((summary["outputSpeed"]["tokensPerSecond"].as_f64().unwrap() - 50.0).abs() < 0.01);

    let breakdown = queries::query(
        &conn,
        "usage.ledger.breakdown",
        &json!({"dimension":"provider"}),
    )
    .unwrap();
    let rows = breakdown["items"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row["cacheHit"]["readTokens"].as_i64().unwrap())
            .sum::<i64>(),
        summary["cacheHit"]["readTokens"].as_i64().unwrap()
    );
    assert_eq!(
        rows.iter()
            .map(|row| row["cacheHit"]["cacheableTokens"].as_i64().unwrap())
            .sum::<i64>(),
        summary["cacheHit"]["cacheableTokens"].as_i64().unwrap()
    );

    let model_series = queries::query(
        &conn,
        "usage.ledger.series",
        &json!({"granularity":"day","stack":"model"}),
    )
    .unwrap();
    assert_eq!(model_series["stack"], "model");
    assert_eq!(model_series["points"][0]["sessions"], 2);
    let model_values = model_series["points"][0]["values"].as_array().unwrap();
    assert!(model_values.iter().any(|value| value["key"] == "model-a"));
    assert!(model_values.iter().any(|value| value["key"] == "model-b"));

    let first = queries::query(&conn, "usage.ledger.requests", &json!({"limit":1})).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        first["items"][0]["speed"]["excludedReason"],
        "above_10000_tokens_per_second"
    );
    let second = queries::query(
        &conn,
        "usage.ledger.requests",
        &json!({"limit":1,"cursor":first["nextCursor"]}),
    )
    .unwrap();
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    assert!(second["nextCursor"].is_null());

    let filtered = queries::query(
        &conn,
        "usage.ledger.requests",
        &json!({"filters":{"provider":"alpha","model":"model-a","from":"2026-10-03","to":"2026-10-04"},"limit":50}),
    )
    .unwrap();
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["items"][0]["provider"], "alpha");

    let mut main = ledger_db::fixture_main(&conn);
    main.execute(
        "INSERT INTO sessions(id,project_id,title,provider,mode,status,created_at,updated_at,followed,read_only)
         VALUES('quota',NULL,'Quota','codex','chat','idle','2026-10-03T00:00:00Z','2026-10-03T00:00:00Z',0,0)",
        [],
    )
    .unwrap();
    main.execute(
        "INSERT INTO chat_items(id,session_id,kind,data,created_at)
         VALUES('quota-item','quota','message',?,'2026-10-03T12:00:01Z')",
        [json!({"parts":[{"type":"status","data":{"observedAt":"2026-10-03T12:00:02Z","rateLimitsLoaded":true,"account":{"type":"chatgpt"},"rateLimits":[{"limitId":"codex","primary":{"usedPercent":6,"resetsAt":1791028800}}]}}]}).to_string()],
    )
    .unwrap();
    main.execute(
        "INSERT INTO chat_items(id,session_id,kind,data,created_at)
         VALUES('quota-stale','quota','message',?,'2026-10-03T12:00:05Z')",
        [json!({"parts":[{"type":"status","data":{"observedAt":"2026-10-03T12:00:01Z","rateLimitsLoaded":true,"rateLimits":[{"limitId":"codex","primary":{"usedPercent":99}}]}}]}).to_string()],
    )
    .unwrap();
    main.execute(
        "INSERT INTO sessions(id,project_id,title,provider,mode,status,created_at,updated_at,followed,read_only)
         VALUES('kimi-quota',NULL,'Kimi quota','kimi','chat','idle','2026-10-03T00:00:00Z','2026-10-03T00:00:00Z',0,0)",
        [],
    )
    .unwrap();
    main.execute(
        "INSERT INTO chat_items(id,session_id,kind,data,created_at)
         VALUES('kimi-quota-item','kimi-quota','message',?,'2026-10-03T12:00:03Z')",
        [json!({"parts":[{"type":"status","data":{"kind":"plan","observedAt":"2026-10-03T12:00:03Z","rows":[{"label":"5h limit","percent":6,"resetAt":"2026-10-03T14:00:00Z"}]}}]}).to_string()],
    )
    .unwrap();
    main.execute(
        "INSERT INTO sessions(id,project_id,title,provider,mode,status,created_at,updated_at,followed,read_only)
         VALUES('grok-quota',NULL,'Grok quota','grok','chat','idle','2026-10-03T00:00:00Z','2026-10-03T00:00:00Z',0,0)",
        [],
    )
    .unwrap();
    main.execute(
        "INSERT INTO chat_items(id,session_id,kind,data,created_at)
         VALUES('grok-quota-item','grok-quota','message',?,'2026-10-03T12:00:04Z')",
        [json!({"parts":[{"type":"text","data":{"kind":"plan","rows":[{"label":"Weekly limit","percent":60,"resetAt":"2026-10-07T10:00:00Z"}]}}]}).to_string()],
    )
    .unwrap();
    let transaction = main.transaction().unwrap();
    quota_snapshots::backfill(&transaction).unwrap();
    transaction.commit().unwrap();
    drop(main);
    let quota = queries::query(&conn, "usage.ledger.quotas", &json!({})).unwrap();
    assert_eq!(quota["agents"][0]["provider"], "codex");
    assert_eq!(quota["agents"][0]["observedAt"], "2026-10-03T12:00:02Z");
    assert_eq!(quota["agents"][0]["limits"][0]["primary"]["usedPercent"], 6);
    assert_eq!(quota["agents"][1]["provider"], "grok");
    assert_eq!(quota["agents"][1]["observedAt"], "2026-10-03T12:00:04Z");
    assert_eq!(quota["agents"][1]["limits"][0]["percent"], 60);
    assert_eq!(quota["agents"][2]["provider"], "kimi");
    assert_eq!(quota["agents"][2]["limits"][0]["percent"], 6);
    assert_eq!(
        quota["agents"][2]["limits"][0]["resetAt"],
        "2026-10-03T14:00:00Z"
    );
}

fn total(conn: &Connection, from: &str, to: &str) -> i64 {
    queries::query(
        conn,
        "usage.ledger.summary",
        &json!({"filters":{"from":from,"to":to,"scope":"all","includeOutside":true}}),
    )
    .unwrap()["tokens"]["total"]
        .as_i64()
        .unwrap()
}

fn dst_days() -> Option<(NaiveDate, NaiveDate)> {
    let mut spring = None;
    let mut fall = None;
    let first = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    for offset in 0..366 {
        let day = first + Duration::days(offset);
        let (start, end) = time::local_day_range(&day.format("%F").to_string()).unwrap();
        let width = time::timestamp_millis(&end).unwrap() - time::timestamp_millis(&start).unwrap();
        if width == 23 * 60 * 60 * 1000 {
            spring = Some(day);
        } else if width == 25 * 60 * 60 * 1000 {
            fall = Some(day);
        }
    }
    spring.zip(fall)
}

#[test]
fn direct_rpc_uses_system_local_dst_midnights_and_exclusive_range_end() {
    // Some supported system zones have no DST. The fixture only asserts
    // spring/fall boundary semantics when this machine's local zone supplies
    // both transitions.
    let Some((spring, fall)) = dst_days() else {
        return;
    };
    let (_dir, conn) = scratch();

    for (label, day) in [("spring", spring), ("fall", fall)] {
        let next = day.succ_opt().unwrap();
        let (start, end) = time::local_day_range(&day.format("%F").to_string()).unwrap();
        let start = time::timestamp_millis(&start).unwrap();
        let end = time::timestamp_millis(&end).unwrap();
        store::upsert_facts(
            &conn,
            &[
                native_fact(&format!("{label}-before"), timestamp(start - 1), 1),
                native_fact(&format!("{label}-start"), timestamp(start), 2),
                native_fact(&format!("{label}-end"), timestamp(end - 1), 4),
                native_fact(&format!("{label}-next"), timestamp(end), 8),
            ],
        )
        .unwrap();

        assert_eq!(
            total(&conn, &day.format("%F").to_string(), &next.format("%F").to_string()),
            6,
            "{label} local day must include its midnight and final instant, but exclude next midnight"
        );
    }
}

fn codex_snapshot(response: &str, input: i64) -> String {
    format!(
        "{}\n",
        json!({
            "timestamp":"2026-10-02T12:00:00Z",
            "type":"token_usage_record",
            "payload":{
                "thread_id":"archive-session",
                "response_id":response,
                "usage":{"input_tokens":input,"cached_input_tokens":0,"output_tokens":0}
            }
        })
    )
}

fn zstd(data: &[u8]) -> Vec<u8> {
    use ruzstd::encoding::{CompressionLevel, FrameCompressor};

    let mut output = Vec::new();
    let mut compressor = FrameCompressor::new(CompressionLevel::Fastest);
    compressor.set_source(data);
    compressor.set_drain(&mut output);
    compressor.compress();
    output
}

#[test]
fn equivalent_codex_jsonl_and_zst_archive_copy_preserves_one_max_snapshot_and_coverage() {
    let (dir, conn) = scratch();
    let history = dir.path().join("history");
    fs::create_dir_all(&history).unwrap();
    let jsonl = history.join("rollout.jsonl");
    let contents = format!(
        "{}\n{}{}",
        json!({"type":"session_meta","payload":{"id":"archive-session"}}),
        codex_snapshot("same-response", 3),
        codex_snapshot("same-response", 7),
    );
    fs::write(&jsonl, &contents).unwrap();
    let root = discovery::Root {
        provider: "codex".into(),
        path: history.clone(),
        trees: vec![history.clone()],
    };
    let cancelled = AtomicBool::new(false);

    let first = scanner::scan(&root, &conn, &cancelled, &mut |_, _| {}).unwrap();
    assert_eq!(first.facts, 2);
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*),SUM(input_tokens) FROM usage_facts",
            [],
            |row| { Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)) }
        )
        .unwrap(),
        (1, 7)
    );

    fs::write(history.join("rollout.jsonl.zst"), zstd(contents.as_bytes())).unwrap();
    let copied = scanner::scan(&root, &conn, &cancelled, &mut |_, _| {}).unwrap();
    assert_eq!(copied.compressed_files_read, 1);
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*),SUM(input_tokens) FROM usage_facts",
            [],
            |row| { Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)) }
        )
        .unwrap(),
        (1, 7)
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM usage_fact_observations WHERE fact_key='codex:archive-session:same-response'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        4
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(DISTINCT substr(source, 1, instr(source, '@') - 1))
             FROM usage_fact_observations
             WHERE fact_key='codex:archive-session:same-response'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM usage_native_coverage
             WHERE provider='codex' AND native_session_id='archive-session'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );

    // The temporary plain file may disappear after the compressed archive is
    // written; historical source coverage and the canonical fact remain.
    fs::remove_file(jsonl).unwrap();
    scanner::scan(&root, &conn, &cancelled, &mut |_, _| {}).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*),SUM(input_tokens) FROM usage_facts",
            [],
            |row| { Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)) }
        )
        .unwrap(),
        (1, 7)
    );
}
