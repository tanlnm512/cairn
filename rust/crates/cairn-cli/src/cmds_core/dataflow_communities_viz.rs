//! `cairn dataflow`, `communities` and `viz`.

use super::args::{
    CommunitiesArgs, DataflowBuildArgs, DataflowLookupArgs, VizArgs, VizFormat, VizScope,
};
use super::shared::{
    TRAVERSAL_MAX_DEPTH, UNSYNCED, command_error, conn_store_workspace, fresh_or_exit,
    namespace_table, negative_answer, number_value, read_or_exit, refresh_flag, usage_error,
};
use crate::cli_paths::db_arg;
use crate::json_compat;
use crate::store_paths;
use crate::targz::write_renamed_with;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::path::Path;
use std::process::ExitCode;

/// dataflow build handler.
pub(super) fn dataflow_build(args: DataflowBuildArgs) -> ExitCode {
    let db = db_arg(&args.db);
    if !Path::new(&db).is_file() {
        return command_error(&format!("no graph DB at {db} — run `cairn build` first"));
    }
    let workspace = store_paths::resolve_workspace(None);
    // Holds the build lock for the write.
    let (_lock, mut conn) = match cairn_store::swap::open_locked(Path::new(&db)) {
        Ok(opened) => opened,
        Err(e) => return command_error(&format!("cannot open {db}: {e}")),
    };
    let count = match cairn_build::dataflow::build_dataflow_index(
        &mut conn,
        &workspace.to_string_lossy(),
        args.max_symbols,
    ) {
        Ok(count) => count,
        Err(message) => return command_error(&message),
    };
    println!("Dataflow index built: {count} public symbols indexed.");
    ExitCode::SUCCESS
}

/// dataflow lookup handler.
pub(super) fn dataflow_lookup(args: DataflowLookupArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let row = match cairn_build::dataflow::get_dataflow(&conn, &args.symbol) {
        Ok(row) => row,
        Err(message) => return command_error(&message),
    };
    let Some(row) = row else {
        eprintln!("{}", missing_dataflow_message(&conn, &args.symbol));
        return ExitCode::FAILURE;
    };
    if args.as_json {
        println!("{}", json_compat::dumps(&dataflow_json(&row)));
        return ExitCode::SUCCESS;
    }
    print_dataflow(&row);
    ExitCode::SUCCESS
}

/// The `stale` / `truncated` notes a dataflow row carries, text form.
fn dataflow_notes(row: &cairn_build::dataflow::DataflowRow) -> Vec<String> {
    let mut notes = Vec::new();
    if row.stale {
        notes.push(
            "Note: the graph changed since this row was built; run `cairn dataflow build` to refresh."
                .to_string(),
        );
    }
    if row.truncated {
        notes.push(
            "Note: the index was built under a symbol cap, so this row may be incomplete; \
             raise --max-symbols on `cairn dataflow build` for full coverage."
                .to_string(),
        );
    }
    notes
}

/// Why `symbol` has no dataflow row, naming the state that explains the miss.
pub(super) fn missing_dataflow_message(conn: &Connection, symbol: &str) -> String {
    if cairn_build::dataflow::is_dataflow_stale(conn) {
        return format!(
            "No dataflow entry for '{symbol}': the index is stale (the graph changed since \
             the last build). Run `cairn dataflow build` first."
        );
    }
    let empty: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM dataflow)", [], |r| r.get(0))
        .unwrap_or(true);
    if empty || !cairn_build::dataflow::symbol_exists(conn, symbol) {
        return format!("No dataflow entry for '{symbol}'. Run `cairn dataflow build` first.");
    }
    if cairn_build::dataflow::is_dataflow_truncated(conn) {
        return format!(
            "No dataflow entry for '{symbol}': the index was capped below the public symbol \
             count. Run `cairn dataflow build` with a higher --max-symbols for full coverage."
        );
    }
    format!("No dataflow entry for '{symbol}': the index covers public symbols only.")
}

