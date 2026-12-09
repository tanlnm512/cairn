//! Graph read commands: def, callers, callees, search, impact, deps, tree, path, taint.

use super::args::{
    CalleesArgs, CallersArgs, DefArgs, DepsArgs, FederatedSearchArgs, ImpactArgs, PathArgs,
    SearchArgs, TaintArgs, TreeArgs,
};
use super::dataflow_communities_viz::{dataflow_json, missing_dataflow_message, print_dataflow};
use super::init_config::load_config;
use super::shared::{
    TRAVERSAL_MAX_DEPTH, command_error, conn_store_workspace, fmt_int, fresh_or_exit,
    namespace_table, negative_answer, read_or_exit, refresh_flag, shorten, str_of, usage_error,
};
use crate::cli_paths::db_arg;
use crate::cli_rows;
use crate::json_compat;
use crate::store_paths;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::path::Path;
use std::process::ExitCode;

const CLOSURE_MAX_DEPTH: i64 = cairn_query::graph::CLOSURE_MAX_DEPTH;

/// Rows `def` prints before its cap note.
const DEF_ROW_CAP: usize = 50;

/// Rows `search` prints before its cap note.
const SEARCH_ROW_CAP: usize = 100;

/// Impacted-symbol budget of one `impact` traversal.
const IMPACT_SYMBOL_CAP: i64 = 500;
/// Non-test impacted symbols above which each depth lists only a few rows.
const IMPACT_COMPACT_ABOVE: usize = 100;
const IMPACT_COMPACT_ROWS: usize = 5;
const IMPACT_ROWS_PER_DEPTH: usize = 20;

/// A no-match answer: `[]` on stdout under `--json`, `note` on stderr, exit 1.
fn no_match(as_json: bool, note: String) -> ExitCode {
    if as_json {
        println!("{}", json_compat::dumps(&Value::Array(Vec::new())));
    }
    eprintln!("{note}");
    negative_answer()
}

/// Stderr note naming the fixed row cap a lookup hit.
fn cap_note(capped: bool, cap: usize) {
    if capped {
        eprintln!("Results capped at {cap}; narrow the query for more.");
    }
}

/// `[kind resolution]` for a text row, `[kind]` when the edge carries no resolution label.
fn edge_label(kind: &str, resolution: Option<&str>) -> String {
    match resolution {
        Some(resolution) if !resolution.is_empty() => format!("[{kind} {resolution}]"),
        _ => format!("[{kind}]"),
    }
}

/// def handler.
pub(super) fn find_def(args: DefArgs) -> ExitCode {
    if args.symbol.trim().is_empty() {
        return usage_error("symbol must be non-empty");
    }
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    // Fetches one row past the cap.
    let found = match cairn_query::tools_nav::find_definition(
        &conn,
        &args.symbol,
        DEF_ROW_CAP as i64 + 1,
    ) {
        Ok(rows) => rows,
        Err(e) => return command_error(&e.to_string()),
    };
    let capped = found.len() > DEF_ROW_CAP;
    let rows = &found[..found.len().min(DEF_ROW_CAP)];
    if rows.is_empty() {
        return no_match(
            args.as_json,
            format!("No definition found for '{}'.", args.symbol),
        );
    }
    if args.as_json {
        let mapped: Vec<Value> = rows.iter().map(def_row_json).collect();
        println!("{}", json_compat::dumps(&Value::Array(mapped)));
        cap_note(capped, DEF_ROW_CAP);
        return ExitCode::SUCCESS;
    }
    for row in rows {
        let modifiers = row
            .modifiers
            .as_deref()
            .and_then(mods_list)
            .unwrap_or_default();
        println!(
            "{}:{}  {} {}{}",
            row.file_path,
            match row.line_start {
                Some(n) => n.to_string(),
                None => "None".to_string(),
            },
            row.kind,
            row.qualified_name
                .clone()
                .unwrap_or_else(|| row.name.clone()),
            if modifiers.is_empty() {
                String::new()
            } else {
                format!("  [{}]", modifiers.join(", "))
            }
        );
    }
    cap_note(capped, DEF_ROW_CAP);
    ExitCode::SUCCESS
}

fn opt_i64(v: Option<i64>) -> Value {
    v.map_or(Value::Null, Value::from)
}

fn opt_str(v: Option<&str>) -> Value {
    v.map_or(Value::Null, Value::from)
}

