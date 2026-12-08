//! Per-client installers, shared asset linking, and the client command runner.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cli_paths::home_dir;

use super::fs_merge::{
    agents_hub_dir, link_or_write_dir, link_or_write_file, merge_json_file, note_mcp_merge,
    write_file, write_tree,
};
use super::hooks::{broken_cairn_hooks, claude_hooks_block, cursor_hooks_json};
use super::paths_config::{
    agy_config_path, agy_mcp_config_json, auth_headers, daemon_mcp_url, mcp_config_json,
    opencode_format_mcp_config_json, which, zcode_mcp_config_json,
};
use super::templates::{
    agents_instructions, claude_agent_md, claude_command_md, claude_instructions, omp_agent_md,
    stamped, template,
};
use super::uninstall_strip::{
    rm_if_exists, rm_if_ours, rm_if_ours_any, rm_tree_if_cairn, rmdir_if_empty, strip_mcp_zcode,
};
use super::{InstallResult, SLASH_COMMANDS};

pub(super) fn uninstall_bases(ws: &Path, scope: &str) -> Vec<PathBuf> {
    match scope {
        "global" => vec![home_dir()],
        "all" => vec![ws.to_path_buf(), home_dir()],
        _ => vec![ws.to_path_buf()],
    }
}

fn link_shared_assets(
    base: &Path,
    client_dir: &str,
    agents_subdir: &str,
    force: bool,
    res: &mut InstallResult,
    dry_run: bool,
) {
    let client_root = base.join(client_dir);
    let agents_rel = Path::new("..").join("..").join(".agents");
    link_or_write_dir(
        &agents_rel.join("skills").join("cairn"),
        &client_root.join("skills").join("cairn"),
        force,
        res,
        dry_run,
    );
    for name in SLASH_COMMANDS {
        let fname = format!("{name}.md");
        link_or_write_file(
            &agents_rel.join("commands").join(&fname),
            &client_root.join("commands").join(&fname),
            &claude_command_md(name),
            force,
            res,
            dry_run,
        );
    }
    for (agent, tmpl) in [
        ("cairn-explorer.md", "cursor/cairn-explorer.json"),
        ("knowledge-steward.md", "cursor/knowledge-steward.json"),
    ] {
        link_or_write_file(
            &agents_rel.join("agents").join(agent),
            &client_root.join(agents_subdir).join(agent),
            &claude_agent_md(tmpl),
            force,
            res,
            dry_run,
        );
    }
}

pub(super) fn uninstall_shared_assets(
    base: &Path,
    client_dir: &str,
    agents_subdir: &str,
    res: &mut InstallResult,
) {
    let client_root = base.join(client_dir);
    rm_tree_if_cairn(&client_root.join("skills").join("cairn"), res);
    for name in SLASH_COMMANDS {
        let raw = template(&format!("commands/{name}.md"));
        let fm = claude_command_md(name);
        rm_if_ours_any(
            &client_root.join("commands").join(format!("{name}.md")),
            &[&fm, &raw],
            res,
        );
    }
    for (agent, tmpl) in [
        ("cairn-explorer.md", "cursor/cairn-explorer.json"),
        ("knowledge-steward.md", "cursor/knowledge-steward.json"),
    ] {
        rm_if_ours(
            &client_root.join(agents_subdir).join(agent),
            &claude_agent_md(tmpl),
            res,
        );
    }
    rm_if_exists(&client_root.join(agents_subdir).join("cairn-agent.md"), res);
    rmdir_if_empty(&client_root.join("commands"), res);
    rmdir_if_empty(&client_root.join(agents_subdir), res);
    rmdir_if_empty(&client_root.join("skills"), res);
    rmdir_if_empty(&client_root, res);
}

fn repair_global_hooks_if_broken(
    global_path: &Path,
    merger: &Value,
    client: &str,
    res: &mut InstallResult,
    dry_run: bool,
) {
    let broken = broken_cairn_hooks(global_path);
    if broken.is_empty() {
        return;
    }
    if dry_run {
        res.notes.push(format!(
            "[dry-run] Would repair broken cairn hook binary in {} (missing: {}).",
            global_path.display(),
            broken.join(", ")
        ));
        return;
    }
    let mut tmp = InstallResult::new(&res.client);
    if merge_json_file(global_path, merger, true, &mut tmp, client, false) {
        res.written.extend(tmp.written);
        res.notes.push(format!(
            "Repaired broken cairn hook binary in {} (missing: {}).",
            global_path.display(),
            broken.join(", ")
        ));
    } else {
        res.notes.extend(tmp.notes);
    }
}

