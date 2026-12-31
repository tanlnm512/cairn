//! Environment checks: config echo, daemon, client registrations and hooks.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent_install;

use super::{CheckResult, FAIL, PASS, WARN, result};

pub(crate) fn knob_source(name: &str, default: &str) -> (String, &'static str) {
    if let Ok(env_value) = std::env::var(name) {
        let trimmed = env_value.trim();
        if !trimmed.is_empty() {
            return (trimmed.to_string(), "env");
        }
    }
    if let Some(file_value) = cairn_query::tools_search::config_value(name) {
        return (file_value, "file");
    }
    (default.to_string(), "default")
}

pub(super) fn check_config() -> CheckResult {
    let all_knobs: [(&str, &str, &str); 9] = [
        ("workers", "CAIRN_WORKERS", "<unset>"),
        ("read_only", "CAIRN_READ_ONLY", "<unset>"),
        ("telemetry", "CAIRN_TELEMETRY", "on"),
        ("embed_backend", "CAIRN_EMBED_BACKEND", "local"),
        ("embed_base_url", "CAIRN_EMBED_BASE_URL", "<preset>"),
        ("embed_server_model", "CAIRN_EMBED_SERVER_MODEL", "bge-m3"),
        ("embed_timeout", "CAIRN_EMBED_TIMEOUT", "30"),
        ("embed_server_batch", "CAIRN_EMBED_SERVER_BATCH", "32"),
        ("embed_model_stamp", "CAIRN_EMBED_MODEL_STAMP", "<derived>"),
    ];
    let mut knobs: Vec<(String, String)> = Vec::with_capacity(all_knobs.len() + 1);
    for (label, env_name, default) in all_knobs {
        let (value, source) = knob_source(env_name, default);
        knobs.push((label.to_string(), format!("{value} ({source})")));
    }
    let key_source = knob_source("CAIRN_EMBED_API_KEY", "").1;
    let key_echo = if key_source == "default" {
        "<unset>".to_string()
    } else {
        format!("<set via {key_source}>")
    };
    knobs.push(("api_key".to_string(), key_echo));
    result(
        "config",
        PASS,
        knobs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; "),
        None,
    )
}

/// Installed agent files against this binary: their recorded version and hand edits.
pub(super) fn check_agent_files() -> CheckResult {
    let workspace = crate::store_paths::resolve_workspace(None);
    let installs = agent_install::agent_installs(&workspace);
    if installs.is_empty() {
        return result("agent_files", PASS, "no cairn agent files installed", None);
    }
    let stale = agent_install::outdated(&installs, agent_install::CAIRN_VERSION);
    if !stale.is_empty() {
        return result(
            "agent_files",
            WARN,
            format!(
                "written by an older cairn ({}) than this binary ({})",
                agent_install::describe(&stale),
                agent_install::CAIRN_VERSION
            ),
            Some(format!(
                "run `{}` (this workspace) or `{}` (every indexed workspace)",
                agent_install::REFRESH_WORKSPACE,
                agent_install::REFRESH_ALL
            )),
        );
    }
    let edited: Vec<String> = installs
        .iter()
        .flat_map(|install| {
            install
                .hand_edited()
                .into_iter()
                .map(move |file| format!("{} {file}", install.scope))
        })
        .collect();
    if !edited.is_empty() {
        return result(
            "agent_files",
            WARN,
            format!(
                "{} hand-edited file(s) a refresh keeps: {}",
                edited.len(),
                edited.join(", ")
            ),
            Some(format!(
                "`{} --force` replaces them with cairn's version",
                agent_install::REFRESH_WORKSPACE
            )),
        )
        .counted(edited.len(), "file(s)", "file", "files");
    }
    let scopes: Vec<&str> = installs.iter().map(|i| i.scope).collect();
    result(
        "agent_files",
        PASS,
        format!(
            "{} current with cairn {}",
            scopes.join(" and "),
            agent_install::CAIRN_VERSION
        ),
        None,
    )
}

