use serde_json::{Value, json};

use crate::agent_install;

use super::clock::{age_str, parse_iso, parse_ts};
use super::embed_server::check_embed_server;
use super::environment::{check_daemon, registration_findings, urls_equivalent};
use super::fix::{
    FIX_TRADEOFF, REPAIRED_HOOKS, REPOINTED, WriteOutcome, apply_doctor_fixes, backup_and_write,
    changed_within_a_minute, file_mtime, fix_summary_lines,
};
use super::store_checks::{check_embeddings, check_freshness, check_parse_errors, percentile};
use super::{CheckResult, FAIL, PASS, WARN, result, run_doctor};

#[test]
fn ts_parsing_covers_the_schema_shapes() {
    assert_eq!(parse_ts("1760000000.5"), Some(1_760_000_000.5));
    assert_eq!(
        parse_iso("2025-10-09T08:53:20+00:00"),
        Some(1_760_000_000.0)
    );
    assert_eq!(
        parse_iso("2025-10-09T08:53:20.909587+00:00"),
        Some(1_760_000_000.909587)
    );
    // Z suffix and a non-UTC offset.
    assert_eq!(parse_iso("2025-10-09T08:53:20Z"), Some(1_760_000_000.0));
    assert_eq!(
        parse_iso("2025-10-09T10:53:20+02:00"),
        Some(1_760_000_000.0)
    );
    assert_eq!(parse_ts("not a timestamp"), None);
    // Inverse of the build crate's epoch formatting.
    assert_eq!(
        parse_iso(&cairn_build::timefmt::iso_from_epoch(
            1_760_849_999,
            999_999
        )),
        Some(1_760_849_999.999_999)
    );
}

#[test]
fn age_str_buckets() {
    let now = 1_000_000.0;
    assert_eq!(age_str(now, Some("999999.5")), "0s old");
    assert_eq!(age_str(now, Some(&format!("{}", now - 90.0))), "1m old");
    assert_eq!(age_str(now, Some(&format!("{}", now - 7200.0))), "2h old");
    assert_eq!(
        age_str(now, Some(&format!("{}", now - 3.0 * 86400.0))),
        "3d old"
    );
    assert_eq!(age_str(now, Some(&format!("{}", now + 5.0))), "just now");
    assert_eq!(age_str(now, Some("garbage")), "age unknown");
    assert_eq!(age_str(now, None), "age unknown");
}

#[test]
fn percentile_is_linear_interpolated() {
    let mut values = vec![10.0, 20.0, 30.0, 40.0];
    assert_eq!(percentile(&mut values, 95.0), Some(38.5));
    let mut single = vec![7.0];
    assert_eq!(percentile(&mut single, 95.0), Some(7.0));
    assert_eq!(percentile(&mut Vec::new(), 95.0), None);
}

#[test]
fn json_result_rows_carry_the_contract_keys() {
    let row = result("schema", PASS, "integrity ok", Some("hint".to_string()));
    let value = row.to_json();
    let obj = value.as_object().expect("object");
    let keys: Vec<&String> = obj.keys().collect();
    assert_eq!(keys, ["name", "status", "detail", "hint"]);
    // An unset hint serializes as an explicit null.
    let row = result("x", WARN, "d", None);
    assert!(matches!(row.to_json().get("hint"), Some(Value::Null)));
}

