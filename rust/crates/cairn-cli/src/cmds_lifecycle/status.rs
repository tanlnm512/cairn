//! Store status report.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rusqlite::Connection;

use crate::cli_paths::db_arg;
use crate::cli_rows::{self, GraphStats};
use crate::cmds_core::fmt_int;
use crate::display;
use crate::rail;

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

    display::kv(
        "graph",
        &format!(
            "{} repos · {} symbols · {} edges",
            stats.repos,
            fmt_int(stats.symbols),
            fmt_int(stats.edges),
        ),
    );
    display::kv("files", &fmt_int(stats.files));
    display::kv("imports", &fmt_int(stats.imports));
    print_resolution(&stats);
    display::kv("documents", &format!("{document_n} pages"));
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
        display::kv(
            &format!("  {tier}"),
            &format!("{:>4} (avg {avg:.2})", mems.len()),
        );
    }

    if args.details {
        print_edges(&stats);
        print_edge_sources(&stats);
        print_skipped(&stats);
        print_tables(&stats);
    }

    let (total, rows) = parse_errors(&conn);
    if total > 0 {
        display::warning(&format!("Parse errors: {total}"));
        for (file_path, message) in &rows {
            let mut message = message.clone().unwrap_or_default();
            if message.chars().count() > 100 {
                message = format!("{}...", message.chars().take(100).collect::<String>());
            }
            display::dim(&format!(
                "  {} — {message}",
                crate::cmds_core::shorten(file_path)
            ));
        }
        if total as usize > rows.len() {
            display::dim(&format!("  ... and {} more", total as usize - rows.len()));
        }
    }
    ExitCode::SUCCESS
}

fn print_edges(stats: &GraphStats) {
    display::kv(
        "edges",
        &format!(
            "{} ({} resolved)",
            fmt_int(stats.edges),
            fmt_int(stats.edges_resolved)
        ),
    );
}

fn print_resolution(stats: &GraphStats) {
    let resolution = &stats.resolution;
    let external_note = if resolution.external > 0 {
        format!(" / {} external", fmt_int(resolution.external))
    } else {
        String::new()
    };
    display::kv(
        "resolution",
        &format!(
            "{} exact / {} ambiguous / {} unresolved{} ({} / {} of resolved)",
            fmt_int(resolution.exact),
            fmt_int(resolution.ambiguous),
            fmt_int(resolution.unresolved),
            external_note,
            fmt_pct(stats.exact_share),
            fmt_pct(stats.ambiguous_share)
        ),
    );
}

/// Printed only for a store that holds compiler-index edges.
fn print_edge_sources(stats: &GraphStats) {
    let edges_from = |source: &str| {
        stats
            .edge_sources
            .iter()
            .find(|(name, _)| name == source)
            .map_or(0, |(_, count)| *count)
    };
    let scip_edges = edges_from("scip");
    if scip_edges == 0 {
        return;
    }
    display::kv(
        "edge sources",
        &format!(
            "{} tree-sitter / {} scip",
            fmt_int(edges_from("tree_sitter")),
            fmt_int(scip_edges)
        ),
    );
    if !stats.exact_share_by_language.is_empty() {
        let shares = stats
            .exact_share_by_language
            .iter()
            .map(|(lang, share)| format!("{lang} {}", fmt_pct(*share)))
            .collect::<Vec<_>>()
            .join("  ");
        display::kv("exact share", &shares);
    }
}

fn print_skipped(stats: &GraphStats) {
    if stats.skipped_total > 0 {
        display::kv(
            "skipped",
            &format!("{} (not indexed)", fmt_int(stats.skipped_total)),
        );
    }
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
        rail::print_table(title, [column, "count"], &rows);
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