pub(super) fn install_claude(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("claude");
    let base = if scope == "global" {
        home_dir()
    } else {
        workspace.to_path_buf()
    };

    if scope == "workspace" {
        if !merge_json_file(
            &base.join(".mcp.json"),
            &mcp_config_json(),
            force,
            &mut res,
            "mcpServers",
            dry_run,
        ) {
            return res;
        }
    } else if dry_run {
        res.notes.push(
            "[dry-run] Would register MCP globally via `claude mcp add --scope user`.".into(),
        );
    } else if which("claude").is_some() {
        let mut argv = vec![
            "claude".to_string(),
            "mcp".to_string(),
            "add".to_string(),
            "--transport".to_string(),
            "http".to_string(),
            "--scope".to_string(),
            "user".to_string(),
            "cairn".to_string(),
            daemon_mcp_url(),
        ];
        if let Some(headers) = auth_headers().as_object() {
            for (name, value) in headers {
                if let Some(value) = value.as_str() {
                    argv.push("--header".into());
                    argv.push(format!("{name}: {value}"));
                }
            }
        }
        let retry = "Re-run with the claude CLI on PATH or install per-workspace \
                     (scope=workspace).";
        match run_client_command(&argv, 15) {
            Ok(output) if output.success => {
                res.notes
                    .push("Registered MCP globally via `claude mcp add --scope user`.".into());
            }
            Ok(output) => res.fail(
                "register MCP globally with",
                "`claude mcp add --scope user`",
                &format!(
                    "exited {}: {}; {retry}",
                    output.code,
                    truncate_200(&output.message)
                ),
            ),
            Err(e) => res.fail(
                "register MCP globally with",
                "`claude mcp add --scope user`",
                &format!("{e}; {retry}"),
            ),
        }
    } else {
        res.fail(
            "register MCP globally with",
            "`claude mcp add --scope user`",
            "the `claude` CLI was not found on PATH. Claude Code does not read a \
             global ~/.mcp.json. Re-run with claude on PATH or use scope=workspace.",
        );
    }

    link_shared_assets(&base, ".claude", "agents", force, &mut res, dry_run);
    let hooks_merger = json!({ "hooks": claude_hooks_block() });
    if !merge_json_file(
        &base.join(".claude").join("settings.json"),
        &hooks_merger,
        force,
        &mut res,
        "claude",
        dry_run,
    ) {
        return res;
    }
    if scope == "workspace" {
        repair_global_hooks_if_broken(
            &home_dir().join(".claude").join("settings.json"),
            &hooks_merger,
            "claude",
            &mut res,
            dry_run,
        );
        let claude_md = workspace.join("CLAUDE.md");
        if !claude_md.exists() {
            write_file(&claude_md, &claude_instructions(), false, &mut res, dry_run);
        } else {
            res.skipped
                .push(format!("{} (exists; not overwritten)", claude_md.display()));
        }
    }
    res
}

pub(super) struct CommandOutput {
    pub(super) success: bool,
    pub(super) code: i32,
    pub(super) message: String,
}

pub(super) fn run_client_command(
    argv: &[String],
    timeout_secs: u64,
) -> Result<CommandOutput, String> {
    let mut command = std::process::Command::new(&argv[0]);
    command.args(&argv[1..]);
    let output = spawn_with_timeout(
        &mut command,
        std::time::Duration::from_secs(timeout_secs),
        None,
    )?;
    let message = if !output.stderr.trim().is_empty() {
        output.stderr.clone()
    } else {
        output.stdout.clone()
    };
    Ok(CommandOutput {
        success: output.code == Some(0),
        code: output.code.unwrap_or(-1),
        message,
    })
}

