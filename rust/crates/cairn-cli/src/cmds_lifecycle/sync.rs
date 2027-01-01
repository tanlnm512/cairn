//! `cairn sync` and build-run recording.

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::time::{Instant, SystemTime};

use cairn_build::incremental::{
    ReindexResult, detect_changed_result, incremental_update_repos, reindex_paths,
};
use cairn_build::scanner;
use cairn_query::graph::inferred::older_index_note;
use cairn_query::tools_km::{self, Bundle};
use cairn_store::swap::{BuildLock, open_locked};
use rusqlite::Connection;
use serde_json::Value;

use crate::agent_hooks::hook_child;
use crate::agent_install::refresh_flow_skills;
use crate::cli_paths::db_arg;
use crate::cmds_core::command_error;
use crate::display;
use crate::link_update::{self, Event};
use crate::store_paths;
use crate::ui::{self, Mark};

#[derive(clap::Args)]
pub struct SyncArgs {
    /// Specific repo to sync.
    #[arg(long = "repo")]
    pub repo: Option<String>,
    /// Specific file changed (for PostToolUse hooks); excludes --diff-ref, --no-decay and --knowledge.
    #[arg(
        long = "file",
        conflicts_with_all = ["diff_ref", "no_decay", "knowledge"]
    )]
    pub file_path: Option<String>,
    /// Git ref range A..B or A...B to scope changed-file detection to.
    #[arg(long = "diff-ref")]
    pub diff_ref: Option<String>,
    /// Workspace root.
    #[arg(long = "workspace")]
    pub workspace: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Knowledge bundle path (for memory decay, flow skills and entry links).
    #[arg(long = "knowledge")]
    pub knowledge: Option<String>,
    /// Skip the memory decay pass that follows the sync.
    #[arg(long = "no-decay")]
    pub no_decay: bool,
}

/// What one run works on.
struct Target {
    db: String,
    workspace: String,
    knowledge: PathBuf,
    started: Instant,
}

pub fn run_sync(args: SyncArgs) -> ExitCode {
    let started = Instant::now();
    let workspace = store_paths::resolve_workspace(args.workspace.as_deref().map(Path::new));
    let knowledge = args.knowledge.as_ref().map_or_else(
        || store_paths::knowledge_default_for(args.db.as_deref()),
        PathBuf::from,
    );
    let target = Target {
        db: db_arg(&args.db),
        workspace: workspace.to_string_lossy().into_owned(),
        knowledge,
        started,
    };
    let repo = args.repo.as_deref();
    match &args.file_path {
        Some(file) => sync_file(&target, file, repo),
        None => sync_repos(&target, repo, args.diff_ref.as_deref(), args.no_decay),
    }
}

fn sync_file(target: &Target, file: &str, repo: Option<&str>) -> ExitCode {
    let workspace = &target.workspace;
    if let Some(repo) = repo
        && !holds_git(workspace, repo)
        && let Err(message) = scanner::check_repo_known(workspace, repo)
    {
        return command_error(&message);
    }
    let named = repo;
    // The same resolution as the workspace, which the path is compared with.
    let abs = store_paths::resolve_path(Path::new(file));
    if let Err(message) = scanner::discover_repo_records(workspace) {
        file_failure(&message);
        return ExitCode::FAILURE;
    }
    // Outside the workspace: no output, exit 0.
    let Some(repo) = repo
        .map(str::to_string)
        .or_else(|| scanner::infer_repo_for_path(workspace, &abs))
    else {
        return ExitCode::SUCCESS;
    };
    let indexed_root = match scanner::resolve_repo_path(workspace, &repo) {
        Ok(path) => path,
        Err(message) => {
            file_failure(&message);
            return ExitCode::FAILURE;
        }
    };
    let repo_path = named
        .and_then(|name| submodule_root(workspace, name))
        .unwrap_or_else(|| indexed_root.clone());
    let below = |root: &Path| {
        abs.strip_prefix(root)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    };
    let Some(rel_path) = below(&repo_path) else {
        let subject = if hook_child() { "File " } else { "" };
        file_failure(&format!(
            "{subject}{file} is not under repository path {}",
            repo_path.display()
        ));
        return ExitCode::FAILURE;
    };
    let (lock, mut conn) = match open_locked(Path::new(&target.db)) {
        Ok(opened) => opened,
        Err(e) => return command_error(&e),
    };
    let result = reindex_paths(&mut conn, workspace, &[abs.to_string_lossy().into_owned()]);
    drop(conn);
    drop(lock);
    if !result.fatal.is_empty() {
        for err in &result.fatal {
            file_failure(err);
        }
        return ExitCode::FAILURE;
    }
    let shown = ui::whole(&rel_path);
    let repo = ui::whole(&repo);
    if !result.skipped_excluded.is_empty() {
        report(
            Mark::Warn,
            &format!("Skipped (excluded) {shown} in repo {repo}"),
        );
    } else if result.reindexed == 0 && result.deleted > 0 {
        report(Mark::Ok, &format!("Removed {shown} from repo {repo}"));
    } else if result.reindexed + result.deleted == 0 {
        report(
            Mark::Warn,
            &format!("no reindexable change for {shown} in repo {repo}"),
        );
    } else {
        report(Mark::Ok, &format!("Reindexed {shown} in repo {repo}"));
    }
    if let Some(note) = result.links.missing_links_note() {
        if hook_child() {
            eprintln!("{note}");
        } else {
            ui::missing_links_warning(note);
        }
    }
    for err in &result.errors {
        file_failure(err);
    }
    target.record_run(&result);
    // Flow steps name files as the index does, which can be from above `repo_path`.
    let indexed_path = below(&indexed_root).unwrap_or_else(|| rel_path.clone());
    target.refresh_flow_skills(Some(std::slice::from_ref(&indexed_path)));
    target.update_links();
    exit_code(&result)
}

