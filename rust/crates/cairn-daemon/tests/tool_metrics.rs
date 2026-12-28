// F8
//! Every dispatched MCP call lands a tool_metrics row.

mod common;

use serde_json::{Value, json};

use cairn_daemon::server::{self, DaemonConfig};
use common::{McpClient, http_request, seeded_store_with};

#[tokio::test(flavor = "multi_thread")]
async fn dispatched_calls_record_tool_metrics_rows() {
    let temp = seeded_store_with(
        "metrics",
        &[
            ("CAIRN_TELEMETRY", None),
            ("CAIRN_ANN_BACKEND", Some("off")),
        ],
    );
    let db = temp.0.join("nav-store.kg");
    let mut config = DaemonConfig::for_store(db.clone());
    config.api_key = None;
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().unwrap())
        .await
        .expect("serve");

    let health = http_request(addr, "GET", "/healthz", &[], None).expect("healthz");
    assert_eq!(health.status(), 200);
    let health: Value = serde_json::from_str(&health.body).expect("healthz json");
    assert_eq!(health["degradations"], 0, "no code vector index: {health}");

    let mut client = McpClient::connect(addr).expect("connect");
    client.initialize();
    let ok = client.call_tool("search", json!({"query": "OKFBundle", "mode": "keyword"}));
    assert!(
        ok["result"]["structuredContent"]["result"].is_string(),
        "ok call: {ok}"
    );
    let error = client.call_tool("get_callers", json!({}));
    assert_eq!(
        error["result"]["isError"],
        Value::Bool(true),
        "error call: {error}"
    );
    drop(client);
    handle.stop();

    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store");
    let mut stmt = conn
        .prepare(
            "SELECT tool_name, status, source, session_id, duration_ms, resp_chars \
             FROM tool_metrics ORDER BY id",
        )
        .expect("prepare");
    let rows: Vec<(String, String, String, String, f64, i64)> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(rows.len(), 2, "one row per dispatched call: {rows:?}");
    assert_eq!(rows[0].0, "search");
    assert_eq!(rows[0].1, "ok");
    assert_eq!(rows[0].2, "mcp");
    assert!(
        rows[0].3.starts_with("mcp-"),
        "session stamped: {}",
        rows[0].3
    );
    assert!(rows[0].5 > 0, "ok rows carry resp chars: {}", rows[0].5);
    assert_eq!(rows[1].0, "get_callers");
    assert_eq!(rows[1].1, "error");
}

#[tokio::test(flavor = "multi_thread")]
async fn distinct_clients_get_distinct_session_ids_and_quality_events() {
    let temp = seeded_store_with(
        "sessions-quality",
        &[
            ("CAIRN_TELEMETRY", None),
            ("CAIRN_MAX_RESULT_CHARS", Some("80")),
            ("CAIRN_TOOL_METRICS_MAX_ROWS", Some("10")),
        ],
    );
    let db = temp.0.join("nav-store.kg");
    let mut config = DaemonConfig::for_store(db.clone());
    config.api_key = None;
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().unwrap())
        .await
        .expect("serve");

    let mut c1 = McpClient::connect(addr).expect("connect c1");
    c1.initialize();
    let _ = c1.call_tool("search", json!({"query": "OKFBundle", "mode": "keyword"}));
    let _ = c1.call_tool("find_definition", json!({"name": "no_such_symbol_xyz"}));

    let mut c2 = McpClient::connect(addr).expect("connect c2");
    c2.initialize();
    let _ = c2.call_tool("search", json!({"query": "navigation"}));
    drop(c1);
    drop(c2);
    handle.stop();

    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store");
    let sessions: Vec<String> = conn
        .prepare("SELECT session_id FROM tool_metrics ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(sessions.len(), 3, "3 calls recorded: {sessions:?}");
    assert_eq!(sessions[0], sessions[1], "same client shares session_id");
    assert_ne!(
        sessions[0], sessions[2],
        "separate clients get distinct session_id values"
    );

    let event_names: Vec<String> = conn
        .prepare("SELECT name FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        event_names.contains(&"truncate_result".to_string()),
        "truncate_result event recorded: {event_names:?}"
    );
    assert!(
        event_names.contains(&"empty_result".to_string()),
        "empty_result event recorded: {event_names:?}"
    );
    assert!(
        !event_names.contains(&"semantic_backend".to_string()),
        "a code-only workspace has no vector search: {event_names:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_prunes_excess_rows_and_telemetry_off_skips_writes() {
    let temp = seeded_store_with(
        "retention",
        &[
            ("CAIRN_TELEMETRY", None),
            ("CAIRN_TOOL_METRICS_MAX_ROWS", Some("2")),
        ],
    );
    let db = temp.0.join("nav-store.kg");
    let mut config = DaemonConfig::for_store(db.clone());
    config.api_key = None;
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().unwrap())
        .await
        .expect("serve");

    let mut client = McpClient::connect(addr).expect("connect");
    client.initialize();
    for _ in 0..4 {
        let _ = client.call_tool("search", json!({"query": "OKFBundle", "mode": "keyword"}));
    }

    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM tool_metrics", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2, "retention cap must keep only 2 newest rows");
    drop(conn);

    // SAFETY: the fixture's pin holds ENV_LOCK.
    unsafe { std::env::set_var("CAIRN_TELEMETRY", "off") };
    let _ = client.call_tool("find_definition", json!({"name": "find_definition"}));
    drop(client);
    handle.stop();

    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store");
    let tools: Vec<String> = conn
        .prepare("SELECT tool_name FROM tool_metrics")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        !tools.contains(&"find_definition".to_string()),
        "CAIRN_TELEMETRY=off must suppress inserts: {tools:?}"
    );
}
