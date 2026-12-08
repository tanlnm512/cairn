//! Shared helpers: formatting, store access, CLI metrics state.

use crate::display;
use crate::store_paths;
use crate::targz::{AtomicOpts, Mode};
use rusqlite::Connection;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub(super) const TRAVERSAL_MAX_DEPTH: i64 = 100;

/// An exported artifact: not synced, the umask's permission bits.
pub(super) const UNSYNCED: AtomicOpts = AtomicOpts {
    fsync: false,
    mode: Mode::Umask,
};

pub(super) static CLI_RESP_CHARS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
pub(super) static CLI_NEGATIVE_ANSWER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static CLI_LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Longest command error kept for the metrics row.
const METRIC_ERROR_CHARS: usize = 500;

/// Accumulate stdout characters emitted by the active CLI command.
pub(crate) fn add_cli_resp_chars(n: usize) {
    CLI_RESP_CHARS.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
}

/// Exit code 1 as the command's answer (nothing matched, a gate blocks), not a
/// failure: its CLI metric is recorded as `ok`.
pub(super) fn negative_answer() -> ExitCode {
    CLI_NEGATIVE_ANSWER.store(true, std::sync::atomic::Ordering::Relaxed);
    ExitCode::FAILURE
}

/// The text of the last printed command or usage error; reading clears it.
pub(super) fn take_error() -> Option<String> {
    CLI_LAST_ERROR.lock().ok().and_then(|mut slot| slot.take())
}

pub(super) fn remember_error(message: &str) {
    if let Ok(mut slot) = CLI_LAST_ERROR.lock() {
        *slot = Some(message.chars().take(METRIC_ERROR_CHARS).collect());
    }
}

macro_rules! println {
    () => {{
        $crate::cmds_core::add_cli_resp_chars(1);
        std::println!();
    }};
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        $crate::cmds_core::add_cli_resp_chars(line.chars().count() + 1);
        std::println!("{line}");
    }};
}

