//! Core command dispatch and CLI telemetry.

use super::args::{CoreCommand, DataflowCommand};
use super::ask_context_review::{ask, context, review};
use super::build_update::{build, checkpoint, import_scip, stats, update};
use super::dataflow_communities_viz::{communities, dataflow_build, dataflow_lookup, viz};
use super::graph_read::{
    callees, callers, deps, federated_search, find_def, impact, path, search, taint, tree,
};
use super::grep_map_rationale_blast::{blast, grep, map, rationale};
use super::init_config::{config, init};
use super::semantic_embed::{embed, semantic};
use super::shared::{CLI_NEGATIVE_ANSWER, CLI_RESP_CHARS, default_db, take_error};
use super::story::story;
use crate::cli_paths::db_arg;
use crate::display;
use crate::pack;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

/// Run a core command and record CLI telemetry for query subcommands.
pub fn run(command: CoreCommand) -> ExitCode {
    let metric = cli_metric_meta(&command);
    CLI_RESP_CHARS.store(0, std::sync::atomic::Ordering::Relaxed);
    CLI_NEGATIVE_ANSWER.store(false, std::sync::atomic::Ordering::Relaxed);
    let started = Instant::now();
    let code = dispatch_core(command);
    let error = take_error();
    let resp_chars = CLI_RESP_CHARS.swap(0, std::sync::atomic::Ordering::Relaxed);
    if let Some((db, tool_name, args_summary)) = metric {
        let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        let answered_no = CLI_NEGATIVE_ANSWER.load(std::sync::atomic::Ordering::Relaxed);
        let status = if code == ExitCode::SUCCESS || answered_no {
            "ok"
        } else {
            "error"
        };
        record_cli_metric(
            &db,
            tool_name,
            &args_summary,
            duration_ms,
            status,
            resp_chars,
            error.as_deref(),
        );
    }
    code
}

/// Dispatch a parsed core subcommand to its handler.
fn dispatch_core(command: CoreCommand) -> ExitCode {
    match command {
        CoreCommand::Init(args) => init(args),
        CoreCommand::Config(args) => config(args),
        CoreCommand::Build(args) => build(args),
        CoreCommand::ImportScip(args) => import_scip(args),
        CoreCommand::Stats(args) => stats(args),
        CoreCommand::Checkpoint(args) => checkpoint(args),
        CoreCommand::Update(args) => update(args),
        CoreCommand::Def(args) => find_def(args),
        CoreCommand::Callers(args) => callers(args),
        CoreCommand::Search(args) => search(args),
        CoreCommand::Callees(args) => callees(args),
        CoreCommand::Impact(args) => impact(args),
        CoreCommand::Deps(args) => deps(args),
        CoreCommand::FederatedSearch(args) => federated_search(args),
        CoreCommand::Tree(args) => tree(args),
        CoreCommand::Pack(args) => pack::run(args),
        CoreCommand::Path(args) => path(args),
        CoreCommand::Taint(args) => taint(args),
        CoreCommand::Semantic(args) => semantic(args),
        CoreCommand::Embed(args) => embed(args),
        CoreCommand::Grep(args) => grep(args),
        CoreCommand::Map(args) => map(args),
        CoreCommand::Blast(args) => blast(args),
        CoreCommand::Communities(args) => communities(args),
        CoreCommand::Dataflow { command } => match command {
            DataflowCommand::Build(args) => dataflow_build(args),
            DataflowCommand::Lookup(args) => dataflow_lookup(args),
        },
        CoreCommand::Rationale(args) => rationale(args),
        CoreCommand::Viz(args) => viz(args),
        CoreCommand::Ask(args) => ask(args),
        CoreCommand::Context(args) => context(args),
        CoreCommand::Story(args) => story(args),
        CoreCommand::Review(args) => review(args),
    }
}

/// Extract `(db_path, tool_name, args_summary)` for query subcommands.
fn cli_metric_meta(command: &CoreCommand) -> Option<(String, &'static str, String)> {
    let (db, tool, raw_args) = match command {
        CoreCommand::Def(a) => (db_arg(&a.db), "def", a.symbol.clone()),
        CoreCommand::Callers(a) => (db_arg(&a.db), "callers", a.symbol.clone()),
        CoreCommand::Search(a) => (db_arg(&a.db), "search", a.pattern.clone()),
        CoreCommand::Callees(a) => (db_arg(&a.db), "callees", a.symbol.clone()),
        CoreCommand::Impact(a) => (db_arg(&a.db), "impact", a.symbol.clone()),
        CoreCommand::Deps(a) => (db_arg(&a.db), "deps", a.repo.clone()),
        CoreCommand::FederatedSearch(a) => (default_db(), "federated-search", a.query.clone()),
        CoreCommand::Semantic(a) => (db_arg(&a.db), "semantic", a.query.clone()),
        CoreCommand::Grep(a) => (db_arg(&a.db), "grep", a.pattern.clone()),
        CoreCommand::Map(a) => (db_arg(&a.db), "map", String::new()),
        CoreCommand::Tree(a) => (db_arg(&a.db), "tree", a.repo.clone()),
        CoreCommand::Pack(a) => (db_arg(&a.db), "pack", a.task.clone().unwrap_or_default()),
        CoreCommand::Path(a) => (
            db_arg(&a.db),
            "path",
            format!("{} -> {}", a.from_pattern, a.to_pattern),
        ),
        CoreCommand::Taint(a) => (
            db_arg(&a.db),
            "taint",
            format!("{} -> {}", a.from_pattern, a.to_pattern),
        ),
        CoreCommand::Blast(a) => (db_arg(&a.db), "blast", a.base.clone().unwrap_or_default()),
        CoreCommand::Ask(a) => (db_arg(&a.db), "ask", a.question.clone()),
        CoreCommand::Context(a) => (default_db(), "context", a.file_path.clone()),
        CoreCommand::Story(a) => (
            db_arg(&a.db),
            "story",
            a.story
                .clone()
                .or_else(|| a.file.clone())
                .unwrap_or_default(),
        ),
        CoreCommand::Review(a) => (db_arg(&a.db), "review", a.base.clone().unwrap_or_default()),
        _ => return None,
    };
    let summary: String = raw_args.chars().take(200).collect();
    Some((db, tool, summary))
}

/// Record one best-effort `source='cli'` row in `tool_metrics` when telemetry is active.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_cli_metric(
    db: &str,
    tool_name: &str,
    args_summary: &str,
    duration_ms: f64,
    status: &str,
    resp_chars: usize,
    error_message: Option<&str>,
) {
    let telemetry_off = cairn_query::tools_search::telemetry_off();
    let read_only = display::env_flag("CAIRN_READ_ONLY");
    let db_path = Path::new(db);
    if telemetry_off || read_only || !db_path.is_file() {
        return;
    }
    let Ok(conn) = cairn_store::conn::open_writable(db_path) else {
        return;
    };
    let invoked_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let session_id = format!("cli-{}", std::process::id());
    let req_chars = args_summary.chars().count() as i64;
    let _ = conn.execute(
        "INSERT INTO tool_metrics \
         (tool_name, session_id, invoked_at, duration_ms, status, error_message, \
          req_chars, resp_chars, args_summary, source) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?9, ?6, ?7, ?8, 'cli')",
        rusqlite::params![
            tool_name,
            session_id,
            invoked_at,
            duration_ms,
            status,
            req_chars,
            resp_chars as i64,
            args_summary,
            error_message
        ],
    );
}
