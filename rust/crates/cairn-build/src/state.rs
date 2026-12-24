//! Store state every graph writer shares: derived-index staleness flags
//! and the ids a repository is filed under.

use std::collections::HashMap;
use std::path::PathBuf;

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

/// Delete all of the `closure_state` rows with these keys or none, when the table exists.
pub(crate) fn clear_closure_flags<'k>(
    conn: &mut Connection,
    keys: impl IntoIterator<Item = &'k String>,
) -> rusqlite::Result<()> {
    if !conn.table_exists(None, "closure_state")? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    for key in keys {
        tx.prepare_cached("DELETE FROM closure_state WHERE key = ?")?
            .execute([key])?;
    }
    tx.commit()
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

/// The folders of stored repositories, None for one that the workspace does not list.
#[derive(Default)]
pub(crate) struct RepoRoots(HashMap<String, Option<PathBuf>>);

impl RepoRoots {
    pub(crate) fn root_of(&mut self, workspace: &str, repo: &str) -> Option<PathBuf> {
        self.0
            .entry(repo.to_string())
            .or_insert_with(|| {
                let records = scanner::discover_repo_records(workspace).ok()?;
                let listed = records.into_iter().find(|record| {
                    record.repo_id == repo
                        || scanner::legacy_repo_id(workspace, &record.repo_id).as_deref()
                            == Some(repo)
                });
                listed.map(|record| record.path)
            })
            .clone()
    }

    /// Where a stored file is or was, None when the workspace has another file there or none.
    pub(crate) fn path_of(&mut self, workspace: &str, repo: &str, path: &str) -> Option<PathBuf> {
        if let Some(root) = self.root_of(workspace, repo) {
            return Some(root.join(path));
        }
        // A file of a nested repository that is no longer listed is found once it is gone.
        repo.match_indices('/').find_map(|(end, _)| {
            let root = self.root_of(workspace, &repo[..end])?;
            Some(root.join(&repo[end + 1..]).join(path)).filter(|path| !path.exists())
        })
    }
}