/// The full symbol row a `def --json` line emits, in table-column order.
fn def_row_json(d: &cairn_query::tools_nav::DefRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), Value::from(d.id.clone()));
    m.insert("file_id".into(), Value::from(d.file_id.clone()));
    m.insert("name".into(), Value::from(d.name.clone()));
    m.insert(
        "qualified_name".into(),
        opt_str(d.qualified_name.as_deref()),
    );
    m.insert("kind".into(), Value::from(d.kind.clone()));
    m.insert("line_start".into(), opt_i64(d.line_start));
    m.insert("line_end".into(), opt_i64(d.line_end));
    m.insert("column_start".into(), opt_i64(d.column_start));
    m.insert("column_end".into(), opt_i64(d.column_end));
    m.insert("docstring".into(), opt_str(d.docstring.as_deref()));
    m.insert("modifiers".into(), opt_str(d.modifiers.as_deref()));
    m.insert("file_path".into(), Value::from(d.file_path.clone()));
    m.insert("repo".into(), Value::from(d.repo.clone()));
    Value::Object(m)
}

/// Parse the modifiers JSON column into a list.
fn mods_list(raw: &str) -> Option<Vec<String>> {
    if raw.is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(raw).ok().and_then(|v| {
        v.as_array().map(|a| {
            a.iter()
                .filter_map(|i| i.as_str().map(String::from))
                .collect()
        })
    })
}

/// callers handler.
pub(super) fn callers(args: CallersArgs) -> ExitCode {
    if args.symbol.trim().is_empty() {
        return usage_error("symbol must be non-empty");
    }
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let data = match cairn_query::tools_nav::callers_data(&conn, &args.symbol, args.fuzzy, 200, "")
    {
        Ok(data) => data,
        Err(e) => return command_error(&e.to_string()),
    };
    neighbor_notes(&data, "callers");
    if data.rows.is_empty() {
        return no_match(
            args.as_json,
            format!("No callers found for '{}'.", args.symbol),
        );
    }
    if args.as_json {
        let mapped: Vec<Value> = data
            .rows
            .iter()
            .map(|r| {
                let mut m = Map::new();
                m.insert("edge_line".into(), opt_i64(r.edge_line));
                m.insert("edge_column".into(), opt_i64(r.edge_column));
                m.insert("edge_kind".into(), Value::from(r.edge_kind.clone()));
                m.insert("caller_name".into(), Value::from(r.caller_name.clone()));
                m.insert("caller_kind".into(), Value::from(r.caller_kind.clone()));
                m.insert("caller_id".into(), Value::from(r.caller_id.clone()));
                m.insert("file_path".into(), Value::from(r.file_path.clone()));
                m.insert("repo".into(), Value::from(r.repo.clone()));
                m.insert("resolution".into(), opt_str(r.resolution.as_deref()));
                Value::Object(m)
            })
            .collect();
        println!("{}", json_compat::dumps(&Value::Array(mapped)));
        return ExitCode::SUCCESS;
    }
    for row in &data.rows {
        let line = row.edge_line.map(|n| n.to_string()).unwrap_or_default();
        println!(
            "{}:{}  {} {}  ({})  {}",
            row.file_path,
            line,
            row.caller_kind,
            row.caller_name,
            row.repo,
            edge_label(&row.edge_kind, row.resolution.as_deref()),
        );
    }
    ExitCode::SUCCESS
}

/// Stderr notices shared by the neighbor commands: staleness, the result cap, and with `fallback` the fuzzy fallback of a non-empty result.
fn neighbor_notes<T>(data: &cairn_query::tools_nav::NeighborData<T>, noun: &str) {
    if !data.stale_banner.is_empty() {
        eprintln!("{}", data.stale_banner);
    }
    if data.used_fallback && !data.rows.is_empty() {
        eprintln!(
            "0 precise {noun}; showing fuzzy name-match candidates (verify each against the code)."
        );
    }
    if data.hit_limit {
        eprintln!("Results capped at the limit; narrow the query for more.");
    }
}

