//! Uninstall flow for agents, hooks, daemon, stores and binary.

use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value;

use crate::agent_install;
use crate::cmds_agents::{MULTI_PICK_KEYS, print_section_status};
use crate::store_paths;
use crate::{display, ui};

use super::upgrade::WHEEL_PACKAGE;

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
pub(super) enum ConfirmAnswer {
    Yes,
    No,
    Eof,
}

impl ConfirmAnswer {
    /// The prompt decision for one stdin line; None/empty means closed stdin.
    pub(super) fn from_line(line: Option<&str>) -> Self {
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

    let title = if args.dry_run {
        "Cairn Uninstaller (dry run: nothing will be deleted)"
    } else {
        "Cairn Uninstaller"
    };
    println!("{}", ui::heading(title));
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
        match crate::picker::pick("Select components to uninstall:", &items, MULTI_PICK_KEYS) {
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
    if args.dry_run {
        print_closing("Dry run complete, nothing was deleted");
    } else if all_ok {
        print_closing("Uninstall complete");
    } else {
        ui::error("uninstall finished with errors");
    }
    println!();
    println!("{}", ui::heading("Never removed"));
    let never_removed = [
        (
            "CLAUDE.md, AGENTS.md",
            "instruction files (created create-if-absent only)",
        ),
        ("Source code", "your repos are untouched"),
    ];
    for line in ui::rows(&never_removed, 2, display::layout_width()) {
        println!("{line}");
    }
    ui::hint(
        "reinstall with ./scripts/install.sh  (or cargo binstall --git https://github.com/tanlnm512/cairn cairn-cli)",
    );
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn print_closing(text: &str) {
    for line in ui::status(ui::Mark::Ok, text, display::layout_width()) {
        println!("{line}");
    }
}

fn remove_agents(ws: &str, clients: &[String], dry_run: bool, scope: &str) -> bool {
    println!("{}", ui::heading("Agent integrations"));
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
        println!("  would strip cairn wiring (scope: {scope})");
        if names.is_empty() {
            println!("  (no clients detected — nothing to remove)");
            return true;
        }
        for client in names {
            println!("    {client}");
        }
        println!("  would remove cross-tool .agents/ copies (workspace scope)");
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
            ui::warning(&format!("agent uninstall failed: {e}"));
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
                ui::error(err);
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
            ui::error(err);
            ok = false;
        }
    }
    if ok {
        print_section_status(ui::Mark::Ok, "done");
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
    println!("{}", ui::heading("Git hooks"));
    let workspace = store_paths::resolve_path(Path::new(ws));
    let repos = agent_install::discover_hook_repos(&workspace);
    if dry_run {
        println!(
            "  would scan {} {} for git hooks (post-commit + post-checkout)",
            repos.len(),
            ui::plural(repos.len(), "repo", "repos")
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
                ui::warning(&format!(
                    "could not remove git hook {} ({repo})",
                    ui::whole(hook_path.display())
                ));
                ok = false;
            }
        }
    }
    if removed.is_empty() && ok {
        println!("  (none found)");
    } else if !removed.is_empty() {
        print_section_status(
            ui::Mark::Ok,
            &format!("removed from {}: {}", removed.len(), removed.join(", ")),
        );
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
    println!("{}", ui::heading("Daemon"));
    if dry_run {
        let mut files: Vec<PathBuf> = Vec::new();
        for (host, port) in &binds {
            println!(
                "  would stop cairn daemon ({})",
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
            ui::warning(&format!(
                "could not cleanly stop the cairn daemon ({})",
                cairn_daemon::lifecycle::format_host_port(host, *port)
            ));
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
        print_section_status(ui::Mark::Ok, "done");
    }
    ok
}

/// Remove existing daemon files from `paths` (plists, pidfiles, log).
pub(super) fn remove_daemon_files(paths: &[PathBuf], dry_run: bool) -> bool {
    let mut ok = true;
    for path in paths {
        if !path.exists() {
            continue;
        }
        if dry_run {
            println!("  would rm {}", path.display());
            continue;
        }
        match std::fs::remove_file(path) {
            Ok(()) => println!("  removed: {}", path.display()),
            Err(e) => {
                ui::warning(&format!(
                    "could not remove {}: {e}",
                    ui::whole(path.display())
                ));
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
pub(super) fn cairn_home_raw() -> PathBuf {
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
    [".config.json.", ".workspaces.json.", ".mcp-api-key."]
        .iter()
        .any(|prefix| name.starts_with(prefix) && name.ends_with(".tmp"))
        || is_daemon_bind_entry(name)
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
pub(super) fn validate_cairn_home_for_full_removal(home: &Path) -> Result<(), String> {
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
        ui::hint(&format!(
            "the cairn daemon was serving this store; run `cairn serve stop{flags}` or `cairn serve restart{flags}`"
        ));
    }
}

/// A line of the data section; its value is a path or a command, so it is never wrapped.
fn print_data_field(label: &str, value: &str) {
    for line in ui::row(label, value, "removing".len(), 2, None) {
        println!("{line}");
    }
}

fn remove_store(ws: &str, full: bool, dry_run: bool) -> bool {
    println!("{}", ui::heading("Graph and knowledge data"));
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
                ui::error(&reason);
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
                ui::error(&reason);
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
                "{} (entire cairn home, {count} {})",
                target.display(),
                ui::plural(count, "workspace", "workspaces")
            )
        } else {
            target.display().to_string()
        };
        let size = crate::cmds_core::human_bytes(dir_size(&target) as f64);
        print_data_field("removing", &label);
        print_data_field("size", &size);
        if dry_run {
            print_data_field("would", &format!("rm -rf {}", target.display()));
        } else if whole_home && let Err(reason) = validate_cairn_home_for_full_removal(&target) {
            ui::error(&reason);
            ok = false;
        } else {
            let _ = std::fs::remove_dir_all(&target);
            if target.exists() {
                ui::warning(&format!(
                    "{} could not be fully removed (check permissions); \
                     leaving it and its registry entry in place",
                    target.display()
                ));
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
        print_data_field("removing", &format!("{} (CAIRN_DB)", db_path.display()));
        if dry_run {
            print_data_field("would", &format!("rm {}", db_path.display()));
        } else if let Err(e) = remove_db_and_sidecars(&db_path) {
            ui::warning(&e);
            ok = false;
        }
    }

    if let Some(k_path) = ext_knowledge {
        print_data_field(
            "removing",
            &format!("{} (CAIRN_KNOWLEDGE)", k_path.display()),
        );
        if dry_run {
            print_data_field("would", &format!("rm -rf {}", k_path.display()));
        } else {
            let _ = std::fs::remove_dir_all(&k_path);
            if k_path.exists() {
                ui::warning(&format!(
                    "{} could not be fully removed (check permissions)",
                    ui::whole(k_path.display())
                ));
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
        print_section_status(ui::Mark::Ok, "done");
    }
    ok
}

fn prune_registry(reg_path: &Path, workspace: &Path) -> bool {
    let key = workspace.to_string_lossy().into_owned();
    if let Err(e) = store_paths::update_registry(|reg| {
        reg.remove(&key);
    }) {
        ui::warning(&format!(
            "registry prune failed ({e}); {} still references the removed store",
            reg_path.display()
        ));
        return false;
    }
    true
}

fn remove_binary() {
    println!("{}", ui::heading("cairn binary"));
    let Ok(exe) = std::env::current_exe() else {
        println!("  (cannot resolve the running binary)");
        return;
    };
    for line in ui::rows(&[("binary", exe.display().to_string())], 2, None) {
        println!("{line}");
    }
    println!("  remove it with the channel that owns it:");
    println!(
        "    uv tool uninstall {WHEEL_PACKAGE} | pipx uninstall {WHEEL_PACKAGE} | cargo uninstall cairn-cli | rm <binary>"
    );
}
