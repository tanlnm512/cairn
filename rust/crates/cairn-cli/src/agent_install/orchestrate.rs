//! Install and uninstall orchestration across selected clients.

use std::path::Path;

use serde_json::Value;

use super::clients_install::{
    install_agy, install_claude, install_claude_desktop, install_cross_tool, install_cursor,
    install_droid, install_kilo, install_omp, install_opencode, install_zcode, uninstall_bases,
};
use super::clients_uninstall::{
    uninstall_agy, uninstall_claude, uninstall_claude_desktop, uninstall_cross_tool,
    uninstall_cursor, uninstall_droid, uninstall_kilo, uninstall_omp, uninstall_opencode,
    uninstall_zcode,
};
use super::detect::check_installed_for_scope;
use super::detect::{cairn_entry_in, detect_clients, registration_entry, registration_url};
use super::git_hooks::{
    NO_GIT_REPOS_GUIDANCE, NO_HOOKS_WRITTEN_GUIDANCE, apply_git_hooks, discover_hook_repos,
    git_hook_lines, repos_with_hooks,
};
use super::manifest;
use super::{CLIENTS, Detection, InstallCtx, InstallOptions, InstallReport, InstallResult};

type InstallerFn = fn(&Path, &InstallCtx) -> InstallResult;

fn installer_for(client: &str) -> Option<InstallerFn> {
    match client {
        "claude" => Some(install_claude),
        "claude-desktop" => Some(install_claude_desktop),
        "cursor" => Some(install_cursor),
        "droid" => Some(install_droid),
        "zcode" => Some(install_zcode),
        "agy" => Some(install_agy),
        "opencode" => Some(install_opencode),
        "kilo" => Some(install_kilo),
        "omp" => Some(install_omp),
        _ => None,
    }
}

fn uninstaller_for(client: &str) -> Option<fn(&Path, &mut InstallResult, &str)> {
    match client {
        "claude" => Some(uninstall_claude),
        "claude-desktop" => Some(uninstall_claude_desktop),
        "cursor" => Some(uninstall_cursor),
        "droid" => Some(uninstall_droid),
        "zcode" => Some(uninstall_zcode),
        "agy" => Some(uninstall_agy),
        "opencode" => Some(uninstall_opencode),
        "kilo" => Some(uninstall_kilo),
        "omp" => Some(uninstall_omp),
        _ => None,
    }
}

fn resolve_targets(
    clients: Option<&[String]>,
    detections: &[Detection],
) -> Result<Vec<&'static str>, String> {
    match clients {
        Some(list) if !list.is_empty() => {
            for client in list {
                if !CLIENTS.contains(&client.as_str()) && client != "all" {
                    return Err(format!(
                        "Unknown clients: [{client}]. Valid: {} all",
                        CLIENTS.join(" ")
                    ));
                }
            }
            Ok(CLIENTS
                .iter()
                .copied()
                .filter(|c| list.iter().any(|l| l == c || l == "all"))
                .collect())
        }
        _ => Ok(detections
            .iter()
            .filter(|d| d.detected)
            .map(|d| d.client)
            .collect()),
    }
}

pub(super) fn verify_results(results: &mut [InstallResult]) {
    for res in results.iter_mut() {
        let mut entry = None;
        for written in &res.written {
            if let Some(found) = registration_entry(Path::new(written)) {
                entry = Some(found);
                break;
            }
        }
        let Some(entry) = entry else {
            res.notes.push(
                "verification skipped: no file-written MCP registration this run \
                 (CLI-registered or unchanged)"
                    .into(),
            );
            continue;
        };
        let Some(url) = registration_url(&entry) else {
            res.notes
                .push("verification skipped: registration carries no daemon URL to probe".into());
            continue;
        };
        let Some((host, port)) = url_host_port(&url) else {
            res.notes
                .push("verification skipped: registration carries no daemon URL to probe".into());
            continue;
        };
        if cairn_daemon::lifecycle::healthz_responds(port, &host) {
            res.verification_status = "pass".into();
            res.verification_detail = format!("healthz answered at {host}:{port}");
        } else {
            res.verification_status = "fail".into();
            res.verification_detail =
                format!("daemon at {host}:{port} unreachable — run `cairn connect` to start it");
        }
    }
}

pub(super) fn url_host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let default_port = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h, p.parse::<u16>().ok()?)
        }
        _ => (authority, default_port),
    };
    if host.is_empty() {
        return None;
    }
    Some((host.trim_matches(['[', ']']).to_string(), port))
}

fn note_embedded_key(results: &mut [InstallResult]) {
    for res in results.iter_mut() {
        for written in &res.written {
            if let Some(entry) = registration_entry(Path::new(written))
                && entry.get("headers").is_some_and(Value::is_object)
            {
                res.notes.push(embedded_key_note(written, false));
                break;
            }
        }
    }
}

/// Note `path` in `res` when its cairn registration carries the daemon API key.
pub(super) fn note_embedded_key_in(
    path: &Path,
    config: &Value,
    res: &mut InstallResult,
    dry_run: bool,
) {
    let embeds = cairn_entry_in(config)
        .and_then(|entry| {
            entry
                .get("headers")
                .and_then(Value::as_object)
                .map(|headers| !headers.is_empty())
        })
        .unwrap_or(false);
    if embeds {
        res.notes
            .push(embedded_key_note(&path.display().to_string(), dry_run));
    }
}

