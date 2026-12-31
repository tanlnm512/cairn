//! `cairn viz`.

use super::args::{VizArgs, VizFormat, VizScope};
use super::graph_read::eprint_sentence;
use super::shared::{
    TRAVERSAL_MAX_DEPTH, UNSYNCED, command_error, conn_store_workspace, fresh_or_exit,
    namespace_table, negative_answer, refresh_flag, usage_error,
};
use crate::cli_paths::db_arg;
use crate::json_compat;
use crate::targz::write_renamed_with;
use rusqlite::Connection;
use std::path::Path;
use std::process::ExitCode;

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
            has_symbol_named(&conn, symbol)
        } else {
            cairn_query::tools_nav::find_definition(&conn, symbol, 1)
                .is_ok_and(|rows| !rows.is_empty())
        };
        if !known {
            eprint_sentence(&format!("No symbol '{symbol}' in the graph."));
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

fn has_symbol_named(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM symbols WHERE name = ?1 LIMIT 1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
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
