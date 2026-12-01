//! Graph query core: definitions, edges, impact, trace, taint, viz scopes.

use rusqlite::Connection;

pub use cross_repo::{RepoDep, cross_repo_deps, repo_namespaces_env_raw, resolve_namespaces};
pub use impact::{
    CALLERS_LIMIT, CLOSURE_MAX_DEPTH, ImpactEntry, ImpactResult, closure_ready_for,
    impact_analysis, impact_analysis_seeded,
};
pub use lexical::{is_fts_prefix_pattern, lexical_search_symbols, pattern_to_fts};
pub use taint::{
    PATTERN_CAP, PathHop, SymbolPath, TaintHop, TaintPath, TaintRegistryTables, find_paths,
    find_paths_registry, find_paths_registry_limited, find_symbol_paths, find_symbol_paths_limited,
    format_taint_warning, intersect_seeds, intersect_seeds_registry, merged_registry,
    resolve_pattern_symbols, resolve_pattern_symbols_capped,
};
pub use trace::{CALLEES_LIMIT, FlowNode, trace_flow, trace_flow_opts};
pub use viz::{
    Graph, get_deps_graph, get_impact_graph, get_module_graph, get_repo_graph, get_symbol_graph,
    get_symbol_neighbors, get_symbol_overview, to_dot, to_html, to_json, to_mermaid, viz_embed,
};

/// Structural edges followed by default; service edges need opt-in.
pub const STRUCTURAL_EDGE_KINDS: [&str; 4] = ["call", "calls", "extends", "implements"];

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

