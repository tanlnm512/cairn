//! Agent-integration installer: detection, JSON merges, and per-client installers.

mod clients_install;
mod clients_uninstall;
mod detect;
mod drift;
mod flow_skills;
mod fs_merge;
mod git_hooks;
mod hooks;
mod manifest;
mod orchestrate;
mod paths_config;
mod templates;
#[cfg(test)]
mod tests;
mod uninstall_strip;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) use clients_install::{TimeoutOutput, spawn_with_timeout};
pub use detect::{
    check_installed, check_installed_for_scope, detect_clients, registration_entry,
    registration_url,
};
pub use drift::{
    AgentInstall, REFRESH_ALL, REFRESH_WORKSPACE, agent_installs, describe, outdated, refresh_hint,
    session_notice,
};
pub use flow_skills::{
    FlowSkillSync, flow_skill_hook, refresh_flow_skills, stale_flow_skills, sync_flow_skills,
};
pub(crate) use fs_merge::copy_to_backup;
pub use fs_merge::{agents_hub_dir, already_installed};
pub use git_hooks::{
    NO_GIT_REPOS_GUIDANCE, discover_hook_repos, install_git_hooks, uninstall_git_hooks,
};
pub use hooks::{
    broken_cairn_hooks, claude_hook_command, claude_hooks_block, cursor_hooks_json,
    hook_command_binary, hook_command_binary_exists, repair_hooks_value,
};
pub use orchestrate::{install, refresh_clients, uninstall};
pub(crate) use paths_config::which;
pub use paths_config::{
    agy_config_path, agy_mcp_config_json, auth_headers, claude_desktop_config_path, daemon_mcp_url,
    mcp_config_json, opencode_format_mcp_config_json, zcode_mcp_config_json,
};
pub use templates::{
    agents_instructions, claude_agent_md, claude_command_md, claude_instructions, omp_agent_md,
};

/// All supported clients, in display order.
pub const CLIENTS: [&str; 9] = [
    "claude",
    "claude-desktop",
    "cursor",
    "droid",
    "zcode",
    "agy",
    "opencode",
    "kilo",
    "omp",
];

/// Slash commands provided by cairn.
pub const SLASH_COMMANDS: [&str; 6] = [
    "cairn",
    "cairn-prep",
    "cairn-story",
    "cairn-ship",
    "cairn-audit",
    "cairn-refresh",
];

/// The subagent template every client's agent file is rendered from.
const FLOW_ANALYST: &str = "cursor/flow-analyst.json";
const FLOW_ANALYST_MD: &str = "flow-analyst.md";

/// The cairn version stamped into, and recorded for, every file an install writes.
pub const CAIRN_VERSION: &str = env!("CARGO_PKG_VERSION");

const MARKER: &str = "cairn";
const HOOK_ENTRYPOINTS: [&str; 5] = [
    "post_edit",
    "session_end",
    "post_tool_failure",
    "session_start",
    "pre_search",
];

/// Outcome of one client installer run, with written paths and verification verdict.
#[derive(Debug, Default, Clone)]
pub struct InstallResult {
    pub client: String,
    pub written: Vec<String>,
    pub skipped: Vec<String>,
    pub notes: Vec<String>,
    /// Requested changes that failed (`<path or command>: <error>`), also noted in `notes`.
    pub failed: Vec<String>,
    /// Cairn files left in place because they were edited since cairn wrote them.
    pub kept: Vec<String>,
    owned: BTreeMap<String, manifest::Entry>,
    pub verification_status: String,
    pub verification_detail: String,
}

impl InstallResult {
    pub fn new(client: &str) -> Self {
        Self {
            client: client.to_string(),
            verification_status: "skipped".to_string(),
            ..Default::default()
        }
    }

    fn add(&mut self, path: &Path, existed: bool) {
        let rendered = path.to_string_lossy().into_owned();
        if existed {
            self.skipped.push(rendered);
        } else {
            self.written.push(rendered);
        }
    }

    /// Record a write or removal that did not happen, as a failure and a note.
    fn fail(&mut self, action: &str, target: &str, error: &str) {
        self.failed.push(format!("{target}: {error}"));
        self.notes
            .push(format!("FAILED: could not {action} {target}: {error}"));
    }

    /// The manifest owner of the files this result records.
    fn owner(&self) -> &str {
        if self.client == "cross-tool" {
            manifest::SHARED
        } else {
            &self.client
        }
    }

    fn own(&mut self, ctx: &InstallCtx, path: &Path, entry: manifest::Entry) {
        self.owned.insert(manifest::key(&ctx.base, path), entry);
    }

    fn failed_for(&self, path: &Path) -> bool {
        let prefix = format!("{}:", path.display());
        self.failed.iter().any(|f| f.starts_with(&prefix))
    }
}

/// How an install treats files that already exist.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub scope: String,
    /// Overwrite hand-edited and foreign files too.
    pub force: bool,
    pub dry_run: bool,
    pub git_hooks: bool,
    /// Copy hub files into client folders instead of symlinking them.
    pub copy: bool,
}

impl InstallOptions {
    pub fn new(scope: &str) -> Self {
        Self {
            scope: scope.to_string(),
            force: false,
            dry_run: false,
            git_hooks: false,
            copy: false,
        }
    }
}

/// One install run's settings and the manifest it found at its base.
pub(super) struct InstallCtx {
    scope: String,
    base: PathBuf,
    force: bool,
    dry_run: bool,
    copy: bool,
    prior: manifest::Manifest,
}

impl InstallCtx {
    fn new(workspace: &Path, opts: &InstallOptions) -> Self {
        let base = if opts.scope == "global" {
            crate::cli_paths::home_dir()
        } else {
            workspace.to_path_buf()
        };
        let prior = manifest::load(&base).unwrap_or_default();
        Self {
            scope: opts.scope.clone(),
            base,
            force: opts.force,
            dry_run: opts.dry_run,
            copy: opts.copy,
            prior,
        }
    }
}

/// Detection row for one client.
pub struct Detection {
    pub client: &'static str,
    pub detected: bool,
    pub reason: String,
}

/// Detection + install state for every client.
pub struct InstallReport {
    pub detections: Vec<Detection>,
    pub results: Vec<InstallResult>,
    pub cross_tool: Option<InstallResult>,
    /// Repos where a git hook was written (in a dry run: where one would be).
    pub git_hooks_installed: Vec<String>,
    pub git_hooks_error: Option<String>,
    /// Git-hook exceptions and guidance: foreign hooks left in place, no repos found.
    pub git_hooks_notes: Vec<String>,
}
