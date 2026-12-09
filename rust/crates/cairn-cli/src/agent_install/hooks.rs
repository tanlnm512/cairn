//! Hook command construction, repair, and cairn-hook stripping.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::cli_paths::home_dir;

use super::HOOK_ENTRYPOINTS;
use super::fs_merge::{deep_merge, load_json_or_none};
use super::paths_config::which;

/// The `cairn` an installed hook command runs: the PATH entry (stable across
/// upgrades), else this binary, else a bare name for the agent's shell.
pub(super) fn cairn_for_hooks() -> String {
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

pub(super) fn shell_quote(text: &str) -> String {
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

/// True when `cmd` is cairn's own hook command for `entrypoint`, whatever the binary's
/// platform spelling or the extension's casing.
fn is_cairn_hook_command(cmd: &str, entrypoint: &str) -> bool {
    let cmd = cmd.to_ascii_lowercase();
    cmd.contains(&format!(" hooks run {entrypoint}"))
}

/// Shape test for a cairn-written hook command, robust to the binary's
/// platform spelling (quoted, `.exe`, absolute path, home export prefix).
pub(super) fn looks_like_cairn_hook(cmd: &str) -> bool {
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
        "PreToolUse": [
            { "matcher": "Grep|Glob", "hooks": [
                { "type": "command", "command": claude_hook_command("pre_search"), "timeout": 5 },
            ] },
        ],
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
pub(super) fn superseded_hook_events(client: &str) -> &'static [&'static str] {
    match client {
        "claude" => &["Stop"],
        "cursor" => &["afterSessionEnd"],
        _ => &[],
    }
}

pub(super) fn entry_commands(entry: &Map<String, Value>) -> Vec<String> {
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

pub(super) fn entry_entrypoints(entry: &Map<String, Value>) -> Vec<&'static str> {
    let mut found = Vec::new();
    for cmd in entry_commands(entry) {
        for ep in HOOK_ENTRYPOINTS {
            if is_cairn_hook_command(&cmd, ep) {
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
pub(super) fn strip_cairn_entries(entries: &[Value]) -> (Vec<Value>, bool) {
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
pub(super) fn strip_hook_event(hooks: &mut Map<String, Value>, event: &str) -> bool {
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
