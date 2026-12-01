//! Lifecycle/ops commands (system status/sync/metrics/report, upgrade,
//! uninstall, version).

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use cairn_query::textfmt::title_bool;
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::agent_install;
use crate::cli_paths::db_arg;
use crate::cli_rows;
use crate::cmds_doctor;
use crate::display;
use crate::json_compat;
use crate::store_paths;

// --- version -----------------------------------------------------------------

pub fn run_version() -> ExitCode {
    println!("cairn {}", env!("CARGO_PKG_VERSION"));
    ExitCode::SUCCESS
}

// --- upgrade -----------------------------------------------------------------

const UPGRADE_REPO_URL: &str = "https://github.com/tanlnm512/cairn";
const INSTALLER_SCRIPT_URL: &str =
    "https://raw.githubusercontent.com/tanlnm512/cairn/main/scripts/install.sh";
const WHEEL_PACKAGE: &str = "cairn-intel";
const INSTALL_MANIFEST: &str = ".cairn-install.json";

pub struct UpgradeArgs {
    pub check: bool,
}

/// Upgrade channel inferred from the installed files around the running binary.
enum InstallChannel {
    Installer {
        mode: String,
        pinned: bool,
        install_dir: String,
    },
    UvTool,
    Pipx,
    Pip(PathBuf),
    Cargo,
    Unknown,
}

impl InstallChannel {
    fn name(&self) -> &'static str {
        match self {
            InstallChannel::Installer { .. } => "installer",
            InstallChannel::UvTool => "uv",
            InstallChannel::Pipx => "pipx",
            InstallChannel::Pip(_) => "pip",
            InstallChannel::Cargo => "cargo",
            InstallChannel::Unknown => "unknown",
        }
    }
}

pub fn run_upgrade(args: UpgradeArgs) -> ExitCode {
    let current = env!("CARGO_PKG_VERSION");
    let Some(latest) = latest_release() else {
        if args.check {
            display::info(&format!(
                "cairn {current} (could not reach GitHub Releases)"
            ));
        } else {
            display::warning("Cannot check for upgrades (GitHub Releases unreachable).");
        }
        return ExitCode::FAILURE;
    };
    if args.check {
        display::info(&format!("cairn {current} (latest: {latest})"));
        return ExitCode::SUCCESS;
    }
    if is_up_to_date(current, &latest) {
        display::success(&format!("cairn {current} (already up to date)"));
        return ExitCode::SUCCESS;
    }
    if !is_plain_version(&latest) {
        display::warning(&format!(
            "GitHub returned an unexpected version string ({latest}); refusing to upgrade"
        ));
        return ExitCode::FAILURE;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(_) => return upgrade_manual_hint(),
    };
    let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
    let channel = detect_channel_at(&resolved, &cargo_home());
    upgrade_for_channel(current, &latest, &resolved, &channel)
}

/// Dispatch an upgrade for `channel`, printing manual instructions when unknown.
fn upgrade_for_channel(
    current: &str,
    latest: &str,
    resolved: &Path,
    channel: &InstallChannel,
) -> ExitCode {
    if matches!(channel, InstallChannel::Unknown) {
        return upgrade_manual_hint();
    }
    if let InstallChannel::Installer { mode, pinned, .. } = channel {
        if mode == "source" {
            display::info(
                "installed from a local checkout; upgrade there: ./scripts/install.sh --source",
            );
            return ExitCode::FAILURE;
        }
        if *pinned {
            display::info(&format!(
                "the installer pinned this install with --version; move it with \
                 scripts/install.sh --version {latest}"
            ));
            return ExitCode::FAILURE;
        }
    }
    display::info(&format!(
        "Upgrading cairn {current} -> {latest} via {} ({})",
        channel.name(),
        resolved.display()
    ));
    if !run_channel_upgrade(channel, latest) {
        return ExitCode::FAILURE;
    }
    display::success(&format!("Upgraded cairn -> {latest}"));
    daemon_restart_hint();
    ExitCode::SUCCESS
}

/// Classify the install channel from the installed files around EXE.
fn detect_channel_at(exe: &Path, cargo_home: &Path) -> InstallChannel {
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    if let Some(dir) = exe.parent()
        && let Ok(body) = std::fs::read_to_string(dir.join(INSTALL_MANIFEST))
        && let Ok(manifest) = serde_json::from_str::<Value>(&body)
    {
        return InstallChannel::Installer {
            mode: manifest["mode"].as_str().unwrap_or("release").into(),
            pinned: manifest["pinned"].as_bool().unwrap_or(false),
            install_dir: manifest["install_dir"].as_str().unwrap_or_default().into(),
        };
    }
    if let Some(venv) = exe
        .ancestors()
        .skip(1)
        .find(|p| p.join("pyvenv.cfg").is_file())
    {
        if venv.join("uv-receipt.json").is_file() {
            return InstallChannel::UvTool;
        }
        if venv.join("pipx_metadata.json").is_file() {
            return InstallChannel::Pipx;
        }
        return InstallChannel::Pip(venv_python(venv));
    }
    let cargo_bin = cargo_home.join("bin");
    let cargo_bin = std::fs::canonicalize(&cargo_bin).unwrap_or(cargo_bin);
    if exe.parent() == Some(cargo_bin.as_path()) && cargo_has_cairn_cli(cargo_home) {
        return InstallChannel::Cargo;
    }
    InstallChannel::Unknown
}

/// The interpreter owning a venv install: one beside the venv bin dir, else PATH python3.
fn venv_python(venv: &Path) -> PathBuf {
    let (bin, names): (&str, &[&str]) = if cfg!(windows) {
        ("Scripts", &["python.exe", "python3.exe"])
    } else {
        ("bin", &["python3", "python"])
    };
    names
        .iter()
        .map(|name| venv.join(bin).join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from("python3"))
}

/// Cargo root for this install: $CARGO_HOME, else ~/.cargo.
fn cargo_home() -> PathBuf {
    if let Ok(home) = std::env::var("CARGO_HOME") {
        return PathBuf::from(home);
    }
    std::env::var("HOME")
        .map(|home| PathBuf::from(home).join(".cargo"))
        .unwrap_or_else(|_| PathBuf::from(".cargo"))
}

/// Whether the cargo install record lists cairn-cli.
fn cargo_has_cairn_cli(cargo_home: &Path) -> bool {
    [".crates.toml", ".crates2.json"].iter().any(|name| {
        std::fs::read_to_string(cargo_home.join(name))
            .map(|body| body.contains("cairn-cli"))
            .unwrap_or(false)
    })
}