pub(super) fn dataflow_json(row: &cairn_build::dataflow::DataflowRow) -> Value {
    let strings =
        |items: &[String]| Value::Array(items.iter().map(|s| Value::from(s.clone())).collect());
    let mut map = Map::new();
    map.insert("symbol".into(), Value::from(row.symbol.clone()));
    map.insert("repo".into(), Value::from(row.repo.clone()));
    map.insert("within_repo".into(), strings(&row.within_repo));
    map.insert("cross_repo".into(), strings(&row.cross_repo));
    map.insert("updated".into(), number_value(row.updated));
    if !row.analysis_errors.is_empty() {
        map.insert("analysis_errors".into(), strings(&row.analysis_errors));
    }
    if row.ambiguous {
        map.insert("ambiguous".into(), Value::from(true));
    }
    if row.stale {
        map.insert("stale".into(), Value::from(true));
    }
    if row.truncated {
        map.insert("truncated".into(), Value::from(true));
    }
    Value::Object(map)
}

pub(super) fn print_dataflow(row: &cairn_build::dataflow::DataflowRow) {
    println!("Symbol: {}  (repo: {})", row.symbol, row.repo);
    for note in dataflow_notes(row) {
        println!("{note}");
    }
    if row.ambiguous {
        println!(
            "Note: '{}' is public in multiple repos; showing the {} row.",
            row.symbol, row.repo
        );
    }
    if !row.analysis_errors.is_empty() {
        eprintln!("Analysis errors: {}", row.analysis_errors.join("; "));
    }
    if !row.within_repo.is_empty() {
        println!("Within-repo impact ({} symbols):", row.within_repo.len());
        for symbol in row.within_repo.iter().take(20) {
            println!("  {symbol}");
        }
        if row.within_repo.len() > 20 {
            println!("  ... and {} more", row.within_repo.len() - 20);
        }
    } else {
        println!("Within-repo impact: (none)");
    }
    if !row.cross_repo.is_empty() {
        println!("Cross-repo consumers: {}", row.cross_repo.join(", "));
    } else {
        println!("Cross-repo consumers: (none)");
    }
}

/// communities handler: seeded Louvain partition persisted, then the hub summary.
pub(super) fn communities(args: CommunitiesArgs) -> ExitCode {
    let db = db_arg(&args.db);
    if !Path::new(&db).is_file() {
        return command_error(&format!("no graph DB at {db} — run `cairn build` first"));
    }
    // Holds the build lock for the write.
    let (_lock, mut conn) = match cairn_store::swap::open_locked(Path::new(&db)) {
        Ok(opened) => opened,
        Err(e) => return command_error(&format!("cannot open {db}: {e}")),
    };
    let count = match cairn_build::communities::refresh_communities(&mut conn) {
        Ok(count) => count,
        Err(e) => {
            // A failed refresh leaves the previous partition in place; say whether it is stale.
            let stale = if cairn_build::communities::is_communities_stale(&conn) {
                "; the stored communities are stale"
            } else {
                ""
            };
            return command_error(&format!("cairn communities: {e} ({db}){stale}"));
        }
    };
    if count == 0 {
        println!("no communities found");
        return ExitCode::SUCCESS;
    }
    println!("{count} communities");
    println!("Global hubs:");
    if let Err(e) = print_hub_rows(&conn, None, args.top_k, "  ") {
        return command_error(&format!("cairn communities: {e} ({db})"));
    }
    println!("Communities:");
    let rows = match cairn_build::communities::community_rows(&conn) {
        Ok(rows) => rows,
        Err(e) => return command_error(&format!("cairn communities: {e} ({db})")),
    };
    for (id, label, size) in rows {
        println!("  {id}: {label} ({size} symbols)");
        if let Err(e) = print_hub_rows(&conn, Some(id), args.top_k, "    ") {
            return command_error(&format!("cairn communities: {e} ({db})"));
        }
    }
    ExitCode::SUCCESS
}

