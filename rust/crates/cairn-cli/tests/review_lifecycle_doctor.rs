// F1
//! Integration tests for lifecycle, status, metrics, report, sync, and doctor CLI contracts.

mod common;

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use serde_json::{Value, json};

/// Temp directory removed automatically when dropped, even on test panic.
struct TempDir(PathBuf);

impl std::ops::Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(tag: &str) -> TempDir {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = cairn_store::paths::resolve_path(&std::env::temp_dir())
        .join(format!("cairn-rev-ld-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp root");
    TempDir(dir)
}

fn empty_store(dir: &Path, name: &str) -> PathBuf {
    let db = dir.join(name);
    let conn = cairn_store::schema::open_initialized(&db).expect("init store");
    drop(conn);
    db
}

#[test]
fn version_prints_plain_version_without_decoration() {
    let root = temp_root("version");
    let run = run_cairn(&root, None, &[("NO_COLOR", "1")], &["version"], None);
    assert!(run.ok(), "{}", run.report());
    let expected = format!("cairn {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(run.stdout, expected);
    assert!(run.stderr.is_empty(), "{}", run.report());
}

#[test]
fn status_and_metrics_do_not_create_missing_store_and_fail_on_foreign_db() {
    let root = temp_root("readonly-open");
    let missing = root.join("missing.kg");
    let missing_str = missing.to_str().expect("utf8");

    for args in [
        vec!["status", "--db", missing_str],
        vec!["metrics", "--db", missing_str],
        vec!["metrics", "--builds", "--db", missing_str],
    ] {
        let run = run_cairn(&root, None, &[("CAIRN_READ_ONLY", "1")], &args, None);
        assert!(
            !run.ok(),
            "missing db must fail for {args:?}: {}",
            run.report()
        );
        assert!(
            !missing.exists(),
            "missing db must not be created by {args:?}"
        );
    }

    let foreign = root.join("foreign.sqlite");
    {
        let conn = rusqlite::Connection::open(&foreign).expect("foreign");
        conn.execute("CREATE TABLE unrelated (id INTEGER PRIMARY KEY)", [])
            .expect("table");
    }
    let foreign_str = foreign.to_str().expect("utf8");
    for args in [
        vec!["status", "--db", foreign_str],
        vec!["metrics", "--db", foreign_str],
    ] {
        let run = run_cairn(&root, None, &[] as &[(&str, &str)], &args, None);
        assert!(
            !run.ok(),
            "foreign sqlite db must fail for {args:?}: {}",
            run.report()
        );
    }
}

#[test]
fn metrics_json_emits_empty_array_when_no_rows() {
    let root = temp_root("metrics-empty-json");
    let db = empty_store(&root, "store.kg");
    let db_str = db.to_str().expect("utf8");

    let run = run_cairn(
        &root,
        None,
        &[] as &[(&str, &str)],
        &["metrics", "--json", "--db", db_str],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let parsed: Value = serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout must be valid JSON ({e}): {}", run.report()));
    assert_eq!(parsed, json!([]));

    let called = cairn_daemon::tools::catalog()[0].name.to_string();
    rusqlite::Connection::open(&db)
        .expect("open")
        .execute(
            "INSERT INTO tool_metrics (tool_name, session_id, invoked_at, duration_ms, status, source) \
             VALUES (?1, 's', 1.0, 1.0, 'ok', 'mcp')",
            [&called],
        )
        .expect("insert");
    let run = run_cairn(
        &root,
        None,
        &[] as &[(&str, &str)],
        &["metrics", "--unused", "--json", "--db", db_str],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let never: Vec<String> = serde_json::from_str(&run.stdout).expect("json array");
    assert_eq!(never.len(), cairn_daemon::tools::catalog().len() - 1);
    assert!(!never.contains(&called));
}

#[test]
fn metrics_rejects_tool_filter_with_incompatible_sections() {
    let root = temp_root("metrics-tool-filter");
    let db = empty_store(&root, "store.kg");
    let db_str = db.to_str().expect("utf8");

    for flag in [
        "--builds",
        "--quality",
        "--contention",
        "--tasks",
        "--unused",
    ] {
        let run = run_cairn(
            &root,
            None,
            &[] as &[(&str, &str)],
            &["metrics", flag, "--tool", "explore", "--db", db_str],
            None,
        );
        assert_eq!(
            run.code,
            Some(2),
            "{flag} + --tool must fail with usage exit 2: {}",
            run.report()
        );
    }

    let ok_run = run_cairn(
        &root,
        None,
        &[] as &[(&str, &str)],
        &[
            "metrics", "--tokens", "--tool", "explore", "--json", "--db", db_str,
        ],
        None,
    );
    assert!(ok_run.ok(), "{}", ok_run.report());
}

#[test]
fn report_out_fails_on_unwritable_path_and_writes_file() {
    let root = temp_root("report-out");
    let db = empty_store(&root, "store.kg");
    let db_str = db.to_str().expect("utf8");
    let bad_out = root.join("no-such-dir").join("out.txt");

    let fail_run = run_cairn(
        &root,
        None,
        &[] as &[(&str, &str)],
        &[
            "report",
            "--db",
            db_str,
            "--out",
            bad_out.to_str().expect("utf8"),
        ],
        None,
    );
    assert!(
        !fail_run.ok(),
        "--out to missing dir must fail: {}",
        fail_run.report()
    );
    assert!(!bad_out.exists());

    let good_out = root.join("report.txt");
    let ok_run = run_cairn(
        &root,
        None,
        &[] as &[(&str, &str)],
        &[
            "report",
            "--db",
            db_str,
            "--out",
            good_out.to_str().expect("utf8"),
        ],
        None,
    );
    assert!(ok_run.ok(), "{}", ok_run.report());
    assert!(good_out.is_file());
    let written = std::fs::read_to_string(&good_out).expect("read report");
    assert!(written.contains("cairn report"), "{written}");
}

#[test]
fn report_redacts_windows_spaced_paths_and_secrets_and_lists_no_embed_debt() {
    let root = temp_root("report-redact");
    let db = empty_store(&root, "store.kg");
    let token = "x".repeat(32);
    let err_msg = format!(
        r#"failed C:\Users\alice\proj\x.rs and /Users/alice/My Projects/acme/y.rs; Authorization: Basic dXNlcjpwYXNz; {{"api_key":"{token}"}}"#
    );
    {
        let conn = rusqlite::Connection::open(&db).expect("open");
        conn.execute(
            "INSERT INTO events (ts, name, session_id, attrs) VALUES \
             (?1, 'embed_debt', '', '4'), (?1, 'lock_contention', '', '1')",
            rusqlite::params!["2026-01-01T00:00:00Z"],
        )
        .expect("insert events");
        conn.execute(
            "INSERT INTO tool_metrics (tool_name, session_id, invoked_at, duration_ms, status, error_message, source) \
             VALUES ('callers', 's1', 1760000000.0, 12.0, 'error', ?1, 'mcp')",
            rusqlite::params![err_msg],
        )
        .expect("insert err");
        conn.execute(
            "INSERT INTO tool_metrics (tool_name, session_id, invoked_at, duration_ms, status, error_message, source) \
             VALUES ('def', 's2', 1760000001.0, 5.0, 'error', NULL, 'cli')",
            [],
        )
        .expect("insert null err");
    }
    let db_str = db.to_str().expect("utf8");
    let run = run_cairn(
        &root,
        None,
        &[] as &[(&str, &str)],
        &["report", "--db", db_str],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("## Recent error events (1)"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("lock_contention"), "{}", run.stdout);
    assert!(!run.stdout.contains("embed_debt"), "{}", run.stdout);
    assert!(!run.stdout.contains(r"C:\Users\alice"), "{}", run.stdout);
    assert!(!run.stdout.contains("My Projects"), "{}", run.stdout);
    assert!(!run.stdout.contains("dXNlcjpwYXNz"), "{}", run.stdout);
    assert!(!run.stdout.contains(&token), "{}", run.stdout);
    assert!(run.stdout.contains("[PATH]/x.rs"), "{}", run.stdout);
    assert!(run.stdout.contains("[PATH]/y.rs"), "{}", run.stdout);
    assert!(
        run.stdout.contains("(no error message recorded)"),
        "{}",
        run.stdout
    );
}

#[test]
fn report_and_doctor_config_echo_reads_config_file_and_omits_log_level() {
    let root = temp_root("config-echo");
    let db = empty_store(&root, "store.kg");
    std::fs::write(
        root.join("config.json"),
        r#"{"CAIRN_ANN_BACKEND":"off","CAIRN_FUSION":"1","CAIRN_WORKERS":"3","CAIRN_TELEMETRY":"off"}"#,
    )
    .expect("config.json");
    let db_str = db.to_str().expect("utf8");

    let mut cmd = cairn_command(
        &root,
        Some(&*root),
        &[] as &[(&str, &str)],
        &["doctor", "--json", "--db", db_str],
    );
    cmd.env_remove("CAIRN_TELEMETRY");
    cmd.env_remove("CAIRN_ANN_BACKEND");
    cmd.env_remove("CAIRN_FUSION");
    cmd.env_remove("CAIRN_WORKERS");
    let out = cmd.output().expect("doctor");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: Value =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid json ({e}): {stdout}"));
    let checks = parsed["checks"].as_array().expect("checks array");
    let config = checks
        .iter()
        .find(|c| c["name"] == "config")
        .expect("config check");
    let detail = config["detail"].as_str().unwrap_or("");
    assert!(detail.contains("workers=3 (file)"), "{detail}");
    assert!(detail.contains("telemetry=off (file)"), "{detail}");
    assert!(!detail.contains("ann_backend"), "{detail}");
    assert!(!detail.contains("fusion"), "{detail}");
    assert!(!detail.contains("log_level"), "{detail}");

    let mut rcmd = cairn_command(
        &root,
        Some(&*root),
        &[] as &[(&str, &str)],
        &["report", "--json", "--db", db_str],
    );
    rcmd.env_remove("CAIRN_TELEMETRY");
    rcmd.env_remove("CAIRN_ANN_BACKEND");
    rcmd.env_remove("CAIRN_FUSION");
    rcmd.env_remove("CAIRN_WORKERS");
    let rout = rcmd.output().expect("report");
    let rstdout = String::from_utf8_lossy(&rout.stdout);
    let rparsed: Value = serde_json::from_str(&rstdout).expect("report json");
    assert_eq!(rparsed["config"]["workers"], json!("3 (file)"));
    assert!(rparsed["config"].get("ann_backend").is_none());
    assert!(rparsed["config"].get("fusion").is_none());
    assert_eq!(rparsed["config"]["telemetry"], json!("off (file)"));
    assert!(rparsed["config"].get("log_level").is_none());
}

#[test]
fn doctor_json_uses_consistent_object_shape_with_and_without_fix() {
    let root = temp_root("doctor-json-shape");
    let db = empty_store(&root, "store.kg");
    let db_str = db.to_str().expect("utf8");

    for args in [
        vec!["doctor", "--json", "--db", db_str],
        vec!["doctor", "--json", "--fix", "--db", db_str],
    ] {
        let run = run_cairn(&root, Some(&root), &[] as &[(&str, &str)], &args, None);
        assert!(run.ok(), "{}", run.report());
        let parsed: Value = serde_json::from_str(&run.stdout)
            .unwrap_or_else(|e| panic!("invalid json ({e}): {}", run.report()));
        assert!(parsed.is_object(), "expected object for {args:?}: {parsed}");
        assert!(parsed["checks"].is_array(), "{parsed}");
        assert!(parsed["actions"].is_array(), "{parsed}");
        assert!(parsed["summary"].is_array(), "{parsed}");
    }
}

#[test]
fn doctor_fails_foreign_db_warns_stale_model_and_honors_cairn_knowledge() {
    let root = temp_root("doctor-vacuous");

    // Foreign SQLite database must fail schema check with exit 1.
    let foreign = root.join("other.sqlite");
    {
        let conn = rusqlite::Connection::open(&foreign).expect("open foreign");
        conn.execute("CREATE TABLE notes (id INTEGER PRIMARY KEY)", [])
            .expect("table");
    }
    let run = run_cairn(
        &root,
        Some(&*root),
        &[] as &[(&str, &str)],
        &["doctor", "--json", "--db", foreign.to_str().expect("utf8")],
        None,
    );
    assert!(!run.ok(), "foreign db must fail doctor: {}", run.report());
    let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
    let schema = parsed["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["name"] == "schema")
        .expect("schema");
    assert_eq!(schema["status"], json!("FAIL"));

    // Stale model stamp + CAIRN_KNOWLEDGE override with an old tribal memory.
    let db = empty_store(&root, "store.kg");
    {
        let conn = rusqlite::Connection::open(&db).expect("open");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'a.py', 'python');
             INSERT INTO symbols (id, file_id, name, kind) VALUES ('s', 'f', 'fn1', 'function');
             INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) \
                 VALUES ('s', 'server/127.0.0.1:8000/other-model', 2, X'0000803F00000000', 'fn1');
             INSERT INTO knowledge_embeddings (doc_id, chunk_index, model, dim, vec, chunk) \
                 VALUES ('d', 0, 'server/127.0.0.1:8000/other-model', 2, X'0000803F00000000', 't');",
        )
        .expect("seed");
    }
    let custom_k = root.join("ext-knowledge");
    let tribal = custom_k.join("memory").join("tribal");
    std::fs::create_dir_all(&tribal).expect("tribal");
    let old_mem = tribal.join("old.md");
    std::fs::write(&old_mem, "# old\n").expect("write");
    let old_time = std::time::SystemTime::now() - std::time::Duration::from_secs(45 * 86400);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&old_mem)
        .expect("open")
        .set_modified(old_time)
        .expect("mtime");

    let run = run_cairn(
        &root,
        Some(&*root),
        &[("CAIRN_KNOWLEDGE", custom_k.to_str().expect("utf8"))],
        &["doctor", "--json", "--db", db.to_str().expect("utf8")],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
    let checks = parsed["checks"].as_array().expect("checks");
    assert!(checks.iter().all(|c| c["name"] != "ann"), "{checks:?}");
    let embeddings = checks
        .iter()
        .find(|c| c["name"] == "embeddings")
        .expect("embeddings");
    assert_eq!(embeddings["status"], json!("WARN"), "{embeddings}");
    assert_eq!(
        embeddings["detail"],
        json!(
            "documents, knowledge or memories have vectors only for another model: \
             server/127.0.0.1:8000/other-model; 1 stored code vectors are unused, \
             `cairn index` drops them"
        )
    );
    let mem = checks
        .iter()
        .find(|c| c["name"] == "memory_staleness")
        .expect("memory_staleness");
    assert_eq!(mem["status"], json!("WARN"), "{mem}");
}

#[test]
fn doctor_workspace_off_url_warns_and_localhost_matches_loopback() {
    let root = temp_root("doctor-urls");
    let db = empty_store(&root, "store.kg");
    let ws = root.join("repo");
    std::fs::create_dir_all(&ws).expect("ws");

    // Workspace-owned .mcp.json pointing at an old /sse URL must WARN, not FAIL.
    std::fs::write(
        ws.join(".mcp.json"),
        r#"{"mcpServers":{"cairn":{"type":"http","url":"http://127.0.0.1:9876/sse"}}}"#,
    )
    .expect("mcp.json");
    let run = run_cairn(
        &root,
        Some(&ws),
        &[] as &[(&str, &str)],
        &["doctor", "--json", "--db", db.to_str().expect("utf8")],
        None,
    );
    assert!(
        run.ok(),
        "workspace-owned off-URL must WARN (exit 0), not FAIL: {}",
        run.report()
    );
    let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
    let env_check = parsed["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["name"] == "environment")
        .expect("environment");
    assert_eq!(env_check["status"], json!("WARN"), "{env_check}");

    // User-owned config pointing at http://localhost:9876/mcp/ matches http://127.0.0.1:9876/mcp.
    std::fs::remove_file(ws.join(".mcp.json")).expect("rm");
    std::fs::write(
        root.join(".claude.json"),
        r#"{"mcpServers":{"cairn":{"type":"http","url":"http://localhost:9876/mcp/"}}}"#,
    )
    .expect("claude.json");
    let run = run_cairn(
        &root,
        Some(&ws),
        &[] as &[(&str, &str)],
        &["doctor", "--json", "--db", db.to_str().expect("utf8")],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
    let env_check = parsed["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["name"] == "environment")
        .expect("environment");
    assert_eq!(env_check["status"], json!("PASS"), "{env_check}");
}

#[test]
fn doctor_warns_on_malformed_and_unreadable_client_config() {
    let root = temp_root("doctor-unreadable");
    let db = empty_store(&root, "store.kg");
    let cfg = root.join(".claude.json");
    std::fs::write(&cfg, "{ \"mcpServers\": { \"cairn\": ").expect("truncated");

    let run = run_cairn(
        &root,
        Some(&*root),
        &[] as &[(&str, &str)],
        &[
            "doctor",
            "--json",
            "--fix",
            "--db",
            db.to_str().expect("utf8"),
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
    let env_check = parsed["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["name"] == "environment")
        .expect("environment");
    assert_eq!(env_check["status"], json!("WARN"), "{env_check}");
    assert!(
        parsed["actions"]
            .as_array()
            .expect("actions")
            .iter()
            .any(|a| a["action"] == "malformed-config"),
        "{parsed}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(
            &cfg,
            r#"{"mcpServers":{"cairn":{"url":"http://127.0.0.1:9876/sse"}}}"#,
        )
        .expect("valid");
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let run = run_cairn(
            &root,
            Some(&*root),
            &[] as &[(&str, &str)],
            &[
                "doctor",
                "--json",
                "--fix",
                "--db",
                db.to_str().expect("utf8"),
            ],
            None,
        );
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o644)).expect("restore");
        let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
        let env_check = parsed["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .find(|c| c["name"] == "environment")
            .expect("environment");
        assert_eq!(env_check["status"], json!("WARN"), "{env_check}");
        assert!(
            parsed["actions"]
                .as_array()
                .expect("actions")
                .iter()
                .any(|a| a["action"] == "unreadable-config"),
            "{parsed}"
        );
    }
}

#[test]
fn doctor_fix_repoints_with_numbered_backup_and_reports_destination_url() {
    let root = temp_root("doctor-fix-repoint");
    let db = empty_store(&root, "store.kg");
    let cursor_dir = root.join(".cursor");
    std::fs::create_dir_all(&cursor_dir).expect("dir");
    let cfg = cursor_dir.join("mcp.json");
    let old_url = "http://127.0.0.1:9876/sse";
    std::fs::write(
        &cfg,
        format!(r#"{{"mcpServers":{{"cairn":{{"url":"{old_url}"}}}}}}"#),
    )
    .expect("write");
    // Pre-existing .bak must not be overwritten.
    let first_bak = cursor_dir.join("mcp.json.bak");
    std::fs::write(&first_bak, "original-backup").expect("bak");
    let old_mtime = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&cfg)
        .expect("open")
        .set_modified(old_mtime)
        .expect("mtime");

    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).expect("ws");
    let run = run_cairn(
        &root,
        Some(&ws),
        &[] as &[(&str, &str)],
        &[
            "doctor",
            "--json",
            "--fix",
            "--db",
            db.to_str().expect("utf8"),
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let parsed: Value = serde_json::from_str(&run.stdout).expect("json");
    let action = parsed["actions"]
        .as_array()
        .expect("actions")
        .iter()
        .find(|a| a["action"] == "repointed-to-url")
        .unwrap_or_else(|| panic!("expected repointed-to-url action: {parsed}"));
    assert_eq!(action["from"], json!(old_url));
    assert_eq!(action["url"], json!("http://127.0.0.1:9876/mcp"));
    let summary = parsed["summary"][0].as_str().unwrap_or("");
    assert!(
        summary.contains("http://127.0.0.1:9876/mcp"),
        "summary must show destination URL: {summary}"
    );
    assert_eq!(
        std::fs::read_to_string(&first_bak).expect("bak"),
        "original-backup",
        "existing .bak must not be clobbered"
    );
    assert!(
        cursor_dir.join("mcp.json.bak.1").is_file(),
        "numbered backup must be created"
    );
}

#[test]
fn sync_surfaces_malformed_config_exits_nonzero_on_errors_and_records_timings() {
    let fx = Fixture::new("sync-errors");
    fx.build();

    // Malformed cairn.json must fail sync instead of reporting "up to date".
    std::fs::write(fx.repo.join("cairn.json"), "{ invalid json").expect("bad config");
    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &[
            "sync",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
        None,
    );
    assert!(
        !run.ok(),
        "malformed cairn.json must fail sync: {}",
        run.report()
    );
    std::fs::remove_file(fx.repo.join("cairn.json")).expect("rm bad config");

    // Partial failure (unreadable drifted file) must exit non-zero and not print success.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mod_py = fx.repo.join("mod.py");
        std::fs::write(&mod_py, "def one():\n    return 222222\n").expect("drift");
        std::fs::set_permissions(&mod_py, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let run = run_cairn(
            &fx.home,
            Some(&fx.ws),
            &[("CAIRN_TELEMETRY", "on")],
            &[
                "sync",
                "--workspace",
                fx.ws.to_str().expect("utf8"),
                "--db",
                &fx.db,
            ],
            None,
        );
        std::fs::set_permissions(&mod_py, std::fs::Permissions::from_mode(0o644)).expect("restore");
        assert!(
            !run.ok(),
            "sync with unreadable drifted file must exit non-zero: {}",
            run.report()
        );
        assert!(
            !run.stdout.contains("✓ Synced:"),
            "sync must not print success styling on errors: {}",
            run.report()
        );
    }

    // Deleted file must not be counted in build_runs.skipped.
    std::fs::remove_file(fx.repo.join("mod.py")).expect("delete");
    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_TELEMETRY", "on")],
        &[
            "sync",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let conn = rusqlite::Connection::open(&fx.db).expect("open");
    let skipped: i64 = conn
        .query_row(
            "SELECT skipped FROM build_runs WHERE kind = 'sync' ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("sync build_runs");
    assert_eq!(skipped, 0, "deleted files must not populate skipped");
}

#[test]
fn uninstall_full_refuses_unsafe_or_foreign_cairn_home() {
    let root = temp_root("uninstall-guard");
    let user_home = root.join("userhome");
    std::fs::create_dir_all(&user_home).expect("userhome");
    std::fs::write(user_home.join("important.txt"), "keep me").expect("important");

    // CAIRN_HOME == HOME must be refused and untouched.
    let run = run_cairn(
        &user_home,
        Some(&*root),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", user_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--full", "-y"],
        None,
    );
    assert!(!run.ok(), "CAIRN_HOME==HOME must fail: {}", run.report());
    assert!(user_home.join("important.txt").is_file());

    // A non-home directory containing foreign files must also be refused.
    let foreign_home = root.join("project-dir");
    std::fs::create_dir_all(&foreign_home).expect("dir");
    std::fs::write(foreign_home.join("README.md"), "project").expect("readme");
    let run = run_cairn(
        &user_home,
        Some(&*root),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", foreign_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--full", "-y"],
        None,
    );
    assert!(
        !run.ok(),
        "directory with non-cairn entries must fail: {}",
        run.report()
    );
    assert!(foreign_home.join("README.md").is_file());

    // Relative CAIRN_HOME must be refused.
    let run = run_cairn(
        &user_home,
        Some(&*root),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", "."),
        ],
        &["uninstall", "--full", "-y"],
        None,
    );
    assert!(!run.ok(), "relative CAIRN_HOME must fail: {}", run.report());
    assert!(foreign_home.join("README.md").is_file());

    // Symlinked CAIRN_HOME pointing to a valid cairn dir must be refused and left untouched.
    #[cfg(unix)]
    {
        let real_home = root.join("real-cairn-home");
        std::fs::create_dir_all(&real_home).expect("real");
        std::fs::write(real_home.join("workspaces.json"), "{}\n").expect("reg");
        let link_home = root.join("link-cairn-home");
        std::os::unix::fs::symlink(&real_home, &link_home).expect("symlink");
        let run = run_cairn(
            &user_home,
            Some(&*root),
            &[
                ("HOME", user_home.to_str().expect("utf8")),
                ("CAIRN_HOME", link_home.to_str().expect("utf8")),
            ],
            &["uninstall", "--full", "-y"],
            None,
        );
        assert!(
            !run.ok(),
            "symlinked CAIRN_HOME must be refused: {}",
            run.report()
        );
        assert!(real_home.join("workspaces.json").is_file());
        assert!(link_home.symlink_metadata().is_ok());
    }
}

#[test]
fn uninstall_resolves_registered_ancestor_and_fails_on_corrupt_registry() {
    let root = temp_root("uninstall-ancestor");
    let user_home = root.join("home");
    let cairn_home = root.join("cairn-home");
    let ws = root.join("repo");
    let sub = ws.join("src").join("nested");
    std::fs::create_dir_all(&user_home).expect("home");
    std::fs::create_dir_all(&cairn_home).expect("cairn");
    std::fs::create_dir_all(&sub).expect("sub");

    // `cairn init` registers the workspace as the process sees its cwd, so the
    // fixture registers the canonical form the ancestor walk will compare against.
    let ws = std::fs::canonicalize(&ws).expect("canonical workspace");
    let ws = cairn_cli::store_paths::resolve_path(&ws);
    let key = cairn_cli::store_paths::store_key(&ws);
    let store_dir = cairn_home.join(&key);
    std::fs::create_dir_all(&store_dir).expect("store");
    std::fs::write(store_dir.join(".kg"), "placeholder").expect("kg");
    let mut entries = serde_json::Map::new();
    entries.insert(
        ws.to_string_lossy().into_owned(),
        serde_json::Value::String(key.clone()),
    );
    std::fs::write(
        cairn_home.join("workspaces.json"),
        serde_json::Value::Object(entries).to_string(),
    )
    .expect("reg");

    // Running from a subdirectory must resolve the registered ancestor and remove its store.
    let run = run_cairn(
        &user_home,
        Some(&sub),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--graph-only", "-y"],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        !store_dir.exists(),
        "ancestor store must be removed from subdirectory: {}",
        run.report()
    );
    let reg_after = std::fs::read_to_string(cairn_home.join("workspaces.json")).expect("reg");
    assert!(!reg_after.contains(&key), "registry entry must be pruned");

    // Corrupt registry must not be clobbered and uninstall must exit non-zero.
    std::fs::create_dir_all(&store_dir).expect("store2");
    std::fs::write(store_dir.join(".kg"), "placeholder").expect("kg2");
    let corrupt = "{ broken json";
    std::fs::write(cairn_home.join("workspaces.json"), corrupt).expect("corrupt");
    let run = run_cairn(
        &user_home,
        Some(&ws),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--graph-only", "-y"],
        None,
    );
    assert!(
        !run.ok(),
        "corrupt registry prune failure must exit non-zero: {}",
        run.report()
    );
    assert_eq!(
        std::fs::read_to_string(cairn_home.join("workspaces.json")).expect("reg"),
        corrupt,
        "corrupt registry must not be clobbered"
    );
}

#[test]
fn uninstall_full_cleans_registry_only_home_and_removes_env_override_store() {
    let root = temp_root("uninstall-hygiene");
    let user_home = root.join("home");
    let cairn_home = root.join("cairn-home");
    let ws = root.join("ws");
    std::fs::create_dir_all(&user_home).expect("home");
    std::fs::create_dir_all(&cairn_home).expect("cairn");
    std::fs::create_dir_all(&ws).expect("ws");

    // Env-overridden CAIRN_DB and OKF CAIRN_KNOWLEDGE outside cairn_home are removed by --graph-only.
    let custom_db = root.join("custom.kg");
    let custom_k = root.join("custom-knowledge");
    std::fs::write(&custom_db, "db").expect("db");
    std::fs::create_dir_all(custom_k.join("memory").join("tribal")).expect("k");
    std::fs::write(custom_k.join("memory").join("tribal").join("note.md"), "hi").expect("note");

    let run = run_cairn(
        &user_home,
        Some(&ws),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
            ("CAIRN_DB", custom_db.to_str().expect("utf8")),
            ("CAIRN_KNOWLEDGE", custom_k.to_str().expect("utf8")),
        ],
        &["uninstall", "--graph-only", "-y"],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(!custom_db.exists(), "custom CAIRN_DB must be removed");
    assert!(!custom_k.exists(), "custom CAIRN_KNOWLEDGE must be removed");

    // Registry + bind-keyed custom-port daemon files and plist are cleaned by --full -y.
    std::fs::write(cairn_home.join("workspaces.json"), "{}\n").expect("reg");
    std::fs::write(cairn_home.join("mcp-connect-9877.lock"), "").expect("connect lock");
    std::fs::write(cairn_home.join("mcp-daemon-9877.lock"), "").expect("daemon lock");
    std::fs::write(cairn_home.join("mcp-daemon-9877.pid"), "99999999\n").expect("daemon pid");
    let custom_plist = user_home
        .join("Library")
        .join("LaunchAgents")
        .join("dev.cairn.mcp.9877.plist");
    if cairn_daemon::lifecycle::is_macos() {
        std::fs::create_dir_all(custom_plist.parent().expect("agents")).expect("agents dir");
        std::fs::write(&custom_plist, "<plist/>").expect("plist");
    }
    let run = run_cairn(
        &user_home,
        Some(&ws),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--full", "-y"],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        !cairn_home.exists(),
        "cairn home with bind-keyed daemon files must be cleaned by --full: {}",
        run.report()
    );
    if cairn_daemon::lifecycle::is_macos() {
        assert!(
            !custom_plist.exists(),
            "custom-port LaunchAgent plist must be removed by --full: {}",
            run.report()
        );
    }
}

#[test]
fn uninstall_refuses_unsafe_or_non_okf_external_knowledge_and_db() {
    let root = temp_root("uninstall-ext-guard");
    let user_home = root.join("home");
    let cairn_home = root.join("cairn-home");
    let ws = root.join("ws");
    std::fs::create_dir_all(&user_home).expect("home");
    std::fs::create_dir_all(&cairn_home).expect("cairn");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(user_home.join("keep.txt"), "precious").expect("keep");

    // CAIRN_KNOWLEDGE=$HOME must be refused and left untouched.
    let run = run_cairn(
        &user_home,
        Some(&ws),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
            ("CAIRN_KNOWLEDGE", user_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--graph-only", "-y"],
        None,
    );
    assert!(
        !run.ok(),
        "CAIRN_KNOWLEDGE=$HOME must be refused: {}",
        run.report()
    );
    assert!(user_home.join("keep.txt").is_file());

    // Directory with arbitrary user files (non-OKF) must be refused under both --graph-only and --full.
    let user_docs = root.join("user-docs");
    std::fs::create_dir_all(&user_docs).expect("docs");
    std::fs::write(user_docs.join("notes.txt"), "important").expect("notes");
    for flag in ["--graph-only", "--full"] {
        let run = run_cairn(
            &user_home,
            Some(&ws),
            &[
                ("HOME", user_home.to_str().expect("utf8")),
                ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
                ("CAIRN_KNOWLEDGE", user_docs.to_str().expect("utf8")),
            ],
            &["uninstall", flag, "-y"],
            None,
        );
        assert!(
            !run.ok(),
            "non-OKF CAIRN_KNOWLEDGE must be refused under {flag}: {}",
            run.report()
        );
        assert!(user_docs.join("notes.txt").is_file());
    }

    // CAIRN_DB pointing at a directory or non-.kg user file must be refused and left untouched.
    let plain_file = root.join("notes.txt");
    std::fs::write(&plain_file, "not a store").expect("plain");
    for bad_db in [user_docs.as_path(), plain_file.as_path()] {
        let run = run_cairn(
            &user_home,
            Some(&ws),
            &[
                ("HOME", user_home.to_str().expect("utf8")),
                ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
                ("CAIRN_DB", bad_db.to_str().expect("utf8")),
            ],
            &["uninstall", "--graph-only", "-y"],
            None,
        );
        assert!(
            !run.ok(),
            "unsafe CAIRN_DB ({}) must be refused: {}",
            bad_db.display(),
            run.report()
        );
    }
    assert!(user_docs.join("notes.txt").is_file());
    assert!(plain_file.is_file());

    #[cfg(unix)]
    {
        let real_okf = root.join("real-okf");
        std::fs::create_dir_all(real_okf.join("compass")).expect("compass");
        std::fs::write(real_okf.join("compass").join("mod.md"), "guide").expect("guide");
        let link_okf = root.join("link-okf");
        std::os::unix::fs::symlink(&real_okf, &link_okf).expect("symlink okf");
        let run = run_cairn(
            &user_home,
            Some(&ws),
            &[
                ("HOME", user_home.to_str().expect("utf8")),
                ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
                ("CAIRN_KNOWLEDGE", link_okf.to_str().expect("utf8")),
            ],
            &["uninstall", "--graph-only", "-y"],
            None,
        );
        assert!(
            !run.ok(),
            "symlinked CAIRN_KNOWLEDGE must be refused: {}",
            run.report()
        );
        assert!(real_okf.join("compass").join("mod.md").is_file());

        let real_db = empty_store(&root, "real.kg");
        let link_db = root.join("link.kg");
        std::os::unix::fs::symlink(&real_db, &link_db).expect("symlink db");
        let run = run_cairn(
            &user_home,
            Some(&ws),
            &[
                ("HOME", user_home.to_str().expect("utf8")),
                ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
                ("CAIRN_DB", link_db.to_str().expect("utf8")),
            ],
            &["uninstall", "--graph-only", "-y"],
            None,
        );
        assert!(
            !run.ok(),
            "symlinked CAIRN_DB must be refused: {}",
            run.report()
        );
        assert!(real_db.is_file());
    }

    // Valid external cairn SQLite DB (even without .kg suffix) and empty .knowledge dir are removed under --full.
    let valid_sqlite_db = empty_store(&root, "cairn-store.sqlite");
    let empty_knowledge = root.join("ext-holder").join(".knowledge");
    std::fs::create_dir_all(&empty_knowledge).expect("empty .knowledge");
    let run = run_cairn(
        &user_home,
        Some(&ws),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
            ("CAIRN_DB", valid_sqlite_db.to_str().expect("utf8")),
            ("CAIRN_KNOWLEDGE", empty_knowledge.to_str().expect("utf8")),
        ],
        &["uninstall", "--full", "-y"],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        !valid_sqlite_db.exists(),
        "valid external DB removed under --full"
    );
    assert!(
        !empty_knowledge.exists(),
        "empty .knowledge removed under --full"
    );
}

#[test]
fn uninstall_graph_only_probes_daemon_before_deleting_store() {
    let root = temp_root("uninstall-preprobe");
    let user_home = root.join("home");
    let cairn_home = root.join("cairn-home");
    let ws = root.join("ws");
    std::fs::create_dir_all(&user_home).expect("home");
    std::fs::create_dir_all(&cairn_home).expect("cairn");
    std::fs::create_dir_all(&ws).expect("ws");

    let key = cairn_cli::store_paths::store_key(&ws);
    let store_dir = cairn_home.join(&key);
    std::fs::create_dir_all(&store_dir).expect("store dir");
    let db = empty_store(&store_dir, ".kg");

    // Mock /healthz reads live store_id from disk: returns real id before delete, "unknown" after.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock healthz");
    let port = listener.local_addr().expect("addr").port();
    listener.set_nonblocking(true).expect("nonblocking");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let db_for_srv = db.clone();
    let server = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let sid = cairn_store::swap::store_id(&db_for_srv)
                        .map(|id| format!("{id:?}"))
                        .unwrap_or_else(|| "unknown".to_string());
                    let body = format!(r#"{{"status":"ok","store_id":"{sid}"}}"#);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    // Register the custom-port daemon via its pidfile so managed_daemon_binds() discovers it.
    std::fs::write(
        cairn_home.join(format!("mcp-daemon-{port}.pid")),
        "99999999\n",
    )
    .expect("pf");

    let run = run_cairn(
        &user_home,
        Some(&ws),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--graph-only", "-y"],
        None,
    );
    stop.store(true, Ordering::Relaxed);
    let _ = server.join();

    assert!(run.ok(), "{}", run.report());
    assert!(!store_dir.exists(), "store must be deleted");
    assert!(
        run.stdout
            .contains("the cairn daemon was serving this store"),
        "pre-delete healthz probe must emit daemon hint even on custom port: {}",
        run.report()
    );
    assert!(
        run.stdout.contains(&format!("--port {port}")),
        "hint must include custom daemon port: {}",
        run.report()
    );
}

#[cfg(unix)]
#[test]
fn uninstall_hooks_only_exits_nonzero_when_cairn_hook_cannot_be_removed() {
    use std::os::unix::fs::PermissionsExt as _;

    let root = temp_root("uninstall-hooks-fail");
    let user_home = root.join("home");
    let cairn_home = root.join("cairn-home");
    let repo = root.join("repo");
    let hooks_dir = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&user_home).expect("home");
    std::fs::create_dir_all(&cairn_home).expect("cairn");
    std::fs::create_dir_all(&hooks_dir).expect("hooks");
    let hook = hooks_dir.join("post-commit");
    std::fs::write(
        &hook,
        "#!/bin/bash\n# Auto-generated by cairn (cairn hooks install)\n",
    )
    .expect("hook");

    // Make .git/hooks read-only so unlinking the cairn-managed hook fails.
    std::fs::set_permissions(&hooks_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let run = run_cairn(
        &user_home,
        Some(&repo),
        &[
            ("HOME", user_home.to_str().expect("utf8")),
            ("CAIRN_HOME", cairn_home.to_str().expect("utf8")),
        ],
        &["uninstall", "--hooks-only", "-y"],
        None,
    );
    std::fs::set_permissions(&hooks_dir, std::fs::Permissions::from_mode(0o755)).expect("restore");

    assert!(
        !run.ok(),
        "failed git hook removal must exit non-zero: {}",
        run.report()
    );
    assert!(hook.is_file());
}

#[test]
fn sync_drops_the_vectors_of_edited_symbols_and_records_no_debt() {
    let fx = Fixture::new("sync-code-vectors");
    fx.build();

    {
        let conn = rusqlite::Connection::open(&fx.db).expect("open");
        let sym_id: String = conn
            .query_row("SELECT id FROM symbols LIMIT 1", [], |r| r.get(0))
            .expect("symbol");
        conn.execute(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) \
             VALUES (?1, 'hash-256-v1', 2, X'0000803F00000000', 'one')",
            [&sym_id],
        )
        .expect("seed embedding");
    }

    std::fs::write(
        fx.repo.join("mod.py"),
        "def one():\n    return 100\n\ndef two():\n    return 200\n",
    )
    .expect("edit");

    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &[
            "sync",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(!run.stdout.contains("awaiting embed"), "{}", run.report());
    let conn = rusqlite::Connection::open(&fx.db).expect("open");
    let left: (i64, i64) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM embeddings),
                    (SELECT COUNT(*) FROM events WHERE name = 'embed_debt')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("count");
    assert_eq!(left, (0, 0), "code vectors, embed_debt events");
}
