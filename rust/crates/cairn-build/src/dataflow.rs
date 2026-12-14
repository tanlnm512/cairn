//! Precomputed dataflow index for public/exported symbols.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, params};

pub const CLOSURE_MAX_DEPTH: i64 = 4;
pub const DEFAULT_MAX_SYMBOLS: usize = 2000;
pub const MAX_SYMBOLS_ENV: &str = "CAIRN_DATAFLOW_MAX_SYMBOLS";
const DATAFLOW_STALE_KEY: &str = "dataflow_stale";
const DATAFLOW_TRUNCATED_KEY: &str = "dataflow_truncated";

pub struct DataflowRow {
    pub symbol: String,
    pub repo: String,
    pub within_repo: Vec<String>,
    pub cross_repo: Vec<String>,
    pub updated: f64,
    pub analysis_errors: Vec<String>,
    pub ambiguous: bool,
    pub stale: bool,
    pub truncated: bool,
}

/// True when `closure_state` holds `'1'` for `key`.
pub(crate) fn closure_flag(conn: &Connection, key: &str) -> bool {
    conn.query_row(
        "SELECT value FROM closure_state WHERE key = ?1",
        [key],
        |r| r.get::<_, String>(0),
    )
    .map(|v| v == "1")
    .unwrap_or(false)
}

/// True when the graph changed since the last dataflow index build.
pub fn is_dataflow_stale(conn: &Connection) -> bool {
    closure_flag(conn, DATAFLOW_STALE_KEY)
}

/// True when the last dataflow build was capped below the public symbol count.
pub fn is_dataflow_truncated(conn: &Connection) -> bool {
    closure_flag(conn, DATAFLOW_TRUNCATED_KEY)
}

/// Resolve the explicit, environment, or default symbol cap; non-positive or
/// unparseable values warn and fall back (`resolve_max_symbols`).
pub fn resolve_max_symbols(explicit: Option<i64>) -> usize {
    if let Some(value) = explicit {
        if value <= 0 {
            eprintln!("warning: max_symbols={value} must be positive; using {DEFAULT_MAX_SYMBOLS}");
            return DEFAULT_MAX_SYMBOLS;
        }
        return value as usize;
    }
    let Ok(raw) = std::env::var(MAX_SYMBOLS_ENV) else {
        return DEFAULT_MAX_SYMBOLS;
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return DEFAULT_MAX_SYMBOLS;
    }
    match raw.parse::<i64>() {
        Ok(value) if value > 0 => value as usize,
        Ok(_) => {
            eprintln!(
                "warning: {MAX_SYMBOLS_ENV}='{raw}' must be positive; using {DEFAULT_MAX_SYMBOLS}"
            );
            DEFAULT_MAX_SYMBOLS
        }
        Err(_) => {
            eprintln!(
                "warning: {MAX_SYMBOLS_ENV}='{raw}' is not an integer; using {DEFAULT_MAX_SYMBOLS}"
            );
            DEFAULT_MAX_SYMBOLS
        }
    }
}

fn row_is_public(name: &str, modifiers: &str, language: &str) -> bool {
    if matches!(language, "java" | "kotlin") && !modifiers.contains("public") {
        return false;
    }
    if language == "python" && name.starts_with('_') {
        return false;
    }
    true
}

/// Every public callable/type with its repository, deduped per (name, repo).
fn public_symbols(conn: &Connection) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.name, s.modifiers, r.name AS repo, r.language \
             FROM symbols s \
             JOIN files f ON s.file_id = f.id \
             JOIN repos r ON f.repo_id = r.id \
             WHERE s.kind IN ('function', 'method', 'class', 'interface', 'enum') \
             ORDER BY s.name, r.name",
        )
        .map_err(|e| e.to_string())?;
    let mapped = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut distinct: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for row in mapped {
        let (name, modifiers, repo, language) = row.map_err(|e| e.to_string())?;
        if !row_is_public(&name, &modifiers, &language) {
            continue;
        }
        if seen.insert((name.clone(), repo.clone())) {
            distinct.push((name, repo));
        }
    }
    Ok(distinct)
}

/// The graph reads a dataflow row is computed from.
pub trait ImpactSource {
    /// (symbol, repo) of every transitive caller of `name`.
    fn callers(&self, conn: &Connection, name: &str) -> Result<Vec<(String, String)>, String>;
    /// Repos that depend on `repo`.
    fn dependents(
        &self,
        conn: &Connection,
        workspace: &Path,
        repo: &str,
    ) -> Result<Vec<String>, String>;
}