#[test]
fn fresh_temp_store_doctor_is_fail_free() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-doctor-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let db_path = dir.join("store.kg");
    {
        let conn = cairn_store::conn::open_writable(&db_path).expect("create store");
        cairn_store::schema::apply_schema(&conn).expect("schema");
    }
    let results = run_doctor(db_path.to_str().expect("utf8 db path"));
    let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
    for expected in [
        "schema",
        "embeddings",
        "freshness",
        "parse_errors",
        "edge_signals",
        "concurrency",
        "tool_health",
        "memory_staleness",
        "config",
        "daemon",
        "environment",
    ] {
        assert!(
            names.contains(&expected),
            "missing check {expected}: {names:?}"
        );
    }
    assert!(!names.contains(&"ann"), "{names:?}");
    let schema = results
        .iter()
        .find(|r| r.name == "schema")
        .expect("schema row");
    assert_eq!(schema.status, PASS);
    let freshness = results.iter().find(|r| r.name == "freshness").expect("row");
    assert_eq!(freshness.status, PASS);
    assert_eq!(freshness.detail, "no builds yet (fresh install)");
    let failures: Vec<_> = results.iter().filter(|r| r.status == FAIL).collect();
    assert!(
        failures.iter().all(|r| r.name != "schema"),
        "fresh store must not fail the schema check: {failures:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn freshness_reports_an_unknown_last_build_under_telemetry_off() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-doctor-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::conn::open_writable(&dir.join("store.kg")).expect("create store");
    cairn_store::schema::apply_schema(&conn).expect("schema");
    // An indexed store whose builds left no build_runs row.
    conn.execute_batch(
        "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.'); \
         INSERT INTO files (id, repo_id, path, language, hash) \
         VALUES ('f', 'r', 'a.py', 'python', 'h'); \
         INSERT INTO symbols (id, file_id, name, kind) VALUES ('s', 'f', 'one', 'function');",
    )
    .expect("indexed store");

    let on = check_freshness(&conn, false);
    assert_eq!(on.status, WARN);
    assert!(
        on.detail.contains("no build_runs recorded"),
        "{}",
        on.detail
    );

    let off = check_freshness(&conn, true);
    assert_eq!(off.status, PASS);
    assert!(off.detail.contains("last build unknown"), "{}", off.detail);

    let _ = std::fs::remove_dir_all(&dir);
}

