//! Impact walk over precise and inferred links together.

use std::collections::{HashMap, HashSet};

use cairn_store::schema::has_type_links;
use rusqlite::{Connection, params};

use super::inferred::{SECTION_ROWS, cut_line, inferred_callers};
use super::{Precision, STRUCTURAL_EDGE_KINDS};
use crate::tools_nav::is_test_symbol;

/// Symbols looked at below the inferred callers when the precise walk stopped at the cap.
const RECHECK_LIMIT: usize = 20_000;

/// One symbol that reaches the changed one only through an inferred link.
#[derive(Clone, Debug)]
pub struct InferredImpactRow {
    pub id: String,
    pub symbol: String,
    pub file: String,
    pub repo: String,
    /// Line of the call that leads on to the changed symbol.
    pub line: Option<i64>,
    pub depth: i64,
    /// What that call runs: `Class.name` for an inferred hop, else the plain symbol name.
    pub target: String,
    pub reason: String,
    /// The route shown runs through an implementation in a test file.
    pub test: bool,
}

/// The inferred part of an impact answer.
#[derive(Clone, Debug, Default)]
pub struct InferredImpact {
    pub rows: Vec<InferredImpactRow>,
    pub total: usize,
    pub tests_excluded: usize,
    /// A walk stopped at the cap, so `total` is a minimum.
    pub truncated: bool,
}

impl InferredImpact {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.tests_excluded == 0
    }
}

/// True when the store holds at least one inferred link.
pub fn has_inferred_links(conn: &Connection) -> rusqlite::Result<bool> {
    if !has_type_links(conn) {
        return Ok(false);
    }
    conn.query_row("SELECT EXISTS(SELECT 1 FROM inferred_links)", [], |row| {
        row.get(0)
    })
}

/// Symbols that reach one of `seed_ids` within `max_depth` hops only through at least one
/// inferred link; `precise_ids` are the symbols the precise part already shows. A strict answer
/// leaves out these alone, so a caller it dropped as name-only is still listed.
pub fn inferred_impact(
    conn: &Connection,
    seed_ids: &[String],
    precise_ids: &HashSet<String>,
    max_depth: i64,
    cap: usize,
    include_tests: bool,
    precision: Precision,
) -> rusqlite::Result<InferredImpact> {
    let precise = PreciseReach::walk(conn, seed_ids, max_depth, cap)?;
    let in_precise_part = |id: &String| {
        precise_ids.contains(id) || (precision != Precision::Strict && precise.reached.contains(id))
    };
    let mut result = InferredImpact {
        truncated: precise.cut,
        ..InferredImpact::default()
    };
    let mut hidden_tests: Vec<String> = Vec::new();
    let mut through_test: HashMap<String, bool> = HashMap::new();
    let mut inferred_level: Vec<String> = Vec::new();
    'levels: for (hops, depth) in (0..=max_depth).enumerate() {
        let precise_level = precise.levels.get(hops).map_or(&[][..], Vec::as_slice);
        if precise_level.is_empty() && inferred_level.is_empty() {
            break;
        }
        let callers = level_callers(conn, precise_level, &inferred_level, &through_test, depth)?;
        inferred_level.clear();
        for row in callers {
            if through_test.contains_key(&row.id) {
                continue;
            }
            through_test.insert(row.id.clone(), row.test);
            let is_seed = seed_ids.contains(&row.id);
            if !is_seed {
                inferred_level.push(row.id.clone());
            }
            let calls_only_itself = is_seed && seed_ids.len() == 1;
            if calls_only_itself || in_precise_part(&row.id) {
                continue;
            }
            if !include_tests && is_test_symbol(&row.file, &row.symbol, "").is_some() {
                hidden_tests.push(row.id);
            } else if result.rows.len() == cap {
                result.truncated = true;
                break 'levels;
            } else {
                result.rows.push(row);
            }
        }
    }
    if precise.cut && precision != Precision::Strict {
        let found = result.rows.iter().map(|row| &row.id).chain(&hidden_tests);
        let also_precise = precise.reached_past_cut(conn, found.cloned().collect(), max_depth)?;
        result.rows.retain(|row| !also_precise.contains(&row.id));
        hidden_tests.retain(|id| !also_precise.contains(id));
    }
    result.tests_excluded = hidden_tests.len();
    result.rows.sort_by_key(|row| (row.test, row.depth));
    result.total = result.rows.len();
    Ok(result)
}

/// Symbols that reach the seeds through precise links alone, followed by id.
struct PreciseReach {
    /// `levels[0]` holds the seeds, `levels[n]` the symbols first reached after `n` hops.
    levels: Vec<Vec<String>>,
    reached: HashSet<String>,
    /// The walk stopped because it had met more symbols than the cap.
    cut: bool,
}

