//! Agent-integration installer: detection, JSON merges, and per-client installers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::agent_templates as templates;
use crate::targz::{AtomicOpts, Mode};

/// An installed client file: synced, the replaced file's permission bits.
const SYNCED_PRESERVING: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Preserve,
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
const HOOK_ENTRYPOINTS: [&str; 4] = [
    "post_edit",
    "session_end",
    "post_tool_failure",
    "session_start",
];

// --- result tracking -----------------------------------------------------------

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

// --- shared path / config resolution ---------------------------------------------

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

// --- template readers (with transformations) -----------------------------------------

/// Ownership marker stamped into every markdown file cairn writes, alone on
/// its own line: a file carrying that line is cairn-owned and removed by
/// uninstall.
const GENERATED_MARKER: &str = "<!-- cairn:generated -->";

fn template(rel: &str) -> String {
    templates::read(rel)
        .unwrap_or_else(|| panic!("template {rel} not vendored"))
        .to_string()
}

/// `markdown` with the ownership marker after its frontmatter, else at the top.
fn stamped(markdown: &str) -> String {
    let Some(rest) = markdown.strip_prefix("---\n") else {
        return format!("{GENERATED_MARKER}\n\n{markdown}");
    };
    match rest.find("\n---\n") {
        Some(end) => {
            let head = &markdown[..4 + end + 5];
            let body = markdown[head.len()..].trim_start_matches('\n');
            format!("{head}\n{GENERATED_MARKER}\n\n{body}")
        }
        None => format!("{GENERATED_MARKER}\n\n{markdown}"),
    }
}

/// True when `text` has the ownership marker as a whole line; a quoted
/// mention inside a line does not count.
fn has_marker_line(text: &str) -> bool {
    text.lines().any(|line| line.trim() == GENERATED_MARKER)
}

/// True when the text file at `path` carries the cairn ownership marker line.
fn carries_marker(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| has_marker_line(&text))
}

/// Slash-command body with Claude Code frontmatter prepended.
pub fn claude_command_md(name: &str) -> String {
    let body = template(&format!("commands/{name}.md"));
    let first_line = body
        .lines()
        .find(|ln| !ln.trim().is_empty())
        .unwrap_or(name);
    let desc = first_line
        .trim_start_matches('#')
        .trim()
        .chars()
        .take(120)
        .collect::<String>();
    stamped(&format!("---\ndescription: {desc}\n---\n\n{body}"))
}

fn subagent_def(template_name: &str) -> Map<String, Value> {
    let parsed: Value = serde_json::from_str(&template(template_name))
        .unwrap_or_else(|e| panic!("subagent template {template_name}: {e}"));
    parsed.as_object().cloned().expect("subagent object")
}

