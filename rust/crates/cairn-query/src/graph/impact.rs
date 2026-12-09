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
