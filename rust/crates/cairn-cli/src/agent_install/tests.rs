use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[cfg(unix)]
use super::clients_install::install_opencode;
use super::clients_install::{install_claude, install_cursor, install_zcode};
use super::clients_uninstall::mcp_remove_droid;
use super::detect::{
    check_installed, check_installed_for_scope, detect_clients, hooks_have_cairn, json_has_cairn,
    registration_entry, registration_url,
};
use super::fs_merge::{already_installed, deep_merge, merge_json_file};
use super::git_hooks::{
    NO_GIT_REPOS_GUIDANCE, NOT_A_REPO, SHARED_HOOKS_PATH, apply_git_hooks, discover_hook_repos,
    git_hook_lines, install_git_hooks, uninstall_git_hooks,
};
use super::hooks::{
    broken_cairn_hooks, cairn_for_hooks, claude_hook_command, claude_hooks_block,
    cursor_hooks_json, entry_entrypoints, hook_command_binary, hook_command_binary_exists,
    repair_hooks_value, shell_quote,
};
use super::orchestrate::{install, uninstall, url_host_port, verify_results};
use super::paths_config::{
    auth_headers, daemon_mcp_url, mcp_config_json, opencode_format_mcp_config_json,
    zcode_mcp_config_json,
};
#[cfg(unix)]
use super::spawn_with_timeout;
use super::templates::{
    GENERATED_MARKER, agents_instructions, claude_agent_md, claude_command_md, claude_instructions,
    has_marker_line, instructions_body, omp_agent_md, stamped, subagent_def,
};
#[cfg(unix)]
use super::uninstall_strip::strip_mcp;
use super::uninstall_strip::{rm_if_ours, strip_hooks_matching};
use super::{CLIENTS, InstallCtx, InstallOptions, InstallResult};

use crate::agent_templates;

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("cairn-agents-{}-{nanos}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// `body`'s value with `dir` read-only; None when the runner may write
/// there anyway (a privileged user), restoring the mode either way.
#[cfg(unix)]
fn read_only_result<T>(dir: &Path, body: impl FnOnce() -> T) -> Option<T> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).expect("read-only dir");
    let value = body();
    let refused = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(".probe"))
        .is_err();
    let _ = std::fs::remove_file(dir.join(".probe"));
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).expect("restore");
    refused.then_some(value)
}

#[test]
fn subagent_templates_only_name_catalog_tools() {
    let catalog: Vec<String> = cairn_daemon::tools::catalog()
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect();
    let sub = subagent_def("cursor/flow-analyst.json");
    let tools = sub["tools"].as_array().expect("tools array");
    let unknown: Vec<&str> = tools
        .iter()
        .filter_map(Value::as_str)
        .filter(|name| !catalog.iter().any(|known| known == name))
        .collect();
    assert!(unknown.is_empty(), "{unknown:?}");
    let rendered = claude_agent_md("cursor/flow-analyst.json");
    let tools_line = rendered
        .lines()
        .find(|line| line.starts_with("tools: "))
        .expect("tools line");
    for writer in ["Write", "Edit", "Bash", "record_memory", "generate_flow"] {
        assert!(!tools_line.contains(writer), "{tools_line}");
    }
}

fn write_config(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(
        path,
        format!("{}\n", serde_json::to_string_pretty(value).expect("json")),
    )
    .expect("write config");
}

fn read_config(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read config"))
        .expect("parse config")
}

#[test]
fn deep_merge_preserves_user_keys_and_replaces_the_cairn_server() {
    let existing = json!({
        "other": {"keep": true},
        "mcpServers": {"user-server": {"command": "x"}},
    });
    let addition = json!({"mcpServers": {"cairn": {"type": "http", "url": "u"}}});
    let merged = deep_merge(
        existing.as_object().expect("obj").clone(),
        addition.as_object().expect("obj").clone(),
        "mcpServers",
    );
    assert_eq!(merged["other"]["keep"], json!(true));
    assert_eq!(merged["mcpServers"]["user-server"]["command"], json!("x"));
    assert_eq!(merged["mcpServers"]["cairn"]["url"], json!("u"));

    // A second cairn entry replaces (does not duplicate).
    let addition2 = json!({"mcpServers": {"cairn": {"type": "http", "url": "u2"}}});
    let merged2 = deep_merge(
        Value::Object(merged.clone())
            .as_object()
            .expect("obj")
            .clone(),
        addition2.as_object().expect("obj").clone(),
        "mcpServers",
    );
    assert_eq!(merged2["mcpServers"]["cairn"]["url"], json!("u2"));
}

#[test]
fn zcode_merge_moves_the_server_under_mcp_dot_servers() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let existing = json!({
        "mcpServers": {"cairn": {"url": "stale"}},
        "mcp": {"servers": {"user": {"command": "u"}}},
    });
    let addition = zcode_mcp_config_json();
    let merged = deep_merge(
        existing.as_object().expect("obj").clone(),
        addition.as_object().expect("obj").clone(),
        "zcode",
    );
    assert_eq!(
        merged["mcp"]["servers"]["cairn"]["url"],
        daemon_mcp_url_for_test()
    );
    assert_eq!(
        merged["mcp"]["servers"]["cairn"]["protocolVersion"],
        json!("legacy")
    );
    assert!(merged["mcp"]["servers"]["user"]["command"] == json!("u"));
    // The stale top-level cairn-stamped mcpServers entry is dropped; user servers stay.
    assert!(merged.get("mcpServers").is_none());
}

fn daemon_mcp_url_for_test() -> Value {
    Value::String(daemon_mcp_url())
}

#[test]
fn zcode_already_installed_treats_pin_drift_as_not_installed() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let new = zcode_mcp_config_json().as_object().expect("obj").clone();
    let unpinned = json!({
        "mcp": {"servers": {"cairn": {"type": "http", "url": daemon_mcp_url()}}},
    });
    let pinned = json!({
        "mcp": {"servers": {"cairn": {"type": "http", "url": daemon_mcp_url(), "protocolVersion": "legacy"}}},
    });
    assert!(!already_installed(
        unpinned.as_object().expect("obj"),
        &new,
        "zcode"
    ));
    assert!(already_installed(
        pinned.as_object().expect("obj"),
        &new,
        "zcode"
    ));
}

#[test]
fn already_installed_url_comparison_detects_moved_daemons() {
    let entry = json!({"type": "http", "url": "http://127.0.0.1:9876/mcp"});
    let existing = json!({"mcpServers": {"cairn": entry}});
    let same =
        json!({"mcpServers": {"cairn": {"type": "http", "url": "http://127.0.0.1:9876/mcp"}}});
    assert!(already_installed(
        existing.as_object().expect("o"),
        same.as_object().expect("o"),
        "mcpServers"
    ));
    let moved =
        json!({"mcpServers": {"cairn": {"type": "http", "url": "http://127.0.0.1:9999/mcp"}}});
    assert!(!already_installed(
        existing.as_object().expect("o"),
        moved.as_object().expect("o"),
        "mcpServers"
    ));
    // A rotated key reads as not-installed so the reinstall rewrites it.
    let keyed_existing = json!({"mcpServers": {"cairn": {"url": "http://127.0.0.1:9876/mcp", "headers": {"Authorization": "Bearer a"}}}});
    let keyed_new = json!({"mcpServers": {"cairn": {"url": "http://127.0.0.1:9876/mcp", "headers": {"Authorization": "Bearer b"}}}});
    assert!(!already_installed(
        keyed_existing.as_object().expect("o"),
        keyed_new.as_object().expect("o"),
        "mcpServers"
    ));
}