/// Whether `cargo binstall` is installed (upgrades from release binaries instead of source).
fn cargo_binstall_available() -> bool {
    // binstall's --version takes a version requirement; -V reports its own.
    Command::new("cargo")
        .args(["binstall", "-V"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Run the channel's upgrade command; returns whether it succeeded.
fn run_channel_upgrade(channel: &InstallChannel, latest: &str) -> bool {
    let argv: Vec<String> = match channel {
        InstallChannel::Installer { install_dir, .. } => {
            return upgrade_via_installer(latest, install_dir);
        }
        InstallChannel::UvTool => vec![
            "uv".into(),
            "tool".into(),
            "upgrade".into(),
            WHEEL_PACKAGE.into(),
        ],
        InstallChannel::Pipx => vec!["pipx".into(), "upgrade".into(), WHEEL_PACKAGE.into()],
        InstallChannel::Pip(python) => vec![
            python.to_string_lossy().into_owned(),
            "-m".into(),
            "pip".into(),
            "install".into(),
            "--upgrade".into(),
            WHEEL_PACKAGE.into(),
        ],
        InstallChannel::Cargo => {
            if cargo_binstall_available() {
                vec![
                    "cargo".into(),
                    "binstall".into(),
                    "--git".into(),
                    UPGRADE_REPO_URL.into(),
                    "cairn-cli".into(),
                    "--force".into(),
                    "--no-confirm".into(),
                    "--version".into(),
                    latest.into(),
                ]
            } else {
                vec![
                    "cargo".into(),
                    "install".into(),
                    "--git".into(),
                    UPGRADE_REPO_URL.into(),
                    "cairn-cli".into(),
                    "--version".into(),
                    latest.into(),
                    "--locked".into(),
                    "--force".into(),
                ]
            }
        }
        InstallChannel::Unknown => return false,
    };
    exec_upgrade(argv)
}

/// Re-run the standalone installer to LATEST into the recorded dir and clear pin state.
fn upgrade_via_installer(latest: &str, install_dir: &str) -> bool {
    let Ok(workdir) = create_unique_temp_dir("cairn-upgrade") else {
        display::warning("cannot create a temp directory for the installer script");
        return false;
    };
    let script = workdir.join("install.sh");
    let ok = if !fetch_file(INSTALLER_SCRIPT_URL, &script) {
        display::warning(&format!(
            "failed to download installer script from {INSTALLER_SCRIPT_URL}"
        ));
        false
    } else {
        let ran = Command::new("sh")
            .arg(&script)
            .args(["--version", latest, "--install-dir", install_dir])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ran
            && !install_dir.is_empty()
            && let Err(e) = unpin_install_manifest(Path::new(install_dir))
        {
            display::warning(&format!(
                "upgraded binary, but could not clear pinned flag in install manifest: {e}"
            ));
        }
        ran
    };
    let _ = std::fs::remove_dir_all(&workdir);
    ok
}

/// Create a fresh temp directory exclusively using a unique name.
fn create_unique_temp_dir(prefix: &str) -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for attempt in 0..32u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let candidate = base.join(format!("{prefix}-{pid}-{nanos}-{attempt}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique temporary directory",
    ))
}

/// Set `pinned: false` in the installer manifest so future upgrades remain allowed.
fn unpin_install_manifest(install_dir: &Path) -> std::io::Result<()> {
    let manifest_path = install_dir.join(INSTALL_MANIFEST);
    let body = std::fs::read_to_string(&manifest_path)?;
    let mut manifest: Value = serde_json::from_str(&body).map_err(std::io::Error::other)?;
    if let Some(obj) = manifest.as_object_mut() {
        obj.insert("pinned".to_string(), Value::Bool(false));
    }
    atomic_write_file(&manifest_path, &(json_compat::dumps(&manifest) + "\n"))
}

/// Write `content` to `path` via a sibling temp file, fsync, and rename.
fn atomic_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = parent.join(format!(".{name}.{}.{nanos}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Download a URL via curl, falling back to wget; the binary ships no TLS stack.
fn fetch_file(url: &str, out: &Path) -> bool {
    let out = out.to_string_lossy().into_owned();
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", url, "-o", &out]);
    if cmd.status().map(|status| status.success()).unwrap_or(false) {
        return true;
    }
    Command::new("wget")
        .args(["-qO", &out, url])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Run the upgrade argv with streamed output, surfacing failures.
fn exec_upgrade(argv: Vec<String>) -> bool {
    display::dim(&format!("Running: {}", argv.join(" ")));
    match Command::new(&argv[0]).args(&argv[1..]).status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            let code = status
                .code()
                .map(|c| format!("exit {c}"))
                .unwrap_or_else(|| "terminated by signal".to_string());
            display::warning(&format!("{} failed ({code})", argv[0]));
            false
        }
        Err(e) => {
            display::warning(&format!("failed to run {}: {e}", argv[0]));
            false
        }
    }
}

/// Latest released version from the GitHub Releases API; the probe rides curl.
fn latest_release() -> Option<String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "5",
            "-H",
            "Accept: application/vnd.github+json",
            "https://api.github.com/repos/tanlnm512/cairn/releases/latest",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let body: Value = serde_json::from_slice(&output.stdout).ok()?;
    let tag = body["tag_name"].as_str()?.trim().trim_start_matches('v');
    (!tag.is_empty()).then(|| tag.to_string())
}

/// Whether a version string is plain dotted digits (guards argv into package managers).
fn is_plain_version(version: &str) -> bool {
    !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn is_up_to_date(current: &str, latest: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split('.')
            .map(|part| part.split(['-', '+']).next().unwrap_or(""))
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (mut current, mut latest) = (parse(current), parse(latest));
    let width = current.len().max(latest.len());
    current.resize(width, 0);
    latest.resize(width, 0);
    current >= latest
}

/// True when any managed daemon process is live (launchd PID or verified pidfile process).
fn daemon_is_live() -> bool {
    cairn_daemon::lifecycle::any_managed_daemon_live()
}

/// Hint when the shared daemon still serves the pre-upgrade binary.
fn daemon_restart_hint() {
    if daemon_is_live() {
        display::info("daemon is still running the old binary; restart it: cairn serve restart");
    }
}

/// Per-channel manual upgrade commands shown when the install channel is unknown.
fn upgrade_manual_hint_lines() -> Vec<String> {
    vec![
        "Cannot detect how this cairn was installed; upgrade manually with one of:".to_string(),
        format!(
            "  uv tool upgrade {WHEEL_PACKAGE} | pipx upgrade {WHEEL_PACKAGE} | \
             pip install --upgrade {WHEEL_PACKAGE}"
        ),
        format!("  curl -LsSf {INSTALLER_SCRIPT_URL} | sh"),
        format!(
            "  cargo binstall --git {UPGRADE_REPO_URL} cairn-cli | \
             cargo install --git {UPGRADE_REPO_URL} cairn-cli"
        ),
    ]
}

/// No recognized install channel; print the manual per-channel upgrade commands.
fn upgrade_manual_hint() -> ExitCode {
    let lines = upgrade_manual_hint_lines();
    display::warning(&lines[0]);
    for line in &lines[1..] {
        display::dim(line);
    }
    ExitCode::FAILURE
}

// --- status ------------------------------------------------------------------

pub struct StatusArgs {
    pub db: Option<String>,
    pub knowledge: Option<String>,
}

/// Open an existing cairn store read-only without creating or migrating it.
fn open_readonly_store(db: &str) -> Result<Connection, String> {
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

// --- sync --------------------------------------------------------------------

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
        return ExitCode::SUCCESS;
    }
    let closure_built = table_has_rows(&conn, "transitive_edges");
    let progress_timer = Instant::now();
    let description = format!("Syncing {} files", changed.len());
    plain_progress_draw(&description, 0, changed.len(), 0.0, "files");
    let result = cairn_build::incremental::reindex_with_embeddings(&mut conn, &workspace, &changed);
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
    if result.symbols_awaiting_embed > 0 {
        display::warning(&format!(
            "{} symbol(s) awaiting embed — run `cairn embed`",
            result.symbols_awaiting_embed
        ));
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
    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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

// --- metrics -----------------------------------------------------------------

pub struct MetricsArgs {
    pub db: Option<String>,
    pub tool: Option<String>,
    pub as_json: bool,
    pub builds: bool,
    pub quality: bool,
    pub contention: bool,
    pub tasks: bool,
    pub tokens: bool,
}

pub fn run_metrics(args: MetricsArgs) -> ExitCode {
    if !(args.builds || args.quality || args.contention || args.tasks || args.tokens) {
        return metrics_default(&args);
    }
    if args.tool.is_some() && (args.builds || args.quality || args.contention || args.tasks) {
        return crate::cmds_core::usage_error(
            "--tool can only be used with the default tool table or --tokens.",
        );
    }
    let db = db_arg(&args.db);
    let conn = match open_readonly_store(&db) {
        Ok(conn) => conn,
        Err(msg) => return crate::cmds_core::command_error(&msg),
    };
    let mut sections: Vec<(&str, Value)> = Vec::new();
    if args.builds {
        sections.push((
            "builds",
            Value::Array(
                gather_builds(&conn)
                    .into_iter()
                    .map(Value::Object)
                    .collect(),
            ),
        ));
    }
    if args.quality {
        sections.push(("quality", gather_quality(&conn)));
    }
    if args.contention {
        sections.push((
            "contention",
            Value::Array(
                gather_contention(&conn)
                    .into_iter()
                    .map(Value::Object)
                    .collect(),
            ),
        ));
    }
    if args.tasks {
        sections.push(("tasks", gather_tasks(&conn)));
    }
    if args.tokens {
        let mut data = crate::dashboard::data::get_tool_tokens(&conn, None);
        if let Some(filter) = args.tool.as_deref()
            && let Some(entries) = data.get_mut("entries").and_then(Value::as_array_mut)
        {
            entries.retain(|row| row.get("tool_name").and_then(Value::as_str) == Some(filter));
        }
        sections.push(("tokens", data));
    }
    if args.as_json {
        if sections.len() == 1 {
            println!("{}", json_compat::dumps(&sections[0].1));
        } else {
            let mut obj = Map::new();
            for (key, value) in &sections {
                obj.insert((*key).into(), value.clone());
            }
            println!("{}", json_compat::dumps(&Value::Object(obj)));
        }
        return ExitCode::SUCCESS;
    }
    for (i, (kind, value)) in sections.iter().enumerate() {
        if i > 0 {
            println!();
        }
        match *kind {
            "builds" => render_builds(value.as_array().map(Vec::as_slice).unwrap_or(&[])),
            "quality" => render_quality(value),
            "tasks" => render_tasks(value),
            "tokens" => render_tokens(value),
            _ => render_contention(value.as_array().map(Vec::as_slice).unwrap_or(&[])),
        }
    }
    ExitCode::SUCCESS
}

fn metrics_default(args: &MetricsArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match open_readonly_store(&db) {
        Ok(conn) => conn,
        Err(msg) => return crate::cmds_core::command_error(&msg),
    };
    let mut sql = String::from(
        "SELECT tool_name, COUNT(*) AS calls, AVG(duration_ms) AS avg_ms, \
         SUM(CASE WHEN status='error' THEN 1 ELSE 0 END) AS errors \
         FROM tool_metrics ",
    );
    if args.tool.is_some() {
        sql.push_str("WHERE tool_name = ? ");
    }
    sql.push_str("GROUP BY tool_name ORDER BY calls DESC");
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(e) => {
            if e.to_string().contains("no such table") {
                if args.as_json {
                    println!("[]");
                } else {
                    display::info("No tool metrics recorded yet.");
                }
                return ExitCode::SUCCESS;
            }
            return crate::cmds_core::command_error(&format!("cannot read tool metrics: {e}"));
        }
    };
    type MetricRow = (String, i64, Option<f64>, i64);
    let rows_res: rusqlite::Result<Vec<MetricRow>> = match &args.tool {
        Some(tool) => stmt
            .query_map([tool.as_str()], metric_row)
            .and_then(|rows| rows.collect()),
        None => stmt
            .query_map([], metric_row)
            .and_then(|rows| rows.collect()),
    };
    let rows = match rows_res {
        Ok(rows) => rows,
        Err(e) => {
            return crate::cmds_core::command_error(&format!("cannot read tool metrics: {e}"));
        }
    };
    if args.as_json {
        let items: Vec<Value> = rows
            .iter()
            .map(|(tool_name, calls, avg_ms, errors)| {
                json!({
                    "tool_name": tool_name,
                    "calls": calls,
                    "avg_ms": avg_ms.map(Value::from).unwrap_or(Value::Null),
                    "errors": errors,
                })
            })
            .collect();
        println!("{}", json_compat::dumps(&Value::Array(items)));
        return ExitCode::SUCCESS;
    }
    if rows.is_empty() {
        display::info("No tool metrics recorded yet.");
        return ExitCode::SUCCESS;
    }
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|(tool_name, calls, avg_ms, errors)| {
            let err_pct = if *calls > 0 {
                *errors as f64 / *calls as f64 * 100.0
            } else {
                0.0
            };
            vec![
                tool_name.clone(),
                crate::cmds_core::fmt_int(*calls),
                format!("{:.1}", avg_ms.unwrap_or(0.0)),
                crate::cmds_core::fmt_int(*errors),
                format!("{err_pct:.1}%"),
            ]
        })
        .collect();
    print_table(
        None,
        &["tool", "calls", "avg ms", "errors", "err %"],
        &table_rows,
    );
    let mut tokens_data = crate::dashboard::data::get_tool_tokens(&conn, None);
    if let Some(filter) = args.tool.as_deref()
        && let Some(entries) = tokens_data.get_mut("entries").and_then(Value::as_array_mut)
    {
        entries.retain(|row| row.get("tool_name").and_then(Value::as_str) == Some(filter));
    }
    if let Some(table) = format_tokens_table(&tokens_data) {
        println!();
        println!("{table}");
    }
    let quality = gather_quality(&conn);
    let has_quality = ["semantic_total", "empty_results", "truncations"]
        .iter()
        .any(|k| quality.get(*k).and_then(Value::as_i64).unwrap_or(0) > 0);
    if has_quality && args.tool.is_none() {
        println!();
        render_quality(&quality);
    }
    ExitCode::SUCCESS
}

fn metric_row(row: &rusqlite::Row) -> rusqlite::Result<(String, i64, Option<f64>, i64)> {
    Ok((
        row.get::<_, String>(0)?,
        row.get::<_, i64>(1)?,
        row.get::<_, Option<f64>>(2)?,
        row.get::<_, i64>(3)?,
    ))
}

const BUILDS_LIMIT: i64 = 20;

fn gather_builds(conn: &Connection) -> Vec<Map<String, Value>> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT kind, started_at, duration_s, repos, files, symbols, edges, \
         resolution_exact, resolution_ambiguous, resolution_unresolved, \
         parse_errors, skipped, workers \
         FROM build_runs ORDER BY started_at DESC LIMIT ?",
    ) else {
        return Vec::new();
    };
    let columns = [
        "kind",
        "started_at",
        "duration_s",
        "repos",
        "files",
        "symbols",
        "edges",
        "resolution_exact",
        "resolution_ambiguous",
        "resolution_unresolved",
        "parse_errors",
        "skipped",
        "workers",
    ];
    stmt.query_map([BUILDS_LIMIT], |row| {
        let mut obj = Map::new();
        for (idx, key) in columns.into_iter().enumerate() {
            obj.insert(key.into(), value_of(row, idx)?);
        }
        Ok(obj)
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

fn count_events(conn: &Connection, name: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM events WHERE name = ?",
        [name],
        |row| row.get::<_, i64>(0),
    )
    .unwrap_or(0)
}

/// Distinct-value counts of `attr_key` across `name` events, first-seen order.
fn attr_counts(conn: &Connection, name: &str, attr_key: &str) -> Map<String, Value> {
    let mut counts = Map::new();
    let Ok(mut stmt) = conn.prepare("SELECT attrs FROM events WHERE name = ?") else {
        return counts;
    };
    let Ok(rows) = stmt.query_map([name], |row| row.get::<_, Option<String>>(0)) else {
        return counts;
    };
    for attrs in rows.flatten().flatten() {
        let Some(value) = attr_value(&attrs, attr_key) else {
            continue;
        };
        let entry = counts.get(&value).and_then(Value::as_i64).unwrap_or(0) + 1;
        counts.insert(value, json!(entry));
    }
    counts
}

fn attr_value(raw: &str, key: &str) -> Option<String> {
    let attrs: Value = serde_json::from_str(raw).ok()?;
    let value = attrs.get(key)?;
    if value.is_null() {
        return None;
    }
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(title_bool(*b).into()),
        _ => None,
    }
}

pub(crate) fn gather_quality(conn: &Connection) -> Value {
    let empty_by_kind = attr_counts(conn, "empty_result", "query_kind");
    let empty_semantic = empty_by_kind
        .get("semantic_search")
        .and_then(Value::as_i64)
        .unwrap_or(0) as f64;
    let semantic_total = count_events(conn, "semantic_backend") as f64;
    json!({
        "empty_results": count_events(conn, "empty_result"),
        "empty_by_kind": Value::Object(empty_by_kind),
        "semantic_total": semantic_total as i64,
        "empty_result_rate": if semantic_total > 0.0 {
            json!(empty_semantic / semantic_total)
        } else {
            Value::Null
        },
        "truncations": count_events(conn, "truncate_result"),
        "truncations_by_tool": Value::Object(attr_counts(conn, "truncate_result", "tool")),
        "backend_mix": Value::Object(attr_counts(conn, "semantic_backend", "backend")),
    })
}

fn gather_contention(conn: &Connection) -> Vec<Map<String, Value>> {
    let Ok(mut stmt) = conn.prepare("SELECT ts, attrs FROM events WHERE name = ? ORDER BY ts ASC")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(["lock_contention"], |row| {
        Ok((value_of(row, 0)?, row.get::<_, Option<String>>(1)?))
    }) else {
        return Vec::new();
    };
    let mut sites: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (ts, attrs) in rows.flatten() {
        let site = attrs
            .as_deref()
            .and_then(|raw| attr_value(raw, "site"))
            .unwrap_or_else(|| "<unknown>".into());
        let entry = sites.entry(site.clone()).or_insert_with(|| {
            let mut obj = Map::new();
            obj.insert("site".into(), json!(site));
            obj.insert("count".into(), json!(0));
            obj
        });
        entry.insert(
            "count".into(),
            json!(entry["count"].as_i64().unwrap_or(0) + 1),
        );
        entry.insert("last_ts".into(), ts);
    }
    let mut out: Vec<Map<String, Value>> = sites.into_values().collect();
    out.sort_by(|a, b| {
        let count = b["count"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&a["count"].as_i64().unwrap_or(0));
        count.then_with(|| {
            a["site"]
                .as_str()
                .unwrap_or("")
                .cmp(b["site"].as_str().unwrap_or(""))
        })
    });
    out
}

fn gather_tasks(conn: &Connection) -> Value {
    json!({
        "total": count_events(conn, "task_lifecycle"),
        "by_event": Value::Object(attr_counts(conn, "task_lifecycle", "event")),
        "by_kind": Value::Object(attr_counts(conn, "task_lifecycle", "task_kind")),
    })
}

fn fmt_ts(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::Number(n) => n
            .as_f64()
            .map(epoch_to_display)
            .unwrap_or_else(|| n.to_string()),
        Value::String(s) => match cmds_doctor::parse_ts(s) {
            Some(epoch) => epoch_to_display(epoch),
            None => s.clone(),
        },
        other => other.to_string(),
    }
}