/// search handler.
pub(super) fn search(args: SearchArgs) -> ExitCode {
    if args.pattern.trim().is_empty() {
        return usage_error("pattern must be non-empty");
    }
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    // Fetches one row past the cap.
    let found = match cli_rows::try_search_symbol_rows(
        &conn,
        &args.pattern,
        args.kind.as_deref(),
        SEARCH_ROW_CAP as i64 + 1,
    ) {
        Ok(rows) => rows,
        Err(e) => return command_error(&e.to_string()),
    };
    let capped = found.len() > SEARCH_ROW_CAP;
    let rows = &found[..found.len().min(SEARCH_ROW_CAP)];
    if rows.is_empty() {
        return no_match(
            args.as_json,
            format!("No symbols matching '{}'.", args.pattern),
        );
    }
    if args.as_json {
        println!(
            "{}",
            json_compat::dumps(&Value::Array(
                rows.iter().cloned().map(Value::Object).collect()
            ))
        );
        cap_note(capped, SEARCH_ROW_CAP);
        return ExitCode::SUCCESS;
    }
    for row in rows {
        println!(
            "{:<10} {:<35} {}:{}  ({})",
            str_of(row.get("kind")),
            str_of(row.get("name")),
            str_of(row.get("file_path")),
            str_of(row.get("line_start")),
            str_of(row.get("repo")),
        );
    }
    cap_note(capped, SEARCH_ROW_CAP);
    ExitCode::SUCCESS
}

/// callees handler.
pub(super) fn callees(args: CalleesArgs) -> ExitCode {
    if args.symbol.trim().is_empty() {
        return usage_error("symbol must be non-empty");
    }
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let data = match cairn_query::tools_nav::callees_data(&conn, &args.symbol, args.fuzzy, 200, "")
    {
        Ok(data) => data,
        Err(e) => return command_error(&e.to_string()),
    };
    neighbor_notes(&data, "callees");
    if data.rows.is_empty() {
        return no_match(
            args.as_json,
            format!("No callees found for '{}'.", args.symbol),
        );
    }
    if args.as_json {
        let mapped: Vec<Value> = data
            .rows
            .iter()
            .map(|r| {
                let mut m = Map::new();
                m.insert("edge_line".into(), opt_i64(r.edge_line));
                m.insert("edge_column".into(), opt_i64(r.edge_column));
                m.insert("edge_kind".into(), Value::from(r.edge_kind.clone()));
                m.insert("callee_name".into(), opt_str(r.name.as_deref()));
                m.insert("callee_kind".into(), Value::from(r.kind.clone()));
                m.insert("resolved".into(), opt_str(r.target_id.as_deref()));
                m.insert("resolution".into(), opt_str(r.resolution.as_deref()));
                m.insert("file_path".into(), Value::from(r.file_path.clone()));
                m.insert("repo".into(), Value::from(r.repo.clone()));
                Value::Object(m)
            })
            .collect();
        println!("{}", json_compat::dumps(&Value::Array(mapped)));
        return ExitCode::SUCCESS;
    }
    for row in &data.rows {
        let resolved = if row.resolved { "" } else { "  (unresolved)" };
        let line = row.edge_line.map(|n| n.to_string()).unwrap_or_default();
        println!(
            "{:<10} {:<35} {}:{}{}  ({})  {}",
            row.kind,
            row.name.clone().unwrap_or_else(|| "None".to_string()),
            row.file_path,
            line,
            resolved,
            row.repo,
            edge_label(&row.edge_kind, row.resolution.as_deref()),
        );
    }
    ExitCode::SUCCESS
}

