//! Per-client uninstallers.

use std::path::Path;

use crate::cli_paths::home_dir;

use super::clients_install::{
    kilo_config_path, omp_agents_dir, omp_mcp_path, opencode_config_path, run_client_command,
    truncate_200, uninstall_bases, uninstall_shared_assets,
};
use super::detect::{hooks_have_cairn, json_has_cairn};
use super::paths_config::{agy_config_path, claude_desktop_config_path, which};
use super::templates::{
    agents_instructions, claude_agent_md, claude_command_md, claude_instructions, omp_agent_md,
    template,
};
use super::uninstall_strip::{
    rm_if_ours, rm_if_ours_any, rm_tree_if_cairn, rmdir_if_empty, strip_hooks_matching, strip_mcp,
    strip_mcp_kilo, strip_mcp_opencode, strip_mcp_zcode,
};
use super::{InstallResult, SLASH_COMMANDS};

fn mcp_remove_user_scope(res: &mut InstallResult) {
    if which("claude").is_none() {
        res.notes.push(
            "NOTE: could not remove a user-scope MCP registration -- the `claude` \
             CLI was not found on PATH."
                .into(),
        );
        return;
    }
    let argv = [
        "claude".to_string(),
        "mcp".to_string(),
        "remove".to_string(),
        "cairn".to_string(),
        "--scope".to_string(),
        "user".to_string(),
    ];
    match run_client_command(&argv, 15) {
        Ok(output) if output.success => res.notes.push(
            "Removed user-scope MCP registration via `claude mcp remove cairn \
             --scope user`."
                .into(),
        ),
        Ok(output) => res.notes.push(format!(
            "WARNING: `claude mcp remove cairn --scope user` exited {}: {}; the \
             registration may remain.",
            output.code,
            truncate_200(&output.message)
        )),
        Err(e) => res.notes.push(format!(
            "WARNING: `claude mcp remove cairn --scope user` failed ({e}); the \
             registration may remain."
        )),
    }
}

pub(super) fn uninstall_claude(ws: &Path, res: &mut InstallResult, scope: &str) {
    for base in uninstall_bases(ws, scope) {
        strip_mcp(&base.join(".mcp.json"), res);
        uninstall_shared_assets(&base, ".claude", "agents", res);
        strip_hooks_matching(&base.join(".claude").join("settings.json"), res);
        rmdir_if_empty(&base.join(".claude"), res);
    }
    if scope == "workspace" || scope == "all" {
        rm_if_ours(&ws.join("CLAUDE.md"), &claude_instructions(), res);
    }
    if scope == "global" || scope == "all" {
        mcp_remove_user_scope(res);
    }
}

pub(super) fn uninstall_claude_desktop(_ws: &Path, res: &mut InstallResult, _scope: &str) {
    strip_mcp(&claude_desktop_config_path(), res);
}

pub(super) fn uninstall_cursor(ws: &Path, res: &mut InstallResult, scope: &str) {
    for base in uninstall_bases(ws, scope) {
        strip_mcp(&base.join(".cursor").join("mcp.json"), res);
        rm_if_ours(
            &base.join(".cursor").join("rules").join("cairn.mdc"),
            &template("cursor/cairn.mdc"),
            res,
        );
        rm_if_ours(
            &base
                .join(".cursor")
                .join("subagents")
                .join("cairn-explorer.json"),
            &template("cursor/cairn-explorer.json"),
            res,
        );
        rm_if_ours(
            &base
                .join(".cursor")
                .join("subagents")
                .join("knowledge-steward.json"),
            &template("cursor/knowledge-steward.json"),
            res,
        );
        strip_hooks_matching(&base.join(".cursor").join("hooks.json"), res);
        rmdir_if_empty(&base.join(".cursor").join("rules"), res);
        rmdir_if_empty(&base.join(".cursor").join("subagents"), res);
        rmdir_if_empty(&base.join(".cursor"), res);
    }
}

pub(super) fn mcp_remove_droid(res: &mut InstallResult) {
    if which("droid").is_none() {
        res.notes.push(
            "NOTE: could not remove the droid MCP registration -- the `droid` CLI \
             was not found on PATH; a registration made through `droid mcp add` \
             may remain."
                .into(),
        );
        return;
    }
    let argv = [
        "droid".to_string(),
        "mcp".to_string(),
        "remove".to_string(),
        "cairn".to_string(),
    ];
    match run_client_command(&argv, 10) {
        Ok(output) if output.success => {
            res.notes
                .push("Removed MCP registration via `droid mcp remove cairn`.".into());
        }
        Ok(output) => res.notes.push(format!(
            "WARNING: `droid mcp remove cairn` exited {}: {}; the registration \
             may remain.",
            output.code,
            truncate_200(&output.message)
        )),
        Err(e) => res.notes.push(format!(
            "WARNING: `droid mcp remove cairn` failed ({e}); the registration \
             may remain."
        )),
    }
}

pub(super) fn uninstall_droid(ws: &Path, res: &mut InstallResult, scope: &str) {
    for base in uninstall_bases(ws, scope) {
        uninstall_shared_assets(&base, ".factory", "droids", res);
        strip_mcp(&base.join(".factory").join("mcp.json"), res);
    }
    mcp_remove_droid(res);
}

pub(super) fn uninstall_zcode(ws: &Path, res: &mut InstallResult, scope: &str) {
    for base in uninstall_bases(ws, scope) {
        let cli_config = base.join(".zcode").join("cli").join("config.json");
        if strip_mcp_zcode(&cli_config, res, false) {
            res.written
                .push(format!("stripped cairn from {}", cli_config.display()));
        }
        let config = base.join(".zcode").join("config.json");
        if strip_mcp_zcode(&config, res, false) {
            res.written
                .push(format!("stripped cairn from {}", config.display()));
        }
        uninstall_shared_assets(&base, ".zcode", "agents", res);
    }
    if scope == "workspace" || scope == "all" {
        rm_if_ours(&ws.join("AGENTS.md"), &agents_instructions(), res);
    }
}

