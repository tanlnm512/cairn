//! `cairn index`: step-by-step index of the workspace or of one repository, with the store's counts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use cairn_build::builder::{
    BuildStep, BuildSummary, ScipReport, StageTimings, StepEvent, build_graph_observed,
};
use cairn_build::config::load_config;
use cairn_build::links::LinkCounts;
use cairn_store::conn::open_read_only;
use cairn_store::swap::staging_path;
use rusqlite::Connection;

use super::args::IndexArgs;
use super::build_update::{print_lines, record_full_build, register_default_store, resolved_share};
use super::init_config::default_workspace;
use super::shared::{command_error, conn_store_workspace, default_db, fmt_int};
use crate::agent_install::refresh_flow_skills;
use crate::cli_rows::{GraphStats, get_stats};
use crate::display;
use crate::link_update::{self, Event};
use crate::store_paths;
use crate::ui::{self, Mark};

const CENSUS_STEP: &str = "census";
/// The longest step label, so that rows printed one at a time line up.
const STEP_LABEL_WIDTH: usize = "Resolve names".len();

/// A finished index run; all but `summary` and `timings` count the whole store after its last link
/// was written.
struct Indexed {
    summary: BuildSummary,
    timings: StageTimings,
    stored: GraphStats,
    links: LinkCounts,
    skipped: usize,
    not_parsed: usize,
}

/// index handler: rebuild that shows each step and the links the store then holds.
pub(super) fn index(args: IndexArgs) -> ExitCode {
    let started = Instant::now();
    let db = args.db.clone().unwrap_or_else(default_db);
    let root = store_paths::resolve_path(Path::new(&default_workspace(args.workspace.as_deref())));
    let workspace = root.to_string_lossy().into_owned();

    print_lines(vec![ui::heading(&format!("Indexing {workspace}"))]);
    let mut running = Some(CENSUS_STEP);
    let indexed = match run_steps(&workspace, &db, &args, &mut running) {
        Ok(indexed) => indexed,
        Err(message) => {
            if let Some(step) = running {
                let failed = format!("{} failed", step_label(step));
                print_lines(ui::status(Mark::Fail, &failed, display::layout_width()));
            }
            return command_error(&message);
        }
    };
    print_summary(&indexed, started);
    if let Some(note) = indexed.links.missing_links_note() {
        ui::missing_links_warning(note);
    }

    if args.repo.is_none() {
        register_default_store(&workspace, &db);
    }
    record_full_build(&db, started, &indexed.summary, &indexed.timings);
    let knowledge = crate::cmds_knowledge::knowledge_default_for(args.db.as_deref());
    refresh_flow_skills(&root, &db, &knowledge, None);
    link_update::after(
        Event::CodeChanged,
        Path::new(&db),
        &knowledge,
        Path::new(&conn_store_workspace(&db)),
    );
    ExitCode::SUCCESS
}

fn run_steps(
    workspace: &str,
    db: &str,
    args: &IndexArgs,
    running: &mut Option<&'static str>,
) -> Result<Indexed, String> {
    let repo = args.repo.as_deref();
    // The SCIP step only logs an invalid workspace file and goes on without it.
    load_config(Path::new(workspace))?;

    // A one-repository build writes the live store.
    let written = match repo {
        Some(_) => PathBuf::from(db),
        None => staging_path(Path::new(db)),
    };
    let mut links = LinkCounts::default();
    let mut stored = GraphStats::default();
    let (summary, timings) = build_graph_observed(
        workspace,
        db,
        repo,
        None,
        args.with_closure,
        &mut |event| {
            match event {
                StepEvent::Started(step) => *running = Some(step),
                StepEvent::Finished(BuildStep::Census { files: 0, .. }, _) if repo.is_none() => {
                    return Err(format!("no source files found under {workspace}"));
                }
                StepEvent::Finished(step, ms) => {
                    if let BuildStep::Link(counts) = &step {
                        links = *counts;
                    }
                    let time = format!("{:.1}s", ms / 1000.0);
                    let shown = match step_result(&step, &written)? {
                        Some(result) => format!("{result}, {time}"),
                        None => time,
                    };
                    if let Some(step) = running.take() {
                        print_lines(ui::row(
                            step_label(step),
                            &shown,
                            STEP_LABEL_WIDTH,
                            2,
                            display::layout_width(),
                        ));
                    }
                }
            }
            Ok(())
        },
        |staged, _| {
            let conn = open_read_only(staged).map_err(|e| e.to_string())?;
            stored = get_stats(&conn);
            Ok(())
        },
    )?;
    let mut indexed = Indexed {
        skipped: summary.skipped,
        not_parsed: summary.parse_errors,
        summary,
        timings,
        stored,
        links,
    };
    if repo.is_some() {
        count_whole_store(Path::new(db), &mut indexed)?;
        checkpoint(Path::new(db));
    }
    Ok(indexed)
}

/// Replace what a one-repository build reports with the counts of the whole store.
fn count_whole_store(db: &Path, indexed: &mut Indexed) -> Result<(), String> {
    let conn = open_read_only(db).map_err(|e| e.to_string())?;
    let count = |sql: &str| {
        conn.query_row(sql, [], |row| row.get::<_, i64>(0))
            .map(|rows| rows as usize)
            .map_err(|e| e.to_string())
    };
    indexed.stored = get_stats(&conn);
    // SCIP rows name unused indexes, not skipped source files.
    indexed.skipped = count("SELECT COUNT(*) FROM skipped_files WHERE reason NOT GLOB 'scip_*'")?;
    indexed.not_parsed = count("SELECT COUNT(*) FROM parse_errors")?;
    // A repository without source files ends before the link step; an older index has no link tables.
    indexed.links.routes = count("SELECT COUNT(*) FROM routes").unwrap_or(0);
    indexed.links.inferred = count("SELECT COUNT(*) FROM inferred_links").unwrap_or(0);
    Ok(())
}

