//! `cairn index`: step-by-step full index with final link counts.

use std::collections::HashSet;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use cairn_build::builder::{
    BuildStep, BuildSummary, ScipReport, StageTimings, StepEvent, build_graph_observed,
};
use cairn_build::config::load_config;
use cairn_build::links::LinkCounts;
use cairn_store::conn::open_read_only;
use cairn_store::swap::staging_path;

use super::args::IndexArgs;
use super::build_update::{
    record_full_build, refresh_flow_skills, register_default_store, resolved_share,
};
use super::init_config::default_workspace;
use super::shared::{command_error, conn_store_workspace, default_db, fmt_int};
use crate::cli_rows::{GraphStats, get_stats};
use crate::link_update::{self, Event};
use crate::rail::{self, Rail};
use crate::store_paths;

const CENSUS_STEP: &str = "census";

/// A finished index run; `stored` is read from the new store after its last link was written.
struct Indexed {
    summary: BuildSummary,
    timings: StageTimings,
    stored: GraphStats,
    links: LinkCounts,
}

/// index handler: full rebuild that shows each step and the links the new store holds.
pub(super) fn index(args: IndexArgs) -> ExitCode {
    let started = Instant::now();
    let db = args.db.clone().unwrap_or_else(default_db);
    let root = store_paths::resolve_path(Path::new(&default_workspace(args.workspace.as_deref())));
    let workspace = root.to_string_lossy().into_owned();

    let mut rail = Rail::new("Indexing workspace");
    rail.step("Workspace", Some(&workspace));
    let indexed = match run_steps(&workspace, &db, &mut rail) {
        Ok(indexed) => indexed,
        Err(message) => {
            rail.fail_close();
            return command_error(&message);
        }
    };
    rail.close("Done");
    print_summary(&indexed, started);
    if let Some(note) = indexed.links.missing_links_note() {
        eprintln!("{note}");
    }

    register_default_store(&workspace, &db);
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

fn run_steps(workspace: &str, db: &str, rail: &mut Rail) -> Result<Indexed, String> {
    // Open before the first event, so a refusal ahead of the scan also shows a failed step.
    rail.start(step_label(CENSUS_STEP));
    // The SCIP step only logs an invalid workspace file and goes on without it.
    load_config(Path::new(workspace))?;

    let staged = staging_path(Path::new(db));
    let mut links = LinkCounts::default();
    let mut stored = GraphStats::default();
    let (summary, timings) = build_graph_observed(
        workspace,
        db,
        None,
        None,
        &mut |event| {
            match event {
                StepEvent::Started(CENSUS_STEP) => {}
                StepEvent::Started(step) => rail.start(step_label(step)),
                StepEvent::Finished(BuildStep::Census { files: 0, .. }, _) => {
                    return Err(format!("no source files found under {workspace}"));
                }
                StepEvent::Finished(step, ms) => {
                    if let BuildStep::Link(counts) = &step {
                        links = *counts;
                    }
                    let time = format!("{:.1}s", ms / 1000.0);
                    let shown = match step_result(&step, &staged)? {
                        Some(result) => format!("{result}, {time}"),
                        None => time,
                    };
                    rail.finish(&shown);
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
    Ok(Indexed {
        summary,
        timings,
        stored,
        links,
    })
}

fn step_label(step: &str) -> &str {
    match step {
        CENSUS_STEP => "Census",
        "parse" => "Parsing code",
        "resolve" => "Resolving names",
        "scip" => "SCIP links",
        "link" => "Linking routes and implementations",
        "save" => "Saving index",
        other => other,
    }
}

/// What a finished step found; None for a step that only takes time.
fn step_result(step: &BuildStep, staged: &Path) -> Result<Option<String>, String> {
    Ok(match step {
        BuildStep::Census { files, by_language } => {
            let languages: Vec<String> = by_language
                .iter()
                .map(|(language, files)| format!("{} {language}", fmt_int(*files as i64)))
                .collect();
            Some(format!(
                "{} ({})",
                counted(*files, "file"),
                languages.join(", ")
            ))
        }
        BuildStep::Parse { files, errors: 0 } => Some(counted(*files, "file")),
        BuildStep::Parse { files, errors } => Some(format!(
            "{}, {} not parsed",
            counted(*files, "file"),
            fmt_int(*errors as i64)
        )),
        BuildStep::Scip(None) => Some("none configured".to_string()),
        BuildStep::Scip(Some(report)) => Some(scip_result(report, &unused_scip_reasons(staged)?)),
        BuildStep::Link(links) => Some(format!(
            "{}, {}",
            counted(links.routes, "route"),
            counted(links.inferred, "inferred link")
        )),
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
fn unused_scip_reasons(staged: &Path) -> Result<Vec<&'static str>, String> {
    let recorded = open_read_only(staged)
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
        summary,
        stored,
        links,
        ..
    } = indexed;
    let mut rows = vec![
        ("repos", fmt_int(stored.repos)),
        ("files", fmt_int(stored.files)),
        ("symbols", fmt_int(stored.symbols)),
        ("edges", fmt_int(stored.edges)),
        ("imports", fmt_int(stored.imports)),
    ];
    if summary.skipped > 0 {
        rows.push(("skipped", fmt_int(summary.skipped as i64)));
    }
    if summary.parse_errors > 0 {
        rows.push(("not parsed", fmt_int(summary.parse_errors as i64)));
    }
    rows.push(("routes", fmt_int(links.routes as i64)));
    rows.push((
        "inferred",
        format!("{}, not counted as exact", counted(links.inferred, "link")),
    ));
    let resolution = stored.resolution;
    rail::wrapped_summary_panel(
        &format!("Indexed in {:.1}s", started.elapsed().as_secs_f64()),
        &rows,
        &resolved_share(
            resolution.exact,
            resolution.ambiguous,
            resolution.unresolved,
        ),
    );
}

fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {noun}{plural}", fmt_int(count as i64))
}
