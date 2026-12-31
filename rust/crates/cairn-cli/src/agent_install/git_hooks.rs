//! Git hook discovery, rendering, install, and removal.

use std::path::{Path, PathBuf};

use crate::cli_paths::home_dir;

use super::fs_merge::write_agent_file;
use super::hooks::{cairn_for_hooks, shell_quote};

/// Top-level repo records under `workspace`: (repo_id, root); the workspace
/// root itself when it is the only repository.
pub fn discover_hook_repos(workspace: &Path) -> Vec<(String, PathBuf)> {
    const SKIP_DIRS: [&str; 15] = [
        ".git",
        ".venv",
        "venv",
        "node_modules",
        "__pycache__",
        ".tox",
        "dist",
        "build",
        "target",
        ".mypy_cache",
        ".pytest_cache",
        ".ruff_cache",
        "site-packages",
        ".knowledge",
        ".cairn",
    ];
    let Ok(root_meta) = std::fs::metadata(workspace) else {
        return Vec::new();
    };
    if !root_meta.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(workspace) else {
        return Vec::new();
    };
    let mut top: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter(|e| !SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
        .filter(|e| e.path().join(".git").exists())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    top.sort();
    if !top.is_empty() {
        return top;
    }
    if workspace.join(".git").exists() {
        let name = workspace
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| workspace.to_string_lossy().into_owned());
        return vec![(name, workspace.to_path_buf())];
    }
    Vec::new()
}

/// Note for a repo whose effective `core.hooksPath` comes from outside it:
/// workspace-specific scripts must not land in a directory every repo runs.
pub(super) const SHARED_HOOKS_PATH: &str = "core.hooksPath is set outside the repository; cairn does not install into a shared hooks directory";
/// Note for a directory that carries a `.git` entry without being a work tree root.
pub(super) const NOT_A_REPO: &str = "not a git repository root; no hooks installed";
/// Note when git cannot say where the hooks run and no `.git/hooks` exists.
const UNRESOLVED_HOOKS_DIR: &str = "git could not resolve the hooks directory; no hooks installed";

/// What git reports about the hooks of the work tree at a path.
enum HooksDir {
    /// git named the directory.
    Resolved(PathBuf),
    /// git answered, but for a work tree rooted elsewhere.
    ForeignRoot,
    /// git could not answer.
    Unknown,
}

/// The directory git runs `repo_root`'s hooks from, as git itself resolves it
/// (`core.hooksPath`, worktrees, submodules); `.git/hooks` only when git cannot
/// answer. Err carries the reason nothing is written there.
fn repo_hooks_dir(repo_root: &Path) -> Result<PathBuf, &'static str> {
    match git_hooks_dir(repo_root) {
        HooksDir::Resolved(dir) => {
            if hooks_path_set_outside_repo(repo_root) {
                Err(SHARED_HOOKS_PATH)
            } else {
                Ok(dir)
            }
        }
        HooksDir::ForeignRoot => Err(NOT_A_REPO),
        HooksDir::Unknown => {
            let git = repo_root.join(".git");
            if git.is_dir() {
                Ok(git.join("hooks"))
            } else {
                Err(UNRESOLVED_HOOKS_DIR)
            }
        }
    }
}

