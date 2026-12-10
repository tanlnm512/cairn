//! Agent file writers, symlinks, backups, JSON merging, and idempotency checks.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::agent_templates as templates;
use crate::cli_paths::home_dir;
use crate::targz::{AtomicOpts, Mode};

use super::hooks::{
    entry_commands, entry_entrypoints, looks_like_cairn_hook, strip_cairn_entries,
    strip_hook_event, superseded_hook_events,
};
use super::manifest::{Entry, Kind, Ownership, is_symlink, retire_skill_files};
use super::orchestrate::note_embedded_key_in;
use super::templates::stamped;
use super::uninstall_strip::rm_tree_if_cairn;
use super::{InstallCtx, InstallResult, MARKER};

/// An installed client file: synced, the replaced file's permission bits.
const SYNCED_PRESERVING: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Preserve,
};

/// Create `path`'s parent directories, then write `content` through a synced
/// temp file and rename; an existing file keeps its permission bits on the replacement.
pub(super) fn write_agent_file(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::targz::write_renamed_with(path, content.as_bytes(), &SYNCED_PRESERVING)
}

/// The JSON value of `path`: strict JSON, or JSONC (BOM, comments, trailing
/// commas) stripped; None when unreadable or not JSON.
pub(super) fn load_json_or_none(path: &Path) -> Option<Value> {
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

/// Write a cairn-rendered file, unless it exists and is not cairn's to replace.
pub(super) fn write_file(path: &Path, content: &str, ctx: &InstallCtx, res: &mut InstallResult) {
    write_owned(path, content, Kind::File, ctx, res);
}

fn write_owned(path: &Path, content: &str, kind: Kind, ctx: &InstallCtx, res: &mut InstallResult) {
    let entry = Entry::content(res.owner(), kind, content.as_bytes());
    if path.symlink_metadata().is_ok() {
        let unchanged =
            !is_symlink(path) && std::fs::read(path).is_ok_and(|bytes| bytes == content.as_bytes());
        if unchanged {
            res.add(path, true);
            res.own(ctx, path, entry);
            return;
        }
        if !may_replace(path, ctx, res) {
            return;
        }
    }
    if ctx.dry_run {
        res.written.push(format!("would write {}", path.display()));
        res.own(ctx, path, entry);
        return;
    }
    match write_agent_file(path, content) {
        Ok(()) => {
            res.add(path, false);
            res.own(ctx, path, entry);
        }
        Err(e) => res.fail("write", &path.display().to_string(), &e.to_string()),
    }
}

/// Whether the existing `path` may be replaced: cairn's own unchanged or
/// pre-manifest file, or anything under --force. A hand-edited file is kept
/// with its record carried forward; a foreign one is skipped.
fn may_replace(path: &Path, ctx: &InstallCtx, res: &mut InstallResult) -> bool {
    if ctx.force {
        return true;
    }
    match ctx.prior.ownership(&ctx.base, path) {
        Ownership::Unmodified | Ownership::Legacy => true,
        Ownership::Modified => {
            res.kept.push(path.display().to_string());
            if let Some(entry) = ctx.prior.entry(&ctx.base, path) {
                res.own(ctx, path, entry.clone());
            }
            false
        }
        Ownership::Foreign => {
            res.add(path, true);
            false
        }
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

/// Write the skill tree into `dest_dir` as `kind` files and retire the files
/// earlier releases shipped there.
pub(super) fn write_tree(dest_dir: &Path, kind: Kind, ctx: &InstallCtx, res: &mut InstallResult) {
    for (rel, content) in templates::skill_tree() {
        write_owned(&dest_dir.join(rel), &stamped(content), kind, ctx, res);
    }
    retire_skill_files(dest_dir, ctx.dry_run, res);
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
pub(super) fn remove_symlink(path: &Path) -> std::io::Result<()> {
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

/// True when hub files should be copied to `dest` rather than linked: asked
/// for, or how the recorded install placed them.
fn wants_copy(dest: &Path, ctx: &InstallCtx) -> bool {
    ctx.copy
        || ctx.prior.has_copies_under(&ctx.base, dest)
        || ctx
            .prior
            .entry(&ctx.base, dest)
            .is_some_and(|e| e.kind == Kind::Copy)
}

/// Clear `dest` for a new link or copy; false when it must stay (or, in a dry
/// run, once the planned write is reported).
fn clear_slot(dest: &Path, planned: Entry, ctx: &InstallCtx, res: &mut InstallResult) -> bool {
    if dest.symlink_metadata().is_ok() && !may_replace(dest, ctx, res) {
        return false;
    }
    if ctx.dry_run {
        res.written.push(format!("would write {}", dest.display()));
        res.own(ctx, dest, planned);
        return false;
    }
    if is_symlink(dest) {
        let _ = remove_symlink(dest);
    } else if dest.is_file() {
        let _ = std::fs::remove_file(dest);
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    true
}

/// Point `dest_dir` at the hub skill tree: a symlink, else a copied tree
/// synced file by file.
pub(super) fn link_or_write_dir(
    link_target: &Path,
    dest_dir: &Path,
    ctx: &InstallCtx,
    res: &mut InstallResult,
) {
    let copy = wants_copy(dest_dir, ctx);
    let link = Entry::link(res.owner(), link_target);
    if !copy && std::fs::read_link(dest_dir).is_ok_and(|t| t == link_target) {
        res.add(dest_dir, true);
        res.own(ctx, dest_dir, link);
        return;
    }
    if dest_dir.is_dir() && !is_symlink(dest_dir) {
        if ctx.force && !copy && !ctx.dry_run {
            rm_tree_if_cairn(dest_dir, &mut InstallResult::new(""));
        }
        if dest_dir.exists() {
            write_tree(dest_dir, Kind::Copy, ctx, res);
            return;
        }
    }
    if copy {
        if is_symlink(dest_dir) && !clear_slot(dest_dir, link, ctx, res) {
            return;
        }
        write_tree(dest_dir, Kind::Copy, ctx, res);
        return;
    }
    if !clear_slot(dest_dir, link.clone(), ctx, res) {
        return;
    }
    if create_dir_symlink(link_target, dest_dir).is_ok() {
        res.add(dest_dir, false);
        res.own(ctx, dest_dir, link);
        return;
    }
    write_tree(dest_dir, Kind::Copy, ctx, res);
}

/// Point `dest_file` at its hub file: a symlink, else a copy of `hub_content`.
pub(super) fn link_or_write_file(
    link_target: &Path,
    dest_file: &Path,
    hub_content: &str,
    ctx: &InstallCtx,
    res: &mut InstallResult,
) {
    let copy = wants_copy(dest_file, ctx);
    let link = Entry::link(res.owner(), link_target);
    if copy {
        if is_symlink(dest_file) && !clear_slot(dest_file, link, ctx, res) {
            return;
        }
        write_owned(dest_file, hub_content, Kind::Copy, ctx, res);
        return;
    }
    if std::fs::read_link(dest_file).is_ok_and(|t| t == link_target) {
        res.add(dest_file, true);
        res.own(ctx, dest_file, link);
        return;
    }
    if !clear_slot(dest_file, link.clone(), ctx, res) {
        return;
    }
    if create_file_symlink(link_target, dest_file).is_ok() {
        res.add(dest_file, false);
        res.own(ctx, dest_file, link);
        return;
    }
    write_owned(dest_file, hub_content, Kind::Copy, ctx, res);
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

pub(super) fn merge_json_file(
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

pub(super) fn note_mcp_merge(res: &mut InstallResult, path: &Path, detail: &str) {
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
pub(super) fn cairn_hooks_in(hooks: &Map<String, Value>) -> (Vec<&'static str>, Vec<String>) {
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

pub(super) fn deep_merge(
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