/// Flow skills whose flow can no longer be re-derived; None when none is stale.
pub(super) fn check_flow_skills() -> Option<CheckResult> {
    let workspace = crate::store_paths::resolve_workspace(None);
    let stale = agent_install::stale_flow_skills(&workspace);
    let first = stale.first()?;
    let found = result(
        "flow_skills",
        WARN,
        format!(
            "{} stale flow skill(s): {}; the code they describe changed",
            stale.len(),
            stale.join(", ")
        ),
        Some(format!(
            "run `cairn story --recheck {}`, review the flow, and confirm the story again",
            first.trim_start_matches("cairn-flow-")
        )),
    );
    let count = stale.len();
    Some(found.counted(count, "skill(s)", "skill", "skills").counted(
        count,
        "they describe",
        "it describes",
        "they describe",
    ))
}

pub(super) fn check_daemon() -> CheckResult {
    let (d_port, d_host) = cairn_daemon::lifecycle::daemon_bind();
    let port = d_port.unwrap_or(cairn_daemon::lifecycle::DEFAULT_PORT);
    let host = d_host.unwrap_or_else(|| cairn_daemon::lifecycle::DEFAULT_HOST.to_string());
    let url = cairn_daemon::lifecycle::mcp_url(port, &host);
    match cairn_daemon::lifecycle::healthz_json(port, &host) {
        None => result("daemon", PASS, format!("no daemon serving at {url}"), None),
        Some(payload) => {
            // Payloads without an impl marker come from daemons of older installs.
            let impl_name = payload
                .get("impl")
                .and_then(Value::as_str)
                .unwrap_or("legacy");
            result(
                "daemon",
                PASS,
                format!("{impl_name} daemon serving at {url}"),
                None,
            )
        }
    }
}

pub(super) fn check_environment(db: &str) -> CheckResult {
    let mut findings: Vec<(&'static str, String)> = Vec::new();
    let mut hints: Vec<String> = Vec::new();

    if !Path::new(db).exists() {
        findings.push((WARN, format!("store not found at {db}")));
        hints.push("run `cairn init` + `cairn index` first".to_string());
    } else {
        findings.push((PASS, "resolved store present".to_string()));
    }

    let (reg_findings, reg_hints) = registration_findings();
    findings.extend(reg_findings);
    hints.extend(reg_hints);

    let status = if findings.iter().any(|(st, _)| *st == FAIL) {
        FAIL
    } else if findings.iter().any(|(st, _)| *st == WARN) {
        WARN
    } else {
        PASS
    };
    let detail = findings
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("; ");
    let mut seen = std::collections::BTreeSet::new();
    let hint = hints
        .into_iter()
        .filter(|h| seen.insert(h.clone()))
        .collect::<Vec<_>>()
        .join("; ");
    result(
        "environment",
        status,
        detail,
        (!hint.is_empty()).then_some(hint),
    )
}

/// Registration config files that may hold a cairn entry:
/// (path, display, workspace_owned).
pub(super) fn client_config_paths(client: &str) -> Vec<(PathBuf, String, bool)> {
    let home = home_dir();
    let ws_files: &[(&str, &str)] = &[
        ("claude", ".mcp.json"),
        ("cursor", ".cursor/mcp.json"),
        ("droid", ".factory/mcp.json"),
        ("zcode", ".zcode/config.json"),
        ("opencode", "opencode.json"),
        ("kilo", "kilo.json"),
        ("omp", ".omp/mcp.json"),
    ];
    let home_files: &[(&str, &[&str])] = &[
        ("claude", &["~/.claude.json"]),
        ("cursor", &["~/.cursor/mcp.json"]),
        ("droid", &["~/.factory/mcp.json"]),
        (
            "zcode",
            &["~/.zcode/config.json", "~/.zcode/cli/config.json"],
        ),
        ("opencode", &["~/.config/opencode/opencode.json"]),
        ("kilo", &["~/.config/kilo/kilo.json"]),
        ("omp", &["~/.omp/agent/mcp.json"]),
    ];
    let mut pairs = Vec::new();
    if let Some((_, rel)) = ws_files.iter().find(|(c, _)| *c == client) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        pairs.push((cwd.join(rel), rel.to_string(), true));
    }
    if client == "claude-desktop" {
        let path = agent_install::claude_desktop_config_path();
        pairs.push((path.clone(), scrub_safe_display(&path, &home), false));
    }
    if client == "agy" {
        let path = agent_install::agy_config_path();
        pairs.push((path.clone(), scrub_safe_display(&path, &home), false));
    }
    if let Some((_, rels)) = home_files.iter().find(|(c, _)| *c == client) {
        for rel in *rels {
            let stripped = rel.trim_start_matches("~/");
            pairs.push((home.join(stripped), rel.to_string(), false));
        }
    }
    pairs
}

