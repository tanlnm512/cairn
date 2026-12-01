//! `cairn pack`: the deterministic token-budgeted context pack.

use std::path::Path;
use std::process::ExitCode;

use clap::Args;
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::cli_rows;
use crate::json_compat;
use crate::store_paths;

const CHARS_PER_TOKEN: usize = 4;
const HEURISTIC_MODE: &str = "heuristic (chars/4)";
/// Upper bound on the token cost of the newline joining one item to the block.
const JOIN_COST: usize = 1;

const KIND_SOURCE: &str = "source";
const KIND_BLAST_RADIUS: &str = "blast-radius";
const KIND_COMPASS: &str = "compass";
const KIND_MEMORY: &str = "memory";
const REPORT_CLASSES: [&str; 3] = ["symbols", "compass", "memories"];

const SEED_LIMIT: usize = 10;
const SEMANTIC_SEED_LIMIT: usize = 5;
const EXPAND_LIMIT: usize = 8;
const CALL_EDGE_KINDS: [&str; 2] = ["calls", "call"];

#[derive(Args)]
pub struct PackArgs {
    /// Task description to pack context for.
    #[arg(long = "task")]
    pub task: Option<String>,
    /// Token budget for the rendered pack.
    #[arg(long = "budget")]
    pub budget: Option<i64>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Knowledge store directory.
    #[arg(long = "knowledge")]
    pub knowledge: Option<String>,
    /// Emit the pack result as JSON.
    #[arg(long = "json")]
    pub as_json: bool,
}

/// One candidate symbol in the pipeline's pool.
#[derive(Clone, Debug)]
struct PackSymbol {
    symbol_id: String,
    name: String,
    qualified_name: String,
    kind: String,
    file_path: String,
    is_seed: bool,
}

/// One rendered content block, costed for budget fitting.
#[derive(Clone, Debug)]
struct PackItem {
    kind: &'static str,
    rank: usize,
    text: String,
    cost: usize,
}

impl PackItem {
    fn create(kind: &'static str, rank: usize, text: String) -> Self {
        Self {
            kind,
            rank,
            cost: item_cost(&text),
            text,
        }
    }
}

/// The pipeline output: ranked pool, fitted items, per-class dropped counts.
struct PackResult {
    task: String,
    budget: i64,
    symbols: Vec<PackSymbol>,
    items: Vec<PackItem>,
    dropped: Vec<(String, usize)>,
}

/// Conservative token cost for one rendered block (heuristic ceil(chars/4)).
fn item_cost(text: &str) -> usize {
    let chars = text.chars().count();
    chars.div_ceil(CHARS_PER_TOKEN)
}

fn class_of(kind: &str) -> &'static str {
    match kind {
        KIND_COMPASS => "compass",
        KIND_MEMORY => "memories",
        _ => "symbols",
    }
}

fn class_counts(items: &[&PackItem]) -> Vec<(String, usize)> {
    REPORT_CLASSES
        .iter()
        .map(|cls| {
            (
                cls.to_string(),
                items
                    .iter()
                    .filter(|item| class_of(item.kind) == *cls)
                    .count(),
            )
        })
        .collect()
}

/// Whether the embeddings table holds rows for the current model.
fn embeddings_present(conn: &Connection, model: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM embeddings WHERE model = ? LIMIT 1",
        [model],
        |_| Ok(()),
    )
    .is_ok()
}