/// The post_edit hook relays a failure as a marked line of standard output.
fn file_failure(message: &str) {
    if hook_child() {
        println!("✗ {message}");
    } else {
        ui::error(message);
    }
}

/// A finished reindex whose store is still locked.
struct Pass {
    result: ReindexResult,
    /// Whether there was anything to re-index.
    found: bool,
    closure_built: bool,
    conn: Connection,
    lock: BuildLock,
}

fn sync_repos(
    target: &Target,
    repo: Option<&str>,
    diff_ref: Option<&str>,
    no_decay: bool,
) -> ExitCode {
    let repos = match repos_in_scope(&target.workspace, repo, diff_ref.is_some()) {
        Ok(repos) => repos,
        Err(message) => return command_error(&message),
    };
    let pass = match diff_ref {
        Some(diff_ref) => reindex_range(target, &repos, diff_ref),
        None => reindex_drifted(target, repo),
    };
    let Pass {
        mut result,
        found,
        closure_built,
        mut conn,
        lock,
    } = match pass {
        Ok(pass) => pass,
        Err(message) => return command_error(&message),
    };
    if !result.fatal.is_empty() {
        drop(conn);
        drop(lock);
        for err in &result.fatal {
            ui::error(err);
        }
        return ExitCode::FAILURE;
    }
    // An absent closure stays absent (prestate rule), and the scip overlay keeps its own.
    if closure_built
        && result.reindexed + result.deleted > 0
        && let Err(e) = cairn_build::closure::build_transitive_closure(&mut conn, 4)
    {
        result.errors.push(format!("transitive_closure: {e}"));
    }
    let note = older_index_note(&conn);
    drop(conn);
    drop(lock);
    print_outcome(found, &result);
    if note.is_some() {
        ui::older_index_hint();
    }
    if let Some(note) = result.links.missing_links_note() {
        ui::missing_links_warning(note);
    }
    target.record_run(&result);
    target.refresh_flow_skills(None);
    if !no_decay {
        target.decay_memories();
    }
    // After the decay, which moves entries.
    target.update_links();
    exit_code(&result)
}

/// `hooks install` also names submodules and linked worktrees, which discovery does not list.
fn holds_git(workspace: &str, repo: &str) -> bool {
    let mut folder = PathBuf::from(workspace);
    for part in Path::new(repo).components() {
        // Anything but plain folder names could reach a repository outside the workspace.
        let Component::Normal(name) = part else {
            return false;
        };
        if !has_entry(&folder, name) {
            return false;
        }
        folder.push(name);
    }
    !repo.is_empty() && folder.join(".git").exists()
}

/// A lookup by path would also take another spelling on a case-insensitive filesystem.
fn has_entry(folder: &Path, name: &OsStr) -> bool {
    std::fs::read_dir(folder)
        .is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name() == name))
}

