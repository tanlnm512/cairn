//! Graph query core: definitions, edges, impact, trace, symbol paths, viz scopes.

use rusqlite::Connection;

mod cross_repo;
pub(crate) mod impact;
pub mod inferred;
pub mod inferred_impact;
mod lexical;
mod symbol_path;
#[cfg(test)]
mod tests;
mod trace;
mod viz;

pub use cross_repo::{RepoDep, cross_repo_deps, repo_namespaces_env_raw, resolve_namespaces};
pub use impact::{
    CALLERS_LIMIT, CLOSURE_MAX_DEPTH, ImpactEntry, ImpactResult, closure_ready_for,
    impact_analysis, impact_analysis_seeded,
};
pub use lexical::{is_fts_prefix_pattern, lexical_search_symbols, pattern_to_fts};
pub use symbol_path::{
    PATTERN_CAP, PathHop, SymbolPath, find_symbol_paths, find_symbol_paths_limited,
    resolve_pattern_symbols, resolve_pattern_symbols_capped,
};
pub use trace::{CALLEES_LIMIT, FlowNode, trace_flow, trace_flow_opts};
pub use viz::{
    Graph, get_deps_graph, get_impact_graph, get_module_graph, get_repo_graph, get_symbol_graph,
    get_symbol_neighbors, get_symbol_overview, to_dot, to_html, to_json, to_mermaid, viz_embed,
};

pub use cairn_store::schema::STRUCTURAL_EDGE_KINDS;

/// Resolver tiers that pin an `exact` edge on name uniqueness alone.
const NAME_ONLY_BASES: [&str; 2] = ["same_repo", "global"];

/// Which edges a caller lookup trusts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    /// Every edge pinned to a target.
    Precise,
    /// Precise plus unresolved edges matching by name.
    Fuzzy,
    /// Precise minus the edges pinned on name uniqueness alone.
    Strict,
}

impl From<bool> for Precision {
    fn from(fuzzy: bool) -> Self {
        if fuzzy { Self::Fuzzy } else { Self::Precise }
    }
}

/// True when every resolver-pinned exact edge records its tier, which
/// `Precision::Strict` filters on; an incremental update after the migration
/// backfills only the edges it re-resolves.
pub fn strict_ready(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM edges WHERE resolution = 'exact' \
         AND resolution_basis IS NULL AND kind NOT IN ('contains', 'imports') \
         AND COALESCE(source, '') != 'scip')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// One symbol row joined with its file.
#[derive(Clone, Debug)]
pub struct SymbolRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub qualified_name: Option<String>,
    pub line_start: Option<i64>,
    pub line_end: Option<i64>,
    pub file_path: String,
    pub repo: String,
}

const SYMBOL_SELECT: &str = "SELECT s.id, s.name, s.kind, s.qualified_name, \
     s.line_start, s.line_end, f.path AS file_path, f.repo_id AS repo \
     FROM symbols s JOIN files f ON s.file_id = f.id";

