//! Source adapters: fed files, directories, and repo scans.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::classify::fnmatch_name;

pub const INGEST_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
pub const FED_ORIGIN: &str = "fed";
pub const FED_REPO: &str = "workspace";
pub const CONVERTED_ORIGIN: &str = "converted";
pub const CONVERT_SUFFIXES: [&str; 2] = [".pdf", ".docx"];

/// The adapter yield contract: (repo, relpath, text, origin).
pub(super) type SourcedDoc = (String, String, String, String);
/// Adapter-level skips as (relpath, reason) pairs.
type AdapterSkips = Vec<(String, String)>;

fn size_skip_reason(path: &Path) -> Option<String> {
    match std::fs::metadata(path) {
        Err(e) => Some(format!("unreadable: {e}")),
        Ok(meta) => {
            let size = meta.len();
            (size > INGEST_MAX_FILE_SIZE)
                .then(|| format!("file too large ({size} > {INGEST_MAX_FILE_SIZE} bytes)"))
        }
    }
}

fn read_utf8(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Path-independent relative identifier for a single fed file.
fn fed_file_relpath(path: &Path, workspace: Option<&Path>) -> String {
    if let Some(ws) = workspace
        && let (Ok(canon_file), Ok(canon_ws)) = (path.canonicalize(), ws.canonicalize())
        && let Ok(rel) = canon_file.strip_prefix(&canon_ws)
    {
        let s = rel.to_string_lossy().replace('\\', "/");
        if !s.is_empty() {
            return s;
        }
    }
    if !path.is_absolute() {
        let mut cleaned: Vec<String> = Vec::new();
        let mut valid = true;
        for comp in path.components() {
            match comp {
                std::path::Component::Normal(os) => {
                    cleaned.push(os.to_string_lossy().to_string());
                }
                std::path::Component::CurDir => {}
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if valid && !cleaned.is_empty() {
            return cleaned.join("/");
        }
    }
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().replace('\\', "/"))
}

fn unsupported_type_reason(path: &Path, dir_scan: bool) -> String {
    let suffix = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    if suffix.is_empty() {
        return "unsupported type: no suffix".to_string();
    }
    if dir_scan && CONVERT_SUFFIXES.contains(&suffix.to_lowercase().as_str()) {
        return format!("unsupported type: {suffix} (pass via --file)");
    }
    format!("unsupported type: {suffix}")
}

fn dedupe_file(path: &Path, seen_files: &mut HashSet<PathBuf>) -> bool {
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    seen_files.insert(key)
}

/// Fed markdown and directory documents; skips are returned alongside.
pub(super) fn fed_markdown_docs(
    paths: &[PathBuf],
    workspace: Option<&Path>,
    seen_files: &mut HashSet<PathBuf>,
) -> Result<(Vec<SourcedDoc>, AdapterSkips), String> {
    let mut docs = Vec::new();
    let mut skipped = Vec::new();
    for path in paths {
        if !path.exists() {
            return Err(format!("Fed path does not exist: {}", path.display()));
        }
        if path.is_dir() {
            let (md_files, other_files) = walk_dir_files(path);
            for md_file in md_files {
                if !dedupe_file(&md_file, seen_files) {
                    continue;
                }
                let relpath = md_file
                    .strip_prefix(path)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| fed_file_relpath(&md_file, workspace));
                if let Some(doc) = yield_document(&md_file, &relpath, &mut skipped) {
                    docs.push(doc);
                }
            }
            for other in other_files {
                if !dedupe_file(&other, seen_files) {
                    continue;
                }
                let relpath = other
                    .strip_prefix(path)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| fed_file_relpath(&other, workspace));
                skipped.push((relpath, unsupported_type_reason(&other, true)));
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            if !dedupe_file(path, seen_files) {
                continue;
            }
            let relpath = fed_file_relpath(path, workspace);
            if let Some(doc) = yield_document(path, &relpath, &mut skipped) {
                docs.push(doc);
            }
        } else {
            if !dedupe_file(path, seen_files) {
                continue;
            }
            let relpath = fed_file_relpath(path, workspace);
            skipped.push((relpath, unsupported_type_reason(path, false)));
        }
    }
    Ok((docs, skipped))
}

fn yield_document(
    path: &Path,
    relpath: &str,
    skipped: &mut Vec<(String, String)>,
) -> Option<SourcedDoc> {
    if let Some(reason) = size_skip_reason(path) {
        skipped.push((relpath.to_string(), reason));
        return None;
    }
    match read_utf8(path) {
        Ok(text) => Some((
            FED_REPO.to_string(),
            relpath.to_string(),
            text,
            FED_ORIGIN.to_string(),
        )),
        Err(e) => {
            skipped.push((relpath.to_string(), format!("unreadable: {e}")));
            None
        }
    }
}

/// Walk regular non-hidden files under `root`, skipping symlinks and revisited dirs.
fn walk_dir_files(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut md_files = Vec::new();
    let mut other_files = Vec::new();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    if let Ok(canon) = root.canonicalize() {
        visited.insert(canon);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let p = entry.path();
            if ft.is_dir() {
                if let Ok(canon) = p.canonicalize()
                    && visited.insert(canon)
                {
                    stack.push(p);
                }
            } else if ft.is_file() {
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) {
                    md_files.push(p);
                } else {
                    other_files.push(p);
                }
            }
        }
    }
    md_files.sort();
    other_files.sort();
    (md_files, other_files)
}

