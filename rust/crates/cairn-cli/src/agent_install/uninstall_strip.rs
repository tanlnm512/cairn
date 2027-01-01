//! Helpers that strip cairn-owned files and config entries on uninstall.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent_templates as templates;

use super::fs_merge::{load_json_or_none, remove_symlink, write_agent_file};
use super::hooks::strip_hook_event;
use super::manifest::cairn_written;
use super::{InstallResult, MARKER};

pub(super) fn rm_if_exists(path: &Path, res: &mut InstallResult) {
    if !path.exists() {
        return;
    }
    match std::fs::remove_file(path) {
        Ok(()) => res.written.push(format!("removed {}", path.display())),
        Err(e) => res.fail("remove", &path.display().to_string(), &e.to_string()),
    }
}

pub(super) fn rmdir_if_empty(path: &Path, res: &mut InstallResult) {
    if path.is_dir() && std::fs::remove_dir(path).is_ok() {
        res.written
            .push(format!("removed empty dir {}", path.display()));
    }
}

pub(super) fn rm_tree_if_cairn(path: &Path, res: &mut InstallResult) {
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    if path.file_name().unwrap_or_default() != MARKER {
        res.notes.push(format!(
            "warning: refused to remove {}/: not cairn-scoped (directory must be named \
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
        let ours = std::fs::read_to_string(&file).is_ok_and(|text| cairn_written(&text))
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
            &format!(
                "{stuck} cairn {} could not be removed",
                crate::ui::plural(stuck, "file", "files")
            ),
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
            "kept {kept} modified/non-cairn {} in {}/; remove manually if intended.",
            crate::ui::plural(kept, "file", "files"),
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
/// byte-identical to one of `expected`, or a file cairn wrote.
pub(super) fn rm_if_ours_any(path: &Path, expected: &[&str], res: &mut InstallResult) {
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    let matches_template =
        |text: String| expected.iter().any(|exp| text == *exp) || cairn_written(&text);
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

pub(super) fn rm_if_ours(path: &Path, expected: &str, res: &mut InstallResult) {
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

pub(super) fn strip_mcp(path: &Path, res: &mut InstallResult) {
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
pub(super) fn strip_mcp_zcode(path: &Path, res: &mut InstallResult, dry_run: bool) -> bool {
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

pub(super) fn strip_mcp_kilo(path: &Path, res: &mut InstallResult) {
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

pub(super) fn strip_mcp_opencode(path: &Path, res: &mut InstallResult) {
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
pub(super) fn strip_hooks_matching(path: &Path, res: &mut InstallResult) {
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