struct DataflowPayload {
    within: Vec<String>,
    cross: Vec<String>,
    errors: Vec<String>,
}

fn compute_dataflow_row(
    conn: &Connection,
    workspace: &Path,
    name: &str,
    repo: &str,
    cross_cache: &mut std::collections::HashMap<String, Vec<String>>,
    source: &dyn ImpactSource,
) -> DataflowPayload {
    let mut errors: Vec<String> = Vec::new();
    let mut within: Vec<String> = Vec::new();
    match source.callers(conn, name) {
        Ok(callers) => {
            let names: BTreeSet<String> = callers
                .into_iter()
                .filter(|(symbol, caller_repo)| symbol != name && caller_repo == repo)
                .map(|(symbol, _)| symbol)
                .collect();
            within = names.into_iter().collect();
        }
        Err(e) => {
            errors.push(format!("impact_analysis: {e}"));
        }
    }
    let cross = if let Some(cached) = cross_cache.get(repo) {
        cached.clone()
    } else {
        let mut cross = Vec::new();
        match source.dependents(conn, workspace, repo) {
            Ok(dependents) => cross = dependents,
            Err(e) => errors.push(format!("cross_repo_deps: {e}")),
        }
        cross_cache.insert(repo.to_string(), cross.clone());
        cross
    };
    DataflowPayload {
        within,
        cross,
        errors,
    }
}

fn now_epoch() -> f64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn insert_row(
    stmt: &mut rusqlite::Statement<'_>,
    name: &str,
    repo: &str,
    payload: &DataflowPayload,
    now: f64,
) -> Result<(), String> {
    stmt.execute(params![
        name,
        repo,
        serde_json::to_string(&payload.within).unwrap_or_else(|_| "[]".into()),
        serde_json::to_string(&payload.cross).unwrap_or_else(|_| "[]".into()),
        serde_json::to_string(&payload.errors).unwrap_or_else(|_| "[]".into()),
        now,
    ])
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Build bounded dataflow rows for public symbols and return the count.
pub fn build_dataflow_index(
    conn: &mut Connection,
    workspace: &str,
    max_symbols: Option<i64>,
    source: &dyn ImpactSource,
) -> Result<usize, String> {
    let max_symbols = resolve_max_symbols(max_symbols);
    let workspace = Path::new(workspace)
        .canonicalize()
        .unwrap_or_else(|_| std::path::PathBuf::from(workspace));
    let mut symbols = public_symbols(conn)?;
    let truncated = symbols.len() > max_symbols;
    if truncated {
        eprintln!(
            "warning: dataflow index is partial -- {} public symbols found, capping at {}. \
             Set {MAX_SYMBOLS_ENV} (or --max-symbols on `cairn dataflow build`) above {} \
             for full coverage.",
            symbols.len(),
            max_symbols,
            symbols.len(),
        );
        symbols.truncate(max_symbols);
    }

    let mut cross_cache: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut computed: Vec<(String, String, DataflowPayload)> = Vec::with_capacity(symbols.len());
    for (name, repo) in symbols {
        let payload =
            compute_dataflow_row(conn, &workspace, &name, &repo, &mut cross_cache, source);
        computed.push((name, repo, payload));
    }

    let now = now_epoch();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM dataflow", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO dataflow \
                 (symbol, repo, within_repo, cross_repo, analysis_errors, updated) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|e| e.to_string())?;
        for (name, repo, payload) in &computed {
            insert_row(&mut stmt, name, repo, payload, now)?;
        }
    }
    crate::state::set_closure_flag(&tx, DATAFLOW_STALE_KEY, "0")?;
    crate::state::set_closure_flag(
        &tx,
        DATAFLOW_TRUNCATED_KEY,
        if truncated { "1" } else { "0" },
    )?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(computed.len())
}

