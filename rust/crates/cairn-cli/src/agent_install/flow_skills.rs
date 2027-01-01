//! Confirmed flows rendered as skills in the `.agents` hub, linked into each installed
//! client's skill folder and recorded in the install manifest.

use std::path::{Path, PathBuf};

use cairn_query::skillgen;
use cairn_query::tools_flow::{self, ConfirmedFlow};
use cairn_query::tools_km::Bundle;
use rusqlite::Connection;

use crate::agent_hooks::hook_child;
use crate::env_vars::env_flag;
use crate::ui;

use super::fs_merge::{link_or_write_file, write_file};
use super::manifest::{self, FLOW_SKILL_PREFIX};
use super::templates::stamped;
use super::{CAIRN_VERSION, InstallCtx, InstallResult, drift};

/// Manifest owner of flow skills: no client install runs as it, so a refresh keeps them.
const OWNER: &str = "flows";
/// Client folders that read skills from `<dir>/skills`; `skills/cairn` there marks an install.
const SKILL_CLIENT_DIRS: [&str; 3] = [".claude", ".factory", ".zcode"];

/// What one sync did, by skill name.
#[derive(Debug, Default)]
pub struct FlowSkillSync {
    pub written: Vec<String>,
    pub stale: Vec<String>,
    pub kept: Vec<String>,
    pub failed: Vec<String>,
}

impl FlowSkillSync {
    /// One line per change, for a command's output.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.rendered().collect();
        out.extend(self.stale.iter().map(|name| {
            let slug = name.trim_start_matches(FLOW_SKILL_PREFIX);
            format!("Flow skill {name} {}", stale_reason(slug))
        }));
        out.extend(self.hand_edited());
        out.extend(
            self.failed
                .iter()
                .map(|f| format!("Flow skill failed: {f}")),
        );
        out
    }

    /// Show the changes of a command: problems go to stderr, except in hook text.
    pub fn print(&self) {
        if hook_child() {
            for line in self.lines() {
                println!("{line}");
            }
            return;
        }
        for line in self.rendered().chain(self.hand_edited()) {
            println!("{line}");
        }
        for name in &self.stale {
            let slug = name.trim_start_matches(FLOW_SKILL_PREFIX);
            ui::warning(&format!("{name} {}", stale_reason(slug)));
        }
        for failure in &self.failed {
            ui::error(&format!("flow skill: {failure}"));
        }
    }

    fn rendered(&self) -> impl Iterator<Item = String> {
        self.written
            .iter()
            .map(|name| format!("Flow skill {name}: rendered .agents/skills/{name}/SKILL.md"))
    }

    fn hand_edited(&self) -> impl Iterator<Item = String> {
        self.kept
            .iter()
            .map(|path| format!("Flow skill kept: {path} was edited by hand"))
    }
}

fn stale_reason(slug: &str) -> String {
    format!("is stale: its code changed past re-deriving; run `cairn story --recheck {slug}`")
}

fn hub_skill(workspace: &Path, name: &str) -> PathBuf {
    workspace
        .join(".agents")
        .join("skills")
        .join(name)
        .join("SKILL.md")
}

/// The flow's skill text when it must be (re)written; None while the one on disk was
/// rendered by this cairn from the same code.
fn rerender(
    conn: &Connection,
    workspace: &Path,
    bundle: &Bundle,
    flow: &ConfirmedFlow,
    on_disk: Option<&str>,
) -> Option<tools_flow::FlowSkill> {
    let meta = on_disk.and_then(skillgen::flow_skill_meta);
    if let Some(meta) = &meta
        && meta.version.as_deref() == Some(CAIRN_VERSION)
        && meta.memory.as_deref() == Some(flow.memory.as_str())
    {
        let fingerprint = tools_flow::flow_fingerprint(conn, workspace, flow).ok()?;
        let same = match &fingerprint {
            Some(now) => !meta.stale && meta.fingerprint.as_ref() == Some(now),
            None => meta.stale,
        };
        if same {
            return None;
        }
    }
    tools_flow::flow_skill(conn, workspace, bundle, flow).ok()
}