fn row_symbol(row: &rusqlite::Row<'_>) -> rusqlite::Result<SymbolRow> {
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
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Exact name, then qualified name, then substring — ordered by best match.
pub fn find_definition(
    conn: &Connection,
    name: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let sql = format!("{SYMBOL_SELECT} WHERE s.name = ? ORDER BY s.kind LIMIT ?");
    let exact: Vec<SymbolRow> = conn
        .prepare(&sql)?
        .query_map(rusqlite::params![name, limit], row_symbol)?
        .collect::<Result<_, _>>()?;
    if !exact.is_empty() {
        return Ok(exact);
    }
    let sql = format!("{SYMBOL_SELECT} WHERE s.qualified_name = ? LIMIT ?");
    let qual: Vec<SymbolRow> = conn
        .prepare(&sql)?
        .query_map(rusqlite::params![name, limit], row_symbol)?
        .collect::<Result<_, _>>()?;
    if !qual.is_empty() {
        return Ok(qual);
    }
    let pattern = format!("%{}%", escape_like(name));
    let sql = format!("{SYMBOL_SELECT} WHERE s.name LIKE ? ESCAPE '\\' ORDER BY s.kind LIMIT ?");
    conn.prepare(&sql)?
        .query_map(rusqlite::params![pattern, limit], row_symbol)?
        .collect::<Result<_, _>>()
}

/// Find a symbol by its database ID; at most one row.
pub fn find_definition_by_id(conn: &Connection, sym_id: &str) -> Option<SymbolRow> {
    let sql = format!("{SYMBOL_SELECT} WHERE s.id = ? LIMIT 1");
    conn.prepare(&sql)
        .ok()?
        .query_row(rusqlite::params![sym_id], row_symbol)
        .ok()
}

/// One caller edge row.
#[derive(Clone, Debug)]
pub struct CallerRow {
    pub edge_line: Option<i64>,
    pub edge_kind: String,
    pub caller_name: String,
    pub caller_kind: String,
    pub caller_id: String,
    pub file_path: String,
    pub repo: String,
    pub resolution: Option<String>,
}

/// One callee edge row; `resolved` carries the target id (NULL = unresolved).
#[derive(Clone, Debug)]
pub struct CalleeRow {
    pub edge_line: Option<i64>,
    pub edge_kind: String,
    pub callee_name: Option<String>,
    pub callee_kind: String,
    pub resolved: Option<String>,
    pub resolution: Option<String>,
    pub file_path: String,
    pub repo: String,
}

/// Symbols an edge query selects: one id, a slice of ids (none if empty), or a name.
pub(crate) enum SymbolSet<'a> {
    Id(&'a str),
    Ids(&'a [String]),
    Named(&'a str),
}

impl SymbolSet<'_> {
    /// The `{column}` predicate for the set, pushing its bind values onto `params`.
    fn clause(&self, column: &str, params: &mut Vec<String>) -> String {
        match self {
            Self::Id(id) => {
                params.push((*id).to_string());
                format!("{column} = ?")
            }
            Self::Ids([]) => "0".to_string(),
            Self::Ids(ids) => {
                params.extend(ids.iter().cloned());
                format!("{column} IN ({})", vec!["?"; ids.len()].join(","))
            }
            Self::Named(name) => {
                params.push((*name).to_string());
                format!("{column} IN (SELECT id FROM symbols WHERE name = ?)")
            }
        }
    }
}

/// Edges of `kinds` (any kind when empty) whose target is in `target` and, when `fuzzy_name`
/// is set, also edges whose `target_name` equals it; `strict` drops name-only exact edges.
/// Reads `edges."column"` into the paired option only when `include_column` is set.
pub(crate) fn caller_edges(
    conn: &Connection,
    target: SymbolSet<'_>,
    fuzzy_name: Option<&str>,
    kinds: &[&str],
    limit: i64,
    include_column: bool,
    strict: bool,
) -> Result<Vec<(CallerRow, Option<i64>)>, rusqlite::Error> {
    let trust_clause = if strict {
        format!(
            " AND COALESCE(e.resolution_basis, '') NOT IN ('{}')",
            NAME_ONLY_BASES.join("','")
        )
    } else {
        String::new()
    };
    let mut params: Vec<String> = Vec::new();
    let target_clause = match fuzzy_name {
        Some(name) => {
            params.push(name.to_string());
            format!(
                "(e.target_name = ? OR {})",
                target.clause("e.target_id", &mut params)
            )
        }
        None => target.clause("e.target_id", &mut params),
    };
    let col = if include_column {
        "e.\"column\""
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT e.line AS edge_line, {col} AS edge_column, e.kind AS edge_kind, \
         s.name AS caller_name, s.kind AS caller_kind, s.id AS caller_id, \
         f.path AS file_path, f.repo_id AS repo, e.resolution AS resolution \
         FROM edges e \
         JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         WHERE {target_clause}{}{trust_clause} \
         ORDER BY f.repo_id, f.path, e.line, s.name \
         LIMIT ?",
        kind_clause(kinds)
    );
    let mut refs: Vec<&dyn rusqlite::ToSql> =
        params.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
    refs.extend(kinds.iter().map(|k| k as &dyn rusqlite::ToSql));
    refs.push(&limit);
    conn.prepare(&sql)?
        .query_map(refs.as_slice(), |row| {
            Ok((
                CallerRow {
                    edge_line: row.get(0)?,
                    edge_kind: row.get(2)?,
                    caller_name: row.get(3)?,
                    caller_kind: row.get(4)?,
                    caller_id: row.get(5)?,
                    file_path: row.get(6)?,
                    repo: row.get(7)?,
                    resolution: row.get(8)?,
                },
                row.get(1)?,
            ))
        })?
        .collect()
}

/// Edges of `kinds` (any kind when empty) whose source is in `source`; precise
/// edges keep a resolved target only, fuzzy edges keep every target.
/// Reads `edges."column"` into the paired option only when `include_column` is set.
pub(crate) fn callee_edges(
    conn: &Connection,
    source: SymbolSet<'_>,
    fuzzy: bool,
    kinds: &[&str],
    limit: i64,
    include_column: bool,
) -> Result<Vec<(CalleeRow, Option<i64>)>, rusqlite::Error> {
    let mut params: Vec<String> = Vec::new();
    let source_clause = source.clause("s.id", &mut params);
    let target_clause = if fuzzy {
        ""
    } else {
        " AND e.target_id IS NOT NULL"
    };
    let col = if include_column {
        "e.\"column\""
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT e.line AS edge_line, {col} AS edge_column, e.kind AS edge_kind, \
         COALESCE(t.name, e.target_name) AS callee_name, \
         COALESCE(t.kind, 'unknown') AS callee_kind, \
         e.target_id AS resolved, e.resolution AS resolution, \
         f.path AS file_path, f.repo_id AS repo \
         FROM edges e \
         JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         LEFT JOIN symbols t ON e.target_id = t.id \
         WHERE {source_clause}{target_clause}{} \
         ORDER BY f.repo_id, f.path, e.line, COALESCE(t.name, e.target_name) \
         LIMIT ?",
        kind_clause(kinds)
    );
    let mut refs: Vec<&dyn rusqlite::ToSql> =
        params.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
    refs.extend(kinds.iter().map(|k| k as &dyn rusqlite::ToSql));
    refs.push(&limit);
    conn.prepare(&sql)?
        .query_map(refs.as_slice(), |row| {
            Ok((
                CalleeRow {
                    edge_line: row.get(0)?,
                    edge_kind: row.get(2)?,
                    callee_name: row.get(3)?,
                    callee_kind: row.get(4)?,
                    resolved: row.get(5)?,
                    resolution: row.get(6)?,
                    file_path: row.get(7)?,
                    repo: row.get(8)?,
                },
                row.get(1)?,
            ))
        })?
        .collect()
}

/// ` AND e.kind IN (...)` for a non-empty kind list; empty matches every kind.
fn kind_clause(kinds: &[&str]) -> String {
    if kinds.is_empty() {
        String::new()
    } else {
        format!(" AND e.kind IN ({})", vec!["?"; kinds.len()].join(","))
    }
}

/// Edges of any kind whose target is a symbol named `name` (precise by id, fuzzy by name).
pub fn get_callers(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    symbol_id: Option<&str>,
) -> Result<Vec<CallerRow>, rusqlite::Error> {
    get_callers_kinds(conn, name, fuzzy, limit, symbol_id, &[])
}

/// `get_callers` restricted to edges of `kinds` (any kind when empty).
fn get_callers_kinds(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    symbol_id: Option<&str>,
    kinds: &[&str],
) -> Result<Vec<CallerRow>, rusqlite::Error> {
    let target = symbol_id.map_or(SymbolSet::Named(name), SymbolSet::Id);
    Ok(caller_edges(
        conn,
        target,
        fuzzy.then_some(name),
        kinds,
        limit,
        false,
        false,
    )?
    .into_iter()
    .map(|(row, _)| row)
    .collect())
}

/// Edges of any kind whose source is a symbol named `name` (precise omits unresolved targets).
pub fn get_callees(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    symbol_id: Option<&str>,
) -> Result<Vec<CalleeRow>, rusqlite::Error> {
    get_callees_kinds(conn, name, fuzzy, limit, symbol_id, &[])
}

/// `get_callees` restricted to edges of `kinds` (any kind when empty).
fn get_callees_kinds(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    symbol_id: Option<&str>,
    kinds: &[&str],
) -> Result<Vec<CalleeRow>, rusqlite::Error> {
    let source = symbol_id.map_or(SymbolSet::Named(name), SymbolSet::Id);
    Ok(callee_edges(conn, source, fuzzy, kinds, limit, false)?
        .into_iter()
        .map(|(row, _)| row)
        .collect())
}
