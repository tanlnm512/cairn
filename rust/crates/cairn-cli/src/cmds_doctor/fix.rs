//! Doctor --fix: repoint stale client registrations with guarded backup and rewrite.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agent_install;
use crate::json_compat;
use crate::targz::{AtomicOpts, Mode};

use super::clock::now_epoch;
use super::environment::{
    ConfigInspection, client_config_paths, hook_config_paths, inspect_registration_file,
    registration_url_of, urls_equivalent,
};

/// A rewritten client config: synced, the replaced file's permission bits.
const SYNCED_PRESERVING: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Preserve,
};
pub(super) const FIX_TRADEOFF: &str = "tradeoff: every client shares the single HTTP daemon instead of spawning per-client stdio processes";

pub(super) const REPOINTED: &str = "repointed-to-url";
pub(super) const REPAIRED_HOOKS: &str = "repaired-hooks";
const REFUSED_RECENT: &str = "refused-recent-write";
const SKIPPED_WORKSPACE: &str = "skipped-workspace-owned";
const UNSUPPORTED_DESKTOP: &str = "remove-unsupported-desktop";
const UNREADABLE_CONFIG: &str = "unreadable-config";
const MALFORMED_CONFIG: &str = "malformed-config";
const UNREPLACEABLE: &str = "unrecognized-shape";
const WRITE_FAILED: &str = "write-failed";

/// Stale = stdio spawn-shaped, or a non-daemon endpoint.
fn stale_registration(entry: &Value, daemon_url: &str) -> bool {
    if entry.get("command").is_some() {
        return true;
    }
    match registration_url_of(entry) {
        Some(url) => !urls_equivalent(&url, daemon_url),
        None => false,
    }
}

fn url_config_for(client: &str) -> Option<Value> {
    match client {
        "claude" | "cursor" | "droid" | "omp" => Some(agent_install::mcp_config_json()),
        "agy" => Some(agent_install::agy_mcp_config_json()),
        "zcode" => Some(agent_install::zcode_mcp_config_json()),
        "opencode" | "kilo" => Some(agent_install::opencode_format_mcp_config_json()),
        _ => None,
    }
}

fn replace_registration(data: &mut Value, client: &str) -> bool {
    let Some(generated) = url_config_for(client) else {
        return false;
    };
    let replacement = match client {
        "zcode" => generated
            .get("mcp")
            .and_then(|m| m.get("servers"))
            .and_then(|s| s.get("cairn")),
        "opencode" | "kilo" => generated.get("mcp").and_then(|m| m.get("cairn")),
        _ => generated.get("mcpServers").and_then(|s| s.get("cairn")),
    };
    let Some(replacement) = replacement else {
        return false;
    };
    let parent = match client {
        "zcode" => data
            .get_mut("mcp")
            .and_then(|m| m.get_mut("servers"))
            .and_then(Value::as_object_mut),
        "opencode" | "kilo" => data.get_mut("mcp").and_then(Value::as_object_mut),
        _ => data.get_mut("mcpServers").and_then(Value::as_object_mut),
    };
    let Some(parent) = parent else {
        return false;
    };
    parent.insert("cairn".to_string(), replacement.clone());
    true
}

/// Repoint stale user-owned registrations to the daemon URL; action records out.
pub(super) fn apply_doctor_fixes() -> Vec<Value> {
    let destination = agent_install::daemon_mcp_url();
    let mut actions = Vec::new();
    for client in agent_install::CLIENTS {
        for (path, disp, workspace_owned) in client_config_paths(client) {
            let entry = match inspect_registration_file(&path) {
                ConfigInspection::Missing | ConfigInspection::NoEntry => continue,
                ConfigInspection::Unreadable(_) => {
                    actions.push(json!({
                        "client": client,
                        "config": disp,
                        "action": UNREADABLE_CONFIG,
                    }));
                    continue;
                }
                ConfigInspection::Malformed => {
                    actions.push(json!({
                        "client": client,
                        "config": disp,
                        "action": MALFORMED_CONFIG,
                    }));
                    continue;
                }
                ConfigInspection::Entry(entry) => entry,
            };
            let from_url = registration_url_of(&entry);
            if client == "claude-desktop" {
                actions.push(json!({
                    "client": client, "config": disp, "action": UNSUPPORTED_DESKTOP,
                }));
                continue;
            }
            if !stale_registration(&entry, &destination) {
                continue;
            }
            let action = |name: &str| {
                json!({
                    "client": client,
                    "config": disp,
                    "action": name,
                    "from": from_url,
                    "url": destination,
                })
            };
            if workspace_owned {
                actions.push(action(SKIPPED_WORKSPACE));
                continue;
            }
            if changed_within_a_minute(&path) {
                actions.push(action(REFUSED_RECENT));
                continue;
            }
            let pre_mtime = file_mtime(&path);
            let Some(mut data) = load_json_object(&path) else {
                actions.push(action(MALFORMED_CONFIG));
                continue;
            };
            if !replace_registration(&mut data, client) {
                actions.push(action(UNREPLACEABLE));
                continue;
            }
            actions.push(action(match backup_and_write(&path, &data, pre_mtime) {
                WriteOutcome::Written => REPOINTED,
                WriteOutcome::ChangedDuringWrite => REFUSED_RECENT,
                WriteOutcome::Failed => WRITE_FAILED,
            }));
        }
    }
    for (client, path, disp, workspace_owned) in hook_config_paths() {
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                actions.push(json!({
                    "client": client,
                    "config": disp,
                    "action": UNREADABLE_CONFIG,
                }));
                continue;
            }
            Ok(_) => {}
        }
        let broken = agent_install::broken_cairn_hooks(&path);
        if broken.is_empty() {
            continue;
        }
        let missing = broken.join(", ");
        let action = |name: &str| {
            json!({
                "client": client,
                "config": disp,
                "action": name,
                "url": missing,
            })
        };
        if workspace_owned {
            actions.push(action(SKIPPED_WORKSPACE));
            continue;
        }
        if changed_within_a_minute(&path) {
            actions.push(action(REFUSED_RECENT));
            continue;
        }
        let pre_mtime = file_mtime(&path);
        let Some(data) = load_json_object(&path) else {
            actions.push(action(MALFORMED_CONFIG));
            continue;
        };
        let Some(repaired) = agent_install::repair_hooks_value(&data, client) else {
            actions.push(action(UNREPLACEABLE));
            continue;
        };
        actions.push(action(
            match backup_and_write(&path, &repaired, pre_mtime) {
                WriteOutcome::Written => REPAIRED_HOOKS,
                WriteOutcome::ChangedDuringWrite => REFUSED_RECENT,
                WriteOutcome::Failed => WRITE_FAILED,
            },
        ));
    }
    actions
}

