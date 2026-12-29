//! `cairn build`, `import-scip`, `stats`, `checkpoint` and `update`.

use super::args::{BuildArgs, CheckpointArgs, ImportScipArgs, StatsArgs, UpdateArgs};
use super::init_config::default_workspace;
use super::shared::{
    command_error, conn_store_workspace, default_db, fmt_int, home_default_store, read_or_exit,
    same_store, usage_error,
};
use crate::cli_paths::db_arg;
use crate::cli_rows;
use crate::display;
use crate::link_update::{self, Event};
use crate::rail::{self, Rail};
use crate::store_paths;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// Re-render the skills of confirmed flows whose code changed; a skill write never
/// fails the command that triggered it.
pub(super) fn refresh_flow_skills(
    workspace: &Path,
    db: &str,
    knowledge: &Path,
    changed: Option<&[String]>,
) {
    if display::env_flag("CAIRN_READ_ONLY") {
        return;
    }
    let Ok(conn) = cairn_store::conn::open_read_only(Path::new(db)) else {
        return;
    };
    let bundle = cairn_query::tools_km::Bundle::new(knowledge);
    let sync = crate::agent_install::sync_flow_skills(workspace, &conn, &bundle, changed);
    for line in sync.lines() {
        println!("{line}");
    }
}

/// `f"{share:.0%}"`.
fn fmt_pct(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
}

/// Record the `build` run of a finished full build.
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
        eprintln!("Warning: could not register workspace {workspace}: {e}");
    }
}

/// The resolved line of a summary; `contains` edges stay out because they are exact by construction.
pub(super) fn resolved_share(exact: i64, ambiguous: i64, unresolved: i64) -> String {
    let exact_share = (100 * exact)
        .checked_div(exact + ambiguous + unresolved)
        .unwrap_or(0);
    format!(
        "edges resolved: {} exact ({exact_share}%)  ·  {} ambiguous  ·  {} unresolved",
        fmt_int(exact),
        fmt_int(ambiguous),
        fmt_int(unresolved)
    )
}

