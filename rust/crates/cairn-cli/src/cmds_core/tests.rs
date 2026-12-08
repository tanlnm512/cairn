use super::args::BuildArgs;
use super::build_update::build;
use super::dispatch::record_cli_metric;
use super::graph_read::format_g;
use super::shared::{command_error, home_default_store, refresh_conn, take_error};
use rusqlite::Connection;
use std::path::Path;
use std::process::ExitCode;

mod cli_metrics_tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    struct EnvRestore {
        key: &'static str,
        prev: Option<String>,
        _guard: MutexGuard<'static, ()>,
    }

    impl EnvRestore {
        fn set(key: &'static str, val: Option<&str>) -> Self {
            static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
            let guard = LOCK
                .get_or_init(|| Mutex::new(()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let prev = std::env::var(key).ok();
            unsafe {
                match val {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
            Self {
                key,
                prev,
                _guard: guard,
            }
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            unsafe {
                match &self.prev {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn record_cli_metric_writes_row_and_honors_telemetry_off() {
        let dir = std::env::temp_dir().join(format!("cairn-cli-metrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db = dir.join("cairn.db");
        let conn = cairn_store::schema::open_initialized(&db).expect("seed store");
        drop(conn);

        {
            let _env = EnvRestore::set("CAIRN_TELEMETRY", None);
            record_cli_metric(db.to_str().unwrap(), "def", "foo", 12.5, "ok", 48, None);
        }

        let ro = cairn_store::conn::open_read_only(&db).expect("reopen ro");
        let (source, tool, resp_chars, count): (String, String, i64, i64) = ro
            .query_row(
                "SELECT source, tool_name, resp_chars, COUNT(*) FROM tool_metrics GROUP BY source, tool_name",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .expect("query row");
        assert_eq!(source, "cli");
        assert_eq!(tool, "def");
        assert_eq!(resp_chars, 48);
        assert_eq!(count, 1);
        let message: Option<String> = ro
            .query_row("SELECT error_message FROM tool_metrics", [], |r| r.get(0))
            .expect("message");
        assert_eq!(message, None, "an ok row carries no error");

        {
            let _env = EnvRestore::set("CAIRN_TELEMETRY", Some("off"));
            record_cli_metric(db.to_str().unwrap(), "callers", "bar", 3.0, "ok", 10, None);
        }
        let total: i64 = ro
            .query_row("SELECT COUNT(*) FROM tool_metrics", [], |r| r.get(0))
            .expect("count");
        assert_eq!(total, 1, "CAIRN_TELEMETRY=off must suppress writes");

        let missing = dir.join("missing.db");
        record_cli_metric(missing.to_str().unwrap(), "def", "x", 1.0, "ok", 5, None);
        assert!(!missing.exists(), "missing DB must not be created");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_error_row_carries_the_printed_command_error() {
        let dir =
            std::env::temp_dir().join(format!("cairn-cli-metrics-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db = dir.join("cairn.db");
        drop(cairn_store::schema::open_initialized(&db).expect("seed store"));
        let _env = EnvRestore::set("CAIRN_TELEMETRY", None);

        let printed = command_error("cannot open store: database is locked");
        let error = take_error();
        assert_eq!(printed, ExitCode::FAILURE);
        assert_eq!(take_error(), None, "reading clears the error");
        assert_eq!(
            error.as_deref(),
            Some("cannot open store: database is locked")
        );
        record_cli_metric(
            db.to_str().unwrap(),
            "callers",
            "x",
            1.0,
            "error",
            0,
            error.as_deref(),
        );

        let ro = cairn_store::conn::open_read_only(&db).expect("reopen ro");
        let (status, message): (String, Option<String>) = ro
            .query_row("SELECT status, error_message FROM tool_metrics", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .expect("row");
        assert_eq!(status, "error");
        assert_eq!(
            message.as_deref(),
            Some("cannot open store: database is locked"),
            "the report's tool-error row must name the cause"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn format_g_keeps_integral_zeros_and_trims_only_fractions() {
    for (value, expected) in [
        (120000.0, "120000"),
        (-120000.0, "-120000"),
        (1500.0, "1500"),
        (12.5, "12.5"),
        (0.016389, "0.016389"),
        (0.0, "0"),
    ] {
        assert_eq!(format_g(value), expected, "{value}");
    }
}

#[test]
fn staging_build_swaps_the_temp_db_over_the_store() {
    let _env = crate::test_env::EnvScope::new("staging-build");
    let saved_telemetry = std::env::var_os("CAIRN_TELEMETRY");
    // SAFETY: EnvScope holds the env lock for the rest of this test.
    unsafe { std::env::remove_var("CAIRN_TELEMETRY") };
    let dir = std::env::temp_dir().join(format!(
        "cairn-staging-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join(".git")).expect("repo marker");
    std::fs::write(dir.join("mod.py"), "def f():\n    return 1\n").expect("source");
    let db = dir.join("store.kg");
    let db_str = db.to_string_lossy().to_string();
    {
        let conn = cairn_store::schema::open_initialized(&db).expect("seed store");
        conn.execute(
            "INSERT INTO build_runs (kind, started_at) VALUES ('build', 1.0)",
            [],
        )
        .expect("seed telemetry");
    }

    let code = build(BuildArgs {
        repo: None,
        workspace: Some(dir.to_string_lossy().to_string()),
        db: Some(db_str.clone()),
        staging: true,
        with_closure: false,
    });

    assert_eq!(code, ExitCode::SUCCESS);
    assert!(!Path::new(&format!("{db_str}.tmp")).exists());
    assert!(!Path::new(&format!("{db_str}.tmp.build.lock")).exists());
    let conn = Connection::open(&db).expect("open store");
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect("count") };
    assert_eq!(count("SELECT COUNT(*) FROM files"), 1);
    // The seeded row survives the swap; the build appends its own.
    assert_eq!(count("SELECT COUNT(*) FROM build_runs"), 2);
    let row: (String, i64, i64, String) = conn
        .query_row(
            "SELECT kind, files, symbols, phase_timings FROM build_runs \
             ORDER BY started_at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .expect("build row");
    assert_eq!(row.0, "build");
    assert_eq!(row.1, 1);
    assert!(row.2 > 0, "{}", row.2);
    assert!(row.3.contains("total_ms"), "{}", row.3);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    // SAFETY: EnvScope still holds the env lock.
    unsafe {
        match saved_telemetry {
            Some(value) => std::env::set_var("CAIRN_TELEMETRY", value),
            None => std::env::remove_var("CAIRN_TELEMETRY"),
        }
    }
}

#[test]
fn refresh_repair_defers_while_a_build_holds_the_lock() {
    let env = crate::test_env::EnvScope::new("refresh-lock");
    let ws = env.dir().join("ws");
    let repo = ws.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("repo marker");
    std::fs::write(repo.join("mod.py"), "def one():\n    return 1\n").expect("source");
    let db = home_default_store(&ws);
    std::fs::create_dir_all(db.parent().expect("store dir")).expect("store dir");
    let db_str = db.to_string_lossy().to_string();
    let ws_str = ws.to_string_lossy().to_string();
    cairn_build::builder::build_graph(&ws_str, &db_str, None, Some(1)).expect("full build");

    let drifted = "def one():\n    return 1\n\n\ndef two():\n    return 2\n";
    std::fs::write(repo.join("mod.py"), drifted).expect("drift fixture");

    // The store repairs only as the workspace's home-default store.
    let saved = std::env::var_os("CAIRN_WORKSPACE");
    // SAFETY: EnvScope holds the env lock for the rest of this test.
    unsafe {
        std::env::set_var("CAIRN_WORKSPACE", &ws);
    }
    let mut conn = cairn_store::schema::open_initialized(&db).expect("open store");
    let stored_size = |conn: &Connection| -> i64 {
        conn.query_row("SELECT size FROM files", [], |r| r.get(0))
            .expect("files row")
    };
    let built_size = stored_size(&conn);

    let held = cairn_store::swap::build_lock(&db).expect("hold build lock");
    let deferred = refresh_conn(&mut conn, &db_str, Some(true));
    let size_under_lock = stored_size(&conn);
    drop(held);
    let released = refresh_conn(&mut conn, &db_str, Some(true));
    let size_after = stored_size(&conn);

    // SAFETY: still holding the env lock.
    unsafe {
        match &saved {
            Some(v) => std::env::set_var("CAIRN_WORKSPACE", v),
            None => std::env::remove_var("CAIRN_WORKSPACE"),
        }
    }

    assert_eq!(built_size, "def one():\n    return 1\n".len() as i64);
    assert!(
        deferred.is_ok(),
        "read-path refresh must not fail on lock contention: {deferred:?}"
    );
    assert_eq!(
        size_under_lock, built_size,
        "repair wrote to the store while another build held the lock"
    );
    assert!(released.is_ok(), "{released:?}");
    assert_eq!(
        size_after,
        drifted.len() as i64,
        "repair must run once the lock frees"
    );
    let _ = std::fs::remove_dir_all(env.dir());
}

#[test]
fn refresh_probe_reports_fresh_through_the_locked_path() {
    let env = crate::test_env::EnvScope::new("refresh-fresh");
    let ws = env.dir().join("ws");
    std::fs::create_dir_all(ws.join(".git")).expect("repo marker");
    std::fs::write(ws.join("mod.py"), "def one():\n    return 1\n").expect("source");
    let db = home_default_store(&ws);
    std::fs::create_dir_all(db.parent().expect("store dir")).expect("store dir");
    let db_str = db.to_string_lossy().to_string();
    let ws_str = ws.to_string_lossy().to_string();
    cairn_build::builder::build_graph(&ws_str, &db_str, None, Some(1)).expect("full build");
    let _ = std::fs::remove_file(format!("{db_str}.build.lock"));

    // The store probes through the locked repair path only as the
    // workspace's home-default store.
    let saved = std::env::var_os("CAIRN_WORKSPACE");
    // SAFETY: EnvScope holds the env lock for the rest of this test.
    unsafe {
        std::env::set_var("CAIRN_WORKSPACE", &ws);
    }
    let mut conn = cairn_store::schema::open_initialized(&db).expect("open store");
    let files_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .expect("files count");
    let probe = refresh_conn(&mut conn, &db_str, Some(true));
    // SAFETY: still holding the env lock.
    unsafe {
        match &saved {
            Some(v) => std::env::set_var("CAIRN_WORKSPACE", v),
            None => std::env::remove_var("CAIRN_WORKSPACE"),
        }
    }

    assert!(probe.is_ok(), "fresh probe must not error: {probe:?}");
    let files_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .expect("files count");
    assert_eq!(files_before, files_after);
    drop(conn);
    assert!(
        Path::new(&format!("{db_str}.build.lock")).exists(),
        "the repair path must acquire the build lock before detecting"
    );
    let _ = std::fs::remove_dir_all(env.dir());
}
