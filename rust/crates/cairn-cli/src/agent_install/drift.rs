//! Drift between installed agent files and the running binary, read from the
//! install manifests alone so the session-start hook stays cheap.

use std::path::{Path, PathBuf};

use crate::cli_paths::home_dir;

use super::manifest;

pub const REFRESH_WORKSPACE: &str = "cairn install-agents --refresh";
pub const REFRESH_ALL: &str = "cairn install-agents --refresh --all-workspaces";

/// One agent install: its scope, base directory, and the cairn version its
/// manifest records (None for an install that predates manifests).
#[derive(Debug)]
pub struct AgentInstall {
    pub scope: &'static str,
    pub base: PathBuf,
    pub version: Option<String>,
}

impl AgentInstall {
    fn label(&self) -> String {
        match &self.version {
            Some(v) => format!("{} {v}", self.scope),
            None => format!("{} from before version tracking", self.scope),
        }
    }

    /// Recorded files that no longer hold what cairn wrote.
    pub fn hand_edited(&self) -> Vec<String> {
        manifest::load(&self.base)
            .map(|m| m.hand_edited(&self.base))
            .unwrap_or_default()
    }
}

/// The agent installs for `workspace` and the user's home directory.
pub fn agent_installs(workspace: &Path) -> Vec<AgentInstall> {
    let home = home_dir();
    let mut bases = vec![("global", home.clone())];
    if workspace != home {
        bases.insert(0, ("workspace", workspace.to_path_buf()));
    }
    bases
        .into_iter()
        .filter_map(|(scope, base)| {
            let version = match manifest::load(&base) {
                Some(m) => Some(m.cairn_version),
                None if predates_manifest(&base) => None,
                None => return None,
            };
            Some(AgentInstall {
                scope,
                base,
                version,
            })
        })
        .collect()
}

pub(super) fn predates_manifest(base: &Path) -> bool {
    [".agents", ".claude"]
        .iter()
        .any(|dir| base.join(dir).join("skills/cairn/SKILL.md").exists())
}

/// The installs written by a cairn older than `binary`.
pub fn outdated<'a>(installs: &'a [AgentInstall], binary: &str) -> Vec<&'a AgentInstall> {
    installs
        .iter()
        .filter(|i| i.version.as_deref().is_none_or(|v| older(v, binary)))
        .collect()
}

fn older(installed: &str, binary: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split('.')
            .map(|part| part.split(['-', '+']).next().unwrap_or(""))
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (mut a, mut b) = (parse(installed), parse(binary));
    let width = a.len().max(b.len());
    a.resize(width, 0);
    b.resize(width, 0);
    a < b
}

/// Describe `stale` installs, e.g. "workspace 0.1.0, global 0.1.0".
pub fn describe(stale: &[&AgentInstall]) -> String {
    stale
        .iter()
        .map(|i| i.label())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Session-start context asking the agent to offer a refresh; None when every install is current.
pub fn session_notice(workspace: &Path, binary: &str) -> Option<String> {
    let installs = agent_installs(workspace);
    let stale = outdated(&installs, binary);
    if stale.is_empty() {
        return None;
    }
    Some(format!(
        "cairn: the agent files installed here ({}) are older than the cairn binary ({binary}). \
         Ask the user whether to refresh them before relying on the cairn skill, commands or \
         agents, then run the command they choose:\n\
         - this workspace: `{REFRESH_WORKSPACE}`\n\
         - every indexed workspace: `{REFRESH_ALL}`",
        describe(&stale)
    ))
}

/// Lines telling a person how to refresh the installs older than `binary`; empty when none are.
pub fn refresh_hint(workspace: &Path, binary: &str) -> Vec<String> {
    let installs = agent_installs(workspace);
    let stale = outdated(&installs, binary);
    if stale.is_empty() {
        return Vec::new();
    }
    vec![
        format!(
            "agent files here were written by an older cairn ({}); refresh them:",
            describe(&stale)
        ),
        format!("  {REFRESH_WORKSPACE}                    (this workspace)"),
        format!("  {REFRESH_ALL}   (every indexed workspace)"),
    ]
}