pub(super) fn uninstall_agy(_ws: &Path, res: &mut InstallResult, _scope: &str) {
    strip_mcp(&agy_config_path(), res);
    let agy_skill = home_dir()
        .join(".gemini")
        .join("config")
        .join("skills")
        .join("cairn");
    rm_tree_if_cairn(&agy_skill, res);
    rmdir_if_empty(
        &home_dir().join(".gemini").join("config").join("skills"),
        res,
    );
}

pub(super) fn uninstall_opencode(ws: &Path, res: &mut InstallResult, scope: &str) {
    let scopes: Vec<&str> = if scope == "all" {
        vec!["workspace", "global"]
    } else {
        vec![scope]
    };
    for s in scopes {
        strip_mcp_opencode(&opencode_config_path(ws, s), res);
    }
}

pub(super) fn uninstall_kilo(ws: &Path, res: &mut InstallResult, scope: &str) {
    let scopes: Vec<&str> = if scope == "all" {
        vec!["workspace", "global"]
    } else {
        vec![scope]
    };
    for s in scopes {
        strip_mcp_kilo(&kilo_config_path(ws, s), res);
    }
}

pub(super) fn uninstall_omp(ws: &Path, res: &mut InstallResult, scope: &str) {
    let scopes: Vec<&str> = if scope == "all" {
        vec!["workspace", "global"]
    } else {
        vec![scope]
    };
    for s in scopes {
        strip_mcp(&omp_mcp_path(ws, s), res);
        let agents_dir = omp_agents_dir(ws, s);
        rm_if_ours(
            &agents_dir.join("cairn-explorer.md"),
            &omp_agent_md("cursor/cairn-explorer.json"),
            res,
        );
        rm_if_ours(
            &agents_dir.join("knowledge-steward.md"),
            &omp_agent_md("cursor/knowledge-steward.json"),
            res,
        );
    }
}

fn any_client_installed_in_base(base: &Path, is_home: bool) -> bool {
    let common = base
        .join(".claude")
        .join("skills")
        .join("cairn")
        .join("SKILL.md")
        .exists()
        || hooks_have_cairn(&base.join(".claude").join("settings.json"))
        || json_has_cairn(&base.join(".cursor").join("mcp.json"))
        || base
            .join(".cursor")
            .join("rules")
            .join("cairn.mdc")
            .exists()
        || hooks_have_cairn(&base.join(".cursor").join("hooks.json"))
        || base
            .join(".factory")
            .join("skills")
            .join("cairn")
            .join("SKILL.md")
            .exists()
        || json_has_cairn(&base.join(".factory").join("mcp.json"))
        || base
            .join(".zcode")
            .join("skills")
            .join("cairn")
            .join("SKILL.md")
            .exists()
        || json_has_cairn(&base.join(".zcode").join("config.json"));
    if common {
        return true;
    }
    if is_home {
        json_has_cairn(&base.join(".claude.json"))
            || json_has_cairn(&base.join(".zcode").join("cli").join("config.json"))
            || json_has_cairn(&agy_config_path())
            || base
                .join(".gemini")
                .join("config")
                .join("skills")
                .join("cairn")
                .join("SKILL.md")
                .exists()
            || json_has_cairn(&base.join(".config").join("opencode").join("opencode.json"))
            || json_has_cairn(&base.join(".config").join("kilo").join("kilo.json"))
            || json_has_cairn(&base.join(".omp").join("agent").join("mcp.json"))
    } else {
        json_has_cairn(&base.join(".mcp.json"))
            || json_has_cairn(&base.join("opencode.json"))
            || json_has_cairn(&base.join("kilo.json"))
            || json_has_cairn(&base.join(".omp").join("mcp.json"))
    }
}

pub(super) fn uninstall_cross_tool(
    workspace: &Path,
    scope: &str,
    force_all: bool,
) -> InstallResult {
    let mut res = InstallResult::new("cross-tool");
    let home = home_dir();
    for base in uninstall_bases(workspace, scope) {
        let is_home = base == home;
        if !force_all && any_client_installed_in_base(&base, is_home) {
            res.notes.push(format!(
                "kept shared {}/ (still referenced by another installed client)",
                base.join(".agents").display()
            ));
            continue;
        }
        let agents_dir = base.join(".agents");
        rm_tree_if_cairn(&agents_dir.join("skills").join("cairn"), &mut res);
        for name in SLASH_COMMANDS {
            let raw = template(&format!("commands/{name}.md"));
            let fm = claude_command_md(name);
            rm_if_ours_any(
                &agents_dir.join("commands").join(format!("{name}.md")),
                &[&fm, &raw],
                &mut res,
            );
        }
        rm_if_ours(
            &agents_dir.join("agents").join("cairn-explorer.md"),
            &claude_agent_md("cursor/cairn-explorer.json"),
            &mut res,
        );
        rm_if_ours(
            &agents_dir.join("agents").join("knowledge-steward.md"),
            &claude_agent_md("cursor/knowledge-steward.json"),
            &mut res,
        );
        rmdir_if_empty(&agents_dir.join("commands"), &mut res);
        rmdir_if_empty(&agents_dir.join("agents"), &mut res);
        rmdir_if_empty(&agents_dir.join("skills"), &mut res);
        rmdir_if_empty(&agents_dir, &mut res);
    }
    res
}
