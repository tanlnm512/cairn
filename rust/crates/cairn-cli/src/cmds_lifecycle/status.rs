//! Store status report.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rusqlite::Connection;

use crate::cli_paths::db_arg;
use crate::cli_rows::{self, GraphStats};
use crate::cmds_core::fmt_int;
use crate::display;
use crate::ui::{self, Column, Mark};

pub struct StatusArgs {
    pub db: Option<String>,
    pub knowledge: Option<String>,
    pub details: bool,
}

/// Open an existing cairn store read-only without creating or migrating it.
pub(super) fn open_readonly_store(db: &str) -> Result<Connection, String> {
    let path = Path::new(db);
    if !path.exists() {
        return Err(format!("store not found at {db} — run `cairn index` first"));
    }
    let conn =
        cairn_store::conn::open_read_only(path).map_err(|e| format!("cannot open {db}: {e}"))?;
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_meta'",
        [],
        |_| Ok(()),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => {
            format!("not a cairn store: {db} holds no schema_meta table")
        }
        other => format!("cannot open {db}: {other}"),
    })?;
    Ok(conn)
}

pub fn run_status(args: StatusArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match open_readonly_store(&db) {
        Ok(conn) => conn,
        Err(msg) => return crate::cmds_core::command_error(&msg),
    };
    let stats = cli_rows::get_stats(&conn);
    let knowledge_path = args.knowledge.clone().map_or_else(
        || crate::store_paths::knowledge_default_for(args.db.as_deref()),
        PathBuf::from,
    );
    let bundle = cairn_query::tools_km::Bundle::new(&knowledge_path);
    let document_n = bundle.list_concepts(Some("wiki/documents/")).len();

    let mut rows: Vec<(String, String)> = vec![
        ("graph".into(), graph_summary(&stats)),
        ("files".into(), fmt_int(stats.files)),
        ("imports".into(), fmt_int(stats.imports)),
        resolution_row(&stats),
        (
            "documents".into(),
            format!("{document_n} {}", ui::plural(document_n, "page", "pages")),
        ),
    ];
    for tier in cairn_query::tools_km::TIERS {
        let mems = cairn_query::tools_km::list_memories(&bundle, Some(tier), None);
        let avg = if mems.is_empty() {
            0.0
        } else {
            mems.iter()
                .map(|m| m.ext_f64("memory_score").unwrap_or(0.0))
                .sum::<f64>()
                / mems.len() as f64
        };
        // The tier average is rounded to 3 decimals before the .2 display.
        let avg = format!("{avg:.3}").parse::<f64>().unwrap_or(avg);
        rows.push((
            format!("  {tier}"),
            format!("{} (avg {avg:.2})", mems.len()),
        ));
    }
    if args.details {
        rows.push(edges_row(&stats));
        rows.extend(edge_source_rows(&stats));
        rows.extend(skipped_row(&stats));
    }
    let width = display::layout_width();
    println!("{}", ui::rows(&rows, 0, width).join("\n"));
    if args.details {
        print_tables(&stats);
    }

    let (total, rows) = parse_errors(&conn);
    if total > 0 {
        let summary = format!("Parse errors: {total}");
        println!("{}", ui::status(Mark::Warn, &summary, width).join("\n"));
        for (file_path, message) in &rows {
            let mut message = message.clone().unwrap_or_default();
            if message.chars().count() > 100 {
                message = format!("{}...", message.chars().take(100).collect::<String>());
            }
            println!("  {} — {message}", crate::cmds_core::shorten(file_path));
        }
        if total as usize > rows.len() {
            println!("  ... and {} more", total as usize - rows.len());
        }
    }
    ExitCode::SUCCESS
}

fn graph_summary(stats: &GraphStats) -> String {
    format!(
        "{} {} · {} {} · {} {}",
        stats.repos,
        ui::plural(stats.repos, "repo", "repos"),
        fmt_int(stats.symbols),
        ui::plural(stats.symbols, "symbol", "symbols"),
        fmt_int(stats.edges),
        ui::plural(stats.edges, "edge", "edges"),
    )
}

fn edges_row(stats: &GraphStats) -> (String, String) {
    let value = format!(
        "{} ({} resolved)",
        fmt_int(stats.edges),
        fmt_int(stats.edges_resolved)
    );
    ("edges".into(), value)
}

fn resolution_row(stats: &GraphStats) -> (String, String) {
    let resolution = &stats.resolution;
    let external_note = if resolution.external > 0 {
        format!(" / {} external", fmt_int(resolution.external))
    } else {
        String::new()
    };
    let value = format!(
        "{} exact / {} ambiguous / {} unresolved{} ({} / {} of resolved)",
        fmt_int(resolution.exact),
        fmt_int(resolution.ambiguous),
        fmt_int(resolution.unresolved),
        external_note,
        fmt_pct(stats.exact_share),
        fmt_pct(stats.ambiguous_share)
    );
    ("resolution".into(), value)
}

/// Present only for a store that holds compiler-index edges.
fn edge_source_rows(stats: &GraphStats) -> Vec<(String, String)> {
    let edges_from = |source: &str| {
        stats
            .edge_sources
            .iter()
            .find(|(name, _)| name == source)
            .map_or(0, |(_, count)| *count)
    };
    let scip_edges = edges_from("scip");
    if scip_edges == 0 {
        return Vec::new();
    }
    let sources = format!(
        "{} tree-sitter / {} scip",
        fmt_int(edges_from("tree_sitter")),
        fmt_int(scip_edges)
    );
    let mut rows = vec![("edge sources".into(), sources)];
    if !stats.exact_share_by_language.is_empty() {
        let shares = stats
            .exact_share_by_language
            .iter()
            .map(|(lang, share)| format!("{lang} {}", fmt_pct(*share)))
            .collect::<Vec<_>>()
            .join("  ");
        rows.push(("exact share".into(), shares));
    }
    rows
}

fn skipped_row(stats: &GraphStats) -> Option<(String, String)> {
    (stats.skipped_total > 0).then(|| {
        let value = format!("{} (not indexed)", fmt_int(stats.skipped_total));
        ("skipped".into(), value)
    })
}

fn print_tables(stats: &GraphStats) {
    for (title, column, counts) in [
        ("By repo", "repo", &stats.by_repo),
        ("By kind", "kind", &stats.by_kind),
        ("Skipped by reason", "reason", &stats.skipped_by_reason),
    ] {
        if counts.is_empty() {
            continue;
        }
        let rows = counts
            .iter()
            .map(|(name, count)| [name.clone(), count.to_string()])
            .collect::<Vec<_>>();
        let columns = [Column::text(column), Column::number("count")];
        println!("\n{}", ui::heading(title));
        println!("{}", ui::table(&columns, &rows, 2).join("\n"));
    }
}

fn fmt_pct(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
}

type ParseErrorRow = (String, Option<String>);

fn parse_errors(conn: &Connection) -> (i64, Vec<ParseErrorRow>) {
    let Ok(total) = conn.query_row("SELECT COUNT(*) FROM parse_errors", [], |r| {
        r.get::<_, i64>(0)
    }) else {
        return (0, Vec::new());
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT file_path, error_message FROM parse_errors \
         ORDER BY timestamp DESC LIMIT 5",
    ) else {
        return (total, Vec::new());
    };
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
    (total, rows)
}