fn subagent_tools_line(sub: &Map<String, Value>) -> (String, bool) {
    let readonly = sub
        .get("readonly")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mcp_tools = sub
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(Value::as_str)
                .map(|t| format!("mcp__cairn__{t}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let builtins: Vec<String> = if readonly {
        ["Read", "Grep", "Glob", "LS"]
            .into_iter()
            .map(String::from)
            .collect()
    } else {
        sub.get("extra_tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut parts = builtins;
    if !mcp_tools.is_empty() {
        parts.push(mcp_tools);
    }
    (parts.join(", "), !parts.is_empty())
}

/// Cursor subagent definition rendered as Claude Code agent markdown.
pub fn claude_agent_md(template_name: &str) -> String {
    let sub = subagent_def(template_name);
    let model = sub
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("inherit");
    let (tools_line, has_tools) = subagent_tools_line(&sub);
    let mut lines = vec![
        "---".to_string(),
        format!("name: {}", scalar_str(sub.get("name"), "")),
        format!("description: {}", scalar_str(sub.get("description"), "")),
    ];
    if has_tools {
        lines.push(format!("tools: {tools_line}"));
    }
    lines.push(format!("model: {model}"));
    lines.push(r#"mcpServers: ["cairn"]"#.to_string());
    lines.push(r#"skills: ["cairn"]"#.to_string());
    lines.push("effort: low".to_string());
    if sub
        .get("is_background")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        lines.push("background: true".to_string());
    }
    lines.push("---".to_string());
    lines.push(String::new());
    lines.push(scalar_str(sub.get("prompt"), ""));
    stamped(&(lines.join("\n") + "\n"))
}

fn scalar_str(value: Option<&Value>, default: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| default.to_string())
}

/// Cursor subagent definition rendered as an omp task-agent file.
pub fn omp_agent_md(template_name: &str) -> String {
    let sub = subagent_def(template_name);
    let readonly = sub
        .get("readonly")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut tools: Vec<String> = if readonly {
        ["read", "grep", "glob"]
            .into_iter()
            .map(String::from)
            .collect()
    } else {
        sub.get("extra_tools")
            .and_then(Value::as_array)
            .map(|ts| {
                ts.iter()
                    .filter_map(Value::as_str)
                    .map(|t| t.to_lowercase())
                    .collect()
            })
            .unwrap_or_default()
    };
    if let Some(ts) = sub.get("tools").and_then(Value::as_array) {
        tools.extend(
            ts.iter()
                .filter_map(Value::as_str)
                .map(|t| format!("mcp__cairn_{t}")),
        );
    }
    let mut lines = vec![
        "---".to_string(),
        format!("name: {}", scalar_str(sub.get("name"), "")),
        format!("description: {}", scalar_str(sub.get("description"), "")),
    ];
    if !tools.is_empty() {
        lines.push(format!("tools: {}", tools.join(", ")));
    }
    lines.push("---".to_string());
    lines.push(String::new());
    lines.push(scalar_str(sub.get("prompt"), ""));
    stamped(&(lines.join("\n") + "\n"))
}

fn transport_note() -> String {
    format!(
        "- Transport: HTTP, shared daemon at {} (one process serves every MCP \
         client; authenticated by the persisted API key).\n- Start the daemon \
         with `cairn connect`; manage it via `cairn serve start` / `stop` / \
         `status`. Do not run a second `cairn serve` against the same store.",
        daemon_mcp_url()
    )
}

fn instructions_body() -> String {
    include_str!("../templates/instructions_body.md").to_string()
}

/// CLAUDE.md instruction file content.
pub fn claude_instructions() -> String {
    stamped(&format!(
        "# Codebase Intelligence (Cairn)\n\nThis workspace is connected to the \
         cairn knowledge system. Use these tools\nto understand the codebase \
         before making changes. Start with the router, drill\ndown with \
         layer-specific tools.\n\n{}\n\n{}",
        transport_note(),
        instructions_body()
    ))
}

/// AGENTS.md instruction file content.
pub fn agents_instructions() -> String {
    stamped(&format!(
        "# Codebase Intelligence System\n\nThis workspace uses a local \
         knowledge graph (cairn) for codebase intelligence.\nAll AI coding \
         agents working in this workspace should use these tools.\n\n## MCP \
         Server\n- Name: `cairn` (auto-connected at session start)\n{}\n- 26 \
         tools across 4 layers: graph + federation (13), knowledge base + \
         compass (5), memory (2), knowledge docs + wiki (6)\n  (`explore` is \
         the recommended first call -- it aggregates the graph layer)\n\n{}",
        transport_note(),
        instructions_body()
    ))
}

// --- hooks ---------------------------------------------------------------------

/// The `cairn` an installed hook command runs: the PATH entry (stable across
/// upgrades), else this binary, else a bare name for the agent's shell.
fn cairn_for_hooks() -> String {
    if let Some(found) = which("cairn") {
        return found.to_string_lossy().into_owned();
    }
    if let Ok(exe) = std::env::current_exe() {
        if exe
            .file_name()
            .is_some_and(cairn_daemon::lifecycle::is_cairn_binary_name)
        {
            return exe.to_string_lossy().into_owned();
        }
        // Prefer the cargo bin sibling over a test-harness exe so hook
        // commands keep the `cairn hooks run` shape in any environment.
        if let Some(dir) = exe.parent().and_then(|deps| deps.parent()) {
            for name in ["cairn", "cairn.exe"] {
                let bin = dir.join(name);
                if bin.is_file() {
                    return bin.to_string_lossy().into_owned();
                }
            }
        }
        return exe.to_string_lossy().into_owned();
    }
    "cairn".to_string()
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn cairn_home_prefix() -> String {
    let home = crate::store_paths::current_cairn_home();
    let default = home_dir().join(".cairn");
    if home == crate::store_paths::resolve_path(&default) {
        return String::new();
    }
    format!("CAIRN_HOME={} ", shell_quote(&home.to_string_lossy()))
}

/// Quoted hook command for one entrypoint, with a non-default home prefix.
pub fn claude_hook_command(entrypoint: &str) -> String {
    format!(
        "{}{} hooks run {entrypoint}",
        cairn_home_prefix(),
        shell_quote(&cairn_for_hooks())
    )
}

/// Substrings identifying a cairn-written hook command for `entrypoint`.
fn hook_command_markers(entrypoint: &str) -> [String; 4] {
    [
        format!("cairn' hooks run {entrypoint}"),
        format!("cairn hooks run {entrypoint}"),
        format!("cairn.exe' hooks run {entrypoint}"),
        format!("cairn.exe hooks run {entrypoint}"),
    ]
}

/// Shape test for a cairn-written hook command, robust to the binary's
/// platform spelling (quoted, `.exe`, absolute path, home export prefix).
fn looks_like_cairn_hook(cmd: &str) -> bool {
    cmd.contains(" hooks run ") && cmd.to_lowercase().contains("cairn")
}

/// Parse one shell word (single/double quotes and backslash escapes), returning
/// the unquoted word and the remainder of the string.
fn parse_shell_word(s: &str) -> (String, &str) {
    let mut out = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = s.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if !in_single && !in_double && ch.is_ascii_whitespace() {
            return (out, &s[idx..]);
        }
        if !in_double && ch == '\'' {
            in_single = !in_single;
        } else if !in_single && ch == '"' {
            in_double = !in_double;
        } else if !in_single && ch == '\\' {
            if let Some((_, next)) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    (out, "")
}

/// Executable path or name invoked by a cairn hook command string.
pub fn hook_command_binary(cmd: &str) -> Option<String> {
    let (prefix, _) = cmd.split_once(" hooks run ")?;
    let mut rest = prefix.trim_start();
    if let Some(after_eq) = rest.strip_prefix("CAIRN_HOME=") {
        let (_, tail) = parse_shell_word(after_eq);
        rest = tail.trim_start();
    }
    if rest.is_empty() {
        return None;
    }
    let (bin, _) = parse_shell_word(rest);
    (!bin.is_empty()).then_some(bin)
}

/// True when the executable referenced by a cairn hook command is runnable:
/// an embedded path needs its exec bit, a bare name must be on PATH.
pub fn hook_command_binary_exists(cmd: &str) -> bool {
    let Some(bin) = hook_command_binary(cmd) else {
        return false;
    };
    if bin.contains('/') || bin.contains('\\') {
        cairn_store::exec::is_executable(Path::new(&bin))
    } else {
        which(&bin).is_some()
    }
}

/// Distinct missing binary paths referenced by cairn hooks in `path`.
pub fn broken_cairn_hooks(path: &Path) -> Vec<String> {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return Vec::new();
    };
    let Some(hooks) = data.get("hooks").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut broken = Vec::new();
    for entries in hooks.values() {
        let Some(entries) = entries.as_array() else {
            continue;
        };
        for entry in entries {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            for cmd in entry_commands(obj) {
                if looks_like_cairn_hook(&cmd) && !hook_command_binary_exists(&cmd) {
                    let bin = hook_command_binary(&cmd).unwrap_or(cmd);
                    if !broken.contains(&bin) {
                        broken.push(bin);
                    }
                }
            }
        }
    }
    broken
}

/// Merge fresh cairn hook commands for `client` (`claude` | `cursor`) into `existing`.
pub fn repair_hooks_value(existing: &Value, client: &str) -> Option<Value> {
    let obj = existing.as_object()?.clone();
    let addition = match client {
        "claude" => json!({ "hooks": claude_hooks_block() }),
        "cursor" => cursor_hooks_json(),
        _ => return None,
    };
    let merged = deep_merge(obj, addition.as_object()?.clone(), client);
    Some(Value::Object(merged))
}

/// Claude Code hooks block (flat hooks.<Event> shape).
pub fn claude_hooks_block() -> Value {
    let command = |ep: &str| json!({ "type": "command", "command": claude_hook_command(ep) });
    json!({
        "PostToolUse": [
            { "matcher": "Edit|Write|MultiEdit", "hooks": [command("post_edit")] },
        ],
        "PostToolUseFailure": [ { "hooks": [command("post_tool_failure")] } ],
        "SessionEnd": [ { "hooks": [command("session_end")] } ],
        "SessionStart": [
            { "matcher": "startup", "hooks": [command("session_start")] },
        ],
    })
}

/// Cursor hooks.json content: `version` is required and `timeout` counts seconds.
pub fn cursor_hooks_json() -> Value {
    json!({
        "version": 1,
        "hooks": {
            "afterFileEdit": [
                { "command": claude_hook_command("post_edit"), "timeout": 10 }
            ],
            "sessionEnd": [
                { "command": claude_hook_command("session_end"), "timeout": 60 }
            ],
        }
    })
}

/// Events treated as stale bindings for `client`: the block for `client`
/// replaces any cairn hook found there.
fn superseded_hook_events(client: &str) -> &'static [&'static str] {
    match client {
        "claude" => &["Stop"],
        "cursor" => &["afterSessionEnd"],
        _ => &[],
    }
}

fn entry_commands(entry: &Map<String, Value>) -> Vec<String> {
    let mut commands = Vec::new();
    if let Some(inner) = entry.get("hooks").and_then(Value::as_array) {
        for hook in inner {
            if let Some(cmd) = hook.get("command").and_then(Value::as_str) {
                commands.push(cmd.to_string());
            }
        }
    }
    if let Some(cmd) = entry.get("command").and_then(Value::as_str) {
        commands.push(cmd.to_string());
    }
    commands
}

fn entry_entrypoints(entry: &Map<String, Value>) -> Vec<&'static str> {
    let mut found = Vec::new();
    for cmd in entry_commands(entry) {
        for ep in HOOK_ENTRYPOINTS {
            if hook_command_markers(ep).iter().any(|m| cmd.contains(m)) {
                found.push(ep);
            }
        }
    }
    found
}

/// `entry` with cairn's hook commands removed (nested `hooks[]` objects and a
/// flat `command` alike); None when nothing runnable remains.
fn without_cairn_hooks(entry: &Value) -> Option<Value> {
    let Some(obj) = entry.as_object() else {
        return Some(entry.clone());
    };
    if obj
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(looks_like_cairn_hook)
    {
        return None;
    }
    let mut rest = obj.clone();
    let Some(inner) = rest.get_mut("hooks").and_then(Value::as_array_mut) else {
        return Some(entry.clone());
    };
    let before = inner.len();
    inner.retain(|hook| {
        !hook
            .as_object()
            .and_then(|h| h.get("command"))
            .and_then(Value::as_str)
            .is_some_and(looks_like_cairn_hook)
    });
    if inner.len() == before {
        return Some(entry.clone());
    }
    if inner.is_empty() {
        return None;
    }
    Some(Value::Object(rest))
}

/// `entries` without cairn's hooks; true when any entry was removed or altered.
fn strip_cairn_entries(entries: &[Value]) -> (Vec<Value>, bool) {
    let mut kept = Vec::new();
    let mut changed = false;
    for entry in entries {
        match without_cairn_hooks(entry) {
            Some(rest) => {
                changed |= &rest != entry;
                kept.push(rest);
            }
            None => changed = true,
        }
    }
    (kept, changed)
}

/// Remove cairn's hooks from `hooks[event]`, dropping the event when nothing
/// remains; true when anything changed.
fn strip_hook_event(hooks: &mut Map<String, Value>, event: &str) -> bool {
    let Some(entries) = hooks.get(event).and_then(Value::as_array) else {
        return false;
    };
    let (kept, changed) = strip_cairn_entries(entries);
    if !changed {
        return false;
    }
    if kept.is_empty() {
        hooks.remove(event);
    } else {
        hooks.insert(event.to_string(), Value::Array(kept));
    }
    true
}

// --- file writers ------------------------------------------------------------------

/// Create `path`'s parent directories, then write `content` through a synced
/// temp file and rename; an existing file keeps its permission bits on the replacement.
fn write_agent_file(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::targz::write_renamed_with(path, content.as_bytes(), &SYNCED_PRESERVING)
}

/// The JSON value of `path`: strict JSON, or JSONC (BOM, comments, trailing
/// commas) stripped; None when unreadable or not JSON.
fn load_json_or_none(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_lenient_json(&text)
}

fn parse_lenient_json(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    serde_json::from_str(&strip_jsonc(text)).ok()
}

/// `text` without a leading BOM, `//` and `/* */` comments, and trailing
/// commas; string contents are left untouched.
fn strip_jsonc(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push(c);
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            ',' => {
                let mut lookahead = chars.clone();
                let next_non_space = lookahead.by_ref().find(|c| !c.is_whitespace());
                if matches!(next_non_space, Some(']') | Some('}')) {
                    continue;
                }
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn write_file(path: &Path, content: &str, force: bool, res: &mut InstallResult, dry_run: bool) {
    if path.exists() && !force {
        res.add(path, true);
        return;
    }
    if dry_run {
        res.written.push(format!("would write {}", path.display()));
        return;
    }
    match write_agent_file(path, content) {
        Ok(()) => res.add(path, false),
        Err(e) => res.fail("write", &path.display().to_string(), &e.to_string()),
    }
}

/// Shared `.agents/` hub directory for `scope` (`global` -> `~/.agents`, else `<ws>/.agents`).
pub fn agents_hub_dir(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir().join(".agents")
    } else {
        workspace.to_path_buf().join(".agents")
    }
}

fn write_tree(dest_dir: &Path, force: bool, res: &mut InstallResult, dry_run: bool) {
    for (rel, content) in templates::skill_tree() {
        write_file(&dest_dir.join(rel), &stamped(content), force, res, dry_run);
    }
}

fn create_dir_symlink(link_target: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(link_target, dest)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(link_target, dest)
    }
}

fn create_file_symlink(link_target: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(link_target, dest)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(link_target, dest)
    }
}

/// Delete the symlink entry itself, never its target; Windows needs remove_dir
/// for directory links (DeleteFileW cannot delete a directory reparse point).
fn remove_symlink(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::remove_file(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        let dir_link = std::fs::symlink_metadata(path)
            .map(|m| m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0)
            .unwrap_or(false);
        if dir_link {
            std::fs::remove_dir(path)
        } else {
            std::fs::remove_file(path)
        }
    }
}

fn prepare_symlink_slot(dest: &Path, force: bool, res: &mut InstallResult, dry_run: bool) -> bool {
    if let Ok(meta) = dest.symlink_metadata() {
        if dest.exists() && !force {
            res.add(dest, true);
            return false;
        }
        if dry_run {
            res.written.push(format!("would write {}", dest.display()));
            return false;
        }
        if meta.file_type().is_symlink() {
            let _ = remove_symlink(dest);
        } else if meta.is_file() {
            let _ = std::fs::remove_file(dest);
        } else if meta.is_dir() {
            let mut scratch = InstallResult::new("");
            rm_tree_if_cairn(dest, &mut scratch);
        }
    } else if dry_run {
        res.written.push(format!("would write {}", dest.display()));
        return false;
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    true
}

fn link_or_write_dir(
    link_target: &Path,
    dest_dir: &Path,
    force: bool,
    res: &mut InstallResult,
    dry_run: bool,
) {
    if !prepare_symlink_slot(dest_dir, force, res, dry_run) {
        return;
    }
    if !dest_dir.exists() && create_dir_symlink(link_target, dest_dir).is_ok() {
        res.add(dest_dir, false);
        return;
    }
    write_tree(dest_dir, force, res, dry_run);
}

fn link_or_write_file(
    link_target: &Path,
    dest_file: &Path,
    fallback_content: &str,
    force: bool,
    res: &mut InstallResult,
    dry_run: bool,
) {
    if !prepare_symlink_slot(dest_file, force, res, dry_run) {
        return;
    }
    if !dest_file.exists() && create_file_symlink(link_target, dest_file).is_ok() {
        res.add(dest_file, false);
        return;
    }
    write_file(dest_file, fallback_content, force, res, dry_run);
}

/// Copy `path` to `backup` with its permission bits; false when either step fails.
pub(crate) fn copy_to_backup(path: &Path, backup: &Path) -> bool {
    std::fs::copy(path, backup).is_ok()
}

fn backup_to_bak(path: &Path, reason: &str, res: &mut InstallResult, dry_run: bool) -> bool {
    let mut backup = path.with_file_name(format!(
        "{}.bak",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    if backup.exists() {
        let mut n = 1;
        loop {
            backup = path.with_file_name(format!(
                "{}.bak.{n}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            if !backup.exists() {
                break;
            }
            n += 1;
        }
    }
    if dry_run {
        res.written.push(format!(
            "would back up {reason} {} -> {}",
            path.display(),
            backup.display()
        ));
        return true;
    }
    if copy_to_backup(path, &backup) {
        res.written.push(format!(
            "backed up {reason} {} -> {}",
            path.display(),
            backup.display()
        ));
        true
    } else {
        res.failed
            .push(format!("{}: could not back it up", path.display()));
        res.notes.push(format!(
            "install failed: refusing to overwrite {reason} config {}: could not back it up; \
             fix or remove the file and re-run. Other clients continued.",
            path.display()
        ));
        false
    }
}

fn merge_keys_non_object(existing: &Map<String, Value>, merger: &Map<String, Value>) -> bool {
    ["mcpServers", "mcp", "hooks"]
        .iter()
        .any(|key| merger.contains_key(*key) && existing.get(*key).is_some_and(|v| !v.is_object()))
}

fn merge_json_file(
    path: &Path,
    merger: &Value,
    force: bool,
    res: &mut InstallResult,
    config_key: &str,
    dry_run: bool,
) -> bool {
    let mut existing = Map::new();
    if path.exists() {
        match load_json_or_none(path) {
            None => {
                if !backup_to_bak(path, "malformed", res, dry_run) {
                    return false;
                }
            }
            Some(loaded @ Value::Object(_)) => {
                let obj = loaded.as_object().expect("object");
                if merge_keys_non_object(obj, merger.as_object().unwrap_or(obj))
                    && !backup_to_bak(path, "non-object", res, dry_run)
                {
                    return false;
                }
                existing = obj.clone();
            }
            Some(_) => {
                if !backup_to_bak(path, "non-object", res, dry_run) {
                    return false;
                }
            }
        }
    }

    let merger_obj = merger.as_object().cloned().unwrap_or_default();
    if already_installed(&existing, &merger_obj, config_key) && !force {
        res.add(path, true);
        return true;
    }

    let merged = deep_merge(existing, merger_obj, config_key);
    if dry_run {
        res.written
            .push(format!("would merge into {}", path.display()));
        note_embedded_key_in(path, &Value::Object(merged), res, true);
        return true;
    }

    let body = crate::json_compat::dumps(&Value::Object(merged)) + "\n";
    match write_agent_file(path, &body) {
        Ok(()) => res.add(path, false),
        Err(e) => {
            res.fail("write", &path.display().to_string(), &e.to_string());
            return false;
        }
    }
    true
}

fn note_mcp_merge(res: &mut InstallResult, path: &Path, detail: &str) {
    let shown = path.to_string_lossy();
    if res.failed_for(path) {
        res.notes.push(format!(
            "MCP server NOT written to {shown}: the write failed."
        ));
    } else if res.skipped.iter().any(|p| p == &shown) {
        res.notes.push(format!(
            "MCP server already registered in {shown}; no change."
        ));
    } else if res
        .written
        .iter()
        .any(|p| p == &format!("would merge into {shown}"))
    {
        res.notes.push(format!(
            "[dry-run] Would merge the MCP server into {shown} {detail}."
        ));
    } else {
        res.notes
            .push(format!("MCP server written to {shown} {detail}."));
    }
}

// --- merge / idempotency -------------------------------------------------------------

fn value_json_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn headers_equal(left: Option<&Value>, right: Option<&Value>) -> bool {
    let empty = Value::Object(Map::new());
    let left = left.filter(|v| v.is_object()).unwrap_or(&empty);
    let right = right.filter(|v| v.is_object()).unwrap_or(&empty);
    value_json_text(left) == value_json_text(right)
}

fn env_equal(left: Option<&Value>, right: Option<&Value>) -> bool {
    headers_equal(left, right)
}

fn joined_command(entry: &Map<String, Value>) -> String {
    let command = entry
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let args: Vec<&str> = entry
        .get("args")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    format!("{command} {}", args.join(" "))
}

fn array_joined_command(entry: &Map<String, Value>) -> String {
    entry
        .get("command")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// True when every required cairn entry already exists and matches.
pub fn already_installed(
    existing: &Map<String, Value>,
    merger: &Map<String, Value>,
    config_key: &str,
) -> bool {
    if config_key == "zcode" && merger.contains_key("mcp") {
        let Some(new) = merger
            .get("mcp")
            .and_then(|m| m.get("servers"))
            .and_then(|s| s.get("cairn"))
            .and_then(Value::as_object)
        else {
            return false;
        };
        let Some(cur) = existing
            .get("mcp")
            .and_then(|m| m.get("servers"))
            .and_then(|s| s.get("cairn"))
            .and_then(Value::as_object)
        else {
            return false;
        };
        if !new.contains_key("command") {
            return cur.get("url") == new.get("url")
                && headers_equal(cur.get("headers"), new.get("headers"))
                && cur.get("protocolVersion") == new.get("protocolVersion");
        }
        if joined_command(cur).trim() != joined_command(new).trim() {
            return false;
        }
        return env_equal(cur.get("env"), new.get("env"));
    }
    if (config_key == "opencode" || config_key == "kilo") && merger.contains_key("mcp") {
        let Some(new) = merger
            .get("mcp")
            .and_then(|m| m.get("cairn"))
            .and_then(Value::as_object)
        else {
            return false;
        };
        let Some(cur) = existing
            .get("mcp")
            .and_then(|m| m.get("cairn"))
            .and_then(Value::as_object)
        else {
            return false;
        };
        if new.get("type").and_then(Value::as_str) == Some("remote") {
            return cur.get("url") == new.get("url")
                && cur.get("enabled") == new.get("enabled")
                && headers_equal(cur.get("headers"), new.get("headers"))
                && env_equal(cur.get("env"), new.get("env"));
        }
        if array_joined_command(cur).trim() != array_joined_command(new).trim() {
            return false;
        }
        return env_equal(cur.get("env"), new.get("env"));
    }
    if let Some(servers) = merger.get("mcpServers").and_then(Value::as_object) {
        let Some(new) = servers.get(MARKER).and_then(Value::as_object) else {
            return false;
        };
        let Some(cur) = existing
            .get("mcpServers")
            .and_then(|s| s.get(MARKER))
            .and_then(Value::as_object)
        else {
            return false;
        };
        let url_key = ["url", "serverUrl"]
            .into_iter()
            .find(|k| new.contains_key(*k));
        if !new.contains_key("command")
            && let Some(url_key) = url_key
        {
            return cur.get(url_key) == new.get(url_key)
                && headers_equal(cur.get("headers"), new.get("headers"));
        }
        if joined_command(cur).trim() != joined_command(new).trim() {
            return false;
        }
        return env_equal(cur.get("env"), new.get("env"));
    }
    if let Some(hooks) = merger.get("hooks").and_then(Value::as_object) {
        let Some(existing_hooks) = existing.get("hooks").and_then(Value::as_object) else {
            return false;
        };
        let mut expected: Vec<String> = Vec::new();
        let mut bound: Vec<&str> = Vec::new();
        for entry in hooks
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(Value::as_object)
        {
            expected.extend(entry_commands(entry));
            bound.extend(entry_entrypoints(entry));
        }
        let (found, commands) = cairn_hooks_in(existing_hooks);
        if !expected.iter().all(|c| commands.contains(c)) {
            return false;
        }
        let superseded = superseded_hook_events(config_key)
            .iter()
            .any(|event| event_has_cairn_hook(existing_hooks, event));
        bound.iter().all(|ep| found.contains(ep)) && !superseded
    } else {
        false
    }
}

/// Entrypoints and commands of every cairn hook under `hooks`.
fn cairn_hooks_in(hooks: &Map<String, Value>) -> (Vec<&'static str>, Vec<String>) {
    let mut found: Vec<&str> = Vec::new();
    let mut commands: Vec<String> = Vec::new();
    for entry in hooks
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_object)
    {
        let own: Vec<String> = entry_commands(entry)
            .into_iter()
            .filter(|cmd| looks_like_cairn_hook(cmd))
            .collect();
        if own.is_empty() {
            continue;
        }
        found.extend(entry_entrypoints(entry));
        commands.extend(own);
    }
    (found, commands)
}

fn event_has_cairn_hook(hooks: &Map<String, Value>, event: &str) -> bool {
    hooks
        .get(event)
        .and_then(Value::as_array)
        .is_some_and(|entries| strip_cairn_entries(entries).1)
}

fn deep_merge(
    existing: Map<String, Value>,
    addition: Map<String, Value>,
    config_key: &str,
) -> Map<String, Value> {
    let mut out = existing;
    for (key, val) in addition {
        if key == "mcpServers" && val.is_object() {
            let servers = out
                .get("mcpServers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut servers = servers;
            servers.extend(val.as_object().expect("object").clone());
            out.insert("mcpServers".into(), Value::Object(servers));
        } else if key == "mcp" && config_key == "zcode" && val.is_object() {
            let mut mcp_out = out
                .get("mcp")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut servers = mcp_out
                .get("servers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            servers.extend(
                val.as_object()
                    .expect("object")
                    .get("servers")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            );
            mcp_out.insert("servers".into(), Value::Object(servers));
            out.insert("mcp".into(), Value::Object(mcp_out));
            // Drop only a stale cairn-stamped mcpServers entry; keep user servers.
            if let Some(prev_top) = out.get("mcpServers").and_then(Value::as_object).cloned()
                && prev_top.contains_key(MARKER)
            {
                let remaining: Map<String, Value> =
                    prev_top.into_iter().filter(|(k, _)| k != MARKER).collect();
                if remaining.is_empty() {
                    out.remove("mcpServers");
                } else {
                    out.insert("mcpServers".into(), Value::Object(remaining));
                }
            }
        } else if key == "mcp"
            && (config_key == "opencode" || config_key == "kilo")
            && val.is_object()
        {
            let mut mcp_out = out
                .get("mcp")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            mcp_out.extend(val.as_object().expect("object").clone());
            out.insert("mcp".into(), Value::Object(mcp_out));
        } else if key == "hooks" && val.is_object() {
            let mut out_hooks = out
                .get("hooks")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for event in superseded_hook_events(config_key) {
                strip_hook_event(&mut out_hooks, event);
            }
            for (event, entries) in val.as_object().expect("object") {
                let Some(entries) = entries.as_array() else {
                    continue;
                };
                let current = out_hooks
                    .get(event.as_str())
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let (mut cur, _) = strip_cairn_entries(&current);
                cur.extend(entries.clone());
                out_hooks.insert(event.clone(), Value::Array(cur));
            }
            out.insert("hooks".into(), Value::Object(out_hooks));
        } else if val.is_object() && out.get(&key).is_some_and(Value::is_object) {
            let merged = deep_merge(
                out.get(&key)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
                val.as_object().expect("object").clone(),
                config_key,
            );
            out.insert(key, Value::Object(merged));
        } else {
            out.insert(key, val);
        }
    }
    out
}

// --- uninstall strip helpers ----------------------------------------------------------

fn rm_if_exists(path: &Path, res: &mut InstallResult) {
    if !path.exists() {
        return;
    }
    match std::fs::remove_file(path) {
        Ok(()) => res.written.push(format!("removed {}", path.display())),
        Err(e) => res.fail("remove", &path.display().to_string(), &e.to_string()),
    }
}

fn rmdir_if_empty(path: &Path, res: &mut InstallResult) {
    if path.is_dir() && std::fs::remove_dir(path).is_ok() {
        res.written
            .push(format!("removed empty dir {}", path.display()));
    }
}

fn rm_tree_if_cairn(path: &Path, res: &mut InstallResult) {
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    if path.file_name().unwrap_or_default() != MARKER {
        res.notes.push(format!(
            "refused to remove {}/: not cairn-scoped (directory must be named \
             'cairn'). Remove manually if intended.",
            path.display()
        ));
        return;
    }
    if meta.file_type().is_symlink() {
        if remove_symlink(path).is_ok() {
            res.written.push(format!("removed {}/", path.display()));
        }
        return;
    }
    if !meta.is_dir() {
        return;
    }
    let mut kept = 0usize;
    let mut stuck = 0usize;
    let mut files: Vec<PathBuf> = walk_files(path);
    files.sort();
    for file in files {
        let is_cache = matches!(
            file.extension().and_then(|e| e.to_str()),
            Some("pyc") | Some("pyo")
        ) || file
            .parent()
            .is_some_and(|p| p.file_name() == Some(std::ffi::OsStr::new("__pycache__")));
        if is_cache {
            let _ = std::fs::remove_file(&file);
            continue;
        }
        let rel = file.strip_prefix(path).unwrap_or(&file);
        let rel = rel.to_string_lossy().replace('\\', "/");
        let ours = carries_marker(&file)
            || templates::read(&format!("skill/{rel}"))
                .map(|expected| {
                    std::fs::read(&file).is_ok_and(|bytes| bytes == expected.as_bytes())
                })
                .unwrap_or(false);
        if ours {
            if std::fs::remove_file(&file).is_err() {
                stuck += 1;
            }
        } else {
            kept += 1;
        }
    }
    let mut dirs: Vec<PathBuf> = walk_dirs(path);
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        rmdir_if_empty(&dir, res);
    }
    if std::fs::remove_dir(path).is_ok() {
        res.written.push(format!("removed {}/", path.display()));
        return;
    }
    if stuck > 0 {
        res.fail(
            "remove",
            &path.display().to_string(),
            &format!("{stuck} cairn file(s) could not be removed"),
        );
    } else if kept == 0 {
        res.fail(
            "remove",
            &path.display().to_string(),
            "the directory could not be removed",
        );
    }
    if kept > 0 {
        res.notes.push(format!(
            "kept {kept} modified/non-cairn file(s) in {}/; remove manually if intended.",
            path.display()
        ));
    }
}

fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk_files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

fn walk_dirs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.push(path.clone());
            out.extend(walk_dirs(&path));
        }
    }
    out
}

/// Remove `path` when it is cairn-owned: a symlink into `.agents`, a file
/// byte-identical to one of `expected`, or a file carrying the marker.
fn rm_if_ours_any(path: &Path, expected: &[&str], res: &mut InstallResult) {
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    let matches_template =
        |text: String| expected.iter().any(|exp| text == *exp) || has_marker_line(&text);
    if meta.file_type().is_symlink() {
        let points_to_agents = std::fs::read_link(path)
            .is_ok_and(|target| target.components().any(|c| c.as_os_str() == ".agents"));
        let ours = points_to_agents || std::fs::read_to_string(path).is_ok_and(matches_template);
        if ours {
            match remove_symlink(path) {
                Ok(()) => res.written.push(format!("removed {}", path.display())),
                Err(e) => {
                    res.fail("remove", &path.display().to_string(), &e.to_string());
                }
            }
        }
        return;
    }
    if !path.exists() {
        return;
    }
    if !std::fs::read_to_string(path).is_ok_and(matches_template) {
        res.skipped.push(format!(
            "{} (not written by cairn; left in place)",
            path.display()
        ));
        return;
    }
    match std::fs::remove_file(path) {
        Ok(()) => res.written.push(format!("removed {}", path.display())),
        Err(e) => res.fail("remove", &path.display().to_string(), &e.to_string()),
    }
}

fn rm_if_ours(path: &Path, expected: &str, res: &mut InstallResult) {
    rm_if_ours_any(path, &[expected], res);
}

fn write_json(path: &Path, data: &Value) -> std::io::Result<()> {
    let body = crate::json_compat::dumps(data) + "\n";
    write_agent_file(path, &body)
}

/// Persist a stripped config and record `done`, or the write failure.
fn commit_strip(path: &Path, data: &Value, done: &str, res: &mut InstallResult) {
    match write_json(path, data) {
        Ok(()) => res.written.push(done.to_string()),
        Err(e) => res.fail("write", &path.display().to_string(), &e.to_string()),
    }
}

fn strip_mcp(path: &Path, res: &mut InstallResult) {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return;
    };
    let mut data = data;
    let Some(servers) = data.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return;
    };
    if servers.remove(MARKER).is_none() {
        return;
    }
    commit_strip(
        path,
        &data,
        &format!("stripped cairn from {}", path.display()),
        res,
    );
}