/// One symbol's precomputed dataflow row or None.
pub fn get_dataflow(conn: &Connection, symbol: &str) -> Result<Option<DataflowRow>, String> {
    let mut stmt = conn
        .prepare("SELECT repo, within_repo, cross_repo, analysis_errors, updated FROM dataflow WHERE symbol = ?1 ORDER BY repo")
        .map_err(|e| e.to_string())?;
    let mapped = stmt
        .query_map(params![symbol], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
            ))
        })
        .map_err(|e| e.to_string())?;
    let rows: Vec<_> = mapped
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let parse = |raw: &Option<String>| -> Vec<String> {
        raw.as_deref()
            .and_then(|body| serde_json::from_str(body).ok())
            .unwrap_or_default()
    };
    Ok(Some(DataflowRow {
        symbol: symbol.to_string(),
        repo: first.0.clone(),
        within_repo: parse(&first.1),
        cross_repo: parse(&first.2),
        updated: first.4,
        analysis_errors: parse(&first.3),
        ambiguous: rows.len() > 1,
        stale: is_dataflow_stale(conn),
        truncated: is_dataflow_truncated(conn),
    }))
}

/// Whether a bare symbol name exists in the graph (the lookup miss hint).
pub fn symbol_exists(conn: &Connection, symbol: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM symbols WHERE name = ?1 LIMIT 1",
        params![symbol],
        |_| Ok(()),
    )
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Direct callers read from the edges table; no repo depends on another.
    struct DirectCallers;

    impl ImpactSource for DirectCallers {
        fn callers(&self, conn: &Connection, name: &str) -> Result<Vec<(String, String)>, String> {
            let mut stmt = conn
                .prepare(
                    "SELECT s.name, f.repo_id FROM edges e \
                     JOIN symbols t ON t.id = e.target_id \
                     JOIN symbols s ON s.id = e.source_id \
                     JOIN files f ON f.id = s.file_id WHERE t.name = ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
        }

        fn dependents(&self, _: &Connection, _: &Path, _: &str) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
    }

    fn test_store() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        conn
    }

    fn seed_repo_and_file(conn: &Connection, repo: &str, file_id: &str, path: &str) {
        conn.execute(
            "INSERT OR IGNORE INTO repos (id, name, path, language) VALUES (?1, ?1, ?1, 'python')",
            [repo],
        )
        .expect("repo");
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language, hash) VALUES (?1, ?2, ?3, 'python', 'h')",
            params![file_id, repo, path],
        )
        .expect("file");
    }

    fn seed_symbol(conn: &Connection, id: &str, file_id: &str, name: &str) {
        conn.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES (?1, ?2, ?3, ?3, 'function', 1, 2)",
            params![id, file_id, name],
        )
        .expect("symbol");
    }

    fn seed_call(conn: &Connection, id: &str, source_id: &str, target_id: &str, target_name: &str) {
        conn.execute(
            "INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution) \
             VALUES (?1, ?2, ?3, ?4, 'calls', 'exact')",
            params![id, source_id, target_id, target_name],
        )
        .expect("edge");
    }

    #[test]
    fn resolve_max_symbols_rejects_non_positive_explicit_values() {
        assert_eq!(resolve_max_symbols(None), DEFAULT_MAX_SYMBOLS);
        assert_eq!(resolve_max_symbols(Some(7)), 7);
        assert_eq!(resolve_max_symbols(Some(0)), DEFAULT_MAX_SYMBOLS);
        assert_eq!(resolve_max_symbols(Some(-1)), DEFAULT_MAX_SYMBOLS);
    }

    #[test]
    fn build_clears_stale_flag_and_lookup_reports_staleness() {
        let mut conn = test_store();
        seed_repo_and_file(&conn, "repo_a", "f1", "a.py");
        seed_symbol(&conn, "s1", "f1", "alpha");
        seed_symbol(&conn, "s2", "f1", "beta");
        seed_call(&conn, "e1", "s2", "s1", "alpha");

        assert_eq!(
            build_dataflow_index(&mut conn, ".", None, &DirectCallers).unwrap(),
            2
        );
        assert!(!is_dataflow_stale(&conn));
        let row = get_dataflow(&conn, "alpha").unwrap().expect("alpha row");
        assert!(!row.stale);
        assert!(!row.truncated);
        assert_eq!(row.within_repo, vec!["beta".to_string()]);

        crate::state::mark_derived_stale(&conn);
        assert!(is_dataflow_stale(&conn));
        let stale_row = get_dataflow(&conn, "alpha").unwrap().expect("alpha row");
        assert!(stale_row.stale);

        assert_eq!(
            build_dataflow_index(&mut conn, ".", None, &DirectCallers).unwrap(),
            2
        );
        assert!(!is_dataflow_stale(&conn));
        let refreshed = get_dataflow(&conn, "alpha").unwrap().expect("alpha row");
        assert!(!refreshed.stale);
    }

    #[test]
    fn capped_build_drops_beyond_cap_and_orphaned_repo_rows() {
        let mut conn = test_store();
        seed_repo_and_file(&conn, "repo_a", "fa", "a.py");
        seed_repo_and_file(&conn, "repo_b", "fb", "b.py");
        seed_symbol(&conn, "sa1", "fa", "alpha");
        seed_symbol(&conn, "sa2", "fa", "shared");
        seed_symbol(&conn, "sb1", "fb", "shared");
        seed_symbol(&conn, "sb2", "fb", "zeta");

        assert_eq!(
            build_dataflow_index(&mut conn, ".", Some(10), &DirectCallers).unwrap(),
            4
        );
        assert!(!is_dataflow_truncated(&conn));
        let before = get_dataflow(&conn, "shared").unwrap().expect("shared row");
        assert!(before.ambiguous);
        assert_eq!(before.repo, "repo_a");

        // Remove shared from repo_a while keeping it in repo_b, then run a capped build.
        conn.execute("DELETE FROM symbols WHERE id = 'sa2'", [])
            .unwrap();
        crate::state::mark_derived_stale(&conn);

        assert_eq!(
            build_dataflow_index(&mut conn, ".", Some(2), &DirectCallers).unwrap(),
            2
        );
        assert!(is_dataflow_truncated(&conn));
        assert!(!is_dataflow_stale(&conn));
        assert!(
            get_dataflow(&conn, "zeta").unwrap().is_none(),
            "rows beyond the cap must be deleted"
        );
        let shared = get_dataflow(&conn, "shared").unwrap().expect("shared row");
        assert_eq!(shared.repo, "repo_b");
        assert!(
            !shared.ambiguous,
            "orphaned (symbol, repo) row must be purged"
        );
        assert!(shared.truncated);
        assert!(!shared.stale);

        // Full uncapped build restores coverage and clears the truncated flag.
        assert_eq!(
            build_dataflow_index(&mut conn, ".", Some(10), &DirectCallers).unwrap(),
            3
        );
        assert!(!is_dataflow_truncated(&conn));
        let zeta = get_dataflow(&conn, "zeta").unwrap().expect("zeta row");
        assert!(!zeta.truncated);
    }

    #[test]
    fn failed_build_preserves_prior_rows_and_computes_before_delete() {
        let mut conn = test_store();
        seed_repo_and_file(&conn, "repo_a", "f1", "a.py");
        seed_symbol(&conn, "s1", "f1", "alpha");
        seed_symbol(&conn, "s2", "f1", "beta");
        seed_call(&conn, "e1", "s2", "s1", "alpha");

        assert_eq!(
            build_dataflow_index(&mut conn, ".", None, &DirectCallers).unwrap(),
            2
        );
        crate::state::mark_derived_stale(&conn);

        // Abort mid-insert: DELETE FROM dataflow must roll back with the failed tx.
        conn.execute_batch(
            "CREATE TRIGGER refuse_beta BEFORE INSERT ON dataflow \
             WHEN NEW.symbol = 'beta' \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
        let err = build_dataflow_index(&mut conn, ".", None, &DirectCallers)
            .expect_err("mid-insert abort must fail build");
        assert!(err.contains("refused"), "{err}");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM dataflow", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2, "prior rows must survive a failed rebuild");
        assert!(
            is_dataflow_stale(&conn),
            "stale flag must stay set when rebuild rolls back"
        );
        conn.execute("DROP TRIGGER refuse_beta", []).unwrap();

        // Wipe edges on DELETE FROM dataflow: payloads computed beforehand still see the edge.
        conn.execute_batch(
            "CREATE TRIGGER wipe_edges_on_delete BEFORE DELETE ON dataflow \
             BEGIN DELETE FROM edges; END;",
        )
        .unwrap();
        assert_eq!(
            build_dataflow_index(&mut conn, ".", None, &DirectCallers).unwrap(),
            2
        );
        let row = get_dataflow(&conn, "alpha").unwrap().expect("alpha row");
        assert_eq!(
            row.within_repo,
            vec!["beta".to_string()],
            "impact payloads must be computed before the write transaction deletes rows"
        );
    }
}
