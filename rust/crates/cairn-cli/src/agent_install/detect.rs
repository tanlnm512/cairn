//! Client detection and installed-state checks.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::cli_paths::home_dir;

use super::clients_install::{kilo_config_path, omp_mcp_path, opencode_config_path};
use super::fs_merge::{cairn_hooks_in, load_json_or_none};
use super::hooks::hook_command_binary_exists;
use super::paths_config::{agy_config_path, claude_desktop_config_path, which};
use super::{Detection, HOOK_ENTRYPOINTS, MARKER};

/// Detect which AI coding clients are present for this workspace.
pub fn detect_clients(workspace: &Path) -> Vec<Detection> {
    let home = home_dir();
    let claude_cli = which("claude").is_some();
    let claude_ws = workspace.join(".claude").is_dir();
    let cursor = cursor_detection(workspace);
    let droid = droid_detection(workspace);
    let zcode = zcode_detection(&home);
    let desktop = claude_desktop_detection();
    let agy = agy_detection(&home);
    let opencode = opencode_detection(workspace, &home);
    let kilo = kilo_detection(workspace, &home);
    let omp = omp_detection(workspace, &home);
    let claude = Detection {
        client: "claude",
        detected: claude_cli || home.join(".claude").is_dir() || claude_ws,
        reason: if claude_cli {
            "claude CLI on PATH".into()
        } else if home.join(".claude").is_dir() {
            "~/.claude exists".into()
        } else if claude_ws {
            ".claude/ in workspace".into()
        } else {
            "not found".into()
        },
    };
    vec![
        claude, cursor, droid, zcode, desktop, agy, opencode, kilo, omp,
    ]
}

fn claude_desktop_detection() -> Detection {
    let cfg = claude_desktop_config_path();
    let file = cfg.exists();
    let dir = cfg.parent().is_some_and(Path::is_dir);
    Detection {
        client: "claude-desktop",
        detected: file || dir,
        reason: if file {
            "config file exists".into()
        } else if dir {
            format!(
                "{}/ app dir exists",
                cfg.parent()
                    .unwrap_or(Path::new(""))
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )
        } else {
            "not found".into()
        },
    }
}

fn cursor_detection(workspace: &Path) -> Detection {
    let cli = which("cursor").is_some();
    let app = Path::new("/Applications/Cursor.app").exists();
    Detection {
        client: "cursor",
        detected: cli || app || workspace.join(".cursor").is_dir(),
        reason: if cli {
            "cursor CLI on PATH".into()
        } else if app {
            "Cursor.app in /Applications".into()
        } else if workspace.join(".cursor").is_dir() {
            ".cursor/ in workspace".into()
        } else {
            "not found".into()
        },
    }
}

fn droid_detection(workspace: &Path) -> Detection {
    let cli = which("droid").is_some();
    Detection {
        client: "droid",
        detected: cli || workspace.join(".factory").is_dir(),
        reason: if cli {
            "droid CLI on PATH".into()
        } else if workspace.join(".factory").is_dir() {
            ".factory/ in workspace".into()
        } else {
            "not found".into()
        },
    }
}

fn zcode_detection(home: &Path) -> Detection {
    let found = home.join(".zcode").is_dir();
    Detection {
        client: "zcode",
        detected: found,
        reason: if found {
            "~/.zcode exists".into()
        } else {
            "not found".into()
        },
    }
}

fn agy_detection(home: &Path) -> Detection {
    let cli = which("agy").is_some();
    let dir = home.join(".gemini").join("antigravity-cli").is_dir();
    Detection {
        client: "agy",
        detected: cli || dir,
        reason: if cli {
            "agy CLI on PATH".into()
        } else if dir {
            "~/.gemini/antigravity-cli exists".into()
        } else {
            "not found".into()
        },
    }
}

fn opencode_detection(workspace: &Path, home: &Path) -> Detection {
    let cli = which("opencode").is_some();
    let ws = workspace.join(".opencode").is_dir();
    let global = home.join(".config").join("opencode").is_dir();
    Detection {
        client: "opencode",
        detected: cli || ws || global,
        reason: if cli {
            "opencode CLI on PATH".into()
        } else if ws {
            ".opencode/ in workspace".into()
        } else if global {
            "~/.config/opencode exists".into()
        } else {
            "not found".into()
        },
    }
}

