//! `install-agents` / `uninstall-agents` CLI flow.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cairn_daemon::lifecycle as lc;

use crate::agent_install::{self, Detection, InstallOptions, InstallReport};
use crate::display;
use crate::picker::{self, PickOneOutcome, PickOutcome, PickerItem};
use crate::ui;

pub struct InstallAgentsArgs {
    pub clients: Vec<String>,
    pub workspace: Option<String>,
    pub scope: Option<String>,
    pub force: bool,
    pub dry_run: bool,
    pub git_hooks: bool,
    pub yes: bool,
    pub refresh: bool,
    pub all_workspaces: bool,
    pub copy: bool,
}

pub struct UninstallAgentsArgs {
    pub clients: Vec<String>,
    pub scope: Option<String>,
    pub workspace: Option<String>,
}

pub(crate) const MULTI_PICK_KEYS: &str = "↑↓ move · space toggle · a all · enter ok · esc abort";
pub(crate) const SINGLE_PICK_KEYS: &str = "↑↓ move · enter ok · esc abort";

/// Exit code of a hand-validated usage error, matching clap's convention.
const USAGE_ERROR: u8 = 2;
const INSTALL_SCOPES: [&str; 2] = ["workspace", "global"];
const UNINSTALL_SCOPES: [&str; 3] = ["workspace", "global", "all"];

fn client_choices() -> Vec<String> {
    agent_install::CLIENTS
        .iter()
        .map(|c| c.to_string())
        .chain(std::iter::once("all".to_string()))
        .collect()
}

fn validate_clients(clients: &[String]) -> bool {
    for client in clients {
        if !client_choices().contains(client) {
            ui::error(&format!(
                "Invalid value \"{client}\" for \"--client <CLIENTS>\""
            ));
            return false;
        }
    }
    true
}

fn validate_scope(scope: &Option<String>, allowed: &[&str]) -> bool {
    let Some(scope) = scope else {
        return true;
    };
    if allowed.contains(&scope.as_str()) {
        return true;
    }
    ui::error(&format!(
        "Invalid value \"{scope}\" for \"--scope <SCOPE>\": use {}",
        allowed.join(", ")
    ));
    false
}

/// True when any requested change failed, so the command reports it in its exit code.
fn report_failed(report: &agent_install::InstallReport) -> bool {
    report
        .results
        .iter()
        .chain(report.cross_tool.iter())
        .any(|res| !res.failed.is_empty())
        || report.git_hooks_error.is_some()
}

/// The detected clients with no cairn install per `installed`.
fn not_yet_installed(detected: &[&str], installed: &BTreeMap<String, bool>) -> Vec<String> {
    detected
        .iter()
        .filter(|c| !installed.get(**c).copied().unwrap_or(false))
        .map(|c| c.to_string())
        .collect()
}

/// The installed map the client picker preselects from: `scoped` (the
/// requested scope's files) when `--scope` was given, else `overall`.
fn picker_installed_map<'a>(
    scope: Option<&String>,
    scoped: &'a BTreeMap<String, bool>,
    overall: &'a BTreeMap<String, bool>,
) -> &'a BTreeMap<String, bool> {
    if scope.is_some() { scoped } else { overall }
}

