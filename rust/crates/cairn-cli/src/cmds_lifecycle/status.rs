//! Store status report.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rusqlite::Connection;

use crate::cli_paths::db_arg;
use crate::cli_rows;
use crate::display;
use crate::store_paths;

pub struct StatusArgs {
    pub db: Option<String>,
    pub knowledge: Option<String>,
}

/// Open an existing cairn store read-only without creating or migrating it.
pub(super) fn open_readonly_store(db: &str) -> Result<Connection, String> {
    let path = Path::new(db);
    if !path.exists() {
        return Err(format!("store not found at {db} — run `cairn build` first"));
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
    let knowledge_path = args
        .knowledge
        .clone()
        .map_or_else(|| store_paths::resolve_store(None).knowledge, PathBuf::from);
    let bundle = cairn_query::tools_km::Bundle::new(&knowledge_path);
    let compass_n = bundle.list_concepts(Some("compass/")).len();
    let wiki_n = bundle.list_concepts(Some("wiki/")).len();

    display::kv(
        "graph",
        &format!(
            "{} repos · {} symbols · {} edges",
            stats.repos,
            crate::cmds_core::fmt_int(stats.symbols),
            crate::cmds_core::fmt_int(stats.edges),
        ),
    );
    display::kv("compass", &format!("{compass_n} files"));
    display::kv("wiki", &format!("{wiki_n} articles"));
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