fn kilo_detection(workspace: &Path, home: &Path) -> Detection {
    let cli = which("kilo").is_some();
    let ws_file = workspace.join("kilo.json").exists();
    let ws_dir = workspace.join(".kilo").is_dir();
    let global = home.join(".config").join("kilo").is_dir();
    Detection {
        client: "kilo",
        detected: cli || ws_file || ws_dir || global,
        reason: if cli {
            "kilo CLI on PATH".into()
        } else if ws_file {
            "kilo.json in workspace".into()
        } else if ws_dir {
            ".kilo/ in workspace".into()
        } else if global {
            "~/.config/kilo exists".into()
        } else {
            "not found".into()
        },
    }
}

fn omp_detection(workspace: &Path, home: &Path) -> Detection {
    let cli = which("omp").is_some();
    let ws = workspace.join(".omp").is_dir();
    let global = home.join(".omp").is_dir();
    Detection {
        client: "omp",
        detected: cli || ws || global,
        reason: if cli {
            "omp CLI on PATH".into()
        } else if ws {
            ".omp/ in workspace".into()
        } else if global {
            "~/.omp exists".into()
        } else {
            "not found".into()
        },
    }
}

/// True if a JSON file has a 'cairn' key in any supported MCP shape.
pub(super) fn json_has_cairn(path: &Path) -> bool {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return false;
    };
    let obj = data.as_object().expect("object");
    if obj
        .get("mcpServers")
        .and_then(Value::as_object)
        .is_some_and(|s| s.contains_key(MARKER))
    {
        return true;
    }
    if let Some(cairn) = obj.get(MARKER).and_then(Value::as_object)
        && ["url", "serverUrl", "command"]
            .iter()
            .any(|k| cairn.contains_key(*k))
    {
        return true;
    }
    if let Some(mcp) = obj.get("mcp").and_then(Value::as_object) {
        if mcp
            .get("servers")
            .and_then(Value::as_object)
            .is_some_and(|s| s.contains_key(MARKER))
        {
            return true;
        }
        if mcp.contains_key(MARKER) {
            return true;
        }
    }
    false
}

pub(super) fn hooks_have_cairn(path: &Path) -> bool {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return false;
    };
    let Some(hooks) = data.get("hooks").and_then(Value::as_object) else {
        return false;
    };
    let (found, commands) = cairn_hooks_in(hooks);
    !commands.is_empty()
        && HOOK_ENTRYPOINTS.iter().all(|ep| found.contains(ep))
        && commands.iter().all(|cmd| hook_command_binary_exists(cmd))
}

/// Each client's current cairn installation state, keyed in CLIENTS order.
pub fn check_installed(workspace: &Path) -> BTreeMap<String, bool> {
    let ws = workspace;
    let home = home_dir();
    let mut result = BTreeMap::new();
    result.insert(
        "claude".into(),
        json_has_cairn(&ws.join(".mcp.json"))
            || ws
                .join(".claude")
                .join("skills")
                .join("cairn")
                .join("SKILL.md")
                .exists()
            || home
                .join(".claude")
                .join("skills")
                .join("cairn")
                .join("SKILL.md")
                .exists()
            || hooks_have_cairn(&home.join(".claude").join("settings.json"))
            || json_has_cairn(&home.join(".claude.json")),
    );
    result.insert(
        "claude-desktop".into(),
        json_has_cairn(&claude_desktop_config_path()),
    );
    result.insert(
        "cursor".into(),
        json_has_cairn(&ws.join(".cursor").join("mcp.json"))
            || ws.join(".cursor").join("rules").join("cairn.mdc").exists()
            || json_has_cairn(&home.join(".cursor").join("mcp.json")),
    );
    result.insert(
        "droid".into(),
        ws.join(".factory")
            .join("skills")
            .join("cairn")
            .join("SKILL.md")
            .exists()
            || home
                .join(".factory")
                .join("skills")
                .join("cairn")
                .join("SKILL.md")
                .exists()
            || json_has_cairn(&ws.join(".factory").join("mcp.json"))
            || json_has_cairn(&home.join(".factory").join("mcp.json")),
    );
    result.insert(
        "zcode".into(),
        json_has_cairn(&ws.join(".zcode").join("config.json"))
            || json_has_cairn(&home.join(".zcode").join("config.json"))
            || json_has_cairn(&home.join(".zcode").join("cli").join("config.json")),
    );
    result.insert("agy".into(), json_has_cairn(&agy_config_path()));
    result.insert(
        "opencode".into(),
        json_has_cairn(&ws.join("opencode.json"))
            || json_has_cairn(&home.join(".config").join("opencode").join("opencode.json")),
    );
    result.insert(
        "kilo".into(),
        json_has_cairn(&ws.join("kilo.json"))
            || json_has_cairn(&home.join(".config").join("kilo").join("kilo.json")),
    );
    result.insert(
        "omp".into(),
        json_has_cairn(&ws.join(".omp").join("mcp.json"))
            || json_has_cairn(&home.join(".omp").join("agent").join("mcp.json")),
    );
    result
}