pub(crate) struct TimeoutOutput {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// Longest the pipes are still read after the child exited: a descendant that
/// inherited one must not hold the caller.
const PIPE_CLOSE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Run `command` within `timeout` (feeding optional `stdin`) using dedicated pipe threads.
/// After exit, pipes drain for at most `PIPE_CLOSE_GRACE` so inherited handles cannot stall the caller.
pub(crate) fn spawn_with_timeout(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
    stdin: Option<&str>,
) -> Result<TimeoutOutput, String> {
    use std::io::Write;
    use std::process::Stdio;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let feed = stdin.and_then(|input| {
        let input = input.to_owned();
        child.stdin.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let _ = pipe.write_all(input.as_bytes());
            })
        })
    });
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let threads: Vec<&std::thread::JoinHandle<()>> = [&stdout.0, &stderr.0]
                    .into_iter()
                    .chain(feed.as_ref())
                    .collect();
                settle(&threads);
                return Ok(TimeoutOutput {
                    code: status.code(),
                    stdout: collected(&stdout.1),
                    stderr: collected(&stderr.1),
                });
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("timed out".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Read `pipe` to EOF into a shared buffer on its own thread; the buffer stays
/// readable when the thread is not joined.
fn drain(
    pipe: Option<Box<dyn std::io::Read + Send>>,
) -> (
    std::thread::JoinHandle<()>,
    std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
) {
    let buffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = std::sync::Arc::clone(&buffer);
    let handle = std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        if let Some(mut pipe) = pipe {
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer_lock(&sink).extend_from_slice(&chunk[..n]),
                }
            }
        }
    });
    (handle, buffer)
}

/// The text read into `buffer` so far.
fn collected(buffer: &std::sync::Mutex<Vec<u8>>) -> String {
    String::from_utf8_lossy(&buffer_lock(buffer)).into_owned()
}

fn buffer_lock(buffer: &std::sync::Mutex<Vec<u8>>) -> std::sync::MutexGuard<'_, Vec<u8>> {
    buffer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Wait until every thread in `threads` finished or `PIPE_CLOSE_GRACE` passed;