/// impact handler.
pub(super) fn impact(args: ImpactArgs) -> ExitCode {
    if args.depth < 1 || args.depth > TRAVERSAL_MAX_DEPTH {
        return usage_error(&format!(
            "--depth must be between 1 and {TRAVERSAL_MAX_DEPTH}."
        ));
    }
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let result = match cairn_query::tools_nav::impact_analysis(
        &conn,
        &args.symbol,
        args.depth,
        args.fuzzy,
        IMPACT_SYMBOL_CAP,
        None,
    ) {
        Ok(result) => result,
        Err(e) => return command_error(&e.to_string()),
    };
    let namespaces = namespace_table(Path::new(&conn_store_workspace(&db)));
    let ns_refs: Vec<(&str, &str)> = namespaces
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dependents = match cairn_query::tools_nav::cross_repo_xref(&conn, &args.symbol, &ns_refs) {
        Ok(d) => d,
        Err(e) => return command_error(&e.to_string()),
    };
    let (shown, tests_excluded) = split_impacted_tests(&result.impacted, args.include_tests);
    let impacted: Vec<Value> = shown
        .iter()
        .map(|entry| {
            let mut map = Map::new();
            map.insert("symbol".into(), Value::from(entry.symbol.clone()));
            map.insert("file".into(), Value::from(entry.file.clone()));
            map.insert("repo".into(), Value::from(entry.repo.clone()));
            map.insert("depth".into(), Value::from(entry.depth));
            Value::Object(map)
        })
        .collect();
    let cycles: Vec<Value> = result
        .cycles
        .iter()
        .map(|(symbol, depth)| serde_json::json!({"symbol": symbol, "depth": depth}))
        .collect();
    let total = shown.len();
    let empty = result.impacted.is_empty();
    let collision = args.guard && !result.cycles.is_empty() && total > args.threshold;
    let fallback = if collision {
        match cairn_build::dataflow::get_dataflow(&conn, &args.symbol) {
            Ok(row) => row,
            Err(message) => return command_error(&message),
        }
    } else {
        None
    };
    if args.as_json {
        let mut object = Map::new();
        if !collision {
            object.insert("impacted".into(), Value::Array(impacted));
        }
        object.insert("cycles".into(), Value::Array(cycles));
        object.insert("total".into(), Value::from(total as i64));
        if tests_excluded > 0 {
            object.insert("tests_excluded".into(), Value::from(tests_excluded as i64));
        }
        object.insert("truncated".into(), Value::from(result.truncated));
        if !result.substring_seeds.is_empty() {
            let seeds: Vec<Value> = result
                .substring_seeds
                .iter()
                .map(|seed| Value::from(seed.clone()))
                .collect();
            object.insert("seeds".into(), Value::Array(seeds));
        }
        if !dependents.is_empty() {
            let cross: Vec<Value> = dependents
                .iter()
                .map(|d| {
                    let mut m = Map::new();
                    m.insert("repo".into(), Value::from(d.repo.clone()));
                    m.insert("count".into(), Value::from(d.count));
                    Value::Object(m)
                })
                .collect();
            object.insert("cross_repo".into(), Value::Array(cross));
        }
        if args.guard {
            let mut guard = Map::new();
            guard.insert("collision".into(), Value::from(collision));
            guard.insert("threshold".into(), Value::from(args.threshold as i64));
            if collision {
                let dataflow = fallback.as_ref().map_or(Value::Null, dataflow_json);
                guard.insert("dataflow".into(), dataflow);
            }
            object.insert("guard".into(), Value::Object(guard));
        }
        println!("{}", json_compat::dumps(&Value::Object(object)));
        if empty {
            return negative_answer();
        }
        return ExitCode::SUCCESS;
    }
    if collision {
        print_collision_warning(
            &conn,
            &args.symbol,
            total,
            &result.cycles,
            fallback.as_ref(),
        );
        return ExitCode::SUCCESS;
    }
    if let Some(note) = substring_seed_note(&args.symbol, &result.substring_seeds) {
        eprintln!("{note}");
    }
    if !result.cycles.is_empty() {
        let names: Vec<String> = result
            .cycles
            .iter()
            .map(|(s, _)| format!("'{}'", s))
            .collect();
        if names.len() <= 15 {
            println!("Cycles detected: [{}]", names.join(", "));
        } else {
            let head: Vec<String> = names.iter().take(15).cloned().collect();
            println!(
                "Cycles detected ({}): [{}] ...",
                names.len(),
                head.join(", ")
            );
        }
    }
    if empty {
        eprintln!("No impacted symbols for '{}'.", args.symbol);
        return negative_answer();
    }
    println!("Total impacted: {}", fmt_int(total as i64));
    if tests_excluded > 0 {
        println!("Tests excluded: {tests_excluded} (--include-tests lists them)");
    }
    let per_depth = if total > IMPACT_COMPACT_ABOVE {
        println!(
            "Common name: first {IMPACT_COMPACT_ROWS} per depth shown; --json has the full list."
        );
        IMPACT_COMPACT_ROWS
    } else {
        IMPACT_ROWS_PER_DEPTH
    };
    if !dependents.is_empty() {
        let consumers: Vec<String> = dependents
            .iter()
            .take(5)
            .map(|d| format!("{} (x{})", d.repo, d.count))
            .collect();
        println!(
            "Cross-repo: {} repo(s) depend — {}",
            dependents.len(),
            consumers.join(", ")
        );
    }
    if result.truncated {
        let caps = impact_caps(&conn, &args.symbol, total);
        eprintln!(
            "Truncated: hit the {}; narrow the query for full coverage.",
            caps.join(" and the ")
        );
    }
    let mut depths: Vec<i64> = shown.iter().map(|e| e.depth).collect();
    depths.sort();
    depths.dedup();
    for d in depths {
        let group: Vec<&cairn_query::tools_nav::ImpactEntry> =
            shown.iter().filter(|e| e.depth == d).copied().collect();
        println!("\nDepth {d} ({}):", group.len());
        for entry in group.iter().take(per_depth) {
            println!(
                "  {:<30} {}  ({})",
                entry.symbol,
                shorten(&entry.file),
                entry.repo
            );
        }
        if group.len() > per_depth {
            println!("  ... and {} more", group.len() - per_depth);
        }
    }
    ExitCode::SUCCESS
}

