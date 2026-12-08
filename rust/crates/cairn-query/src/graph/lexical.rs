//! FTS5 seed search with the LIKE fallback and merge.

use std::collections::HashSet;

use rusqlite::Connection;

use super::{SymbolRow, escape_like};

pub use crate::tools_search::{is_fts_prefix_pattern, pattern_to_fts};

fn select_tail(kind: Option<&str>) -> &'static str {
    if kind.is_some() {
        " AND s.kind = ?"
    } else {
        ""
    }
}

fn fts_rows(
    conn: &Connection,
    fts_query: &str,
    kind: Option<&str>,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let sql = format!(
        "SELECT s.id, s.name, s.kind, s.qualified_name, s.line_start, s.line_end, \
         f.path AS file_path, f.repo_id AS repo, bm25(symbols_fts) AS rank \
         FROM symbols_fts \
         JOIN symbols s ON s.rowid = symbols_fts.rowid \
         JOIN files f ON s.file_id = f.id \
         WHERE symbols_fts MATCH ?{} ORDER BY rank LIMIT ?",
        select_tail(kind)
    );
    let mut stmt = conn.prepare(&sql)?;
    let map = |row: &rusqlite::Row<'_>| {
        Ok(SymbolRow {
            id: row.get(0)?,
            name: row.get(1)?,
            kind: row.get(2)?,
            qualified_name: row.get(3)?,
            line_start: row.get(4)?,
            line_end: row.get(5)?,
            file_path: row.get(6)?,
            repo: row.get(7)?,
        })
    };
    let rows = match kind {
        Some(k) => stmt.query_map(rusqlite::params![fts_query, k, limit], map)?,
        None => stmt.query_map(rusqlite::params![fts_query, limit], map)?,
    };
    rows.collect()
}

fn like_rows(
    conn: &Connection,
    pattern: &str,
    kind: Option<&str>,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let escaped: Vec<String> = pattern.split('*').map(escape_like).collect();
    let mut sql_pattern = escaped.join("%");
    if !pattern.contains('*') {
        sql_pattern = format!("%{sql_pattern}%");
    }
    let sql = format!(
        "SELECT s.id, s.name, s.kind, s.qualified_name, s.line_start, s.line_end, \
         f.path AS file_path, f.repo_id AS repo \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name LIKE ? ESCAPE '\\'{} ORDER BY s.name LIMIT ?",
        select_tail(kind)
    );
    let mut stmt = conn.prepare(&sql)?;
    let map = |row: &rusqlite::Row<'_>| {
        Ok(SymbolRow {
            id: row.get(0)?,
            name: row.get(1)?,
            kind: row.get(2)?,
            qualified_name: row.get(3)?,
            line_start: row.get(4)?,
            line_end: row.get(5)?,
            file_path: row.get(6)?,
            repo: row.get(7)?,
        })
    };
    let rows = match kind {
        Some(k) => stmt.query_map(rusqlite::params![sql_pattern, k, limit], map)?,
        None => stmt.query_map(rusqlite::params![sql_pattern, limit], map)?,
    };
    rows.collect()
}

/// Search symbols by name/docstring, bm25-ranked, with the LIKE fallback
/// and the non-prefix LIKE merge.
pub fn lexical_search_symbols(
    conn: &Connection,
    pattern: &str,
    kind: Option<&str>,
    limit: i64,
) -> Vec<SymbolRow> {
    let Some(fts_query) = pattern_to_fts(pattern) else {
        return like_rows(conn, pattern, kind, limit).unwrap_or_default();
    };
    let mut rows = match fts_rows(conn, &fts_query, kind, limit) {
        Ok(rows) => rows,
        // FTS unavailable or malformed query: degrade to the unranked LIKE scan.
        Err(_) => return like_rows(conn, pattern, kind, limit).unwrap_or_default(),
    };
    if !is_fts_prefix_pattern(pattern) && (rows.len() as i64) < limit {
        let mut seen: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
        if let Ok(extra) = like_rows(conn, pattern, kind, limit) {
            for r in extra {
                let id = r.id.clone();
                if seen.insert(id) {
                    rows.push(r);
                    if rows.len() as i64 >= limit {
                        break;
                    }
                }
            }
        }
    }
    rows
}