/// Remove the cairn server from a zcode `mcp.servers` block; true when the file
/// was (or, in a dry run, would be) rewritten. The caller records the outcome.
fn strip_mcp_zcode(path: &Path, res: &mut InstallResult, dry_run: bool) -> bool {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return false;
    };
    let mut data = data.as_object().expect("object").clone();
    let Some(mcp) = data.get_mut("mcp").and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(servers) = mcp.get_mut("servers").and_then(Value::as_object_mut) else {
        return false;
    };
    if servers.remove(MARKER).is_none() {
        return false;
    }
    if servers.is_empty() {
        mcp.remove("servers");
    }
    if mcp.is_empty() {
        data.remove("mcp");
    }
    if dry_run {
        res.written
            .push(format!("would strip cairn from {}", path.display()));
        return true;
    }
    match write_json(path, &Value::Object(data)) {
        Ok(()) => true,
        Err(e) => {
            res.fail("write", &path.display().to_string(), &e.to_string());
            false
        }
    }
}

fn strip_mcp_kilo(path: &Path, res: &mut InstallResult) {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return;
    };
    let mut data = data.as_object().expect("object").clone();
    let Some(mcp) = data.get_mut("mcp").and_then(Value::as_object_mut) else {
        return;
    };
    if mcp.remove(MARKER).is_none() {
        return;
    }
    if mcp.is_empty() {
        data.remove("mcp");
    }
    commit_strip(
        path,
        &Value::Object(data),
        &format!("stripped cairn from {}", path.display()),
        res,
    );
}