/// Render each confirmed flow whose code changed to `.agents/skills/cairn-flow-<slug>/SKILL.md`
/// and link it into installed clients; `changed` limits it to flows touching those files.
pub fn sync_flow_skills(
    workspace: &Path,
    conn: &Connection,
    bundle: &Bundle,
    changed: Option<&[String]>,
) -> FlowSkillSync {
    let mut sync = FlowSkillSync::default();
    let flows = tools_flow::confirmed_flows(bundle);
    let manifest_exists = manifest::manifest_path(workspace).exists();
    let prior = manifest::load(workspace).unwrap_or_default();
    if flows.is_empty() && !prior.files.values().any(|e| e.client == OWNER) {
        return sync;
    }
    let ctx = InstallCtx {
        scope: "workspace".to_string(),
        base: workspace.to_path_buf(),
        force: false,
        dry_run: false,
        copy: false,
        prior,
    };
    let mut res = InstallResult::new(OWNER);
    let clients: Vec<&str> = SKILL_CLIENT_DIRS
        .into_iter()
        .filter(|dir| {
            workspace
                .join(dir)
                .join("skills")
                .join("cairn")
                .symlink_metadata()
                .is_ok()
        })
        .collect();
    for flow in &flows {
        let name = flow.skill_name();
        let hub = hub_skill(workspace, &name);
        let on_disk = std::fs::read_to_string(&hub).ok();
        let in_scope = on_disk.is_none() || changed.is_none_or(|files| flow.touches(files));
        let rendered = if in_scope {
            rerender(conn, workspace, bundle, flow, on_disk.as_deref())
        } else {
            None
        };
        let text = match rendered {
            Some(skill) => {
                let text = stamped(&skill.markdown);
                write_file(&hub, &text, &ctx, &mut res);
                let landed = std::fs::read_to_string(&hub).is_ok_and(|now| now == text);
                if landed && on_disk.as_deref() != Some(text.as_str()) {
                    sync.written.push(name.clone());
                    if skill.stale {
                        sync.stale.push(name.clone());
                    }
                }
                text
            }
            None => {
                if let Some(entry) = ctx.prior.entry(&ctx.base, &hub) {
                    res.own(&ctx, &hub, entry.clone());
                }
                on_disk.unwrap_or_default()
            }
        };
        let target = Path::new("..")
            .join("..")
            .join("..")
            .join(".agents")
            .join("skills")
            .join(&name)
            .join("SKILL.md");
        for dir in &clients {
            let link = workspace
                .join(dir)
                .join("skills")
                .join(&name)
                .join("SKILL.md");
            link_or_write_file(&target, &link, &text, &ctx, &mut res);
        }
    }
    sync.kept = res.kept.clone();
    sync.failed = res.failed.clone();
    if !manifest_exists && drift::predates_manifest(workspace) {
        return sync;
    }
    let version = if manifest_exists {
        ctx.prior.cairn_version.clone()
    } else {
        CAIRN_VERSION.to_string()
    };
    manifest::commit_as(&version, workspace, &ctx.prior, &[], &mut [&mut res], false);
    sync.failed = res.failed;
    sync
}

/// Re-render the skills of confirmed flows whose code changed; a skill write never
/// fails the command that triggered it.
pub fn refresh_flow_skills(
    workspace: &Path,
    db: &str,
    knowledge: &Path,
    changed: Option<&[String]>,
) {
    if env_flag("CAIRN_READ_ONLY") {
        return;
    }
    let Ok(conn) = cairn_store::conn::open_read_only(Path::new(db)) else {
        return;
    };
    let bundle = Bundle::new(knowledge);
    sync_flow_skills(workspace, &conn, &bundle, changed).print();
}

/// Flow skills under `workspace` marked stale: their flow can no longer be re-derived.
pub fn stale_flow_skills(workspace: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(workspace.join(".agents").join("skills")) else {
        return Vec::new();
    };
    let mut stale: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(FLOW_SKILL_PREFIX))
        .filter(|name| {
            std::fs::read_to_string(hub_skill(workspace, name))
                .ok()
                .and_then(|text| skillgen::flow_skill_meta(&text))
                .is_some_and(|meta| meta.stale)
        })
        .collect();
    stale.sort();
    stale
}

/// The daemon's hook after a flow is confirmed over MCP: the sync's report lines.
pub fn flow_skill_hook(conn: &Connection, bundle: &Bundle, workspace: &Path) -> Vec<String> {
    sync_flow_skills(workspace, conn, bundle, None).lines()
}