/// unfinished threads are left running on their own.
fn settle(threads: &[&std::thread::JoinHandle<()>]) {
    let deadline = std::time::Instant::now() + PIPE_CLOSE_GRACE;
    while threads.iter().any(|t| !t.is_finished()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

pub(super) fn truncate_200(text: &str) -> String {
    text.trim().chars().take(200).collect()
}

pub(super) fn install_claude_desktop(
    _workspace: &Path,
    _force: bool,
    _dry_run: bool,
    _scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("claude-desktop");
    res.notes.push(
        "Claude Desktop supports no remote/URL MCP registration — unsupported, \
         skipped (no config written)."
            .into(),
    );
    res
}

pub(super) fn install_cursor(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("cursor");
    let base = if scope == "global" {
        home_dir()
    } else {
        workspace.to_path_buf()
    };
    if !merge_json_file(
        &base.join(".cursor").join("mcp.json"),
        &mcp_config_json(),
        force,
        &mut res,
        "mcpServers",
        dry_run,
    ) {
        return res;
    }
    write_file(
        &base.join(".cursor").join("rules").join("cairn.mdc"),
        &stamped(&template("cursor/cairn.mdc")),
        force,
        &mut res,
        dry_run,
    );
    write_file(
        &base
            .join(".cursor")
            .join("subagents")
            .join("cairn-explorer.json"),
        &template("cursor/cairn-explorer.json"),
        force,
        &mut res,
        dry_run,
    );
    write_file(
        &base
            .join(".cursor")
            .join("subagents")
            .join("knowledge-steward.json"),
        &template("cursor/knowledge-steward.json"),
        force,
        &mut res,
        dry_run,
    );
    let hooks_merger = cursor_hooks_json();
    if !merge_json_file(
        &base.join(".cursor").join("hooks.json"),
        &hooks_merger,
        force,
        &mut res,
        "cursor",
        dry_run,
    ) {
        return res;
    }
    if scope == "workspace" {
        repair_global_hooks_if_broken(
            &home_dir().join(".cursor").join("hooks.json"),
            &hooks_merger,
            "cursor",
            &mut res,
            dry_run,
        );
    }
    res.notes
        .push("Restart Cursor (or reload the window) to load the new MCP server.".into());
    res
}

pub(super) fn install_droid(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("droid");
    let base = if scope == "global" {
        home_dir()
    } else {
        workspace.to_path_buf()
    };
    link_shared_assets(&base, ".factory", "droids", force, &mut res, dry_run);

    if which("droid").is_some() {
        if dry_run {
            res.notes.push(
                "Would register MCP via `droid mcp add` (falls back to \
                 .factory/mcp.json on failure)."
                    .into(),
            );
        } else {
            let mut argv = vec![
                "droid".to_string(),
                "mcp".to_string(),
                "add".to_string(),
                "cairn".to_string(),
                daemon_mcp_url(),
                "--type".to_string(),
                "http".to_string(),
            ];
            if let Some(headers) = auth_headers().as_object() {
                for (name, value) in headers {
                    if let Some(value) = value.as_str() {
                        argv.push("--header".into());
                        argv.push(format!("{name}: {value}"));
                    }
                }
            }
            let mut registered = false;
            match run_client_command(&argv, 10) {
                Ok(output) if output.success => {
                    registered = true;
                    res.notes.push("Registered MCP via `droid mcp add`.".into());
                }
                Ok(output) => res.notes.push(format!(
                    "WARNING: `droid mcp add` exited {}: {}.",
                    output.code,
                    truncate_200(&output.message)
                )),
                Err(e) => res
                    .notes
                    .push(format!("WARNING: `droid mcp add` failed ({e}).")),
            }
            if !registered {
                if !merge_json_file(
                    &base.join(".factory").join("mcp.json"),
                    &mcp_config_json(),
                    force,
                    &mut res,
                    "mcpServers",
                    false,
                ) {
                    return res;
                }
                res.notes.push(
                    "Wrote .factory/mcp.json so the registration is present on \
                     the next droid run."
                        .into(),
                );
            }
        }
    } else {
        if !merge_json_file(
            &base.join(".factory").join("mcp.json"),
            &mcp_config_json(),
            force,
            &mut res,
            "mcpServers",
            dry_run,
        ) {
            return res;
        }
        res.notes.push(
            "droid CLI not found; wrote .factory/mcp.json (registers on next \
             droid run)."
                .into(),
        );
    }
    res.notes
        .push("Cron automation (e.g. `droid cron create`) requires the droid CLI on PATH.".into());
    res
}

pub(super) fn install_zcode(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("zcode");
    let base = if scope == "global" {
        home_dir()
    } else {
        workspace.to_path_buf()
    };
    let mcp_path = if scope == "global" {
        // The registration lives in the user-level CLI config; the
        // workspace-shaped config is cleared of it.
        let workspace_shaped = base.join(".zcode").join("config.json");
        if strip_mcp_zcode(&workspace_shaped, &mut res, dry_run) && !dry_run {
            res.notes.push(format!(
                "Stripped a stale cairn entry from {} (moved to ~/.zcode/cli/config.json).",
                workspace_shaped.display()
            ));
        }
        base.join(".zcode").join("cli").join("config.json")
    } else {
        base.join(".zcode").join("config.json")
    };
    if !merge_json_file(
        &mcp_path,
        &zcode_mcp_config_json(),
        force,
        &mut res,
        "zcode",
        dry_run,
    ) {
        return res;
    }

    link_shared_assets(&base, ".zcode", "agents", force, &mut res, dry_run);

    if scope == "workspace" {
        let agents_md = workspace.join("AGENTS.md");
        if !agents_md.exists() {
            write_file(&agents_md, &agents_instructions(), false, &mut res, dry_run);
        } else {
            res.skipped
                .push(format!("{} (exists; not overwritten)", agents_md.display()));
        }
    }
    res.notes
        .push("ZCode hook schema differs; use `cairn hooks install` for git automation.".into());
    res
}

pub(super) fn install_agy(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("agy");
    let cfg = agy_config_path();
    if !merge_json_file(
        &cfg,
        &agy_mcp_config_json(),
        force,
        &mut res,
        "mcpServers",
        dry_run,
    ) {
        return res;
    }
    let hub_skill = agents_hub_dir(workspace, scope)
        .join("skills")
        .join("cairn");
    let agy_skill = home_dir()
        .join(".gemini")
        .join("config")
        .join("skills")
        .join("cairn");
    link_or_write_dir(&hub_skill, &agy_skill, force, &mut res, dry_run);
    res.notes
        .push(format!("Global MCP config: {}", cfg.display()));
    if scope == "workspace" {
        res.notes.push(
            "agy reads only a global MCP config; the global path was written \
             even though workspace scope was requested."
                .into(),
        );
    }
    res.notes
        .push("Start or restart `agy` CLI to load the server.".into());
    res
}

pub(super) fn opencode_config_path(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir()
            .join(".config")
            .join("opencode")
            .join("opencode.json")
    } else {
        workspace.join("opencode.json")
    }
}

pub(super) fn install_opencode(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("opencode");
    let p = opencode_config_path(workspace, scope);
    if !merge_json_file(
        &p,
        &opencode_format_mcp_config_json(),
        force,
        &mut res,
        "opencode",
        dry_run,
    ) {
        return res;
    }
    note_mcp_merge(&mut res, &p, "under the `mcp` key (opencode's schema).");
    res.notes.push(
        "Skill (golden rules + tool-behaviors) reaches opencode via the \
         .agents/skills/ fallback."
            .into(),
    );
    res
}

pub(super) fn kilo_config_path(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" || scope == "all" {
        home_dir().join(".config").join("kilo").join("kilo.json")
    } else {
        workspace.join("kilo.json")
    }
}

