//! `cairn import-scip` and `checkpoint`, and what a finished full build records.

use super::args::{CheckpointArgs, ImportScipArgs};
use super::init_config::default_workspace;
use super::shared::{command_error, fmt_int, home_default_store, same_store};
use crate::cli_paths::db_arg;
use crate::display;
use crate::store_paths;
use crate::ui::{self, plural};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// Print laid-out lines and count them as answer characters.
pub(super) fn print_lines(lines: Vec<String>) {
    for line in lines {
        println!("{line}");
    }
}

/// Record the run of a finished full build.
pub(super) fn record_full_build(
    db: &str,
    started: Instant,
    summary: &cairn_build::builder::BuildSummary,
    timings: &cairn_build::builder::StageTimings,
) {
    let elapsed = started.elapsed();
    let resolution = &summary.resolution;
    crate::cmds_lifecycle::record_build_run(
        db,
        "build",
        std::time::SystemTime::now() - elapsed,
        elapsed.as_secs_f64(),
        crate::cmds_lifecycle::BuildRun {
            phase_timings: serde_json::to_value(timings).ok(),
            repos: Some(summary.repos as i64),
            files: Some(summary.files as i64),
            symbols: Some(summary.symbols as i64),
            edges: Some(summary.edges as i64),
            resolution: Some((
                resolution.exact as i64,
                resolution.ambiguous as i64,
                resolution.unresolved as i64,
            )),
            parse_errors: Some(summary.parse_errors as i64),
            skipped: summary.skipped,
        },
    );
}

/// Register `workspace` when `db` is its own store in the cairn home.
pub(super) fn register_default_store(workspace: &str, db: &str) {
    if same_store(Path::new(db), &home_default_store(Path::new(workspace)))
        && let Err(e) = store_paths::register_workspace(Path::new(workspace))
    {
        ui::warning(&format!("could not register workspace {workspace}: {e}"));
    }
}

/// The resolved value of a summary; `contains` edges stay out because they are exact by construction.
pub(super) fn resolved_share(exact: i64, ambiguous: i64, unresolved: i64) -> String {
    let exact_share = (100 * exact)
        .checked_div(exact + ambiguous + unresolved)
        .unwrap_or(0);
    format!(
        "{} exact ({exact_share}%), {} ambiguous, {} unresolved",
        fmt_int(exact),
        fmt_int(ambiguous),
        fmt_int(unresolved)
    )
}

/// import-scip handler: edges-only overlay import.
pub(super) fn import_scip(args: ImportScipArgs) -> ExitCode {
    let db_path = args.db.clone().unwrap_or_else(|| {
        store_paths::resolve_store(None)
            .db
            .to_string_lossy()
            .into_owned()
    });
    let db = Path::new(&db_path);
    if !db.exists() {
        return command_error(&format!(
            "no graph DB at {db_path} — run `cairn index` first"
        ));
    }
    // Holds the build lock for the write.
    let (_lock, mut conn) = match cairn_store::swap::open_locked(db) {
        Ok(opened) => opened,
        Err(e) => return command_error(&format!("cannot open {db_path}: {e}")),
    };
    let symbols: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
        .unwrap_or(0);
    if symbols == 0 {
        return command_error(&format!(
            "graph DB at {db_path} holds no symbols — run `cairn index` first"
        ));
    }
    let workspace = default_workspace(args.workspace.as_deref());
    let record =
        match cairn_build::scip::importer::import_scip_file(&conn, &args.scip_file, &workspace) {
            Ok(record) => record,
            Err(message) => return command_error(&message),
        };
    if record.documents == 0 {
        return command_error(&format!(
            "{} holds no documents; nothing imported",
            args.scip_file
        ));
    }
    if record.matched_documents == 0 {
        return command_error(&format!(
            "none of {} documents in {} matched the graph — check that \
             --workspace/--db point at the workspace this index covers",
            record.documents, args.scip_file
        ));
    }
    // A call that now has an exact target must lose its inferred links.
    let links = match cairn_build::links::rebuild(&conn, &workspace) {
        Ok(links) => links,
        Err(message) => return command_error(&format!("link refresh failed: {message}")),
    };
    if args.with_closure
        && let Err(message) = cairn_build::closure::build_transitive_closure(&mut conn, 4)
    {
        return command_error(&format!("closure rebuild failed: {message}"));
    }
    let skipped_note = if record.skipped_documents > 0 {
        format!(", {} skipped", record.skipped_documents)
    } else {
        String::new()
    };
    let width = display::layout_width();
    let counts = format!(
        "scip: {} {}, {} {}, {} join {}",
        record.edges,
        plural(record.edges, "edge", "edges"),
        record.disagreements,
        plural(record.disagreements, "disagreement", "disagreements"),
        record.join_anomalies,
        plural(record.join_anomalies, "anomaly", "anomalies"),
    );
    let matched = format!(
        "{}/{} {}{skipped_note} from {}",
        record.matched_documents,
        record.documents,
        plural(record.documents, "doc", "docs"),
        ui::whole(&args.scip_file)
    );
    print_lines(ui::wrap(&counts, 0, width));
    print_lines(ui::rows(&[("matched", matched)], 2, width));
    if let Some(note) = links.missing_links_note() {
        ui::missing_links_warning(note);
    }
    ExitCode::SUCCESS
}

/// checkpoint handler: WAL TRUNCATE with before/after sizes.
pub(super) fn checkpoint(args: CheckpointArgs) -> ExitCode {
    let path = db_arg(&args.db);
    if !Path::new(&path).exists() {
        return command_error(&format!("no graph DB at {path} — run `cairn index` first"));
    }
    let conn = match Connection::open(&path) {
        Ok(conn) => conn,
        Err(e) => return command_error(&format!("cannot open {path}: {e}")),
    };
    if let Err(e) = conn.execute_batch("PRAGMA busy_timeout = 10000") {
        return command_error(&format!("checkpoint failed for {path}: {e}"));
    }
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap_or_default();
    if !mode.eq_ignore_ascii_case("wal") {
        return command_error(&format!(
            "checkpoint failed for {path}: database is not in WAL mode (journal_mode={mode})"
        ));
    }
    let wal = PathBuf::from(format!("{path}-wal"));
    let wal_size = |wal: &Path| std::fs::metadata(wal).map(|m| m.len()).unwrap_or(0);
    let before = wal_size(&wal);
    let result: Result<(i64, i64, i64), _> =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        });
    match result {
        Err(e) => command_error(&format!("checkpoint failed for {path}: {e}")),
        Ok((busy, log_frames, checkpointed)) => {
            drop(conn);
            let after = wal_size(&wal);
            let frames = format!("busy={busy} log_frames={log_frames} checkpointed={checkpointed}");
            let size = format!(
                "{} -> {}",
                human_bytes(before as f64),
                human_bytes(after as f64)
            );
            print_lines(ui::rows(
                &[("checkpoint", frames), ("wal size", size)],
                0,
                display::layout_width(),
            ));
            if busy != 0 {
                return command_error(&format!(
                    "checkpoint blocked for {path}: the database is busy (busy={busy}); the WAL was not truncated"
                ));
            }
            ExitCode::SUCCESS
        }
    }
}

/// Format a byte count as B/KB/MB/GB with no decimals, TB with one.
pub(crate) fn human_bytes(mut n: f64) -> String {
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 {
            return format!("{n:.0} {unit}");
        }
        n /= 1024.0;
    }
    format!("{n:.1} TB")
}