/// Edges of `kinds` (any kind when empty) whose target is in `target` and,
/// when `fuzzy_name` is set, also edges whose `target_name` equals it.
/// Reads `edges."column"` into the paired option only when `include_column` is set.
pub(crate) fn caller_edges(
    conn: &Connection,
    target: SymbolSet<'_>,
    fuzzy_name: Option<&str>,
    kinds: &[&str],
    limit: i64,
    include_column: bool,
) -> Result<Vec<(CallerRow, Option<i64>)>, rusqlite::Error> {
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
         WHERE {target_clause}{} \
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
    Ok(
        caller_edges(conn, target, fuzzy.then_some(name), kinds, limit, false)?
            .into_iter()
            .map(|(row, _)| row)
            .collect(),
    )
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
// --- lexical ----------------------------------------------------------------

mod lexical {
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
}

// --- impact -----------------------------------------------------------------

pub(crate) mod impact {
    //! Recursive caller traversal with cycle detection, closure fast path.

    use std::collections::{HashMap, HashSet};

    use rusqlite::Connection;

    use super::{CallerRow, STRUCTURAL_EDGE_KINDS, find_definition, get_callers_kinds};

    /// Maximum closure distance materialized in `transitive_edges`.
    pub const CLOSURE_MAX_DEPTH: i64 = 4;
    /// Callers fetched per traversal hop; a hop that fills it marks the result truncated.
    pub const CALLERS_LIMIT: usize = 1000;

    #[derive(Clone, Debug)]
    pub struct ImpactEntry {
        pub symbol: String,
        pub file: String,
        pub repo: String,
        pub depth: i64,
    }

    #[derive(Debug, Default)]
    pub struct ImpactResult {
        pub impacted: Vec<ImpactEntry>,
        pub cycles: Vec<(String, i64)>,
        pub total: usize,
        pub truncated: bool,
    }

    /// True when a fresh closure table can serve a precise traversal of `max_depth` hops: one
    /// built shallower than the rows the query reads is not served, and one recording no depth
    /// counts as built to `CLOSURE_MAX_DEPTH`.
    pub fn closure_ready_for(conn: &Connection, max_depth: i64) -> bool {
        closure_available(conn) && built_depth(conn) > max_depth
    }

    /// Depth the closure was built to; a closure that records none was built
    /// to `CLOSURE_MAX_DEPTH`.
    fn built_depth(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT value FROM closure_state WHERE key = 'depth'",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(CLOSURE_MAX_DEPTH)
    }

    pub(crate) fn closure_available(conn: &Connection) -> bool {
        // Rows must exist AND be fresh: an incremental reindex after the last
        // closure build invalidates the table (stale marker = '1').
        let fresh = conn
            .query_row(
                "SELECT value FROM closure_state WHERE key = 'stale'",
                [],
                |r| r.get::<_, String>(0),
            )
            .map(|v| v == "0")
            .unwrap_or(false);
        fresh
            && conn
                .query_row("SELECT 1 FROM transitive_edges LIMIT 1", [], |r| {
                    r.get::<_, i64>(0)
                })
                .is_ok()
    }

    fn closure_has_seed_cycle(conn: &Connection, seed_ids: &[String]) -> bool {
        let ph = vec!["?"; seed_ids.len()].join(",");
        let sql = format!(
            "SELECT 1 FROM transitive_edges \
             WHERE source_id IN ({ph}) AND target_id IN ({ph}) LIMIT 1"
        );
        let refs: Vec<&dyn rusqlite::ToSql> = seed_ids
            .iter()
            .chain(seed_ids.iter())
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        conn.query_row(sql.as_str(), refs.as_slice(), |r| r.get::<_, i64>(0))
            .is_ok()
    }

    struct ClosureHit {
        source_id: String,
        entry: ImpactEntry,
    }

    fn impact_from_closure(
        conn: &Connection,
        seed_ids: &[String],
        max_depth: i64,
        limit: usize,
    ) -> Option<ImpactResult> {
        let (hits, truncated) = closure_hits(conn, seed_ids, max_depth, limit)?;
        Some(ImpactResult {
            total: hits.len(),
            impacted: hits.into_iter().map(|h| h.entry).collect(),
            cycles: vec![],
            truncated,
        })
    }

    fn closure_hits(
        conn: &Connection,
        seed_ids: &[String],
        max_depth: i64,
        limit: usize,
    ) -> Option<(Vec<ClosureHit>, bool)> {
        if seed_ids.is_empty() {
            return Some((Vec::new(), false));
        }
        let ph = vec!["?"; seed_ids.len()].join(",");
        let sql = format!(
            "SELECT t.source_id, s.name AS symbol, f.path AS file, f.repo_id AS repo, \
             MIN(t.distance) - 1 AS depth \
             FROM transitive_edges t \
             JOIN symbols s ON s.id = t.source_id \
             JOIN files f ON s.file_id = f.id \
             WHERE t.target_id IN ({ph}) \
               AND t.source_id NOT IN ({ph}) \
               AND t.distance <= ? \
             GROUP BY t.source_id \
             ORDER BY depth, symbol, file \
             LIMIT ?"
        );
        let mut refs: Vec<&dyn rusqlite::ToSql> = seed_ids
            .iter()
            .chain(seed_ids.iter())
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let max_distance = max_depth + 1;
        let row_limit = (limit + 1) as i64;
        refs.push(&max_distance);
        refs.push(&row_limit);
        let rows: Vec<ClosureHit> = conn
            .prepare(&sql)
            .ok()?
            .query_map(refs.as_slice(), |r| {
                Ok(ClosureHit {
                    source_id: r.get(0)?,
                    entry: ImpactEntry {
                        symbol: r.get(1)?,
                        file: r.get(2)?,
                        repo: r.get(3)?,
                        depth: r.get(4)?,
                    },
                })
            })
            .ok()?
            .collect::<Result<_, _>>()
            .ok()?;
        let truncated = rows.len() > limit;
        Some((rows.into_iter().take(limit).collect(), truncated))
    }

    /// Structural-edge callers of one symbol id (the DFS root query), and
    /// whether the caller cap cut the hop.
    fn root_callers(conn: &Connection, seed_id: &str) -> (Vec<CallerRow>, bool) {
        let mut rows = get_callers_kinds(
            conn,
            "",
            false,
            (CALLERS_LIMIT + 1) as i64,
            Some(seed_id),
            &STRUCTURAL_EDGE_KINDS,
        )
        .unwrap_or_default();
        let capped = rows.len() > CALLERS_LIMIT;
        rows.truncate(CALLERS_LIMIT);
        (rows, capped)
    }

    /// Union the seed's direct callers with closure hits so the fast path never under-reports.
    fn closure_hits_with_roots(
        conn: &Connection,
        seed_id: &str,
        mut hits: Vec<ClosureHit>,
        mut truncated: bool,
        limit: usize,
    ) -> ImpactResult {
        let present: HashSet<String> = hits.iter().map(|h| h.source_id.clone()).collect();
        let (callers, capped) = root_callers(conn, seed_id);
        truncated |= capped;
        for c in callers {
            if c.caller_id == seed_id || present.contains(&c.caller_id) {
                continue;
            }
            hits.push(ClosureHit {
                source_id: c.caller_id.clone(),
                entry: ImpactEntry {
                    symbol: c.caller_name,
                    file: c.file_path,
                    repo: c.repo,
                    depth: 0,
                },
            });
        }
        hits.sort_by(|a, b| {
            a.entry
                .depth
                .cmp(&b.entry.depth)
                .then_with(|| a.entry.symbol.cmp(&b.entry.symbol))
                .then_with(|| a.entry.file.cmp(&b.entry.file))
        });
        if hits.len() > limit {
            hits.truncate(limit);
            truncated = true;
        }
        ImpactResult {
            total: hits.len(),
            impacted: hits.into_iter().map(|h| h.entry).collect(),
            cycles: vec![],
            truncated,
        }
    }

    /// Recursive caller traversal (closure fast path, DFS fallback).
    pub fn impact_analysis(
        conn: &Connection,
        name: &str,
        max_depth: i64,
        fuzzy: bool,
        limit: usize,
    ) -> Result<ImpactResult, rusqlite::Error> {
        if !fuzzy && max_depth < CLOSURE_MAX_DEPTH {
            let exact = conn
                .prepare("SELECT id FROM symbols WHERE name = ? LIMIT 1")?
                .query_row(rusqlite::params![name], |r| r.get::<_, String>(0))
                .is_ok();
            let seeds: Vec<String> = if exact {
                find_definition(conn, name, limit as i64)?
                    .into_iter()
                    .map(|s| s.id)
                    .collect()
            } else {
                Vec::new()
            };
            if !seeds.is_empty()
                && closure_ready_for(conn, max_depth)
                && !closure_has_seed_cycle(conn, &seeds)
                && let Some(result) = impact_from_closure(conn, &seeds, max_depth, limit)
            {
                return Ok(result);
            }
        }
        Ok(impact_dfs(conn, name, max_depth, fuzzy, limit))
    }

    /// Id-pinned traversal: the seed symbol is exact, and every hop resolves
    /// callers by symbol id (`impact_analysis(..., seed_id=...)`).
    pub fn impact_analysis_seeded(
        conn: &Connection,
        name: &str,
        seed_id: &str,
        max_depth: i64,
        limit: usize,
        fuzzy: bool,
    ) -> Result<ImpactResult, rusqlite::Error> {
        if !fuzzy
            && max_depth < CLOSURE_MAX_DEPTH
            && closure_ready_for(conn, max_depth)
            && !closure_has_seed_cycle(conn, std::slice::from_ref(&seed_id.to_string()))
            && let Some((hits, truncated)) = closure_hits(
                conn,
                std::slice::from_ref(&seed_id.to_string()),
                max_depth,
                limit,
            )
        {
            return Ok(closure_hits_with_roots(
                conn, seed_id, hits, truncated, limit,
            ));
        }
        let mut state = DfsState {
            conn,
            fuzzy,
            max_depth,
            limit,
            seeded: true,
            min_depth: HashMap::new(),
            rows_by_id: HashMap::new(),
            on_path: HashSet::new(),
            results: Vec::new(),
            cycles: Vec::new(),
            cycles_seen: HashSet::new(),
            truncated: false,
            hop_capped: false,
            callers_memo: HashMap::new(),
        };
        state.on_path.insert(seed_id.to_string());
        let root_callers = state.callers(Some(seed_id), name);
        for c in root_callers {
            state.record_caller(&c, 0);
            if state.truncated {
                break;
            }
        }
        Ok(state.into_result())
    }

    struct DfsState<'a> {
        conn: &'a Connection,
        fuzzy: bool,
        max_depth: i64,
        limit: usize,
        /// Id-pinned mode: each hop resolves callers by the symbol's exact id.
        seeded: bool,
        min_depth: HashMap<String, i64>,
        rows_by_id: HashMap<String, usize>,
        on_path: HashSet<String>,
        results: Vec<ImpactEntry>,
        cycles: Vec<(String, i64)>,
        cycles_seen: HashSet<String>,
        truncated: bool,
        /// Set when any caller hop filled `CALLERS_LIMIT`.
        hop_capped: bool,
        callers_memo: HashMap<String, Vec<CallerRow>>,
    }

    impl<'a> DfsState<'a> {
        fn callers(&mut self, sym_id: Option<&str>, name: &str) -> Vec<CallerRow> {
            let key = sym_id
                .map(|id| format!("{id}\u{0}{name}"))
                .unwrap_or_else(|| name.to_string());
            if let Some(rows) = self.callers_memo.get(&key) {
                return rows.clone();
            }
            let mut rows = get_callers_kinds(
                self.conn,
                name,
                self.fuzzy,
                (CALLERS_LIMIT + 1) as i64,
                sym_id,
                &STRUCTURAL_EDGE_KINDS,
            )
            .unwrap_or_default();
            if rows.len() > CALLERS_LIMIT {
                self.hop_capped = true;
                rows.truncate(CALLERS_LIMIT);
            }
            self.callers_memo.insert(key, rows.clone());
            rows
        }

        fn record_caller(&mut self, c: &CallerRow, depth: i64) {
            // Record caller c at depth -- new row, or a strictly closer depth
            // relaxed in place -- then walk into it either way so back-edges
            // still surface as cycles.
            let existing = self.rows_by_id.get(&c.caller_id).copied();
            match existing {
                None => {
                    if self.results.len() >= self.limit {
                        self.truncated = true;
                        return;
                    }
                    self.results.push(ImpactEntry {
                        symbol: c.caller_name.clone(),
                        file: c.file_path.clone(),
                        repo: c.repo.clone(),
                        depth,
                    });
                    let idx = self.results.len() - 1;
                    self.rows_by_id.insert(c.caller_id.clone(), idx);
                }
                Some(idx) => {
                    if depth < self.results[idx].depth {
                        self.results[idx].depth = depth;
                    }
                }
            }
            self.traverse(&c.caller_id.clone(), &c.caller_name.clone(), depth + 1);
        }

        fn traverse(&mut self, sym_id: &str, sym_name: &str, depth: i64) {
            if self.truncated || depth > self.max_depth {
                return;
            }
            if self.on_path.contains(sym_id) {
                // Genuine back-edge: a caller that's already on our DFS path.
                if self.cycles_seen.insert(sym_id.to_string()) {
                    self.cycles.push((sym_name.to_string(), depth));
                }
                return;
            }
            if self.min_depth.get(sym_id).is_some_and(|prev| *prev < depth) {
                return;
            }
            self.min_depth.insert(sym_id.to_string(), depth - 1);
            self.on_path.insert(sym_id.to_string());
            // Name-keyed lookup: the unseeded DFS resolves callers of every
            // same-named symbol; the seeded DFS pins the exact id.
            let callers = if self.seeded {
                self.callers(Some(sym_id), sym_name)
            } else {
                self.callers(None, sym_name)
            };
            for c in callers {
                self.record_caller(&c, depth);
                if self.truncated {
                    break;
                }
            }
            self.on_path.remove(sym_id);
        }

        fn into_result(self) -> ImpactResult {
            ImpactResult {
                total: self.results.len(),
                impacted: self.results,
                cycles: self.cycles,
                truncated: self.truncated || self.hop_capped,
            }
        }
    }

    fn impact_dfs(
        conn: &Connection,
        name: &str,
        max_depth: i64,
        fuzzy: bool,
        limit: usize,
    ) -> ImpactResult {
        let mut state = DfsState {
            conn,
            fuzzy,
            max_depth,
            limit,
            seeded: false,
            min_depth: HashMap::new(),
            rows_by_id: HashMap::new(),
            on_path: HashSet::new(),
            results: Vec::new(),
            cycles: Vec::new(),
            cycles_seen: HashSet::new(),
            truncated: false,
            hop_capped: false,
            callers_memo: HashMap::new(),
        };
        // Seed: every id the name-keyed hops resolve to is marked on-path so
        // the seed is never re-entered.
        let seeds: Vec<String> = conn
            .prepare("SELECT id FROM symbols WHERE name = ?")
            .and_then(|mut stmt| {
                stmt.query_map([name], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap_or_default();
        for seed in seeds {
            state.on_path.insert(seed);
        }
        let root_callers = state.callers(None, name);
        for c in root_callers {
            state.record_caller(&c, 0);
            if state.truncated {
                break;
            }
        }
        state.into_result()
    }
}

// --- trace ------------------------------------------------------------------

mod trace {
    //! Downward callee traversal from an entry symbol — the flow it executes.

    use std::collections::{HashMap, HashSet};

    use rusqlite::Connection;

    use super::{
        CalleeRow, STRUCTURAL_EDGE_KINDS, find_definition, find_definition_by_id, get_callees_kinds,
    };

    /// Maximum nodes visited before truncation.
    const VISIT_LIMIT: usize = 500;
    /// Structural callees fetched per node; a node that fills it marks the trace truncated.
    pub const CALLEES_LIMIT: usize = 50;

    #[derive(Clone, Debug)]
    pub struct FlowNode {
        pub id: String,
        pub symbol: String,
        pub kind: String,
        pub file: String,
        pub repo: String,
        pub depth: i64,
        pub parent: Option<String>,
    }

    #[derive(Debug, Default)]
    pub struct Flow {
        pub entry: String,
        pub chain: Vec<FlowNode>,
        pub branches: Vec<(String, Vec<String>)>,
        pub leaves: Vec<String>,
        pub modules: Vec<String>,
        pub cycles: Vec<(String, i64)>,
        pub total: usize,
        pub truncated: bool,
        /// Same-name definitions found for the entry: (repo, path, kind).
        pub ambiguous_entry: Vec<(String, String, String)>,
    }

    struct TraceState<'a> {
        conn: &'a Connection,
        entry_row_id: String,
        visited: HashMap<String, FlowNode>,
        on_path: HashSet<String>,
        branches: Vec<(String, Vec<String>)>,
        leaves: Vec<String>,
        cycles: Vec<(String, i64)>,
        /// Index into `cycles` per id, kept at the shallowest re-entry.
        cycle_at: HashMap<String, usize>,
        branched: HashSet<String>,
        truncated: bool,
        callees_memo: HashMap<String, Vec<CalleeRow>>,
        defn_memo: HashMap<String, Option<super::SymbolRow>>,
    }

    impl<'a> TraceState<'a> {
        fn callees(&mut self, cid: &str, cname: &str) -> Vec<CalleeRow> {
            if let Some(rows) = self.callees_memo.get(cid) {
                return rows.clone();
            }
            let sym_id = if cid.starts_with("name:") {
                None
            } else {
                Some(cid)
            };
            let mut rows = get_callees_kinds(
                self.conn,
                cname,
                false,
                (CALLEES_LIMIT + 1) as i64,
                sym_id,
                &STRUCTURAL_EDGE_KINDS,
            )
            .unwrap_or_default();
            if rows.len() > CALLEES_LIMIT {
                self.truncated = true;
                rows.truncate(CALLEES_LIMIT);
            }
            self.callees_memo.insert(cid.to_string(), rows.clone());
            rows
        }

        fn defn(&mut self, cid: &str, cname: &str) -> Option<super::SymbolRow> {
            if cid.starts_with("name:") {
                return find_definition(self.conn, cname, 1)
                    .ok()
                    .and_then(|rows| rows.into_iter().next());
            }
            if !self.defn_memo.contains_key(cid) {
                let row = find_definition_by_id(self.conn, cid);
                self.defn_memo.insert(cid.to_string(), row);
            }
            self.defn_memo.get(cid).cloned().flatten()
        }

        fn walk(&mut self, sym_id: &str, sym_name: &str, depth: i64, max_depth: i64) {
            if self.truncated || depth >= max_depth {
                return;
            }
            if self.on_path.contains(sym_id) {
                match self.cycle_at.get(sym_id) {
                    Some(&i) => self.cycles[i].1 = self.cycles[i].1.min(depth),
                    None => {
                        self.cycle_at.insert(sym_id.to_string(), self.cycles.len());
                        self.cycles.push((sym_name.to_string(), depth));
                    }
                }
                return;
            }
            self.on_path.insert(sym_id.to_string());
            let callees = self.callees(sym_id, sym_name);
            if callees.is_empty() {
                if sym_id != self.entry_row_id {
                    self.leaves.push(sym_name.to_string());
                }
                self.on_path.remove(sym_id);
                return;
            }
            // Dedup callees by identity (id when resolved, else name) within
            // this hop so one node is walked once even if reached via multiple edges.
            let mut seen_callees: HashSet<String> = HashSet::new();
            let mut outgoing: Vec<String> = Vec::new();
            for c in &callees {
                let Some(cname) = c.callee_name.clone() else {
                    continue;
                };
                if cname.is_empty() {
                    continue;
                }
                let cid = c
                    .resolved
                    .clone()
                    .unwrap_or_else(|| format!("name:{cname}"));
                if !seen_callees.insert(cid.clone()) {
                    continue;
                }
                outgoing.push(cname.clone());
                if self.visited.len() >= VISIT_LIMIT {
                    self.truncated = true;
                    break;
                }
                if !self.visited.contains_key(&cid) {
                    // Resolve the callee's DEFINITION location (not the call
                    // site): where the symbol is actually declared.
                    let (cfile, crepo, ckind) = match self.defn(&cid, &cname) {
                        Some(d) => (d.file_path, d.repo, d.kind),
                        None => (c.file_path.clone(), c.repo.clone(), c.callee_kind.clone()),
                    };
                    self.visited.insert(
                        cid.clone(),
                        FlowNode {
                            id: cid.clone(),
                            symbol: cname.clone(),
                            kind: ckind,
                            file: cfile,
                            repo: crepo,
                            depth: depth + 1,
                            parent: Some(sym_name.to_string()),
                        },
                    );
                    self.walk(&cid, &cname, depth + 1, max_depth);
                } else if self.on_path.contains(&cid) {
                    // Back-edge into the active DFS path: re-entering walk()
                    // records the cycle.
                    self.walk(&cid, &cname, depth + 1, max_depth);
                } else if let Some(node) = self.visited.get_mut(&cid)
                    && depth + 1 < node.depth
                {
                    // Shorter route to an explored id: re-walk so its subtree
                    // gets the full max_depth budget from its shortest depth.
                    node.depth = depth + 1;
                    node.parent = Some(sym_name.to_string());
                    self.walk(&cid, &cname, depth + 1, max_depth);
                }
            }
            if outgoing.len() > 1 && self.branched.insert(sym_id.to_string()) {
                self.branches.push((sym_name.to_string(), outgoing));
            }
            self.on_path.remove(sym_id);
        }
    }

    /// Downward structural callee walk with cycles, leaves, and depth cutoffs.
    pub fn trace_flow(conn: &Connection, entry: &str, max_depth: i64) -> Flow {
        trace_flow_opts(conn, entry, max_depth, None)
    }

    /// `trace_flow` with an optional symbol id for collision-safe entry resolution;
    /// an id no symbol has yields an empty flow.
    pub fn trace_flow_opts(
        conn: &Connection,
        entry: &str,
        max_depth: i64,
        entry_id: Option<&str>,
    ) -> Flow {
        let candidates = find_definition(conn, entry, 50).unwrap_or_default();
        let ambiguous_entry: Vec<(String, String, String)> =
            if entry_id.is_none() && candidates.len() > 1 {
                candidates
                    .iter()
                    .map(|r| (r.repo.clone(), r.file_path.clone(), r.kind.clone()))
                    .collect()
            } else {
                Vec::new()
            };
        let entry_row: Vec<_> = match entry_id {
            Some(id) => find_definition_by_id(conn, id).into_iter().collect(),
            None => candidates.into_iter().take(1).collect(),
        };
        if entry_row.is_empty() && entry_id.is_some() {
            return Flow {
                entry: entry.to_string(),
                ..Default::default()
            };
        }
        let entry_file = entry_row
            .first()
            .map(|r| r.file_path.clone())
            .unwrap_or_default();
        let entry_repo = entry_row
            .first()
            .map(|r| r.repo.clone())
            .unwrap_or_default();
        let entry_kind = entry_row
            .first()
            .map(|r| r.kind.clone())
            .unwrap_or_else(|| "function".to_string());
        let entry_row_id = entry_row
            .first()
            .map(|r| r.id.clone())
            .unwrap_or_else(|| format!("name:{entry}"));

        let mut state = TraceState {
            conn,
            entry_row_id: entry_row_id.clone(),
            visited: HashMap::new(),
            on_path: HashSet::new(),
            branches: Vec::new(),
            leaves: Vec::new(),
            cycles: Vec::new(),
            cycle_at: HashMap::new(),
            branched: HashSet::new(),
            truncated: false,
            callees_memo: HashMap::new(),
            defn_memo: HashMap::new(),
        };
        state.visited.insert(
            entry_row_id.clone(),
            FlowNode {
                id: entry_row_id,
                symbol: entry.to_string(),
                kind: entry_kind,
                file: entry_file,
                repo: entry_repo,
                depth: 0,
                parent: None,
            },
        );
        let entry_id = state.entry_row_id.clone();
        state.walk(&entry_id, entry, 0, max_depth);

        let mut chain: Vec<FlowNode> = state.visited.into_values().collect();
        chain.sort_by(|x, y| {
            (x.depth, &x.symbol, &x.repo, &x.file, &x.id)
                .cmp(&(y.depth, &y.symbol, &y.repo, &y.file, &y.id))
        });

        let mut dirs: HashSet<String> = HashSet::new();
        for node in &chain {
            let f = node.file.as_str();
            if f.is_empty() {
                continue;
            }
            let parts: Vec<&str> = f.split('/').collect();
            let m = if parts.len() >= 3 {
                parts[parts.len() - 3..parts.len() - 1].join("/")
            } else if parts.len() >= 2 {
                parts[parts.len() - 2].to_string()
            } else {
                f.to_string()
            };
            dirs.insert(if node.repo.is_empty() {
                m
            } else {
                format!("{}/{}", node.repo, m)
            });
        }
        let mut leaves = state.leaves;
        leaves.sort();
        leaves.dedup();
        let mut modules: Vec<String> = dirs.into_iter().collect();
        modules.sort();
        Flow {
            entry: entry.to_string(),
            total: chain.len(),
            chain,
            branches: state.branches,
            leaves,
            modules,
            cycles: state.cycles,
            truncated: state.truncated,
            ambiguous_entry,
        }
    }
}

// --- taint ------------------------------------------------------------------

mod taint {
    //! Taint source/sink registry and precise-edge source->sink path trace.

    use std::collections::{HashMap, HashSet};

    use rusqlite::Connection;

    use super::STRUCTURAL_EDGE_KINDS;
    use super::impact::CLOSURE_MAX_DEPTH;

    const CALL_EDGE_KINDS: [&str; 2] = ["calls", "call"];
    const IN_CHUNK: usize = 400;

    fn default_sources() -> Vec<(&'static str, Vec<&'static str>)> {
        vec![
            ("http", vec!["urlopen"]),
            ("cli", vec!["input", "parse_args"]),
            ("env", vec!["getenv"]),
            (
                "file-read",
                vec!["open", "read_text", "read_bytes", "readlines", "readline"],
            ),
            ("api-response", vec!["json", "loads"]),
        ]
    }

    fn default_sinks() -> Vec<(&'static str, Vec<&'static str>)> {
        vec![
            ("sql", vec!["execute", "executemany", "executescript"]),
            (
                "shell",
                vec![
                    "system",
                    "popen",
                    "Popen",
                    "run",
                    "check_call",
                    "check_output",
                ],
            ),
            (
                "file-write",
                vec!["open", "write", "write_text", "write_bytes"],
            ),
            ("network-send", vec!["send", "sendall", "sendto"]),
            ("eval-deserialize", vec!["eval", "exec", "load", "loads"]),
        ]
    }

    fn flatten(table: &[(&'static str, Vec<&'static str>)]) -> Vec<&'static str> {
        let mut names: Vec<&'static str> =
            table.iter().flat_map(|(_, n)| n.iter().copied()).collect();
        names.dedup();
        names
    }

    /// Resolve a query pattern: category token, exact call name, or nothing.
    fn pattern_names(
        pattern: &str,
        table: &[(&'static str, Vec<&'static str>)],
    ) -> Option<Vec<&'static str>> {
        if let Some(item) = table.iter().find(|item| item.0 == pattern) {
            return Some(item.1.clone());
        }
        flatten(table)
            .into_iter()
            .find(|n| *n == pattern)
            .map(|n| vec![n])
    }

    /// One symbol on a taint path: its definition file and line, name, and the edge resolution that reached it.
    #[derive(Clone, Debug)]
    pub struct TaintHop {
        pub file: String,
        pub symbol: String,
        pub line: Option<i64>,
        pub resolution: String,
    }

    #[derive(Clone, Debug)]
    pub struct TaintPath {
        pub hops: Vec<TaintHop>,
    }

    #[derive(Clone, Debug)]
    struct EntrySymbol {
        id: String,
        name: String,
        file: String,
        line: Option<i64>,
    }

    fn symbols_calling(
        conn: &Connection,
        names: &[String],
    ) -> Result<Vec<EntrySymbol>, rusqlite::Error> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let name_ph = vec!["?"; names.len()].join(",");
        let kind_ph = vec!["?"; CALL_EDGE_KINDS.len()].join(",");
        let sql = format!(
            "SELECT DISTINCT s.id, s.name, f.path AS file, s.line_start AS line \
             FROM edges e \
             JOIN symbols s ON s.id = e.source_id \
             JOIN files f ON f.id = s.file_id \
             LEFT JOIN symbols t ON t.id = e.target_id \
             WHERE COALESCE(t.name, e.target_name) IN ({name_ph}) \
               AND e.kind IN ({kind_ph}) \
             ORDER BY f.path, s.name, s.id"
        );
        let mut refs: Vec<&dyn rusqlite::ToSql> =
            names.iter().map(|n| n as &dyn rusqlite::ToSql).collect();
        refs.extend(CALL_EDGE_KINDS.iter().map(|k| k as &dyn rusqlite::ToSql));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok(EntrySymbol {
                id: r.get(0)?,
                name: r.get(1)?,
                file: r.get(2)?,
                line: r.get(3)?,
            })
        })?;
        rows.collect()
    }

    #[derive(Clone, Debug)]
    struct NeighborRow {
        source_id: String,
        hop_id: String,
        hop_name: String,
        hop_file: String,
        hop_line: Option<i64>,
        resolution: String,
    }

    fn neighbor_rows(
        conn: &Connection,
        source_ids: &[String],
        exact: bool,
    ) -> Result<Vec<NeighborRow>, rusqlite::Error> {
        let id_ph = vec!["?"; source_ids.len()].join(",");
        let kind_ph = vec!["?"; STRUCTURAL_EDGE_KINDS.len()].join(",");
        let (join, res_clause) = if exact {
            (
                "JOIN symbols s ON s.id = e.target_id",
                "e.resolution = 'exact'",
            )
        } else {
            (
                "JOIN symbols s ON s.name = e.target_name",
                "e.resolution IN ('ambiguous', 'unresolved') \
                 AND src_file.repo_id = f.repo_id",
            )
        };
        let sql = format!(
            "SELECT DISTINCT e.source_id, e.resolution, \
             s.id AS hop_id, s.name AS hop_name, f.path AS hop_file, \
             s.line_start AS hop_line \
             FROM edges e \
             {join} \
             JOIN files f ON f.id = s.file_id \
             JOIN symbols src ON src.id = e.source_id \
             JOIN files src_file ON src_file.id = src.file_id \
             WHERE e.source_id IN ({id_ph}) \
               AND {res_clause} \
               AND e.kind IN ({kind_ph}) \
             ORDER BY s.name, f.path, s.id, src.name, src_file.path, src.id"
        );
        let mut refs: Vec<&dyn rusqlite::ToSql> = source_ids
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        refs.extend(
            STRUCTURAL_EDGE_KINDS
                .iter()
                .map(|k| k as &dyn rusqlite::ToSql),
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok(NeighborRow {
                source_id: r.get(0)?,
                resolution: r.get(1)?,
                hop_id: r.get(2)?,
                hop_name: r.get(3)?,
                hop_file: r.get(4)?,
                hop_line: r.get(5)?,
            })
        })?;
        rows.collect()
    }

    fn hop_chain(
        hop_id: &str,
        parent: &HashMap<String, (Option<String>, TaintHop)>,
    ) -> Vec<TaintHop> {
        let mut hops = Vec::new();
        let mut cursor = Some(hop_id.to_string());
        while let Some(id) = cursor {
            match parent.get(&id) {
                Some((prev, hop)) => {
                    hops.push(hop.clone());
                    cursor = prev.clone();
                }
                None => break,
            }
        }
        hops.reverse();
        hops
    }

    /// One BFS level over `frontier`: the exact edges across the whole
    /// frontier, then (when `fuzzy`) the fuzzy edges.
    fn expand_level(
        conn: &Connection,
        frontier: &[String],
        fuzzy: bool,
        mut visit: impl FnMut(NeighborRow),
    ) -> Result<(), rusqlite::Error> {
        let passes: &[bool] = if fuzzy { &[true, false] } else { &[true] };
        for &exact in passes {
            for chunk in frontier.chunks(IN_CHUNK) {
                for row in neighbor_rows(conn, chunk, exact)? {
                    visit(row);
                }
            }
        }
        Ok(())
    }

    /// BFS-tree paths from one entry to the terminators, collecting at most `budget`.
    fn paths_from_entry(
        conn: &Connection,
        entry: &EntrySymbol,
        terminator_ids: &HashSet<String>,
        fuzzy: bool,
        max_depth: i64,
        budget: usize,
    ) -> Result<Vec<Vec<TaintHop>>, rusqlite::Error> {
        let mut paths: Vec<Vec<TaintHop>> = Vec::new();
        let mut parent: HashMap<String, (Option<String>, TaintHop)> = HashMap::new();
        parent.insert(
            entry.id.clone(),
            (
                None,
                TaintHop {
                    file: entry.file.clone(),
                    symbol: entry.name.clone(),
                    line: entry.line,
                    resolution: "exact".to_string(),
                },
            ),
        );
        if terminator_ids.contains(&entry.id) {
            // The entry itself calls a sink: single-hop source-to-sink path.
            paths.push(hop_chain(&entry.id, &parent));
        }
        let mut visited: HashSet<String> = HashSet::from([entry.id.clone()]);
        let mut frontier: Vec<String> = vec![entry.id.clone()];
        let mut depth = 0i64;
        while !frontier.is_empty() && depth < max_depth && paths.len() < budget {
            let mut next: Vec<String> = Vec::new();
            expand_level(conn, &frontier, fuzzy, |row| {
                if paths.len() < budget {
                    visit_row(
                        row,
                        terminator_ids,
                        &mut visited,
                        &mut parent,
                        &mut paths,
                        &mut next,
                    );
                }
            })?;
            frontier = next;
            depth += 1;
        }
        Ok(paths)
    }

    fn visit_row(
        row: NeighborRow,
        terminator_ids: &HashSet<String>,
        visited: &mut HashSet<String>,
        parent: &mut HashMap<String, (Option<String>, TaintHop)>,
        paths: &mut Vec<Vec<TaintHop>>,
        next: &mut Vec<String>,
    ) {
        if visited.contains(&row.hop_id) {
            return;
        }
        visited.insert(row.hop_id.clone());
        parent.insert(
            row.hop_id.clone(),
            (
                Some(row.source_id.clone()),
                TaintHop {
                    file: row.hop_file,
                    symbol: row.hop_name,
                    line: row.hop_line,
                    resolution: row.resolution,
                },
            ),
        );
        if terminator_ids.contains(&row.hop_id) {
            paths.push(hop_chain(&row.hop_id, parent));
        } else {
            next.push(row.hop_id);
        }
    }

    /// Every entry-to-terminator path within `max_depth` edges.
    fn discover_paths(
        conn: &Connection,
        from_names: &[String],
        to_names: &[String],
        fuzzy: bool,
        max_depth: i64,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        discover_paths_until(conn, from_names, to_names, fuzzy, max_depth, usize::MAX)
    }

    /// `discover_paths` stopping once `budget` paths are found.
    fn discover_paths_until(
        conn: &Connection,
        from_names: &[String],
        to_names: &[String],
        fuzzy: bool,
        max_depth: i64,
        budget: usize,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        if budget == 0 {
            return Ok(vec![]);
        }
        let entries = symbols_calling(conn, from_names)?;
        let terminator_ids: HashSet<String> = symbols_calling(conn, to_names)?
            .into_iter()
            .map(|e| e.id)
            .collect();
        if entries.is_empty() || terminator_ids.is_empty() {
            return Ok(vec![]);
        }
        let mut paths = Vec::new();
        for entry in &entries {
            for hops in paths_from_entry(
                conn,
                entry,
                &terminator_ids,
                fuzzy,
                max_depth,
                budget - paths.len(),
            )? {
                paths.push(TaintPath { hops });
            }
            if paths.len() >= budget {
                break;
            }
        }
        Ok(paths)
    }

    /// Inter-procedural taint paths over the call graph for one
    /// category-or-name source and sink pattern.
    pub fn find_paths(
        conn: &Connection,
        from_pattern: &str,
        to_pattern: &str,
        fuzzy: bool,
        max_depth: i64,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        let sources = default_sources();
        let sinks = default_sinks();
        let Some(from_names) = pattern_names(from_pattern, &sources) else {
            return Ok(vec![]);
        };
        let Some(to_names) = pattern_names(to_pattern, &sinks) else {
            return Ok(vec![]);
        };
        discover_paths(
            conn,
            &from_names.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &to_names.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            fuzzy,
            max_depth,
        )
    }

    /// Category -> call-name tables (defaults merged with config overrides).
    pub type TaintRegistryTables = (Vec<(String, Vec<String>)>, Vec<(String, Vec<String>)>);

    /// Category -> call-name tables merged with overrides.
    pub fn merged_registry(
        source_overrides: &[(String, Vec<String>)],
        sink_overrides: &[(String, Vec<String>)],
    ) -> TaintRegistryTables {
        fn merge(
            defaults: Vec<(&'static str, Vec<&'static str>)>,
            overrides: &[(String, Vec<String>)],
        ) -> Vec<(String, Vec<String>)> {
            let mut merged: Vec<(String, Vec<String>)> = defaults
                .into_iter()
                .map(|(category, names)| {
                    (
                        category.to_string(),
                        names.into_iter().map(String::from).collect(),
                    )
                })
                .collect();
            for (category, names) in overrides {
                match merged.iter_mut().find(|(c, _)| c == category) {
                    Some(item) => item.1 = names.clone(),
                    None => merged.push((category.clone(), names.clone())),
                }
            }
            merged
        }
        (
            merge(default_sources(), source_overrides),
            merge(default_sinks(), sink_overrides),
        )
    }

    fn string_pattern_names(pattern: &str, table: &[(String, Vec<String>)]) -> Option<Vec<String>> {
        if let Some(item) = table.iter().find(|item| item.0 == pattern) {
            return Some(item.1.clone());
        }
        table
            .iter()
            .flat_map(|(_, names)| names.iter())
            .find(|name| *name == pattern)
            .map(|name| vec![name.clone()])
    }

    /// Taint paths under an explicit registry (config-merged categories).
    pub fn find_paths_registry(
        conn: &Connection,
        sources: &[(String, Vec<String>)],
        sinks: &[(String, Vec<String>)],
        from_pattern: &str,
        to_pattern: &str,
        fuzzy: bool,
        max_depth: i64,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        find_paths_registry_limited(
            conn,
            &(sources.to_vec(), sinks.to_vec()),
            from_pattern,
            to_pattern,
            fuzzy,
            max_depth,
            usize::MAX,
        )
    }

    /// `find_paths_registry` over a borrowed registry, stopping once `budget` paths are found.
    pub fn find_paths_registry_limited(
        conn: &Connection,
        registry: &TaintRegistryTables,
        from_pattern: &str,
        to_pattern: &str,
        fuzzy: bool,
        max_depth: i64,
        budget: usize,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        let Some(from_names) = string_pattern_names(from_pattern, &registry.0) else {
            return Ok(vec![]);
        };
        let Some(to_names) = string_pattern_names(to_pattern, &registry.1) else {
            return Ok(vec![]);
        };
        discover_paths_until(conn, &from_names, &to_names, fuzzy, max_depth, budget)
    }

    /// Taint paths whose entry or sink symbol name is in `seeds`.
    pub fn intersect_seeds(
        conn: &Connection,
        seeds: &HashSet<String>,
        fuzzy: bool,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        let (sources, sinks) = merged_registry(&[], &[]);
        intersect_seeds_registry(conn, &(sources, sinks), seeds, fuzzy)
    }

    /// `intersect_seeds` under an explicit config-merged registry.
    pub fn intersect_seeds_registry(
        conn: &Connection,
        registry: &TaintRegistryTables,
        seeds: &HashSet<String>,
        fuzzy: bool,
    ) -> Result<Vec<TaintPath>, rusqlite::Error> {
        if seeds.is_empty() {
            return Ok(vec![]);
        }
        let from_names: Vec<String> = registry
            .0
            .iter()
            .flat_map(|(_, names)| names.iter().cloned())
            .collect();
        let to_names: Vec<String> = registry
            .1
            .iter()
            .flat_map(|(_, names)| names.iter().cloned())
            .collect();
        let paths = discover_paths(conn, &from_names, &to_names, fuzzy, CLOSURE_MAX_DEPTH)?;
        Ok(paths
            .into_iter()
            .filter(|p| {
                seeds.contains(&p.hops[0].symbol)
                    || seeds.contains(&p.hops[p.hops.len() - 1].symbol)
            })
            .collect())
    }

    /// Render taint paths as the warning text explore/blast surfaces display.
    pub fn format_taint_warning(paths: &[TaintPath]) -> String {
        paths
            .iter()
            .map(|p| {
                let chain = p
                    .hops
                    .iter()
                    .map(|h| format!("{}:{} [{}]", h.file, h.symbol, h.resolution))
                    .collect::<Vec<_>>()
                    .join(" -> ");
                format!("Taint path: {chain}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    // --- symbol paths (the `path` surface) -----------------------------------

    /// One symbol matching a `path` endpoint pattern.
    #[derive(Clone, Debug)]
    pub struct PatternSymbol {
        pub id: String,
        pub name: String,
        pub file: String,
    }

    /// Symbols per `path` endpoint (`--from` / `--to` pattern) at most.
    pub const PATTERN_CAP: usize = 200;

    /// Symbols whose name or qualified name contains `pattern`
    /// case-insensitively, in deterministic (file, name, id) order.
    pub fn resolve_pattern_symbols(
        conn: &Connection,
        pattern: &str,
    ) -> Result<Vec<PatternSymbol>, rusqlite::Error> {
        pattern_symbols(conn, pattern, None)
    }

    /// `resolve_pattern_symbols` holding the endpoint to `PATTERN_CAP` symbols;
    /// the flag is set when more symbols matched.
    pub fn resolve_pattern_symbols_capped(
        conn: &Connection,
        pattern: &str,
    ) -> Result<(Vec<PatternSymbol>, bool), rusqlite::Error> {
        let mut rows = pattern_symbols(conn, pattern, Some(PATTERN_CAP + 1))?;
        let truncated = rows.len() > PATTERN_CAP;
        rows.truncate(PATTERN_CAP);
        Ok((rows, truncated))
    }

    fn pattern_symbols(
        conn: &Connection,
        pattern: &str,
        limit: Option<usize>,
    ) -> Result<Vec<PatternSymbol>, rusqlite::Error> {
        let limit_clause = limit.map_or(String::new(), |n| format!(" LIMIT {n}"));
        let mut stmt = conn.prepare(&format!(
            "SELECT s.id, s.name, f.path AS file \
             FROM symbols s \
             JOIN files f ON f.id = s.file_id \
             WHERE instr(lower(s.name), lower(?)) > 0 \
                OR instr(lower(coalesce(s.qualified_name, '')), lower(?)) > 0 \
             ORDER BY f.path, s.name, s.id{limit_clause}"
        ))?;
        let rows = stmt.query_map(rusqlite::params![pattern, pattern], |r| {
            Ok(PatternSymbol {
                id: r.get(0)?,
                name: r.get(1)?,
                file: r.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// One hop of a symbol path: file, definition line, symbol name, and the
    /// resolution of the reaching edge (`exact` for the entry hop).
    #[derive(Clone, Debug)]
    pub struct PathHop {
        pub file: String,
        pub line: Option<i64>,
        pub symbol: String,
        pub resolution: String,
    }

    /// A seed-to-seed symbol path, hops ordered from origin to destination.
    #[derive(Clone, Debug)]
    pub struct SymbolPath {
        pub hops: Vec<PathHop>,
    }

    #[derive(Clone, Debug)]
    struct SeedSymbol {
        id: String,
        name: String,
        line_start: Option<i64>,
        file: String,
    }

    fn seed_rows(
        conn: &Connection,
        ids: &HashSet<String>,
    ) -> Result<Vec<SeedSymbol>, rusqlite::Error> {
        let mut rows: Vec<SeedSymbol> = Vec::new();
        let mut sorted: Vec<&String> = ids.iter().collect();
        sorted.sort();
        for chunk in sorted.chunks(IN_CHUNK) {
            let ph = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT s.id, s.name, s.line_start, f.path AS file \
                 FROM symbols s \
                 JOIN files f ON f.id = s.file_id \
                 WHERE s.id IN ({ph})"
            );
            let refs: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|i| *i as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let chunk_rows = stmt.query_map(refs.as_slice(), |r| {
                Ok(SeedSymbol {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    line_start: r.get(2)?,
                    file: r.get(3)?,
                })
            })?;
            for row in chunk_rows {
                rows.push(row?);
            }
        }
        rows.sort_by(|a, b| (&a.file, &a.name, &a.id).cmp(&(&b.file, &b.name, &b.id)));
        Ok(rows)
    }

    fn hop_chain_path(
        hop_id: &str,
        parent: &HashMap<String, (Option<String>, PathHop)>,
    ) -> Vec<PathHop> {
        let mut hops = Vec::new();
        let mut cursor = Some(hop_id.to_string());
        while let Some(id) = cursor {
            match parent.get(&id) {
                Some((prev, hop)) => {
                    hops.push(hop.clone());
                    cursor = prev.clone();
                }
                None => break,
            }
        }
        hops.reverse();
        hops
    }

    /// Shortest hop chain per terminator reachable from one seed symbol;
    /// terminators keep expanding, and the walk stops once `budget` paths
    /// are found.
    fn paths_from_seed(
        conn: &Connection,
        entry: &SeedSymbol,
        terminator_ids: &HashSet<String>,
        fuzzy: bool,
        max_depth: i64,
        budget: usize,
    ) -> Result<Vec<Vec<PathHop>>, rusqlite::Error> {
        let mut paths: Vec<Vec<PathHop>> = Vec::new();
        let mut parent: HashMap<String, (Option<String>, PathHop)> = HashMap::new();
        parent.insert(
            entry.id.clone(),
            (
                None,
                PathHop {
                    file: entry.file.clone(),
                    line: entry.line_start,
                    symbol: entry.name.clone(),
                    resolution: "exact".to_string(),
                },
            ),
        );
        if terminator_ids.contains(&entry.id) {
            paths.push(hop_chain_path(&entry.id, &parent));
        }
        let mut visited: HashSet<String> = HashSet::from([entry.id.clone()]);
        let mut frontier: Vec<String> = vec![entry.id.clone()];
        let mut depth = 0i64;
        while !frontier.is_empty() && depth < max_depth && paths.len() < budget {
            let mut next: Vec<String> = Vec::new();
            expand_level(conn, &frontier, fuzzy, |row| {
                if paths.len() < budget {
                    visit_seed_row(
                        row,
                        terminator_ids,
                        &mut visited,
                        &mut parent,
                        &mut paths,
                        &mut next,
                    );
                }
            })?;
            frontier = next;
            depth += 1;
        }
        Ok(paths)
    }

    fn visit_seed_row(
        row: NeighborRow,
        terminator_ids: &HashSet<String>,
        visited: &mut HashSet<String>,
        parent: &mut HashMap<String, (Option<String>, PathHop)>,
        paths: &mut Vec<Vec<PathHop>>,
        next: &mut Vec<String>,
    ) {
        if visited.contains(&row.hop_id) {
            return;
        }
        visited.insert(row.hop_id.clone());
        parent.insert(
            row.hop_id.clone(),
            (
                Some(row.source_id.clone()),
                PathHop {
                    file: row.hop_file,
                    line: row.hop_line,
                    symbol: row.hop_name,
                    resolution: row.resolution,
                },
            ),
        );
        if terminator_ids.contains(&row.hop_id) {
            paths.push(hop_chain_path(&row.hop_id, parent));
        }
        next.push(row.hop_id);
    }

    /// Shortest structural path per (from, to) symbol-id pair over `edges`.
    #[allow(clippy::too_many_arguments)]
    pub fn find_symbol_paths(
        conn: &Connection,
        from_ids: &HashSet<String>,
        to_ids: &HashSet<String>,
        fuzzy: bool,
        max_depth: i64,
    ) -> Result<Vec<SymbolPath>, rusqlite::Error> {
        find_symbol_paths_limited(conn, from_ids, to_ids, fuzzy, max_depth, usize::MAX)
    }

    /// `find_symbol_paths` that stops the walk once `limit` paths are found
    /// (from-symbols in (file, name, id) order, each breadth-first) and sorts
    /// the result like `find_symbol_paths`.
    pub fn find_symbol_paths_limited(
        conn: &Connection,
        from_ids: &HashSet<String>,
        to_ids: &HashSet<String>,
        fuzzy: bool,
        max_depth: i64,
        limit: usize,
    ) -> Result<Vec<SymbolPath>, rusqlite::Error> {
        if limit == 0 || from_ids.is_empty() || to_ids.is_empty() {
            return Ok(vec![]);
        }
        let entries = seed_rows(conn, from_ids)?;
        let terminator_ids: HashSet<String> =
            seed_rows(conn, to_ids)?.into_iter().map(|r| r.id).collect();
        if entries.is_empty() || terminator_ids.is_empty() {
            return Ok(vec![]);
        }
        let mut paths: Vec<SymbolPath> = Vec::new();
        for entry in &entries {
            for hops in paths_from_seed(
                conn,
                entry,
                &terminator_ids,
                fuzzy,
                max_depth,
                limit - paths.len(),
            )? {
                paths.push(SymbolPath { hops });
            }
            if paths.len() >= limit {
                break;
            }
        }
        paths.sort_by_key(|path| {
            let last = path.hops.len() - 1;
            (
                path.hops[0].file.clone(),
                path.hops[0].symbol.clone(),
                path.hops[last].file.clone(),
                path.hops[last].symbol.clone(),
            )
        });
        Ok(paths)
    }
}

// --- cross-repo -------------------------------------------------------------

mod cross_repo {
    //! Import-namespace cross-repo dependency analysis.

    use std::path::Path;

    use rusqlite::Connection;

    /// Built-in fallback mapping be-workspace import namespaces to repo names.
    fn default_namespaces() -> Vec<(String, String)> {
        crate::tools_nav::DEFAULT_REPO_NAMESPACES
            .iter()
            .map(|(ns, owner)| ((*ns).to_string(), (*owner).to_string()))
            .collect()
    }

    /// The validated `CAIRN_REPO_NAMESPACES` override, None when unset or
    /// not a JSON object of non-empty string pairs.
    pub fn repo_namespaces_env_raw() -> Option<String> {
        let raw = std::env::var("CAIRN_REPO_NAMESPACES").ok()?;
        let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
        let usable = parsed.as_object().is_some_and(|o| {
            o.iter().any(|(k, v)| {
                !k.trim().is_empty() && v.as_str().is_some_and(|s| !s.trim().is_empty())
            })
        });
        if usable { Some(raw) } else { None }
    }

    /// Resolved namespace map: env override, then cairn.json, then defaults.
    pub fn resolve_namespaces(workspace: &Path, env_raw: Option<&str>) -> Vec<(String, String)> {
        let from_json = |value: &serde_json::Value| -> Option<Vec<(String, String)>> {
            let map = value.as_object()?;
            let clean: Vec<(String, String)> = map
                .iter()
                .filter_map(|(k, v)| {
                    let vs = v.as_str()?;
                    if k.trim().is_empty() || vs.trim().is_empty() {
                        None
                    } else {
                        Some((k.clone(), vs.to_string()))
                    }
                })
                .collect();
            if clean.is_empty() { None } else { Some(clean) }
        };
        if let Some(raw) = env_raw
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw)
            && let Some(clean) = from_json(&parsed)
        {
            return clean;
        }
        if let Ok(text) = std::fs::read_to_string(workspace.join("cairn.json"))
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(clean) = parsed.get("repo_namespaces").and_then(from_json)
        {
            return clean;
        }
        default_namespaces()
    }

    #[derive(Clone, Debug)]
    pub struct RepoDep {
        pub repo: String,
        pub evidence: String,
        pub count: i64,
    }

    #[derive(Clone, Debug, Default)]
    pub struct CrossRepoDeps {
        pub dependencies: Vec<RepoDep>,
        pub dependents: Vec<RepoDep>,
        /// Sorted repo ids named but absent from `repos`: the queried repo
        /// and every namespace owner matched as a dependency.
        pub unknown_repos: Vec<String>,
    }

    /// Dependencies of `repo` via import namespaces, and repos importing its
    /// namespaces. Ties keep first-encounter order, then sort by count desc;
    /// a dependency's evidence lists every matched namespace of its owner.
    pub fn cross_repo_deps(
        conn: &Connection,
        repo: &str,
        namespaces: &[(String, String)],
    ) -> Result<CrossRepoDeps, rusqlite::Error> {
        // Dependencies: imports in `repo` that resolve to another repo's namespace.
        let mut deps: Vec<(String, Vec<String>, i64)> = Vec::new(); // (owner, evidence, count)
        let mut deps_index: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT imported_path FROM imports WHERE file_id IN \
             (SELECT id FROM files WHERE repo_id = ?)",
        )?;
        let paths: Vec<String> = stmt
            .query_map(rusqlite::params![repo], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        for path in paths {
            for (ns, owner) in namespaces {
                // Dot boundary: only the exact namespace or a segment extension
                // counts, so "xyz.be.common_extra" never matches "xyz.be.common".
                let ns_dot = format!("{ns}.");
                if (path.as_str() == ns.as_str() || path.starts_with(&ns_dot))
                    && owner.as_str() != repo
                {
                    match deps_index.get(owner) {
                        Some(&i) => {
                            deps[i].2 += 1;
                            let evidence = &mut deps[i].1;
                            if !evidence.contains(ns) {
                                evidence.push(ns.clone());
                            }
                        }
                        None => {
                            deps_index.insert(owner.clone(), deps.len());
                            deps.push((owner.clone(), vec![ns.clone()], 1));
                        }
                    }
                }
            }
        }

        // Dependent matching stays in SQL; substr keeps it case-sensitive like
        // the dependencies loop: exact ns or ns-prefix at a dot boundary.
        let my_namespaces: Vec<&String> = namespaces
            .iter()
            .filter(|(_, owner)| owner == repo)
            .map(|(ns, _)| ns)
            .collect();
        let mut dependents: Vec<(String, i64)> = Vec::new();
        let mut dependents_index: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        if !my_namespaces.is_empty() {
            let where_clause: String = my_namespaces
                .iter()
                .map(|_| "(imported_path = ? OR substr(imported_path, 1, ?) = ?)")
                .collect::<Vec<_>>()
                .join(" OR ");
            let sql = format!(
                "SELECT imported_path, repo_id \
                 FROM imports JOIN files ON imports.file_id = files.id \
                 WHERE files.repo_id != ? AND ({where_clause})"
            );
            let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(repo.to_string())];
            for ns in &my_namespaces {
                params.push(Box::new(ns.to_string()));
                params.push(Box::new((ns.len() + 1) as i64));
                params.push(Box::new(format!("{ns}.")));
            }
            let refs: Vec<&dyn rusqlite::ToSql> = params
                .iter()
                .map(|p| p.as_ref() as &dyn rusqlite::ToSql)
                .collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(refs.as_slice(), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (_, repo_id) = row?;
                match dependents_index.get(&repo_id) {
                    Some(&i) => dependents[i].1 += 1,
                    None => {
                        dependents_index.insert(repo_id.clone(), dependents.len());
                        dependents.push((repo_id, 1));
                    }
                }
            }
        }

        for (_, evidence, _) in &mut deps {
            evidence.sort();
        }
        let mut dependencies: Vec<RepoDep> = deps
            .into_iter()
            .map(|(repo, evidence, count)| RepoDep {
                repo,
                evidence: evidence.join(", "),
                count,
            })
            .collect();
        dependencies.sort_by_key(|d| std::cmp::Reverse(d.count));
        let mut dependents: Vec<RepoDep> = dependents
            .into_iter()
            .map(|(repo, count)| RepoDep {
                repo,
                evidence: String::new(),
                count,
            })
            .collect();
        dependents.sort_by_key(|d| std::cmp::Reverse(d.count));
        let mut unknown_repos: Vec<String> = Vec::new();
        for id in dependencies
            .iter()
            .map(|d| d.repo.clone())
            .chain(std::iter::once(repo.to_string()))
        {
            if !known_repos(conn, &id)? && !unknown_repos.contains(&id) {
                unknown_repos.push(id);
            }
        }
        unknown_repos.sort();
        Ok(CrossRepoDeps {
            dependencies,
            dependents,
            unknown_repos,
        })
    }

    fn known_repos(conn: &Connection, repo: &str) -> Result<bool, rusqlite::Error> {
        conn.query_row("SELECT 1 FROM repos WHERE id = ?", [repo], |_| Ok(()))
            .map(|()| true)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(false),
                other => Err(other),
            })
    }
}

// --- viz --------------------------------------------------------------------

mod viz {
    //! Visualization query layer: gather nodes/edges by scope.

    use std::collections::{BTreeMap, HashMap, HashSet};

    use rusqlite::Connection;
    use serde_json::{Map, Value, json};

    use super::cross_repo::cross_repo_deps;
    use super::escape_like;
    use super::impact::impact_analysis;

    /// Callers/callees cap per focal row per direction.
    const NEIGHBOR_CAP: usize = 30;
    const SCOPE_CAP: usize = 50;
    const SCOPE_EDGE_CAP: usize = 100;
    const REPO_MAX_NODES: usize = 30;

    /// A gathered graph: nodes, edges, and scope metadata.
    pub type Graph = Value;

    fn add_node(
        nodes: &mut Map<String, Value>,
        name: &str,
        kind: &str,
        file: Option<&str>,
        repo: Option<&str>,
    ) {
        if !name.is_empty() && !nodes.contains_key(name) {
            nodes.insert(
                name.to_string(),
                json!({
                    "id": name, "kind": kind,
                    "file": file, "repo": repo,
                }),
            );
        }
    }

    fn sanitize(name: &str) -> String {
        let s: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        s.chars().take(30).collect()
    }

    /// Flowchart statement keywords: an id that spells one gets the `n_` prefix.
    const MERMAID_KEYWORDS: &[&str] = &[
        "end",
        "style",
        "class",
        "classDef",
        "click",
        "subgraph",
        "graph",
        "flowchart",
        "direction",
        "default",
        "linkStyle",
    ];

    /// `sid` unchanged, or a non-colliding `n_`-prefixed form when it spells a
    /// Mermaid statement keyword; `used` holds every id taken so far.
    fn mermaid_id(sid: &str, used: &mut HashSet<String>) -> String {
        if !MERMAID_KEYWORDS.contains(&sid) {
            used.insert(sid.to_string());
            return sid.to_string();
        }
        let base = format!("n_{sid}");
        let mut candidate = base.clone();
        let mut i = 1;
        while used.contains(&candidate) {
            candidate = format!("{base}_{i}");
            i += 1;
        }
        used.insert(candidate.clone());
        candidate
    }

    /// Sanitized renderer ids keyed by node id; distinct nodes never share an id.
    fn node_ids(nodes: &[Value]) -> BTreeMap<String, String> {
        let mut used: HashSet<String> = HashSet::new();
        let mut safe = BTreeMap::new();
        for n in nodes {
            let id = n["id"].as_str().unwrap_or_default();
            let base = sanitize(id);
            let mut sid = base.clone();
            let mut i = 1;
            while used.contains(&sid) {
                let cut: String = base.chars().take(28).collect();
                sid = format!("{cut}_{i}");
                i += 1;
            }
            used.insert(sid.clone());
            safe.insert(id.to_string(), sid);
        }
        safe
    }

    fn esc(s: &str) -> String {
        s.replace('"', "\\\"")
    }

    fn mermaid_esc(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('|', "\\|")
            .replace('[', "\\[")
            .replace(']', "\\]")
            .replace('\n', " ")
    }

    fn shape_for_kind(kind: &str) -> &'static str {
        match kind {
            "class" | "property" => "[{}]",
            "interface" | "repo" => "[[{}]]",
            "enum" | "function" | "method" => "({})",
            "module" => "[{}/]",
            _ => "[{}]",
        }
    }

    /// Render a graph as a Mermaid flowchart.
    pub fn to_mermaid(graph: &Graph) -> String {
        let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
        let edges = graph["edges"].as_array().cloned().unwrap_or_default();
        let scope = graph["metadata"]["scope"].as_str().unwrap_or("graph");
        let mut lines = vec![format!(
            "graph {}",
            if ["impact", "module", "repo"].contains(&scope) {
                "TB"
            } else {
                "LR"
            }
        )];
        let safe = node_ids(&nodes);
        let mut used: HashSet<String> = safe.values().cloned().collect();
        let mut mids = safe.clone();
        for (raw, sid) in &safe {
            mids.insert(raw.clone(), mermaid_id(sid, &mut used));
        }
        let mut mid = |raw: &str| {
            if let Some(mid) = mids.get(raw) {
                return mid.clone();
            }
            let mid = mermaid_id(&sanitize(raw), &mut used);
            mids.insert(raw.to_string(), mid.clone());
            mid
        };
        for n in &nodes {
            let id = n["id"].as_str().unwrap_or_default();
            let sid = mid(id);
            let label = mermaid_esc(id);
            let shape = shape_for_kind(n["kind"].as_str().unwrap_or_default());
            lines.push(format!("    {sid}{}", shape.replacen("{}", &label, 1)));
        }
        lines.push(String::new());
        for e in &edges {
            let source = e["source"].as_str().unwrap_or_default();
            let target = e["target"].as_str().unwrap_or_default();
            let s = mid(source);
            let t = mid(target);
            let label = e["label"].as_str().unwrap_or_default();
            let arrow = if label.is_empty() {
                " -->".to_string()
            } else {
                format!(" -->|\"{}\"|", mermaid_esc(label))
            };
            if !s.is_empty() && !t.is_empty() {
                lines.push(format!("    {s}{arrow}{t}"));
            }
        }
        format!("{}\n", lines.join("\n"))
    }

    /// Render a graph as Graphviz DOT.
    pub fn to_dot(graph: &Graph) -> String {
        let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
        let edges = graph["edges"].as_array().cloned().unwrap_or_default();
        let mut lines = vec![
            "digraph cairn {".to_string(),
            "    rankdir=LR;".to_string(),
            "    node [shape=box, style=rounded];".to_string(),
        ];
        let safe = node_ids(&nodes);
        for n in &nodes {
            let id = n["id"].as_str().unwrap_or_default();
            let sid = &safe[id];
            lines.push(format!("    {sid} [label=\"{}\"];", esc(id)));
        }
        for e in &edges {
            let source = e["source"].as_str().unwrap_or_default();
            let target = e["target"].as_str().unwrap_or_default();
            let s = safe
                .get(source)
                .cloned()
                .unwrap_or_else(|| sanitize(source));
            let t = safe
                .get(target)
                .cloned()
                .unwrap_or_else(|| sanitize(target));
            let label = e["label"].as_str().unwrap_or_default();
            let attr = if label.is_empty() {
                String::new()
            } else {
                format!(" [label=\"{}\"]", esc(label))
            };
            if !s.is_empty() && !t.is_empty() {
                lines.push(format!("    {s} -> {t}{attr};"));
            }
        }
        lines.push("}".to_string());
        format!("{}\n", lines.join("\n"))
    }

    /// Render a graph as pretty-printed JSON.
    pub fn to_json(graph: &Graph) -> String {
        serde_json::to_string_pretty(graph).unwrap_or_default()
    }

    /// Wrap Mermaid output in an OKF-compatible markdown block (`viz --embed`).
    pub fn viz_embed(graph: &Graph) -> String {
        let meta = &graph["metadata"];
        let focus = ["symbol", "module", "repo"]
            .iter()
            .find_map(|key| meta[*key].as_str())
            .unwrap_or("");
        let title = format!("{}: {}", meta["scope"].as_str().unwrap_or("graph"), focus);
        let ts = utc_today();
        let mut out = format!("## {title}\n\n```mermaid\n");
        out.push_str(to_mermaid(graph).trim_end());
        out.push_str("\n```\n\n");
        out.push_str(&format!("*Generated by `cairn viz` on {ts}*"));
        out.push('\n');
        out
    }

    /// One self-contained HTML document (the dashboard's local vis-network
    /// viewer, the graph JSON, and the Mermaid source; no network assets).
    /// `graph_json` is the compact-separators serialization of `graph`.
    pub fn to_html(graph: &Graph, viewer_js: &str, graph_json: &str) -> String {
        let meta = &graph["metadata"];
        let focus = ["symbol", "module", "repo"]
            .iter()
            .find_map(|key| meta[*key].as_str())
            .unwrap_or("");
        let scope = meta["scope"].as_str().unwrap_or("graph");
        let title = if focus.is_empty() {
            format!("cairn viz — {scope}")
        } else {
            format!("cairn viz — {scope}: {focus}")
        };
        let html_title = html_escape(&title);
        let mermaid = to_mermaid(graph);
        let mut out = String::new();
        for line in [
            "<!doctype html>",
            "<html lang=\"en\">",
            "<head>",
            "<meta charset=\"utf-8\">",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
        ] {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&format!("<title>{html_title}</title>\n"));
        out.push_str(&format!("<style>{HTML_CSS}</style>\n"));
        out.push_str("</head>\n<body>\n");
        out.push_str(&format!("<h1>{html_title}</h1>\n"));
        out.push_str("<div id=\"cairn-graph\" aria-label=\"Selected graph scope\"></div>\n");
        out.push_str("<details>\n<summary>Mermaid source</summary>\n");
        out.push_str(&format!(
            "<pre class=\"mermaid-source\">{}</pre>\n",
            html_text(&mermaid)
        ));
        out.push_str("</details>\n");
        out.push_str("<script type=\"application/json\" id=\"cairn-graph-data\">\n");
        out.push_str(&script_json(graph_json));
        out.push_str("\n</script>\n<script>\n");
        out.push_str(viewer_js);
        out.push_str("\n</script>\n");
        out.push_str(&format!("<script>{HTML_BOOTSTRAP}</script>\n"));
        out.push_str("</body>\n</html>\n");
        out
    }

    fn empty(scope: &str, name: &str) -> Graph {
        json!({
            "nodes": [], "edges": [],
            "metadata": {"scope": scope, "symbol": name, "node_count": 0, "edge_count": 0}
        })
    }

    fn query_rows<F, T>(
        conn: &Connection,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
        map: F,
    ) -> Result<Vec<T>, rusqlite::Error>
    where
        F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    {
        conn.prepare(sql)?.query_map(params, map)?.collect()
    }

    /// A symbol + its immediate callers and callees.
    pub fn get_symbol_graph(conn: &Connection, name: &str) -> Result<Graph, rusqlite::Error> {
        let mut nodes: Map<String, Value> = Map::new();
        let mut edges: Vec<Value> = Vec::new();

        let focal: Option<(String, String, String, String)> = conn
            .query_row(
                "SELECT s.name, s.kind, f.path, f.repo_id FROM symbols s \
                 JOIN files f ON s.file_id = f.id WHERE s.name = ? LIMIT 1",
                rusqlite::params![name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        let Some((fname, fkind, fpath, frepo)) = focal else {
            return Ok(empty("symbol", name));
        };
        add_node(&mut nodes, &fname, &fkind, Some(&fpath), Some(&frepo));

        let mut truncated = false;
        let caller_sql = format!(
            "SELECT s.name AS caller, s.kind AS ckind, f.path, f.repo_id, e.kind AS ekind \
             FROM edges e JOIN symbols s ON e.source_id = s.id \
             JOIN files f ON s.file_id = f.id \
             WHERE e.target_id IN (SELECT id FROM symbols WHERE name = ?) \
             LIMIT {}",
            NEIGHBOR_CAP + 1
        );
        let mut callers = query_rows(conn, &caller_sql, &[&name], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        if callers.len() > NEIGHBOR_CAP {
            truncated = true;
            callers.truncate(NEIGHBOR_CAP);
        }
        for (caller, ckind, path, repo, ekind) in callers {
            add_node(&mut nodes, &caller, &ckind, Some(&path), Some(&repo));
            edges.push(json!({"source": caller, "target": name, "kind": ekind}));
        }

        let callee_sql = format!(
            "SELECT COALESCE(t.name, e.target_name) AS callee, t.kind, f.path, f.repo_id, \
             e.target_id AS resolved, e.kind AS ekind \
             FROM edges e JOIN symbols s ON e.source_id = s.id \
             LEFT JOIN symbols t ON e.target_id = t.id \
             LEFT JOIN files f ON t.file_id = f.id \
             WHERE s.name = ? \
             LIMIT {}",
            NEIGHBOR_CAP + 1
        );
        let mut callees = query_rows(conn, &callee_sql, &[&name], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        if callees.len() > NEIGHBOR_CAP {
            truncated = true;
            callees.truncate(NEIGHBOR_CAP);
        }
        for (callee, kind, path, repo, ekind) in callees {
            let Some(callee) = callee else { continue };
            if callee.is_empty() {
                continue;
            }
            add_node(
                &mut nodes,
                &callee,
                kind.as_deref().unwrap_or("external"),
                path.as_deref(),
                repo.as_deref(),
            );
            edges.push(json!({"source": name, "target": callee, "kind": ekind}));
        }

        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": edges,
            "metadata": {
                "scope": "symbol", "symbol": name,
                "node_count": nodes.len(), "edge_count": edges.len(),
                "truncated": truncated,
            }
        }))
    }

    fn is_vendored_path(path: &str) -> bool {
        let normalized = path.replace('\\', "/");
        let file = normalized.rsplit('/').next().unwrap_or_default();
        if file.contains(".min.") {
            return true;
        }
        let parts: Vec<&str> = normalized.split('/').collect();
        parts[..parts.len().saturating_sub(1)].iter().any(|p| {
            matches!(
                p.to_ascii_lowercase().as_str(),
                "vendor" | "dist" | "node_modules"
            )
        })
    }

    // The canonical classifier; viz keeps no local copy.
    use crate::tools_nav::is_test_symbol as shared_is_test_symbol;

    /// One curated scope: kept nodes, deduped internal edges, honest metadata.
    type ScopeGraph = (Map<String, Value>, Vec<Value>, Value);

    fn curated_scope_graph(
        conn: &Connection,
        include_tests: bool,
        path_filter: Option<&str>,
    ) -> Result<ScopeGraph, rusqlite::Error> {
        let where_clause = if path_filter.is_some() {
            "WHERE f.path LIKE ? ESCAPE '\\'"
        } else {
            ""
        };
        let sql = format!(
            "SELECT s.name, s.kind, f.path, f.repo_id, s.qualified_name, \
             (SELECT COUNT(*) FROM edges e WHERE e.target_id = s.id) + \
             (SELECT COUNT(*) FROM edges e WHERE e.source_id = s.id) AS degree \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             {where_clause} \
             ORDER BY degree DESC, s.name ASC"
        );
        let map = |r: &rusqlite::Row<'_>| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        };
        let rows = match path_filter {
            Some(f) => query_rows(conn, &sql, &[&f], map)?,
            None => query_rows(conn, &sql, &[], map)?,
        };
        let mut nodes: Map<String, Value> = Map::new();
        let mut eligible = 0usize;
        let mut vendored_excluded = 0usize;
        for (name, kind, path, repo, qualified) in rows {
            if is_vendored_path(&path) {
                vendored_excluded += 1;
                continue;
            }
            if !include_tests
                && shared_is_test_symbol(&path, &name, qualified.as_deref().unwrap_or("")).is_some()
            {
                continue;
            }
            eligible += 1;
            if eligible > SCOPE_CAP {
                continue;
            }
            add_node(&mut nodes, &name, &kind, Some(&path), Some(&repo));
        }
        let (edges, edges_truncated) = internal_edges(conn, &nodes)?;
        let mut edge_kinds: Map<String, Value> = Map::new();
        for e in &edges {
            let k = e["kind"].as_str().unwrap_or_default().to_string();
            let count = edge_kinds.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
            edge_kinds.insert(k, Value::from(count));
        }
        let meta = json!({
            "node_count": nodes.len(),
            "edge_count": edges.len(),
            "edge_kinds": edge_kinds,
            "tests_included": include_tests,
            "truncated": eligible > SCOPE_CAP,
            "edges_truncated": edges_truncated,
            "vendored_excluded": vendored_excluded,
        });
        Ok((nodes, edges, meta))
    }

    fn internal_edges(
        conn: &Connection,
        nodes: &Map<String, Value>,
    ) -> Result<(Vec<Value>, bool), rusqlite::Error> {
        if nodes.is_empty() {
            return Ok((vec![], false));
        }
        let names: Vec<String> = nodes.keys().cloned().collect();
        let ph = vec!["?"; names.len()].join(",");
        let sql = format!(
            "SELECT s1.name AS src, COALESCE(s2.name, e.target_name) AS tgt, e.kind \
             FROM edges e JOIN symbols s1 ON e.source_id = s1.id \
             LEFT JOIN symbols s2 ON e.target_id = s2.id \
             WHERE s1.name IN ({ph}) \
             AND COALESCE(s2.name, e.target_name) IN ({ph}) \
             LIMIT {}",
            SCOPE_EDGE_CAP + 1
        );
        let refs: Vec<&dyn rusqlite::ToSql> = names
            .iter()
            .chain(names.iter())
            .map(|n| n as &dyn rusqlite::ToSql)
            .collect();
        let rows: Vec<(String, String, String)> = conn
            .prepare(&sql)?
            .query_map(refs.as_slice(), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let truncated = rows.len() > SCOPE_EDGE_CAP;
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        let mut edges = Vec::new();
        for (src, tgt, kind) in rows.into_iter().take(SCOPE_EDGE_CAP) {
            if nodes.contains_key(&tgt) && seen.insert((src.clone(), tgt.clone(), kind.clone())) {
                edges.push(json!({"source": src, "target": tgt, "kind": kind}));
            }
        }
        Ok((edges, truncated))
    }

    /// Symbols in a module plus internal edges, degree-ranked and curated.
    pub fn get_module_graph(
        conn: &Connection,
        module: &str,
        include_tests: bool,
    ) -> Result<Graph, rusqlite::Error> {
        let filter = format!("%{}%", escape_like(module));
        let (nodes, edges, meta) = curated_scope_graph(conn, include_tests, Some(filter.as_str()))?;
        let mut metadata = Map::new();
        metadata.insert("scope".into(), Value::from("module"));
        metadata.insert("module".into(), Value::from(module));
        if let Value::Object(m) = meta {
            for (k, v) in m {
                metadata.insert(k, v);
            }
        }
        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": edges,
            "metadata": metadata,
        }))
    }

    fn callees_within(
        conn: &Connection,
        names: &[String],
    ) -> Result<HashMap<String, Vec<String>>, rusqlite::Error> {
        let mut callees: HashMap<String, Vec<String>> = HashMap::new();
        for chunk in names.chunks(200) {
            let ph = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT DISTINCT s1.name AS src, COALESCE(s2.name, e.target_name) AS tgt \
                 FROM edges e JOIN symbols s1 ON e.source_id = s1.id \
                 LEFT JOIN symbols s2 ON e.target_id = s2.id \
                 WHERE s1.name IN ({ph}) \
                 AND COALESCE(s2.name, e.target_name) IN ({ph})"
            );
            let refs: Vec<&dyn rusqlite::ToSql> = chunk
                .iter()
                .chain(chunk.iter())
                .map(|n| n as &dyn rusqlite::ToSql)
                .collect();
            let rows: Vec<(String, String)> = conn
                .prepare(&sql)?
                .query_map(refs.as_slice(), |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (src, tgt) in rows {
                callees.entry(src).or_default().push(tgt);
            }
        }
        Ok(callees)
    }

    /// Edge target for a depth>0 impact entry: its shallowest in-impact
    /// callee, never itself.
    fn parent_edge(
        entry: &str,
        entry_depth: i64,
        depths: &HashMap<String, i64>,
        callees: &HashMap<String, Vec<String>>,
        root: &str,
    ) -> String {
        let my_depth = depths.get(entry).copied().unwrap_or(entry_depth);
        let mut toward: Vec<(i64, String)> = Vec::new();
        let mut lateral: Vec<(i64, String)> = Vec::new();
        for callee in callees.get(entry).map(Vec::as_slice).unwrap_or(&[]) {
            if callee == entry {
                continue;
            }
            let Some(d) = depths.get(callee).copied() else {
                continue;
            };
            if d < my_depth {
                toward.push((d, callee.clone()));
            } else {
                lateral.push((d, callee.clone()));
            }
        }
        let pool = if !toward.is_empty() {
            &toward
        } else {
            &lateral
        };
        pool.iter()
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| root.to_string())
    }

    /// Recursive caller tree for impact analysis.
    pub fn get_impact_graph(
        conn: &Connection,
        name: &str,
        max_depth: i64,
    ) -> Result<Graph, rusqlite::Error> {
        let result = impact_analysis(conn, name, max_depth, false, 500)?;
        let mut nodes: Map<String, Value> = Map::new();
        let mut edges: Vec<Value> = Vec::new();
        add_node(&mut nodes, name, "focus", Some(""), Some(""));
        let mut depths: HashMap<String, i64> = HashMap::from([(name.to_string(), 0)]);
        for entry in &result.impacted {
            match depths.get(&entry.symbol).copied() {
                Some(cur) if entry.depth >= cur => {}
                _ => {
                    depths.insert(entry.symbol.clone(), entry.depth);
                }
            }
        }
        let all_names: Vec<String> = depths.keys().cloned().collect();
        let callees = callees_within(conn, &all_names)?;
        for entry in &result.impacted {
            add_node(
                &mut nodes,
                &entry.symbol,
                "caller",
                Some(&entry.file),
                Some(&entry.repo),
            );
            let target = if entry.depth == 0 {
                name.to_string()
            } else {
                parent_edge(&entry.symbol, entry.depth, &depths, &callees, name)
            };
            edges.push(json!({"source": entry.symbol, "target": target, "kind": "calls"}));
        }
        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": edges,
            "metadata": {
                "scope": "impact", "symbol": name, "depth": max_depth,
                "node_count": nodes.len(), "edge_count": edges.len(),
                "total": result.total, "truncated": result.truncated,
            }
        }))
    }

    fn group_by_top_level(
        conn: &Connection,
        repo: &str,
    ) -> Result<Vec<(String, i64)>, rusqlite::Error> {
        let repo_root: Option<String> = if repo.is_empty() {
            None
        } else {
            conn.query_row(
                "SELECT path FROM repos WHERE id = ?",
                rusqlite::params![repo],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?
        };
        let sql = if repo.is_empty() {
            "SELECT f.path AS path, COUNT(s.id) AS symbols \
             FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
             GROUP BY f.id"
        } else {
            "SELECT f.path AS path, COUNT(s.id) AS symbols \
             FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
             WHERE f.repo_id = ? \
             GROUP BY f.id"
        };
        let map = |r: &rusqlite::Row<'_>| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?));
        let rows: Vec<(String, i64)> = if repo.is_empty() {
            query_rows(conn, sql, &[], map)?
        } else {
            query_rows(conn, sql, &[&repo], map)?
        };
        let mut buckets: HashMap<String, i64> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for (mut p, count) in rows {
            if let Some(root) = &repo_root {
                let prefix = format!("{root}/");
                if p.starts_with(&prefix) {
                    p = p[prefix.len()..].to_string();
                }
            }
            let parts: Vec<&str> = p.split('/').collect();
            let key = if parts.len() >= 4 {
                parts[..3].join("/")
            } else if parts.len() >= 2 {
                parts[..parts.len() - 1].join("/")
            } else {
                parts[0].to_string()
            };
            if !buckets.contains_key(&key) {
                order.push(key.clone());
            }
            *buckets.entry(key).or_insert(0) += count;
        }
        let mut out: Vec<(String, i64)> = order
            .into_iter()
            .map(|k| (k.clone(), buckets[&k]))
            .collect();
        out.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        Ok(out)
    }

    /// Module structure of a repo with symbol counts; empty `repo` buckets every repo.
    pub fn get_repo_graph(conn: &Connection, repo: &str) -> Result<Graph, rusqlite::Error> {
        let buckets = group_by_top_level(conn, repo)?;
        let mut nodes: Map<String, Value> = Map::new();
        for (key, count) in buckets.iter().take(REPO_MAX_NODES) {
            let label = format!("{key} ({count})");
            add_node(&mut nodes, &label, "module", Some(""), Some(repo));
        }
        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": [],
            "metadata": {
                "scope": "repo", "repo": repo,
                "node_count": nodes.len(),
                "truncated": buckets.len() > REPO_MAX_NODES,
            }
        }))
    }

    /// The workspace's most-connected symbols as one canvas — the answer to
    /// an empty focal name for the scopes that dispatch here.
    pub fn get_symbol_overview(
        conn: &Connection,
        include_tests: bool,
        scope: &str,
    ) -> Result<Graph, rusqlite::Error> {
        let (nodes, edges, meta) = curated_scope_graph(conn, include_tests, None)?;
        let mut metadata = Map::new();
        metadata.insert("scope".into(), Value::from(scope));
        metadata.insert("focus".into(), Value::from(""));
        if let Value::Object(m) = meta {
            for (k, v) in m {
                metadata.insert(k, v);
            }
        }
        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": edges,
            "metadata": metadata,
        }))
    }

    /// Each requested symbol (all its same-name rows) + 1-hop callers/callees,
    /// capped per row per direction; blank names yield an empty graph.
    pub fn get_symbol_neighbors(
        conn: &Connection,
        names: &[String],
    ) -> Result<Graph, rusqlite::Error> {
        let mut requested: Vec<String> = Vec::new();
        for name in names {
            let trimmed = name.trim();
            if !trimmed.is_empty() && !requested.iter().any(|n| n == trimmed) {
                requested.push(trimmed.to_string());
            }
        }
        let mut nodes: Map<String, Value> = Map::new();
        let mut edges: Vec<Value> = Vec::new();
        let mut truncated = false;
        if !requested.is_empty() {
            let ph = vec!["?"; requested.len()].join(",");
            let refs: Vec<&dyn rusqlite::ToSql> = requested
                .iter()
                .map(|n| n as &dyn rusqlite::ToSql)
                .collect();
            let focal_rows: Vec<(String, String, String, String, String)> = query_rows(
                conn,
                &format!(
                    "SELECT s.id AS sid, s.name, s.kind, f.path, f.repo_id \
                     FROM symbols s JOIN files f ON s.file_id = f.id \
                     WHERE s.name IN ({ph})"
                ),
                &refs,
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    ))
                },
            )?;
            for (sid, name, kind, path, repo) in focal_rows {
                add_node(&mut nodes, &name, &kind, Some(&path), Some(&repo));
                let caller_sql = format!(
                    "SELECT s.name AS caller, s.kind AS ckind, f.path, f.repo_id, e.kind AS ekind \
                     FROM edges e JOIN symbols s ON e.source_id = s.id \
                     JOIN files f ON s.file_id = f.id \
                     WHERE e.target_id = ? LIMIT {}",
                    NEIGHBOR_CAP + 1
                );
                let callers: Vec<(String, String, String, String, String)> =
                    query_rows(conn, &caller_sql, &[&sid], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })?;
                let mut callers = callers;
                if callers.len() > NEIGHBOR_CAP {
                    truncated = true;
                    callers.truncate(NEIGHBOR_CAP);
                }
                for (caller, ckind, path, repo, ekind) in callers {
                    add_node(&mut nodes, &caller, &ckind, Some(&path), Some(&repo));
                    edges.push(json!({"source": caller, "target": name, "kind": ekind}));
                }
                let callee_sql = format!(
                    "SELECT COALESCE(t.name, e.target_name) AS callee, t.kind, f.path, f.repo_id, \
                     e.kind AS ekind \
                     FROM edges e LEFT JOIN symbols t ON e.target_id = t.id \
                     LEFT JOIN files f ON t.file_id = f.id \
                     WHERE e.source_id = ? LIMIT {}",
                    NEIGHBOR_CAP + 1
                );
                type CalleeRow = (
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    String,
                );
                let callees: Vec<CalleeRow> = query_rows(conn, &callee_sql, &[&sid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?;
                let mut callees = callees;
                if callees.len() > NEIGHBOR_CAP {
                    truncated = true;
                    callees.truncate(NEIGHBOR_CAP);
                }
                for (callee, kind, path, repo, ekind) in callees {
                    let Some(callee) = callee else { continue };
                    add_node(
                        &mut nodes,
                        &callee,
                        kind.as_deref().unwrap_or("external"),
                        path.as_deref(),
                        repo.as_deref(),
                    );
                    edges.push(json!({"source": name, "target": callee, "kind": ekind}));
                }
            }
        }
        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": edges,
            "metadata": {
                "scope": "neighbors", "requested": requested,
                "node_count": nodes.len(), "edge_count": edges.len(),
                "truncated": truncated,
            }
        }))
    }

    /// Cross-repo dependency map over a resolved namespace map.
    pub fn get_deps_graph(
        conn: &Connection,
        namespaces: &[(String, String)],
    ) -> Result<Graph, rusqlite::Error> {
        let repos: Vec<String> = query_rows(conn, "SELECT id FROM repos", &[], |r| r.get(0))?;
        let mut nodes: Map<String, Value> = Map::new();
        let mut edges: Vec<Value> = Vec::new();
        for repo in &repos {
            add_node(&mut nodes, repo, "repo", Some(""), Some(repo));
            let deps = cross_repo_deps(conn, repo, namespaces)?;
            for d in &deps.dependencies {
                edges.push(json!({
                    "source": repo, "target": d.repo, "kind": "depends",
                    "label": d.evidence,
                }));
            }
        }
        Ok(json!({
            "nodes": nodes.values().cloned().collect::<Vec<_>>(),
            "edges": edges,
            "metadata": {"scope": "deps", "node_count": nodes.len(), "edge_count": edges.len()},
        }))
    }

    const HTML_CSS: &str = "\n:root { color-scheme: light dark; }\nbody { margin: 0; padding: 1rem; font: 14px/1.5 system-ui, sans-serif; }\n#cairn-graph { height: 75vh; border: 1px solid #888; border-radius: 8px; }\ndetails { margin-top: 1rem; }\npre { overflow-x: auto; padding: 0.75rem; border: 1px solid #888; border-radius: 8px; }\n";

    const HTML_BOOTSTRAP: &str = "\n(function () {\n  var payload = JSON.parse(\n    document.getElementById(\"cairn-graph-data\").textContent\n  );\n  var nodes = payload.nodes.map(function (n) {\n    var tip = n.kind ? n.id + \" (\" + n.kind + \")\" : n.id;\n    return { id: n.id, label: n.id, title: tip };\n  });\n  var edges = payload.edges\n    .filter(function (e) { return e.source && e.target; })\n    .map(function (e) {\n      return {\n        from: e.source,\n        to: e.target,\n        label: e.label || e.kind || undefined,\n        arrows: \"to\",\n      };\n    });\n  new vis.Network(\n    document.getElementById(\"cairn-graph\"),\n    { nodes: nodes, edges: edges },\n    { interaction: { hover: true } }\n  );\n})();\n";

    fn html_escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#x27;")
    }

    /// Escape for an HTML text node while keeping `-->` readable.
    fn html_text(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;")
    }

    /// The pre-serialized graph JSON escaped for a `<script>` element.
    fn script_json(graph_json: &str) -> String {
        graph_json.replace('<', "\\u003c")
    }

    fn utc_today() -> String {
        let days = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() / 86_400)
            .unwrap_or(0);
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        format!("{y:04}-{m:02}-{d:02}")
    }
}