fn embedded_key_note(path: &str, dry_run: bool) -> String {
    if dry_run {
        format!(
            "warning: {path} would embed the daemon API key; add it to \
             .gitignore before committing the workspace."
        )
    } else {
        format!(
            "warning: {path} embeds the daemon API key; add it to .gitignore \
             before committing the workspace."
        )
    }
}

/// Install selected agent clients, record what they wrote in the install
/// manifest, and verify their registrations.
pub fn install(
    workspace: &Path,
    clients: Option<&[String]>,
    opts: &InstallOptions,
) -> Result<InstallReport, String> {
    let detections = detect_clients(workspace);
    let targets = resolve_targets(clients, &detections)?;
    let dry_run = opts.dry_run;
    let include_git_hooks = opts.git_hooks;
    let ctx = InstallCtx::new(workspace, opts);

    let mut cross = (!targets.is_empty()).then(|| install_cross_tool(workspace, &ctx));

    let mut results: Vec<InstallResult> = Vec::new();
    for client in &targets {
        match installer_for(client) {
            Some(installer) => results.push(installer(workspace, &ctx)),
            None => continue,
        }
    }
    if cross.is_some() {
        let recorded: Vec<&str> = targets
            .iter()
            .copied()
            .filter(|c| *c != "claude-desktop")
            .collect();
        let mut all: Vec<&mut InstallResult> = results.iter_mut().chain(cross.as_mut()).collect();
        manifest::commit(&ctx.base, &ctx.prior, &recorded, &mut all, dry_run);
    }
    if !dry_run {
        verify_results(&mut results);
        note_embedded_key(&mut results);
    }

    let mut git_installed = Vec::new();
    let mut git_error = None;
    let mut git_notes = Vec::new();
    if include_git_hooks && !targets.is_empty() {
        let repos = discover_hook_repos(workspace);
        if repos.is_empty() {
            let guidance = NO_GIT_REPOS_GUIDANCE.to_string();
            git_notes.push(if dry_run {
                format!("[dry-run] {guidance}")
            } else {
                guidance
            });
        } else {
            match apply_git_hooks(&repos, dry_run) {
                Ok(outcomes) => {
                    git_installed = repos_with_hooks(&outcomes);
                    let (kept, blocking) = git_hook_lines(&outcomes);
                    git_notes = kept;
                    if git_installed.is_empty() && blocking.is_empty() {
                        git_notes.push(NO_HOOKS_WRITTEN_GUIDANCE.to_string());
                    }
                    let mark = if dry_run { "warning" } else { "FAILED" };
                    git_notes.extend(blocking.iter().map(|cause| format!("{mark}: {cause}")));
                    if !blocking.is_empty() && !dry_run {
                        git_error = Some(format!(
                            "{} of {} {} received no cairn git hooks",
                            blocking.len(),
                            repos.len(),
                            crate::ui::plural(repos.len(), "repo", "repos")
                        ));
                    }
                }
                Err(e) => git_error = Some(format!("git hooks skipped — {e}")),
            }
        }
    }
    if let Some(e) = &git_error {
        crate::ui::warning(e);
    }

    Ok(InstallReport {
        detections,
        results,
        cross_tool: cross,
        git_hooks_installed: git_installed,
        git_hooks_error: git_error,
        git_hooks_notes: git_notes,
    })
}

/// Remove cairn entries for the install scope; the operation is idempotent.
pub fn uninstall(
    workspace: &Path,
    clients: Option<&[String]>,
    scope: &str,
) -> Result<InstallReport, String> {
    let detections = detect_clients(workspace);
    let targets = resolve_targets(clients, &detections)?;
    let mut results = Vec::new();
    for client in &targets {
        let mut res = InstallResult::new(client);
        if let Some(uninstaller) = uninstaller_for(client) {
            uninstaller(workspace, &mut res, scope);
        }
        results.push(res);
    }
    let force_all = clients.is_some_and(|list| list.iter().any(|c| c == "all"));
    let cross = (!targets.is_empty()).then(|| uninstall_cross_tool(workspace, scope, force_all));
    for base in uninstall_bases(workspace, scope) {
        manifest::forget(&base, &targets);
    }
    Ok(InstallReport {
        detections,
        results,
        cross_tool: cross,
        git_hooks_installed: Vec::new(),
        git_hooks_error: None,
        git_hooks_notes: Vec::new(),
    })
}

/// The clients to refresh for `scope`: those its manifest records, else those
/// whose cairn files an install from before manifests left behind.
pub fn refresh_clients(workspace: &Path, scope: &str) -> Vec<String> {
    let base = InstallCtx::new(workspace, &InstallOptions::new(scope)).base;
    if let Some(recorded) = manifest::load(&base).filter(|m| !m.clients.is_empty()) {
        return recorded.clients.into_iter().collect();
    }
    // agy's config is global only, so a workspace refresh must not relink it.
    check_installed_for_scope(workspace, scope)
        .into_iter()
        .filter(|(client, installed)| {
            *installed && client != "claude-desktop" && (scope == "global" || client != "agy")
        })
        .map(|(client, _)| client)
        .collect()
}