/// Install-agents: wire cairn into AI coding clients; prompts unless --client/--yes.
pub fn run_install(args: InstallAgentsArgs) -> ExitCode {
    if !validate_clients(&args.clients) || !validate_scope(&args.scope, &INSTALL_SCOPES) {
        return ExitCode::from(USAGE_ERROR);
    }
    if args.refresh {
        return run_refresh(&args);
    }
    let ws = crate::store_paths::resolve_workspace(args.workspace.as_deref().map(Path::new));
    let detections = agent_install::detect_clients(&ws);
    let installed_map = agent_install::check_installed(&ws);
    // "Already installed" is judged over the files the requested scope writes.
    let scope_installed =
        agent_install::check_installed_for_scope(&ws, args.scope.as_deref().unwrap_or("workspace"));

    print_detections(&detections, &installed_map);

    let interactive = !args.yes && std::io::stdin().is_terminal();
    let mut scope = args.scope.clone();
    let target_clients: Option<Vec<String>> = if !args.clients.is_empty() {
        Some(args.clients.clone())
    } else {
        let detected_rows: Vec<&Detection> = detections.iter().filter(|d| d.detected).collect();
        let detected: Vec<&str> = detected_rows.iter().map(|d| d.client).collect();
        let not_yet = not_yet_installed(&detected, &scope_installed);
        // Before the scope prompt the overall state is all the picker has;
        // with an explicit --scope it preselects over that scope's files.
        let picker_installed =
            picker_installed_map(args.scope.as_ref(), &scope_installed, &installed_map);
        let not_yet_for_picker = not_yet_installed(&detected, picker_installed);

        if detected.is_empty() {
            print_sentence("No clients detected. Use --client <name> or --client all to force.");
            return ExitCode::SUCCESS;
        }
        if !interactive {
            if args.force {
                print_sentence(&format!(
                    "Installing for: {} (detected; --force overwrites the existing install)",
                    detected.join(", ")
                ));
                Some(detected.iter().map(|c| c.to_string()).collect())
            } else if not_yet.is_empty() {
                print_sentence("All detected clients already have cairn installed for this scope.");
                print_sentence(
                    "Use --refresh to update their files, --force to overwrite, or --client <name> to target a specific one.",
                );
                return ExitCode::SUCCESS;
            } else {
                print_sentence(&format!(
                    "Installing for: {} (detected, not yet installed for this scope)",
                    not_yet.join(", ")
                ));
                Some(not_yet)
            }
        } else {
            match prompt_clients(&detected_rows, picker_installed, &not_yet_for_picker) {
                PromptOutcome::Selected(list) => Some(list),
                PromptOutcome::Empty => {
                    print_sentence(
                        "Nothing selected. Use --client <name> to target a specific client.",
                    );
                    return ExitCode::SUCCESS;
                }
                PromptOutcome::Aborted => {
                    println!("Aborted.");
                    return ExitCode::SUCCESS;
                }
            }
        }
    };

    if target_clients.is_some() && args.clients.is_empty() && scope.is_none() && interactive {
        match prompt_scope() {
            Some(s) => scope = Some(s),
            None => {
                println!("Aborted.");
                return ExitCode::SUCCESS;
            }
        }
    }
    let scope = scope.unwrap_or_else(|| "workspace".to_string());

    let mut force = args.force;
    let mut include_git = args.git_hooks;
    if let Some(targets) = &target_clients
        && args.clients.is_empty()
        && interactive
        && !args.force
        && !args.git_hooks
    {
        let chosen_installed = agent_install::check_installed_for_scope(&ws, &scope);
        let any_installed = targets
            .iter()
            .any(|c| chosen_installed.get(c).copied().unwrap_or(false));
        if !prompt_install_options(&mut force, &mut include_git, any_installed) {
            println!("Aborted.");
            return ExitCode::SUCCESS;
        }
    }

    let opts = InstallOptions {
        scope: scope.clone(),
        force,
        dry_run: args.dry_run,
        git_hooks: include_git,
        copy: args.copy,
    };
    let Ok(report) = agent_install::install(&ws, target_clients.as_deref(), &opts) else {
        return ExitCode::FAILURE;
    };

    // Daemon gate: probe healthz so registrations are traced to a live daemon.
    let url = agent_install::daemon_mcp_url();
    let (port, host) = lc::daemon_bind();
    let target = [
        ("scope", scope.clone()),
        ("MCP server", format!("{url} (URL + key registrations)")),
    ];
    for line in ui::rows(&target, 0, display::layout_width()) {
        println!("{line}");
    }
    // A dry run registers nothing, so it has nothing to trace to a daemon.
    if !args.dry_run
        && !lc::healthz_responds(
            port.unwrap_or(lc::DEFAULT_PORT),
            host.as_deref().unwrap_or(lc::DEFAULT_HOST),
        )
    {
        ui::warning(&format!(
            "daemon at {url} unreachable — run `cairn connect` to start it."
        ));
    }
    println!();

    let targeted: BTreeSet<&str> = report.results.iter().map(|r| r.client.as_str()).collect();
    if targeted.is_empty() {
        print_sentence("Nothing to install. Use --client <name> or --client all.");
        return ExitCode::SUCCESS;
    }

    let installing = format!(
        "Installing for {}{}",
        targeted.iter().copied().collect::<Vec<_>>().join(", "),
        if args.dry_run { " (dry-run)" } else { "" }
    );
    println!("{}", ui::heading(&installing));
    println!();
    print_install_results(&report, &scope);
    if !report.git_hooks_installed.is_empty() {
        println!();
        let verb = if args.dry_run {
            "Would install git hooks in"
        } else {
            "Git hooks installed in"
        };
        println!("{}: {}", verb, report.git_hooks_installed.join(", "));
    }
    print_notes(&report.git_hooks_notes);
    print_problems(&report.git_hooks_notes);
    ui::hint("registrations point at the shared daemon; run `cairn connect` if it is not running.");
    if report_failed(&report) {
        ui::error(CHANGES_FAILED);
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

const CHANGES_FAILED: &str = "some changes failed; see the errors above.";
/// Marks a note of a change that failed.
const FAILED_NOTE: &str = "FAILED: ";
/// Marks a note of an install result that goes to stderr.
const WARNING_NOTE: &str = "warning: ";

fn print_detections(detections: &[Detection], installed_map: &BTreeMap<String, bool>) {
    let columns = ["client", "found", "reason", "cairn"].map(ui::Column::text);
    let rows: Vec<[String; 4]> = detections
        .iter()
        .map(|d| {
            let installed = installed_map.get(d.client).copied().unwrap_or(false);
            [
                d.client.to_string(),
                if d.detected { "yes" } else { "no" }.to_string(),
                d.reason.to_string(),
                if installed {
                    "installed"
                } else {
                    "not installed"
                }
                .to_string(),
            ]
        })
        .collect();
    println!("{}", ui::heading("Clients"));
    for line in ui::table(&columns, &rows, 2) {
        println!("{line}");
    }
    println!();
}

/// A one-line result, wrapped where a width is known.
fn print_sentence(text: &str) {
    for line in ui::wrap(text, 0, display::layout_width()) {
        println!("{line}");
    }
}

/// A status line set under a section heading.
pub(crate) fn print_section_status(mark: ui::Mark, text: &str) {
    let width = display::layout_width().map(|width| width.saturating_sub(2));
    for line in ui::status(mark, text, width) {
        println!("  {line}");
    }
}

fn print_notes(notes: &[String]) {
    for note in notes {
        if !note.starts_with(WARNING_NOTE) && !note.starts_with(FAILED_NOTE) {
            println!("  note: {note}");
        }
    }
}

fn print_problems(notes: &[String]) {
    for note in notes {
        if let Some(failure) = note.strip_prefix(FAILED_NOTE) {
            ui::error(failure);
        } else if let Some(warning) = note.strip_prefix(WARNING_NOTE) {
            ui::warning(warning);
        }
    }
}

/// Per-client and cross-tool sections of an install report.
fn print_install_results(report: &InstallReport, scope: &str) {
    for res in &report.results {
        println!("{}", ui::heading(&res.client));
        print_changes(res);
        let detail = &res.verification_detail;
        if res.verification_status == "pass" {
            print_section_status(ui::Mark::Ok, &format!("verify: PASS ({detail})"));
        } else if res.verification_status == "fail" {
            print_section_status(ui::Mark::Fail, &format!("verify: FAIL — {detail}"));
        }
        print_problems(&res.notes);
        println!();
    }
    if let Some(cross) = &report.cross_tool {
        let loc = if scope == "global" {
            "~/.agents/"
        } else {
            ".agents/"
        };
        println!("{}", ui::heading(&format!("cross-tool ({loc})")));
        print_changes(cross);
        print_problems(&cross.notes);
    }
}

fn print_changes(res: &agent_install::InstallResult) {
    if !res.written.is_empty() {
        println!("  wrote: {}", res.written.len());
        for p in res.written.iter().take(8) {
            println!("    {p}");
        }
        if res.written.len() > 8 {
            println!("    ... and {} more", res.written.len() - 8);
        }
    }
    if !res.skipped.is_empty() {
        println!(
            "  skipped: {} (unchanged or not cairn's)",
            res.skipped.len()
        );
    }
    if !res.kept.is_empty() {
        println!(
            "  kept: {} hand-edited (use --force to overwrite)",
            res.kept.len()
        );
        for p in &res.kept {
            println!("    {p}");
        }
    }
    print_notes(&res.notes);
}

/// Install-agents --refresh: re-run the recorded installs of this workspace
/// (or every indexed one) and the global scope, without prompts.
fn run_refresh(args: &InstallAgentsArgs) -> ExitCode {
    let current = crate::store_paths::resolve_workspace(args.workspace.as_deref().map(Path::new));
    let workspaces: Vec<PathBuf> = if args.all_workspaces {
        crate::store_paths::load_registry()
            .into_keys()
            .map(PathBuf::from)
            .filter(|ws| ws.is_dir())
            .collect()
    } else {
        vec![current.clone()]
    };
    let scopes: Vec<&str> = match args.scope.as_deref() {
        Some(scope) => vec![scope],
        None => vec!["global", "workspace"],
    };
    let mut runs: Vec<(PathBuf, &str)> = Vec::new();
    if scopes.contains(&"global") {
        runs.push((current, "global"));
    }
    if scopes.contains(&"workspace") {
        runs.extend(workspaces.into_iter().map(|ws| (ws, "workspace")));
    }

    let mut refreshed = 0;
    let mut failed = false;
    let mut kept = 0;
    for (ws, scope) in runs {
        let clients = agent_install::refresh_clients(&ws, scope);
        if clients.is_empty() {
            continue;
        }
        refreshed += 1;
        let place = if scope == "global" {
            crate::cli_paths::home_dir()
        } else {
            ws.clone()
        };
        let refreshing = format!(
            "Refreshing {} ({scope}{}): {}",
            place.display(),
            if args.dry_run { ", dry-run" } else { "" },
            clients.join(", ")
        );
        println!("{}", ui::heading(&refreshing));
        println!();
        let opts = InstallOptions {
            scope: scope.to_string(),
            force: args.force,
            dry_run: args.dry_run,
            git_hooks: false,
            copy: args.copy,
        };
        match agent_install::install(&ws, Some(&clients), &opts) {
            Ok(report) => {
                print_install_results(&report, scope);
                println!();
                failed |= report_failed(&report);
                kept += report
                    .results
                    .iter()
                    .chain(report.cross_tool.iter())
                    .map(|r| r.kept.len())
                    .sum::<usize>();
            }
            Err(e) => {
                ui::error(&e);
                failed = true;
            }
        }
    }
    if refreshed == 0 {
        print_sentence(
            "No cairn agent install found to refresh. Run `cairn install-agents` first.",
        );
        return ExitCode::SUCCESS;
    }
    if kept > 0 {
        ui::hint(&format!(
            "kept {kept} hand-edited {}; --force overwrites {} with cairn {}.",
            ui::plural(kept, "file", "files"),
            ui::plural(kept, "it", "them"),
            agent_install::CAIRN_VERSION
        ));
    }
    if failed {
        ui::error(CHANGES_FAILED);
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[derive(Debug, PartialEq)]
enum PromptOutcome {
    Selected(Vec<String>),
    Empty,
    Aborted,
}

fn prompt_clients(
    detected: &[&Detection],
    installed_map: &BTreeMap<String, bool>,
    not_yet: &[String],
) -> PromptOutcome {
    let default_all = not_yet.is_empty();
    let items: Vec<PickerItem> = detected
        .iter()
        .map(|d| {
            let inst = if installed_map.get(d.client).copied().unwrap_or(false) {
                "installed"
            } else {
                "not installed"
            };
            let preselected = default_all || not_yet.iter().any(|c| c == d.client);
            PickerItem::new(
                d.client,
                format!("{} · cairn: {inst}", d.reason),
                preselected,
            )
        })
        .collect();
    match picker::pick(
        "Select clients to install cairn for:",
        &items,
        MULTI_PICK_KEYS,
    ) {
        Some(PickOutcome::Confirmed(indexes)) => {
            let picked: Vec<String> = indexes
                .iter()
                .map(|i| detected[*i].client.to_string())
                .collect();
            if picked.is_empty() {
                return PromptOutcome::Empty;
            }
            println!("Selected: {}", picked.join(", "));
            PromptOutcome::Selected(picked)
        }
        Some(PickOutcome::Aborted) => PromptOutcome::Aborted,
        None => {
            let names: Vec<&str> = detected.iter().map(|d| d.client).collect();
            let fallback_defaults = if default_all {
                names.iter().map(|c| c.to_string()).collect::<Vec<_>>()
            } else {
                not_yet.to_vec()
            };
            prompt_clients_line(
                "Select clients to install cairn for:",
                &names,
                &fallback_defaults,
            )
        }
    }
}

/// Line-based fallback for terminals without interactive rendering.
fn prompt_clients_line(header: &str, detected: &[&str], preselected: &[String]) -> PromptOutcome {
    println!("{header}");
    for (index, client) in detected.iter().enumerate() {
        let mark = if preselected.contains(&client.to_string()) {
            "●"
        } else {
            "○"
        };
        println!("  {mark} {}. {client}", index + 1);
    }
    print!("(numbers or names, comma-separated · 'a' all · enter confirm): ");
    let _ = std::io::stdout().flush();
    let Some(line) = read_line() else {
        return PromptOutcome::Aborted;
    };
    parse_clients_line(&line, detected, preselected)
}

/// The selection a line-mode answer expresses; an empty answer confirms `preselected`.
fn parse_clients_line(line: &str, detected: &[&str], preselected: &[String]) -> PromptOutcome {
    let text = line.trim();
    if text.is_empty() {
        return if preselected.is_empty() {
            PromptOutcome::Empty
        } else {
            PromptOutcome::Selected(preselected.to_vec())
        };
    }
    let mut picked: Vec<String> = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        if token.eq_ignore_ascii_case("a") || token.eq_ignore_ascii_case("all") {
            return PromptOutcome::Selected(detected.iter().map(|c| c.to_string()).collect());
        }
        if let Ok(n) = token.parse::<usize>()
            && (1..=detected.len()).contains(&n)
        {
            picked.push(detected[n - 1].to_string());
        } else if detected.contains(&token) {
            picked.push(token.to_string());
        }
    }
    if picked.is_empty() {
        PromptOutcome::Empty
    } else {
        PromptOutcome::Selected(picked)
    }
}

const INSTALL_SCOPE_ROWS: [(&str, &str); 2] = [
    (
        "workspace",
        "write to ./.agents/, ./.claude/, ./.cursor/ etc. (per-project)",
    ),
    (
        "global",
        "write to ~/.agents/, ~/.claude/, ~/.cursor/ etc. (all projects inherit)",
    ),
];

const UNINSTALL_SCOPE_ROWS: [(&str, &str); 3] = [
    (
        "workspace",
        "remove from ./.agents/, ./.claude/, ./.cursor/ etc.",
    ),
    (
        "global",
        "remove from ~/.agents/, ~/.claude/, ~/.cursor/ etc.",
    ),
    ("all", "remove from both workspace and global configs"),
];

fn prompt_scope() -> Option<String> {
    let items = [
        PickerItem::new("workspace", INSTALL_SCOPE_ROWS[0].1, true),
        PickerItem::new("global", INSTALL_SCOPE_ROWS[1].1, false),
    ];
    match picker::pick_one("Select config scope:", &items, 0, SINGLE_PICK_KEYS) {
        Some(PickOneOutcome::Selected(idx)) => Some(items[idx].label.clone()),
        Some(PickOneOutcome::Aborted) => None,
        None => prompt_scope_line("Config scope:", &INSTALL_SCOPE_ROWS),
    }
}

/// Line-based single-choice prompt over `rows` (value, description); the first
/// row is the default an empty answer confirms.
fn prompt_scope_line(header: &str, rows: &[(&str, &str)]) -> Option<String> {
    println!();
    println!("{header}");
    for (index, (value, detail)) in rows.iter().enumerate() {
        println!("  {}. {value:<9} — {detail}", index + 1);
    }
    let values: Vec<&str> = rows.iter().map(|(value, _)| *value).collect();
    loop {
        print!("Scope [{}]: ", values[0]);
        let _ = std::io::stdout().flush();
        let line = read_line()?;
        match choice_from_line(&line, &values) {
            Some(choice) => return Some(choice),
            None => ui::error(&format!(
                "'{}' is not one of {}.",
                line.trim(),
                values
                    .iter()
                    .map(|v| format!("'{v}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

/// The row a line-mode scope answer selects: empty picks the default, a row
/// number or an exact value picks that row; None when it matches no row.
fn choice_from_line(line: &str, values: &[&str]) -> Option<String> {
    let text = line.trim();
    if text.is_empty() {
        return values.first().map(|v| v.to_string());
    }
    values
        .iter()
        .enumerate()
        .find(|(index, value)| text == **value || text == (index + 1).to_string())
        .map(|(_, value)| value.to_string())
}

const INSTALL_OPTION_ROWS: [(&str, &str); 2] = [
    (
        "Overwrite hand-edited files (--force)",
        "unchanged cairn files are refreshed either way",
    ),
    (
        "Install git hooks",
        "post-commit + post-checkout incremental graph updates",
    ),
];

fn prompt_install_options(force: &mut bool, git_hooks: &mut bool, any_installed: bool) -> bool {
    let items = [
        PickerItem::new(
            INSTALL_OPTION_ROWS[0].0,
            INSTALL_OPTION_ROWS[0].1,
            any_installed,
        ),
        PickerItem::new(INSTALL_OPTION_ROWS[1].0, INSTALL_OPTION_ROWS[1].1, false),
    ];
    match picker::pick("Install options:", &items, MULTI_PICK_KEYS) {
        Some(PickOutcome::Confirmed(indexes)) => {
            *force = indexes.contains(&0);
            *git_hooks = indexes.contains(&1);
            report_install_options(*force, *git_hooks);
            true
        }
        Some(PickOutcome::Aborted) => false,
        None => prompt_install_options_line(force, git_hooks, any_installed),
    }
}

fn report_install_options(force: bool, git_hooks: bool) {
    let mut chosen = Vec::new();
    if force {
        chosen.push("force");
    }
    if git_hooks {
        chosen.push("git-hooks");
    }
    if !chosen.is_empty() {
        println!("Options: {}", chosen.join(", "));
    }
}

/// Line-based fallback for the install-options prompt.
fn prompt_install_options_line(
    force: &mut bool,
    git_hooks: &mut bool,
    any_installed: bool,
) -> bool {
    println!("Install options:");
    for (index, (label, _)) in INSTALL_OPTION_ROWS.iter().enumerate() {
        let mark = if index == 0 && any_installed {
            "●"
        } else {
            "○"
        };
        println!("  {mark} {}. {label}", index + 1);
    }
    loop {
        print!("(numbers, comma-separated · 'n' none · enter confirm): ");
        let _ = std::io::stdout().flush();
        let Some(line) = read_line() else {
            return false;
        };
        match parse_options_line(&line, any_installed.then_some(0)) {
            Some(indexes) => {
                *force = indexes.contains(&0);
                *git_hooks = indexes.contains(&1);
                report_install_options(*force, *git_hooks);
                return true;
            }
            None => ui::error("answer with 1, 2, or 'n'."),
        }
    }
}

/// The option indexes a line-mode answer toggles; an empty answer confirms
/// `default` (None when no option is preselected).
fn parse_options_line(line: &str, default: Option<usize>) -> Option<Vec<usize>> {
    let text = line.trim();
    if text.is_empty() {
        return Some(default.into_iter().collect());
    }
    if text.eq_ignore_ascii_case("n") || text.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut picked = Vec::new();
    for token in text.split(',').map(str::trim) {
        match token {
            "1" | "force" | "overwrite" => picked.push(0),
            "2" | "git-hooks" | "hooks" => picked.push(1),
            _ => return None,
        }
    }
    Some(picked)
}

fn prompt_uninstall_clients(
    detected: &[&Detection],
    installed_map: &BTreeMap<String, bool>,
) -> PromptOutcome {
    let items: Vec<PickerItem> = detected
        .iter()
        .map(|d| {
            let installed = installed_map.get(d.client).copied().unwrap_or(false);
            let inst = if installed {
                "installed"
            } else {
                "not installed"
            };
            PickerItem::new(d.client, format!("{} · cairn: {inst}", d.reason), installed)
        })
        .collect();
    match picker::pick(
        "Select clients to uninstall cairn from:",
        &items,
        MULTI_PICK_KEYS,
    ) {
        Some(PickOutcome::Confirmed(indexes)) => {
            let picked: Vec<String> = indexes
                .iter()
                .map(|i| detected[*i].client.to_string())
                .collect();
            if picked.is_empty() {
                return PromptOutcome::Empty;
            }
            println!("Selected: {}", picked.join(", "));
            PromptOutcome::Selected(picked)
        }
        Some(PickOutcome::Aborted) => PromptOutcome::Aborted,
        None => {
            let names: Vec<&str> = detected.iter().map(|d| d.client).collect();
            let preselected: Vec<String> = names
                .iter()
                .filter(|c| installed_map.get(**c).copied().unwrap_or(false))
                .map(|c| c.to_string())
                .collect();
            prompt_clients_line(
                "Select clients to uninstall cairn from:",
                &names,
                &preselected,
            )
        }
    }
}

fn prompt_uninstall_scope() -> Option<String> {
    let items = [
        PickerItem::new("workspace", UNINSTALL_SCOPE_ROWS[0].1, true),
        PickerItem::new("global", UNINSTALL_SCOPE_ROWS[1].1, false),
        PickerItem::new("all", UNINSTALL_SCOPE_ROWS[2].1, false),
    ];
    match picker::pick_one("Select uninstall scope:", &items, 0, SINGLE_PICK_KEYS) {
        Some(PickOneOutcome::Selected(idx)) => Some(items[idx].label.clone()),
        Some(PickOneOutcome::Aborted) => None,
        None => prompt_scope_line("Uninstall scope:", &UNINSTALL_SCOPE_ROWS),
    }
}

fn read_line() -> Option<String> {
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

/// Uninstall-agents: remove cairn entries from AI client configs, idempotently.
pub fn run_uninstall(args: UninstallAgentsArgs) -> ExitCode {
    if !validate_clients(&args.clients) || !validate_scope(&args.scope, &UNINSTALL_SCOPES) {
        return ExitCode::from(USAGE_ERROR);
    }
    let ws = crate::store_paths::resolve_workspace(args.workspace.as_deref().map(Path::new));
    let interactive = args.clients.is_empty() && std::io::stdin().is_terminal();
    // Without --client the candidates are the detected or installed clients,
    // in the picker and in the non-interactive run alike.
    let (detections, installed_map) = if args.clients.is_empty() {
        (
            agent_install::detect_clients(&ws),
            agent_install::check_installed(&ws),
        )
    } else {
        (Vec::new(), BTreeMap::new())
    };
    let candidates: Vec<&Detection> = detections
        .iter()
        .filter(|d| d.detected || installed_map.get(d.client).copied().unwrap_or(false))
        .collect();
    let target_clients: Option<Vec<String>> = if !args.clients.is_empty() {
        Some(args.clients.clone())
    } else if interactive {
        if candidates.is_empty() {
            None
        } else {
            match prompt_uninstall_clients(&candidates, &installed_map) {
                PromptOutcome::Selected(list) => Some(list),
                PromptOutcome::Empty => {
                    println!("Nothing selected.");
                    return ExitCode::SUCCESS;
                }
                PromptOutcome::Aborted => {
                    println!("Aborted.");
                    return ExitCode::SUCCESS;
                }
            }
        }
    } else {
        Some(candidates.iter().map(|d| d.client.to_string()).collect())
    };

    let scope = if let Some(scope) = args.scope.clone() {
        scope
    } else if interactive {
        let Some(chosen) = prompt_uninstall_scope() else {
            println!("Aborted.");
            return ExitCode::SUCCESS;
        };
        println!("Scope: {chosen}");
        chosen
    } else {
        "workspace".to_string()
    };

    let Ok(report) = agent_install::uninstall(&ws, target_clients.as_deref(), &scope) else {
        return ExitCode::FAILURE;
    };

    let targeted: BTreeSet<&str> = report.results.iter().map(|r| r.client.as_str()).collect();
    if targeted.is_empty() {
        print_sentence(
            "No clients detected or installed to uninstall from. Use --client <name> or --client all.",
        );
        return ExitCode::SUCCESS;
    }

    for res in &report.results {
        println!("{}", ui::heading(&res.client));
        print_removals(res);
        if res.written.is_empty() && res.skipped.is_empty() && res.notes.is_empty() {
            println!("  (nothing to remove)");
        }
        println!();
    }

    if let Some(cross) = &report.cross_tool {
        let loc = match scope.as_str() {
            "global" => "~/.agents/",
            "all" => ".agents/ + ~/.agents/",
            _ => ".agents/",
        };
        println!("{}", ui::heading(&format!("cross-tool ({loc})")));
        print_removals(cross);
    }

    ui::hint("run `cairn hooks uninstall` separately to remove git hooks.");
    if report_failed(&report) {
        ui::error(CHANGES_FAILED);
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn print_removals(res: &agent_install::InstallResult) {
    for p in &res.written {
        println!("  {p}");
    }
    for p in &res.skipped {
        println!("  skipped: {p}");
    }
    print_notes(&res.notes);
    print_problems(&res.notes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_mode_empty_answers_confirm_the_preselection() {
        let detected = ["claude", "cursor", "zcode"];
        let preselected = vec!["cursor".to_string(), "zcode".to_string()];
        assert_eq!(
            parse_clients_line("\n", &detected, &preselected),
            PromptOutcome::Selected(preselected.clone()),
            "enter confirm must confirm the marked rows"
        );
        assert_eq!(parse_clients_line("", &detected, &[]), PromptOutcome::Empty);
        assert_eq!(
            parse_clients_line("1, zcode\n", &detected, &preselected),
            PromptOutcome::Selected(vec!["claude".to_string(), "zcode".to_string()])
        );
        let all = PromptOutcome::Selected(vec![
            "claude".to_string(),
            "cursor".to_string(),
            "zcode".to_string(),
        ]);
        assert_eq!(parse_clients_line("all", &detected, &preselected), all);
        assert_eq!(
            parse_clients_line("nope", &detected, &preselected),
            PromptOutcome::Empty
        );
    }

    #[test]
    fn line_mode_options_and_scope_prompts_confirm_their_defaults() {
        assert_eq!(parse_options_line("", Some(0)), Some(vec![0]));
        assert_eq!(parse_options_line("", None), Some(vec![]));
        assert_eq!(parse_options_line("2, force", Some(0)), Some(vec![1, 0]));
        assert_eq!(parse_options_line("n", Some(0)), Some(vec![]));
        assert_eq!(parse_options_line("bogus", Some(0)), None);

        let uninstall = ["workspace", "global", "all"];
        assert_eq!(
            choice_from_line("", &uninstall),
            Some("workspace".to_string())
        );
        assert_eq!(choice_from_line("3", &uninstall), Some("all".to_string()));
        assert_eq!(
            choice_from_line(" global ", &uninstall),
            Some("global".to_string())
        );
        assert_eq!(choice_from_line("bogus", &uninstall), None);
    }

    #[test]
    fn picker_preselects_from_the_requested_scope_only_when_it_was_given() {
        let map = |pairs: &[(&str, bool)]| {
            pairs
                .iter()
                .map(|(client, installed)| (client.to_string(), *installed))
                .collect::<BTreeMap<String, bool>>()
        };
        let scoped = map(&[("zcode", false), ("claude", true)]);
        let overall = map(&[("zcode", true), ("claude", true)]);
        let detected = ["zcode", "claude"];

        let explicit = picker_installed_map(Some(&"workspace".to_string()), &scoped, &overall);
        assert_eq!(
            not_yet_installed(&detected, explicit),
            vec!["zcode".to_string()],
            "an explicit --scope preselects by that scope's files"
        );
        let prompted = picker_installed_map(None, &scoped, &overall);
        assert!(
            not_yet_installed(&detected, prompted).is_empty(),
            "without --scope the overall state is all the picker has"
        );
    }
}