/// Outcome of an atomic backup-and-rewrite guarded by the pre-read mtime.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WriteOutcome {
    Written,
    ChangedDuringWrite,
    Failed,
}

pub(super) fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// A client may be mid-write on a file modified in the last 60 seconds; future mtimes pass.
pub(super) fn changed_within_a_minute(path: &Path) -> bool {
    file_mtime(path)
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|mtime| {
            let delta = now_epoch() - mtime.as_secs_f64();
            (0.0..60.0).contains(&delta)
        })
}

/// First unused numbered backup path (`<name>.bak`, `<name>.bak.1`, ...).
fn next_backup_path(path: &Path) -> PathBuf {
    let base = path.file_name().unwrap_or_default().to_string_lossy();
    let first = path.with_file_name(format!("{base}.bak"));
    if !first.exists() {
        return first;
    }
    let mut n = 1usize;
    loop {
        let candidate = path.with_file_name(format!("{base}.bak.{n}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Write `content` through a synced temp file that keeps the source permissions, renamed into place only when the file is unchanged.
fn atomic_write_if_unchanged(
    path: &Path,
    content: &str,
    expected_mtime: Option<std::time::SystemTime>,
) -> WriteOutcome {
    if expected_mtime.is_some() && file_mtime(path) != expected_mtime {
        return WriteOutcome::ChangedDuringWrite;
    }
    match crate::targz::write_renamed_with(path, content.as_bytes(), &SYNCED_PRESERVING) {
        Ok(()) => WriteOutcome::Written,
        Err(_) => WriteOutcome::Failed,
    }
}

/// Numbered backup beside the file, then atomic write if mtime still matches `expected_mtime`.
pub(super) fn backup_and_write(
    path: &Path,
    data: &Value,
    expected_mtime: Option<std::time::SystemTime>,
) -> WriteOutcome {
    if expected_mtime.is_some() && file_mtime(path) != expected_mtime {
        return WriteOutcome::ChangedDuringWrite;
    }
    let backup = next_backup_path(path);
    if !crate::agent_install::copy_to_backup(path, &backup) {
        return WriteOutcome::Failed;
    }
    let content = json_compat::dumps(data) + "\n";
    atomic_write_if_unchanged(path, &content, expected_mtime)
}

fn load_json_object(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    if parsed.is_object() {
        Some(parsed)
    } else {
        None
    }
}

pub(super) fn fix_summary_lines(actions: &[Value]) -> Vec<String> {
    let mut lines = Vec::new();
    for action in actions {
        let client = action
            .get("client")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let config = action
            .get("config")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let url = action.get("url").and_then(Value::as_str).unwrap_or("");
        let name = action.get("action").and_then(Value::as_str).unwrap_or("");
        let line = match name {
            REPOINTED => format!("repointed {client} in {config} to the daemon URL ({url})"),
            REPAIRED_HOOKS => {
                format!("repaired broken {client} hook binary in {config} (missing: {url})")
            }
            UNSUPPORTED_DESKTOP => format!(
                "{client} in {config} is unsupported: remove the cairn entry \
                 (Claude Desktop cannot speak the HTTP transport)"
            ),
            REFUSED_RECENT => format!(
                "refused {config}: changed recently; retry `cairn doctor --fix` \
                 after it settles"
            ),
            SKIPPED_WORKSPACE => format!(
                "skipped {config}: workspace-owned; edit the repo registration \
                 deliberately"
            ),
            UNREADABLE_CONFIG => format!(
                "could not inspect {config} (stat failed); retry `cairn doctor \
                 --fix` once the file is readable"
            ),
            MALFORMED_CONFIG => format!(
                "skipped {config}: not a JSON object; fix or remove the stale \
                 cairn entry manually"
            ),
            UNREPLACEABLE => format!(
                "could not repoint {config}: unrecognized registration shape; \
                 edit it manually"
            ),
            WRITE_FAILED => format!(
                "failed to update {config}: backup or write error; fix the file \
                 and re-run `cairn doctor --fix`"
            ),
            other => format!("{client} {config}: {other} ({url})"),
        };
        lines.push(line);
    }
    if !actions.is_empty() {
        lines.push(FIX_TRADEOFF.to_string());
    }
    lines
}