#[cfg(test)]
mod tests {
    //! Impact traversal, trace, taint, path, deps and Mermaid contracts on a synthetic store.

    use std::collections::HashSet;

    use serde_json::{Value, json};

    use super::cross_repo::cross_repo_deps;
    use super::impact::impact_analysis_seeded;
    use super::taint::{
        PATTERN_CAP, TaintPath, find_paths_registry, find_paths_registry_limited,
        find_symbol_paths, find_symbol_paths_limited, intersect_seeds_registry,
        resolve_pattern_symbols, resolve_pattern_symbols_capped,
    };
    use super::trace::trace_flow_opts;
    use super::viz::{get_impact_graph, to_mermaid};
    use crate::graph::trace_flow;

    fn store() -> rusqlite::Connection {
        let conn =
            cairn_store::schema::open_initialized(std::path::Path::new(":memory:")).expect("store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'src/app.py', 'python');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
               VALUES ('s-invoke-a', 'f1', 'invoke', 'A.invoke', 'method', 1, 2),
                      ('s-invoke-b', 'f1', 'invoke', 'B.invoke', 'method', 4, 5),
                      ('s-caller', 'f1', 'caller', 'caller', 'function', 8, 9);
             INSERT INTO edges (id, source_id, target_id, kind, resolution)
               VALUES ('e1', 's-caller', 's-invoke-a', 'call', 'exact'),
                      ('e2', 's-caller', 's-invoke-b', 'call', 'exact');",
        )
        .expect("seed rows");
        conn
    }