/// The lowercased ".ext" suffix of `path`, or "".
fn convert_suffix(path: &Path) -> String {
    path.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

/// Native docx/PDF conversion of the fed binary documents.
pub(super) fn fed_binary_docs(
    paths: &[PathBuf],
    workspace: Option<&Path>,
    seen_files: &mut HashSet<PathBuf>,
) -> Result<(Vec<SourcedDoc>, AdapterSkips), String> {
    let mut docs = Vec::new();
    let mut skipped = Vec::new();
    for path in paths {
        if !path.exists() {
            return Err(format!("Fed path does not exist: {}", path.display()));
        }
        let suffix = convert_suffix(path);
        if !CONVERT_SUFFIXES.contains(&suffix.as_str()) {
            continue;
        }
        if !dedupe_file(path, seen_files) {
            continue;
        }
        let relpath = fed_file_relpath(path, workspace);
        match convert_natively(path, &suffix) {
            Ok(markdown) => docs.push((
                FED_REPO.to_string(),
                relpath,
                markdown,
                CONVERTED_ORIGIN.to_string(),
            )),
            Err(reason) => skipped.push((relpath, reason)),
        }
    }
    Ok((docs, skipped))
}

/// Native docx/PDF conversion under the ingest size bound.
fn convert_natively(path: &Path, suffix: &str) -> Result<String, String> {
    if let Some(reason) = size_skip_reason(path) {
        return Err(reason);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("conversion failed: {e}"))?;
    crate::convert::convert_document(suffix, &bytes)
}

pub(super) const DEFAULT_DOC_DIRS: [&str; 4] = ["docs", "decisions", "adr", "adrs"];

#[derive(Debug, Clone)]
struct SkipRule {
    kind: &'static str,
    pattern: String,
    reason: String,
}

fn skip_rules(add: &[String], disable: &[String]) -> Vec<SkipRule> {
    const SKIP_LIST: &[(&str, &str, &str, &str)] = &[
        ("dir", "drafts", "skip-list: drafts directory", "drafts"),
        (
            "dir",
            "meetings",
            "skip-list: meetings directory",
            "meetings",
        ),
        (
            "dir",
            "*_generated",
            "skip-list: generated mirror directory",
            "generated",
        ),
        (
            "dir",
            "changelogs",
            "skip-list: changelogs directory",
            "changelogs",
        ),
        (
            "dir",
            "templates",
            "skip-list: templates directory",
            "templates",
        ),
        (
            "file",
            "changelog*",
            "skip-list: changelog file",
            "changelogs",
        ),
        ("file", "template*", "skip-list: template file", "templates"),
        (
            "file",
            "*-template.md",
            "skip-list: template file",
            "templates",
        ),
        (
            "file",
            "meeting-notes*",
            "skip-list: meeting-notes file",
            "meetings",
        ),
    ];
    let disabled: HashSet<&str> = disable.iter().map(String::as_str).collect();
    let mut rules: Vec<SkipRule> = SKIP_LIST
        .iter()
        .filter(|(_, _, _, category)| !disabled.contains(category))
        .map(|(kind, pattern, reason, _category)| SkipRule {
            kind,
            pattern: pattern.to_string(),
            reason: reason.to_string(),
        })
        .collect();
    for pattern in add {
        let kind = if pattern.ends_with('/') {
            "dir"
        } else {
            "file"
        };
        rules.push(SkipRule {
            kind,
            pattern: pattern.trim_end_matches('/').to_lowercase(),
            reason: format!("skip-list: {pattern} (workspace)"),
        });
    }
    rules
}

fn skip_reason(rel: &str, rules: &[SkipRule]) -> Option<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    let filename = parts.last().copied().unwrap_or_default().to_lowercase();
    for rule in rules {
        if rule.kind == "dir" {
            if dir_rule_matches(&parts, &rule.pattern) {
                return Some(rule.reason.clone());
            }
        } else if fnmatch_name(&filename, &rule.pattern) {
            return Some(rule.reason.clone());
        }
    }
    None
}