/// build handler: full rebuild into the store (staging swaps atomically).
pub(super) fn build(args: BuildArgs) -> ExitCode {
    if args.staging && args.repo.is_some() {
        return usage_error(
            "--staging cannot be combined with --repo: a staged single-repo \
             build swaps in a temp DB containing only that repo, silently \
             deleting every other repo's graph. Use `cairn build --repo X` \
             (updates the live DB in place) or `cairn build --staging` (full \
             rebuild including every repo).",
        );
    }
    let db = args.db.clone().unwrap_or_else(default_db);
    let workspace = default_workspace(args.workspace.as_deref());
    let started = Instant::now();
    let checkpoint = |path: &Path| {
        if let Ok(conn) = Connection::open(path) {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
    };
    let closure = |path: &Path| -> Result<i64, String> {
        Connection::open(path)
            .map_err(|e| e.to_string())
            .and_then(|mut conn| {
                cairn_build::closure::build_transitive_closure(&mut conn, 4)
                    .map(|outcome| outcome.rows as i64)
            })
            .map_err(|message| format!("closure build failed: {message}"))
    };
    let empty_refusal = format!(
        "no source files found under {workspace} — refusing to build an empty graph at {db}"
    );
    let mut staged_closure_rows: Option<i64> = None;

    let mut rail = Rail::new("Building graph");
    rail.start("Scanning files");
    let built = if args.staging {
        // Closure and checkpoint land in the staged store, under the lock, before the swap.
        cairn_build::builder::build_graph_with(&workspace, &db, None, None, |staged, summary| {
            if summary.files == 0 {
                return Err(empty_refusal.clone());
            }
            if args.with_closure {
                staged_closure_rows = Some(closure(staged)?);
            }
            checkpoint(staged);
            Ok(())
        })
    } else {
        cairn_build::builder::build_graph(&workspace, &db, args.repo.as_deref(), None)
    };
    match built {
        Err(message) => {
            rail.fail_close();
            command_error(&message)
        }
        Ok((summary, timings)) => {
            if args.repo.is_none() && summary.files == 0 {
                rail.fail_close();
                return command_error(&empty_refusal);
            }
            rail.tick(&format!("{} found", fmt_int(summary.files as i64)));
            rail.finish(&format!("{} found", fmt_int(summary.files as i64)));
            rail.start("Parsing code");
            rail.finish(&format!("{:.1}s", timings.parse_ms / 1000.0));
            rail.start("Resolving refs");
            rail.finish(&format!("{:.1}s", timings.resolve_ms / 1000.0));
            rail.start("Persisting graph");
            rail.finish(&format!("{:.1}s", timings.insert_ms / 1000.0));

            if args.with_closure {
                rail.start("Transitive closure");
                let rows = match staged_closure_rows {
                    Some(rows) => Ok(rows),
                    None => closure(Path::new(&db)),
                };
                match rows {
                    Ok(rows) => rail.finish(&format!("{} edges", fmt_int(rows))),
                    Err(message) => {
                        rail.fail_close();
                        return command_error(&message);
                    }
                }
            }
            if !args.staging {
                checkpoint(Path::new(&db));
            }

            let mut kv_pairs: Vec<(String, String)> = vec![
                ("repos".into(), summary.repos.to_string()),
                ("files".into(), fmt_int(summary.files as i64)),
                ("symbols".into(), fmt_int(summary.symbols as i64)),
                ("edges".into(), fmt_int(summary.edges as i64)),
                ("imports".into(), fmt_int(summary.imports as i64)),
            ];
            if summary.skipped > 0 {
                kv_pairs.push(("skipped".into(), fmt_int(summary.skipped as i64)));
            }
            if let Some(scip) = &summary.scip
                && (scip.edges > 0 || scip.stale_files > 0 || scip.join_anomalies > 0)
            {
                let mut scip_text = format!(
                    "{} edges ({} disagreements)",
                    fmt_int(scip.edges as i64),
                    fmt_int(scip.disagreements as i64)
                );
                if scip.stale_files > 0 {
                    scip_text.push_str(&format!(", {} stale", fmt_int(scip.stale_files as i64)));
                }
                kv_pairs.push(("scip".into(), scip_text));
            }
            let resolution = &summary.resolution;
            let mut subtitle = resolved_share(
                resolution.exact as i64,
                resolution.ambiguous as i64,
                resolution.unresolved as i64,
            );
            if args.staging {
                subtitle.push_str(&format!("  ·  atomic swap → {db}"));
            }
            rail.close("Done");
            rail::summary_panel(
                &format!("Built graph in {:.1}s", started.elapsed().as_secs_f64()),
                &kv_pairs
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect::<Vec<_>>(),
                Some(&subtitle),
            );
            if let Some(note) = summary.links.missing_links_note() {
                eprintln!("{note}");
            }
            if args.repo.is_none() {
                register_default_store(&workspace, &db);
            }
            record_full_build(&db, started, &summary, &timings);
            let knowledge = crate::cmds_knowledge::knowledge_default_for(args.db.as_deref());
            refresh_flow_skills(
                &store_paths::resolve_path(Path::new(&workspace)),
                &db,
                &knowledge,
                None,
            );
            update_links(&db, &knowledge);
            ExitCode::SUCCESS
        }
    }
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
            "no graph DB at {db_path} — run `cairn build` first"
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
            "graph DB at {db_path} holds no symbols — run `cairn build` first"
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
    println!(
        "scip: {} edges ({} disagreements, {} join anomalies) matched {}/{} documents{} from {}",
        record.edges,
        record.disagreements,
        record.join_anomalies,
        record.matched_documents,
        record.documents,
        skipped_note,
        args.scip_file
    );
    if let Some(note) = links.missing_links_note() {
        eprintln!("{note}");
    }
    ExitCode::SUCCESS
}

/// stats handler: aggregate graph statistics.
pub(super) fn stats(args: StatsArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let s = cli_rows::get_stats(&conn);
    display::kv("repos", &s.repos.to_string());
    display::kv("files", &fmt_int(s.files));
    display::kv("symbols", &fmt_int(s.symbols));
    display::kv(
        "edges",
        &format!(
            "{} ({} resolved)",
            fmt_int(s.edges),
            fmt_int(s.edges_resolved)
        ),
    );
    let resolution = s.resolution;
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
            fmt_pct(s.exact_share),
            fmt_pct(s.ambiguous_share)
        ),
    );
    let scip_edges = s
        .edge_sources
        .iter()
        .find(|(src, _)| src == "scip")
        .map(|(_, n)| *n)
        .unwrap_or(0);
    if scip_edges > 0 {
        let tree_sitter = s
            .edge_sources
            .iter()
            .find(|(src, _)| src == "tree_sitter")
            .map(|(_, n)| *n)
            .unwrap_or(0);
        display::kv(
            "edge sources",
            &format!(
                "{} tree-sitter / {} scip",
                fmt_int(tree_sitter),
                fmt_int(scip_edges)
            ),
        );
        if !s.exact_share_by_language.is_empty() {
            let shares = s
                .exact_share_by_language
                .iter()
                .map(|(lang, share)| format!("{lang} {}", fmt_pct(*share)))
                .collect::<Vec<_>>()
                .join("  ");
            display::kv("exact share", &shares);
        }
    }
    display::kv("imports", &fmt_int(s.imports));
    if s.skipped_total > 0 {
        display::kv(
            "skipped",
            &format!("{} (not indexed)", fmt_int(s.skipped_total)),
        );
    }
    if !s.by_repo.is_empty() {
        rail::print_table(
            "By repo",
            ["repo", "count"],
            &s.by_repo
                .iter()
                .map(|(repo, count)| [repo.clone(), count.to_string()])
                .collect::<Vec<_>>(),
        );
    }
    if !s.by_kind.is_empty() {
        rail::print_table(
            "By kind",
            ["kind", "count"],
            &s.by_kind
                .iter()
                .map(|(kind, count)| [kind.clone(), count.to_string()])
                .collect::<Vec<_>>(),
        );
    }
    if !s.skipped_by_reason.is_empty() {
        rail::print_table(
            "Skipped by reason",
            ["reason", "count"],
            &s.skipped_by_reason
                .iter()
                .map(|(reason, count)| [reason.clone(), count.to_string()])
                .collect::<Vec<_>>(),
        );
    }
    ExitCode::SUCCESS
}