    fn seed(conn: &rusqlite::Connection, sql: &str) {
        conn.execute_batch(sql).expect("extra rows");
    }

    /// Frontier wider than one `IN_CHUNK` (400): `m0001` lands in the first
    /// chunk and `m0450` in the second, all one exact hop from `caller`.
    fn wide_store() -> rusqlite::Connection {
        let conn = store();
        seed(
            &conn,
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 450)
             INSERT INTO symbols (id, file_id, name, qualified_name, kind)
               SELECT 's-m' || printf('%04d', i), 'f1', 'm' || printf('%04d', i),
                      'm' || printf('%04d', i), 'function' FROM seq;
             WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 450)
             INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
               SELECT 'e-m' || printf('%04d', i), 's-caller', 's-m' || printf('%04d', i),
                      'm' || printf('%04d', i), 'call', 'exact' FROM seq;",
        );
        conn
    }

    fn hop_labels(paths: &[super::taint::SymbolPath]) -> Vec<Vec<(String, String)>> {
        paths
            .iter()
            .map(|p| {
                p.hops
                    .iter()
                    .map(|h| (h.symbol.clone(), h.resolution.clone()))
                    .collect()
            })
            .collect()
    }

    fn ids(values: &[&str]) -> HashSet<String> {
        values.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn closure_fast_path_keeps_direct_callers_of_an_overloaded_seed() {
        let conn = store();
        // The closure builder dedupes by (source, target name), so only one
        // of the two `invoke` targets survives the build.
        conn.execute(
            "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s-caller', 'invoke', 's-invoke-a', 1)",
            [],
        )
        .expect("closure row");
        let impacted: Vec<(String, i64)> =
            impact_analysis_seeded(&conn, "invoke", "s-invoke-b", 2, 100, false)
                .expect("impact")
                .impacted
                .into_iter()
                .map(|e| (e.symbol, e.depth))
                .collect();
        assert_eq!(impacted, vec![("caller".to_string(), 0)]);
    }

    /// Store with a fresh closure whose only row names the seed's caller.
    fn fresh_closure_store(depth: Option<&str>) -> rusqlite::Connection {
        let conn = store();
        conn.execute_batch("INSERT INTO closure_state (key, value) VALUES ('stale', '0')")
            .expect("stale marker");
        if let Some(depth) = depth {
            conn.execute(
                "INSERT INTO closure_state (key, value) VALUES ('depth', ?1)",
                [depth],
            )
            .expect("depth marker");
        }
        conn.execute(
            "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s-caller', 'invoke', 's-invoke-a', 1)",
            [],
        )
        .expect("closure row");
        conn
    }

    #[test]
    fn a_closure_built_shallower_than_the_query_is_not_served() {
        // A query of `d` hops reads rows through distance `d + 1`, so the
        // closure must be built at least one level deeper than the query.
        let shallow = fresh_closure_store(Some("1"));
        assert!(
            !super::impact::closure_ready_for(&shallow, 1),
            "a depth-1 closure lacks the distance-2 rows a depth-1 query reads"
        );
        assert!(!super::impact::closure_ready_for(&shallow, 3));
        let deep = fresh_closure_store(Some("4"));
        assert!(super::impact::closure_ready_for(&deep, 3));
        assert!(
            super::impact::closure_ready_for(&deep, 1),
            "a deeper closure serves a shallower query"
        );
        // A closure that records no depth was built to the default.
        let undated = fresh_closure_store(None);
        assert!(super::impact::closure_ready_for(&undated, 3));
    }

    #[test]
    fn impact_graph_metadata_reports_a_truncated_traversal() {
        let small = store();
        let graph = get_impact_graph(&small, "invoke", 5).expect("impact graph");
        assert_eq!(graph["metadata"]["truncated"], Value::Bool(false));

        // 600 direct callers overflow the 500-entry impact budget.
        let wide = store();
        seed(
            &wide,
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 600)
             INSERT INTO symbols (id, file_id, name, kind)
               SELECT 's-c' || printf('%04d', i), 'f1', 'c' || printf('%04d', i), 'function' FROM seq;
             WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 600)
             INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
               SELECT 'e-c' || printf('%04d', i), 's-c' || printf('%04d', i), 's-invoke-a',
                      'invoke', 'call', 'exact' FROM seq;",
        );
        let graph = get_impact_graph(&wide, "invoke", 5).expect("impact graph");
        assert_eq!(graph["metadata"]["truncated"], Value::Bool(true));
    }

    #[test]
    fn closure_fast_path_matches_the_dfs_without_a_closure_table() {
        let conn = store();
        for seed in ["s-invoke-a", "s-invoke-b"] {
            let dfs =
                impact_analysis_seeded(&conn, "invoke", seed, 2, 100, false).expect("dfs impact");
            assert_eq!(dfs.impacted.len(), 1, "seed {seed}");
            assert_eq!(dfs.impacted[0].symbol, "caller");
        }
    }

    #[test]
    fn default_depth_rides_the_closure_fast_path() {
        let conn = store();
        conn.execute(
            "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s-caller', 'invoke', 's-invoke-a', 1)",
            [],
        )
        .expect("closure row");
        // The MCP default depth is 3 (< CLOSURE_MAX_DEPTH): both entry points
        // must agree with the DFS result at that depth.
        let dfs = crate::graph::impact_analysis(&conn, "invoke", 3, false, 100).expect("impact");
        assert!(
            dfs.impacted.iter().any(|e| e.symbol == "caller"),
            "closure path must surface the caller: {:?}",
            dfs.impacted
        );
        let nav = crate::tools_nav::impact_analysis(&conn, "invoke", 3, false, 100, None)
            .expect("nav impact");
        assert!(
            nav.impacted.iter().any(|e| e.symbol == "caller"),
            "nav layer must ride the same fast path: {} entries",
            nav.impacted.len()
        );
    }

    #[test]
    fn empty_taint_category_finds_no_paths() {
        let conn = store();
        let sinks = vec![("sql".to_string(), vec!["execute".to_string()])];
        let no_sources = vec![("http".to_string(), Vec::new())];
        assert_eq!(
            find_paths_registry(&conn, &no_sources, &sinks, "http", "sql", false, 4)
                .expect("empty source category")
                .len(),
            0
        );
        assert_eq!(
            find_paths_registry(&conn, &sinks, &no_sources, "sql", "http", false, 4)
                .expect("empty sink category")
                .len(),
            0
        );
        let seeds = HashSet::from(["caller".to_string()]);
        assert_eq!(
            intersect_seeds_registry(&conn, &(no_sources, sinks), &seeds, false,)
                .expect("registry with an empty side")
                .len(),
            0
        );
    }

    #[test]
    fn a_taint_budget_returns_a_prefix_of_the_paths_with_hop_lines() {
        let conn = store();
        seed(
            &conn,
            "INSERT INTO symbols (id, file_id, name, kind, line_start, line_end) VALUES
                ('s-a', 'f1', 'a', 'function', 12, 13),
                ('s-b', 'f1', 'b', 'function', 16, 17),
                ('s-step', 'f1', 'step', 'function', 20, 21);
             INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution, line) VALUES
                ('e-ca', 's-caller', 's-a', 'a', 'calls', 'exact', 9),
                ('e-cb', 's-caller', 's-b', 'b', 'calls', 'exact', 10),
                ('e-as', 's-a', 's-step', 'step', 'calls', 'exact', 12),
                ('e-bs', 's-b', 's-step', 'step', 'calls', 'exact', 16);",
        );
        let sources = vec![("src".to_string(), vec!["invoke".to_string()])];
        let sinks = vec![("sink".to_string(), vec!["step".to_string()])];
        let all = find_paths_registry(&conn, &sources, &sinks, "src", "sink", false, 4)
            .expect("every path");
        assert_eq!(all.len(), 2, "{all:?}");
        let registry = (sources, sinks);

        let one = find_paths_registry_limited(&conn, &registry, "src", "sink", false, 4, 1)
            .expect("budgeted paths");
        assert_eq!(one.len(), 1, "{one:?}");
        let chain = |path: &TaintPath| {
            path.hops
                .iter()
                .map(|hop| (hop.symbol.clone(), hop.line))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            chain(&one[0]),
            chain(&all[0]),
            "a budget keeps the first paths"
        );
        assert_eq!(
            all[0].hops[0].line,
            Some(8),
            "the entry carries its definition line"
        );
        assert_eq!(
            find_paths_registry_limited(&conn, &registry, "src", "sink", false, 4, 0)
                .expect("zero budget")
                .len(),
            0
        );
    }

    #[test]
    fn trace_flow_with_an_unknown_entry_id_is_empty() {
        let conn = store();
        seed(
            &conn,
            "INSERT INTO files (id, repo_id, path, language) VALUES ('f2', 'r', 'src/run.py', 'python');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind)
               VALUES ('s-run', 'f2', 'run', 'run', 'function'),
                      ('s-step', 'f2', 'step', 'step', 'function');
             INSERT INTO edges (id, source_id, target_id, kind, resolution)
               VALUES ('e-run', 's-run', 's-step', 'call', 'exact');",
        );
        let known = trace_flow_opts(&conn, "run", 5, Some("s-run"));
        assert_eq!(known.total, 2);
        // A stale or mistyped id must not degrade to the by-name trace.
        let unknown = trace_flow_opts(&conn, "run", 5, Some("stale-or-typo"));
        assert!(unknown.chain.is_empty());
        assert_eq!(
            (unknown.total, unknown.truncated, unknown.cycles.len()),
            (0, false, 0)
        );
    }

    #[test]
    fn flow_chain_breaks_name_ties_by_repo_file_and_id() {
        let conn = store();
        seed(
            &conn,
            "INSERT INTO repos (id, name, path, language) VALUES ('z', 'z', '.', 'rust');
             INSERT INTO files (id, repo_id, path, language) VALUES
                ('fd', 'r', 'd.rs', 'rust'), ('fc', 'r', 'c.rs', 'rust'),
                ('fb', 'r', 'b.rs', 'rust'), ('fa', 'r', 'a.rs', 'rust'),
                ('fz', 'z', 'z.rs', 'rust');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind) VALUES
                ('s-entry', 'f1', 'entry', 'entry', 'function'),
                ('s-fmt-d', 'fd', 'fmt', 'fmt', 'function'),
                ('s-fmt-c', 'fc', 'fmt', 'fmt', 'function'),
                ('s-fmt-b', 'fb', 'fmt', 'fmt', 'function'),
                ('s-fmt-a2', 'fa', 'fmt', 'fmt', 'function'),
                ('s-fmt-a1', 'fa', 'fmt', 'fmt', 'function'),
                ('s-fmt-z', 'fz', 'fmt', 'fmt', 'function');
             INSERT INTO edges (id, source_id, target_id, kind, resolution) VALUES
                ('e-d', 's-entry', 's-fmt-d', 'call', 'exact'),
                ('e-c', 's-entry', 's-fmt-c', 'call', 'exact'),
                ('e-b', 's-entry', 's-fmt-b', 'call', 'exact'),
                ('e-a2', 's-entry', 's-fmt-a2', 'call', 'exact'),
                ('e-a1', 's-entry', 's-fmt-a1', 'call', 'exact'),
                ('e-z', 's-entry', 's-fmt-z', 'call', 'exact');",
        );
        let flow = trace_flow(&conn, "entry", 3);
        let order: Vec<(&str, &str, &str)> = flow
            .chain
            .iter()
            .map(|n| (n.repo.as_str(), n.file.as_str(), n.id.as_str()))
            .collect();
        assert_eq!(
            order,
            [
                ("r", "src/app.py", "s-entry"),
                ("r", "a.rs", "s-fmt-a1"),
                ("r", "a.rs", "s-fmt-a2"),
                ("r", "b.rs", "s-fmt-b"),
                ("r", "c.rs", "s-fmt-c"),
                ("r", "d.rs", "s-fmt-d"),
                ("z", "z.rs", "s-fmt-z"),
            ]
        );
    }

    #[test]
    fn path_fuzzy_prefers_an_exact_edge_of_equal_length() {
        let conn = wide_store();
        seed(
            &conn,
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind)
               VALUES ('s-x', 'f1', 'x', 'x', 'function');
             INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution) VALUES
                ('e-amb', 's-m0001', 's-x', 'x', 'call', 'ambiguous'),
                ('e-exact', 's-m0450', 's-x', 'x', 'call', 'exact');",
        );
        let paths =
            find_symbol_paths(&conn, &ids(&["s-caller"]), &ids(&["s-x"]), true, 3).expect("paths");
        assert_eq!(
            hop_labels(&paths),
            vec![vec![
                ("caller".to_string(), "exact".to_string()),
                ("m0450".to_string(), "exact".to_string()),
                ("x".to_string(), "exact".to_string()),
            ]]
        );
    }

    #[test]
    fn path_endpoints_are_capped_and_the_walk_stops_at_the_limit() {
        let conn = wide_store();
        let (capped, truncated) = resolve_pattern_symbols_capped(&conn, "m0").expect("capped");
        assert_eq!((capped.len(), truncated), (PATTERN_CAP, true));
        assert_eq!(
            resolve_pattern_symbols(&conn, "m0")
                .expect("uncapped")
                .len(),
            450
        );

        // `zzz` is one hop away and `aaa` two; the sort orders by target name.
        seed(
            &conn,
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind) VALUES
                ('s-mid', 'f1', 'mid', 'mid', 'function'),
                ('s-zzz', 'f1', 'zzz', 'zzz', 'function'),
                ('s-aaa', 'f1', 'aaa', 'aaa', 'function');
             INSERT INTO edges (id, source_id, target_id, kind, resolution) VALUES
                ('e-mid', 's-caller', 's-mid', 'call', 'exact'),
                ('e-zzz', 's-caller', 's-zzz', 'call', 'exact'),
                ('e-aaa', 's-mid', 's-aaa', 'call', 'exact');",
        );
        let (from, to) = (ids(&["s-caller"]), ids(&["s-zzz", "s-aaa"]));
        let first = find_symbol_paths_limited(&conn, &from, &to, false, 3, 1).expect("one path");
        assert_eq!(
            hop_labels(&first),
            vec![vec![
                ("caller".to_string(), "exact".to_string()),
                ("zzz".to_string(), "exact".to_string()),
            ]]
        );
        let both = find_symbol_paths(&conn, &from, &to, false, 3).expect("every path");
        assert_eq!(
            hop_labels(&both),
            vec![
                vec![
                    ("caller".to_string(), "exact".to_string()),
                    ("mid".to_string(), "exact".to_string()),
                    ("aaa".to_string(), "exact".to_string()),
                ],
                vec![
                    ("caller".to_string(), "exact".to_string()),
                    ("zzz".to_string(), "exact".to_string()),
                ],
            ]
        );
        let two = find_symbol_paths_limited(&conn, &from, &to, false, 3, 2).expect("two paths");
        assert_eq!(hop_labels(&two), hop_labels(&both));
        assert!(
            find_symbol_paths_limited(&conn, &from, &to, false, 3, 0)
                .expect("no budget")
                .is_empty()
        );
    }

    #[test]
    fn deps_list_every_matching_namespace_and_name_unknown_repos() {
        let conn = store();
        seed(
            &conn,
            "INSERT INTO repos (id, name, path, language) VALUES ('sdk', 'sdk', '.', 'kotlin');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f-app', 'r', 'app.py', 'python');
             INSERT INTO imports (id, file_id, imported_path) VALUES
                ('i1', 'f-app', 'ns.zeta'),
                ('i2', 'f-app', 'ns.alpha'),
                ('i3', 'f-app', 'ns.zeta'),
                ('i4', 'f-app', 'ns.alpha.x'),
                ('i5', 'f-app', 'ghost.ns'),
                ('i6', 'f-app', 'ghost.ns');",
        );
        let namespaces = [
            ("ns.alpha", "sdk"),
            ("ns.zeta", "sdk"),
            ("ghost.ns", "ghost-sdk"),
        ]
        .map(|(ns, owner)| (ns.to_string(), owner.to_string()))
        .to_vec();
        let deps = cross_repo_deps(&conn, "r", &namespaces).expect("deps");
        let rows: Vec<(String, String, i64)> = deps
            .dependencies
            .iter()
            .map(|d| (d.repo.clone(), d.evidence.clone(), d.count))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("sdk".to_string(), "ns.alpha, ns.zeta".to_string(), 4),
                ("ghost-sdk".to_string(), "ghost.ns".to_string(), 2),
            ]
        );
        // `ghost-sdk` owns a namespace but is not a repo: a typo in the namespace table.
        assert_eq!(deps.unknown_repos, ["ghost-sdk"]);
        assert!(deps.dependents.is_empty());
        let unknown = cross_repo_deps(&conn, "no-such-repo", &namespaces).expect("unknown repo");
        assert_eq!(unknown.unknown_repos, ["no-such-repo"]);
        assert!(unknown.dependencies.is_empty() && unknown.dependents.is_empty());
    }

    #[test]
    fn mermaid_ids_never_collide_with_statement_keywords() {
        // Every statement keyword is prefixed; every other id stays as it was.
        let keywords = [
            "end",
            "style",
            "class",
            "classDef",
            "click",
            "subgraph",
            "graph",
            "flowchart",
            "direction",
            "default",
            "linkStyle",
        ];
        let mut nodes: Vec<serde_json::Value> = keywords
            .iter()
            .map(|id| json!({"id": id, "kind": "function"}))
            .collect();
        nodes.push(json!({"id": "endpoint", "kind": "function"}));
        nodes.push(json!({"id": "defaults", "kind": "class"}));
        let graph = json!({
            "nodes": nodes,
            "edges": [
                {"source": "click", "target": "end"},
                {"source": "defaults", "target": "endpoint"},
            ],
            "metadata": {"scope": "symbol"},
        });
        let mut expected = String::from("graph LR\n");
        for keyword in keywords {
            expected.push_str(&format!("    n_{keyword}({keyword})\n"));
        }
        expected.push_str(
            "    endpoint(endpoint)\n    \
             defaults[defaults]\n\n    \
             n_click -->n_end\n    \
             defaults -->endpoint\n",
        );
        assert_eq!(to_mermaid(&graph), expected);

        // The prefixed form never takes an id another node already has.
        let taken = json!({
            "nodes": [
                {"id": "end", "kind": "function"},
                {"id": "n_end", "kind": "function"},
            ],
            "edges": [],
            "metadata": {"scope": "symbol"},
        });
        assert_eq!(
            to_mermaid(&taken),
            "graph LR\n    n_end_1(end)\n    n_end(n_end)\n\n"
        );

        // An endpoint missing from the nodes keeps one id across all of its edges.
        let dangling = json!({
            "nodes": [
                {"id": "a", "kind": "function"},
                {"id": "b", "kind": "function"},
            ],
            "edges": [
                {"source": "a", "target": "end"},
                {"source": "b", "target": "end"},
            ],
            "metadata": {"scope": "symbol"},
        });
        assert_eq!(
            to_mermaid(&dangling),
            "graph LR\n    a(a)\n    b(b)\n\n    a -->n_end\n    b -->n_end\n"
        );

        // A dangling keyword endpoint never reuses an id already taken by an earlier dangling edge.
        let dangling_taken = json!({
            "nodes": [{"id": "a", "kind": "function"}],
            "edges": [
                {"source": "a", "target": "n_end"},
                {"source": "a", "target": "end"},
                {"source": "a", "target": "end"},
            ],
            "metadata": {"scope": "symbol"},
        });
        assert_eq!(
            to_mermaid(&dangling_taken),
            "graph LR\n    a(a)\n\n    a -->n_end\n    a -->n_end_1\n    a -->n_end_1\n"
        );
    }

    #[test]
    fn graph_edge_queries_omit_edge_column_while_nav_reads_it() {
        let minimal = rusqlite::Connection::open_in_memory().expect("in-memory db");
        minimal
            .execute_batch(
                "CREATE TABLE repos (id TEXT PRIMARY KEY, name TEXT, path TEXT);
                 CREATE TABLE files (id TEXT PRIMARY KEY, repo_id TEXT, path TEXT);
                 CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id TEXT, name TEXT,
                     qualified_name TEXT, kind TEXT, line_start INTEGER, line_end INTEGER);
                 CREATE TABLE edges (id TEXT PRIMARY KEY, source_id TEXT, target_id TEXT,
                     target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
                 INSERT INTO repos VALUES ('r', 'r', '.');
                 INSERT INTO files VALUES ('f1', 'r', 'a.py');
                 INSERT INTO symbols VALUES
                     ('s1', 'f1', 'caller', 'caller', 'function', 1, 5),
                     ('s2', 'f1', 'callee', 'callee', 'function', 6, 9);
                 INSERT INTO edges VALUES ('e1', 's1', 's2', 'callee', 'calls', 3, 'exact');",
            )
            .expect("minimal schema");
        let callers = super::get_callers(&minimal, "callee", false, 10, None).expect("callers");
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].caller_name, "caller");
        let callees = super::get_callees(&minimal, "caller", false, 10, None).expect("callees");
        assert_eq!(callees.len(), 1);
        assert_eq!(callees[0].callee_name.as_deref(), Some("callee"));
        let impact = super::impact_analysis(&minimal, "callee", 3, false, 10).expect("impact");
        assert_eq!(impact.total, 1);

        let full = store();
        full.execute("UPDATE edges SET \"column\" = 7 WHERE id = 'e1'", [])
            .expect("set edge column");
        let nav_callers =
            crate::tools_nav::get_callers(&full, "invoke", false, 10, None, &["s-invoke-a".into()])
                .expect("nav callers");
        assert_eq!(nav_callers[0].edge_column, Some(7));
        let nav_callees =
            crate::tools_nav::get_callees(&full, "caller", false, 10, None, &["s-caller".into()])
                .expect("nav callees");
        assert!(nav_callees.iter().any(|c| c.edge_column == Some(7)));
    }
}
