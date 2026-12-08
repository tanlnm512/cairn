//! Daemon URL, auth headers, and per-client MCP config shapes and paths.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::cli_paths::home_dir;

pub(crate) fn which(name: &str) -> Option<PathBuf> {
    cairn_store::exec::which(name)
}

/// The managed daemon's MCP URL (its actual bind when discoverable, else the default).
pub fn daemon_mcp_url() -> String {
    let (port, host) = cairn_daemon::lifecycle::daemon_bind();
    cairn_daemon::lifecycle::mcp_url(
        port.unwrap_or(cairn_daemon::lifecycle::DEFAULT_PORT),
        host.as_deref()
            .unwrap_or(cairn_daemon::lifecycle::DEFAULT_HOST),
    )
}

/// Authorization header object for the daemon's client key (env, then the
/// persisted file), or an empty object.
pub fn auth_headers() -> Value {
    match cairn_daemon::auth::client_key() {
        Some(key) => json!({ "Authorization": format!("Bearer {key}") }),
        None => json!({}),
    }
}

fn url_entry(url_key: &str) -> Value {
    let mut entry = Map::new();
    entry.insert("type".into(), Value::String("http".into()));
    entry.insert(url_key.into(), Value::String(daemon_mcp_url()));
    let headers = auth_headers();
    if let Some(obj) = headers.as_object()
        && !obj.is_empty()
    {
        entry.insert("headers".into(), headers);
    }
    Value::Object(entry)
}

/// OpenCode/Kilo MCP entry pointing at the shared daemon URL.
pub fn opencode_format_mcp_config_json() -> Value {
    let mut entry = Map::new();
    entry.insert("type".into(), Value::String("remote".into()));
    entry.insert("url".into(), Value::String(daemon_mcp_url()));
    entry.insert("enabled".into(), Value::Bool(true));
    let headers = auth_headers();
    if let Some(obj) = headers.as_object()
        && !obj.is_empty()
    {
        entry.insert("headers".into(), headers);
    }
    json!({ "mcp": { "cairn": Value::Object(entry) } })
}

/// The shared mcpServers config: a URL+key entry for the daemon.
pub fn mcp_config_json() -> Value {
    json!({ "mcpServers": { "cairn": url_entry("url") } })
}

/// ZCode MCP entry nested under mcp.servers.<name>, pinned to the legacy protocol era.
pub fn zcode_mcp_config_json() -> Value {
    let mut entry = url_entry("url");
    if let Some(obj) = entry.as_object_mut() {
        // Constraint: zcode's MCP codec cannot send its own pool ping probe.
        obj.insert("protocolVersion".into(), Value::String("legacy".into()));
    }
    json!({ "mcp": { "servers": { "cairn": entry } } })
}

/// AGY MCP entry (serverUrl surface) pointing at the daemon URL.
pub fn agy_mcp_config_json() -> Value {
    json!({ "mcpServers": { "cairn": url_entry("serverUrl") } })
}

/// Claude Desktop's per-OS global MCP config path.
pub fn claude_desktop_config_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    return home_dir()
        .join("Library")
        .join("Application Support")
        .join("Claude")
        .join("claude_desktop_config.json");
    #[cfg(windows)]
    return std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir())
        .join("Claude")
        .join("claude_desktop_config.json");
    #[cfg(not(any(target_os = "macos", windows)))]
    return home_dir()
        .join(".config")
        .join("Claude")
        .join("claude_desktop_config.json");
}

/// agy's per-OS global MCP config path.
pub fn agy_config_path() -> PathBuf {
    #[cfg(windows)]
    return std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir())
        .join("gemini")
        .join("config")
        .join("mcp_config.json");
    #[cfg(target_os = "macos")]
    return home_dir()
        .join(".gemini")
        .join("config")
        .join("mcp_config.json");
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config"));
        base.join("gemini").join("config").join("mcp_config.json")
    }
}
