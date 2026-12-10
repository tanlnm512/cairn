//! Agent-integration installer: detection, JSON merges, and per-client installers.

mod clients_install;
mod clients_uninstall;
mod detect;
mod fs_merge;
mod git_hooks;
mod hooks;
mod orchestrate;
mod paths_config;
mod templates;
#[cfg(test)]
mod tests;
mod uninstall_strip;

use std::path::Path;

pub(crate) use clients_install::{TimeoutOutput, spawn_with_timeout};
pub use detect::{
    check_installed, check_installed_for_scope, detect_clients, registration_entry,
    registration_url,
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
pub use orchestrate::{install, uninstall};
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
pub const SLASH_COMMANDS: [&str; 5] = [
    "cairn",
    "cairn-prep",
    "cairn-ship",
    "cairn-audit",
    "cairn-refresh",
];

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

    fn failed_for(&self, path: &Path) -> bool {
        let prefix = format!("{}:", path.display());
        self.failed.iter().any(|f| f.starts_with(&prefix))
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