fn checkpoint(db: &Path) {
    if let Ok(conn) = Connection::open(db) {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
}

fn step_label(step: &str) -> &str {
    match step {
        CENSUS_STEP => "Census",
        "parse" => "Parse",
        "resolve" => "Resolve names",
        "scip" => "SCIP links",
        "link" => "Link routes",
        "closure" => "Closure",
        "save" => "Save index",
        other => other,
    }
}

/// What a finished step found; None for a step that only takes time.
fn step_result(step: &BuildStep, store: &Path) -> Result<Option<String>, String> {
    Ok(match step {
        BuildStep::Census { files, by_language } => {
            let languages: Vec<String> = by_language
                .iter()
                .map(|(language, files)| format!("{} {language}", fmt_int(*files as i64)))
                .collect();
            let total = counted(*files, "file");
            Some(if languages.is_empty() {
                total
            } else {
                format!("{total} ({})", languages.join(", "))
            })
        }
        BuildStep::Parse { files, errors: 0 } => Some(counted(*files, "file")),
        BuildStep::Parse { files, errors } => Some(format!(
            "{}, {} not parsed",
            counted(*files, "file"),
            fmt_int(*errors as i64)
        )),
        BuildStep::Scip(None) => Some("none configured".to_string()),
        BuildStep::Scip(Some(report)) => Some(scip_result(report, &unused_scip_reasons(store)?)),
        BuildStep::Link(links) => Some(format!(
            "{}, {}",
            counted(links.routes, "route"),
            counted(links.inferred, "inferred link")
        )),
        BuildStep::Closure { rows } => Some(counted(*rows as usize, "edge")),
        BuildStep::Resolve | BuildStep::Save => None,
    })
}

fn scip_result(report: &ScipReport, unused: &[&str]) -> String {
    let reasons = unused.join(", ");
    if report.edges == 0 && !unused.is_empty() {
        return format!("not used: {reasons}, name matches kept");
    }
    let mut parts = vec![counted(report.edges, "link")];
    if report.stale_files > 0 {
        parts.push(format!(
            "{} out of date",
            counted(report.stale_files, "file")
        ));
    }
    if report.join_anomalies > 0 {
        parts.push(format!(
            "{} not matching the index",
            counted(report.join_anomalies, "file")
        ));
    }
    if !unused.is_empty() {
        parts.push(format!("not every index used: {reasons}"));
    }
    parts.join(", ")
}

/// Why configured SCIP indexes were left out, from the rows the SCIP step recorded.
fn unused_scip_reasons(store: &Path) -> Result<Vec<&'static str>, String> {
    let recorded = open_read_only(store)
        .and_then(|conn| {
            conn.prepare(
                "SELECT DISTINCT reason FROM skipped_files
                 WHERE reason GLOB 'scip_*' AND reason != 'scip_join_anomaly' ORDER BY reason",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| e.to_string())?;
    let mut reasons: Vec<&str> = recorded.iter().map(|reason| scip_reason(reason)).collect();
    let mut named = HashSet::new();
    reasons.retain(|reason| named.insert(*reason));
    Ok(reasons)
}

fn scip_reason(recorded: &str) -> &'static str {
    match recorded {
        "scip_commands_not_allowed" => "index file missing and CAIRN_SCIP_COMMANDS not set",
        "scip_gen_failed" | "scip_gen_nonzero_exit" | "scip_gen_os_error" => {
            "index file missing and its indexer failed"
        }
        "scip_gen_timeout" => "index file missing and its indexer timed out",
        "scip_import_failed" | "scip_parse_error" => "index file not readable",
        "scip_index_too_large" => "index file too large",
        _ => "index file missing",
    }
}

fn print_summary(indexed: &Indexed, started: Instant) {
    let Indexed {
        stored,
        links,
        skipped,
        not_parsed,
        ..
    } = indexed;
    let mut rows = vec![
        ("repos", fmt_int(stored.repos)),
        ("symbols", fmt_int(stored.symbols)),
        ("edges", fmt_int(stored.edges)),
        ("imports", fmt_int(stored.imports)),
    ];
    if *skipped > 0 {
        rows.push(("skipped", fmt_int(*skipped as i64)));
    }
    if *not_parsed > 0 {
        rows.push(("not parsed", fmt_int(*not_parsed as i64)));
    }
    rows.push(("routes", fmt_int(links.routes as i64)));
    rows.push((
        "inferred",
        format!("{}, not counted as exact", counted(links.inferred, "link")),
    ));
    let resolution = stored.resolution;
    rows.push((
        "resolved",
        resolved_share(
            resolution.exact,
            resolution.ambiguous,
            resolution.unresolved,
        ),
    ));
    let width = display::layout_width();
    let done = format!(
        "Indexed {} in {:.1}s",
        counted(stored.files as usize, "file"),
        started.elapsed().as_secs_f64()
    );
    print_lines(ui::status(Mark::Ok, &done, width));
    print_lines(ui::rows(&rows, 2, width));
}

fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {noun}{plural}", fmt_int(count as i64))
}