/// The folder of a repository that `resolve_repo_path` can answer with the workspace root.
fn submodule_root(workspace: &str, repo: &str) -> Option<PathBuf> {
    // A discovered repository keeps its name over a submodule folder spelled like it.
    let discovered = scanner::check_repo_known(workspace, repo).is_ok();
    (!discovered && holds_git(workspace, repo)).then(|| Path::new(workspace).join(repo))
}

/// The repositories a run without `--file` covers.
fn repos_in_scope(
    workspace: &str,
    repo: Option<&str>,
    by_range: bool,
) -> Result<Vec<String>, String> {
    if let Some(repo) = repo
        && holds_git(workspace, repo)
    {
        return Ok(vec![repo.to_string()]);
    }
    let records = scanner::discover_repo_records(workspace)?;
    if records.is_empty() {
        return Err(format!("no repositories discovered under {workspace}"));
    }
    let Some(repo) = repo else {
        return Ok(records.into_iter().map(|r| r.repo_id).collect());
    };
    // An installed git hook keeps the folder name of its install, so a range run on a workspace
    // that is one repository, renamed or a linked worktree, takes any name.
    if !(by_range && scanner::is_single_repo_workspace(workspace)) {
        scanner::check_repo_known(workspace, repo)?;
    }
    Ok(vec![repo.to_string()])
}

/// Re-index every file that differs from the index, in `repo` only when one is named.
fn reindex_drifted(target: &Target, repo: Option<&str>) -> Result<Pass, String> {
    let (lock, mut conn) = open_locked(Path::new(&target.db))?;
    let mut changed = detect_changed_result(&conn, &target.workspace)?;
    if let Some(repo) = repo {
        changed = within_repo(&target.workspace, repo, changed)?;
    }
    let closure_built = table_has_rows(&conn, "transitive_edges");
    let mut result = ReindexResult::default();
    if !changed.is_empty() {
        let timer = Instant::now();
        sync_progress_draw(0, changed.len(), 0.0);
        result = reindex_paths(&mut conn, &target.workspace, &changed);
        sync_progress_draw(changed.len(), changed.len(), timer.elapsed().as_secs_f64());
        println!();
    }
    Ok(Pass {
        result,
        found: !changed.is_empty(),
        closure_built,
        conn,
        lock,
    })
}

/// The paths of `paths` in `repo` and in no repository nested below it.
fn within_repo(workspace: &str, repo: &str, paths: Vec<String>) -> Result<Vec<String>, String> {
    let root = match submodule_root(workspace, repo) {
        Some(root) => root,
        None => scanner::resolve_repo_path(workspace, repo)?,
    };
    let nested: Vec<PathBuf> = scanner::discover_repo_records(workspace)?
        .into_iter()
        .map(|record| record.path)
        .filter(|path| *path != root && path.starts_with(&root))
        .collect();
    Ok(paths
        .into_iter()
        .filter(|path| {
            let path = Path::new(path);
            path.starts_with(&root) && !nested.iter().any(|inner| path.starts_with(inner))
        })
        .collect())
}

/// Re-index the files git names for `diff_ref`.
fn reindex_range(target: &Target, repos: &[String], diff_ref: &str) -> Result<Pass, String> {
    let repos = repos_in_range(&target.workspace, repos, diff_ref)?;
    let db = Path::new(&target.db);
    // Read ahead of the reindex, which takes the store lock itself.
    let closure_built = {
        let (_lock, conn) = open_locked(db)?;
        table_has_rows(&conn, "transitive_edges")
    };
    let timer = Instant::now();
    let summary = incremental_update_repos(&target.workspace, &target.db, &repos, Some(diff_ref))?;
    let files = summary.files_reindexed + summary.files_deleted;
    if files > 0 {
        sync_progress_draw(files, files, timer.elapsed().as_secs_f64());
        println!();
    }
    let found = files > 0 || !summary.errors.is_empty() || !summary.skipped_excluded.is_empty();
    let result = ReindexResult {
        reindexed: summary.files_reindexed,
        deleted: summary.files_deleted,
        errors: summary.errors,
        fatal: summary.fatal,
        skipped_excluded: summary.skipped_excluded,
        links: summary.links,
    };
    let (lock, conn) = open_locked(db)?;
    Ok(Pass {
        result,
        found,
        closure_built,
        conn,
        lock,
    })
}