/// `datetime.utcfromtimestamp`-shaped "%Y-%m-%d %H:%M:%S".
fn epoch_to_display(epoch: f64) -> String {
    let secs = epoch.floor() as i64;
    let days = secs.div_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    let rem = secs.rem_euclid(86400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-to-civil.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn fmt_dur(value: &Value) -> String {
    value
        .as_f64()
        .map(|v| format!("{v:.1}s"))
        .unwrap_or("—".into())
}

fn fmt_int_opt(value: &Value) -> String {
    value
        .as_i64()
        .map(crate::cmds_core::fmt_int)
        .unwrap_or("—".into())
}

fn fmt_resolution(row: &Value) -> String {
    let obj = row.as_object();
    let parts: Vec<Value> = [
        "resolution_exact",
        "resolution_ambiguous",
        "resolution_unresolved",
    ]
    .iter()
    .map(|key| {
        obj.and_then(|o| o.get(*key))
            .cloned()
            .unwrap_or(Value::Null)
    })
    .collect();
    if parts.iter().all(Value::is_null) {
        return "—".into();
    }
    parts.iter().map(fmt_int_opt).collect::<Vec<_>>().join("/")
}

fn render_builds(rows: &[Value]) {
    if rows.is_empty() {
        display::info("No build runs recorded yet.");
        return;
    }
    let get = |row: &Map<String, Value>, key: &str| row.get(key).cloned().unwrap_or(Value::Null);
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            vec![
                get(row, "kind").as_str().unwrap_or("None").into(),
                fmt_ts(&get(row, "started_at")),
                fmt_dur(&get(row, "duration_s")),
                fmt_int_opt(&get(row, "repos")),
                fmt_int_opt(&get(row, "files")),
                fmt_int_opt(&get(row, "symbols")),
                fmt_int_opt(&get(row, "edges")),
                fmt_resolution(&Value::Object(row.clone())),
                fmt_int_opt(&get(row, "parse_errors")),
                fmt_int_opt(&get(row, "skipped")),
            ]
        })
        .collect();
    print_table(
        Some("Build runs"),
        &[
            "kind",
            "started",
            "dur",
            "repos",
            "files",
            "symbols",
            "edges",
            "resolution",
            "errs",
            "skip",
        ],
        &table_rows,
    );
}

fn sorted_counts(counts: &Map<String, Value>) -> String {
    let mut ordered: Vec<(&String, &Value)> = counts.iter().collect();
    ordered.sort_by(|a, b| {
        b.1.as_i64()
            .unwrap_or(0)
            .cmp(&a.1.as_i64().unwrap_or(0))
            .then_with(|| a.0.cmp(b.0))
    });
    ordered
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.as_i64().unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_quality(data: &Value) {
    let zero = |key: &str| data.get(key).and_then(Value::as_i64).unwrap_or(0);
    if zero("semantic_total") == 0 && zero("empty_results") == 0 && zero("truncations") == 0 {
        display::info("No quality events recorded yet.");
        return;
    }
    let rate = data.get("empty_result_rate").and_then(Value::as_f64);
    let rate_str = match rate {
        Some(rate) => format!("{:.1}%", rate * 100.0),
        None => "n/a".into(),
    };
    println!("Quality signals");
    let by_kind = data.get("empty_by_kind").and_then(Value::as_object);
    let empty_semantic = by_kind
        .and_then(|m| m.get("semantic_search"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    display::kv(
        "empty results (semantic)",
        &format!("{empty_semantic} / {} ({rate_str})", zero("semantic_total")),
    );
    if let Some(by_kind) = by_kind
        && !by_kind.is_empty()
    {
        display::kv("empty by kind", &sorted_counts(by_kind));
    }
    display::kv("truncations", &format!("{}", zero("truncations")));
    let mix = data.get("backend_mix").and_then(Value::as_object);
    match mix {
        Some(mix) if !mix.is_empty() => {
            let total: i64 = mix.values().filter_map(Value::as_i64).sum();
            display::kv(
                "backend mix",
                &format!("{total} calls — {}", sorted_counts(mix)),
            );
        }
        _ => display::kv("backend mix", "no semantic calls recorded"),
    }
}

fn render_contention(rows: &[Value]) {
    if rows.is_empty() {
        display::info("No lock-contention events recorded.");
        return;
    }
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            vec![
                row.get("site").and_then(Value::as_str).unwrap_or("").into(),
                crate::cmds_core::fmt_int(row.get("count").and_then(Value::as_i64).unwrap_or(0)),
                fmt_ts(row.get("last_ts").unwrap_or(&Value::Null)),
            ]
        })
        .collect();
    print_table(
        Some("Lock contention by site"),
        &["site", "count", "last seen"],
        &table_rows,
    );
}

fn render_tasks(data: &Value) {
    let total = data.get("total").and_then(Value::as_i64).unwrap_or(0);
    if total == 0 {
        display::info("No task-lifecycle events recorded yet.");
        return;
    }
    println!("Task queue lifecycle");
    display::kv("events (total)", &crate::cmds_core::fmt_int(total));
    for (label, key) in [("by event", "by_event"), ("by kind", "by_kind")] {
        match data.get(key).and_then(Value::as_object) {
            Some(counts) if !counts.is_empty() => {
                display::kv(label, &sorted_counts(counts));
            }
            _ => display::kv(label, "none recorded"),
        }
    }
}

/// Render estimated token usage by tool as a formatted table.
fn render_tokens(data: &Value) {
    match format_tokens_table(data) {
        Some(table) => println!("{table}"),
        None => display::info("No token usage recorded yet."),
    }
}

/// Format the token-usage payload as a printable table, or `None` when empty.
fn format_tokens_table(data: &Value) -> Option<String> {
    let entries = data.get("entries").and_then(Value::as_array)?;
    if entries.is_empty() {
        return None;
    }
    let mode = data
        .get("token_mode")
        .and_then(Value::as_str)
        .unwrap_or("heuristic");
    let title = format!("Token usage ({mode})");
    let rows: Vec<Vec<String>> = entries
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            let get = |k: &str| row.get(k).cloned().unwrap_or(Value::Null);
            vec![
                get("tool_name").as_str().unwrap_or("—").into(),
                fmt_int_opt(&get("calls")),
                fmt_int_opt(&get("est_req_tokens")),
                fmt_int_opt(&get("est_resp_tokens")),
                fmt_int_opt(&get("total_tokens")),
                fmt_int_opt(&get("mean_tokens")),
                fmt_int_opt(&get("truncated_calls")),
            ]
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    Some(render_table(
        Some(&title),
        &[
            "tool",
            "calls",
            "req tok",
            "resp tok",
            "total tok",
            "mean tok",
            "trunc",
        ],
        &rows,
    ))
}

fn print_table(title: Option<&str>, columns: &[&str], rows: &[Vec<String>]) {
    println!("{}", render_table(title, columns, rows));
}

fn render_table(title: Option<&str>, columns: &[&str], rows: &[Vec<String>]) -> String {
    const RIGHT_ALIGNED: [&str; 12] = [
        "count",
        "n",
        "calls",
        "symbols",
        "edges",
        "files",
        "repos",
        "req tok",
        "resp tok",
        "total tok",
        "mean tok",
        "trunc",
    ];
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(idx, col)| {
            let mut width = col.chars().count();
            for row in rows {
                width = width.max(row.get(idx).map(|c| c.chars().count()).unwrap_or(0));
            }
            width
        })
        .collect();
    let total_width: usize = widths.iter().sum::<usize>() + widths.len() * 3 + 1;
    let mut out = String::new();
    if let Some(title) = title {
        let text = format!(" {title} ");
        if text.chars().count() < total_width {
            let pad = total_width - text.chars().count();
            let lead = pad / 2;
            out.push_str(&" ".repeat(lead));
            out.push_str(&text);
            out.push_str(&" ".repeat(pad - lead));
        } else {
            out.push_str(title);
        }
        out.push('\n');
    }
    let border = |left: &str, join: &str, right: &str, fill: char| {
        let mut line = String::from(left);
        for (idx, width) in widths.iter().enumerate() {
            if idx > 0 {
                line.push_str(join);
            }
            line.push_str(&fill.to_string().repeat(width + 2));
        }
        line.push_str(right);
        line
    };
    out.push_str(&border("┏", "┳", "┓", '━'));
    out.push('\n');
    let header: Vec<String> = columns
        .iter()
        .zip(&widths)
        .map(|(col, width)| format!("┃ {:<width$} ", col, width = width))
        .collect();
    out.push_str(&header.join(""));
    out.push_str("┃\n");
    out.push_str(&border("┡", "╇", "┩", '━'));
    out.push('\n');
    for row in rows {
        let cells: Vec<String> = row
            .iter()
            .zip(columns)
            .zip(&widths)
            .map(|((cell, col), width)| {
                let right = RIGHT_ALIGNED.contains(&col.to_lowercase().as_str());
                let cell = cell as &str;
                if right {
                    format!("│ {:>width$} ", cell, width = width)
                } else {
                    format!("│ {:<width$} ", cell, width = width)
                }
            })
            .collect();
        out.push_str(&cells.join(""));
        out.push_str("│\n");
    }
    out.push_str(&border("└", "┴", "┘", '─'));
    out
}

// --- report ------------------------------------------------------------------

pub struct ReportArgs {
    pub db: Option<String>,
    pub as_json: bool,
    pub out: Option<String>,
}

const REPORT_LIMIT: i64 = 20;
const ERROR_EVENTS: [&str; 4] = [
    "ann_fallback",
    "hash_fallback",
    "lock_contention",
    "embed_debt",
];

pub fn run_report(args: ReportArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let bundle = build_report(&db);
    let text = if args.as_json {
        json_compat::dumps(&bundle)
    } else {
        render_report(&bundle)
    };
    println!("{text}");
    if let Some(out_path) = &args.out {
        match atomic_write_file(Path::new(out_path), &format!("{text}\n")) {
            Ok(()) => eprintln!("wrote report to {out_path}"),
            Err(e) => {
                return crate::cmds_core::command_error(&format!(
                    "could not write --out {out_path}: {e}"
                ));
            }
        }
    }
    ExitCode::SUCCESS
}

fn sqlite_version() -> String {
    Connection::open_in_memory()
        .and_then(|conn| {
            conn.query_row("SELECT sqlite_version()", [], |row| row.get::<_, String>(0))
        })
        .unwrap_or_default()
}

fn build_report(db: &str) -> Value {
    let conn = open_report_conn(db);
    let mut versions = Map::new();
    versions.insert("cairn".into(), json!(env!("CARGO_PKG_VERSION")));
    versions.insert(
        "platform".into(),
        json!(format!(
            "{}-{} (rust)",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
    );
    versions.insert("sqlite".into(), json!(sqlite_version()));
    let user_version = conn
        .as_ref()
        .and_then(|conn| {
            conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .ok()
        })
        .map(Value::from)
        .unwrap_or(Value::Null);
    versions.insert("db_schema_user_version".into(), user_version);
    let versions = scrub_strings(versions);

    let recent_errors = gather_recent_errors(conn.as_ref());
    let resolution = report_resolution(conn.as_ref());
    let doctor: Vec<Value> = cmds_doctor::run_doctor(db)
        .into_iter()
        .map(|r| {
            let mut obj = Map::new();
            obj.insert("name".into(), json!(r.name));
            obj.insert("status".into(), json!(r.status));
            obj.insert("detail".into(), Value::String(scrub(&r.detail)));
            obj.insert(
                "hint".into(),
                r.hint
                    .as_deref()
                    .map(|h| Value::String(scrub(h)))
                    .unwrap_or(Value::Null),
            );
            Value::Object(obj)
        })
        .collect();

    let mut bundle = Map::new();
    bundle.insert("generated_at".into(), json!(now_iso()));
    bundle.insert("versions".into(), Value::Object(versions));
    bundle.insert("doctor".into(), Value::Array(doctor));
    bundle.insert("recent_errors".into(), recent_errors);
    bundle.insert("resolution".into(), resolution);
    bundle.insert("config".into(), Value::Object(report_config()));
    Value::Object(bundle)
}

fn now_iso() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    cairn_build::timefmt::iso_from_epoch(now.as_secs() as i64, now.subsec_micros())
}

fn open_report_conn(db: &str) -> Option<Connection> {
    if !Path::new(db).exists() {
        return None;
    }
    let conn = cairn_store::conn::open_read_only(Path::new(db)).ok()?;
    conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()))
        .ok()?;
    Some(conn)
}

fn gather_recent_errors(conn: Option<&Connection>) -> Value {
    let mut events: Vec<Value> = Vec::new();
    let mut tool_errors: Vec<Value> = Vec::new();
    let Some(conn) = conn else {
        return json!({"events": events, "tool_errors": tool_errors});
    };
    let placeholders = ERROR_EVENTS
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    if let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT ts, name, session_id, attrs FROM events \
         WHERE name IN ({placeholders}) ORDER BY ts DESC LIMIT ?"
    )) {
        let mut params: Vec<&dyn rusqlite::ToSql> = ERROR_EVENTS
            .iter()
            .map(|name| name as &dyn rusqlite::ToSql)
            .collect();
        params.push(&REPORT_LIMIT);
        if let Ok(rows) = stmt.query_map(params.as_slice(), |row| {
            Ok((
                value_of(row, 0)?,
                row.get::<_, String>(1)?,
                value_of(row, 2)?,
                value_of(row, 3)?,
            ))
        }) {
            for (ts, name, session_id, attrs) in rows.flatten() {
                events.push(Value::Object(scrub_strings(
                    [
                        ("ts", ts),
                        ("name", json!(name)),
                        ("session_id", session_id),
                        ("attrs", attrs),
                    ]
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                )));
            }
        }
    }
    let tool_rows = conn.prepare(
        "SELECT tool_name, invoked_at, duration_ms, status, error_message \
         FROM tool_metrics WHERE status = 'error' ORDER BY invoked_at DESC LIMIT ?",
    );
    if let Ok(mut stmt) = tool_rows {
        let rows = stmt.query_map([REPORT_LIMIT], |row| {
            Ok((
                row.get::<_, String>(0)?,
                value_of(row, 1)?,
                value_of(row, 2)?,
                row.get::<_, String>(3)?,
                value_of(row, 4)?,
            ))
        });
        let rows: Vec<_> = rows.into_iter().flatten().flatten().collect();
        for (tool_name, invoked_at, duration_ms, status, error_message) in rows {
            tool_errors.push(Value::Object(scrub_strings(
                [
                    ("tool_name", json!(tool_name)),
                    ("invoked_at", invoked_at),
                    ("duration_ms", duration_ms),
                    ("status", json!(status)),
                    ("error_message", error_message),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            )));
        }
    }
    json!({"events": events, "tool_errors": tool_errors})
}