impl PreciseReach {
    fn walk(
        conn: &Connection,
        seed_ids: &[String],
        max_depth: i64,
        cap: usize,
    ) -> rusqlite::Result<Self> {
        let mut callers_of = conn.prepare(&caller_ids_sql())?;
        let mut seen: HashSet<String> = seed_ids.iter().cloned().collect();
        let mut reached: HashSet<String> = HashSet::new();
        let mut levels = vec![seed_ids.to_vec()];
        let mut level = seed_ids.to_vec();
        let mut cut = false;
        // Callers can be known symbols, so only one more than all of those proves a cut.
        let most_known = seen.len() + cap;
        for _ in 0..=max_depth {
            let sources: Vec<String> = callers_of
                .query_map(params![json_list(&level), most_known as i64 + 1], |row| {
                    row.get(0)
                })?
                .collect::<rusqlite::Result<_>>()?;
            level = sources
                .iter()
                .filter(|id| seen.insert((*id).clone()))
                .cloned()
                .collect();
            reached.extend(sources);
            if level.is_empty() {
                break;
            }
            levels.push(level.clone());
            cut = seen.len() > most_known;
            if cut {
                break;
            }
        }
        Ok(Self {
            levels,
            reached,
            cut,
        })
    }

    /// Those of `ids` that reach a seed through precise links alone although the cut walk did not
    /// meet them. A symbol whose check passes [`RECHECK_LIMIT`] counts as one of them.
    fn reached_past_cut(
        &self,
        conn: &Connection,
        ids: Vec<String>,
        max_depth: i64,
    ) -> rusqlite::Result<HashSet<String>> {
        let mut hops_to_seed: HashMap<String, i64> = HashMap::new();
        for (hops, level) in (0..).zip(&self.levels) {
            for id in level {
                hops_to_seed.entry(id.clone()).or_insert(hops);
            }
        }
        let mut callees_of = conn.prepare(&callee_ids_sql())?;
        let mut seen: HashSet<String> = ids.iter().cloned().collect();
        let mut calls: Vec<(String, String)> = Vec::new();
        let mut reaching: HashSet<String> = HashSet::new();
        let mut level = ids;
        // The level the cut fell into is partial; every precise path crosses the one before it.
        let last_full_level = self.levels.len().saturating_sub(2) as i64;
        for _ in last_full_level..=max_depth {
            if seen.len() > RECHECK_LIMIT {
                hops_to_seed.extend(level.iter().map(|id| (id.clone(), 0)));
                reaching.extend(level);
                break;
            }
            let found: Vec<(String, String)> = callees_of
                .query_map([json_list(&level)], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            level = found
                .iter()
                .map(|(_, callee)| callee)
                .filter(|id| !hops_to_seed.contains_key(*id) && seen.insert((*id).clone()))
                .cloned()
                .collect();
            calls.extend(found);
            if level.is_empty() {
                break;
            }
        }
        let mut shortened = true;
        while shortened {
            shortened = false;
            for (caller, callee) in calls.iter().rev() {
                let Some(hops) = hops_to_seed.get(callee).map(|hops| hops + 1) else {
                    continue;
                };
                // The depth counts from 0 at a direct caller.
                if hops <= max_depth + 1 {
                    reaching.insert(caller.clone());
                }
                let known = hops_to_seed.entry(caller.clone()).or_insert(i64::MAX);
                if hops < *known {
                    *known = hops;
                    shortened = true;
                }
            }
        }
        Ok(reaching)
    }
}

/// Callers one hop above both levels that arrive through an inferred link, real
/// implementations first. A precise caller counts only above `inferred_level`.
fn level_callers(
    conn: &Connection,
    precise_level: &[String],
    inferred_level: &[String],
    through_test: &HashMap<String, bool>,
    depth: i64,
) -> rusqlite::Result<Vec<InferredImpactRow>> {
    let below_test = |id: &String| through_test.get(id).copied().unwrap_or(false);
    let targets = [precise_level, inferred_level].concat();
    let mut rows: Vec<InferredImpactRow> = inferred_callers(conn, &targets)?
        .into_iter()
        .map(|call| InferredImpactRow {
            reason: call.reason(),
            test: call.test || below_test(&call.target_id),
            id: call.caller_id,
            symbol: call.caller_name,
            file: call.file_path,
            repo: call.repo,
            line: Some(call.line),
            depth,
            target: call.method,
        })
        .collect();
    let mut precise_callers = conn.prepare(&caller_rows_sql())?;
    let above_inferred = precise_callers.query_map([json_list(inferred_level)], |row| {
        let kind: String = row.get(5)?;
        let target: String = row.get(7)?;
        let verb = if kind == "call" { "calls" } else { &kind };
        Ok(InferredImpactRow {
            id: row.get(0)?,
            symbol: row.get(1)?,
            file: row.get(2)?,
            repo: row.get(3)?,
            line: row.get(4)?,
            depth,
            reason: format!("{verb} {target}"),
            test: below_test(&row.get(6)?),
            target,
        })
    })?;
    for row in above_inferred {
        rows.push(row?);
    }
    rows.sort_by(|a, b| {
        let key = |r: &InferredImpactRow| (r.test, r.repo.clone(), r.file.clone(), r.line);
        key(a)
            .cmp(&key(b))
            .then_with(|| a.symbol.cmp(&b.symbol))
            .then_with(|| a.target.cmp(&b.target))
    });
    Ok(rows)
}

fn caller_ids_sql() -> String {
    format!(
        "SELECT DISTINCT source_id FROM edges INDEXED BY idx_edges_target \
         WHERE target_id IN (SELECT value FROM json_each(?1)) AND kind IN ({}) \
         ORDER BY source_id LIMIT ?2",
        structural_kinds()
    )
}

fn callee_ids_sql() -> String {
    format!(
        "SELECT DISTINCT source_id, target_id FROM edges INDEXED BY idx_edges_source \
         WHERE source_id IN (SELECT value FROM json_each(?1)) AND kind IN ({}) \
         AND target_id IS NOT NULL ORDER BY source_id, target_id",
        structural_kinds()
    )
}

// Without statistics the planner takes the edge kind for the narrower key and reads every call.
fn caller_rows_sql() -> String {
    format!(
        "SELECT s.id, s.name, f.path, f.repo_id, e.line, e.kind, t.id, t.name \
         FROM edges e INDEXED BY idx_edges_target \
         JOIN symbols s ON s.id = e.source_id JOIN files f ON f.id = s.file_id \
         JOIN symbols t ON t.id = e.target_id JOIN files tf ON tf.id = t.file_id \
         WHERE e.target_id IN (SELECT value FROM json_each(?1)) AND e.kind IN ({}) \
         ORDER BY e.\"column\", tf.repo_id, tf.path, t.line_start",
        structural_kinds()
    )
}

fn structural_kinds() -> String {
    format!("'{}'", STRUCTURAL_EDGE_KINDS.join("','"))
}

fn json_list(ids: &[String]) -> String {
    serde_json::json!(ids).to_string()
}

/// The "Inferred" section of an impact answer; empty without inferred links.
pub fn impact_section(result: &InferredImpact) -> String {
    if result.is_empty() {
        return String::new();
    }
    let at_least = if result.truncated { "at least " } else { "" };
    let mut out = vec![format!(
        "Inferred ({at_least}{}), reached through an interface or abstract class:",
        result.total
    )];
    if result.tests_excluded > 0 {
        out.push(format!(
            "  Tests excluded: {} (--include-tests lists them)",
            result.tests_excluded
        ));
    }
    for row in result.rows.iter().take(SECTION_ROWS) {
        let line = row.line.map(|n| format!(":{n}")).unwrap_or_default();
        let test_mark = if row.test { "  [test]" } else { "" };
        out.push(format!(
            "  depth {}  {}  {}{line}  ({}){test_mark}",
            row.depth, row.symbol, row.file, row.repo
        ));
        out.push(format!("      {}", row.reason));
    }
    out.extend(if result.truncated {
        at_least_cut_line(result.total)
    } else {
        cut_line(result.total)
    });
    out.join("\n")
}

fn at_least_cut_line(total: usize) -> Option<String> {
    let hidden = total.checked_sub(SECTION_ROWS).filter(|n| *n > 0)?;
    Some(format!("  ... and at least {hidden} more"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_queries_look_edges_up_by_their_target() {
        let conn = cairn_store::schema::open_initialized(std::path::Path::new(":memory:"))
            .expect("open store");
        for sql in [caller_ids_sql(), caller_rows_sql()] {
            let plan: Vec<String> = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .and_then(|mut stmt| {
                    stmt.raw_query()
                        .mapped(|row| row.get("detail"))
                        .collect::<rusqlite::Result<_>>()
                })
                .expect("plan");
            assert!(
                plan.iter()
                    .any(|step| step.contains("USING INDEX idx_edges_target (target_id=?)")),
                "{plan:#?}"
            );
            assert!(
                plan.iter().all(|step| !step.contains("idx_edges_kind")),
                "{plan:#?}"
            );
        }
    }
}