/// Impacted entries to show, and how many test symbols were left out.
fn split_impacted_tests(
    impacted: &[cairn_query::tools_nav::ImpactEntry],
    include_tests: bool,
) -> (Vec<&cairn_query::tools_nav::ImpactEntry>, usize) {
    let is_test = |e: &cairn_query::tools_nav::ImpactEntry| {
        cairn_query::tools_nav::is_test_symbol(&e.file, &e.symbol, "").is_some()
    };
    if include_tests {
        return (impacted.iter().collect(), 0);
    }
    let shown: Vec<_> = impacted.iter().filter(|e| !is_test(e)).collect();
    let excluded = impacted.len() - shown.len();
    (shown, excluded)
}

/// The note naming the substring matches a symbol was seeded from; None when it resolved exactly.
fn substring_seed_note(symbol: &str, seeds: &[String]) -> Option<String> {
    if seeds.is_empty() {
        return None;
    }
    let shown: Vec<String> = seeds.iter().take(10).cloned().collect();
    let more = seeds.len().saturating_sub(shown.len());
    let more = if more > 0 {
        format!(", +{more} more")
    } else {
        String::new()
    };
    Some(format!(
        "No exact or qualified definition named '{symbol}'; seeded from {} substring matches: {}{more}",
        seeds.len(),
        shown.join(", ")
    ))
}

/// The caps that stopped an impact traversal: seed cap, symbol cap, else the per-hop caller cap.
fn impact_caps(conn: &Connection, symbol: &str, total: usize) -> Vec<String> {
    let seed_capped = cairn_query::tools_nav::find_definition(
        conn,
        symbol,
        cairn_query::tools_nav::SEED_CAP as i64 + 1,
    )
    .is_ok_and(|rows| rows.len() > cairn_query::tools_nav::SEED_CAP);
    let mut caps = Vec::new();
    if seed_capped {
        caps.push(format!(
            "seed cap ({} definitions)",
            cairn_query::tools_nav::SEED_CAP
        ));
    }
    if total >= IMPACT_SYMBOL_CAP as usize {
        caps.push(format!("symbol cap ({IMPACT_SYMBOL_CAP})"));
    }
    if caps.is_empty() {
        caps.push("per-hop caller cap".to_string());
    }
    caps
}

fn print_collision_warning(
    conn: &Connection,
    symbol: &str,
    total: usize,
    cycles: &[(String, i64)],
    fallback: Option<&cairn_build::dataflow::DataflowRow>,
) {
    let shown: Vec<String> = cycles
        .iter()
        .take(8)
        .map(|(s, _)| format!("'{s}'"))
        .collect();
    let more = if cycles.len() > 8 {
        format!(" ... and {} more", cycles.len() - 8)
    } else {
        String::new()
    };
    println!(
        "Warning: {symbol}: impact reports {} impacted symbols, but the traversal passed \
         through common/colliding names [{}]{more} -- this reads as a name-collision \
         artifact, not real coupling (Golden Rule 6). Not printing the raw dump.",
        fmt_int(total as i64),
        shown.join(", ")
    );
    println!("\nFalling back to the precomputed dataflow index:");
    match fallback {
        Some(row) => print_dataflow(row),
        None => println!(
            "{} Or re-run with a more specific qualified name.",
            missing_dataflow_message(conn, symbol)
        ),
    }
}

