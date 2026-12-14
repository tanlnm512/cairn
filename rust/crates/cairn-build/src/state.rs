//! Store state every graph writer shares: derived-index staleness flags
//! and the ids a repository is filed under.

use rusqlite::{Connection, params};

use crate::scanner;

/// Upsert a `closure_state` flag when the table exists.
pub(crate) fn set_closure_flag(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'closure_state')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if has_table {
        conn.execute(
            "INSERT INTO closure_state (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Flag the closure stale after structural edges changed under it; a store
/// without a closure table keeps none.
pub(crate) fn mark_closure_stale(conn: &Connection) {
    let _ = set_closure_flag(conn, "stale", "1");
}

/// Mark the dataflow index stale after symbols changed.
pub(crate) fn mark_derived_stale(conn: &Connection) {
    let holds_rows: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM dataflow)", [], |r| r.get(0))
        .unwrap_or(false);
    if holds_rows {
        let _ = set_closure_flag(conn, "dataflow_stale", "1");
    }
}

/// The ids the store files `repo` under, its scanned id first; a repository
/// the store does not hold yet is filed under its scanned id alone.
pub(crate) fn stored_repo_ids(conn: &Connection, workspace: &str, repo: &str) -> Vec<String> {
    let mut ids: Vec<String> = std::iter::once(repo.to_string())
        .chain(scanner::legacy_repo_id(workspace, repo))
        .filter(|id| filed_under(conn, id))
        .collect();
    if ids.is_empty() {
        ids.push(repo.to_string());
    }
    ids
}

/// Whether the files table holds a row under `repo`.
fn filed_under(conn: &Connection, repo: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM files WHERE repo_id = ? LIMIT 1",
        [repo],
        |_| Ok(()),
    )
    .is_ok()
}
