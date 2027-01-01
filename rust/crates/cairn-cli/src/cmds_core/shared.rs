//! Shared helpers: formatting, store access, CLI metrics state.

use crate::display;
use crate::link_update::{self, Event};
use crate::store_paths::{self, registered_store_workspace};
use crate::targz::{AtomicOpts, Mode};
use crate::ui;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub(super) use crate::store_paths::conn_store_workspace;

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

/// Usage error: exit code 2 with an `error:` line.
pub fn usage_error(message: &str) -> ExitCode {
    ui::error(message);
    remember_error(message);
    ExitCode::from(2)
}

/// Command error: exit code 1 with an `error:` line.
pub fn command_error(message: &str) -> ExitCode {
    ui::error(message);
    remember_error(message);
    ExitCode::FAILURE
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
            format!("no graph DB at {db} — run `cairn index` first")
        }
        e => format!("cannot open {db}: {e}"),
    })
}

/// `open_read_aware`, turning its error into the printed command error.
pub(super) fn read_or_exit(db: &str) -> Result<Connection, ExitCode> {
    open_read_aware(db).map_err(|message| command_error(&message))
}

/// Drift still present after a probe: repair disabled, gated, failed, or lock contention.
struct StaleDrift {
    /// The line of a machine-read report.
    banner: String,
    /// The line of a text report.
    text_banner: String,
    warning: String,
}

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
    let lock = match cairn_store::swap::build_lock(Path::new(db)) {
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
    let result = cairn_build::incremental::reindex_paths(&mut conn, &workspace, &drifted);
    if !result.fatal.is_empty() {
        return Err(result.fatal.join("; "));
    }
    let repaired = result.reindexed + result.deleted;
    let stale =
        if result.errors.is_empty() && repaired + result.skipped_excluded.len() == drifted.len() {
            cairn_build::incremental::mark_probe(Path::new(db));
            None
        } else if result.errors.is_empty() {
            Some(refresh_incomplete(repaired, drifted.len()))
        } else {
            Some(refresh_failed(&result.errors.join("; ")))
        };
    drop(conn);
    drop(lock);
    if repaired > 0 {
        link_update::after(
            Event::CodeChanged,
            Path::new(db),
            &refreshed_knowledge(db),
            Path::new(&workspace),
        );
    }
    Ok(stale)
}

// A refresh gets the store's path, not the `--db` option.
fn refreshed_knowledge(db: &str) -> PathBuf {
    let resolved_store = store_paths::resolve_store(None).db;
    let explicit = (!same_store(Path::new(db), &resolved_store)).then_some(db);
    crate::cmds_knowledge::knowledge_default_for(explicit)
}

/// The banner of a probe that found drift or could not run.
fn drift_banner(drifted: Result<Vec<String>, String>) -> Option<StaleDrift> {
    match drifted {
        Ok(drifted) => stale_banner(&sorted_drift(drifted)),
        Err(e) => Some(refresh_failed(&e)),
    }
}

fn refresh_failed(error: &str) -> StaleDrift {
    StaleDrift {
        banner: format!("Stale graph: refresh failed: {error}"),
        text_banner: format!("Stale graph: refresh failed: {error}"),
        warning: format!("stale graph: {error}"),
    }
}

fn refresh_incomplete(repaired: usize, total: usize) -> StaleDrift {
    let files = ui::plural(total, "file", "files");
    StaleDrift {
        warning: format!("stale graph: refresh incomplete: {repaired}/{total} {files}"),
        text_banner: format!("Stale graph: refresh incomplete: {repaired}/{total} {files}"),
        ..refresh_failed(&format!("refresh incomplete: {repaired}/{total} file(s)"))
    }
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
    let listed = |shown: fn(&String) -> String| {
        let mut line = drifted
            .iter()
            .take(3)
            .map(shown)
            .collect::<Vec<_>>()
            .join(", ");
        if drifted.len() > 3 {
            line.push_str(&format!(", +{} more", drifted.len() - 3));
        }
        line
    };
    let line = listed(String::clone);
    let total = drifted.len();
    let files = ui::plural(total, "file", "files");
    Some(StaleDrift {
        banner: format!("Stale graph: {total} file(s) not refreshed: {line}"),
        text_banner: format!("Stale graph: {total} {files} not refreshed: {line}"),
        warning: format!(
            "stale graph: {total} {files} behind: {}",
            listed(|path| ui::whole(path))
        ),
    })
}

/// Probe indexed files and repair drift before a read.
pub(super) fn refresh_conn(
    conn: &mut Connection,
    db: &str,
    repair: Option<bool>,
) -> Result<(), String> {
    match refresh_probe(conn, db, repair)? {
        Some(stale) => {
            ui::warning(&stale.warning);
            Ok(())
        }
        None => Ok(()),
    }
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

/// Resolved namespace table for cross-repo matching (env > cairn.json > default).
pub(super) fn namespace_table(workspace: &Path) -> Vec<(String, String)> {
    let env_raw = cairn_query::graph::repo_namespaces_env_raw();
    cairn_query::graph::resolve_namespaces(workspace, env_raw.as_deref())
}

/// Refresh drift; returns the stale-graph banner ("" when the graph is current).
pub(super) fn refresh_with_banner(
    conn: &mut Connection,
    db: &str,
    refresh: Option<bool>,
    as_text: bool,
) -> Result<String, String> {
    match refresh_probe(conn, db, refresh)? {
        Some(stale) if as_text => Ok(stale.text_banner),
        Some(stale) => Ok(stale.banner),
        None => Ok(String::new()),
    }
}