/// One hub block: qualified name and degree per row, indented.
fn print_hub_rows(
    conn: &Connection,
    community_id: Option<i64>,
    top_k: usize,
    indent: &str,
) -> Result<(), String> {
    for row in cairn_build::communities::hub_rows(conn, community_id, top_k)? {
        println!(
            "{indent}{} (degree {})",
            row.qualified_name, row.structural_degree
        );
    }
    Ok(())
}

/// viz handler.
pub(super) fn viz(args: VizArgs) -> ExitCode {
    if args.export_path.is_some() && args.output.is_some() {
        return usage_error("--export and --output are mutually exclusive.");
    }
    if args.do_embed && (args.export_path.is_some() || args.format != VizFormat::Mermaid) {
        return usage_error(
            "--embed wraps a Mermaid diagram: it needs --format mermaid and excludes --export.",
        );
    }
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
    let symbol_scopes = matches!(args.scope, VizScope::Symbol | VizScope::Impact);
    if symbol_scopes {
        let Some(symbol) = args
            .symbol
            .as_deref()
            .map(str::trim)
            .filter(|symbol| !symbol.is_empty())
        else {
            return usage_error("--symbol is required for --scope symbol and --scope impact.");
        };
        let known = if matches!(args.scope, VizScope::Symbol) {
            cairn_build::dataflow::symbol_exists(&conn, symbol)
        } else {
            cairn_query::tools_nav::find_definition(&conn, symbol, 1)
                .is_ok_and(|rows| !rows.is_empty())
        };
        if !known {
            eprintln!("No symbol '{symbol}' in the graph.");
            return negative_answer();
        }
    }
    let graph_result: Result<cairn_query::graph::Graph, rusqlite::Error> = match args.scope {
        VizScope::Symbol => {
            cairn_query::graph::get_symbol_graph(&conn, args.symbol.as_deref().unwrap_or(""))
        }
        VizScope::Impact => cairn_query::graph::get_impact_graph(
            &conn,
            args.symbol.as_deref().unwrap_or(""),
            args.depth,
        ),
        VizScope::Module => {
            cairn_query::graph::get_module_graph(&conn, args.module.as_deref().unwrap_or(""), false)
        }
        VizScope::Repo => {
            cairn_query::graph::get_repo_graph(&conn, args.repo.as_deref().unwrap_or(""))
        }
        VizScope::Deps => {
            let namespaces = namespace_table(Path::new(&conn_store_workspace(&db)));
            cairn_query::graph::get_deps_graph(&conn, &namespaces)
        }
    };
    let graph = match graph_result {
        Ok(graph) => graph,
        Err(e) => return command_error(&e.to_string()),
    };
    if let Some(export_path) = &args.export_path {
        let viewer = viewer_js();
        let graph_json = json_compat::dumps_compact(&graph).replace('<', "\\u003c");
        let html = cairn_query::graph::to_html(&graph, &viewer, &graph_json);
        if let Err(e) = write_renamed_with(Path::new(export_path), html.as_bytes(), &UNSYNCED) {
            return command_error(&format!("cannot write {export_path}: {e}"));
        }
        println!("Wrote {export_path}");
        return ExitCode::SUCCESS;
    }
    let out = match args.format {
        VizFormat::Mermaid => {
            if args.do_embed {
                cairn_query::graph::viz_embed(&graph)
            } else {
                cairn_query::graph::to_mermaid(&graph)
            }
        }
        VizFormat::Dot => cairn_query::graph::to_dot(&graph),
        VizFormat::Json => json_compat::dumps(&graph),
    };
    match &args.output {
        None => println!("{out}"),
        Some(path) => {
            if let Err(e) = write_renamed_with(Path::new(path), out.as_bytes(), &UNSYNCED) {
                return command_error(&format!("cannot write {path}: {e}"));
            }
            println!("Wrote {path}");
        }
    }
    ExitCode::SUCCESS
}

/// The dashboard's bundled vis-network build without its source-map pointer.
fn viewer_js() -> String {
    crate::dashboard::assets::static_file("/vis-network.min.js")
        .map(|bytes| {
            String::from_utf8_lossy(bytes)
                .lines()
                .filter(|line| !line.starts_with("//# sourceMappingURL="))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}