fn value_of(row: &rusqlite::Row, idx: usize) -> rusqlite::Result<Value> {
    Ok(cli_rows::json_value(
        row.get_ref(idx)?,
        cli_rows::BlobEncoding::Bytes,
    ))
}

fn report_resolution(conn: Option<&Connection>) -> Value {
    let Some(conn) = conn else {
        return json!({});
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT f.language AS language, \
                SUM(e.resolution = 'exact') AS exact_n, \
                SUM(e.resolution = 'ambiguous') AS ambiguous_n, \
                SUM(e.resolution = 'unresolved') AS unresolved_n, \
                SUM(e.resolution = 'external') AS external_n \
         FROM files f \
         LEFT JOIN symbols s ON s.file_id = f.id \
         LEFT JOIN edges e ON e.source_id = s.id \
              AND e.kind IN ('calls','references') \
              AND e.resolution IN ('exact','ambiguous','unresolved','external') \
         GROUP BY f.language ORDER BY f.language",
    ) else {
        return json!({});
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<i64>>(4)?,
        ))
    }) else {
        return json!({});
    };
    let mut obj = Map::new();
    for (language, exact_n, ambiguous_n, unresolved_n, external_n) in rows.flatten() {
        let language = language.unwrap_or_default();
        let exact = exact_n.unwrap_or(0);
        let ambiguous = ambiguous_n.unwrap_or(0);
        let unresolved = unresolved_n.unwrap_or(0);
        let external = external_n.unwrap_or(0);
        let total = exact + ambiguous + unresolved + external;
        obj.insert(
            language,
            json!({
                "exact": exact,
                "ambiguous": ambiguous,
                "unresolved": unresolved,
                "external": external,
                "total": total,
                "exact_pct": if total > 0 { json!(exact as f64 / total as f64) } else { json!(0.0) },
                "ambiguous_pct": if total > 0 { json!(ambiguous as f64 / total as f64) } else { json!(0.0) },
                "unresolved_pct": if total > 0 { json!(unresolved as f64 / total as f64) } else { json!(0.0) },
                "external_pct": if total > 0 { json!(external as f64 / total as f64) } else { json!(0.0) },
            }),
        );
    }
    Value::Object(obj)
}

fn report_config() -> Map<String, Value> {
    let knob = |name: &str, default: &str| {
        let (value, source) = cmds_doctor::knob_source(name, default);
        Value::String(format!("{value} ({source})"))
    };
    let mut config = Map::new();
    config.insert("workers".into(), knob("CAIRN_WORKERS", "<unset>"));
    config.insert("read_only".into(), knob("CAIRN_READ_ONLY", "<unset>"));
    config.insert("fusion".into(), knob("CAIRN_FUSION", "<unset>"));
    config.insert(
        "ann_backend".into(),
        knob("CAIRN_ANN_BACKEND", "sqlite-vec"),
    );
    config.insert("embed_backend".into(), knob("CAIRN_EMBED_BACKEND", "local"));
    config.insert("telemetry".into(), knob("CAIRN_TELEMETRY", "on"));
    scrub_strings(config)
}

fn scrub_strings(map: Map<String, Value>) -> Map<String, Value> {
    map.into_iter()
        .map(|(key, value)| {
            (
                key,
                match value {
                    Value::String(text) => Value::String(scrub(&text)),
                    other => other,
                },
            )
        })
        .collect()
}

fn scrub(text: &str) -> String {
    redact_paths(&privacy::strip_private_data(text))
}

mod privacy {
    //! Secret scrub for report fields.

    use std::sync::OnceLock;

    use regex::Regex;

    struct ExtraRules {
        uri_cred: Regex,
        json_key_secret: Regex,
        json_auth_header: Regex,
    }

    pub fn strip_private_data(text: &str) -> String {
        static RULES: OnceLock<ExtraRules> = OnceLock::new();
        let rules = RULES.get_or_init(|| ExtraRules {
            uri_cred: Regex::new(
                r"(?i)\b(postgres(?:ql)?|mysql|mariadb|rediss?|mongodb(?:\+srv)?|amqps?|https?|ftps?)://[^/@\s:]*:[^/@\s]+@",
            )
            .expect("uri cred regex"),
            json_key_secret: Regex::new(
                r#"(?i)\\?["'][A-Za-z0-9_.-]*(?:api[_-]?key|secret(?:[_-]?key)?|token|password|passwd|pwd|credential|auth)\\?["']\s*:\s*\\?["'][A-Za-z0-9_\-/.+=]{16,}\\?["']"#,
            )
            .expect("json secret regex"),
            json_auth_header: Regex::new(
                r#"(?i)\\?["'](?:proxy-)?authorization\\?["']\s*:\s*\\?["'](?:basic|bearer|digest)\s+[A-Za-z0-9._\-+/=]{4,}\\?["']"#,
            )
            .expect("json auth regex"),
        });
        let result = cairn_query::tools_km::strip_private_data(text);
        let result = rules
            .uri_cred
            .replace_all(&result, "${1}://[REDACTED_SECRET]@");
        let result = rules
            .json_auth_header
            .replace_all(&result, "[REDACTED_SECRET]");
        rules
            .json_key_secret
            .replace_all(&result, "[REDACTED_SECRET]")
            .into_owned()
    }
}

/// Collapse absolute filesystem paths to `[PATH]/<basename>`.
fn redact_paths(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let is_path_char =
        |c: char| !c.is_whitespace() && !matches!(c, '"' | '\'' | ';' | ',' | ')' | ']' | '}');
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let posix_start = c == '/'
            && prev.is_none_or(|p| {
                !(p.is_alphanumeric() || p == '_' || p == ':' || p == '/' || p == '.' || p == '-')
            });
        let home_start = c == '~'
            && matches!(chars.get(i + 1), Some('/') | Some('\\'))
            && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_'));
        let drive_start = c.is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some('\\') | Some('/'))
            && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_'));
        let unc_start = c == '\\'
            && chars.get(i + 1) == Some(&'\\')
            && chars.get(i + 2).copied().is_some_and(is_path_char)
            && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_' || p == '\\'));
        let end = if drive_start {
            match_windows_path(&chars, i + 2, is_path_char)
        } else if unc_start {
            match_windows_path(&chars, i + 1, is_path_char)
        } else if home_start {
            match_home_path(&chars, i, is_path_char)
        } else if posix_start {
            match_posix_path(&chars, i, is_path_char)
        } else {
            None
        };
        if let Some(end) = end {
            let matched: String = chars[i..end].iter().collect();
            out.push_str(&redact_match(&matched));
            i = end;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// True when `chars[idx..]` begins a new absolute path rather than a segment continuation.
fn starts_new_path(chars: &[char], idx: usize) -> bool {
    let Some(&c) = chars.get(idx) else {
        return false;
    };
    if c == '/' || (c == '\\' && chars.get(idx + 1) == Some(&'\\')) {
        return true;
    }
    if c == '~' && matches!(chars.get(idx + 1), Some('/') | Some('\\')) {
        return true;
    }
    c.is_ascii_alphabetic()
        && chars.get(idx + 1) == Some(&':')
        && matches!(chars.get(idx + 2), Some('\\') | Some('/'))
}

/// Prose conjunctions and connectors that terminate an unquoted path segment.
fn is_segment_stop_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "and"
            | "or"
            | "in"
            | "at"
            | "to"
            | "for"
            | "from"
            | "with"
            | "of"
            | "on"
            | "by"
            | "is"
            | "was"
            | "are"
            | "not"
            | "but"
            | "then"
            | "else"
            | "vs"
    )
}

/// Index of the next separator when spaces inside a directory name lead directly to one.
fn space_continues_to_sep(
    chars: &[char],
    space_idx: usize,
    is_sep: impl Fn(char) -> bool,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    if chars.get(space_idx) != Some(&' ') {
        return None;
    }
    let mut k = space_idx;
    for _ in 0..3 {
        if chars.get(k) != Some(&' ') {
            return None;
        }
        k += 1;
        if k >= chars.len() || starts_new_path(chars, k) || chars[k] == '-' {
            return None;
        }
        let word_start = k;
        while k < chars.len() && is_path_char(chars[k]) && !is_sep(chars[k]) {
            k += 1;
        }
        if k == word_start {
            return None;
        }
        let word: String = chars[word_start..k].iter().collect();
        if is_segment_stop_word(&word) {
            return None;
        }
        if k < chars.len() && is_sep(chars[k]) {
            return Some(k);
        }
    }
    None
}

/// End index of a `~/...` match starting at `start`.
fn match_home_path(
    chars: &[char],
    start: usize,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    let is_sep = |c: char| c == '/' || c == '\\';
    let mut i = start + 1;
    let mut end = i + 1;
    loop {
        let mut j = i + 1;
        let seg_start = j;
        while j < chars.len() && is_path_char(chars[j]) && !is_sep(chars[j]) {
            j += 1;
        }
        if j == seg_start {
            break;
        }
        end = j;
        if j < chars.len() && is_sep(chars[j]) {
            i = j;
            end = j + 1;
            continue;
        }
        if let Some(next_sep) = space_continues_to_sep(chars, j, is_sep, &is_path_char) {
            i = next_sep;
            end = next_sep + 1;
            continue;
        }
        break;
    }
    (end > start + 2).then_some(end)
}

/// End index of a `/seg/.../tail` match starting at `start`.
fn match_posix_path(
    chars: &[char],
    start: usize,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    let is_sep = |c: char| c == '/';
    let mut i = start;
    let mut segments = 0;
    loop {
        let mut j = i + 1;
        let segment_start = j;
        while j < chars.len() && is_path_char(chars[j]) && !is_sep(chars[j]) {
            j += 1;
        }
        if j == segment_start {
            break;
        }
        if j < chars.len() && is_sep(chars[j]) {
            segments += 1;
            i = j;
            continue;
        }
        if let Some(next_sep) = space_continues_to_sep(chars, j, is_sep, &is_path_char) {
            segments += 1;
            i = next_sep;
            continue;
        }
        break;
    }
    if segments == 0 {
        return None;
    }
    let mut end = i + 1;
    while end < chars.len() && is_path_char(chars[end]) {
        end += 1;
    }
    Some(end)
}

/// Advance past consecutive Windows separators (`\`/`/`), leaving an odd `\` before a quote.
fn consume_windows_seps(chars: &[char], start: usize) -> usize {
    let mut idx = start;
    while idx < chars.len() {
        if chars[idx] == '/' {
            idx += 1;
        } else if chars[idx] == '\\' {
            let run_start = idx;
            while idx < chars.len() && chars[idx] == '\\' {
                idx += 1;
            }
            let run = idx - run_start;
            if matches!(chars.get(idx), Some('"') | Some('\'')) && run % 2 == 1 {
                idx -= 1;
                break;
            }
        } else {
            break;
        }
    }
    idx
}

/// End index of a Windows drive (`C:\...`) or UNC (`\\host\...`) path starting at its separator.
fn match_windows_path(
    chars: &[char],
    sep_start: usize,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    let is_sep = |c: char| c == '\\' || c == '/';
    let mut j = consume_windows_seps(chars, sep_start);
    let mut end = j;
    let mut had_segment = false;
    loop {
        let segment_start = j;
        while j < chars.len() && is_path_char(chars[j]) && !is_sep(chars[j]) {
            j += 1;
        }
        if j == segment_start {
            break;
        }
        had_segment = true;
        end = j;
        let after_seps = consume_windows_seps(chars, j);
        if after_seps > j {
            j = after_seps;
            end = after_seps;
            continue;
        }
        if let Some(next_sep) = space_continues_to_sep(chars, j, is_sep, &is_path_char) {
            let after_space_seps = consume_windows_seps(chars, next_sep);
            if after_space_seps > next_sep {
                j = after_space_seps;
                end = after_space_seps;
                continue;
            }
        }
        break;
    }
    had_segment.then_some(end)
}

fn redact_match(matched: &str) -> String {
    // The last split segment is taken verbatim: a trailing slash leaves
    // an empty leaf, collapsing the whole match to bare "[PATH]".
    let leaf = matched.split(['\\', '/']).next_back().unwrap_or("");
    if leaf.is_empty() {
        "[PATH]".into()
    } else {
        format!("[PATH]/{leaf}")
    }
}