pub(super) fn install_kilo(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("kilo");
    let p = kilo_config_path(workspace, scope);
    if !merge_json_file(
        &p,
        &opencode_format_mcp_config_json(),
        force,
        &mut res,
        "kilo",
        dry_run,
    ) {
        return res;
    }
    note_mcp_merge(&mut res, &p, "under the `mcp` key (kilo's schema).");
    res.notes.push(
        "Skill (golden rules + tool-behaviors) may reach kilo via the \
         .agents/skills/ fallback."
            .into(),
    );
    res
}

pub(super) fn omp_mcp_path(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir().join(".omp").join("agent").join("mcp.json")
    } else {
        workspace.join(".omp").join("mcp.json")
    }
}

pub(super) fn omp_agents_dir(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir().join(".omp").join("agent").join("agents")
    } else {
        workspace.join(".omp").join("agents")
    }
}

pub(super) fn install_omp(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("omp");
    let mcp_path = omp_mcp_path(workspace, scope);
    if !merge_json_file(
        &mcp_path,
        &mcp_config_json(),
        force,
        &mut res,
        "mcpServers",
        dry_run,
    ) {
        return res;
    }
    note_mcp_merge(&mut res, &mcp_path, "under the `mcpServers` key.");
    let agents_dir = omp_agents_dir(workspace, scope);
    write_file(
        &agents_dir.join("cairn-explorer.md"),
        &omp_agent_md("cursor/cairn-explorer.json"),
        force,
        &mut res,
        dry_run,
    );
    write_file(
        &agents_dir.join("knowledge-steward.md"),
        &omp_agent_md("cursor/knowledge-steward.json"),
        force,
        &mut res,
        dry_run,
    );
    res.notes.push(
        "Skill (golden rules + tool-behaviors) may reach omp via the \
         .agents/skills/ fallback (omp discovers `.agent[s]/skills`)."
            .into(),
    );
    res
}

pub(super) fn install_cross_tool(
    workspace: &Path,
    force: bool,
    dry_run: bool,
    scope: &str,
) -> InstallResult {
    let mut res = InstallResult::new("cross-tool");
    let hub = agents_hub_dir(workspace, scope);
    write_tree(&hub.join("skills").join("cairn"), force, &mut res, dry_run);
    for name in SLASH_COMMANDS {
        write_file(
            &hub.join("commands").join(format!("{name}.md")),
            &claude_command_md(name),
            force,
            &mut res,
            dry_run,
        );
    }
    write_file(
        &hub.join("agents").join("cairn-explorer.md"),
        &claude_agent_md("cursor/cairn-explorer.json"),
        force,
        &mut res,
        dry_run,
    );
    write_file(
        &hub.join("agents").join("knowledge-steward.md"),
        &claude_agent_md("cursor/knowledge-steward.json"),
        force,
        &mut res,
        dry_run,
    );
    res
}