/// Seed candidates: semantic head + lexical tail, or an OR-of-terms lexical scan.
fn seed_symbols(conn: &Connection, task: &str, model: &str, limit: usize) -> Vec<PackSymbol> {
    let mut hits: Vec<cli_rows::PyRow> = Vec::new();
    let terms: Vec<&str> = task.split_whitespace().collect();
    if embeddings_present(conn, model) {
        let head_limit = SEMANTIC_SEED_LIMIT.min(limit);
        let env = cairn_query::tools_search::offline_semantic_env(Some(false));
        for m in cairn_query::tools_search::semantic_search(conn, task, head_limit, 0.3, &env) {
            let mut row = Map::new();
            row.insert("id".into(), Value::from(m.id));
            row.insert("name".into(), Value::from(m.name));
            row.insert(
                "qualified_name".into(),
                m.qualified_name.map(Value::from).unwrap_or(Value::Null),
            );
            row.insert("kind".into(), Value::from(m.kind));
            row.insert("file_path".into(), Value::from(m.file_path));
            hits.push(row);
        }
        hits.extend(cli_rows::search_symbol_rows_terms(
            conn,
            &terms,
            None,
            limit as i64,
        ));
    } else {
        hits = cli_rows::search_symbol_rows_terms(conn, &terms, None, limit as i64);
    }
    let mut seeds: Vec<PackSymbol> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for hit in &hits {
        if seeds.len() >= limit {
            break;
        }
        let Some(symbol_id) = hit.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !seen.insert(symbol_id.to_string()) {
            continue;
        }
        seeds.push(PackSymbol {
            symbol_id: symbol_id.to_string(),
            name: hit
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            qualified_name: hit
                .get("qualified_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            kind: hit
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            file_path: hit
                .get("file_path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            is_seed: true,
        });
    }
    seeds
}

/// Precise 1-hop call-edge neighbor ids for one seed, deduped, cap per direction.
fn hop_ids(conn: &Connection, seed: &PackSymbol) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for fetch_callees in [false, true] {
        let mut filled = 0usize;
        for kind in CALL_EDGE_KINDS {
            if filled >= EXPAND_LIMIT {
                break;
            }
            let remaining = (EXPAND_LIMIT - filled) as i64;
            let neighbors: Vec<String> = if fetch_callees {
                cairn_query::tools_nav::get_callees(
                    conn,
                    &seed.name,
                    false,
                    remaining,
                    Some(kind),
                    std::slice::from_ref(&seed.symbol_id),
                )
                .unwrap_or_default()
                .into_iter()
                .filter_map(|r| r.target_id)
                .collect()
            } else {
                cairn_query::tools_nav::get_callers(
                    conn,
                    &seed.name,
                    false,
                    remaining,
                    Some(kind),
                    std::slice::from_ref(&seed.symbol_id),
                )
                .unwrap_or_default()
                .into_iter()
                .map(|r| r.caller_id)
                .collect()
            };
            filled += neighbors.len();
            for neighbor in neighbors {
                if !neighbor.is_empty() && !ids.contains(&neighbor) {
                    ids.push(neighbor);
                }
            }
        }
    }
    ids
}

/// Union seeds with their precise 1-hop call-edge neighbors.
fn expand_symbols(conn: &Connection, seeds: Vec<PackSymbol>) -> Vec<PackSymbol> {
    let mut pool: Vec<PackSymbol> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for seed in &seeds {
        if seen.insert(seed.symbol_id.clone()) {
            pool.push(seed.clone());
        }
    }
    for seed in &seeds {
        for neighbor_id in hop_ids(conn, seed) {
            if seen.contains(&neighbor_id) {
                continue;
            }
            let Some(row) = cli_rows::find_definition_by_id_row(conn, &neighbor_id) else {
                continue;
            };
            seen.insert(neighbor_id);
            pool.push(PackSymbol {
                symbol_id: row
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                name: row
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                qualified_name: row
                    .get("qualified_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                kind: row
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                file_path: row
                    .get("file_path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                is_seed: false,
            });
        }
    }
    pool
}

/// True when a fresh closure table can rank symbols (rows exist, stale marker unset).
fn closure_available(conn: &Connection) -> bool {
    cairn_query::graph::closure_ready_for(conn, 0)
}

fn centrality(conn: &Connection, symbol_id: &str) -> i64 {
    if closure_available(conn) {
        return conn
            .query_row(
                "SELECT COUNT(DISTINCT source_id) FROM transitive_edges WHERE target_id = ?",
                [symbol_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0);
    }
    structural_indegree(conn, symbol_id)
}

fn structural_indegree(conn: &Connection, symbol_id: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM edges \
         WHERE target_id = ? AND kind IN ('calls','call','extends','implements')",
        [symbol_id],
        |row| row.get::<_, i64>(0),
    )
    .unwrap_or(0)
}

/// Seeds first, centrality descending, qualified-name tiebreak.
fn rank_symbols(conn: &Connection, mut pool: Vec<PackSymbol>) -> Vec<PackSymbol> {
    let weights: std::collections::HashMap<String, i64> = pool
        .iter()
        .map(|s| (s.symbol_id.clone(), centrality(conn, &s.symbol_id)))
        .collect();
    pool.sort_by(|a, b| {
        let key = |s: &PackSymbol| {
            (
                u8::from(!s.is_seed),
                std::cmp::Reverse(weights.get(&s.symbol_id).copied().unwrap_or(0)),
                s.qualified_name.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    pool
}

/// Verbatim source for one symbol, trimmed to the cap; empty if the file drifted from its indexed hash.
fn render_source(conn: &Connection, symbol_id: &str, line_cap: usize) -> String {
    let Some(row) = cli_rows::find_definition_by_id_row(conn, symbol_id) else {
        return String::new();
    };
    let ls = row.get("line_start").and_then(Value::as_i64).unwrap_or(0);
    let le = row.get("line_end").and_then(Value::as_i64).unwrap_or(ls);
    if ls < 1 || le < ls {
        return String::new();
    }
    let workspace = store_paths::resolve_workspace(None);
    let repo = row.get("repo").and_then(Value::as_str).unwrap_or_default();
    let stored = row
        .get("file_path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let abs_path = if Path::new(stored).is_absolute() {
        std::path::PathBuf::from(stored)
    } else {
        cairn_build::scanner::resolve_repo_path(&workspace.to_string_lossy(), repo)
            .map(|root| root.join(stored))
            .unwrap_or_else(|_| std::path::PathBuf::from(stored))
    };
    if !file_matches_index(conn, symbol_id, &abs_path) {
        return String::new();
    }
    let Ok(content) = std::fs::read_to_string(&abs_path) else {
        return String::new();
    };
    let all_lines: Vec<&str> = content.split('\n').collect();
    let start = (ls - 1) as usize;
    let end = (le as usize).min(all_lines.len());
    if start >= all_lines.len() {
        return String::new();
    }
    let span = &all_lines[start..end];
    let cap = line_cap.max(1);
    if span.len() <= cap {
        return span.join("\n");
    }
    let mut trimmed: Vec<String> = span[..cap].iter().map(|l| l.to_string()).collect();
    trimmed.push(format!("... (+{} more lines trimmed)", span.len() - cap));
    trimmed.join("\n")
}

/// True when the symbol's file is unhashed in the index or still matches its indexed hash.
fn file_matches_index(conn: &Connection, symbol_id: &str, abs_path: &Path) -> bool {
    let stored: Option<String> = match conn.query_row(
        "SELECT f.hash FROM symbols s JOIN files f ON s.file_id = f.id WHERE s.id = ?",
        [symbol_id],
        |row| row.get::<_, Option<String>>(0),
    ) {
        Ok(hash) => hash,
        Err(_) => return false,
    };
    match stored {
        None => true,
        Some(hash) => cairn_build::scanner::file_sha256(abs_path).is_ok_and(|h| h == hash),
    }
}

/// One-line depth-2 precise blast-radius summary for one symbol.
fn blast_radius_line(
    conn: &Connection,
    qualified_name: &str,
    symbol_id: &str,
    limit: usize,
) -> String {
    let blast = cairn_query::graph::impact_analysis_seeded(
        conn,
        qualified_name,
        symbol_id,
        2,
        limit,
        false,
    )
    .unwrap_or_default();
    let mut by_depth = [0usize; 3];
    let mut top: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in &blast.impacted {
        if (0..=2).contains(&entry.depth) {
            by_depth[entry.depth as usize] += 1;
        }
        if !entry.symbol.is_empty() && seen.insert(entry.symbol.clone()) && top.len() < 5 {
            top.push(entry.symbol.clone());
        }
    }
    let mut line = format!(
        "blast radius (depth<=2, precise): total={}; depth 0: {}, depth 1: {}, depth 2: {}",
        blast.impacted.len(),
        by_depth[0],
        by_depth[1],
        by_depth[2]
    );
    if !top.is_empty() {
        line.push_str("; top: ");
        line.push_str(&top.join(", "));
    }
    if blast.truncated {
        line.push_str("; truncated");
    }
    line
}

/// Compass navigation guide covering `file_path`, or None; promoted memories are skipped.
fn compass_excerpt(bundle: &cairn_query::tools_km::Bundle, file_path: &str) -> Option<String> {
    for cid in bundle.list_concepts(Some("compass/")) {
        if cairn_query::tools_km::is_promoted_memory(&cid) {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let resource = concept.resource.clone().unwrap_or_default();
        if !resource.is_empty() && (file_path.contains(&resource) || resource.contains(file_path)) {
            return Some(format!(
                "# {}\n\n{}",
                concept.title.clone().unwrap_or(cid),
                concept.body
            ));
        }
    }
    None
}

/// Top-k task-relevant memories as title-plus-description strings.
fn memory_picks(
    conn: &Connection,
    bundle: &cairn_query::tools_km::Bundle,
    task: &str,
    k: usize,
) -> Vec<String> {
    let Ok(concepts) =
        cairn_query::tools_km::search_memory(conn, bundle, task, None, None, false, None)
    else {
        return vec![];
    };
    concepts
        .into_iter()
        .take(k)
        .map(|concept| {
            let mut pick = concept
                .title
                .clone()
                .unwrap_or_else(|| concept.concept_id.clone());
            if let Some(description) = &concept.description {
                pick.push('\n');
                pick.push_str(description);
            }
            pick
        })
        .collect()
}

/// One enriched block per pool symbol, in rank order, pre-costed.
fn symbol_items(conn: &Connection, pool: &[PackSymbol]) -> Vec<PackItem> {
    let mut items = Vec::new();
    for (index, symbol) in pool.iter().enumerate() {
        let position = index + 1;
        let mut lines = vec![
            String::new(),
            format!(
                "## {}. {}",
                position,
                if symbol.qualified_name.is_empty() {
                    &symbol.name
                } else {
                    &symbol.qualified_name
                }
            ),
            String::new(),
            format!("- kind: {}", symbol.kind),
            format!("- file: {}", symbol.file_path),
            format!("- seed: {}", if symbol.is_seed { "true" } else { "false" }),
        ];
        let source = render_source(conn, &symbol.symbol_id, 40);
        if !source.is_empty() {
            lines.push(String::new());
            lines.push(source);
        }
        lines.push(String::new());
        lines.push(format!(
            "- {}",
            blast_radius_line(conn, &symbol.qualified_name, &symbol.symbol_id, 100)
        ));
        items.push(PackItem::create(KIND_SOURCE, position, lines.join("\n")));
    }
    items
}

/// Task-level compass and memory sections, pre-costed for reserved-first admission.
fn reserved_items(
    conn: &Connection,
    bundle: &cairn_query::tools_km::Bundle,
    pool: &[PackSymbol],
    task: &str,
) -> Vec<PackItem> {
    let mut items = Vec::new();
    let mut excerpts: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for symbol in pool {
        let Some(excerpt) = compass_excerpt(bundle, &symbol.file_path) else {
            continue;
        };
        if !seen.insert(excerpt.clone()) {
            continue;
        }
        excerpts.push(excerpt);
    }
    if !excerpts.is_empty() {
        let mut parts = vec![String::new(), "## Compass".to_string()];
        parts.extend(excerpts);
        items.push(PackItem::create(KIND_COMPASS, 0, parts.join("\n\n")));
    }
    let picks = memory_picks(conn, bundle, task, 3);
    if !picks.is_empty() {
        let mut parts = vec![String::new(), "## Memories".to_string()];
        parts.extend(picks);
        items.push(PackItem::create(KIND_MEMORY, 0, parts.join("\n\n")));
    }
    items
}

/// The pack header; `tokens` is filled in by the accounting loop.
fn header_lines(
    task: &str,
    budget: i64,
    mode: &str,
    tokens: usize,
    kept: &[(String, usize)],
    dropped: &[(String, usize)],
) -> Vec<String> {
    let fragment = |counts: &[(String, usize)]| {
        counts
            .iter()
            .map(|(cls, n)| format!("{cls}={n}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    vec![
        "# cairn context pack".to_string(),
        String::new(),
        format!("- task: {task}"),
        format!("- budget: {budget}"),
        format!("- tokenizer: {mode}"),
        format!("- tokens: {tokens}"),
        format!("- kept: {}", fragment(kept)),
        format!("- dropped: {}", fragment(dropped)),
    ]
}

/// Fit rendered blocks into the budget past the header reserve, charging each item its join newline.
fn fit_items(
    items: Vec<PackItem>,
    budget: i64,
    header_reserve: usize,
) -> (Vec<PackItem>, Vec<(String, usize)>) {
    let mut remaining = budget - header_reserve as i64;
    let mut ranked: Vec<PackItem> = Vec::new();
    let mut reserved: Vec<PackItem> = Vec::new();
    let item_refs: Vec<&PackItem> = items.iter().collect();
    let totals = class_counts(&item_refs);
    for item in &items {
        let joined = (item.cost + JOIN_COST) as i64;
        if (item.kind == KIND_COMPASS || item.kind == KIND_MEMORY) && joined <= remaining {
            reserved.push(item.clone());
            remaining -= joined;
        }
    }
    for item in &items {
        if item.kind == KIND_SOURCE || item.kind == KIND_BLAST_RADIUS {
            let joined = (item.cost + JOIN_COST) as i64;
            if joined > remaining {
                break;
            }
            ranked.push(item.clone());
            remaining -= joined;
        }
    }
    let mut kept = ranked;
    kept.extend(reserved);
    let kept_refs: Vec<&PackItem> = kept.iter().collect();
    let kept_counts = class_counts(&kept_refs);
    let dropped = totals
        .iter()
        .zip(&kept_counts)
        .map(|((cls, total), (_, count))| (cls.clone(), total - count))
        .collect();
    (kept, dropped)
}

/// Render the pack as one stdout-safe markdown block (fixed-point token count).
fn render_pack(result: &PackResult) -> String {
    let task = result.task.split_whitespace().collect::<Vec<_>>().join(" ");
    let item_refs: Vec<&PackItem> = result.items.iter().collect();
    let kept = class_counts(&item_refs);
    let mut tokens = 0usize;
    loop {
        let mut lines = header_lines(
            &task,
            result.budget,
            HEURISTIC_MODE,
            tokens,
            &kept,
            &result.dropped,
        );
        for item in &result.items {
            lines.extend(item.text.split('\n').map(String::from));
        }
        let block = lines.join("\n") + "\n";
        let counted = item_cost(&block);
        if counted == tokens {
            return block;
        }
        tokens = counted;
    }
}

/// pack handler: seed, expand, rank, enrich, fit, emit.
pub fn run(args: PackArgs) -> ExitCode {
    let task = args.task.unwrap_or_default();
    if task.trim().is_empty() {
        return crate::cmds_core::usage_error(
            "--task is required: the task description must not be empty",
        );
    }
    let budget = args.budget.unwrap_or(0);
    if budget <= 0 {
        return crate::cmds_core::usage_error(&format!(
            "--budget must be a positive token count, got {budget}"
        ));
    }
    let db = args
        .db
        .clone()
        .unwrap_or_else(crate::cmds_core::default_db_path);
    let knowledge = args.knowledge.clone().unwrap_or_else(|| {
        crate::cmds_knowledge::knowledge_default_for(args.db.as_deref())
            .to_string_lossy()
            .into_owned()
    });
    let Ok(conn) = cairn_store::conn::open_read_only(Path::new(&db)) else {
        return crate::cmds_core::command_error(&format!("cannot open {db}"));
    };
    let bundle = cairn_query::tools_km::Bundle::new(&knowledge);

    let model = cairn_query::tools_search::offline_semantic_env(None).model;
    let pool = rank_symbols(
        &conn,
        expand_symbols(&conn, seed_symbols(&conn, task.trim(), &model, SEED_LIMIT)),
    );
    if pool.is_empty() {
        eprintln!(
            "No symbols match '{task}'. Try a narrower task with code identifiers, or run `cairn build` first."
        );
    }
    let mut items = symbol_items(&conn, &pool);
    items.extend(reserved_items(&conn, &bundle, &pool, task.trim()));
    let item_refs: Vec<&PackItem> = items.iter().collect();
    let totals = class_counts(&item_refs);
    let header_reserve = {
        let lines = header_lines(
            task.trim(),
            budget,
            HEURISTIC_MODE,
            budget as usize,
            &totals,
            &totals,
        );
        item_cost(&(lines.join("\n") + "\n"))
    };
    let (kept, dropped) = fit_items(items, budget, header_reserve);
    let result = PackResult {
        task: task.trim().to_string(),
        budget,
        symbols: pool,
        items: kept,
        dropped,
    };

    if args.as_json {
        let mut object = Map::new();
        object.insert("task".into(), Value::from(result.task.clone()));
        object.insert("budget".into(), Value::from(result.budget));
        object.insert(
            "symbols".into(),
            Value::Array(
                result
                    .symbols
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "symbol_id": s.symbol_id,
                            "name": s.name,
                            "qualified_name": s.qualified_name,
                            "kind": s.kind,
                            "file_path": s.file_path,
                            "is_seed": s.is_seed,
                        })
                    })
                    .collect(),
            ),
        );
        object.insert(
            "items".into(),
            Value::Array(
                result
                    .items
                    .iter()
                    .map(|item| {
                        serde_json::json!({
                            "kind": item.kind,
                            "rank": item.rank,
                            "text": item.text,
                            "cost": item.cost,
                        })
                    })
                    .collect(),
            ),
        );
        let mut dropped_map = Map::new();
        for (cls, count) in &result.dropped {
            dropped_map.insert(cls.clone(), Value::from(*count as i64));
        }
        object.insert("dropped".into(), Value::Object(dropped_map));
        let json_out = json_compat::dumps(&Value::Object(object));
        crate::cmds_core::add_cli_resp_chars(json_out.chars().count() + 1);
        println!("{json_out}");
        return ExitCode::SUCCESS;
    }
    let rendered = render_pack(&result);
    crate::cmds_core::add_cli_resp_chars(rendered.chars().count());
    print!("{rendered}");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_pack_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cairn-pack-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn no_embeddings_multi_word_task_seeds_via_or_terms() {
        let dir = temp_pack_dir("terms");
        let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("db");
        conn.execute(
            "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.')",
            [],
        )
        .expect("repo");
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r1', 'src/http.rs', 'rust')",
            [],
        )
        .expect("file");
        conn.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES ('s1', 'f1', 'retry_request', 'http.retry_request', 'function', 1, 5), \
                    ('s2', 'f1', 'http_client', 'http.http_client', 'function', 6, 10)",
            [],
        )
        .expect("syms");

        let seeds = seed_symbols(
            &conn,
            "add retry to the http client",
            cairn_query::tools_search::HASH_MODEL,
            SEED_LIMIT,
        );
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = seeds.iter().map(|s| s.name.as_str()).collect();
        assert!(
            names.contains(&"retry_request") && names.contains(&"http_client"),
            "expected multi-word task to seed both symbols, got {names:?}"
        );
    }

    #[test]
    fn rendered_pack_never_exceeds_budget() {
        let task = "pack test";
        // Mixed item lengths and reserved compass/memory blocks, so join
        // newlines and rounding slack both vary across the sweep.
        for lengths in [
            [40usize; 8],
            [41; 8],
            [3; 8],
            [39, 40, 41, 43, 7, 1, 100, 2],
        ] {
            let items: Vec<PackItem> = lengths
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let kind = match i {
                        6 => KIND_COMPASS,
                        7 => KIND_MEMORY,
                        _ => KIND_SOURCE,
                    };
                    PackItem::create(kind, i, "a".repeat(*n))
                })
                .collect();
            // Every budget, so the sweep crosses the exact item-sum boundary
            // where the join newlines push the block over.
            for budget in 1..400 {
                let item_refs: Vec<&PackItem> = items.iter().collect();
                let totals = class_counts(&item_refs);
                let header_reserve = {
                    let lines = header_lines(
                        task,
                        budget,
                        HEURISTIC_MODE,
                        budget as usize,
                        &totals,
                        &totals,
                    );
                    item_cost(&(lines.join("\n") + "\n"))
                };
                // Below the header's own size no pack can fit; that is the
                // caller's budget being too small, not an accounting error.
                if budget < header_reserve as i64 {
                    continue;
                }
                let (kept, dropped) = fit_items(items.clone(), budget, header_reserve);
                let result = PackResult {
                    task: task.to_string(),
                    budget,
                    symbols: vec![],
                    items: kept,
                    dropped,
                };
                let rendered = render_pack(&result);
                let reported: i64 = rendered
                    .lines()
                    .find(|l| l.starts_with("- tokens: "))
                    .and_then(|l| l.trim_start_matches("- tokens: ").parse().ok())
                    .expect("tokens header line");
                assert!(
                    reported <= budget,
                    "rendered tokens {reported} exceeded budget {budget} (lengths {lengths:?})"
                );
            }
        }
    }

    #[test]
    fn stale_closure_falls_back_to_structural_indegree() {
        let dir = temp_pack_dir("closure");
        let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("db");
        conn.execute(
            "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.')",
            [],
        )
        .expect("repo");
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r1', 'a.py', 'python')",
            [],
        )
        .expect("file");
        conn.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES ('stale_sym', 'f1', 'stale_sym', 'stale_sym', 'function', 1, 2), \
                    ('live_sym', 'f1', 'live_sym', 'live_sym', 'function', 3, 4), \
                    ('c1', 'f1', 'c1', 'c1', 'function', 5, 6), \
                    ('c2', 'f1', 'c2', 'c2', 'function', 7, 8)",
            [],
        )
        .expect("syms");
        conn.execute(
            "INSERT INTO edges (id, source_id, target_id, target_name, kind) \
             VALUES ('e1', 'c1', 'live_sym', 'live_sym', 'calls'), \
                    ('e2', 'c2', 'live_sym', 'live_sym', 'calls')",
            [],
        )
        .expect("edges");
        conn.execute(
            "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('c1', 'stale_sym', 'stale_sym', 1)",
            [],
        )
        .expect("transitive");
        conn.execute(
            "INSERT INTO closure_state (key, value) VALUES ('stale', '1') \
             ON CONFLICT(key) DO UPDATE SET value = '1'",
            [],
        )
        .expect("stale flag");

        let stale_score = centrality(&conn, "stale_sym");
        let live_score = centrality(&conn, "live_sym");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(stale_score, 0, "stale closure must not be read");
        assert_eq!(live_score, 2, "structural indegree must be used");
    }

    #[test]
    fn compass_excerpt_skips_promoted_memories() {
        let dir = temp_pack_dir("promoted");
        let compass = dir.join("compass");
        std::fs::create_dir_all(&compass).expect("compass dir");
        std::fs::write(
            compass.join("promoted-alpha.md"),
            "---\ntitle: Promoted Memory\nresource: src/a.py\n---\n\nMemory body\n",
        )
        .expect("promoted");
        std::fs::write(
            compass.join("real-guide.md"),
            "---\ntitle: Real Guide\nresource: src/a.py\n---\n\nGuide body\n",
        )
        .expect("guide");

        let bundle = cairn_query::tools_km::Bundle::new(&dir);
        let excerpt = compass_excerpt(&bundle, "src/a.py").expect("excerpt");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(excerpt.contains("Real Guide"), "got: {excerpt}");
        assert!(!excerpt.contains("Promoted Memory"), "got: {excerpt}");
    }

    #[test]
    fn drifted_file_source_is_omitted() {
        let dir = temp_pack_dir("drift");
        let file = dir.join("a.py");
        std::fs::write(&file, "def foo():\n    return 1\n").expect("orig");
        let orig_hash = cairn_build::scanner::file_sha256(&file).expect("hash");

        let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("db");
        conn.execute(
            "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', ?1)",
            [dir.to_string_lossy().as_ref()],
        )
        .expect("repo");
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language, hash) \
             VALUES ('f1', 'r1', ?1, 'python', ?2)",
            rusqlite::params![file.to_string_lossy().as_ref(), orig_hash],
        )
        .expect("file");
        conn.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES ('s1', 'f1', 'foo', 'foo', 'function', 1, 2)",
            [],
        )
        .expect("sym");

        // Modify the file on disk without updating the index.
        std::fs::write(&file, "# shifted\n# lines\ndef other():\n    return 2\n").expect("edit");
        let rendered = render_source(&conn, "s1", 40);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            rendered.is_empty(),
            "stale file must not slice shifted source lines, got: {rendered}"
        );
    }
}
