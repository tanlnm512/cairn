//! Graph read commands: def, callers, callees, impact, deps, tree, path.

use super::args::{
    BlastArgs, BlastFormat, CalleesArgs, CallersArgs, DefArgs, DepsArgs, ImpactArgs, PathArgs,
    TreeArgs,
};
use super::grep_map_rationale_blast::blast;
use super::shared::{
    TRAVERSAL_MAX_DEPTH, command_error, conn_store_workspace, fmt_int, fresh_or_exit,
    namespace_table, negative_answer, refresh_flag, shorten, usage_error,
};
use crate::cli_paths::db_arg;
use crate::cli_rows;
use crate::display;
use crate::json_compat;
use crate::link_update;
use crate::ui;
use cairn_query::entry_links::read::{
    CodeEntry, entries_for_symbols, knowledge_json, knowledge_section,
};
use cairn_query::entry_links::update::Built;
use cairn_query::graph::Precision;
use cairn_query::graph::inferred::{
    InferredCall, callers_section, concerns_web_code, older_index_note,
};
use cairn_query::graph::inferred_impact::{InferredImpact, impact_section};
use cairn_query::tools_km::Bundle;
use cairn_store::schema::link_state;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::path::Path;
use std::process::ExitCode;

const CLOSURE_MAX_DEPTH: i64 = cairn_query::graph::CLOSURE_MAX_DEPTH;

/// Rows `def` prints before its cap note.
const DEF_ROW_CAP: usize = 50;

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
    eprint_sentence(&note);
    negative_answer()
}

/// A plain sentence on stderr, wrapped at the layout width.
pub(super) fn eprint_sentence(text: &str) {
    for line in ui::wrap(text, 0, display::layout_width()) {
        eprintln!("{line}");
    }
}

fn print_sentence(text: &str) {
    for line in ui::wrap(text, 0, display::layout_width()) {
        println!("{line}");
    }
}

/// A shared section with its first line as a heading.
pub(super) fn headed(section: &str) -> String {
    match section.split_once('\n') {
        Some((first, rest)) => format!("{}\n{rest}", ui::heading(first)),
        None => ui::heading(section),
    }
}

/// Stderr note naming the fixed row cap a lookup hit.
fn cap_note(capped: bool, cap: usize) {
    if capped {
        ui::warning(&format!("capped at {cap}; narrow the query."));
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
    let precision = match precision_or_exit(&conn, args.strict) {
        Ok(precision) => precision,
        Err(code) => return code,
    };
    let data = match cairn_query::tools_nav::callers_data(&conn, &args.symbol, precision, 200, "") {
        Ok(data) => data,
        Err(e) => return command_error(&e.to_string()),
    };
    neighbor_notes(&conn, &data, "callers");
    print_older_index_note(&conn, &args.symbol);
    if data.rows.is_empty() {
        if data.inferred.is_empty() {
            return no_match(
                args.as_json,
                format!("No callers found for '{}'.", args.symbol),
            );
        }
        ui::warning("0 precise callers.");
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
            .chain(data.inferred.iter().map(inferred_caller_json))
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
    if !data.inferred.is_empty() {
        if !data.rows.is_empty() {
            println!();
        }
        println!("{}", headed(&callers_section(&data.inferred)));
    }
    ExitCode::SUCCESS
}

/// A `callers --json` row for an inferred call: the keys of a precise row, then its own.
fn inferred_caller_json(call: &InferredCall) -> Value {
    let mut row = serde_json::json!({
        "edge_line": call.line,
        "edge_column": call.column,
        "edge_kind": "calls",
        "caller_name": call.caller_name,
        "caller_kind": call.caller_kind,
        "caller_id": call.caller_id,
        "file_path": call.file_path,
        "repo": call.repo,
        "resolution": "inferred",
        "target": call.method,
        "reason": call.reason(),
    });
    if call.test {
        row["test"] = Value::from(true);
    }
    row
}

/// Stderr note that an older index lacks routes and inferred links, when `symbol` is code that
/// could have them.
fn print_older_index_note(conn: &Connection, symbol: &str) {
    if older_index_note(conn).is_some() && concerns_web_code(conn, &[symbol.to_string()]) {
        ui::older_index_hint();
    }
}

/// Stderr notices shared by the neighbor commands: staleness, the result cap, and with `fallback` the fuzzy fallback of a non-empty result.
fn precision_or_exit(conn: &rusqlite::Connection, strict: bool) -> Result<Precision, ExitCode> {
    if !strict {
        return Ok(Precision::Precise);
    }
    if cairn_query::graph::strict_ready(conn) {
        return Ok(Precision::Strict);
    }
    Err(command_error(
        "--strict needs a graph that records how each exact edge was resolved; run `cairn index` first.",
    ))
}

fn neighbor_notes<T>(
    conn: &Connection,
    data: &cairn_query::tools_nav::NeighborData<T>,
    noun: &str,
) {
    if !data.stale_banner.is_empty() {
        let repos: Vec<String> = cairn_query::tools_nav::building_repos(conn)
            .iter()
            .map(ui::whole)
            .collect();
        let repos = repos.join(", ");
        ui::warning(&format!(
            "rebuild in progress for {repos}; results may be partial."
        ));
    }
    if data.used_fallback && !data.rows.is_empty() {
        ui::warning(&format!(
            "0 precise {noun}; showing name matches, verify each."
        ));
    }
    if data.hit_limit {
        ui::warning("results capped; narrow the query.");
    }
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
    let data = match cairn_query::tools_nav::callees_data(&conn, &args.symbol, false, 200, "") {
        Ok(data) => data,
        Err(e) => return command_error(&e.to_string()),
    };
    neighbor_notes(&conn, &data, "callees");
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
            "{}:{}  {} {}{}  ({})  {}",
            row.file_path,
            line,
            row.kind,
            row.name.as_deref().unwrap_or("None"),
            resolved,
            row.repo,
            edge_label(&row.edge_kind, row.resolution.as_deref()),
        );
    }
    ExitCode::SUCCESS
}