fn render_report(bundle: &Value) -> String {
    let mut lines: Vec<String> = vec![
        "cairn report — redacted diagnostic bundle".into(),
        "# Secrets scrubbed via memory.privacy.strip_private_data; absolute paths collapsed to [PATH]/<basename>. Safe to paste into a GitHub issue.".into(),
        format!("generated: {}", bundle["generated_at"].as_str().unwrap_or("")),
        String::new(),
    ];
    let v = &bundle["versions"];
    let field = |key: &str| -> String {
        match &v[key] {
            Value::Null => "None".into(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    };
    lines.push("## Versions".into());
    lines.push(format!("cairn: {}", field("cairn")));
    lines.push(format!("platform: {}", field("platform")));
    lines.push(format!("sqlite: {}", field("sqlite")));
    lines.push(format!(
        "db_schema_user_version: {}",
        field("db_schema_user_version")
    ));
    lines.push(String::new());
    lines.push("## Doctor".into());
    for r in bundle["doctor"].as_array().unwrap_or(&Vec::new()) {
        lines.push(format!(
            "{:<4} {}: {}",
            r["status"].as_str().unwrap_or(""),
            r["name"].as_str().unwrap_or(""),
            r["detail"].as_str().unwrap_or("")
        ));
        if r["hint"].is_string() {
            lines.push(format!("      hint: {}", r["hint"].as_str().unwrap_or("")));
        }
    }
    lines.push(String::new());
    let re_ = &bundle["recent_errors"];
    let events = re_["events"].as_array().cloned().unwrap_or_default();
    lines.push(format!("## Recent error events ({})", events.len()));
    if events.is_empty() {
        lines.push("  none".into());
    } else {
        for e in &events {
            let attrs = e["attrs"].as_str().unwrap_or("");
            lines.push(format!(
                "  {} {} {attrs}",
                fmt_ts(&e["ts"]),
                e["name"].as_str().unwrap_or("")
            ));
        }
    }
    lines.push(String::new());
    let tool_errors = re_["tool_errors"].as_array().cloned().unwrap_or_default();
    lines.push(format!("## Recent tool errors ({})", tool_errors.len()));
    if tool_errors.is_empty() {
        lines.push("  none".into());
    } else {
        for t in &tool_errors {
            let msg = t["error_message"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("(no error message recorded)");
            lines.push(format!(
                "  {} {} {msg}",
                fmt_ts(&t["invoked_at"]),
                t["tool_name"].as_str().unwrap_or("")
            ));
        }
    }
    lines.push(String::new());
    lines.push("## Resolution".into());
    if let Some(resolution) = bundle["resolution"].as_object()
        && !resolution.is_empty()
    {
        for (language, counts) in resolution {
            let pct = |key: &str| format!("{:.1}%", counts[key].as_f64().unwrap_or(0.0) * 100.0);
            lines.push(format!(
                "{}: {} exact ({}), {} ambiguous ({}), {} unresolved ({})",
                language,
                counts["exact"],
                pct("exact_pct"),
                counts["ambiguous"],
                pct("ambiguous_pct"),
                counts["unresolved"],
                pct("unresolved_pct"),
            ));
        }
    } else {
        lines.push("  none".into());
    }
    lines.push(String::new());
    lines.push("## Config".into());
    if let Some(config) = bundle["config"].as_object() {
        for (key, value) in config {
            let rendered = match value {
                Value::Null => "None".into(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            lines.push(format!("{key}: {rendered}"));
        }
    }
    lines.join("\n")
}

// --- uninstall ---------------------------------------------------------------

pub struct UninstallArgs {
    pub full: bool,
    pub agents_only: bool,
    pub hooks_only: bool,
    pub graph_only: bool,
    pub package_only: bool,
    pub clients: Vec<String>,
    pub scope: String,
    pub workspace: Option<String>,
    pub dry_run: bool,
    pub yes: bool,
}

/// One uninstall prompt; a closed stdin sets `aborted`, an answered "n" only skips the step.
fn confirm_step(auto_yes: bool, step: &str, aborted: &mut bool) -> bool {
    if auto_yes {
        return true;
    }
    print!("  Remove {step}? [y/N]: ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let answer = match std::io::stdin().read_line(&mut answer) {
        Ok(0) => ConfirmAnswer::Eof,
        Ok(_) => ConfirmAnswer::from_line(Some(&answer)),
        Err(_) => ConfirmAnswer::Eof,
    };
    if let ConfirmAnswer::Eof = answer {
        *aborted = true;
    }
    matches!(answer, ConfirmAnswer::Yes)
}

#[derive(Debug, PartialEq, Eq)]
enum ConfirmAnswer {
    Yes,
    No,
    Eof,
}

impl ConfirmAnswer {
    /// The prompt decision for one stdin line; None/empty means closed stdin.
    fn from_line(line: Option<&str>) -> Self {
        match line {
            None | Some("") => Self::Eof,
            Some(text)
                if matches!(
                    text.trim().to_lowercase().as_str(),
                    "y" | "yes" | "t" | "true" | "1" | "on"
                ) =>
            {
                Self::Yes
            }
            Some(_) => Self::No,
        }
    }
}

pub fn run_uninstall(args: UninstallArgs) -> ExitCode {
    if args.full && (args.agents_only || args.hooks_only || args.graph_only || args.package_only) {
        return crate::cmds_core::usage_error(
            "--full cannot be combined with --agents-only/--hooks-only/--graph-only/--package-only.",
        );
    }
    if !["workspace", "global", "all"].contains(&args.scope.as_str()) {
        return crate::cmds_core::usage_error(&format!(
            "Invalid value for '--scope': '{}'",
            args.scope
        ));
    }
    for client in &args.clients {
        if !(agent_install::CLIENTS.contains(&client.as_str()) || client == "all") {
            return crate::cmds_core::usage_error(&format!(
                "Invalid value for '--client <CLIENTS>': '{client}'"
            ));
        }
    }
    let home = cairn_home_raw();
    if args.full
        && let Err(reason) = validate_cairn_home_for_full_removal(&home)
    {
        return crate::cmds_core::command_error(&reason);
    }
    let ws = store_paths::resolve_workspace(args.workspace.as_deref().map(Path::new))
        .to_string_lossy()
        .into_owned();
    let any_only = args.agents_only || args.hooks_only || args.graph_only || args.package_only;
    let mut do_agents = args.full || args.agents_only || !any_only;
    let mut do_hooks = args.full || args.hooks_only || !any_only;
    let mut do_graph = args.full || args.graph_only || !any_only;
    let mut do_package = args.full || args.package_only || !any_only;
    let custom_home = is_custom_cairn_home(&home);
    let auto_yes = args.yes || (args.full && !custom_home);

    println!();
    println!("Cairn Uninstaller");
    if args.dry_run {
        println!("(dry-run: nothing will be deleted)");
    }
    println!();

    let mut prompt_aborted = false;

    let agents_scope = if args.full {
        "all"
    } else {
        args.scope.as_str()
    };

    let mut picked_via_tui = false;
    if !args.yes && !args.full && !args.dry_run && !any_only && std::io::stdin().is_terminal() {
        let items = [
            crate::picker::PickerItem::new(
                "agent integrations",
                format!("strip cairn MCP, skills, commands, hooks (scope: {agents_scope})"),
                false,
            ),
            crate::picker::PickerItem::new(
                "git hooks",
                "remove post-commit and post-checkout cairn hooks",
                false,
            ),
            crate::picker::PickerItem::new(
                "graph and knowledge data",
                "delete the workspace .kg store and .knowledge bundle",
                false,
            ),
            crate::picker::PickerItem::new(
                "cairn binary",
                "show removal command for the cairn executable",
                false,
            ),
        ];
        let hint =
            "(↑/↓ move · space/click toggle · a all · 1-4 toggle · enter confirm · esc abort)";
        match crate::picker::pick("Select components to uninstall:", &items, hint) {
            Some(crate::picker::PickOutcome::Confirmed(indexes)) => {
                if indexes.is_empty() {
                    println!("Nothing selected.");
                    return ExitCode::SUCCESS;
                }
                do_agents = indexes.contains(&0);
                do_hooks = indexes.contains(&1);
                do_graph = indexes.contains(&2);
                do_package = indexes.contains(&3);
                picked_via_tui = true;
            }
            Some(crate::picker::PickOutcome::Aborted) => {
                eprintln!("Aborted.");
                return ExitCode::FAILURE;
            }
            None => {}
        }
    }

    let mut all_ok = true;

    if do_agents
        && (args.dry_run
            || picked_via_tui
            || confirm_step(auto_yes, "agent integrations", &mut prompt_aborted))
    {
        if !remove_agents(&ws, &args.clients, args.dry_run, agents_scope) {
            all_ok = false;
        }
        println!();
    }
    if prompt_aborted {
        eprintln!("Aborted.");
        return ExitCode::FAILURE;
    }
    if do_hooks
        && (args.dry_run
            || picked_via_tui
            || confirm_step(auto_yes, "git hooks", &mut prompt_aborted))
    {
        if !remove_hooks(&ws, args.dry_run) {
            all_ok = false;
        }
        println!();
    }
    if prompt_aborted {
        eprintln!("Aborted.");
        return ExitCode::FAILURE;
    }
    if args.full
        && (args.dry_run
            || picked_via_tui
            || confirm_step(auto_yes, "daemon service and logs", &mut prompt_aborted))
    {
        if !stop_and_remove_daemon(args.dry_run) {
            all_ok = false;
        }
        println!();
    }
    if prompt_aborted {
        eprintln!("Aborted.");
        return ExitCode::FAILURE;
    }
    if do_graph
        && (args.dry_run
            || picked_via_tui
            || confirm_step(auto_yes, "graph and knowledge data", &mut prompt_aborted))
    {
        if !remove_store(&ws, args.full, args.dry_run) {
            all_ok = false;
        }
        println!();
    }
    if prompt_aborted {
        eprintln!("Aborted.");
        return ExitCode::FAILURE;
    }
    if do_package
        && (args.dry_run
            || picked_via_tui
            || confirm_step(auto_yes, "cairn binary", &mut prompt_aborted))
    {
        remove_binary();
        println!();
    }
    if prompt_aborted {
        eprintln!("Aborted.");
        return ExitCode::FAILURE;
    }
    println!();
    if args.dry_run {
        println!("Dry-run complete — nothing was deleted");
    } else if all_ok {
        println!("Uninstall complete");
    } else {
        eprintln!("Uninstall finished with errors");
    }
    println!();
    println!("  Remaining (never removed):");
    println!("    CLAUDE.md, AGENTS.md  — instruction files (created create-if-absent only)");
    println!("    Source code            — your repos are untouched");
    println!();
    println!(
        "  To reinstall: ./scripts/install.sh  (or cargo binstall --git https://github.com/tanlnm512/cairn cairn-cli)"
    );
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn remove_agents(ws: &str, clients: &[String], dry_run: bool, scope: &str) -> bool {
    println!("➜ Agent integrations");
    let workspace = store_paths::resolve_path(Path::new(ws));
    if dry_run {
        let names: Vec<String> = if !clients.is_empty() {
            let selected: std::collections::BTreeSet<&str> = if clients.iter().any(|c| c == "all") {
                agent_install::CLIENTS.iter().copied().collect()
            } else {
                clients.iter().map(String::as_str).collect()
            };
            selected.into_iter().map(String::from).collect()
        } else {
            agent_install::detect_clients(&workspace)
                .into_iter()
                .filter(|d| d.detected)
                .map(|d| d.client.to_string())
                .collect()
        };
        println!("  would: strip cairn wiring (scope: {scope})");
        if names.is_empty() {
            println!("  (no clients detected — nothing to remove)");
            return true;
        }
        for client in names {
            println!("    would: strip wiring for {client}");
        }
        println!("  would: remove cross-tool .agents/ copies (workspace scope)");
        return true;
    }
    let report = match agent_install::uninstall(
        &workspace,
        if clients.is_empty() {
            None
        } else {
            Some(clients)
        },
        scope,
    ) {
        Ok(report) => report,
        Err(e) => {
            println!("  warning: agent uninstall failed: {e}");
            return false;
        }
    };
    if report.results.is_empty() {
        println!("  (no clients detected — nothing to remove)");
        return true;
    }
    let mut ok = true;
    for res in &report.results {
        println!("  {}:", res.client);
        if res.written.is_empty() && res.failed.is_empty() {
            println!("    (nothing to remove)");
        } else {
            for path in &res.written {
                println!("    removed: {path}");
            }
            for err in &res.failed {
                println!("    failed: {err}");
                ok = false;
            }
        }
    }
    if let Some(cross_tool) = &report.cross_tool
        && (!cross_tool.written.is_empty() || !cross_tool.failed.is_empty())
    {
        println!("  cross-tool (.agents/):");
        for path in &cross_tool.written {
            println!("    removed: {path}");
        }
        for err in &cross_tool.failed {
            println!("    failed: {err}");
            ok = false;
        }
    }
    if ok {
        println!("  ✓ done");
    }
    ok
}

/// Locate an in-repo hooks directory so surviving cairn-managed hooks can be detected.
fn repo_hooks_dir_for_verify(repo_root: &Path) -> Option<PathBuf> {
    let root_resolved = store_paths::resolve_path(repo_root);
    if let Ok(out) = Command::new("git")
        .args(["rev-parse", "--git-path", "hooks"])
        .current_dir(repo_root)
        .output()
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !raw.is_empty() {
            let p = PathBuf::from(raw);
            let full = if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            };
            let full_resolved = store_paths::resolve_path(&full);
            return full_resolved.starts_with(&root_resolved).then_some(full);
        }
    }
    let git = repo_root.join(".git");
    git.is_dir().then(|| git.join("hooks"))
}

fn remove_hooks(ws: &str, dry_run: bool) -> bool {
    println!("➜ Git hooks");
    let workspace = store_paths::resolve_path(Path::new(ws));
    let repos = agent_install::discover_hook_repos(&workspace);
    if dry_run {
        println!(
            "  would scan {} repo(s) for git hooks (post-commit + post-checkout)",
            repos.len()
        );
        return true;
    }
    let removed = agent_install::uninstall_git_hooks(&repos);
    let mut ok = true;
    for (repo, root) in &repos {
        let Some(hooks_dir) = repo_hooks_dir_for_verify(root) else {
            continue;
        };
        for hook_name in ["post-commit", "post-checkout"] {
            let hook_path = hooks_dir.join(hook_name);
            let still_cairn = std::fs::read_to_string(&hook_path)
                .map(|t| t.contains("# Auto-generated by cairn (cairn hooks install)"))
                .unwrap_or(false);
            if still_cairn {
                println!(
                    "  warning: could not remove git hook {} ({repo})",
                    hook_path.display()
                );
                ok = false;
            }
        }
    }
    if removed.is_empty() && ok {
        println!("  (none found)");
    } else if !removed.is_empty() {
        println!("  ✓ removed from {}: {}", removed.len(), removed.join(", "));
    }
    ok
}

/// Stop every managed daemon for this home and remove its plists, pidfiles, and log.
fn stop_and_remove_daemon(dry_run: bool) -> bool {
    let binds = cairn_daemon::lifecycle::managed_daemon_binds();
    let log = cairn_daemon::lifecycle::daemon_log_path();
    let has_service = !binds.is_empty();
    if !has_service && !log.exists() {
        return true;
    }
    println!("➜ Daemon");
    if dry_run {
        let mut files: Vec<PathBuf> = Vec::new();
        for (host, port) in &binds {
            println!(
                "  would: stop cairn daemon ({})",
                cairn_daemon::lifecycle::format_host_port(host, *port)
            );
            if cairn_daemon::lifecycle::is_macos() {
                let plist = cairn_daemon::lifecycle::plist_path_for(host, *port);
                if plist.exists() {
                    files.push(plist);
                }
            }
            let pf = cairn_daemon::lifecycle::pidfile_path_for(host, *port);
            if pf.exists() {
                files.push(pf);
            }
        }
        files.push(log);
        return remove_daemon_files(&files, true);
    }
    let mut ok = true;
    for (host, port) in &binds {
        if crate::cmds_serve::run_stop_at(Some(*port), Some(host.clone())) != ExitCode::SUCCESS {
            println!(
                "  warning: could not cleanly stop the cairn daemon ({})",
                cairn_daemon::lifecycle::format_host_port(host, *port)
            );
            ok = false;
        }
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for (host, port) in &binds {
        if cairn_daemon::lifecycle::is_macos() {
            let label = cairn_daemon::lifecycle::label_for(host, *port);
            let plist = cairn_daemon::lifecycle::plist_path_for(host, *port);
            if plist.exists() && !cairn_daemon::lifecycle::is_loaded_label(&label) {
                files.push(plist);
            }
        }
        let pf = cairn_daemon::lifecycle::pidfile_path_for(host, *port);
        if pf.exists() && cairn_daemon::lifecycle::live_pidfile_pid_at(&pf).is_none() {
            files.push(pf);
        }
    }
    files.push(log);
    if !remove_daemon_files(&files, false) {
        ok = false;
    }
    if ok {
        println!("  ✓ done");
    }
    ok
}

/// Remove existing daemon files from `paths` (plists, pidfiles, log).
fn remove_daemon_files(paths: &[PathBuf], dry_run: bool) -> bool {
    let mut ok = true;
    for path in paths {
        if !path.exists() {
            continue;
        }
        if dry_run {
            println!("  would: rm {}", path.display());
            continue;
        }
        match std::fs::remove_file(path) {
            Ok(()) => println!("  removed: {}", path.display()),
            Err(e) => {
                println!("  warning: could not remove {}: {e}", path.display());
                ok = false;
            }
        }
    }
    ok
}

/// Strip trailing path separators without resolving symlinks.
fn strip_trailing_slashes(path: &Path) -> PathBuf {
    path.components().collect()
}

/// Uncanonicalized absolute CAIRN_HOME (`~`-expanded, joined to cwd if relative).
fn cairn_home_raw() -> PathBuf {
    let raw = store_paths::cairn_home().unwrap_or_else(|| PathBuf::from(".cairn"));
    let expanded = if raw == Path::new("~") {
        cairn_store::home::platform_home().unwrap_or(raw)
    } else {
        raw
    };
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&expanded))
            .unwrap_or(expanded)
    };
    strip_trailing_slashes(&abs)
}

/// True when `CAIRN_HOME` points somewhere other than `<platform_home>/.cairn`.
fn is_custom_cairn_home(home: &Path) -> bool {
    if std::env::var("CAIRN_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .is_none()
    {
        return false;
    }
    match cairn_store::home::platform_home() {
        Some(platform) => {
            let default = store_paths::resolve_path(&platform.join(".cairn"));
            store_paths::resolve_path(home) != default
        }
        None => true,
    }
}

/// True when `name` is a 16-char lowercase hex store directory key.
fn is_store_key_name(name: &str) -> bool {
    name.len() == 16
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// True when `s` matches a sanitized daemon host/port bind suffix.
fn is_daemon_bind_suffix(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// True when `name` is a bind-keyed daemon pid, lock, or atomic temp file.
fn is_daemon_bind_entry(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("mcp-daemon-")
        && let Some(suffix) = rest
            .strip_suffix(".pid")
            .or_else(|| rest.strip_suffix(".lock"))
    {
        return is_daemon_bind_suffix(suffix);
    }
    if let Some(rest) = name.strip_prefix("mcp-connect-")
        && let Some(suffix) = rest.strip_suffix(".lock")
    {
        return is_daemon_bind_suffix(suffix);
    }
    if let Some(rest) = name.strip_prefix(".mcp-daemon")
        && let Some((head, tail)) = rest.split_once(".pid.tmp.")
    {
        let head_ok = head.is_empty() || head.strip_prefix('-').is_some_and(is_daemon_bind_suffix);
        let tail_ok = !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        return head_ok && tail_ok;
    }
    false
}

/// True when an entry inside `CAIRN_HOME` is a recognized cairn-owned file or store dir.
fn is_known_cairn_home_entry(name: &str, is_dir: bool) -> bool {
    if is_dir {
        return is_store_key_name(name) || matches!(name, "models" | "fastembed-cache");
    }
    if matches!(
        name,
        "workspaces.json"
            | "workspaces.json.lock"
            | ".workspaces-rust.tmp"
            | "config.json"
            | "config.json.lock"
            | "mcp-api-key"
            | "mcp-daemon.lock"
            | "mcp-connect.lock"
            | "mcp-daemon.pid"
            | "cairn-mcp.log"
            | ".DS_Store"
    ) {
        return true;
    }
    (name.starts_with(".config.json.") && name.ends_with(".tmp")) || is_daemon_bind_entry(name)
}

/// Expand leading `~` or `~/` without resolving symlinks; rejects relative paths.
fn expand_absolute_raw_env(var: &str, raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    let expanded = if trimmed == "~" {
        cairn_store::home::platform_home().ok_or_else(|| {
            format!("refusing to remove {var} ({raw}): cannot resolve user home directory")
        })?
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        cairn_store::home::platform_home()
            .ok_or_else(|| {
                format!("refusing to remove {var} ({raw}): cannot resolve user home directory")
            })?
            .join(rest)
    } else {
        let p = PathBuf::from(trimmed);
        if !p.is_absolute() {
            return Err(format!(
                "refusing to remove {var} ({raw}): path must be absolute"
            ));
        }
        p
    };
    Ok(strip_trailing_slashes(&expanded))
}

/// Refuse filesystem roots, `$HOME` (and ancestors), temp dirs, and protected system dirs.
fn check_resolved_not_protected(resolved: &Path, context: &str) -> Result<(), String> {
    if resolved.parent().is_none() {
        return Err(format!(
            "refusing {context}: {} is a filesystem root",
            resolved.display()
        ));
    }
    if let Some(platform) = cairn_store::home::platform_home() {
        let platform_resolved = store_paths::resolve_path(&platform);
        if resolved == platform_resolved || platform_resolved.starts_with(resolved) {
            return Err(format!(
                "refusing {context}: {} is or contains the user home directory",
                resolved.display()
            ));
        }
    }
    let temp_root = store_paths::resolve_path(&std::env::temp_dir());
    if resolved == temp_root || temp_root.starts_with(resolved) {
        return Err(format!(
            "refusing {context}: {} is or contains the system temp directory",
            resolved.display()
        ));
    }
    for forbidden in [
        "/tmp",
        "/var",
        "/private",
        "/private/tmp",
        "/private/var",
        "/etc",
        "/usr",
        "/Users",
        "/home",
        "/opt",
        "/bin",
        "/sbin",
        "/lib",
        "/System",
        "/Library",
        "/Applications",
    ] {
        if resolved == store_paths::resolve_path(Path::new(forbidden)) {
            return Err(format!(
                "refusing {context}: {} is a protected directory",
                resolved.display()
            ));
        }
    }
    Ok(())
}

/// Refuse `uninstall --full` when `CAIRN_HOME` is relative, symlinked, protected, or holds foreign entries.
fn validate_cairn_home_for_full_removal(home: &Path) -> Result<(), String> {
    if let Ok(raw) = std::env::var("CAIRN_HOME")
        && !raw.is_empty()
    {
        let raw_expanded = expand_absolute_raw_env("CAIRN_HOME", &raw).map_err(|_| {
            format!("refusing `uninstall --full`: CAIRN_HOME ({raw}) must be an absolute path")
        })?;
        match std::fs::symlink_metadata(&raw_expanded) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "refusing `uninstall --full`: CAIRN_HOME ({}) is a symlink",
                    raw_expanded.display()
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(format!(
                    "refusing `uninstall --full`: CAIRN_HOME ({}) is not a directory",
                    raw_expanded.display()
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot inspect {}: {e}", raw_expanded.display())),
        }
    }
    if !home.is_absolute() {
        return Err(format!(
            "refusing `uninstall --full`: cairn home ({}) is not an absolute path",
            home.display()
        ));
    }
    let raw_home = strip_trailing_slashes(home);
    match std::fs::symlink_metadata(&raw_home) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!(
                "refusing `uninstall --full`: {} is a symlink",
                raw_home.display()
            ));
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(format!(
                "refusing `uninstall --full`: {} is not a directory",
                raw_home.display()
            ));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot inspect {}: {e}", raw_home.display())),
    }
    let resolved = store_paths::resolve_path(&raw_home);
    check_resolved_not_protected(&resolved, "`uninstall --full`")?;
    if resolved.exists() {
        let entries = std::fs::read_dir(&resolved)
            .map_err(|e| format!("cannot inspect {}: {e}", resolved.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("cannot inspect {}: {e}", resolved.display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_known_cairn_home_entry(&name, is_dir) {
                return Err(format!(
                    "refusing `uninstall --full`: {} contains unrecognized entry '{name}'; \
                     only directories dedicated to cairn data can be removed",
                    resolved.display()
                ));
            }
        }
    }
    Ok(())
}

/// True when an entry inside `CAIRN_KNOWLEDGE` is a recognized OKF bundle directory or file.
fn is_known_knowledge_bundle_entry(name: &str, is_dir: bool) -> bool {
    if is_dir {
        matches!(
            name,
            "compass"
                | "wiki"
                | "memory"
                | "knowledge"
                | "workflows"
                | "reports"
                | "_tasks"
                | "_wiki"
        )
    } else {
        matches!(name, ".okf.lock" | "log.md" | "index.md" | ".DS_Store")
    }
}

/// Validate an env-overridden `CAIRN_DB` path before removal; `Ok(None)` when absent or covered.
fn validate_external_db(raw: &str, covered_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let raw_path = expand_absolute_raw_env("CAIRN_DB", raw)?;
    let meta = match std::fs::symlink_metadata(&raw_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "cannot inspect CAIRN_DB ({}): {e}",
                raw_path.display()
            ));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to remove CAIRN_DB ({}): symlinks are not allowed",
            raw_path.display()
        ));
    }
    let resolved = store_paths::resolve_path(&raw_path);
    check_resolved_not_protected(&resolved, "to remove CAIRN_DB")?;
    if covered_dir.is_some_and(|dir| resolved.starts_with(dir)) {
        return Ok(None);
    }
    if !meta.is_file() {
        return Err(format!(
            "refusing to remove CAIRN_DB ({}): must be a regular file",
            raw_path.display()
        ));
    }
    let looks_like_kg = raw_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == ".kg" || n.ends_with(".kg"));
    let is_cairn_sqlite = cairn_store::conn::open_read_only(&resolved)
        .ok()
        .and_then(|conn| {
            conn.query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_meta'",
                [],
                |_| Ok(()),
            )
            .ok()
        })
        .is_some();
    if !looks_like_kg && !is_cairn_sqlite {
        return Err(format!(
            "refusing to remove CAIRN_DB ({}): file must end with '.kg' or contain a cairn schema_meta table",
            raw_path.display()
        ));
    }
    Ok(Some(resolved))
}