/// checkpoint handler: WAL TRUNCATE with before/after sizes.
pub(super) fn checkpoint(args: CheckpointArgs) -> ExitCode {
    let path = db_arg(&args.db);
    if !Path::new(&path).exists() {
        return command_error(&format!("no graph DB at {path} — run `cairn build` first"));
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
            display::kv(
                "checkpoint",
                &format!("busy={busy} log_frames={log_frames} checkpointed={checkpointed}"),
            );
            display::kv(
                "wal size",
                &format!(
                    "{} -> {}",
                    human_bytes(before as f64),
                    human_bytes(after as f64)
                ),
            );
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

/// update handler: incremental reindex from git diff or a single file.
pub(super) fn update(args: UpdateArgs) -> ExitCode {
    let started = Instant::now();
    let db = db_arg(&args.db);
    // Canonical, the same resolution `--file` paths get.
    let workspace =
        store_paths::resolve_path(Path::new(&default_workspace(args.workspace.as_deref())));
    let workspace = workspace.to_string_lossy().into_owned();
    let knowledge = args.knowledge.clone().unwrap_or_else(|| {
        crate::cmds_knowledge::knowledge_default_for(args.db.as_deref())
            .to_string_lossy()
            .into_owned()
    });

    if let Some(file_path) = &args.file_path {
        let abs = store_paths::resolve_path(Path::new(file_path));
        if let Err(message) = cairn_build::scanner::discover_repo_records(&workspace) {
            display::error(&message);
            return ExitCode::FAILURE;
        }
        let repo = args
            .repo
            .clone()
            .or_else(|| cairn_build::scanner::infer_repo_for_path(&workspace, &abs));
        // Outside the workspace: no output, exit 0.
        let Some(repo) = repo else {
            return ExitCode::SUCCESS;
        };
        let repo_path = match cairn_build::scanner::resolve_repo_path(&workspace, &repo) {
            Ok(path) => path,
            Err(message) => {
                display::error(&message);
                return ExitCode::FAILURE;
            }
        };
        let Some(rel_path) = abs
            .strip_prefix(&repo_path)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
        else {
            display::error(&format!(
                "File {file_path} is not under repository path {}",
                repo_path.display()
            ));
            return ExitCode::FAILURE;
        };
        let (_lock, mut conn) = match cairn_store::swap::open_locked(Path::new(&db)) {
            Ok(opened) => opened,
            Err(e) => return command_error(&e),
        };
        let result = cairn_build::incremental::reindex_paths(
            &mut conn,
            &workspace,
            &[abs.to_string_lossy().into_owned()],
        );
        if !result.fatal.is_empty() {
            for err in &result.fatal {
                display::error(err);
            }
            return ExitCode::FAILURE;
        }
        if !result.skipped_excluded.is_empty() {
            display::warning(&format!("Skipped (excluded) {rel_path} in repo {repo}"));
        } else if result.reindexed == 0 && result.deleted > 0 {
            display::success(&format!("Removed {rel_path} from repo {repo}"));
        } else if result.reindexed + result.deleted == 0 {
            display::warning(&format!(
                "no reindexable change for {rel_path} in repo {repo}"
            ));
        } else {
            display::success(&format!("Reindexed {rel_path} in repo {repo}"));
        }
        if let Some(note) = result.links.missing_links_note() {
            eprintln!("{note}");
        }
        let code = if result.errors.is_empty() {
            ExitCode::SUCCESS
        } else {
            for err in &result.errors {
                display::error(err);
            }
            ExitCode::FAILURE
        };
        drop(conn);
        drop(_lock);
        let elapsed = started.elapsed();
        crate::cmds_lifecycle::record_build_run(
            &db,
            "incremental",
            std::time::SystemTime::now() - elapsed,
            elapsed.as_secs_f64(),
            crate::cmds_lifecycle::BuildRun {
                files: Some(result.reindexed as i64),
                skipped: result.skipped_excluded.len(),
                ..Default::default()
            },
        );
        refresh_flow_skills(
            Path::new(&workspace),
            &db,
            Path::new(&knowledge),
            Some(std::slice::from_ref(&rel_path)),
        );
        update_links(&db, Path::new(&knowledge));
        return code;
    }

    // An update over no repository is an error.
    let repos: Vec<String> = match &args.repo {
        Some(repo) => vec![repo.clone()],
        None => match cairn_build::scanner::discover_repo_records(&workspace) {
            Ok(records) => records.into_iter().map(|r| r.repo_id).collect(),
            Err(message) => return command_error(&message),
        },
    };
    if repos.is_empty() {
        return command_error(&format!("no repositories discovered under {workspace}"));
    }
    let repos = match &args.diff_ref {
        Some(diff_ref) => {
            let (resolved, unresolved) =
                match repos_resolving(&workspace, &repos, &diff_ref_endpoints(diff_ref)) {
                    Ok(split) => split,
                    Err(message) => return command_error(&message),
                };
            // The range names refs the user typed: report every repository it misses.
            for missed in &unresolved {
                let note = format!(
                    "--diff-ref endpoint '{}' does not resolve in {}",
                    missed.endpoint,
                    missed.repo_path.display()
                );
                if resolved.is_empty() {
                    display::error(&note);
                } else {
                    display::warning(&format!("skipping repo {}: {note}", missed.repo));
                }
            }
            if resolved.is_empty() {
                return command_error(&format!(
                    "--diff-ref '{diff_ref}' resolves in no repository under {workspace}"
                ));
            }
            resolved
        }
        None => repos,
    };

    let summary = match cairn_build::incremental::incremental_update_repos(
        &workspace,
        &db,
        &repos,
        args.diff_ref.as_deref(),
    ) {
        Ok(summary) => summary,
        Err(message) => return command_error(&message),
    };
    let deleted = summary.files_deleted;
    if !summary.errors.is_empty() {
        display::warning(&format!(
            "Updated: reindexed {} files ({} deleted) across {} repos with {} error(s)",
            summary.files_reindexed,
            deleted,
            summary.repos_scanned,
            summary.errors.len()
        ));
        for msg in summary.errors.iter().take(5) {
            display::warning(&format!("  {msg}"));
        }
        if summary.errors.len() > 5 {
            display::warning(&format!("  ... and {} more", summary.errors.len() - 5));
        }
    } else {
        let deleted_part = if deleted > 0 {
            format!(", {deleted} deleted")
        } else {
            String::new()
        };
        display::success(&format!(
            "Updated: reindexed {} files{deleted_part} across {} repos",
            summary.files_reindexed, summary.repos_scanned
        ));
    }
    if let Some(note) = summary.links.missing_links_note() {
        eprintln!("{note}");
    }
    let elapsed = started.elapsed();
    crate::cmds_lifecycle::record_build_run(
        &db,
        "incremental",
        std::time::SystemTime::now() - elapsed,
        elapsed.as_secs_f64(),
        crate::cmds_lifecycle::BuildRun {
            files: Some(summary.files_reindexed as i64),
            skipped: summary.skipped_excluded.len(),
            ..Default::default()
        },
    );

    refresh_flow_skills(Path::new(&workspace), &db, Path::new(&knowledge), None);

    // Memory decay: archive stale raw/tribal memories after the reindex.
    if !args.no_decay {
        decay_memories(&db, &knowledge);
    }
    // After the decay, which moves entries.
    update_links(&db, Path::new(&knowledge));

    if !summary.errors.is_empty() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn decay_memories(db: &str, knowledge: &str) {
    let bundle = cairn_query::tools_km::Bundle::new(knowledge);
    match cairn_store::schema::open_existing(Path::new(db)) {
        Ok(reap_conn) => match cairn_query::tools_km::decay(&bundle, 7, 90, Some(&reap_conn)) {
            Ok((expired_raw, archived_tribal)) => {
                if expired_raw > 0 || archived_tribal > 0 {
                    display::success(&format!(
                        "Memory decay: archived {expired_raw} stale raw memories, \
                             {archived_tribal} stale tribal memories"
                    ));
                }
            }
            Err(e) => display::warning(&format!("Memory decay failed (non-critical): {}", e.0)),
        },
        Err(e) => display::warning(&format!("Memory decay failed (non-critical): {e}")),
    }
}

fn update_links(db: &str, knowledge: &Path) {
    link_update::after(
        Event::CodeChanged,
        Path::new(db),
        knowledge,
        Path::new(&conn_store_workspace(db)),
    );
}

/// Endpoints of an `A..B` or `A...B` range, else the single ref.
fn diff_ref_endpoints(diff_ref: &str) -> Vec<&str> {
    let separator = if diff_ref.contains("...") {
        "..."
    } else {
        ".."
    };
    diff_ref
        .split(separator)
        .filter(|part| !part.is_empty())
        .collect()
}

/// A repository whose checkout lacks one endpoint of a `--diff-ref` range.
struct UnresolvedRange<'a> {
    repo: String,
    endpoint: &'a str,
    repo_path: PathBuf,
}

/// Split `repos` into those whose checkout resolves every endpoint and those
/// that miss one; a git launch failure is Err.
fn repos_resolving<'a>(
    workspace: &str,
    repos: &[String],
    endpoints: &[&'a str],
) -> Result<(Vec<String>, Vec<UnresolvedRange<'a>>), String> {
    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();
    for repo in repos {
        let Ok(repo_path) = cairn_build::scanner::resolve_repo_path(workspace, repo) else {
            continue;
        };
        let mut missed: Option<&'a str> = None;
        for endpoint in endpoints {
            let output = std::process::Command::new("git")
                .args(["rev-parse", "-q", "--verify", endpoint])
                .current_dir(&repo_path)
                .output()
                .map_err(|e| format!("git failed in {}: {e}", repo_path.display()))?;
            if !output.status.success() {
                missed = Some(endpoint);
                break;
            }
        }
        match missed {
            Some(endpoint) => unresolved.push(UnresolvedRange {
                repo: repo.clone(),
                endpoint,
                repo_path,
            }),
            None => resolved.push(repo.clone()),
        }
    }
    Ok((resolved, unresolved))
}