fn git_hooks_dir(repo_root: &Path) -> HooksDir {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel", "--git-path", "hooks"])
        .current_dir(repo_root)
        .output();
    let Ok(output) = output else {
        return HooksDir::Unknown;
    };
    if !output.status.success() {
        return HooksDir::Unknown;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let (Some(toplevel), Some(resolved)) = (lines.next(), lines.next()) else {
        return HooksDir::Unknown;
    };
    match (Path::new(toplevel).canonicalize(), repo_root.canonicalize()) {
        (Ok(root), Ok(expected)) if root == expected => {}
        _ => return HooksDir::ForeignRoot,
    }
    let resolved = PathBuf::from(resolved);
    HooksDir::Resolved(if resolved.is_absolute() {
        resolved
    } else {
        repo_root.join(resolved)
    })
}

/// True when `core.hooksPath` takes effect in `repo_root` without being set by
/// the repository's own config (local or worktree).
fn hooks_path_set_outside_repo(repo_root: &Path) -> bool {
    let set = |scope: &[&str]| git_config(repo_root, scope).is_some();
    set(&[]) && !set(&["--local"]) && !set(&["--worktree"])
}

/// `git config <scope> --get core.hooksPath` in `repo_root`; None when unset
/// or unreadable.
fn git_config(repo_root: &Path, scope: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("config")
        .args(scope)
        .args(["--get", "core.hooksPath"])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// The home path embedded in git hooks: forward slashes on Windows, where the
/// hook runs under git's sh and every native path would otherwise carry a
/// backslash the unsafe-embed check must reject.
fn hook_home() -> Result<String, String> {
    let home = crate::store_paths::current_cairn_home()
        .display()
        .to_string();
    let embed = if cfg!(windows) {
        home.replace('\\', "/")
    } else {
        home
    };
    if embed
        .chars()
        .any(|c| matches!(c, '$' | '`' | '"' | '\\' | '\r' | '\n'))
    {
        return Err(format!(
            "CAIRN_HOME ({embed}) contains characters unsafe to embed in a git hook; \
             use a path without $ ` \" \\ or newlines, or unset CAIRN_HOME"
        ));
    }
    Ok(embed)
}

fn render_hook(template: &str, repo: &str) -> String {
    let rendered = template
        .replace("{cairn}", &shell_quote(&cairn_for_hooks()))
        .replace("{repo}", repo);
    let default = home_dir().join(".cairn");
    if crate::store_paths::current_cairn_home() == crate::store_paths::resolve_path(&default) {
        return rendered;
    }
    let Ok(home) = hook_home() else {
        return rendered;
    };
    let (shebang, rest) = rendered.split_once('\n').unwrap_or((&rendered, ""));
    format!("{shebang}\nexport CAIRN_HOME=\"{home}\"\n{rest}")
}

const POST_COMMIT_TEMPLATE: &str = r#"#!/bin/bash
# Auto-generated by cairn (cairn hooks install)
# Runs an incremental graph update over the committed range after every commit.
# cairn resolves the central store for this workspace from cwd (ancestor walk);
# when the store home is not the default, the export line above pins it for
# this script.
prev=$(git rev-parse -q --verify 'HEAD@{1}')
if [ -n "$prev" ]; then
  range="${prev}..HEAD"
else
  range="$(git hash-object -t tree /dev/null)..HEAD"
fi
{cairn} sync --repo "{repo}" --diff-ref "$range" > /dev/null 2>&1 &
"#;

const POST_CHECKOUT_TEMPLATE: &str = r#"#!/bin/bash
# Auto-generated by cairn (cairn hooks install)
# Runs an incremental graph update over the checked-out range on branch
# switches. cairn resolves the central store for this workspace from cwd
# (ancestor walk); when the store home is not the default, the export line
# above pins it for this script.
if [ "$3" = "1" ]; then
  {cairn} sync --repo "{repo}" --diff-ref "$1..$2" > /dev/null 2>&1 &
fi
"#;

fn is_cairn_managed_hook(hook_path: &Path) -> bool {
    std::fs::read_to_string(hook_path)
        .map(|text| text.contains("# Auto-generated by cairn (cairn hooks install)"))
        .unwrap_or(false)
}

/// Guidance shown when `hooks install` finds no git repositories.
pub const NO_GIT_REPOS_GUIDANCE: &str = "No git repositories found in this workspace — run `git init` in your \
repository root first; cairn installs its git hooks where each repository runs them from (its own \
.git/hooks, or a core.hooksPath the repository itself sets).";

/// Guidance shown when every discovered hook is a user's own.
pub(super) const NO_HOOKS_WRITTEN_GUIDANCE: &str =
    "No hooks installed; existing non-cairn hooks were left untouched";

/// The git hooks cairn manages, with their script templates.
const GIT_HOOKS: [(&str, &str); 2] = [
    ("post-commit", POST_COMMIT_TEMPLATE),
    ("post-checkout", POST_CHECKOUT_TEMPLATE),
];

/// One repo's git-hook outcome: hooks written (planned, in a dry run), hooks
/// left in place because a non-cairn file owns the slot, failed writes, and
/// the reason the whole repo was skipped.
#[derive(Debug, Default, Clone)]
pub(super) struct GitHookOutcome {
    repo: String,
    pub(super) written: Vec<String>,
    pub(super) kept_foreign: Vec<String>,
    pub(super) failed: Vec<String>,
    pub(super) skipped: Option<&'static str>,
}

/// Install post-commit/post-checkout hooks; returns repos where at least one hook was written.
/// Foreign hooks left in place print on stdout; skipped or failed repos return as `Err`.
pub fn install_git_hooks(repos: &[(String, PathBuf)]) -> Result<Vec<String>, String> {
    let outcomes = apply_git_hooks(repos, false)?;
    let (kept, blocking) = git_hook_lines(&outcomes);
    for line in kept {
        println!("{line}");
    }
    if !blocking.is_empty() {
        return Err(blocking.join("\n"));
    }
    Ok(repos_with_hooks(&outcomes))
}

/// Write (or, when `dry_run`, only plan) the managed hooks in every repo;
/// Err carries the guard reason.
pub(super) fn apply_git_hooks(
    repos: &[(String, PathBuf)],
    dry_run: bool,
) -> Result<Vec<GitHookOutcome>, String> {
    for (repo, _) in repos {
        if !repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        {
            return Err(format!(
                "Invalid repo name (security: shell-injection guard): {}",
                crate::ui::whole(format!("{repo:?}"))
            ));
        }
    }
    hook_home()?; // refuse the whole install when home cannot be embedded safely
    let mut outcomes = Vec::new();
    for (repo, root) in repos {
        let mut outcome = GitHookOutcome {
            repo: repo.clone(),
            ..Default::default()
        };
        let hooks_dir = match repo_hooks_dir(root) {
            Ok(dir) => dir,
            Err(reason) => {
                outcome.skipped = Some(reason);
                outcomes.push(outcome);
                continue;
            }
        };
        for (hook_name, template) in GIT_HOOKS {
            let hook_path = hooks_dir.join(hook_name);
            if hook_path.exists() && !is_cairn_managed_hook(&hook_path) {
                outcome.kept_foreign.push(hook_name.to_string());
                continue;
            }
            if dry_run {
                outcome.written.push(hook_name.to_string());
                continue;
            }
            match write_git_hook(&hook_path, &render_hook(template, repo)) {
                Ok(()) => outcome.written.push(hook_name.to_string()),
                Err(e) => outcome.failed.push(format!("{hook_name}: {e}")),
            }
        }
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

/// Write a hook script atomically and give it the exec bits git requires.
fn write_git_hook(hook_path: &Path, content: &str) -> std::io::Result<()> {
    write_agent_file(hook_path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(hook_path)?.permissions();
        perms.set_mode(perms.mode() | 0o111);
        std::fs::set_permissions(hook_path, perms)?;
    }
    Ok(())
}

pub(super) fn repos_with_hooks(outcomes: &[GitHookOutcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter(|o| !o.written.is_empty())
        .map(|o| o.repo.clone())
        .collect()
}

/// Per-repo lines of one git-hook pass: `(kept, blocking)`, where `kept`
/// lists foreign hooks left in place and `blocking` the repos that received
/// no cairn hook (skipped, or a write that failed).
pub(super) fn git_hook_lines(outcomes: &[GitHookOutcome]) -> (Vec<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut blocking = Vec::new();
    for outcome in outcomes {
        if let Some(reason) = outcome.skipped {
            blocking.push(format!("{}: {reason}", outcome.repo));
            continue;
        }
        for hook in &outcome.kept_foreign {
            kept.push(format!(
                "{}: left {hook} untouched (existing non-cairn hook)",
                outcome.repo
            ));
        }
        for failure in &outcome.failed {
            blocking.push(format!("{}: failed to write {failure}", outcome.repo));
        }
    }
    (kept, blocking)
}

/// Remove cairn-managed post-commit/post-checkout hooks; user hooks stay.
pub fn uninstall_git_hooks(repos: &[(String, PathBuf)]) -> Vec<String> {
    let mut removed = Vec::new();
    for (repo, root) in repos {
        let Ok(hooks_dir) = repo_hooks_dir(root) else {
            continue;
        };
        let mut touched = false;
        for (hook_name, _) in GIT_HOOKS {
            let hook_path = hooks_dir.join(hook_name);
            if is_cairn_managed_hook(&hook_path) && std::fs::remove_file(&hook_path).is_ok() {
                touched = true;
            }
        }
        if touched {
            removed.push(repo.clone());
        }
    }
    removed
}
