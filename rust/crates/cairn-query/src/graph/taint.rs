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
    let mut names: Vec<&'static str> = table.iter().flat_map(|(_, n)| n.iter().copied()).collect();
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

/// Bound parameters the seed gate may use before it defers to the full walk.
const MAX_GATE_PARAMS: usize = 500;

/// Whether a symbol named in `seeds` calls any of `names`; reads only the seeds' own edges.
fn any_seed_calls(
    conn: &Connection,
    seeds: &HashSet<String>,
    names: &[String],
) -> Result<bool, rusqlite::Error> {
    if names.is_empty() {
        return Ok(false);
    }
    if seeds.len() + names.len() > MAX_GATE_PARAMS {
        return Ok(true);
    }
    let seed_ph = vec!["?"; seeds.len()].join(",");
    let name_ph = vec!["?"; names.len()].join(",");
    let kind_ph = vec!["?"; CALL_EDGE_KINDS.len()].join(",");
    let sql = format!(
        "SELECT 1 FROM symbols s \
         JOIN edges e ON e.source_id = s.id \
         LEFT JOIN symbols t ON t.id = e.target_id \
         WHERE s.name IN ({seed_ph}) \
           AND COALESCE(t.name, e.target_name) IN ({name_ph}) \
           AND e.kind IN ({kind_ph}) \
         LIMIT 1"
    );
    let mut refs: Vec<&dyn rusqlite::ToSql> =
        seeds.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    refs.extend(names.iter().map(|n| n as &dyn rusqlite::ToSql));
    refs.extend(CALL_EDGE_KINDS.iter().map(|k| k as &dyn rusqlite::ToSql));
    let mut stmt = conn.prepare(&sql)?;
    stmt.exists(refs.as_slice())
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

fn hop_chain(hop_id: &str, parent: &HashMap<String, (Option<String>, TaintHop)>) -> Vec<TaintHop> {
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
    // A path touches a seed only as its entry (a caller of a source) or its
    // terminator (a caller of a sink); a seed that is neither needs no walk.
    let registry_names: Vec<String> = from_names.iter().chain(&to_names).cloned().collect();
    if !any_seed_calls(conn, seeds, &registry_names)? {
        return Ok(vec![]);
    }
    let entries = symbols_calling(conn, &from_names)?;
    let terminators = symbols_calling(conn, &to_names)?;
    let seed_is_terminator = terminators.iter().any(|t| seeds.contains(&t.name));
    if !seed_is_terminator && !entries.iter().any(|e| seeds.contains(&e.name)) {
        return Ok(vec![]);
    }
    let terminator_ids: HashSet<String> = terminators.into_iter().map(|t| t.id).collect();
    let mut paths = Vec::new();
    for entry in entries
        .iter()
        .filter(|e| seed_is_terminator || seeds.contains(&e.name))
    {
        for hops in paths_from_entry(
            conn,
            entry,
            &terminator_ids,
            fuzzy,
            CLOSURE_MAX_DEPTH,
            usize::MAX,
        )? {
            if seeds.contains(&hops[0].symbol) || seeds.contains(&hops[hops.len() - 1].symbol) {
                paths.push(TaintPath { hops });
            }
        }
    }
    Ok(paths)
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
