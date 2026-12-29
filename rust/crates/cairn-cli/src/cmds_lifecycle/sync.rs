//! Workspace sync and build-run recording.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use cairn_query::graph::inferred::older_index_note;
use rusqlite::Connection;
use serde_json::Value;

use crate::cli_paths::db_arg;
use crate::display;
use crate::link_update::{self, Event};
use crate::store_paths;

pub struct SyncArgs {
    pub workspace: Option<String>,
    pub db: Option<String>,
}

pub fn run_sync(args: SyncArgs) -> ExitCode {
    let started = std::time::SystemTime::now();
    let total_timer = Instant::now();
    let db = db_arg(&args.db);
    let workspace = args.workspace.clone().unwrap_or_else(|| {
        store_paths::resolve_workspace(None)
            .to_string_lossy()
            .into_owned()
    });
    let (lock, mut conn) = match cairn_store::swap::open_locked(Path::new(&db)) {
        Ok(opened) => opened,
        Err(e) => return crate::cmds_core::command_error(&e),
    };
    let changed = match cairn_build::incremental::detect_changed_result(&conn, &workspace) {
        Ok(changed) => changed,
        Err(e) => return crate::cmds_core::command_error(&e),
    };
    if changed.is_empty() {
        display::success("No changes detected. Graph is up to date.");
        if let Some(note) = older_index_note(&conn) {
            eprintln!("{note}");
        }
        drop(conn);
        drop(lock);
        update_links(&args, &db);
        return ExitCode::SUCCESS;
    }
    let closure_built = table_has_rows(&conn, "transitive_edges");
    let progress_timer = Instant::now();
    let description = format!("Syncing {} files", changed.len());
    plain_progress_draw(&description, 0, changed.len(), 0.0, "files");
    let result = cairn_build::incremental::reindex_paths(&mut conn, &workspace, &changed);
    plain_progress_draw(
        &description,
        changed.len(),
        changed.len(),
        progress_timer.elapsed().as_secs_f64(),
        "files",
    );
    println!();
    if !result.fatal.is_empty() {
        drop(conn);
        drop(lock);
        for err in &result.fatal {
            display::error(err);
        }
        return ExitCode::FAILURE;
    }
    let mut errors = result.errors.clone();
    if result.reindexed > 0 || result.deleted > 0 {
        // An absent closure stays absent (prestate rule); the dataflow and
        // scip-overlay legs keep their prestate.
        if closure_built
            && let Err(e) = cairn_build::closure::build_transitive_closure(&mut conn, 4)
        {
            errors.push(format!("transitive_closure: {e}"));
        }
    }
    let note = older_index_note(&conn);
    drop(conn);
    drop(lock);
    if errors.is_empty() {
        display::success(&format!(
            "Synced: {} reindexed, {} deleted",
            result.reindexed, result.deleted
        ));
    } else {
        display::warning(&format!(
            "Synced with {} error(s): {} reindexed, {} deleted",
            errors.len(),
            result.reindexed,
            result.deleted
        ));
        for error in errors.iter().take(5) {
            display::dim(&format!("  {error}"));
        }
        if errors.len() > 5 {
            display::dim(&format!("  ... and {} more", errors.len() - 5));
        }
    }
    if let Some(note) = note {
        eprintln!("{note}");
    }
    if let Some(note) = result.links.missing_links_note() {
        eprintln!("{note}");
    }
    record_build_run(
        &db,
        "sync",
        started,
        total_timer.elapsed().as_secs_f64(),
        BuildRun {
            files: Some(result.reindexed as i64),
            parse_errors: Some(errors.len() as i64),
            skipped: result.skipped_excluded.len(),
            ..Default::default()
        },
    );
    update_links(&args, &db);
    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn update_links(args: &SyncArgs, db: &str) {
    link_update::after(
        Event::CodeChanged,
        Path::new(db),
        &crate::store_paths::knowledge_default_for(args.db.as_deref()),
        Path::new(&store_paths::conn_store_workspace(db)),
    );
}

/// One non-TTY `_PlainTextProgress` draw: determinate when `total` > 0,
/// count-only otherwise; callers emit the trailing newline on stop.
pub fn plain_progress_draw(
    description: &str,
    completed: usize,
    total: usize,
    elapsed_s: f64,
    unit: &str,
) {
    let pct = (100 * completed).checked_div(total);
    if let Some(pct) = pct {
        let filled = 20 * completed / total;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(20 - filled));
        print!(
            "\r{description}  [{bar}] {}/{} {unit}  {pct}%  {elapsed_s:.0}s",
            crate::cmds_core::fmt_int(completed as i64),
            crate::cmds_core::fmt_int(total as i64)
        );
    } else {
        print!(
            "\r{description}  {} {unit}  {elapsed_s:.0}s",
            crate::cmds_core::fmt_int(completed as i64)
        );
    }
    let _ = std::io::stdout().flush();
}

fn table_has_rows(conn: &Connection, table: &str) -> bool {
    conn.query_row(&format!("SELECT 1 FROM {table} LIMIT 1"), [], |_| Ok(()))
        .is_ok()
}

fn telemetry_off() -> bool {
    cairn_query::tools_search::telemetry_off()
}

/// Columns one build_runs row carries; `None` is stored as NULL.
#[derive(Default)]
pub struct BuildRun {
    pub phase_timings: Option<Value>,
    pub repos: Option<i64>,
    pub files: Option<i64>,
    pub symbols: Option<i64>,
    pub edges: Option<i64>,
    /// `(exact, ambiguous, unresolved)` edge counts.
    pub resolution: Option<(i64, i64, i64)>,
    pub parse_errors: Option<i64>,
    pub skipped: usize,
}

/// Record one build_runs row; each command fills the columns its kind carries.
pub fn record_build_run(
    db: &str,
    kind: &str,
    started: std::time::SystemTime,
    duration_s: f64,
    run: BuildRun,
) {
    if telemetry_off() || display::env_flag("CAIRN_READ_ONLY") {
        return;
    }
    let Ok(conn) = cairn_store::schema::open_existing(Path::new(db)) else {
        return;
    };
    let epoch = started
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() as i64, d.subsec_micros()))
        .unwrap_or((0, 0));
    let started_at = cairn_build::timefmt::iso_from_epoch(epoch.0, epoch.1);
    let workers: Option<i64> = std::env::var("CAIRN_WORKERS")
        .ok()
        .and_then(|raw| raw.parse::<i64>().ok())
        .map(|n| n.clamp(1, 256));
    let (exact, ambiguous, unresolved) = run
        .resolution
        .map_or((None, None, None), |r| (Some(r.0), Some(r.1), Some(r.2)));
    let _ = conn.execute(
        "INSERT INTO build_runs (kind, started_at, duration_s, phase_timings, repos, files, \
         symbols, edges, resolution_exact, resolution_ambiguous, resolution_unresolved, \
         parse_errors, skipped, workers, session_id) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        rusqlite::params![
            kind,
            started_at,
            duration_s,
            run.phase_timings.map(|v| v.to_string()),
            run.repos,
            run.files,
            run.symbols,
            run.edges,
            exact,
            ambiguous,
            unresolved,
            run.parse_errors,
            run.skipped as i64,
            workers,
            "unknown",
        ],
    );
}