use crate::cli_paths::home_dir;

fn scrub_safe_display(path: &Path, home: &Path) -> String {
    path.strip_prefix(home)
        .map(|rel| format!("~/{rel}", rel = rel.display()))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

/// Hook config files that may hold cairn hook commands:
/// (client, path, display, workspace_owned).
pub(super) fn hook_config_paths() -> Vec<(&'static str, PathBuf, String, bool)> {
    let home = home_dir();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    vec![
        (
            "claude",
            cwd.join(".claude").join("settings.json"),
            ".claude/settings.json".to_string(),
            true,
        ),
        (
            "claude",
            home.join(".claude").join("settings.json"),
            "~/.claude/settings.json".to_string(),
            false,
        ),
        (
            "cursor",
            cwd.join(".cursor").join("hooks.json"),
            ".cursor/hooks.json".to_string(),
            true,
        ),
        (
            "cursor",
            home.join(".cursor").join("hooks.json"),
            "~/.cursor/hooks.json".to_string(),
            false,
        ),
    ]
}

pub(super) fn registration_url_of(entry: &Value) -> Option<String> {
    for key in ["url", "serverUrl"] {
        if let Some(value) = entry.get(key).and_then(Value::as_str)
            && value.contains("://")
        {
            return Some(value.to_string());
        }
    }
    None
}

/// Outcome of inspecting one client registration JSON config file.
pub(super) enum ConfigInspection {
    Missing,
    NoEntry,
    Entry(Value),
    Unreadable(String),
    Malformed,
}

/// Strip BOM, `//` / `/* */` comments, and trailing commas from JSONC text.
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

/// Inspect `path`, distinguishing missing/no-entry from unreadable or malformed JSON.
pub(super) fn inspect_registration_file(path: &Path) -> ConfigInspection {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ConfigInspection::Missing,
        Err(e) => return ConfigInspection::Unreadable(e.to_string()),
    };
    if let Some(entry) = agent_install::registration_entry(path) {
        return ConfigInspection::Entry(entry);
    }
    let parsed: Option<Value> = serde_json::from_str(&text)
        .ok()
        .or_else(|| serde_json::from_str(&strip_jsonc(&text)).ok());
    match parsed {
        Some(v) if v.is_object() => ConfigInspection::NoEntry,
        _ => ConfigInspection::Malformed,
    }
}

/// Parse an HTTP(S) URL into normalized `(scheme, host, port, path)` for comparison.
fn normalize_url(url: &str) -> Option<(String, String, u16, String)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80u16,
        "https" => 443u16,
        _ => return None,
    };
    let (authority, raw_path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let (raw_host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let (h, tail) = after_open.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) if !p.is_empty() => p.parse::<u16>().ok()?,
            None | Some("") => default_port,
            _ => return None,
        };
        (h, port)
    } else if let Some((h, p)) = authority.rsplit_once(':')
        && !p.is_empty()
        && p.chars().all(|c| c.is_ascii_digit())
    {
        (h, p.parse::<u16>().ok()?)
    } else {
        (authority, default_port)
    };
    let mut host = raw_host.to_ascii_lowercase();
    if host == "localhost" {
        host = "127.0.0.1".to_string();
    }
    let trimmed_path = raw_path.trim_end_matches('/');
    let path = if trimmed_path.is_empty() {
        "/".to_string()
    } else {
        format!("/{trimmed_path}")
    };
    Some((scheme, host, port, path))
}