/// Validate an env-overridden `CAIRN_KNOWLEDGE` directory as an OKF bundle before removal.
fn validate_external_knowledge(
    raw: &str,
    covered_dir: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let raw_path = expand_absolute_raw_env("CAIRN_KNOWLEDGE", raw)?;
    let meta = match std::fs::symlink_metadata(&raw_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "cannot inspect CAIRN_KNOWLEDGE ({}): {e}",
                raw_path.display()
            ));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to remove CAIRN_KNOWLEDGE ({}): symlinks are not allowed",
            raw_path.display()
        ));
    }
    let resolved = store_paths::resolve_path(&raw_path);
    check_resolved_not_protected(&resolved, "to remove CAIRN_KNOWLEDGE")?;
    if covered_dir.is_some_and(|dir| resolved.starts_with(dir)) {
        return Ok(None);
    }
    if !meta.is_dir() {
        return Err(format!(
            "refusing to remove CAIRN_KNOWLEDGE ({}): must be a directory",
            raw_path.display()
        ));
    }
    let entries = std::fs::read_dir(&resolved).map_err(|e| {
        format!(
            "cannot inspect CAIRN_KNOWLEDGE ({}): {e}",
            resolved.display()
        )
    })?;
    let mut has_okf_entry = false;
    for entry in entries {
        let entry = entry.map_err(|e| {
            format!(
                "cannot inspect CAIRN_KNOWLEDGE ({}): {e}",
                resolved.display()
            )
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_known_knowledge_bundle_entry(&name, is_dir) {
            return Err(format!(
                "refusing to remove CAIRN_KNOWLEDGE ({}): contains unrecognized entry '{name}'; \
                 only OKF knowledge bundle directories can be removed",
                resolved.display()
            ));
        }
        if name != ".DS_Store" {
            has_okf_entry = true;
        }
    }
    if !has_okf_entry && raw_path.file_name().and_then(|n| n.to_str()) != Some(".knowledge") {
        return Err(format!(
            "refusing to remove CAIRN_KNOWLEDGE ({}): empty directory must be named '.knowledge' or contain OKF bundle entries",
            resolved.display()
        ));
    }
    Ok(Some(resolved))
}

fn home_has_stores(home: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(home) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        return true;
    }
    false
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let Ok(entries) = std::fs::read_dir(path) else {
        return total;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            total += dir_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}

/// Remove a `.kg` database file and its SQLite/lock sidecar files if present.
fn remove_db_and_sidecars(db: &Path) -> Result<(), String> {
    let db_str = db.to_string_lossy();
    let candidates = [
        db.to_path_buf(),
        PathBuf::from(format!("{db_str}-wal")),
        PathBuf::from(format!("{db_str}-shm")),
        PathBuf::from(format!("{db_str}.build.lock")),
        PathBuf::from(format!("{db_str}.probe")),
    ];
    for candidate in candidates {
        if candidate.exists() {
            std::fs::remove_file(&candidate)
                .map_err(|e| format!("could not remove {}: {e}", candidate.display()))?;
        }
    }
    Ok(())
}

/// Managed daemon binds currently reporting any of `store_ids` on `/healthz`.
fn daemon_binds_serving_stores(
    binds: &[(String, u16)],
    store_ids: &[cairn_store::swap::StoreId],
) -> Vec<(String, u16)> {
    if binds.is_empty() || store_ids.is_empty() {
        return Vec::new();
    }
    let expected: Vec<String> = store_ids.iter().map(|id| format!("{id:?}")).collect();
    binds
        .iter()
        .filter(|(host, port)| {
            cairn_daemon::lifecycle::healthz_json(*port, host)
                .and_then(|payload| {
                    payload
                        .get("store_id")
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .is_some_and(|sid| expected.iter().any(|e| e == &sid))
        })
        .cloned()
        .collect()
}

/// Print stop/restart hints for every daemon bind that served the just-removed store.
fn print_daemon_served_store_hint(serving_binds: &[(String, u16)]) {
    for (host, port) in serving_binds {
        let flags = if host == cairn_daemon::lifecycle::DEFAULT_HOST
            && *port == cairn_daemon::lifecycle::DEFAULT_PORT
        {
            String::new()
        } else if host == cairn_daemon::lifecycle::DEFAULT_HOST {
            format!(" --port {port}")
        } else {
            format!(" --host {host} --port {port}")
        };
        println!(
            "  hint: the cairn daemon was serving this store; run `cairn serve stop{flags}` or `cairn serve restart{flags}`"
        );
    }
}

fn remove_store(ws: &str, full: bool, dry_run: bool) -> bool {
    println!("➜ Graph and knowledge data");
    let workspace = store_paths::resolve_path(Path::new(ws));
    let home = cairn_home_raw();
    let target: Option<(PathBuf, bool)> = if full {
        (home.exists() && home_has_stores(&home)).then_some((home.clone(), true))
    } else {
        let store = home.join(store_paths::store_key(&workspace));
        store.exists().then_some((store, false))
    };

    let covered_dir = target.as_ref().map(|(p, _)| store_paths::resolve_path(p));

    let mut ok = true;
    // Env-overridden CAIRN_DB / CAIRN_KNOWLEDGE outside the covered target directory.
    let ext_db = match std::env::var("CAIRN_DB").ok().filter(|v| !v.is_empty()) {
        Some(raw) => match validate_external_db(&raw, covered_dir.as_deref()) {
            Ok(path) => path,
            Err(reason) => {
                eprintln!("  error: {reason}");
                ok = false;
                None
            }
        },
        None => None,
    };
    let ext_knowledge = match std::env::var("CAIRN_KNOWLEDGE")
        .ok()
        .filter(|v| !v.is_empty())
    {
        Some(raw) => match validate_external_knowledge(&raw, covered_dir.as_deref()) {
            Ok(path) => path,
            Err(reason) => {
                eprintln!("  error: {reason}");
                ok = false;
                None
            }
        },
        None => None,
    };

    if target.is_none() && ext_db.is_none() && ext_knowledge.is_none() {
        if !ok {
            return false;
        }
        if full {
            println!("  (no cairn store found — nothing to remove)");
        } else {
            println!(
                "  (no cairn store found for workspace {} — nothing to remove)",
                workspace.display()
            );
        }
        return true;
    }

    // Probe managed daemons before unlinking `.kg` files so `/healthz` still reports store_id.
    let mut probed_dbs: Vec<(PathBuf, cairn_store::swap::StoreId)> = Vec::new();
    if !dry_run && !full {
        if let Some((ref store_dir, false)) = target {
            let db_file = store_dir.join(".kg");
            if let Some(id) = cairn_store::swap::store_id(&db_file) {
                probed_dbs.push((db_file, id));
            }
        }
        if let Some(ref db_path) = ext_db
            && let Some(id) = cairn_store::swap::store_id(db_path)
        {
            probed_dbs.push((db_path.clone(), id));
        }
    }
    let store_ids: Vec<cairn_store::swap::StoreId> = probed_dbs.iter().map(|(_, id)| *id).collect();
    let serving_binds = if !dry_run && !full && !store_ids.is_empty() {
        let binds = cairn_daemon::lifecycle::managed_daemon_binds();
        daemon_binds_serving_stores(&binds, &store_ids)
    } else {
        Vec::new()
    };

    if let Some((target, whole_home)) = target {
        let label = if whole_home {
            let count = std::fs::read_dir(&target)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|e| {
                            e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                                && is_store_key_name(&e.file_name().to_string_lossy())
                        })
                        .count()
                })
                .unwrap_or(0);
            format!(
                "{} (entire cairn home, {count} workspace(s))",
                target.display()
            )
        } else {
            target.display().to_string()
        };
        let size = crate::cmds_core::human_bytes(dir_size(&target) as f64);
        println!("  removing: {label}");
        println!("  size:     {size}");
        if dry_run {
            println!("  would: rm -rf {}", target.display());
        } else if whole_home && let Err(reason) = validate_cairn_home_for_full_removal(&target) {
            eprintln!("  error: {reason}");
            ok = false;
        } else {
            let _ = std::fs::remove_dir_all(&target);
            if target.exists() {
                println!(
                    "  warning: {} could not be fully removed (check permissions); \
                     leaving it and its registry entry in place",
                    target.display()
                );
                ok = false;
            } else if !whole_home {
                let reg_path = cairn_home_raw().join("workspaces.json");
                if reg_path.exists() && !prune_registry(&reg_path, &workspace) {
                    ok = false;
                }
            }
        }
    }

    if let Some(db_path) = ext_db {
        println!("  removing: {} (CAIRN_DB)", db_path.display());
        if dry_run {
            println!("  would: rm {}", db_path.display());
        } else if let Err(e) = remove_db_and_sidecars(&db_path) {
            println!("  warning: {e}");
            ok = false;
        }
    }

    if let Some(k_path) = ext_knowledge {
        println!("  removing: {} (CAIRN_KNOWLEDGE)", k_path.display());
        if dry_run {
            println!("  would: rm -rf {}", k_path.display());
        } else {
            let _ = std::fs::remove_dir_all(&k_path);
            if k_path.exists() {
                println!(
                    "  warning: {} could not be fully removed (check permissions)",
                    k_path.display()
                );
                ok = false;
            }
        }
    }

    if !dry_run
        && !full
        && !serving_binds.is_empty()
        && probed_dbs.iter().any(|(path, _)| !path.exists())
    {
        print_daemon_served_store_hint(&serving_binds);
    }
    if !dry_run && ok {
        println!("  ✓ done");
    }
    ok
}