/// `f"{n:,}"` — comma-grouped thousands.
pub fn fmt_int(n: i64) -> String {
    let raw = n.abs().to_string();
    let mut grouped = String::new();
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    if n < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

/// Strip the workspace root prefix for display.
pub(crate) fn shorten(path: &str) -> String {
    let ws = store_paths::resolve_workspace(None);
    let ws = ws.to_string_lossy().to_string();
    let prefix = format!("{ws}/");
    if path == ws {
        return path.to_string();
    }
    if let Some(rel) = path.strip_prefix(&prefix) {
        return rel.to_string();
    }
    path.to_string()
}

/// Usage error: exit code 2 with an `Error:` line.
pub fn usage_error(message: &str) -> ExitCode {
    eprintln!("Error: {message}");
    remember_error(message);
    ExitCode::from(2)
}

/// Command error: exit code 1 with an `Error:` line.
pub fn command_error(message: &str) -> ExitCode {
    eprintln!("Error: {message}");
    remember_error(message);
    ExitCode::FAILURE
}

/// The store DB path for the current context.
pub fn default_db_path() -> String {
    default_db()
}

/// Open the query store for a read without creating it, then run the pre-read refresh.
pub(super) fn fresh_conn(db: &str, refresh: Option<bool>) -> Result<Connection, String> {
    let mut conn = open_read_aware(db)?;
    refresh_conn(&mut conn, db, refresh)?;
    Ok(conn)
}

/// `fresh_conn`, turning its error into the printed command error.
pub(super) fn fresh_or_exit(db: &str, refresh: Option<bool>) -> Result<Connection, ExitCode> {
    fresh_conn(db, refresh).map_err(|message| command_error(&message))
}

/// Open honoring CAIRN_READ_ONLY without any refresh; a missing store is an error.
fn open_read_aware(db: &str) -> Result<Connection, String> {
    let path = Path::new(db);
    let opened = if display::env_flag("CAIRN_READ_ONLY") {
        cairn_store::conn::open_read_only(path)
    } else {
        cairn_store::schema::open_existing(path)
    };
    opened.map_err(|e| match e {
        rusqlite::Error::SqliteFailure(err, _)
            if err.code == rusqlite::ErrorCode::CannotOpen && !path.exists() =>
        {
            format!("no graph DB at {db} — run `cairn build` first")
        }
        e => format!("cannot open {db}: {e}"),
    })
}

/// `open_read_aware`, turning its error into the printed command error.
pub(super) fn read_or_exit(db: &str) -> Result<Connection, ExitCode> {
    open_read_aware(db).map_err(|message| command_error(&message))
}

/// Drift still present after a probe: repair disabled, gated, failed, or lock contention.
struct StaleDrift(String);

/// Probe indexed files and repair drift; unrepaired drift carries its banner, a broken store is an error.
fn refresh_probe(
    conn: &mut Connection,
    db: &str,
    repair: Option<bool>,
) -> Result<Option<StaleDrift>, String> {
    if cairn_build::incremental::probe_recent(Path::new(db)) {
        return Ok(None);
    }
    let read_only = display::env_flag("CAIRN_READ_ONLY");
    let repair = !read_only
        && repair.unwrap_or_else(|| !display::env_flag("CAIRN_NO_REFRESH"))
        && repair_allowed(db);
    if !repair {
        let drifted = cairn_build::incremental::probe_changed(conn, &conn_store_workspace(db));
        if drifted.as_ref().is_ok_and(Vec::is_empty) && !read_only {
            cairn_build::incremental::mark_probe(Path::new(db));
        }
        return Ok(drift_banner(drifted));
    }
    let _lock = match cairn_store::swap::build_lock(Path::new(db)) {
        Ok(lock) => lock,
        // Contention: a concurrent build owns the store; defer the repair and
        // let the read proceed against the stale graph.
        Err(_) => {
            return Ok(drift_banner(cairn_build::incremental::probe_changed(
                conn,
                &conn_store_workspace(db),
            )));
        }
    };
    // Open under the lock as swap::open_locked requires; contention defers above.
    let mut conn =
        cairn_store::schema::open_existing(Path::new(db)).map_err(|e| format!("open {db}: {e}"))?;
    let workspace = conn_store_workspace(db);
    let drifted = match cairn_build::incremental::detect_changed_result(&conn, &workspace) {
        Ok(drifted) => sorted_drift(drifted),
        Err(e) => return Ok(Some(refresh_failed(&e))),
    };
    if drifted.is_empty() {
        cairn_build::incremental::mark_probe(Path::new(db));
        return Ok(None);
    }
    let result = cairn_build::incremental::repair_drift(&mut conn, &workspace, &drifted);
    if !result.fatal.is_empty() {
        return Err(result.fatal.join("; "));
    }
    let repaired = result.reindexed + result.deleted;
    if result.errors.is_empty() && repaired + result.skipped_excluded.len() == drifted.len() {
        cairn_build::incremental::mark_probe(Path::new(db));
        return Ok(None);
    }
    let reason = if result.errors.is_empty() {
        format!("refresh incomplete: {repaired}/{} file(s)", drifted.len())
    } else {
        result.errors.join("; ")
    };
    Ok(Some(refresh_failed(&reason)))
}

/// The banner of a probe that found drift or could not run.
fn drift_banner(drifted: Result<Vec<String>, String>) -> Option<StaleDrift> {
    match drifted {
        Ok(drifted) => stale_banner(&sorted_drift(drifted)),
        Err(e) => Some(refresh_failed(&e)),
    }
}

/// `Stale graph: refresh failed: <error>`.
fn refresh_failed(error: &str) -> StaleDrift {
    StaleDrift(format!("Stale graph: refresh failed: {error}"))
}

/// Sorted, de-duplicated drift.
fn sorted_drift(mut drifted: Vec<String>) -> Vec<String> {
    drifted.sort();
    drifted.dedup();
    drifted
}

fn stale_banner(drifted: &[String]) -> Option<StaleDrift> {
    if drifted.is_empty() {
        return None;
    }
    let shown: Vec<String> = drifted.iter().take(3).cloned().collect();
    let mut line = shown.join(", ");
    if drifted.len() > 3 {
        line.push_str(&format!(", +{} more", drifted.len() - 3));
    }
    Some(StaleDrift(format!(
        "Stale graph: {} file(s) not refreshed: {line}",
        drifted.len()
    )))
}

/// Probe indexed files and repair drift before a read.
pub(super) fn refresh_conn(
    conn: &mut Connection,
    db: &str,
    repair: Option<bool>,
) -> Result<(), String> {
    match refresh_probe(conn, db, repair)? {
        Some(stale) => {
            banner_if_unrepaired(&stale.0);
            Ok(())
        }
        None => Ok(()),
    }
}

fn banner_if_unrepaired(banner: &str) {
    eprintln!("{banner}");
}

/// Registered workspace whose canonical store backs this db.
fn registered_store_workspace(db: &str) -> Option<String> {
    let resolved = std::fs::canonicalize(db).ok()?;
    let home = store_paths::cairn_home()?;
    store_paths::load_registry()
        .into_iter()
        .find(|(_, key)| {
            std::fs::canonicalize(home.join(key).join(".kg")).is_ok_and(|p| p == resolved)
        })
        .map(|(workspace, _)| workspace)
}

/// Registered workspace whose canonical store backs this db, else resolve_workspace.
pub(super) fn conn_store_workspace(db: &str) -> String {
    registered_store_workspace(db).unwrap_or_else(|| {
        store_paths::resolve_workspace(None)
            .to_string_lossy()
            .into_owned()
    })
}

/// True when a pre-read repair may write this store: a registered workspace's store or the current workspace's home-default store.
fn repair_allowed(db: &str) -> bool {
    registered_store_workspace(db).is_some()
        || same_store(
            Path::new(db),
            &home_default_store(&store_paths::resolve_workspace(None)),
        )
}

/// The workspace's store under CAIRN_HOME, whatever CAIRN_DB says.
pub(super) fn home_default_store(workspace: &Path) -> PathBuf {
    let resolved = store_paths::resolve_path(workspace);
    store_paths::cairn_home()
        .unwrap_or_default()
        .join(store_paths::store_key(&resolved))
        .join(".kg")
}

/// Whether two store paths name the same file.
pub(super) fn same_store(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| {
        std::fs::canonicalize(path).unwrap_or_else(|_| store_paths::resolve_path(path))
    };
    canonical(a) == canonical(b)
}

pub(super) fn default_db() -> String {
    store_paths::resolve_store(None)
        .db
        .to_string_lossy()
        .into_owned()
}

pub(super) fn refresh_flag(refresh: bool, no_refresh: bool) -> Option<bool> {
    if refresh {
        Some(true)
    } else if no_refresh {
        Some(false)
    } else {
        None
    }
}

pub(super) fn str_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::Null) | None => "None".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(other) => other.to_string(),
    }
}

/// Resolved namespace table for cross-repo matching (env > cairn.json > default).
pub(super) fn namespace_table(workspace: &Path) -> Vec<(String, String)> {
    let env_raw = cairn_query::graph::repo_namespaces_env_raw();
    cairn_query::graph::resolve_namespaces(workspace, env_raw.as_deref())
}

/// Float json rendering (repr keeps shortest round-trip form).
pub(super) fn number_value(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// Refresh drift; returns the stale-graph banner ("" when the graph is current).
pub(super) fn refresh_with_banner(
    conn: &mut Connection,
    db: &str,
    refresh: Option<bool>,
) -> Result<String, String> {
    match refresh_probe(conn, db, refresh)? {
        Some(stale) => Ok(stale.0),
        None => Ok(String::new()),
    }
}