/// deps handler.
pub(super) fn deps(args: DepsArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let namespaces = namespace_table(Path::new(&conn_store_workspace(&db)));
    let result = match cairn_query::graph::cross_repo_deps(&conn, &args.repo, &namespaces) {
        Ok(result) => result,
        Err(e) => return command_error(&e.to_string()),
    };
    unknown_repo_notes(&args.repo, &result.unknown_repos);
    let dependencies_json: Vec<Value> = result
        .dependencies
        .iter()
        .map(|dep| {
            serde_json::json!({
                "repo": dep.repo,
                "type": "import",
                "evidence": dep.evidence,
                "count": dep.count,
            })
        })
        .collect();
    let dependents_json: Vec<Value> = result
        .dependents
        .iter()
        .map(|dep| {
            serde_json::json!({
                "repo": dep.repo,
                "type": "import",
                "count": dep.count,
            })
        })
        .collect();
    if args.as_json {
        let mut object = Map::new();
        object.insert("dependencies".into(), Value::Array(dependencies_json));
        object.insert("dependents".into(), Value::Array(dependents_json));
        if !result.unknown_repos.is_empty() {
            let unknown: Vec<Value> = result
                .unknown_repos
                .iter()
                .map(|repo| Value::from(repo.clone()))
                .collect();
            object.insert("unknown_repos".into(), Value::Array(unknown));
        }
        println!("{}", json_compat::dumps(&Value::Object(object)));
        if result.dependencies.is_empty() && result.dependents.is_empty() {
            return negative_answer();
        }
        return ExitCode::SUCCESS;
    }
    println!("=== {} depends on ===", args.repo);
    if result.dependencies.is_empty() {
        println!("  (none)");
    } else {
        for dep in &result.dependencies {
            println!(
                "  {:<18} (import: {}) x{}",
                dep.repo, dep.evidence, dep.count
            );
        }
    }
    println!("\n=== Dependents of {} ===", args.repo);
    if result.dependents.is_empty() {
        println!("  (none)");
    } else {
        for dep in &result.dependents {
            println!("  {:<18} x{}", dep.repo, dep.count);
        }
    }
    if result.dependencies.is_empty() && result.dependents.is_empty() {
        return negative_answer();
    }
    ExitCode::SUCCESS
}

/// Stderr notes for the repos `deps` names that the store does not hold.
fn unknown_repo_notes(repo: &str, unknown: &[String]) {
    if unknown.iter().any(|id| id == repo) {
        eprintln!("unknown repo '{repo}'");
    }
    for owner in unknown.iter().filter(|id| id.as_str() != repo) {
        eprintln!("namespace owner not in the store: {owner}");
    }
}

/// federated-search handler.
pub(super) fn federated_search(args: FederatedSearchArgs) -> ExitCode {
    if args.limit < 1 {
        return usage_error("--limit must be at least 1");
    }
    if args.query.trim().is_empty() {
        return usage_error("query must not be empty");
    }
    let limit = args.limit.clamp(1, 1000) as usize;
    if let Some(message) = unreadable_registry() {
        return command_error(&message);
    }
    let result = match cairn_query::tools_federation::federated_search_data(&args.query, limit) {
        Ok(result) => result,
        Err(message) => return command_error(&message),
    };
    let searched = result
        .states
        .iter()
        .filter(|(_, state)| state == "ok")
        .count();
    let hit_value = |hit: &cairn_query::tools_search::SemanticMatch, workspace: &str| -> Value {
        serde_json::json!({
            "id": hit.id,
            "name": hit.name,
            "kind": hit.kind,
            "qualified_name": hit.qualified_name,
            "file_path": hit.file_path,
            "repo": hit.repo,
            "score": hit.score,
            "chunk": hit.chunk,
            "provenance": hit.provenance,
            "reranked": hit.reranked,
            "workspace": workspace,
        })
    };
    if args.as_json {
        let mut object = Map::new();
        object.insert("query".into(), Value::from(args.query.clone()));
        object.insert(
            "hits".into(),
            Value::Array(
                result
                    .hits
                    .iter()
                    .map(|(hit, ws)| hit_value(hit, ws))
                    .collect(),
            ),
        );
        object.insert(
            "dropped".into(),
            Value::Array(
                result
                    .dropped
                    .iter()
                    .map(|d| Value::from(d.clone()))
                    .collect(),
            ),
        );
        let mut states_map = Map::new();
        for (ws, state) in &result.states {
            states_map.insert(ws.clone(), Value::from(state.clone()));
        }
        object.insert("states".into(), Value::Object(states_map));
        let mut errors_map = Map::new();
        for (ws, message) in &result.errors {
            errors_map.insert(ws.clone(), Value::from(message.clone()));
        }
        object.insert("errors".into(), Value::Object(errors_map));
        println!("{}", json_compat::dumps(&Value::Object(object)));
        if searched == 0 {
            return command_error("No store could be searched.");
        }
        if result.hits.is_empty() {
            return negative_answer();
        }
        return ExitCode::SUCCESS;
    }
    if result.states.is_empty() {
        return command_error("No stores are registered.");
    }
    for (hit, workspace) in &result.hits {
        println!(
            "{:<10} {:<35} {}  ({})  [{}]  {}  {}",
            hit.kind,
            hit.name,
            hit.file_path,
            hit.repo,
            workspace,
            format_g(hit.score),
            hit.provenance,
        );
    }
    if !result.dropped.is_empty() {
        println!();
        println!("Dropped stores ({}):", result.dropped.len());
        for ws in &result.dropped {
            let state = result
                .states
                .iter()
                .find(|(w, _)| w == ws)
                .map(|(_, s)| s.as_str())
                .unwrap_or("unknown");
            let detail = result
                .errors
                .iter()
                .find(|(w, _)| w == ws)
                .map(|(_, message)| format!(": {message}"))
                .unwrap_or_default();
            println!("  {state:<10} {ws}{detail}");
        }
    }
    if searched == 0 {
        return command_error("No store could be searched.");
    }
    if result.hits.is_empty() {
        eprintln!("No hits for '{}'.", args.query);
        return negative_answer();
    }
    ExitCode::SUCCESS
}