fn strip_mcp_opencode(path: &Path, res: &mut InstallResult) {
    strip_mcp_kilo(path, res);
    // Cleanup: strip the cairn server from a stray .opencode/mcp.json, deleting
    // it only when no other servers or keys remain.
    let stray = path
        .parent()
        .unwrap_or(Path::new("."))
        .join(".opencode")
        .join("mcp.json");
    let Some(data) = load_json_or_none(&stray).filter(Value::is_object) else {
        return;
    };
    let mut data = data.as_object().expect("object").clone();
    let Some(servers) = data.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return;
    };
    if servers.remove(MARKER).is_none() {
        return;
    }
    if servers.is_empty() {
        data.remove("mcpServers");
    }
    if !data.is_empty() {
        commit_strip(
            &stray,
            &Value::Object(data),
            &format!("stripped cairn from {}", stray.display()),
            res,
        );
        return;
    }
    match std::fs::remove_file(&stray) {
        Ok(()) => res
            .written
            .push(format!("removed stray {}", stray.display())),
        Err(e) => res.fail("remove", &stray.display().to_string(), &e.to_string()),
    }
}

/// Remove cairn's hooks from every event of `path`, keeping other hooks and
/// leaving the file alone when nothing was removed.
fn strip_hooks_matching(path: &Path, res: &mut InstallResult) {
    let Some(data) = load_json_or_none(path).filter(Value::is_object) else {
        return;
    };
    let mut data = data.as_object().expect("object").clone();
    let Some(hooks) = data.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    let events: Vec<String> = hooks.keys().cloned().collect();
    let mut changed = false;
    for event in &events {
        changed |= strip_hook_event(hooks, event);
    }
    if !changed {
        return;
    }
    if hooks.is_empty() {
        data.remove("hooks");
    }
    commit_strip(
        path,
        &Value::Object(data),
        &format!("stripped cairn hooks from {}", path.display()),
        res,
    );
}