/// The repositories that resolve every end of `diff_ref`; each one that lacks an end is named.
fn repos_in_range(
    workspace: &str,
    repos: &[String],
    diff_ref: &str,
) -> Result<Vec<String>, String> {
    let (resolved, unresolved) = repos_resolving(workspace, repos, &diff_ref_endpoints(diff_ref))?;
    for missed in &unresolved {
        let note = format!(
            "--diff-ref '{}' does not resolve in {}",
            missed.endpoint,
            ui::whole(missed.repo_path.display())
        );
        if resolved.is_empty() {
            ui::error(&note);
        } else {
            ui::warning(&format!(
                "skipping repo {}: {note}",
                ui::whole(&missed.repo)
            ));
        }
    }
    if resolved.is_empty() {
        return Err(format!(
            "--diff-ref '{diff_ref}' resolves in no repository under {workspace}"
        ));
    }
    Ok(resolved)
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
        let Ok(repo_path) = scanner::resolve_repo_path(workspace, repo) else {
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

fn report(mark: Mark, text: &str) {
    for line in ui::status(mark, text, display::layout_width()) {
        println!("{line}");
    }
}

fn print_outcome(found: bool, result: &ReindexResult) {
    if !found {
        report(Mark::Ok, "No changes detected. Graph is up to date.");
    } else if result.errors.is_empty() {
        report(
            Mark::Ok,
            &format!(
                "Synced: {} reindexed, {} deleted",
                result.reindexed, result.deleted
            ),
        );
    } else {
        let errors = result.errors.len();
        report(
            Mark::Warn,
            &format!(
                "Synced with {errors} {}: {} reindexed, {} deleted",
                ui::plural(errors, "error", "errors"),
                result.reindexed,
                result.deleted
            ),
        );
        for error in result.errors.iter().take(5) {
            println!("  {error}");
        }
        if errors > 5 {
            println!("  ... and {} more", errors - 5);
        }
    }
}

fn exit_code(result: &ReindexResult) -> ExitCode {
    if result.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

impl Target {
    /// Record a run that re-indexed or deleted something.
    fn record_run(&self, result: &ReindexResult) {
        if result.reindexed + result.deleted == 0 {
            return;
        }
        let elapsed = self.started.elapsed();
        record_build_run(
            &self.db,
            "sync",
            SystemTime::now() - elapsed,
            elapsed.as_secs_f64(),
            BuildRun {
                files: Some(result.reindexed as i64),
                parse_errors: Some(result.errors.len() as i64),
                skipped: result.skipped_excluded.len(),
                ..Default::default()
            },
        );
    }

    fn refresh_flow_skills(&self, changed: Option<&[String]>) {
        refresh_flow_skills(
            Path::new(&self.workspace),
            &self.db,
            &self.knowledge,
            changed,
        );
    }

    fn decay_memories(&self) {
        let bundle = Bundle::new(&self.knowledge);
        let failed = |e: &str| ui::warning(&format!("Memory decay failed: {e}"));
        match cairn_store::schema::open_existing(Path::new(&self.db)) {
            Ok(reap_conn) => match tools_km::decay(&bundle, 7, 90, Some(&reap_conn)) {
                Ok((expired_raw, archived_tribal)) => {
                    if expired_raw > 0 || archived_tribal > 0 {
                        report(
                            Mark::Ok,
                            &format!(
                                "Memory decay: archived {expired_raw} stale raw {}, \
                                 {archived_tribal} stale tribal {}",
                                ui::plural(expired_raw, "memory", "memories"),
                                ui::plural(archived_tribal, "memory", "memories")
                            ),
                        );
                    }
                }
                Err(e) => failed(&e.0),
            },
            Err(e) => failed(&e.to_string()),
        }
    }

    fn update_links(&self) {
        link_update::after(
            Event::CodeChanged,
            Path::new(&self.db),
            &self.knowledge,
            Path::new(&store_paths::conn_store_workspace(&self.db)),
        );
    }
}

fn sync_progress_draw(completed: usize, total: usize, elapsed_s: f64) {
    let files = ui::plural(total, "file", "files");
    plain_progress_draw(
        &format!("Syncing {total} {files}"),
        completed,
        total,
        elapsed_s,
        files,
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
