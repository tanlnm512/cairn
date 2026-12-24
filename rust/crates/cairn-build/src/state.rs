//! Store state every graph writer shares: derived-index staleness flags
//! and the ids a repository is filed under.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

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

/// The repositories one workspace lists, read from disk once.
#[derive(Default)]
pub(crate) struct RepoRoots(Option<Listing>);

#[derive(Default)]
struct Listing {
    /// Folder by scanned and by legacy id.
    folders: HashMap<String, PathBuf>,
    /// Scanned id and folder by canonical folder; None when the workspace or a folder is not
    /// readable.
    places: Option<HashMap<PathBuf, (String, PathBuf)>>,
}

impl Listing {
    fn read(workspace: &str) -> Self {
        let Ok(records) = scanner::discover_repo_records(workspace) else {
            return Self::default();
        };
        let mut folders = HashMap::new();
        let mut places = Some(HashMap::new());
        for record in records {
            if let Some(legacy) = scanner::legacy_repo_id(workspace, &record.repo_id) {
                folders.entry(legacy).or_insert_with(|| record.path.clone());
            }
            let id = folders.entry(record.repo_id.clone());
            id.or_insert_with(|| record.path.clone());
            places = places.zip(record.path.canonicalize().ok()).map(
                |(mut places, canonical): (HashMap<_, _>, _)| {
                    let canonical = cairn_store::paths::strip_verbatim(canonical);
                    places
                        .entry(canonical)
                        .or_insert((record.repo_id, record.path));
                    places
                },
            );
        }
        Self { folders, places }
    }
}

impl RepoRoots {
    fn listing(&mut self, workspace: &str) -> &Listing {
        self.0.get_or_insert_with(|| Listing::read(workspace))
    }

    /// The folder of a stored repository, None for one that the workspace does not list.
    pub(crate) fn root_of(&mut self, workspace: &str, repo: &str) -> Option<PathBuf> {
        self.listing(workspace).folders.get(repo).cloned()
    }

    /// An absolute path's repository and repo-relative path (lexical, /-separated).
    pub(crate) fn place_of(&mut self, workspace: &str, path: &str) -> Option<(String, String)> {
        let places = self.listing(workspace).places.as_ref()?;
        let resolved = scanner::resolve_lenient(Path::new(path));
        let mut folders = resolved.ancestors().skip(1);
        let (repo, folder) = folders.find_map(|folder| places.get(folder))?;
        let path = scanner::normalize_lexical(Path::new(path));
        let inside = path.strip_prefix(scanner::normalize_lexical(folder)).ok()?;
        let inside = inside.to_string_lossy();
        Some((repo.clone(), inside.replace(std::path::MAIN_SEPARATOR, "/")))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workspace_is_read_once_for_all_its_repositories() {
        const REPOS: usize = 100;
        let workspace = tempfile::tempdir().expect("temp dir");
        for n in 0..REPOS {
            let marker = workspace.path().join(format!("repo{n}/.git"));
            std::fs::create_dir_all(marker).expect("repository");
        }
        let path = workspace.path().to_string_lossy();
        let time_of = |asked: usize| {
            (0..3)
                .map(|_| {
                    let mut roots = RepoRoots::default();
                    let started = std::time::Instant::now();
                    for n in 0..asked {
                        let repo = format!("repo{n}");
                        let root = roots.root_of(&path, &repo).expect("a root");
                        assert!(root.ends_with(&repo));
                        let file = root.join("src/a.ts");
                        let place = roots.place_of(&path, &file.to_string_lossy());
                        assert_eq!(place, Some((repo, "src/a.ts".to_string())));
                    }
                    assert_eq!(roots.root_of(&path, "elsewhere"), None);
                    assert_eq!(roots.place_of(&path, "/elsewhere/a.ts"), None);
                    started.elapsed()
                })
                .min()
                .expect("a time")
        };
        let (all, one) = (time_of(REPOS), time_of(1));
        assert!(
            all < one * 10,
            "{all:?} for {REPOS} repositories, {one:?} for one"
        );
    }

    #[test]
    fn drift_is_looked_for_without_a_walk_for_every_stored_file() {
        let workspace = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(workspace.path().join(".git")).expect("repository");
        std::fs::write(
            workspace.path().join("cairn.json"),
            r#"{"include_nested_repos": true}"#,
        )
        .expect("config");
        for n in 0..200 {
            std::fs::create_dir(workspace.path().join(format!("folder{n}"))).expect("folder");
        }
        let path = workspace.path().to_string_lossy();
        let repo = scanner::dir_repo_id(workspace.path());
        let time_with = |stored: usize| {
            let conn = Connection::open_in_memory().expect("store");
            cairn_store::schema::apply_schema(&conn).expect("schema");
            conn.execute(
                "INSERT INTO repos (id, name, path) VALUES (?1, ?1, '.')",
                [&repo],
            )
            .expect("repo");
            for n in 0..stored {
                conn.execute(
                    "INSERT INTO files (id, repo_id, path, language)
                     VALUES (?1, ?2, ?1, 'typescript')",
                    params![format!("gone{n}.ts"), repo],
                )
                .expect("file");
            }
            (0..3)
                .map(|_| {
                    let started = std::time::Instant::now();
                    let changed = crate::incremental::detect_changed(&conn, &path);
                    assert_eq!(changed.len(), stored);
                    started.elapsed()
                })
                .min()
                .expect("a time")
        };
        let (many, one) = (time_with(100), time_with(1));
        assert!(many < one * 10, "{many:?} for 100 files, {one:?} for one");
    }
}