#[test]
fn merge_json_file_backs_up_malformed_configs_instead_of_clobbering() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let dir = tmp_dir("malformed");
    let path = dir.join("mcp.json");
    std::fs::write(&path, b"{not json").expect("malformed seed");
    let mut res = InstallResult::new("claude");
    merge_json_file(
        &path,
        &mcp_config_json(),
        false,
        &mut res,
        "mcpServers",
        false,
    );
    let backup = path.with_file_name("mcp.json.bak");
    assert!(backup.exists(), "malformed config must be backed up");
    assert_eq!(std::fs::read(&backup).expect("backup bytes"), b"{not json");
    let merged = read_config(&path);
    assert!(merged["mcpServers"]["cairn"]["url"].is_string());

    // A non-object JSON value is preserved the same way.
    let path2 = dir.join("array.json");
    std::fs::write(&path2, b"[1, 2]").expect("array seed");
    let mut res2 = InstallResult::new("claude");
    merge_json_file(
        &path2,
        &mcp_config_json(),
        false,
        &mut res2,
        "mcpServers",
        false,
    );
    assert_eq!(
        std::fs::read(path2.with_file_name("array.json.bak")).expect("bak"),
        b"[1, 2]"
    );
    assert!(read_config(&path2)["mcpServers"]["cairn"]["url"].is_string());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[cfg(unix)]
