//! Seed-to-seed symbol paths: the shortest structural hop chains behind `cairn path` and `explore`.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::STRUCTURAL_EDGE_KINDS;

const IN_CHUNK: usize = 400;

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

fn seed_rows(conn: &Connection, ids: &HashSet<String>) -> Result<Vec<SeedSymbol>, rusqlite::Error> {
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