fn edge_signals_store(dir_tag: &str, edge_rows: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cairn-doctor-edgesig-{dir_tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let db_path = dir.join("store.kg");
    {
        let conn = cairn_store::conn::open_writable(&db_path).expect("create store");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        conn.execute_batch(&format!(
            "INSERT INTO repos (id, name, path, language) VALUES ('r1', 'r1', '.', 'python');
                 INSERT INTO files (id, repo_id, path, language) \
                 VALUES ('f1', 'r1', 'a.py', 'python');
                 INSERT INTO symbols (id, file_id, name, kind) \
                 VALUES ('s1', 'f1', 'caller', 'function');
                 {edge_rows}"
        ))
        .expect("seed");
    }
    db_path
}

#[test]
fn edge_signals_warns_on_pre_signal_column_edges() {
    let db_path = edge_signals_store(
        "legacy",
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, \"column\",
                                    resolution, source)
             VALUES ('e1', 's1', NULL, 'gone', 'calls', 1, 0, 'unresolved', 'tree_sitter');",
    );
    let results = run_doctor(db_path.to_str().expect("utf8 db path"));
    let row = results
        .iter()
        .find(|r| r.name == "edge_signals")
        .expect("edge_signals check emitted");
    assert_eq!(row.status, WARN);
    assert!(row.detail.contains("1 reference edge"), "{}", row.detail);
    let hint = row.hint.as_deref().unwrap_or_default();
    assert!(hint.contains("cairn index"), "{hint}");
    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[test]
fn edge_signals_passes_when_reference_edges_carry_signals() {
    let db_path = edge_signals_store(
        "current",
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, \"column\",
                                    resolution, source, ref_name)
             VALUES ('e1', 's1', NULL, 'gone', 'calls', 1, 0, 'unresolved', 'tree_sitter', 'gone');",
    );
    let results = run_doctor(db_path.to_str().expect("utf8 db path"));
    let row = results
        .iter()
        .find(|r| r.name == "edge_signals")
        .expect("edge_signals check emitted");
    assert_eq!(row.status, PASS, "{}", row.detail);
    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[test]
fn edge_signals_warns_when_columns_are_absent() {
    let db_path = edge_signals_store("pre-migration", "");
    {
        let conn = cairn_store::conn::open_writable(&db_path).expect("reopen");
        for col in ["ref_name", "receiver_type", "call_arity"] {
            conn.execute_batch(&format!("ALTER TABLE edges DROP COLUMN {col}"))
                .expect("drop");
        }
    }
    let results = run_doctor(db_path.to_str().expect("utf8 db path"));
    let row = results
        .iter()
        .find(|r| r.name == "edge_signals")
        .expect("edge_signals check emitted");
    assert_eq!(row.status, WARN);
    assert!(
        row.detail.contains("signal columns missing"),
        "{}",
        row.detail
    );
    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[test]
fn missing_store_degrades_without_failures_outside_schema() {
    // The environment audit reads the real client configs under HOME; a
    // developer machine carries live registrations, so isolate it.
    let results = {
        let _env = crate::test_env::EnvScope::new("doctor-home");
        run_doctor("/nonexistent/cairn-doctor/store.kg")
    };
    let schema = results.iter().find(|r| r.name == "schema").expect("schema");
    assert_eq!(schema.status, FAIL);
    let failures: Vec<&CheckResult> = results.iter().filter(|r| r.status == FAIL).collect();
    assert_eq!(
        failures.len(),
        1,
        "only schema fails on a missing store: {failures:?}"
    );
    // The environment audit still runs on the degraded path.
    let environment = results
        .iter()
        .find(|r| r.name == "environment")
        .expect("row");
    assert_eq!(environment.status, WARN);
}

#[test]
fn daemon_check_reports_the_serving_impl() {
    let report = check_daemon();
    // Report-only and always PASS; the detail names the URL and either the
    // no-daemon branch or a live daemon's impl marker.
    assert_eq!(report.name, "daemon");
    assert_eq!(report.status, PASS);
    assert!(
        report.detail.contains(" daemon serving at http://"),
        "detail must name the serving impl or its absence: {}",
        report.detail
    );
}

#[test]
fn fix_summary_lines_carry_the_action_contract() {
    let lines = fix_summary_lines(&[json!({
        "client": "cursor",
        "config": "~/.cursor/mcp.json",
        "action": REPOINTED,
        "url": "http://127.0.0.1:9876/mcp",
    })]);
    assert_eq!(
        lines[0],
        "repointed cursor in ~/.cursor/mcp.json to the daemon URL (http://127.0.0.1:9876/mcp)"
    );
    assert_eq!(lines[1], FIX_TRADEOFF);
    assert!(fix_summary_lines(&[]).is_empty());
}

#[test]
fn doctor_detects_and_repairs_broken_global_hooks() {
    let env = crate::test_env::EnvScope::new("doctor-hooks");
    let settings = env.dir().join(".claude").join("settings.json");
    std::fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &settings,
        serde_json::to_string_pretty(&json!({
            "model": "opus",
            "hooks": {
                "Stop": [{
                    "hooks": [{
                        "type": "command",
                        "command": "'/nonexistent/old/cairn' hooks run session_end"
                    }]
                }]
            }
        }))
        .expect("json"),
    )
    .expect("write");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&settings)
        .expect("open")
        .set_modified(old)
        .expect("set_modified");

    let (findings, _) = registration_findings();
    assert!(
        findings.iter().any(|(st, msg)| *st == FAIL
            && msg.contains("hook command in ~/.claude/settings.json")
            && msg.contains("/nonexistent/old/cairn")),
        "{findings:?}"
    );

    let actions = apply_doctor_fixes();
    assert!(
        actions
            .iter()
            .any(|a| a["action"] == REPAIRED_HOOKS && a["client"] == "claude"),
        "{actions:?}"
    );
    assert!(agent_install::broken_cairn_hooks(&settings).is_empty());
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).expect("read")).expect("json");
    assert_eq!(saved["model"], json!("opus"));
}

/// Read one request in full (headers plus the content-length body) and
/// return the header text; a peer that closes early yields `None`.
fn read_request(stream: &mut std::net::TcpStream) -> Option<String> {
    use std::io::Read;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..end]).to_string();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if raw.len() >= end + 4 + length {
                return Some(head);
            }
        }
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
    }
}