fn install_aborts_the_client_when_the_config_backup_fails() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tmp_dir("backup-fails");
    let path = dir.join("opencode.json");
    std::fs::write(&path, b"{not json").expect("seed");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let res = install_opencode(
        &dir,
        &InstallCtx::new(&dir, &InstallOptions::new("workspace")),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    assert_eq!(std::fs::read(&path).expect("bytes"), b"{not json");
    assert_eq!(res.notes.len(), 1, "{:?}", res.notes);
    assert!(res.notes[0].starts_with("install failed: refusing to overwrite"));
    assert!(res.written.is_empty() && res.skipped.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_json_file_is_idempotent_without_force() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let dir = tmp_dir("idempotent");
    let path = dir.join("mcp.json");
    let mut res = InstallResult::new("claude");
    merge_json_file(
        &path,
        &mcp_config_json(),
        false,
        &mut res,
        "mcpServers",
        false,
    );
    assert!(path.exists());
    let mut res2 = InstallResult::new("claude");
    merge_json_file(
        &path,
        &mcp_config_json(),
        false,
        &mut res2,
        "mcpServers",
        false,
    );
    assert!(
        res2.skipped
            .iter()
            .any(|p| p.as_str() == path.to_string_lossy()),
        "second run must skip: {:?}",
        res2
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_claude_workspace_writes_the_full_asset_set() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let dir = tmp_dir("claude-ws");
    let report = install(
        &dir,
        Some(&["claude".to_string()]),
        &InstallOptions::new("workspace"),
    )
    .expect("install");
    let res = &report.results[0];
    assert!(res.verification_status == "pass" || res.verification_status == "fail");

    // The skill tree mirrors the vendored templates, stamped as cairn-owned.
    let skill_md = dir.join(".claude/skills/cairn/SKILL.md");
    assert_eq!(
        std::fs::read(&skill_md).expect("skill"),
        stamped(agent_templates::read("skill/SKILL.md").expect("template")).as_bytes()
    );
    // Slash commands carry frontmatter.
    let command = std::fs::read_to_string(dir.join(".claude/commands/cairn.md")).expect("cmd");
    assert!(command.starts_with("---\ndescription: "), "{command}");
    // Subagents and hooks.
    assert!(dir.join(".claude/agents/flow-analyst.md").exists());
    let settings = read_config(&dir.join(".claude/settings.json"));
    assert_eq!(
        settings["hooks"]["PostToolUse"][0]["matcher"],
        json!("Edit|Write|MultiEdit")
    );
    let hook_command = settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .expect("hook command");
    assert!(
        hook_command.ends_with("' hooks run post_edit"),
        "{hook_command}"
    );
    // MCP registration carries the daemon URL.
    let mcp = read_config(&dir.join(".mcp.json"));
    assert_eq!(mcp["mcpServers"]["cairn"]["url"], daemon_mcp_url_for_test());
    // CLAUDE.md is only written when missing.
    assert!(dir.join("CLAUDE.md").exists());

    // Uninstall removes everything it wrote, idempotently.
    let report = uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall");
    let removed: Vec<&String> = report.results[0].written.iter().collect();
    assert!(!removed.is_empty());
    assert!(!skill_md.exists());
    assert!(!dir.join(".claude/skills").exists(), "{:?}", removed);
    // .claude itself stays: the stripped settings.json remains for the user.
    assert!(dir.join(".claude/settings.json").exists(), "{:?}", removed);
    let report = uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall 2");
    assert!(
        report.results[0].written.is_empty(),
        "second uninstall must be a no-op: {:?}",
        report.results[0].written
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refresh_upgrades_unedited_pre_manifest_files_and_keeps_edited_ones() {
    let env = crate::test_env::EnvScope::new("pre-manifest");
    let dir = env.dir().join("ws");
    let commands = dir.join(".claude/commands");
    let agents = dir.join(".claude/agents");
    std::fs::create_dir_all(&commands).expect("commands");
    std::fs::create_dir_all(&agents).expect("agents");
    let old_command = include_str!("testdata/pre_manifest/cairn-refresh.md");
    let hand_edited = format!("{old_command}\nAlso rebuild the docs site.\n");
    std::fs::write(commands.join("cairn-refresh.md"), old_command).expect("old command");
    std::fs::write(commands.join("cairn-ship.md"), &hand_edited).expect("edited command");
    std::fs::write(
        agents.join("knowledge-steward.md"),
        include_str!("testdata/pre_manifest/knowledge-steward.md"),
    )
    .expect("retired agent");

    let report = install(
        &dir,
        Some(&["claude".to_string()]),
        &InstallOptions::new("workspace"),
    )
    .expect("refresh");
    let notes = &report.results[0].notes;

    assert_eq!(
        std::fs::read_to_string(commands.join("cairn-refresh.md")).expect("refreshed"),
        claude_command_md("cairn-refresh"),
        "{notes:?}"
    );
    assert!(!agents.join("knowledge-steward.md").exists(), "{notes:?}");
    assert_eq!(
        std::fs::read_to_string(commands.join("cairn-ship.md")).expect("kept"),
        hand_edited
    );
    let _ = std::fs::remove_dir_all(env.dir());
}

#[test]
fn uninstall_preserves_user_hooks_and_servers() {
    let dir = tmp_dir("claude-user");
    let settings = json!({
        "model": "opus",
        "hooks": {
            "PostToolUse": [
                {"matcher": "Edit|Write|MultiEdit", "hooks": [
                    {"type": "command", "command": claude_hook_command("post_edit")}
                ]},
                {"matcher": "Bash", "hooks": [
                    {"type": "command", "command": "/usr/bin/user-hook"}
                ]},
            ],
        },
        "mcpServers": {"user-server": {"command": "u"}, "cairn": {"url": "x"}},
    });
    let path = dir.join(".claude/settings.json");
    write_config(&path, &settings);
    let mcp_path = dir.join(".mcp.json");
    write_config(
        &mcp_path,
        &json!({"mcpServers": {"user-server": {"command": "u"}, "cairn": {"url": "x"}}}),
    );

    let report = uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall");
    let res = &report.results[0];
    assert!(
        res.written
            .iter()
            .any(|p| p.contains("stripped cairn hooks from"))
    );
    assert!(
        res.written
            .iter()
            .any(|p| p.contains("stripped cairn from"))
    );

    let after = read_config(&path);
    assert_eq!(after["model"], json!("opus"));
    let entries = after["hooks"]["PostToolUse"].as_array().expect("entries");
    assert_eq!(entries.len(), 1, "only the cairn entry is dropped: {after}");
    assert_eq!(
        entries[0]["hooks"][0]["command"],
        json!("/usr/bin/user-hook")
    );
    let mcp_after = read_config(&mcp_path);
    assert!(mcp_after["mcpServers"].get("cairn").is_none());
    assert!(mcp_after["mcpServers"]["user-server"]["command"] == json!("u"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run with HOME pinned to a fresh dir (serialized: process env is global).
fn with_fresh_home<T>(tag: &str, run: impl FnOnce(&Path) -> T) -> (PathBuf, T) {
    let env = crate::test_env::EnvScope::new(tag);
    let outcome = run(env.dir());
    (env.dir().to_path_buf(), outcome)
}

#[test]
fn detection_table_covers_every_client() {
    let (_dir, (detections, installed)) =
        with_fresh_home("detect", |dir| (detect_clients(dir), check_installed(dir)));
    let names: Vec<&str> = detections.iter().map(|d| d.client).collect();
    // Order is the detection order, not the CLIENTS display order.
    assert_eq!(
        names,
        [
            "claude",
            "cursor",
            "droid",
            "zcode",
            "claude-desktop",
            "agy",
            "opencode",
            "kilo",
            "omp"
        ]
    );
    assert_eq!(installed.len(), CLIENTS.len());
    assert!(
        installed.values().all(|v| !v),
        "fresh dir: nothing installed"
    );
    let _ = std::fs::remove_dir_all(&_dir);
}

#[test]
fn check_installed_reads_every_config_shape() {
    let dir = tmp_dir("installed");
    write_config(
        &dir.join(".cursor/mcp.json"),
        &json!({"mcpServers": {"cairn": {"url": "http://x/mcp"}}}),
    );
    write_config(
        &dir.join(".zcode/config.json"),
        &json!({"mcp": {"servers": {"cairn": {"url": "http://x/mcp"}}}}),
    );
    write_config(
        &dir.join("opencode.json"),
        &json!({"mcp": {"cairn": {"type": "remote", "url": "http://x/mcp", "enabled": true}}}),
    );
    let installed = with_fresh_home("installed-check", |_| check_installed(&dir)).1;
    assert!(installed["cursor"]);
    assert!(installed["zcode"]);
    assert!(installed["opencode"]);
    assert!(!installed["claude"]);
    assert!(!installed["kilo"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn omp_installs_flat_mcp_and_agents() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let dir = tmp_dir("omp");
    let report = install(
        &dir,
        Some(&["omp".to_string()]),
        &InstallOptions::new("workspace"),
    )
    .expect("install");
    let mcp = read_config(&dir.join(".omp/mcp.json"));
    assert_eq!(mcp["mcpServers"]["cairn"]["url"], daemon_mcp_url_for_test());
    assert!(dir.join(".omp/agents/flow-analyst.md").exists());
    let agent = std::fs::read_to_string(dir.join(".omp/agents/flow-analyst.md")).expect("agent");
    assert!(agent.starts_with("---\nname: "), "{agent}");
    assert_eq!(report.results[0].client, "omp");
    let report = uninstall(&dir, Some(&["omp".to_string()]), "workspace").expect("uninstall");
    assert!(
        report.results[0]
            .written
            .iter()
            .any(|p| p.contains("stripped cairn from"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cross_tool_tree_installs_and_uninstalls_by_template_bytes() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let dir = tmp_dir("cross");
    let report = install(
        &dir,
        Some(&["kilo".to_string()]),
        &InstallOptions::new("workspace"),
    )
    .expect("install");
    assert!(report.cross_tool.is_some());
    let skill = dir.join(".agents/skills/cairn/SKILL.md");
    assert!(skill.exists());
    // A modified file is preserved on uninstall.
    std::fs::write(&skill, b"modified").expect("modify");
    let report = uninstall(&dir, Some(&["kilo".to_string()]), "workspace").expect("uninstall");
    assert!(skill.exists(), "modified template file must be kept");
    assert!(
        !report.results[0]
            .written
            .iter()
            .any(|p| p.contains("SKILL.md")),
        "modified file must not be reported removed: {:?}",
        report.results[0].written
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_hooks_render_with_the_marker_and_home_pin() {
    let _env = crate::test_env::EnvScope::new("agent-install");
    let dir = tmp_dir("hooks");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git/hooks")).expect("repo");
    let repos = discover_hook_repos(&dir);
    assert_eq!(repos.len(), 1, "top-level repo discovered: {repos:?}");
    let installed = install_git_hooks(&repos).expect("install hooks");
    assert_eq!(installed, vec!["repo".to_string()]);
    let hook = std::fs::read_to_string(repo.join(".git/hooks/post-commit")).expect("hook");
    assert!(hook.contains("# Auto-generated by cairn (cairn hooks install)"));
    // The scripts run the absolute cairn binary, never a bare PATH lookup,
    // and never the stale-marking pass.
    let binary = shell_quote(&cairn_for_hooks());
    assert!(
        hook.contains(&format!("{binary} sync --repo \"repo\" --diff-ref")),
        "{hook}"
    );
    assert!(!hook.contains("validate-paths"), "{hook}");
    assert!(
        !hook.contains("\ncairn "),
        "no bare cairn invocation: {hook}"
    );
    let checkout = std::fs::read_to_string(repo.join(".git/hooks/post-checkout")).expect("hook");
    assert!(
        checkout.contains(&format!("{binary} sync --repo \"repo\" --diff-ref")),
        "{checkout}"
    );
    // Reinstall over the cairn-managed hook is allowed; a user hook is not.
    let user_hook = repo.join(".git/hooks/post-checkout");
    std::fs::write(&user_hook, b"#!/bin/sh\necho user\n").expect("user hook");
    let installed = install_git_hooks(&repos).expect("reinstall");
    assert_eq!(
        installed,
        vec!["repo".to_string()],
        "post-commit reinstall touches the repo"
    );
    assert_eq!(
        std::fs::read(&user_hook).expect("user hook bytes"),
        b"#!/bin/sh\necho user\n",
        "a user-owned post-checkout must be left in place"
    );
    let removed = uninstall_git_hooks(&repos);
    assert_eq!(removed, vec!["repo".to_string()]);
    assert!(
        !repo.join(".git/hooks/post-commit").exists(),
        "cairn-managed hook must be removed"
    );
    assert_eq!(
        std::fs::read(&user_hook).expect("user hook bytes"),
        b"#!/bin/sh\necho user\n",
        "a user-owned post-checkout must survive uninstall"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verify_results_reports_the_probe_verdict() {
    let mut results = vec![InstallResult::new("claude")];
    // A written path with no parseable registration -> the skip note.
    verify_results(&mut results);
    assert!(
        results[0]
            .notes
            .iter()
            .any(|n| n.contains("verification skipped")),
        "{:?}",
        results[0].notes
    );
}

#[test]
fn instruction_files_embed_the_shared_body() {
    // CLAUDE.md / AGENTS.md composition reuses the extracted instruction body.
    let claude = claude_instructions();
    assert!(claude.contains("# Codebase Intelligence (Cairn)"));
    assert!(claude.contains(instructions_body().as_str()));
    let agents = agents_instructions();
    assert!(agents.contains("# Codebase Intelligence System"));
    assert!(agents.contains(instructions_body().as_str()));
}

#[test]
fn url_host_port_parses_the_probe_targets() {
    assert_eq!(
        url_host_port("http://127.0.0.1:9876/mcp"),
        Some(("127.0.0.1".to_string(), 9876))
    );
    assert_eq!(
        url_host_port("https://cairn.example.com/mcp"),
        Some(("cairn.example.com".to_string(), 443))
    );
    assert_eq!(url_host_port("stdio://x"), None);
}

#[test]
fn registration_entry_reads_every_container_shape() {
    let dir = tmp_dir("entry");
    let path = dir.join("config.json");
    write_config(
        &path,
        &json!({"mcpServers": {"cairn": {"url": "http://a/mcp"}}}),
    );
    assert_eq!(
        registration_url(&registration_entry(&path).expect("entry")),
        Some("http://a/mcp".to_string())
    );
    write_config(
        &path,
        &json!({"mcp": {"servers": {"cairn": {"url": "http://b/mcp"}}}}),
    );
    assert_eq!(
        registration_url(&registration_entry(&path).expect("entry")),
        Some("http://b/mcp".to_string())
    );
    write_config(&path, &json!({"mcp": {"cairn": {"url": "http://c/mcp"}}}));
    assert_eq!(
        registration_url(&registration_entry(&path).expect("entry")),
        Some("http://c/mcp".to_string())
    );
    // Non-JSON files and non-cairn configs have no entry.
    assert_eq!(registration_entry(&dir.join("missing.json")), None);
    write_config(&path, &json!({"other": 1}));
    assert_eq!(registration_entry(&path), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shared_agents_hub_symlinks_workspace_and_global_clients() {
    let (_home, ()) = with_fresh_home("agents-hub", |home| {
        let dir = tmp_dir("hub-ws");
        install(
            &dir,
            Some(&["claude".to_string(), "zcode".to_string()]),
            &InstallOptions::new("workspace"),
        )
        .expect("install ws");

        assert!(dir.join(".agents/skills/cairn/SKILL.md").exists());
        assert!(dir.join(".agents/commands/cairn.md").exists());
        assert!(dir.join(".agents/agents/flow-analyst.md").exists());

        #[cfg(unix)]
        {
            assert!(
                dir.join(".claude/skills/cairn")
                    .symlink_metadata()
                    .expect("meta")
                    .file_type()
                    .is_symlink()
            );
            assert!(
                dir.join(".claude/commands/cairn.md")
                    .symlink_metadata()
                    .expect("meta")
                    .file_type()
                    .is_symlink()
            );
            assert!(
                dir.join(".zcode/skills/cairn")
                    .symlink_metadata()
                    .expect("meta")
                    .file_type()
                    .is_symlink()
            );
        }
        assert!(dir.join(".claude/skills/cairn/SKILL.md").exists());
        assert!(dir.join(".zcode/commands/cairn.md").exists());

        // Uninstalling claude alone keeps shared .agents/ while zcode remains.
        uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall claude");
        assert!(!dir.join(".claude/skills/cairn").exists());
        assert!(dir.join(".agents/skills/cairn/SKILL.md").exists());

        // Uninstalling the last client removes shared .agents/ cairn assets.
        uninstall(&dir, Some(&["zcode".to_string()]), "workspace").expect("uninstall zcode");
        assert!(!dir.join(".agents/skills/cairn").exists());
        let _ = std::fs::remove_dir_all(&dir);

        // Global scope writes ~/.agents/ and links agy/droid there.
        install(
            home,
            Some(&["agy".to_string(), "droid".to_string()]),
            &InstallOptions::new("global"),
        )
        .expect("install global");
        assert!(home.join(".agents/skills/cairn/SKILL.md").exists());
        assert!(
            home.join(".gemini/config/skills/cairn/SKILL.md").exists(),
            "agy skill link must resolve"
        );
        assert!(
            home.join(".factory/skills/cairn/SKILL.md").exists(),
            "droid global skill link must resolve"
        );
    });
    let _ = std::fs::remove_dir_all(&_home);
}

#[test]
fn hook_binary_validation_and_global_repair() {
    assert_eq!(
        hook_command_binary("'/Users/me/.local/bin/cairn' hooks run session_end").as_deref(),
        Some("/Users/me/.local/bin/cairn")
    );
    assert_eq!(
        hook_command_binary("CAIRN_HOME='/tmp/x y' '/opt/cairn' hooks run post_edit").as_deref(),
        Some("/opt/cairn")
    );
    assert!(!hook_command_binary_exists(
        "'/nonexistent/cairn-missing-bin' hooks run session_end"
    ));

    let (home_dir, ()) = with_fresh_home("hook-repair", |home| {
        let settings = home.join(".claude/settings.json");
        write_config(
            &settings,
            &json!({
                "model": "opus",
                "hooks": {
                    "Stop": [
                        { "hooks": [{ "type": "command", "command": "'/nonexistent/cairn' hooks run session_end" }] }
                    ]
                }
            }),
        );
        assert_eq!(
            broken_cairn_hooks(&settings),
            vec!["/nonexistent/cairn".to_string()]
        );
        assert!(!hooks_have_cairn(&settings));

        let ws = tmp_dir("hook-repair-ws");
        let report = install(
            &ws,
            Some(&["claude".to_string()]),
            &InstallOptions::new("workspace"),
        )
        .expect("install ws");
        assert!(
            report.results[0]
                .notes
                .iter()
                .any(|n| n.contains("Repaired broken cairn hook binary")),
            "{:?}",
            report.results[0].notes
        );
        assert!(broken_cairn_hooks(&settings).is_empty());
        let after = read_config(&settings);
        assert_eq!(after["model"], json!("opus"));
        let _ = std::fs::remove_dir_all(&ws);
    });
    let _ = std::fs::remove_dir_all(&home_dir);
}

/// Run `f` with `key` set to `value` (None removes it); the caller holds an
/// EnvScope, so the process-env mutation is serialized and restored.
fn with_env_var<T>(key: &str, value: Option<&str>, f: impl FnOnce() -> T) -> T {
    let saved = std::env::var_os(key);
    // SAFETY: the caller holds the EnvScope lock.
    unsafe {
        match value {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
    let out = f();
    // SAFETY: restoring the saved value under the same lock.
    unsafe {
        match saved {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
    out
}

fn entrypoints_of(entries: &Value) -> Vec<&'static str> {
    entries
        .as_array()
        .expect("entries")
        .iter()
        .filter_map(Value::as_object)
        .flat_map(entry_entrypoints)
        .collect()
}

#[test]
fn auth_headers_prefer_the_env_key_over_the_persisted_file() {
    let env = crate::test_env::EnvScope::new("auth-header");
    let key_file = env.dir().join(".cairn").join("mcp-api-key");
    std::fs::create_dir_all(key_file.parent().expect("parent")).expect("dir");
    std::fs::write(&key_file, "persisted-key\n").expect("key");
    with_env_var("CAIRN_MCP_API_KEY", None, || {
        assert_eq!(
            auth_headers()["Authorization"],
            json!("Bearer persisted-key")
        );
    });
    with_env_var("CAIRN_MCP_API_KEY", Some("env-key"), || {
        assert_eq!(
            auth_headers()["Authorization"],
            json!("Bearer env-key"),
            "the daemon's client key (env first) is what clients must send"
        );
    });
}

#[test]
fn hook_blocks_bind_the_documented_events() {
    let _env = crate::test_env::EnvScope::new("hook-blocks");
    let claude = claude_hooks_block();
    let events: Vec<&str> = claude
        .as_object()
        .expect("obj")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        events,
        [
            "PostToolUse",
            "PostToolUseFailure",
            "PreToolUse",
            "SessionEnd",
            "SessionStart"
        ],
        "Stop fires after every response; SessionEnd is the session boundary"
    );
    assert_eq!(
        entrypoints_of(&claude["PostToolUse"]),
        ["post_edit"],
        "PostToolUse is the success event and carries only the edit hook"
    );
    assert_eq!(
        entrypoints_of(&claude["PostToolUseFailure"]),
        ["post_tool_failure"]
    );
    assert_eq!(entrypoints_of(&claude["PreToolUse"]), ["pre_search"]);
    assert_eq!(
        claude["PreToolUse"][0]["matcher"],
        json!("Grep|Glob"),
        "the search hint binds only the search tools"
    );
    assert_eq!(entrypoints_of(&claude["SessionEnd"]), ["session_end"]);
    assert_eq!(entrypoints_of(&claude["SessionStart"]), ["session_start"]);

    let cursor = cursor_hooks_json();
    assert_eq!(cursor["version"], json!(1), "Cursor requires version");
    let hooks = cursor["hooks"].as_object().expect("obj");
    let events: Vec<&str> = hooks.keys().map(String::as_str).collect();
    assert_eq!(
        events,
        ["afterFileEdit", "sessionEnd"],
        "Cursor has no afterSessionEnd event"
    );
    assert_eq!(
        cursor["hooks"]["afterFileEdit"][0]["timeout"],
        json!(10),
        "Cursor timeouts count seconds"
    );
    assert_eq!(cursor["hooks"]["sessionEnd"][0]["timeout"], json!(60));
}

#[test]
fn entrypoints_are_read_from_an_exe_spelled_hook_command() {
    // The shape a Windows install writes: an absolute, quoted `cairn.exe`,
    // with whatever extension casing the filesystem reports.
    for command in [
        r"'C:\Users\a\.cargo\bin\cairn.exe' hooks run post_edit",
        r#"C:\Users\a\.cargo\bin\cairn.exe hooks run post_edit"#,
        r"CAIRN_HOME='C:\h' 'C:\cairn.exe' hooks run post_edit",
        r"'C:\Users\a\.cargo\bin\cairn.EXE' hooks run post_edit",
        // The binary name and the entrypoint are matched without case.
        r"'C:\Users\a\.cargo\bin\CAIRN.exe' HOOKS RUN POST_EDIT",
    ] {
        let entries =
            json!([{ "matcher": "*", "hooks": [{ "type": "command", "command": command }] }]);
        assert_eq!(entrypoints_of(&entries), ["post_edit"], "{command}");
    }
    // A user hook that merely mentions cairn is not claimed.
    let user = json!([{ "command": "echo run cairn.exe hooks yourself" }]);
    assert!(entrypoints_of(&user).is_empty());
}

#[test]
fn mixed_hook_groups_keep_the_users_commands() {
    let _env = crate::test_env::EnvScope::new("mixed-hooks");
    let dir = tmp_dir("mixed-hooks");
    let path = dir.join(".claude").join("settings.json");
    let user_hook = json!({"type": "command", "command": "/usr/bin/user-hook"});
    write_config(
        &path,
        &json!({"hooks": {"PostToolUse": [
            {"matcher": "Edit|Write|MultiEdit", "hooks": [
                {"type": "command", "command": claude_hook_command("post_edit")},
                user_hook,
            ]},
        ]}}),
    );

    // A merge replaces cairn's command objects and leaves the user's in place.
    let mut res = InstallResult::new("claude");
    assert!(merge_json_file(
        &path,
        &json!({ "hooks": claude_hooks_block() }),
        true,
        &mut res,
        "claude",
        false,
    ));
    let after = read_config(&path);
    let groups = after["hooks"]["PostToolUse"].as_array().expect("groups");
    assert_eq!(
        groups.len(),
        2,
        "the user's group and cairn's fresh one: {after}"
    );
    assert_eq!(
        groups[0],
        json!({"matcher": "Edit|Write|MultiEdit", "hooks": [user_hook]})
    );
    assert_eq!(
        entrypoints_of(&after["hooks"]["PostToolUse"]),
        ["post_edit"]
    );
    assert!(
        hooks_have_cairn(&path),
        "a user command beside cairn's must not read as a broken cairn hook"
    );

    // An uninstall strips cairn's objects only.
    let mut res = InstallResult::new("claude");
    strip_hooks_matching(&path, &mut res);
    let after = read_config(&path);
    let groups = after["hooks"]["PostToolUse"].as_array().expect("groups");
    assert_eq!(groups.len(), 1, "{after}");
    assert_eq!(groups[0]["hooks"], json!([user_hook]));
    assert!(after["hooks"].get("SessionEnd").is_none(), "{after}");
    assert!(
        after["hooks"].get("PostToolUseFailure").is_none(),
        "{after}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn already_installed_compares_the_entrypoints_the_merger_binds() {
    let _env = crate::test_env::EnvScope::new("already-hooks");
    let merger = cursor_hooks_json();
    let existing = merger.clone();
    assert!(already_installed(
        existing.as_object().expect("obj"),
        merger.as_object().expect("obj"),
        "cursor"
    ));
    let mut partial = merger.clone();
    partial
        .as_object_mut()
        .expect("obj")
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .expect("hooks")
        .remove("sessionEnd");
    assert!(!already_installed(
        partial.as_object().expect("obj"),
        merger.as_object().expect("obj"),
        "cursor"
    ));
}

#[test]
fn reinstall_moves_the_session_end_hook_off_stop() {
    let _env = crate::test_env::EnvScope::new("legacy-stop");
    let user_hook = json!({"type": "command", "command": "/usr/bin/user-hook"});
    let legacy = json!({"model": "opus", "hooks": {"Stop": [
        {"hooks": [
            {"type": "command", "command": claude_hook_command("session_end")},
            user_hook,
        ]},
    ]}});
    let merger = json!({ "hooks": claude_hooks_block() });
    // A Stop binding reads as not installed, so a reinstall rewrites it.
    assert!(!already_installed(
        legacy.as_object().expect("obj"),
        merger.as_object().expect("obj"),
        "claude"
    ));
    let repaired = repair_hooks_value(&legacy, "claude").expect("repaired");
    assert_eq!(repaired["hooks"]["Stop"], json!([{ "hooks": [user_hook] }]));
    assert_eq!(
        entrypoints_of(&repaired["hooks"]["SessionEnd"]),
        ["session_end"]
    );
    assert_eq!(repaired["model"], json!("opus"));
}

#[test]
fn uninstall_leaves_untouched_hook_events_alone() {
    let dir = tmp_dir("empty-event");
    let path = dir.join(".claude").join("settings.json");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    let original = b"{\n  \"hooks\": {\n    \"Notification\": []\n  }\n}\n";
    std::fs::write(&path, original).expect("seed");
    let mut res = InstallResult::new("claude");
    strip_hooks_matching(&path, &mut res);
    assert_eq!(std::fs::read(&path).expect("bytes"), original);
    assert!(
        res.written.is_empty() && res.failed.is_empty(),
        "an empty event array is not a cairn hook: {:?}",
        res
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn check_installed_for_scope_judges_only_that_scopes_files() {
    let (_home, ()) = with_fresh_home("installed-scope", |home| {
        let ws = tmp_dir("installed-scope-ws");
        write_config(
            &ws.join(".mcp.json"),
            &json!({"mcpServers": {"cairn": {"url": "http://x/mcp"}}}),
        );
        assert!(check_installed_for_scope(&ws, "workspace")["claude"]);
        assert!(!check_installed_for_scope(&ws, "global")["claude"]);

        write_config(
            &home.join(".claude.json"),
            &json!({"mcpServers": {"cairn": {"url": "http://x/mcp"}}}),
        );
        let other = tmp_dir("installed-scope-other");
        assert!(
            !check_installed_for_scope(&other, "workspace")["claude"],
            "a global registration is not a workspace install"
        );
        assert!(check_installed_for_scope(&other, "global")["claude"]);
        let _ = std::fs::remove_dir_all(&other);
        let _ = std::fs::remove_dir_all(&ws);
    });
    let _ = std::fs::remove_dir_all(&_home);
}

#[test]
#[cfg(unix)]
fn merges_and_backups_keep_a_private_config_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let _env = crate::test_env::EnvScope::new("config-mode");
    let dir = tmp_dir("config-mode");
    let mode = |path: &Path| std::fs::metadata(path).expect("meta").permissions().mode() & 0o777;
    let private = |path: &Path| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    };

    let path = dir.join(".mcp.json");
    write_config(&path, &json!({"mcpServers": {"user": {"command": "u"}}}));
    private(&path);
    let mut res = InstallResult::new("claude");
    merge_json_file(
        &path,
        &mcp_config_json(),
        false,
        &mut res,
        "mcpServers",
        false,
    );
    assert_eq!(mode(&path), 0o600, "a rewrite must not widen the mode");

    let malformed = dir.join("opencode.json");
    std::fs::write(&malformed, b"{not json").expect("seed");
    private(&malformed);
    let mut res = InstallResult::new("opencode");
    merge_json_file(
        &malformed,
        &opencode_format_mcp_config_json(),
        false,
        &mut res,
        "opencode",
        false,
    );
    let backup = malformed.with_file_name("opencode.json.bak");
    assert!(backup.exists());
    assert_eq!(mode(&backup), 0o600, "the backup keeps the source mode");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_failures_are_recorded_instead_of_vanishing() {
    let _env = crate::test_env::EnvScope::new("write-failure");
    let dir = tmp_dir("write-failure");
    // A directory where a generated file belongs makes the rename fail.
    let blocked = dir.join(".cursor").join("rules").join("cairn.mdc");
    std::fs::create_dir_all(&blocked).expect("blocked slot");
    let res = install_cursor(
        &dir,
        &InstallCtx::new(
            &dir,
            &InstallOptions {
                force: true,
                ..InstallOptions::new("workspace")
            },
        ),
    );
    let shown = blocked.display().to_string();
    assert!(
        res.failed
            .iter()
            .any(|f| f.starts_with(&format!("{shown}:"))),
        "{:?}",
        res
    );
    assert!(
        res.notes
            .iter()
            .any(|n| n.starts_with("FAILED: could not write")),
        "{:?}",
        res.notes
    );
    assert!(
        !res.written.iter().any(|w| w == &shown) && !res.skipped.iter().any(|s| s == &shown),
        "{:?}",
        res
    );
    let report = install(
        &dir,
        Some(&["cursor".to_string()]),
        &InstallOptions {
            force: true,
            ..InstallOptions::new("workspace")
        },
    )
    .expect("install");
    assert!(
        report.results.iter().any(|r| !r.failed.is_empty()),
        "the report carries the failure for the exit code"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[cfg(unix)]
#[cfg(unix)]
fn uninstall_reports_a_strip_that_could_not_be_written() {
    let _env = crate::test_env::EnvScope::new("strip-failure");
    let dir = tmp_dir("strip-failure");
    let config = dir.join(".mcp.json");
    write_config(
        &config,
        &json!({"mcpServers": {"cairn": {"url": "http://x/mcp"}}}),
    );
    // A read-only directory refuses the temp file the rewrite stages.
    let mut res = InstallResult::new("claude");
    let Some(()) = read_only_result(&dir, || strip_mcp(&config, &mut res)) else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    assert!(
        !res.written
            .iter()
            .any(|w| w.contains("stripped cairn from")),
        "a failed strip must not be reported as done: {:?}",
        res
    );
    assert_eq!(res.failed.len(), 1, "{:?}", res);
    assert!(json_has_cairn(&config));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jsonc_configs_merge_instead_of_taking_the_malformed_path() {
    let _env = crate::test_env::EnvScope::new("jsonc");
    let dir = tmp_dir("jsonc");
    let path = dir.join("opencode.json");
    std::fs::write(
        &path,
        "\u{feff}{\n  // user servers\n  \"mcp\": {\"user\": {\"command\": \"u\"},},\n}\n",
    )
    .expect("seed");
    let mut res = InstallResult::new("opencode");
    assert!(merge_json_file(
        &path,
        &opencode_format_mcp_config_json(),
        false,
        &mut res,
        "opencode",
        false,
    ));
    assert!(
        !path.with_file_name("opencode.json.bak").exists(),
        "a config its client accepts is not malformed"
    );
    let after = read_config(&path);
    assert_eq!(after["mcp"]["user"]["command"], json!("u"));
    assert!(after["mcp"]["cairn"]["url"].is_string());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn uninstall_removes_marker_bearing_files_and_keeps_foreign_ones() {
    let _env = crate::test_env::EnvScope::new("marker");
    let dir = tmp_dir("marker");
    let stale = dir.join("CLAUDE.md");
    std::fs::write(
        &stale,
        format!("# An older cairn heading\n\n{GENERATED_MARKER}\n\nan older body"),
    )
    .expect("stale");
    let foreign = dir.join("AGENTS.md");
    std::fs::write(&foreign, "# My own agent notes\n").expect("foreign");
    // A user file that merely quotes the marker is not cairn's.
    let quoting = dir.join(".claude").join("commands").join("cairn.md");
    std::fs::create_dir_all(quoting.parent().expect("parent")).expect("dir");
    std::fs::write(
        &quoting,
        format!("# Notes\nFiles stamped `{GENERATED_MARKER}` are managed by cairn.\n"),
    )
    .expect("quoting");

    let mut res = InstallResult::new("zcode");
    rm_if_ours(&stale, &claude_instructions(), &mut res);
    rm_if_ours(&foreign, &agents_instructions(), &mut res);
    rm_if_ours(&quoting, &claude_command_md("cairn"), &mut res);
    assert!(!stale.exists(), "a marker-bearing file is cairn-owned");
    assert!(foreign.exists(), "a file without the marker is the user's");
    assert!(
        quoting.exists(),
        "an inline quotation of the marker must not claim the file"
    );
    assert!(res.skipped.iter().any(|s| s.contains("AGENTS.md")));
    assert!(res.skipped.iter().any(|s| s.contains("cairn.md")));

    // Everything cairn writes carries the marker, after any frontmatter.
    let skill = stamped(agent_templates::read("skill/SKILL.md").expect("template"));
    assert!(skill.starts_with("---\nname: cairn"));
    assert!(
        skill.contains(&format!("---\n\n{GENERATED_MARKER}\n\n")),
        "the marker follows the frontmatter: {skill}"
    );
    for generated in [
        claude_command_md("cairn"),
        claude_agent_md("cursor/flow-analyst.json"),
        omp_agent_md("cursor/flow-analyst.json"),
        claude_instructions(),
        agents_instructions(),
    ] {
        assert!(has_marker_line(&generated), "{generated}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zcode_global_install_stays_out_of_the_workspace() {
    let (_home, ()) = with_fresh_home("zcode-global", |home| {
        write_config(
            &home.join(".zcode").join("config.json"),
            &json!({"mcp": {"servers": {"cairn": {"url": "stale"}, "user": {"url": "u"}}}}),
        );
        let ws = tmp_dir("zcode-global-ws");
        let res = install_zcode(&ws, &InstallCtx::new(&ws, &InstallOptions::new("global")));
        assert!(
            !ws.join("AGENTS.md").exists(),
            "global scope writes no workspace file"
        );
        assert!(!ws.join(".zcode").exists());
        assert!(json_has_cairn(
            &home.join(".zcode").join("cli").join("config.json")
        ));
        let legacy = read_config(&home.join(".zcode").join("config.json"));
        assert!(legacy["mcp"]["servers"].get("cairn").is_none());
        assert!(legacy["mcp"]["servers"]["user"]["url"] == json!("u"));
        assert!(
            res.written
                .iter()
                .all(|w| !w.contains("stripped cairn from")),
            "a strip is not a write: {:?}",
            res.written
        );
        assert!(
            res.notes
                .iter()
                .any(|n| n.contains("Stripped a stale cairn entry")),
            "{:?}",
            res.notes
        );

        let _res = install_zcode(
            &ws,
            &InstallCtx::new(&ws, &InstallOptions::new("workspace")),
        );
        assert!(
            ws.join("AGENTS.md").exists(),
            "workspace scope still writes it"
        );
        let _ = std::fs::remove_dir_all(&ws);
    });
    let _ = std::fs::remove_dir_all(&_home);
}

#[test]
fn a_missing_client_cli_is_a_registration_failure_and_is_explained_at_uninstall() {
    let (_home, ()) = with_fresh_home("cli-missing", |home| {
        let empty_path = home.join("empty-path");
        std::fs::create_dir_all(&empty_path).expect("dir");
        let path_var = empty_path.to_string_lossy().into_owned();
        with_env_var("PATH", Some(&path_var), || {
            let res = install_claude(home, &InstallCtx::new(home, &InstallOptions::new("global")));
            assert!(!res.failed.is_empty(), "{:?}", res.notes);
            assert!(
                res.notes
                    .iter()
                    .any(|n| n.starts_with("FAILED:") && n.contains("claude")),
                "{:?}",
                res.notes
            );
            let mut res = InstallResult::new("droid");
            mcp_remove_droid(&mut res);
            assert!(
                res.notes
                    .iter()
                    .any(|n| n.contains("`droid` CLI was not found")),
                "{:?}",
                res.notes
            );
        });
    });
    let _ = std::fs::remove_dir_all(&_home);
}

#[cfg(unix)]
#[test]
fn an_existing_global_claude_registration_is_not_a_failure() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_home, ()) = with_fresh_home("cli-exists", |home| {
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let claude = bin.join("claude");
        std::fs::write(
            &claude,
            "#!/bin/sh\necho 'MCP server cairn already exists in user config' >&2\nexit 1\n",
        )
        .expect("fake claude");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let path_var = bin.to_string_lossy().into_owned();
        with_env_var("PATH", Some(&path_var), || {
            let res = install_claude(home, &InstallCtx::new(home, &InstallOptions::new("global")));
            assert!(res.failed.is_empty(), "{:?}", res.notes);
        });
    });
    let _ = std::fs::remove_dir_all(&_home);
}

#[test]
fn git_hooks_follow_core_hooks_path() {
    let _env = crate::test_env::EnvScope::new("hooks-path");
    let dir = tmp_dir("hooks-path");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "")
            .output()
            .expect("git")
    };
    assert!(git(&["init", "-q"]).status.success());
    assert!(
        git(&["config", "core.hooksPath", ".githooks"])
            .status
            .success()
    );

    let repos = discover_hook_repos(&dir);
    assert_eq!(repos.len(), 1, "{repos:?}");
    assert_eq!(
        install_git_hooks(&repos).expect("install"),
        vec!["repo".to_string()]
    );
    assert!(
        repo.join(".githooks").join("post-commit").is_file(),
        "git runs hooks from core.hooksPath"
    );
    assert!(!repo.join(".git").join("hooks").join("post-commit").exists());
    assert_eq!(uninstall_git_hooks(&repos), vec!["repo".to_string()]);
    assert!(!repo.join(".githooks").join("post-commit").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A repo with a foreign `post-commit` hook: `(hooks dir, discovered repos)`.
fn hook_fixture(dir: &Path) -> (PathBuf, Vec<(String, PathBuf)>) {
    let hooks = dir.join("repo").join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks dir");
    std::fs::write(hooks.join("post-commit"), "#!/bin/sh\necho user\n").expect("user hook");
    (hooks, discover_hook_repos(dir))
}

#[test]
fn git_hook_pass_reports_each_hook() {
    let _env = crate::test_env::EnvScope::new("hook-report");
    let dir = tmp_dir("hook-report");
    let (hooks, repos) = hook_fixture(&dir);
    let outcomes = apply_git_hooks(&repos, false).expect("install");
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].written, ["post-checkout"], "{outcomes:?}");
    assert_eq!(outcomes[0].kept_foreign, ["post-commit"], "{outcomes:?}");
    let (kept, blocking) = git_hook_lines(&outcomes);
    assert_eq!(
        kept,
        ["repo: left post-commit untouched (existing non-cairn hook)"]
    );
    assert!(blocking.is_empty(), "{blocking:?}");
    assert_eq!(
        std::fs::read(hooks.join("post-commit")).expect("bytes"),
        b"#!/bin/sh\necho user\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[cfg(unix)]
fn git_hook_pass_reports_a_hook_it_could_not_write() {
    let _env = crate::test_env::EnvScope::new("hook-write-failure");
    let dir = tmp_dir("hook-write-failure");
    let (hooks, repos) = hook_fixture(&dir);
    // A read-only hooks directory fails the write.
    let Some((outcomes, install_failed)) = read_only_result(&hooks, || {
        let outcomes = apply_git_hooks(&repos, false).expect("install");
        let install_failed = install_git_hooks(&repos).is_err();
        (outcomes, install_failed)
    }) else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    assert!(outcomes[0].written.is_empty(), "{outcomes:?}");
    assert_eq!(outcomes[0].failed.len(), 1, "{outcomes:?}");
    let (kept, blocking) = git_hook_lines(&outcomes);
    assert!(
        kept.iter()
            .any(|line| line.starts_with("repo: left post-commit untouched")),
        "{kept:?}"
    );
    assert!(
        blocking
            .iter()
            .any(|line| line.starts_with("repo: failed to write post-checkout")),
        "{blocking:?}"
    );
    assert!(
        install_failed,
        "a hook that could not be written fails the install"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `git` in `repo` with the user's global and the system config ignored.
fn git_in(repo: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "")
        .output()
        .expect("git")
}

#[test]
fn git_hooks_ignore_a_hooks_path_set_outside_the_repository() {
    let env = crate::test_env::EnvScope::new("hooks-shared-path");
    let dir = tmp_dir("hooks-shared-path");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    assert!(git_in(&repo, &["init", "-q"]).status.success());
    // The user's global config points every repository at one shared directory.
    let shared = dir.join("shared-hooks");
    std::fs::create_dir_all(&shared).expect("shared dir");
    let gitconfig = env.dir().join(".gitconfig");
    // A quoted forward-slash path is a valid config value on every platform.
    let shared_config = shared.display().to_string().replace('\\', "/");
    std::fs::write(
        &gitconfig,
        format!("[core]\n\thooksPath = \"{shared_config}\"\n"),
    )
    .expect("global config");
    let gitconfig_text = gitconfig.to_string_lossy().into_owned();
    let repos = discover_hook_repos(&dir);
    assert_eq!(repos.len(), 1, "{repos:?}");

    with_env_var("GIT_CONFIG_NOSYSTEM", Some("1"), || {
        with_env_var("GIT_CONFIG_GLOBAL", Some(&gitconfig_text), || {
            let err = install_git_hooks(&repos).expect_err("a shared hooks directory is refused");
            assert!(
                err.contains("repo: core.hooksPath is set outside the repository"),
                "{err}"
            );
            assert!(
                !shared.join("post-commit").exists() && !shared.join("post-checkout").exists(),
                "workspace-specific scripts must not land in a shared directory"
            );
            assert!(!repo.join(".git").join("hooks").join("post-commit").exists());
            let outcomes = apply_git_hooks(&repos, false).expect("plan");
            assert_eq!(outcomes[0].skipped, Some(SHARED_HOOKS_PATH), "{outcomes:?}");
            assert!(outcomes[0].written.is_empty(), "{outcomes:?}");

            // A hooksPath the repository itself sets wins and is honoured.
            assert!(
                git_in(&repo, &["config", "core.hooksPath", ".githooks"])
                    .status
                    .success()
            );
            assert_eq!(
                install_git_hooks(&repos).expect("repo-owned hooksPath is honoured"),
                vec!["repo".to_string()]
            );
        });
    });
    assert!(repo.join(".githooks").join("post-commit").is_file());
    assert!(
        !shared.join("post-commit").exists(),
        "the global directory stays untouched"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_hooks_do_not_fall_back_for_a_foreign_work_tree() {
    let _env = crate::test_env::EnvScope::new("hooks-foreign-root");
    let dir = tmp_dir("hooks-foreign-root");
    let outer = dir.join("outer");
    std::fs::create_dir_all(&outer).expect("outer");
    assert!(git_in(&outer, &["init", "-q"]).status.success());
    // A plain `.git` directory nested inside the outer repository.
    let ws = outer.join("fixtures");
    let fake = ws.join("fake");
    std::fs::create_dir_all(fake.join(".git").join("hooks")).expect("fake repo");
    let repos = discover_hook_repos(&ws);
    assert_eq!(repos.len(), 1, "{repos:?}");

    let outcomes = apply_git_hooks(&repos, false).expect("pass");
    assert_eq!(outcomes[0].skipped, Some(NOT_A_REPO), "{outcomes:?}");
    assert!(outcomes[0].written.is_empty(), "{outcomes:?}");
    assert!(
        !fake.join(".git").join("hooks").join("post-commit").exists(),
        "git never runs hooks from a directory that is not a repository"
    );
    assert!(
        !outer
            .join(".git")
            .join("hooks")
            .join("post-commit")
            .exists(),
        "nor from the enclosing repository, which was not the target"
    );
    let (kept, blocking) = git_hook_lines(&outcomes);
    assert!(kept.is_empty());
    assert_eq!(
        blocking,
        ["fake: not a git repository root; no hooks installed"]
    );
    assert!(!NO_GIT_REPOS_GUIDANCE.contains("install into .git/hooks"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dry_run_lists_hook_repos_and_the_embedded_key_note() {
    let env = crate::test_env::EnvScope::new("dry-run-hooks");
    std::fs::create_dir_all(env.dir().join(".cairn")).expect("dir");
    std::fs::write(env.dir().join(".cairn").join("mcp-api-key"), "k").expect("key");
    with_env_var("CAIRN_MCP_API_KEY", None, || {
        let dir = tmp_dir("dry-run-hooks");
        std::fs::create_dir_all(dir.join("repo").join(".git").join("hooks")).expect("hooks");
        let report = install(
            &dir,
            Some(&["opencode".to_string()]),
            &InstallOptions {
                dry_run: true,
                git_hooks: true,
                ..InstallOptions::new("workspace")
            },
        )
        .expect("install");
        assert_eq!(report.git_hooks_installed, ["repo"], "planned, not written");
        assert!(
            !dir.join("repo")
                .join(".git")
                .join("hooks")
                .join("post-commit")
                .exists()
        );
        let notes: Vec<&String> = report.results.iter().flat_map(|r| &r.notes).collect();
        assert!(
            notes
                .iter()
                .any(|n| n.contains("would embed the daemon API key")),
            "{notes:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
#[cfg(unix)]
fn a_non_executable_embedded_binary_reads_as_broken_and_is_repaired() {
    use std::os::unix::fs::PermissionsExt as _;
    let _env = crate::test_env::EnvScope::new("dead-binary");
    let dir = tmp_dir("dead-binary");
    let bin = dir.join("cairn");
    std::fs::write(&bin, b"not runnable").expect("seed");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let command = format!("'{}' hooks run session_end", bin.display());
    assert!(
        !hook_command_binary_exists(&command),
        "a file without the exec bit cannot run a hook"
    );
    let settings = dir.join("settings.json");
    write_config(
        &settings,
        &json!({"hooks": {"SessionEnd": [{"hooks": [{"type": "command", "command": command}]}]}}),
    );
    assert_eq!(
        broken_cairn_hooks(&settings),
        vec![bin.display().to_string()]
    );
    let repaired = repair_hooks_value(&read_config(&settings), "claude").expect("repair");
    assert!(
        !repaired["hooks"]["SessionEnd"][0]["hooks"][0]["command"]
            .as_str()
            .is_some_and(|c| c.contains(&bin.display().to_string())),
        "the repair replaces the dead binary: {repaired}"
    );

    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert!(hook_command_binary_exists(&command));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[cfg(unix)]
fn a_grandchild_holding_the_pipes_cannot_block_the_caller() {
    // The child prints and exits at once; a background descendant keeps
    // its stdout and stderr open well past the grace period.
    let started = std::time::Instant::now();
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "echo done; /bin/sleep 12 & exit 0"]);
    let out =
        spawn_with_timeout(&mut command, std::time::Duration::from_secs(30), None).expect("child");
    let elapsed = started.elapsed();
    assert_eq!(out.code, Some(0));
    assert_eq!(out.stdout.trim(), "done");
    assert!(
        elapsed < std::time::Duration::from_secs(8),
        "the caller must not wait for the descendant's pipe EOF: {elapsed:?}"
    );
}