// --- detection ---------------------------------------------------------------------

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
fn json_has_cairn(path: &Path) -> bool {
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

fn hooks_have_cairn(path: &Path) -> bool {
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

// --- registration entry readers ------------------------------------------------------

/// The cairn registration entry from any supported client config shape.
pub fn registration_entry(config_path: &Path) -> Option<Value> {
    if !config_path.to_string_lossy().ends_with(".json") {
        return None;
    }
    let data = load_json_or_none(config_path).filter(Value::is_object)?;
    cairn_entry_in(&data)
}

/// The cairn registration entry inside a parsed client config.
fn cairn_entry_in(data: &Value) -> Option<Value> {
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

// --- per-client installers ------------------------------------------------------------

fn uninstall_bases(ws: &Path, scope: &str) -> Vec<PathBuf> {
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

fn uninstall_shared_assets(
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

fn install_claude(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

struct CommandOutput {
    success: bool,
    code: i32,
    message: String,
}

fn run_client_command(argv: &[String], timeout_secs: u64) -> Result<CommandOutput, String> {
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

fn truncate_200(text: &str) -> String {
    text.trim().chars().take(200).collect()
}

fn install_claude_desktop(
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

fn install_cursor(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn install_droid(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn install_zcode(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn install_agy(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn opencode_config_path(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir()
            .join(".config")
            .join("opencode")
            .join("opencode.json")
    } else {
        workspace.join("opencode.json")
    }
}

fn install_opencode(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn kilo_config_path(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" || scope == "all" {
        home_dir().join(".config").join("kilo").join("kilo.json")
    } else {
        workspace.join("kilo.json")
    }
}

fn install_kilo(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn omp_mcp_path(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir().join(".omp").join("agent").join("mcp.json")
    } else {
        workspace.join(".omp").join("mcp.json")
    }
}

fn omp_agents_dir(workspace: &Path, scope: &str) -> PathBuf {
    if scope == "global" {
        home_dir().join(".omp").join("agent").join("agents")
    } else {
        workspace.join(".omp").join("agents")
    }
}

fn install_omp(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

// --- per-client uninstallers ------------------------------------------------------------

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

fn uninstall_claude(ws: &Path, res: &mut InstallResult, scope: &str) {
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

fn uninstall_claude_desktop(_ws: &Path, res: &mut InstallResult, _scope: &str) {
    strip_mcp(&claude_desktop_config_path(), res);
}

fn uninstall_cursor(ws: &Path, res: &mut InstallResult, scope: &str) {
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

fn mcp_remove_droid(res: &mut InstallResult) {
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

fn uninstall_droid(ws: &Path, res: &mut InstallResult, scope: &str) {
    for base in uninstall_bases(ws, scope) {
        uninstall_shared_assets(&base, ".factory", "droids", res);
        strip_mcp(&base.join(".factory").join("mcp.json"), res);
    }
    mcp_remove_droid(res);
}

fn uninstall_zcode(ws: &Path, res: &mut InstallResult, scope: &str) {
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

fn uninstall_agy(_ws: &Path, res: &mut InstallResult, _scope: &str) {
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

fn uninstall_opencode(ws: &Path, res: &mut InstallResult, scope: &str) {
    let scopes: Vec<&str> = if scope == "all" {
        vec!["workspace", "global"]
    } else {
        vec![scope]
    };
    for s in scopes {
        strip_mcp_opencode(&opencode_config_path(ws, s), res);
    }
}

fn uninstall_kilo(ws: &Path, res: &mut InstallResult, scope: &str) {
    let scopes: Vec<&str> = if scope == "all" {
        vec!["workspace", "global"]
    } else {
        vec![scope]
    };
    for s in scopes {
        strip_mcp_kilo(&kilo_config_path(ws, s), res);
    }
}

fn uninstall_omp(ws: &Path, res: &mut InstallResult, scope: &str) {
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

// --- cross-tool + git hooks -----------------------------------------------------------

fn install_cross_tool(workspace: &Path, force: bool, dry_run: bool, scope: &str) -> InstallResult {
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

fn uninstall_cross_tool(workspace: &Path, scope: &str, force_all: bool) -> InstallResult {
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
const SHARED_HOOKS_PATH: &str = "core.hooksPath is set outside the repository; cairn does not install into a shared hooks directory";
/// Note for a directory that carries a `.git` entry without being a work tree root.
const NOT_A_REPO: &str = "not a git repository root; no hooks installed";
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
{cairn} update --repo "{repo}" --diff-ref "$range" > /dev/null 2>&1 &
"#;

const POST_CHECKOUT_TEMPLATE: &str = r#"#!/bin/bash
# Auto-generated by cairn (cairn hooks install)
# Runs an incremental graph update over the checked-out range on branch
# switches. cairn resolves the central store for this workspace from cwd
# (ancestor walk); when the store home is not the default, the export line
# above pins it for this script.
if [ "$3" = "1" ]; then
  {cairn} update --repo "{repo}" --diff-ref "$1..$2" > /dev/null 2>&1 &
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
const NO_HOOKS_WRITTEN_GUIDANCE: &str =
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
struct GitHookOutcome {
    repo: String,
    written: Vec<String>,
    kept_foreign: Vec<String>,
    failed: Vec<String>,
    skipped: Option<&'static str>,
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
fn apply_git_hooks(
    repos: &[(String, PathBuf)],
    dry_run: bool,
) -> Result<Vec<GitHookOutcome>, String> {
    for (repo, _) in repos {
        if !repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        {
            return Err(format!(
                "Invalid repo name (security: shell-injection guard): {repo:?}"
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

fn repos_with_hooks(outcomes: &[GitHookOutcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter(|o| !o.written.is_empty())
        .map(|o| o.repo.clone())
        .collect()
}

/// Per-repo lines of one git-hook pass: `(kept, blocking)`, where `kept`
/// lists foreign hooks left in place and `blocking` the repos that received
/// no cairn hook (skipped, or a write that failed).
fn git_hook_lines(outcomes: &[GitHookOutcome]) -> (Vec<String>, Vec<String>) {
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

// --- orchestration ---------------------------------------------------------------------

type InstallerFn = fn(&Path, bool, bool, &str) -> InstallResult;

fn installer_for(client: &str) -> Option<InstallerFn> {
    match client {
        "claude" => Some(install_claude),
        "claude-desktop" => Some(install_claude_desktop),
        "cursor" => Some(install_cursor),
        "droid" => Some(install_droid),
        "zcode" => Some(install_zcode),
        "agy" => Some(install_agy),
        "opencode" => Some(install_opencode),
        "kilo" => Some(install_kilo),
        "omp" => Some(install_omp),
        _ => None,
    }
}

fn uninstaller_for(client: &str) -> Option<fn(&Path, &mut InstallResult, &str)> {
    match client {
        "claude" => Some(uninstall_claude),
        "claude-desktop" => Some(uninstall_claude_desktop),
        "cursor" => Some(uninstall_cursor),
        "droid" => Some(uninstall_droid),
        "zcode" => Some(uninstall_zcode),
        "agy" => Some(uninstall_agy),
        "opencode" => Some(uninstall_opencode),
        "kilo" => Some(uninstall_kilo),
        "omp" => Some(uninstall_omp),
        _ => None,
    }
}

fn resolve_targets(
    clients: Option<&[String]>,
    detections: &[Detection],
) -> Result<Vec<&'static str>, String> {
    match clients {
        Some(list) if !list.is_empty() => {
            for client in list {
                if !CLIENTS.contains(&client.as_str()) && client != "all" {
                    return Err(format!(
                        "Unknown clients: [{client}]. Valid: {} all",
                        CLIENTS.join(" ")
                    ));
                }
            }
            Ok(CLIENTS
                .iter()
                .copied()
                .filter(|c| list.iter().any(|l| l == c || l == "all"))
                .collect())
        }
        _ => Ok(detections
            .iter()
            .filter(|d| d.detected)
            .map(|d| d.client)
            .collect()),
    }
}

fn verify_results(results: &mut [InstallResult]) {
    for res in results.iter_mut() {
        let mut entry = None;
        for written in &res.written {
            if let Some(found) = registration_entry(Path::new(written)) {
                entry = Some(found);
                break;
            }
        }
        let Some(entry) = entry else {
            res.notes.push(
                "verification skipped: no file-written MCP registration this run \
                 (CLI-registered or unchanged)"
                    .into(),
            );
            continue;
        };
        let Some(url) = registration_url(&entry) else {
            res.notes
                .push("verification skipped: registration carries no daemon URL to probe".into());
            continue;
        };
        let Some((host, port)) = url_host_port(&url) else {
            res.notes
                .push("verification skipped: registration carries no daemon URL to probe".into());
            continue;
        };
        if cairn_daemon::lifecycle::healthz_responds(port, &host) {
            res.verification_status = "pass".into();
            res.verification_detail = format!("healthz answered at {host}:{port}");
        } else {
            res.verification_status = "fail".into();
            res.verification_detail =
                format!("daemon at {host}:{port} unreachable — run `cairn connect` to start it");
        }
    }
}

fn url_host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let default_port = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h, p.parse::<u16>().ok()?)
        }
        _ => (authority, default_port),
    };
    if host.is_empty() {
        return None;
    }
    Some((host.trim_matches(['[', ']']).to_string(), port))
}

fn note_embedded_key(results: &mut [InstallResult]) {
    for res in results.iter_mut() {
        for written in &res.written {
            if let Some(entry) = registration_entry(Path::new(written))
                && entry.get("headers").is_some_and(Value::is_object)
            {
                res.notes.push(embedded_key_note(written, false));
                break;
            }
        }
    }
}

/// Note `path` in `res` when its cairn registration carries the daemon API key.
fn note_embedded_key_in(path: &Path, config: &Value, res: &mut InstallResult, dry_run: bool) {
    let embeds = cairn_entry_in(config)
        .and_then(|entry| {
            entry
                .get("headers")
                .and_then(Value::as_object)
                .map(|headers| !headers.is_empty())
        })
        .unwrap_or(false);
    if embeds {
        res.notes
            .push(embedded_key_note(&path.display().to_string(), dry_run));
    }
}

fn embedded_key_note(path: &str, dry_run: bool) -> String {
    if dry_run {
        format!(
            "[dry-run] NOTE: {path} would embed the daemon API key; add it to \
             .gitignore before committing the workspace."
        )
    } else {
        format!(
            "NOTE: {path} embeds the daemon API key; add it to .gitignore \
             before committing the workspace."
        )
    }
}

/// Install selected agent clients and verify their registrations.
pub fn install(
    workspace: &Path,
    clients: Option<&[String]>,
    force: bool,
    dry_run: bool,
    include_git_hooks: bool,
    scope: &str,
) -> Result<InstallReport, String> {
    let detections = detect_clients(workspace);
    let targets = resolve_targets(clients, &detections)?;

    let cross = (!targets.is_empty()).then(|| install_cross_tool(workspace, force, dry_run, scope));

    let mut results: Vec<InstallResult> = Vec::new();
    for client in &targets {
        match installer_for(client) {
            Some(installer) => results.push(installer(workspace, force, dry_run, scope)),
            None => continue,
        }
    }
    if !dry_run {
        verify_results(&mut results);
        note_embedded_key(&mut results);
    }

    let mut git_installed = Vec::new();
    let mut git_error = None;
    let mut git_notes = Vec::new();
    if include_git_hooks && !targets.is_empty() {
        let repos = discover_hook_repos(workspace);
        if repos.is_empty() {
            let guidance = NO_GIT_REPOS_GUIDANCE.to_string();
            git_notes.push(if dry_run {
                format!("[dry-run] {guidance}")
            } else {
                guidance
            });
        } else {
            match apply_git_hooks(&repos, dry_run) {
                Ok(outcomes) => {
                    git_installed = repos_with_hooks(&outcomes);
                    let (kept, blocking) = git_hook_lines(&outcomes);
                    git_notes = kept;
                    if git_installed.is_empty() && blocking.is_empty() {
                        git_notes.push(NO_HOOKS_WRITTEN_GUIDANCE.to_string());
                    }
                    git_notes.extend(blocking.iter().cloned());
                    if !blocking.is_empty() && !dry_run {
                        git_error = Some(format!(
                            "{} of {} repo(s) received no cairn git hooks",
                            blocking.len(),
                            repos.len()
                        ));
                    }
                }
                Err(e) => git_error = Some(format!("git hooks skipped — {e}")),
            }
        }
    }
    if let Some(e) = &git_error {
        eprintln!("warning: {e}");
    }

    Ok(InstallReport {
        detections,
        results,
        cross_tool: cross,
        git_hooks_installed: git_installed,
        git_hooks_error: git_error,
        git_hooks_notes: git_notes,
    })
}

/// Remove cairn entries for the install scope; the operation is idempotent.
pub fn uninstall(
    workspace: &Path,
    clients: Option<&[String]>,
    scope: &str,
) -> Result<InstallReport, String> {
    let detections = detect_clients(workspace);
    let targets = resolve_targets(clients, &detections)?;
    let mut results = Vec::new();
    for client in &targets {
        let mut res = InstallResult::new(client);
        if let Some(uninstaller) = uninstaller_for(client) {
            uninstaller(workspace, &mut res, scope);
        }
        results.push(res);
    }
    let force_all = clients.is_some_and(|list| list.iter().any(|c| c == "all"));
    let cross = (!targets.is_empty()).then(|| uninstall_cross_tool(workspace, scope, force_all));
    Ok(InstallReport {
        detections,
        results,
        cross_tool: cross,
        git_hooks_installed: Vec::new(),
        git_hooks_error: None,
        git_hooks_notes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_templates;
    use serde_json::json;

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
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555))
            .expect("read-only dir");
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
        let res = install_opencode(&dir, false, false, "workspace");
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
            false,
            false,
            false,
            "workspace",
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
        assert!(dir.join(".claude/agents/cairn-explorer.md").exists());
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
        let report =
            uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall");
        let removed: Vec<&String> = report.results[0].written.iter().collect();
        assert!(!removed.is_empty());
        assert!(!skill_md.exists());
        assert!(!dir.join(".claude/skills").exists(), "{:?}", removed);
        // .claude itself stays: the stripped settings.json remains for the user.
        assert!(dir.join(".claude/settings.json").exists(), "{:?}", removed);
        let report =
            uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall 2");
        assert!(
            report.results[0].written.is_empty(),
            "second uninstall must be a no-op: {:?}",
            report.results[0].written
        );
        let _ = std::fs::remove_dir_all(&dir);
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

        let report =
            uninstall(&dir, Some(&["claude".to_string()]), "workspace").expect("uninstall");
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
            false,
            false,
            false,
            "workspace",
        )
        .expect("install");
        let mcp = read_config(&dir.join(".omp/mcp.json"));
        assert_eq!(mcp["mcpServers"]["cairn"]["url"], daemon_mcp_url_for_test());
        assert!(dir.join(".omp/agents/cairn-explorer.md").exists());
        let agent =
            std::fs::read_to_string(dir.join(".omp/agents/cairn-explorer.md")).expect("agent");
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
            false,
            false,
            false,
            "workspace",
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
            hook.contains(&format!("{binary} update --repo \"repo\" --diff-ref")),
            "{hook}"
        );
        assert!(!hook.contains("validate-paths"), "{hook}");
        assert!(
            !hook.contains("\ncairn "),
            "no bare cairn invocation: {hook}"
        );
        let checkout =
            std::fs::read_to_string(repo.join(".git/hooks/post-checkout")).expect("hook");
        assert!(
            checkout.contains(&format!("{binary} update --repo \"repo\" --diff-ref")),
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
        assert!(claude.contains("## Workflow: explore-first"));
        let agents = agents_instructions();
        assert!(agents.contains("# Codebase Intelligence System"));
        assert!(agents.contains("- Name: `cairn` (auto-connected at session start)"));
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
                false,
                false,
                false,
                "workspace",
            )
            .expect("install ws");

            assert!(dir.join(".agents/skills/cairn/SKILL.md").exists());
            assert!(dir.join(".agents/commands/cairn.md").exists());
            assert!(dir.join(".agents/agents/cairn-explorer.md").exists());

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
                false,
                false,
                false,
                "global",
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
            hook_command_binary("CAIRN_HOME='/tmp/x y' '/opt/cairn' hooks run post_edit")
                .as_deref(),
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
                false,
                false,
                false,
                "workspace",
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
                "SessionEnd",
                "SessionStart"
            ],
            "Stop fires after every response; SessionEnd is the session boundary"
        );
        eprintln!(
            "CAIRN_PROBE hooks: cmd={:?} exe={:?} which={:?} markers={:?}",
            claude_hook_command("post_edit"),
            std::env::current_exe(),
            which("cairn"),
            hook_command_markers("post_edit")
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
        // The shape a Windows install writes: an absolute, quoted `cairn.exe`.
        for command in [
            r"'C:\Users\a\.cargo\bin\cairn.exe' hooks run post_edit",
            r#"C:\Users\a\.cargo\bin\cairn.exe hooks run post_edit"#,
            r"CAIRN_HOME='C:\h' 'C:\cairn.exe' hooks run post_edit",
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
        let mode =
            |path: &Path| std::fs::metadata(path).expect("meta").permissions().mode() & 0o777;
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
        let res = install_cursor(&dir, true, false, "workspace");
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
            true,
            false,
            false,
            "workspace",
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
            claude_agent_md("cursor/cairn-explorer.json"),
            omp_agent_md("cursor/cairn-explorer.json"),
            claude_instructions(),
            agents_instructions(),
        ] {
            assert!(generated.contains(GENERATED_MARKER), "{generated}");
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
            let res = install_zcode(&ws, false, false, "global");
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

            let _res = install_zcode(&ws, false, false, "workspace");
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
                let res = install_claude(home, false, false, "global");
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
                let err =
                    install_git_hooks(&repos).expect_err("a shared hooks directory is refused");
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
                false,
                true,
                true,
                "workspace",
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
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "echo done; sleep 12 & exit 0"]);
        let out = spawn_with_timeout(&mut command, std::time::Duration::from_secs(30), None)
            .expect("child");
        let elapsed = started.elapsed();
        assert_eq!(out.code, Some(0));
        assert_eq!(out.stdout.trim(), "done");
        assert!(
            elapsed < std::time::Duration::from_secs(8),
            "the caller must not wait for the descendant's pipe EOF: {elapsed:?}"
        );
    }
}