/// The registry error when `workspaces.json` exists but is not a parseable registry.
fn unreadable_registry() -> Option<String> {
    store_paths::try_load_registry().err()
}

/// `format(value, "g")` for the score column (6 significant digits).
pub(super) fn format_g(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    let exp = value.abs().log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        return format!("{value:e}");
    }
    let decimals = (5 - exp).max(0) as usize;
    let fixed = format!("{value:.decimals$}");
    // Only a fractional part may be trimmed: integral zeros are significant.
    if decimals == 0 {
        return fixed;
    }
    fixed
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

/// tree handler.
pub(super) fn tree(args: TreeArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let buckets = match cli_rows::get_tree_rows(&conn, &args.repo) {
        Ok(buckets) => buckets,
        Err(e) => return command_error(&e.to_string()),
    };
    if buckets.is_empty() {
        eprintln!("No data for repo '{}'.", args.repo);
        return negative_answer();
    }
    for (key, count) in buckets.iter().take(30) {
        println!("  {:>6}  {key}", count);
    }
    if buckets.len() > 30 {
        println!("  ... and {} more directories", buckets.len() - 30);
    }
    ExitCode::SUCCESS
}

/// path handler.
#[allow(clippy::too_many_arguments)]
pub(super) fn path(args: PathArgs) -> ExitCode {
    if args.from_pattern.trim().is_empty() || args.to_pattern.trim().is_empty() {
        return usage_error("--from/--to patterns must be non-empty.");
    }
    if let Some(max_depth) = args.max_depth
        && max_depth < 1
    {
        return usage_error("--max-depth must be >= 1.");
    }
    if args.limit < 1 {
        return usage_error("--limit must be >= 1.");
    }
    let effective_depth = args.max_depth.unwrap_or(CLOSURE_MAX_DEPTH);
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let (from_syms, from_capped) =
        match cairn_query::graph::resolve_pattern_symbols_capped(&conn, &args.from_pattern) {
            Ok(resolved) => resolved,
            Err(e) => return command_error(&e.to_string()),
        };
    let (to_syms, to_capped) =
        match cairn_query::graph::resolve_pattern_symbols_capped(&conn, &args.to_pattern) {
            Ok(resolved) => resolved,
            Err(e) => return command_error(&e.to_string()),
        };
    for (side, pattern, capped) in [
        ("from", &args.from_pattern, from_capped),
        ("to", &args.to_pattern, to_capped),
    ] {
        if capped {
            eprintln!(
                "The --{side} pattern '{pattern}' matches more than {} symbols (PATTERN_CAP); \
                 capped at {}. Narrow the pattern for full coverage.",
                cairn_query::graph::PATTERN_CAP,
                cairn_query::graph::PATTERN_CAP
            );
        }
    }
    if from_syms.is_empty() || to_syms.is_empty() {
        let mut notes = Vec::new();
        for (side, pattern, syms) in [
            ("from", &args.from_pattern, &from_syms),
            ("to", &args.to_pattern, &to_syms),
        ] {
            if syms.is_empty() {
                notes.push(format!("no symbols match {side} pattern '{pattern}'"));
            }
        }
        return no_match(false, notes.join("\n"));
    }
    let from_ids: std::collections::HashSet<String> = from_syms.into_iter().map(|s| s.id).collect();
    let to_ids: std::collections::HashSet<String> = to_syms.into_iter().map(|s| s.id).collect();
    let limit = args.limit as usize;
    // Fetches one path past the limit.
    let paths = match cairn_query::graph::find_symbol_paths_limited(
        &conn,
        &from_ids,
        &to_ids,
        args.fuzzy,
        effective_depth,
        limit + 1,
    ) {
        Ok(paths) => paths,
        Err(e) => return command_error(&e.to_string()),
    };
    if paths.is_empty() {
        return no_match(
            false,
            format!(
                "no path within {effective_depth} hops from '{}' to '{}'",
                args.from_pattern, args.to_pattern
            ),
        );
    }
    // Hops count edges, the unit `--max-depth` and the negative answer use.
    for (index, symbol_path) in paths.iter().take(limit).enumerate() {
        println!(
            "path {} ({} -> {}, {} hops):",
            index + 1,
            args.from_pattern,
            args.to_pattern,
            symbol_path.hops.len().saturating_sub(1)
        );
        for hop in &symbol_path.hops {
            let line = hop
                .line
                .map(|l| l.to_string())
                .unwrap_or_else(|| "?".into());
            println!(
                "  {}:{} {} [{}]",
                hop.file, line, hop.symbol, hop.resolution
            );
        }
    }
    if paths.len() > limit {
        eprintln!("Paths capped at {limit}; raise --limit for more.");
    }
    ExitCode::SUCCESS
}