/// impact handler.
pub(super) fn impact(args: ImpactArgs) -> ExitCode {
    if args.diff {
        let implied = if args.as_json {
            BlastFormat::Json
        } else {
            BlastFormat::Text
        };
        return blast(BlastArgs {
            db: args.db,
            base: args.base,
            output_format: args.output_format.unwrap_or(implied),
            refresh: args.refresh,
            no_refresh: args.no_refresh,
            output: args.output,
        });
    }
    let Some(symbol) = args.symbol else {
        return usage_error(
            "'cairn impact' needs a SYMBOL or --diff: 'cairn impact SYMBOL' shows what breaks if \
             it changes, 'cairn impact --diff' what your git changes reach.",
        );
    };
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
    let precision = match precision_or_exit(&conn, args.strict) {
        Ok(precision) => precision,
        Err(code) => return code,
    };
    let result = match cairn_query::tools_nav::impact_analysis(
        &conn,
        &symbol,
        args.depth,
        precision,
        IMPACT_SYMBOL_CAP,
        None,
    ) {
        Ok(result) => result,
        Err(e) => return command_error(&e.to_string()),
    };
    let inferred = match cairn_query::tools_nav::impact_inferred(
        &conn,
        &symbol,
        args.depth,
        precision,
        IMPACT_SYMBOL_CAP,
        &result,
        args.include_tests,
    ) {
        Ok(inferred) => inferred,
        Err(e) => return command_error(&e.to_string()),
    };
    print_older_index_note(&conn, &symbol);
    let workspace = conn_store_workspace(&db);
    let knowledge = crate::cmds_knowledge::knowledge_default_for(args.db.as_deref());
    // Only a store without link state needs `ready`, which opens the store a second time.
    if !matches!(link_state(&conn), Ok(Some(_)))
        && let Built::Failed(why) =
            link_update::ready(Path::new(&db), &knowledge, Path::new(&workspace))
    {
        ui::warning(&format!("the links of entries could not be built: {why}."));
    }
    // A name found only as a piece of other names has no entries of its own.
    let entry_seeds: &[String] = if result.substring_seeds.is_empty() {
        &result.seed_ids
    } else {
        &[]
    };
    let entries = match entries_for_symbols(&conn, &Bundle::new(&knowledge), entry_seeds) {
        Ok(entries) => entries,
        Err(why) => {
            ui::warning(&format!("the linked entries could not be read: {why}."));
            Vec::new()
        }
    };
    let namespaces = namespace_table(Path::new(&workspace));
    let ns_refs: Vec<(&str, &str)> = namespaces
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dependents = match cairn_query::tools_nav::cross_repo_xref(&conn, &symbol, &ns_refs) {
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
    let empty = result.impacted.is_empty() && inferred.is_empty();
    if args.as_json {
        let mut object = Map::new();
        object.insert("impacted".into(), Value::Array(impacted));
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
        if !inferred.is_empty() {
            object.insert("inferred".into(), inferred_impact_json(&inferred));
        }
        if let Some(knowledge) = knowledge_json(&entries) {
            object.insert("knowledge".into(), knowledge);
        }
        println!("{}", json_compat::dumps(&Value::Object(object)));
        if empty {
            return negative_answer();
        }
        return ExitCode::SUCCESS;
    }
    if let Some(note) = substring_seed_note(&symbol, &result.substring_seeds) {
        ui::warning(&note);
    }
    if !result.cycles.is_empty() {
        let names: Vec<String> = result
            .cycles
            .iter()
            .map(|(s, _)| format!("'{}'", s))
            .collect();
        if names.len() <= 15 {
            print_sentence(&format!("Cycles detected: [{}]", names.join(", ")));
        } else {
            let head: Vec<String> = names.iter().take(15).cloned().collect();
            print_sentence(&format!(
                "Cycles detected ({}): [{}] ...",
                names.len(),
                head.join(", ")
            ));
        }
    }
    if empty {
        eprint_sentence(&format!("No impacted symbols for '{symbol}'."));
        if !entries.is_empty() {
            println!("{}", headed(&knowledge_section(&entries, true)));
        }
        return negative_answer();
    }
    println!("Total impacted: {}", fmt_int(total as i64));
    if tests_excluded > 0 {
        println!("Tests excluded: {tests_excluded} (--include-tests lists them)");
    }
    let per_depth = if total > IMPACT_COMPACT_ABOVE {
        print_sentence(&format!(
            "Common name: first {IMPACT_COMPACT_ROWS} per depth shown; --json has the full list."
        ));
        IMPACT_COMPACT_ROWS
    } else {
        IMPACT_ROWS_PER_DEPTH
    };
    if !dependents.is_empty() {
        let consumers: Vec<String> = dependents
            .iter()
            .take(5)
            .map(|d| format!("{} (x{})", ui::whole(&d.repo), d.count))
            .collect();
        print_sentence(&format!(
            "Cross-repo: {} {} — {}",
            dependents.len(),
            ui::plural(dependents.len(), "repo depends", "repos depend"),
            consumers.join(", ")
        ));
    }
    if result.truncated {
        let caps = impact_caps(&conn, &symbol, total);
        ui::warning(&format!(
            "hit the {}; narrow the query.",
            caps.join(" and the ")
        ));
    }
    let mut depths: Vec<i64> = shown.iter().map(|e| e.depth).collect();
    depths.sort();
    depths.dedup();
    let groups: Vec<Vec<&cairn_query::tools_nav::ImpactEntry>> = depths
        .iter()
        .map(|d| shown.iter().filter(|e| e.depth == *d).copied().collect())
        .collect();
    let name_width = groups
        .iter()
        .flat_map(|group| group.iter().take(per_depth))
        .map(|entry| entry.symbol.chars().count())
        .max()
        .unwrap_or(0);
    for (d, group) in depths.iter().zip(&groups) {
        println!();
        println!("{}", ui::heading(&format!("Depth {d} ({})", group.len())));
        for entry in group.iter().take(per_depth) {
            let place = format!("{}  ({})", shorten(&entry.file), entry.repo);
            for line in ui::row(&entry.symbol, &place, name_width, 2, None) {
                println!("{line}");
            }
        }
        if group.len() > per_depth {
            println!("  ... and {} more", group.len() - per_depth);
        }
    }
    print_impact_section(&inferred);
    print_knowledge_section(&entries);
    ExitCode::SUCCESS
}

fn print_impact_section(inferred: &InferredImpact) {
    if !inferred.is_empty() {
        let section = impact_section(inferred).replacen("class:\n", "class\n", 1);
        println!("\n{}", headed(&section));
    }
}

fn print_knowledge_section(entries: &[CodeEntry]) {
    if !entries.is_empty() {
        println!("\n{}", headed(&knowledge_section(entries, true)));
    }
}

fn inferred_impact_json(inferred: &InferredImpact) -> Value {
    let rows: Vec<Value> = inferred
        .rows
        .iter()
        .map(|entry| {
            let mut row = serde_json::json!({
                "symbol": entry.symbol,
                "file": entry.file,
                "line": entry.line,
                "repo": entry.repo,
                "depth": entry.depth,
                "target": entry.target,
                "reason": entry.reason,
            });
            if entry.test {
                row["test"] = Value::from(true);
            }
            row
        })
        .collect();
    let mut part = Map::new();
    part.insert("total".into(), Value::from(inferred.total));
    if inferred.tests_excluded > 0 {
        part.insert(
            "tests_excluded".into(),
            Value::from(inferred.tests_excluded),
        );
    }
    part.insert("truncated".into(), Value::from(inferred.truncated));
    part.insert("rows".into(), Value::Array(rows));
    Value::Object(part)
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
        "no exact definition of '{symbol}'; seeded from {} substring {}: {}{more}",
        seeds.len(),
        ui::plural(seeds.len(), "match", "matches"),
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
    let dependencies: Vec<(&str, String)> = result
        .dependencies
        .iter()
        .map(|dep| {
            let import = format!("(import: {}) x{}", dep.evidence, dep.count);
            (dep.repo.as_str(), import)
        })
        .collect();
    let dependents: Vec<(&str, String)> = result
        .dependents
        .iter()
        .map(|dep| (dep.repo.as_str(), format!("x{}", dep.count)))
        .collect();
    print_repo_list(&format!("{} depends on", args.repo), &dependencies);
    println!();
    print_repo_list(&format!("Dependents of {}", args.repo), &dependents);
    if result.dependencies.is_empty() && result.dependents.is_empty() {
        return negative_answer();
    }
    ExitCode::SUCCESS
}

fn print_repo_list(title: &str, repos: &[(&str, String)]) {
    println!("{}", ui::heading(title));
    if repos.is_empty() {
        println!("  (none)");
    }
    for line in ui::rows(repos, 2, None) {
        println!("{line}");
    }
}

/// Stderr notes for the repos `deps` names that the store does not hold.
fn unknown_repo_notes(repo: &str, unknown: &[String]) {
    if unknown.iter().any(|id| id == repo) {
        ui::error(&format!("unknown repo '{}'", ui::whole(repo)));
    }
    for owner in unknown.iter().filter(|id| id.as_str() != repo) {
        ui::warning(&format!("repo not in the store: {}", ui::whole(owner)));
    }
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
        eprint_sentence(&format!("No data for repo '{}'.", ui::whole(&args.repo)));
        return negative_answer();
    }
    for (key, count) in buckets.iter().take(30) {
        println!("  {:>6}  {key}", count);
    }
    if buckets.len() > 30 {
        let hidden = buckets.len() - 30;
        let noun = ui::plural(hidden, "directory", "directories");
        println!("  ... and {hidden} more {noun}");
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
            ui::warning(&format!(
                "--{side} '{pattern}' matches over {} symbols (PATTERN_CAP); capped, narrow it.",
                cairn_query::graph::PATTERN_CAP
            ));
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
        false,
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
        let hops = symbol_path.hops.len().saturating_sub(1);
        let title = format!(
            "path {} ({} -> {}, {hops} {})",
            index + 1,
            args.from_pattern,
            args.to_pattern,
            ui::plural(hops, "hop", "hops")
        );
        println!("{}", ui::heading(&title));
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
        ui::warning(&format!("paths capped at {limit}; raise --limit."));
    }
    ExitCode::SUCCESS
}