/// True when two daemon endpoint URLs refer to the same normalized endpoint.
pub(super) fn urls_equivalent(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    matches!((normalize_url(a), normalize_url(b)), (Some(na), Some(nb)) if na == nb)
}

/// Transport-class findings: stdio spawn-shaped, SSE endpoint, unsupported desktop, unreadable/malformed.
pub(super) fn registration_findings() -> (Vec<(&'static str, String)>, Vec<String>) {
    let rewrite_hint = "run `cairn install-agents` to rewrite registrations to the \
                        daemon URL (`cairn doctor --fix` repoints user-owned configs)"
        .to_string();
    let daemon_url = agent_install::daemon_mcp_url();
    let mut findings = Vec::new();
    let mut hints = Vec::new();
    for client in agent_install::CLIENTS {
        for (path, disp, workspace_owned) in client_config_paths(client) {
            let entry = match inspect_registration_file(&path) {
                ConfigInspection::Missing | ConfigInspection::NoEntry => continue,
                ConfigInspection::Unreadable(reason) => {
                    findings.push((
                        WARN,
                        format!("{client}: could not read config {disp}: {reason}"),
                    ));
                    hints.push(format!(
                        "check permissions on {disp} and re-run `cairn doctor`"
                    ));
                    continue;
                }
                ConfigInspection::Malformed => {
                    findings.push((
                        WARN,
                        format!("{client}: config {disp} is not a valid JSON object"),
                    ));
                    hints.push(format!(
                        "fix malformed JSON in {disp} and re-run `cairn doctor`"
                    ));
                    continue;
                }
                ConfigInspection::Entry(entry) => entry,
            };
            if client == "claude-desktop" {
                findings.push((
                    WARN,
                    format!(
                        "claude-desktop: registration in {disp} is unsupported \
                         (Claude Desktop has no URL-based MCP surface; the daemon \
                         serves HTTP only)"
                    ),
                ));
                hints.push(
                    "remove the cairn entry from the Claude Desktop config (it is \
                     never repointed)"
                        .to_string(),
                );
                continue;
            }
            let is_stdio = entry.get("command").is_some();
            if is_stdio {
                if workspace_owned {
                    findings.push((
                        WARN,
                        format!(
                            "{client}: stdio registration in {disp} is workspace-owned \
                             (untrusted repo content; doctor does not execute or \
                             rewrite it)"
                        ),
                    ));
                } else {
                    findings.push((
                        WARN,
                        format!(
                            "{client}: stdio registration in {disp} predates the HTTP \
                             daemon (`cairn serve` serves HTTP only)"
                        ),
                    ));
                }
                hints.push(rewrite_hint.clone());
                continue;
            }
            match registration_url_of(&entry) {
                None => {}
                Some(url) if urls_equivalent(&url, &daemon_url) => {}
                Some(url) if workspace_owned => {
                    findings.push((
                        WARN,
                        format!(
                            "{client}: registration in {disp} points at {url} but \
                             the daemon serves {daemon_url} (workspace-owned; doctor \
                             does not rewrite it)"
                        ),
                    ));
                    hints.push(rewrite_hint.clone());
                }
                Some(url) => {
                    findings.push((
                        FAIL,
                        format!(
                            "{client}: SSE registration in {disp} points at {url} but \
                             the daemon serves {daemon_url} (pre-HTTP-era endpoint)"
                        ),
                    ));
                    hints.push(rewrite_hint.clone());
                }
            }
        }
    }
    for (client, path, disp, _workspace_owned) in hook_config_paths() {
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                findings.push((
                    WARN,
                    format!("{client}: could not read hook config {disp}: {e}"),
                ));
                hints.push(format!(
                    "check permissions on {disp} and re-run `cairn doctor`"
                ));
                continue;
            }
            Ok(_) => {}
        }
        let broken = agent_install::broken_cairn_hooks(&path);
        if !broken.is_empty() {
            findings.push((
                FAIL,
                format!(
                    "{client}: hook command in {disp} points at missing binary {}",
                    broken.join(", ")
                ),
            ));
            hints.push(rewrite_hint.clone());
        }
    }
    (findings, hints)
}