/// Answer requests until the process exits, recording each Authorization
/// header; 200 only for `Bearer secret-key`.
fn keyed_server() -> (
    String,
    std::net::SocketAddr,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let base = format!("http://{addr}/v1");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = std::sync::Arc::clone(&seen);
    std::thread::spawn(move || {
        loop {
            // A failed accept or a peer that closes early must not end the server.
            let (mut stream, _) = match listener.accept() {
                Ok(accepted) => accepted,
                Err(_) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
            };
            // A silent peer must not hold it either.
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let Some(head) = read_request(&mut stream) else {
                continue;
            };
            let auth = head
                .lines()
                .find_map(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower
                        .strip_prefix("authorization:")
                        .map(|v| v.trim().to_string())
                })
                .map(|value| value.trim().to_string())
                .unwrap_or_default();
            log.lock().expect("log").push(auth.clone());
            let is_listing = head.starts_with("GET ");
            let (status, body) = if auth.eq_ignore_ascii_case("Bearer secret-key") {
                let body = if is_listing {
                    "{\"data\":[{\"id\":\"bge-m3\"}]}"
                } else {
                    "{\"data\":[{\"index\":0,\"embedding\":[0.0,1.0]}]}"
                };
                ("200 OK", body)
            } else {
                ("401 Unauthorized", "{\"error\":\"API key required\"}")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (base, addr, seen)
}

#[test]
fn embed_server_check_sends_the_api_key_and_compares_knowledge_texts() {
    let _env = crate::test_env::EnvScope::new("embed-server-auth");
    let (base, addr, seen) = keyed_server();
    let keys = [
        "CAIRN_EMBED_BACKEND",
        "CAIRN_EMBED_BASE_URL",
        "CAIRN_EMBED_API_KEY",
    ];
    let saved: Vec<_> = keys.iter().map(std::env::var_os).collect();
    // SAFETY: EnvScope holds the env lock for the rest of this test.
    unsafe {
        std::env::set_var("CAIRN_EMBED_BACKEND", "server");
        std::env::set_var("CAIRN_EMBED_BASE_URL", &base);
        std::env::set_var("CAIRN_EMBED_API_KEY", "secret-key");
    }
    let dir = std::env::temp_dir().join(format!("cairn-doctor-auth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store");

    let stamp = cairn_query::tools_km::configured_embed_model();
    // The server answers [0, 1]: the knowledge text matches it, the code text does not.
    conn.execute_batch(&format!(
        "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'a.py', 'python');
         INSERT INTO symbols (id, file_id, name, kind) VALUES ('s', 'f', 'one', 'function');
         INSERT INTO embeddings (symbol_id, model, dim, vec, chunk)
             VALUES ('s', '{stamp}', 2, X'0000803F00000000', 'code');
         INSERT INTO knowledge_embeddings (doc_id, chunk_index, model, dim, vec, chunk)
             VALUES ('d', 0, '{stamp}', 2, X'000000000000803F', 'knowledge');"
    ))
    .expect("seed");

    // A peer that disconnects before sending a request must not end the server.
    drop(std::net::TcpStream::connect(addr).expect("stray connect"));

    let checks = check_embed_server(&conn);

    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    // SAFETY: still under the EnvScope lock.
    unsafe {
        for (key, value) in keys.iter().zip(saved) {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
    assert!(checks.iter().all(|c| c.status == PASS), "{checks:?}");
    assert!(
        checks[0].detail.contains("parity 1.0000 over 1 stored"),
        "{checks:?}"
    );
    let auths = seen.lock().expect("log").clone();
    assert!(!auths.is_empty());
    assert!(
        auths
            .iter()
            .all(|a| a.eq_ignore_ascii_case("Bearer secret-key")),
        "{auths:?}"
    );
}

#[test]
fn embeddings_check_names_the_corpora_left_on_another_model() {
    let _env = crate::test_env::EnvScope::new("doctor-stale-corpus");
    let dir = std::env::temp_dir().join(format!("cairn-doctor-stale-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store");
    let current = cairn_query::tools_km::configured_embed_model();
    conn.execute_batch(&format!(
        "INSERT INTO memory_embeddings (doc_id, chunk_index, model, dim, vec, chunk)
             VALUES ('m', 0, '{current}', 1, X'00000000', 't');
         INSERT INTO document_embeddings
             (doc_id, passage_index, model, dim, vec, split_ver, embedded_at)
             VALUES ('d', 0, 'earlier', 1, X'00000000', 1, 'now');"
    ))
    .expect("seed");

    let one = check_embeddings(&conn);
    conn.execute_batch(
        "INSERT INTO knowledge_embeddings (doc_id, chunk_index, model, dim, vec, chunk)
             VALUES ('k', 0, 'earlier', 1, X'00000000', 't');",
    )
    .expect("seed");
    let two = check_embeddings(&conn);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!((one.status, two.status), (WARN, WARN));
    assert_eq!(
        one.detail,
        "documents have vectors only for another model: earlier"
    );
    assert_eq!(
        two.detail,
        "documents and knowledge have vectors only for another model: earlier"
    );
}

#[test]
fn changed_within_a_minute_allows_old_and_future_mtimes() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-doctor-mtime-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cfg.json");
    std::fs::write(&file, "{}").unwrap();
    assert!(
        changed_within_a_minute(&file),
        "just-written file is recent"
    );

    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(!changed_within_a_minute(&file), "old mtime is not recent");

    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(future)
        .unwrap();
    assert!(
        !changed_within_a_minute(&file),
        "future mtime must not refuse indefinitely"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backup_and_write_refuses_mtime_race_and_numbers_backups() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-doctor-backup-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mcp.json");
    std::fs::write(&file, r#"{"old":true}"#).unwrap();
    let pre_mtime = file_mtime(&file);

    // A concurrent write bumps mtime: backup_and_write must refuse without clobbering.
    let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(newer)
        .unwrap();
    assert_eq!(
        backup_and_write(&file, &json!({"new": true}), pre_mtime),
        WriteOutcome::ChangedDuringWrite
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"old":true}"#);

    // Matching mtime succeeds, preserves 0600 mode, and uses numbered backups when .bak exists.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let cur_mtime = file_mtime(&file);
    std::fs::write(dir.join("mcp.json.bak"), "keep-me").unwrap();
    assert_eq!(
        backup_and_write(&file, &json!({"updated": true}), cur_mtime),
        WriteOutcome::Written
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("mcp.json.bak")).unwrap(),
        "keep-me"
    );
    assert!(dir.join("mcp.json.bak.1").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn urls_equivalent_normalizes_scheme_host_port_and_slash() {
    assert!(urls_equivalent(
        "http://localhost:9876/mcp",
        "http://127.0.0.1:9876/mcp"
    ));
    assert!(urls_equivalent(
        "HTTP://LOCALHOST:9876/mcp/",
        "http://127.0.0.1:9876/mcp"
    ));
    assert!(urls_equivalent(
        "http://127.0.0.1:80/mcp",
        "http://127.0.0.1/mcp"
    ));
    assert!(urls_equivalent(
        "http://[::1]:9876/mcp/",
        "http://[::1]:9876/mcp"
    ));
    assert!(!urls_equivalent(
        "http://127.0.0.1:9876/sse",
        "http://127.0.0.1:9876/mcp"
    ));
    assert!(!urls_equivalent(
        "http://127.0.0.1:9877/mcp",
        "http://127.0.0.1:9876/mcp"
    ));
}

#[test]
fn parse_errors_hint_does_not_claim_status_shows_full_list() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-doctor-pe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).unwrap();
    conn.execute(
        "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO parse_errors (repo_id, file_path, error_message, timestamp) \
         VALUES ('r', 'a.py', 'syntax error', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    let check = check_parse_errors(&conn);
    assert_eq!(check.status, WARN);
    let hint = check.hint.unwrap_or_default();
    assert!(!hint.contains("cairn status"), "{hint}");
    assert!(hint.contains("parse_errors"), "{hint}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_counted_noun_follows_its_number_in_the_text_form_only() {
    let conn = rusqlite::Connection::open_in_memory().expect("open store");
    conn.execute_batch(
        "CREATE TABLE parse_errors (file_path TEXT, error_message TEXT, timestamp REAL); \
         INSERT INTO parse_errors VALUES ('a.py', 'boom', 1.0)",
    )
    .expect("one parse error");
    let check = check_parse_errors(&conn);
    assert_eq!(check.shown_detail(), "1 parse error; newest: a.py: boom");
    assert_eq!(check.detail, "1 parse error(s); newest: a.py: boom");
}