fn dir_rule_matches(parts: &[&str], pattern: &str) -> bool {
    if parts.len() < 2 {
        return false;
    }
    let segments: Vec<String> = parts[..parts.len() - 1]
        .iter()
        .map(|p| p.to_lowercase())
        .collect();
    if segments.iter().any(|s| fnmatch_name(s, pattern)) {
        return true;
    }
    (2..=segments.len()).any(|i| fnmatch_name(&segments[..i].join("/"), pattern))
}

/// Canonicalize a repo directory and return its canonical path and directory name.
fn resolve_repo_root(repo_root: &Path) -> Result<(PathBuf, String), String> {
    if !repo_root.is_dir() {
        return Err(format!("Repo root does not exist: {}", repo_root.display()));
    }
    let canonical = repo_root
        .canonicalize()
        .map_err(|e| format!("Could not resolve repo root {}: {e}", repo_root.display()))?;
    let repo = canonical
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            format!(
                "Repo root '{}' has no directory name; pass a named repository directory",
                repo_root.display()
            )
        })?;
    Ok((canonical, repo))
}

pub(super) fn repo_scan_docs(
    repo_root: &Path,
    add: &[String],
    disable: &[String],
    seen_files: &mut HashSet<PathBuf>,
) -> Result<(String, Vec<SourcedDoc>, AdapterSkips), String> {
    let (canonical_root, repo) = resolve_repo_root(repo_root)?;
    let rules = skip_rules(add, disable);
    let mut docs = Vec::new();
    let mut skipped = Vec::new();
    for doc_dir in DEFAULT_DOC_DIRS {
        let root = canonical_root.join(doc_dir);
        if !root.is_dir() {
            continue;
        }
        let (md_files, other_files) = walk_dir_files(&root);
        for md_file in md_files {
            if !dedupe_file(&md_file, seen_files) {
                continue;
            }
            let rel = md_file
                .strip_prefix(&canonical_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let mut reason = skip_reason(&rel, &rules);
            if reason.is_none() {
                reason = size_skip_reason(&md_file);
            }
            if let Some(reason) = reason {
                skipped.push((rel.clone(), reason));
                continue;
            }
            match read_utf8(&md_file) {
                Ok(text) => docs.push((repo.clone(), rel, text, repo.clone())),
                Err(e) => skipped.push((rel, format!("unreadable: {e}"))),
            }
        }
        for other in other_files {
            if !dedupe_file(&other, seen_files) {
                continue;
            }
            let rel = other
                .strip_prefix(&canonical_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let reason =
                skip_reason(&rel, &rules).unwrap_or_else(|| unsupported_type_reason(&other, true));
            skipped.push((rel, reason));
        }
    }
    Ok((repo, docs, skipped))
}