fn prune_registry(reg_path: &Path, workspace: &Path) -> bool {
    let key = workspace.to_string_lossy().into_owned();
    if let Err(e) = store_paths::update_registry(|reg| {
        reg.remove(&key);
    }) {
        println!(
            "  warning: registry prune failed ({e}); \
             {} still references the removed store",
            reg_path.display()
        );
        return false;
    }
    true
}

fn remove_binary() {
    println!("➜ cairn binary");
    let Ok(exe) = std::env::current_exe() else {
        println!("  (cannot resolve the running binary)");
        return;
    };
    println!("  binary: {}", exe.display());
    println!("  remove it with the channel that owns it:");
    println!(
        "    uv tool uninstall {WHEEL_PACKAGE} | pipx uninstall {WHEEL_PACKAGE} | cargo uninstall cairn-cli | rm <binary>"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_table_matches_rich_non_tty_shape() {
        let expected = "   Build runs    \n\
                        ┏━━━━━━━┳━━━━━━━┓\n\
                        ┃ kind  ┃ count ┃\n\
                        ┡━━━━━━━╇━━━━━━━┩\n\
                        │ build │     1 │\n\
                        └───────┴───────┘";
        assert_eq!(
            render_table(
                Some("Build runs"),
                &["kind", "count"],
                &[vec!["build".to_string(), "1".to_string()]],
            ),
            expected
        );
        let untitled = "┏━━━━━━━┳━━━━━━━┓\n\
                        ┃ site  ┃ count ┃\n\
                        ┡━━━━━━━╇━━━━━━━┩\n\
                        │ alpha │     2 │\n\
                        └───────┴───────┘";
        assert_eq!(
            render_table(
                None,
                &["site", "count"],
                &[vec!["alpha".into(), "2".into()]]
            ),
            untitled
        );
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
        assert_eq!(epoch_to_display(1_761_704_899.844), "2025-10-29 02:28:19");
    }

    #[test]
    fn format_tokens_table_handles_empty_and_entries() {
        assert!(format_tokens_table(&json!({"entries": [], "token_mode": "chars/4"})).is_none());
        let rendered = format_tokens_table(&json!({
            "token_mode": "chars/4",
            "entries": [{
                "tool_name": "explore",
                "calls": 3,
                "est_req_tokens": 120,
                "est_resp_tokens": 2400,
                "total_tokens": 2520,
                "mean_tokens": 840,
                "truncated_calls": 1
            }]
        }))
        .expect("rendered table");
        assert!(rendered.contains("Token usage (chars/4)"));
        for col in [
            "tool",
            "calls",
            "req tok",
            "resp tok",
            "total tok",
            "mean tok",
            "trunc",
            "explore",
            "2,520",
        ] {
            assert!(rendered.contains(col), "missing {col} in:\n{rendered}");
        }
    }

    #[test]
    fn redact_paths_collapses_absolute_paths() {
        assert_eq!(
            redact_paths("store not found at /tmp/xyz/missing.kg -- run"),
            "store not found at [PATH]/missing.kg -- run"
        );
        assert_eq!(redact_paths("see ~/notes/todo.txt"), "see [PATH]/todo.txt");
        assert_eq!(
            redact_paths("relative paths/data.yml stay"),
            "relative paths/data.yml stay"
        );
        assert_eq!(redact_paths("https://host/p/a"), "https://host/p/a");
        assert_eq!(redact_paths("a/b/c and /x/y"), "a/b/c and [PATH]/y");
        assert_eq!(redact_paths("at /tmp/x/ end"), "at [PATH] end");
    }

    #[test]
    fn privacy_strip_redacts_secrets() {
        assert_eq!(
            privacy::strip_private_data(
                "token = 'ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ012345' and <private>x</private>"
            ),
            "[REDACTED_SECRET] and [REDACTED]"
        );
        assert_eq!(
            privacy::strip_private_data("https://user:pass@example.com/"),
            "https://[REDACTED_SECRET]@example.com/"
        );
    }

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "cairn-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn confirm_answer_maps_lines_and_eof() {
        use ConfirmAnswer as Answer;
        assert_eq!(ConfirmAnswer::from_line(Some("y\n")), Answer::Yes);
        assert_eq!(ConfirmAnswer::from_line(Some("YES\n")), Answer::Yes);
        assert_eq!(ConfirmAnswer::from_line(Some("1\n")), Answer::Yes);
        assert_eq!(ConfirmAnswer::from_line(Some("on\n")), Answer::Yes);
        assert_eq!(ConfirmAnswer::from_line(Some("n\n")), Answer::No);
        assert_eq!(ConfirmAnswer::from_line(Some("no\n")), Answer::No);
        assert_eq!(ConfirmAnswer::from_line(Some("\n")), Answer::No);
        assert_eq!(ConfirmAnswer::from_line(Some("")), Answer::Eof);
        assert_eq!(ConfirmAnswer::from_line(None), Answer::Eof);
    }

    /// SCIP imports write resolution='external' rows: the report's per-language
    /// totals must count them or they contradict `cairn stats`.
    #[test]
    fn report_resolution_counts_external_edges() {
        let dir = temp_dir("report-external");
        std::fs::create_dir_all(&dir).expect("dir");
        let conn = cairn_store::schema::open_initialized(&dir.join("report.kg")).expect("store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) \
                 VALUES ('f', 'r', 'pkg/app.py', 'python');
             INSERT INTO symbols (id, file_id, name, kind) \
                 VALUES ('s', 'f', 'main', 'function');
             INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution, line, column) VALUES
                 ('e1', 's', 's',   'add', 'calls',      'exact',     1, 0),
                 ('e2', 's', NULL, 'np',  'references', 'unresolved', 2, 0),
                 ('e3', 's', NULL, 'np',  'references', 'external',   3, 0);",
        )
        .expect("seed");
        let resolution = report_resolution(Some(&conn));
        let python = &resolution["python"];
        assert_eq!(python["exact"], json!(1));
        assert_eq!(python["unresolved"], json!(1));
        assert_eq!(python["external"], json!(1), "{resolution}");
        assert_eq!(python["total"], json!(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sync over a store whose closure was built must rebuild it: a stale
    /// closure row cannot survive the reindex, or downstream ancestor and
    /// impact queries read pre-edit topology.
    #[test]
    fn sync_rebuilds_a_built_closure_after_reindex() {
        use cairn_build::builder::build_graph;
        use rusqlite::Connection;

        let root = temp_dir("sync-closure");
        let repo = root.join("gitrepo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init", "-q"]);
        std::fs::write(
            repo.join("a.py"),
            "def alpha():\n    return beta()\n\n\ndef beta():\n    return 1\n",
        )
        .expect("a");
        git(&["add", "."]);
        git(&["commit", "-qm", "first"]);
        let db = root.join("store.kg").to_string_lossy().into_owned();
        build_graph(repo.to_str().expect("ws"), &db, None, Some(1)).expect("build");
        {
            let mut conn = Connection::open(&db).expect("open");
            cairn_build::closure::build_transitive_closure(&mut conn, 4).expect("closure");
            conn.execute(
                "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
                 VALUES ('stale-source', 'stale-name', 'stale-target', 1)",
                [],
            )
            .expect("seed stale row");
        }
        std::fs::write(
            repo.join("a.py"),
            "def alpha_two():\n    return beta()\n\n\ndef beta():\n    return 1\n",
        )
        .expect("edit");

        let code = run_sync(SyncArgs {
            workspace: Some(repo.to_string_lossy().into_owned()),
            db: Some(db.clone()),
        });
        assert_eq!(code, ExitCode::SUCCESS);

        let conn = Connection::open(&db).expect("reopen");
        let stale: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transitive_edges WHERE source_id = 'stale-source'",
                [],
                |row| row.get(0),
            )
            .expect("count stale");
        assert_eq!(stale, 0, "the stale closure row survived the sync");
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM transitive_edges", [], |row| {
                row.get(0)
            })
            .expect("count closure");
        assert!(rows > 0, "closure rebuild produced no rows");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upgrade_version_compare_orders_and_prefixes() {
        assert!(is_up_to_date("0.25.2", "0.25.2"));
        assert!(!is_up_to_date("0.25.1", "0.25.2"));
        assert!(is_up_to_date("0.26.0", "0.25.2"));
        assert!(is_up_to_date("v0.25.2", "0.25.2"));
        assert!(is_up_to_date("0.25.2-dev", "0.25.2"));
        assert!(!is_up_to_date("0.9", "0.25.2"));
    }

    #[test]
    fn upgrade_detects_installer_manifest() {
        let dir = temp_dir("upgrade-installer");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            bin.join(INSTALL_MANIFEST),
            r#"{"channel":"install.sh","mode":"release","version":"0.25.0","install_dir":"/opt/cairn/bin","pinned":false}"#,
        )
        .unwrap();
        let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
        assert_eq!(channel.name(), "installer");
        assert!(matches!(
            channel,
            InstallChannel::Installer { ref install_dir, pinned: false, .. }
                if install_dir == "/opt/cairn/bin"
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgrade_detects_uv_pipx_and_venv_markers() {
        let dir = temp_dir("upgrade-venv");
        for (name, marker) in [("uv", "uv-receipt.json"), ("pipx", "pipx_metadata.json")] {
            let venv = dir.join(name);
            let bin = venv.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(venv.join("pyvenv.cfg"), "").unwrap();
            std::fs::write(venv.join(marker), "").unwrap();
            let channel =
                detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
            assert_eq!(channel.name(), name);
        }
        let plain = dir.join("plain");
        let (bin_name, py_name): (&str, &str) = if cfg!(windows) {
            ("Scripts", "python.exe")
        } else {
            ("bin", "python3")
        };
        let bin = plain.join(bin_name);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(plain.join("pyvenv.cfg"), "").unwrap();
        std::fs::write(bin.join(py_name), "").unwrap();
        let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
        assert!(matches!(
            channel,
            InstallChannel::Pip(python) if python == plain.join(bin_name).join(py_name)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgrade_detects_cargo_crates_record() {
        let dir = temp_dir("upgrade-cargo");
        let cargo_home = dir.join(".cargo");
        let bin = cargo_home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("cairn"), "").unwrap();
        std::fs::write(cargo_home.join(".crates.toml"), "cairn-cli v0.25.0:\n").unwrap();
        let channel = detect_channel_at(&bin.join("cairn"), &cargo_home);
        assert_eq!(channel.name(), "cargo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgrade_unknown_when_no_install_markers() {
        let dir = temp_dir("upgrade-unknown");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
        assert!(matches!(channel, InstallChannel::Unknown));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpin_install_manifest_clears_pinned_flag() {
        let dir = temp_dir("unpin-manifest");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest_path = dir.join(INSTALL_MANIFEST);
        std::fs::write(
            &manifest_path,
            r#"{"channel":"install.sh","mode":"release","version":"0.25.8","install_dir":"/opt/cairn/bin","pinned":true}"#,
        )
        .unwrap();
        unpin_install_manifest(&dir).expect("unpin");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(parsed["pinned"], json!(false));
        assert_eq!(parsed["mode"], json!("release"));
        assert_eq!(parsed["install_dir"], json!("/opt/cairn/bin"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_upgrade_channel_returns_failure() {
        let code = upgrade_for_channel(
            "0.25.0",
            "0.25.8",
            Path::new("/usr/local/bin/cairn"),
            &InstallChannel::Unknown,
        );
        assert_eq!(code, ExitCode::FAILURE);
        let hint = upgrade_manual_hint_lines().join("\n");
        assert!(
            hint.contains("Cannot detect how this cairn was installed"),
            "{hint}"
        );
        assert!(hint.contains("uv tool upgrade"), "{hint}");
        assert!(hint.contains("install.sh"), "{hint}");
        assert!(hint.contains("cargo binstall"), "{hint}");
    }

    #[test]
    fn create_unique_temp_dir_allocates_distinct_exclusive_dirs() {
        let a = create_unique_temp_dir("cairn-test-uniq").expect("first");
        let b = create_unique_temp_dir("cairn-test-uniq").expect("second");
        assert_ne!(a, b);
        assert!(a.is_dir());
        assert!(b.is_dir());
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn daemon_is_live_ignores_dead_pidfile() {
        let env = crate::test_env::EnvScope::new("dead-pidfile");
        let cairn_home = env.dir().join(".cairn");
        std::fs::create_dir_all(&cairn_home).unwrap();
        std::fs::write(cairn_home.join("mcp-daemon.pid"), "99999999\n").unwrap();
        std::fs::write(
            cairn_home.join("mcp-daemon-9877.pid"),
            format!("{}\n", std::process::id()),
        )
        .unwrap();
        assert!(!daemon_is_live());
    }

    #[test]
    fn redact_paths_handles_windows_unc_and_spaced_paths() {
        assert_eq!(
            redact_paths(r"store not found at C:\Users\alice\proj\x.rs"),
            "store not found at [PATH]/x.rs"
        );
        assert_eq!(
            redact_paths("at C:/Users/alice/proj/x.rs end"),
            "at [PATH]/x.rs end"
        );
        assert_eq!(
            redact_paths(r#"{"path":"C:\\Users\\alice\\repo\\main.rs"}"#),
            r#"{"path":"[PATH]/main.rs"}"#
        );
        assert_eq!(
            redact_paths(r#"{\"path\":\"C:\\Users\\alice\\repo\\main.rs\"}"#),
            r#"{\"path\":\"[PATH]/main.rs\"}"#
        );
        assert_eq!(
            redact_paths(r#"{"dir":"C:\\Users\\alice\\repo\\"}"#),
            r#"{"dir":"[PATH]"}"#
        );
        assert_eq!(
            redact_paths(r"at C:\Program Files\My App\bin\cairn.exe --help"),
            "at [PATH]/cairn.exe --help"
        );
        assert_eq!(
            redact_paths("in /Users/alice/My Projects/acme/x.rs and /tmp/b/c.py"),
            "in [PATH]/x.rs and [PATH]/c.py"
        );
        assert_eq!(
            redact_paths(r"see \\server\share\dir\file.txt"),
            "see [PATH]/file.txt"
        );
        assert_eq!(
            redact_paths(r#"{"unc":"\\\\server\\share\\dir\\file.txt"}"#),
            r#"{"unc":"[PATH]/file.txt"}"#
        );
        assert_eq!(
            redact_paths("see /a/b.rs and rel/c.rs"),
            "see [PATH]/b.rs and rel/c.rs"
        );
    }

    #[test]
    fn privacy_strip_redacts_json_quoted_and_basic_auth() {
        let token = "x".repeat(32);
        for key in [
            "api_key",
            "x_api_key",
            "access_token",
            "refresh_token",
            "client_secret",
        ] {
            let payload = format!(r#"{{"{key}":"{token}"}}"#);
            let scrubbed = privacy::strip_private_data(&payload);
            assert!(!scrubbed.contains(&token), "{key}: {scrubbed}");
            assert!(scrubbed.contains("[REDACTED_SECRET]"), "{key}: {scrubbed}");
        }
        let basic = "Authorization: Basic dXNlcjpwYXNz";
        let scrubbed_basic = privacy::strip_private_data(basic);
        assert!(!scrubbed_basic.contains("dXNlcjpwYXNz"), "{scrubbed_basic}");
        let json_basic = r#"{"Authorization": "Basic dXNlcjpwYXNz"}"#;
        let scrubbed_json_basic = privacy::strip_private_data(json_basic);
        assert!(
            !scrubbed_json_basic.contains("dXNlcjpwYXNz"),
            "{scrubbed_json_basic}"
        );
    }

    #[test]
    fn validate_cairn_home_guards_against_foreign_and_unsafe_dirs() {
        let env = crate::test_env::EnvScope::new("validate-home");
        let good = env.dir().join("valid-cairn");
        std::fs::create_dir_all(good.join("0123456789abcdef")).unwrap();
        std::fs::write(good.join("workspaces.json"), "{}\n").unwrap();
        std::fs::write(good.join("config.json"), "{}\n").unwrap();
        std::fs::write(good.join("mcp-daemon-9877.pid"), "99999999\n").unwrap();
        std::fs::write(good.join("mcp-daemon-9877.lock"), "").unwrap();
        std::fs::write(good.join("mcp-connect-9877.lock"), "").unwrap();
        // SAFETY: EnvScope holds the env lock and restores CAIRN_HOME on drop.
        unsafe { std::env::set_var("CAIRN_HOME", &good) };
        assert!(validate_cairn_home_for_full_removal(&good).is_ok());

        #[cfg(unix)]
        {
            let link = env.dir().join("symlink-cairn");
            std::os::unix::fs::symlink(&good, &link).unwrap();
            unsafe { std::env::set_var("CAIRN_HOME", &link) };
            assert!(
                validate_cairn_home_for_full_removal(&link).is_err(),
                "symlinked CAIRN_HOME must be refused"
            );
            let with_slash = format!("{}/", link.display());
            unsafe { std::env::set_var("CAIRN_HOME", &with_slash) };
            assert!(
                validate_cairn_home_for_full_removal(Path::new(&with_slash)).is_err(),
                "symlinked CAIRN_HOME with trailing slash must be refused"
            );
        }

        let foreign = env.dir().join("foreign-dir");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("notes.txt"), "keep").unwrap();
        unsafe { std::env::set_var("CAIRN_HOME", &foreign) };
        assert!(validate_cairn_home_for_full_removal(&foreign).is_err());

        unsafe { std::env::set_var("CAIRN_HOME", "relative/path") };
        assert!(validate_cairn_home_for_full_removal(&good).is_err());
    }

    #[test]
    fn remove_daemon_files_deletes_plist_and_log() {
        let dir = temp_dir("daemon-files");
        std::fs::create_dir_all(&dir).unwrap();
        let plist = dir.join("dev.cairn.mcp.plist");
        let log = dir.join("cairn-mcp.log");
        std::fs::write(&plist, "<plist/>").unwrap();
        std::fs::write(&log, "log").unwrap();
        let paths = vec![plist.clone(), log.clone()];
        assert!(remove_daemon_files(&paths, true));
        assert!(plist.exists() && log.exists());
        assert!(remove_daemon_files(&paths, false));
        assert!(!plist.exists() && !log.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cairn_home_raw_is_always_absolute() {
        let _env = crate::test_env::EnvScope::new("abs-home");
        // SAFETY: EnvScope holds the env lock and restores CAIRN_HOME on drop.
        unsafe { std::env::set_var("CAIRN_HOME", "rel-cairn-home") };
        let home = cairn_home_raw();
        assert!(home.is_absolute(), "{home:?}");
        assert!(home.ends_with("rel-cairn-home"), "{home:?}");
    }
}
