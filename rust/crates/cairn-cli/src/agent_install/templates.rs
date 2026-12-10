//! Template readers and renderers for commands, agents, and instruction files.

use std::path::Path;

use serde_json::{Map, Value};

use crate::agent_templates as templates;

use super::CAIRN_VERSION;
use super::paths_config::daemon_mcp_url;

/// Ownership marker stamped into every markdown file cairn writes, alone on
/// its own line: a file carrying that line is cairn-owned and removed by
/// uninstall. Without frontmatter to hold `cairn-version`, the line carries it.
pub(super) const GENERATED_MARKER: &str = "<!-- cairn:generated -->";
const VERSIONED_MARKER_PREFIX: &str = "<!-- cairn:generated cairn-version=";

pub(super) fn template(rel: &str) -> String {
    templates::read(rel)
        .unwrap_or_else(|| panic!("template {rel} not vendored"))
        .to_string()
}

/// `markdown` stamped as cairn-owned at this version: a `cairn-version`
/// frontmatter field and the marker line after the frontmatter, else a
/// versioned marker line at the top.
pub(super) fn stamped(markdown: &str) -> String {
    let versioned_top = || format!("{VERSIONED_MARKER_PREFIX}{CAIRN_VERSION} -->\n\n{markdown}");
    let Some(rest) = markdown.strip_prefix("---\n") else {
        return versioned_top();
    };
    match rest.find("\n---\n") {
        Some(end) => {
            let fields = &rest[..end];
            let body = rest[end + 5..].trim_start_matches('\n');
            format!(
                "---\n{fields}\ncairn-version: {CAIRN_VERSION}\n---\n\n{GENERATED_MARKER}\n\n{body}"
            )
        }
        None => versioned_top(),
    }
}

/// True when `text` has the ownership marker as a whole line; a quoted
/// mention inside a line does not count.
pub(super) fn has_marker_line(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line == GENERATED_MARKER
            || line
                .strip_prefix(VERSIONED_MARKER_PREFIX)
                .and_then(|rest| rest.strip_suffix(" -->"))
                .is_some_and(|version| {
                    !version.is_empty() && !version.contains(char::is_whitespace)
                })
    })
}

/// True when the text file at `path` carries the cairn ownership marker line.
pub(super) fn carries_marker(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| has_marker_line(&text))
}

/// Slash-command template with Claude Code frontmatter; a description derived
/// from the first body line only when the template carries no frontmatter.
pub fn claude_command_md(name: &str) -> String {
    let body = template(&format!("commands/{name}.md"));
    if body.starts_with("---\n") {
        return stamped(&body);
    }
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

pub(super) fn subagent_def(template_name: &str) -> Map<String, Value> {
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
    let effort = sub.get("effort").and_then(Value::as_str).unwrap_or("low");
    lines.push(format!("effort: {effort}"));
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

pub(super) fn instructions_body() -> String {
    include_str!("../../templates/instructions_body.md").to_string()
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