/// taint handler.
pub(super) fn taint(args: TaintArgs) -> ExitCode {
    if let Some(max_depth) = args.max_depth
        && max_depth < 1
    {
        return usage_error("--max-depth must be >= 1.");
    }
    if args.limit < 1 {
        return usage_error("--limit must be >= 1.");
    }
    let ws = store_paths::resolve_workspace(None);
    let config = load_config(ws);
    let registry = cairn_query::graph::merged_registry(&config.taint_sources, &config.taint_sinks);
    let unknown: Vec<String> = [
        ("source", &args.from_pattern, &registry.0),
        ("sink", &args.to_pattern, &registry.1),
    ]
    .into_iter()
    .filter_map(|(kind, pattern, table)| {
        let categories: Vec<&str> = table.iter().map(|(c, _)| c.as_str()).collect();
        let names: Vec<&str> = table
            .iter()
            .flat_map(|(_, n)| n.iter().map(String::as_str))
            .collect();
        if categories.contains(&pattern.as_str()) || names.contains(&pattern.as_str()) {
            None
        } else {
            let mut sorted_categories = categories.to_vec();
            sorted_categories.sort();
            Some(format!(
                "unknown {kind} pattern '{pattern}' (known {kind} categories: {})",
                if sorted_categories.is_empty() {
                    "none".to_string()
                } else {
                    sorted_categories.join(", ")
                }
            ))
        }
    })
    .collect();
    if !unknown.is_empty() {
        return usage_error(&unknown.join("; "));
    }
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let effective_depth = args.max_depth.unwrap_or(CLOSURE_MAX_DEPTH);
    let limit = args.limit as usize;
    // Fetches one path past the limit.
    let paths = match cairn_query::graph::find_paths_registry_limited(
        &conn,
        &registry,
        &args.from_pattern,
        &args.to_pattern,
        args.fuzzy,
        effective_depth,
        limit + 1,
    ) {
        Ok(paths) => paths,
        Err(e) => return command_error(&e.to_string()),
    };
    if paths.is_empty() {
        eprintln!(
            "No taint paths from '{}' to '{}'.",
            args.from_pattern, args.to_pattern
        );
        return negative_answer();
    }
    // Hops count edges, the unit `--max-depth` uses.
    for (index, taint_path) in paths.iter().take(limit).enumerate() {
        println!(
            "taint path {} ({} -> {}, {} hops):",
            index + 1,
            args.from_pattern,
            args.to_pattern,
            taint_path.hops.len().saturating_sub(1)
        );
        for hop in &taint_path.hops {
            let line = hop
                .line
                .map(|l| l.to_string())
                .unwrap_or_else(|| "?".into());
            println!(
                "  {}:{} {} [{}]",
                hop.file, line, hop.symbol, hop.resolution
            );
        }
    }
    if paths.len() > limit {
        eprintln!("Taint paths capped at {limit}; raise --limit for more.");
    }
    ExitCode::SUCCESS
}