/// Each client's cairn installation state for the files `scope` (`workspace`
/// or `global`) writes, keyed in CLIENTS order.
pub fn check_installed_for_scope(workspace: &Path, scope: &str) -> BTreeMap<String, bool> {
    let global = scope == "global";
    let base = |always_home: bool| {
        if global || always_home {
            home_dir()
        } else {
            workspace.to_path_buf()
        }
    };
    let claude = base(false);
    let cursor = base(false);
    let droid = base(false);
    let zcode = if global {
        base(false).join(".zcode").join("cli").join("config.json")
    } else {
        base(false).join(".zcode").join("config.json")
    };
    [
        (
            "claude",
            (!global && json_has_cairn(&claude.join(".mcp.json")))
                || claude
                    .join(".claude")
                    .join("skills")
                    .join("cairn")
                    .join("SKILL.md")
                    .exists()
                || hooks_have_cairn(&claude.join(".claude").join("settings.json"))
                || (global && json_has_cairn(&home_dir().join(".claude.json"))),
        ),
        (
            "claude-desktop",
            json_has_cairn(&claude_desktop_config_path()),
        ),
        (
            "cursor",
            json_has_cairn(&cursor.join(".cursor").join("mcp.json"))
                || cursor
                    .join(".cursor")
                    .join("rules")
                    .join("cairn.mdc")
                    .exists(),
        ),
        (
            "droid",
            droid
                .join(".factory")
                .join("skills")
                .join("cairn")
                .join("SKILL.md")
                .exists()
                || json_has_cairn(&droid.join(".factory").join("mcp.json")),
        ),
        ("zcode", json_has_cairn(&zcode)),
        ("agy", json_has_cairn(&agy_config_path())),
        (
            "opencode",
            json_has_cairn(&opencode_config_path(workspace, scope)),
        ),
        ("kilo", json_has_cairn(&kilo_config_path(workspace, scope))),
        ("omp", json_has_cairn(&omp_mcp_path(workspace, scope))),
    ]
    .into_iter()
    .map(|(client, installed)| (client.to_string(), installed))
    .collect()
}

/// The cairn registration entry from any supported client config shape.
pub fn registration_entry(config_path: &Path) -> Option<Value> {
    if !config_path.to_string_lossy().ends_with(".json") {
        return None;
    }
    let data = load_json_or_none(config_path).filter(Value::is_object)?;
    cairn_entry_in(&data)
}

/// The cairn registration entry inside a parsed client config.
pub(super) fn cairn_entry_in(data: &Value) -> Option<Value> {
    let obj = data.as_object()?;
    let mut candidates: Vec<Value> = Vec::new();
    if let Some(servers) = obj.get("mcpServers").and_then(Value::as_object)
        && let Some(entry) = servers.get(MARKER)
    {
        candidates.push(entry.clone());
    }
    if let Some(mcp) = obj.get("mcp").and_then(Value::as_object) {
        if let Some(nested) = mcp.get("servers").and_then(Value::as_object)
            && let Some(entry) = nested.get(MARKER)
        {
            candidates.push(entry.clone());
        }
        if let Some(entry) = mcp.get(MARKER) {
            candidates.push(entry.clone());
        }
    }
    if let Some(entry) = obj.get(MARKER) {
        candidates.push(entry.clone());
    }
    candidates.into_iter().find(Value::is_object)
}

/// The daemon URL of a URL-based registration (`url` / agy's `serverUrl`).
pub fn registration_url(entry: &Value) -> Option<String> {
    for key in ["url", "serverUrl"] {
        if let Some(value) = entry.get(key).and_then(Value::as_str)
            && !value.is_empty()
        {
            return Some(value.to_string());
        }
    }
    None
}
