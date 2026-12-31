//! Repo scanner: discover repos and enumerate source files by language with
//! a 4-layer filter (skip dirs, gitignore, config, size).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::config::load_config;
use crate::gitignore::GitIgnoreSpec;

/// Extension -> language mapping.
pub fn extension_language(suffix: &str) -> Option<&'static str> {
    Some(match suffix {
        ".kt" => "kotlin",
        ".java" => "java",
        ".swift" => "swift",
        ".py" => "python",
        // .tsx picks the TSX grammar internally but routes as "typescript".
        ".ts" | ".tsx" | ".mts" | ".cts" => "typescript",
        ".js" | ".jsx" | ".mjs" | ".cjs" => "javascript",
        ".dart" => "dart",
        ".go" => "go",
        ".php" | ".phtml" | ".php3" | ".php4" | ".php5" => "php",
        ".rb" | ".rbw" => "ruby",
        ".rs" => "rust",
        ".cs" | ".csx" => "csharp",
        ".m" | ".mm" => "objc",
        // Ambiguous across objc/cpp/c; resolved by header sniffing.
        ".h" => "header",
        ".hpp" => "cpp",
        ".c" => "c",
        ".cpp" | ".cc" | ".cxx" => "cpp",
        _ => return None,
    })
}

/// Directories never scanned.
pub const DEFAULT_SKIP_DIRS: &[&str] = &[
    // build output
    "build",
    "out",
    "dist",
    "target",
    "bin",
    "obj",
    // vcs
    ".git",
    ".hg",
    ".svn",
    // package managers / deps
    "node_modules",
    ".venv",
    "venv",
    "env",
    "Pods",
    "vendor",
    "Carthage",
    ".swiftpm",
    ".build",
    // gradle/maven
    ".gradle",
    ".m2",
    // caches / generated
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".next",
    ".nuxt",
    ".turbo",
    ".parcel-cache",
    "coverage",
    ".nyc_output",
    // IDE / editor state
    ".idea",
    ".vscode",
    // cairn's own store (never index the index)
    ".cairn",
];

pub const MAX_FILE_SIZE: u64 = 1_000_000;

pub const REASON_DEFAULT_SKIP: &str = "default_skip";
pub const REASON_GITIGNORED: &str = "gitignored";
pub const REASON_CONFIG_EXCLUDE: &str = "config_exclude";
pub const REASON_SIZE_CAP: &str = "size_cap";
pub const REASON_MINIFIED: &str = "minified_asset";
pub const REASON_PARSER_UNAVAILABLE: &str = "parser_unavailable";
pub const REASON_STAT_ERROR: &str = "stat_error";

/// A source file selected for indexing.
#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub repo: String,
    pub repo_path: String,
    pub path: String,
    pub rel_path: String,
    pub language: String,
    pub hash: String,
}

/// A file the scanner chose not to index, with the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct SkipInfo {
    pub repo: String,
    pub path: String,
    pub rel_path: String,
    pub reason: String,
    pub size_bytes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepositoryRecord {
    pub repo_id: String,
    pub path: PathBuf,
}

fn is_skip_dir_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    DEFAULT_SKIP_DIRS.contains(&name) || DEFAULT_SKIP_DIRS.contains(&lower.as_str())
}

/// Disambiguate .h headers between objc, cpp, and c (first 4096 chars).
pub fn detect_header_language(path: &Path) -> String {
    let content = std::fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let head: String = content.chars().take(4096).collect();
    if head.contains("@interface") || head.contains("@protocol") || head.contains("#import") {
        return "objc".to_string();
    }
    if head.contains("class ")
        || head.contains("namespace ")
        || head.contains("template ")
        || head.contains("std::")
    {
        return "cpp".to_string();
    }
    "c".to_string()
}

/// Map a suffix to its parser language, sniffing ambiguous headers.
pub fn resolve_file_language(suffix: &str, abs_path: &Path) -> String {
    match extension_language(suffix) {
        Some("header") => detect_header_language(abs_path),
        Some(lang) => lang.to_string(),
        None => String::new(),
    }
}

fn top_level_records(root: &Path) -> Vec<RepositoryRecord> {
    let mut records = Vec::new();
    let mut children: Vec<PathBuf> = match std::fs::read_dir(root) {
        Ok(entries) => entries.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(_) => return records,
    };
    children.sort();
    for child in children {
        if !child.is_dir() {
            continue;
        }
        let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_skip_dir_name(name) {
            continue;
        }
        // A child .git FILE is a submodule pointer: part of the parent repo,
        // not a repository of its own to discover.
        if child.join(".git").is_dir() {
            let repo_id = name.to_string();
            records.push(RepositoryRecord {
                repo_id,
                path: child,
            });
        }
    }
    if !records.is_empty() {
        return records;
    }
    if root.join(".git").exists() {
        return vec![RepositoryRecord {
            repo_id: dir_repo_id(root),
            path: root.to_path_buf(),
        }];
    }
    Vec::new()
}

/// A directory's repository id: the basename of its resolved form, so every
/// spelling of one workspace (relative, `..`, through a symlink) names it alike.
pub(crate) fn dir_repo_id(dir: &Path) -> String {
    cairn_store::paths::resolve_path(dir)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string()
}

/// Preorder descendant directories under `root`, pruning skip dirs, symlinks and `pruned` dirs.
fn descendant_directories(root: &Path, pruned: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for child in sorted_subdirs(&dir).into_iter().rev() {
            if is_skip_dir_path(&child) || pruned(&child) {
                continue;
            }
            out.push(child.clone());
            stack.push(child);
        }
    }
    out
}

/// Stable ids and roots for every repository selected by config.
pub fn discover_repo_records(workspace: &str) -> Result<Vec<RepositoryRecord>, String> {
    let root = Path::new(workspace);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut records: Vec<RepositoryRecord> = Vec::new();
    let mut workspace_config: Option<crate::config::CairnConfig> = None;
    for record in top_level_records(root) {
        if workspace_config.is_none() {
            workspace_config = Some(load_config(root)?);
        }
        let ws_nested = workspace_config
            .as_ref()
            .expect("config")
            .include_nested_repos;
        let repo_nested = load_config(&record.path)?.include_nested_repos;
        let include_nested = ws_nested || repo_nested;
        let top_id = record.repo_id.clone();
        let top_path = record.path.clone();
        records.push(record);
        if !include_nested {
            continue;
        }
        for candidate in descendant_directories(&top_path, &|_| false) {
            if !candidate.join(".git").exists() {
                continue;
            }
            let relative = candidate
                .strip_prefix(&top_path)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            records.push(RepositoryRecord {
                repo_id: format!("{top_id}/{relative}"),
                path: candidate,
            });
        }
    }
    records.sort_by(|a, b| a.path.to_string_lossy().cmp(&b.path.to_string_lossy()));
    Ok(records)
}

/// Load compiled nested gitignore specs for a repository, keyed by owning dir.
/// Skip dirs, symlinks and ignored dirs are not descended into, so a huge
/// ignored tree costs nothing; ancestors always precede their descendants.
fn load_gitignores(repo_root: &Path) -> Vec<(PathBuf, GitIgnoreSpec)> {
    let mut specs: Vec<(PathBuf, GitIgnoreSpec)> = Vec::new();
    let mut negated = false;
    let mut stack = vec![repo_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Some(spec) = read_gitignore_spec(&dir) {
            negated |= spec.has_negation();
            specs.push((dir.clone(), spec));
        }
        for child in sorted_subdirs(&dir).into_iter().rev() {
            if is_skip_dir_path(&child) || (!negated && is_ignored_dir(&child, &specs)) {
                continue;
            }
            stack.push(child);
        }
    }
    specs
}

fn read_gitignore_spec(dir: &Path) -> Option<GitIgnoreSpec> {
    let bytes = std::fs::read(dir.join(".gitignore")).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let has_content = lines.iter().any(|ln| {
        let t = ln.trim();
        !t.is_empty() && !t.starts_with('#')
    });
    has_content.then(|| GitIgnoreSpec::from_lines(&lines))
}

/// Sorted non-symlink child directories.
fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && !p.is_symlink())
        .collect();
    children.sort();
    children
}

fn is_skip_dir_path(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(is_skip_dir_name)
}

/// A directory the specs ignore as a whole, tested through a probe child.
fn is_ignored_dir(dir: &Path, specs: &[(PathBuf, GitIgnoreSpec)]) -> bool {
    is_gitignored(&dir.join("_"), specs)
}

/// Whether any applicable `.gitignore` ignores the file; the deepest owning
/// spec with a matching rule decides, so a nested `!pattern` re-includes.
fn is_gitignored(abs_path: &Path, specs: &[(PathBuf, GitIgnoreSpec)]) -> bool {
    let abs_str = abs_path.to_string_lossy();
    for (gi_dir, spec) in specs.iter().rev() {
        let gi_str = gi_dir.to_string_lossy();
        let prefix = format!("{gi_str}{}", std::path::MAIN_SEPARATOR);
        if abs_str == gi_str || !abs_str.starts_with(&prefix) {
            continue;
        }
        let Ok(rel) = abs_path.strip_prefix(gi_dir) else {
            continue;
        };
        match spec.decision(
            &rel.to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/"),
        ) {
            Some(ignored) => return ignored,
            None => continue,
        }
    }
    false
}

fn match_root_relative(spec: &GitIgnoreSpec, abs_path: &Path, repo_root: &Path) -> bool {
    let Ok(rel) = abs_path.strip_prefix(repo_root) else {
        return false;
    };
    spec.is_ignored(
        &rel.to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    )
}

fn is_minified(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_lowercase().contains(".min."))
}

/// The 4-layer filter: indexing eligibility and skip reason for one file.
pub fn classify_file(
    abs_path: &Path,
    repo_root: &Path,
    gitignore_specs: &[(PathBuf, GitIgnoreSpec)],
    exclude_spec: Option<&GitIgnoreSpec>,
    include_spec: Option<&GitIgnoreSpec>,
) -> (bool, String) {
    let rel_parts_ok = abs_path.strip_prefix(repo_root).is_ok();
    if !rel_parts_ok {
        return (false, REASON_DEFAULT_SKIP.to_string());
    }

    // `include` override first; only the Layer D skips still apply.
    if let Some(include) = include_spec
        && match_root_relative(include, abs_path, repo_root)
    {
        if is_minified(abs_path) {
            return (false, REASON_MINIFIED.to_string());
        }
        let Ok(meta) = abs_path.metadata() else {
            return (false, REASON_STAT_ERROR.to_string());
        };
        if meta.len() > MAX_FILE_SIZE {
            return (false, REASON_SIZE_CAP.to_string());
        }
        return (true, String::new());
    }

    // Layer A: default skip dirs.
    let rel_parts = abs_path
        .strip_prefix(repo_root)
        .unwrap_or_else(|_| Path::new(""))
        .components();
    for part in rel_parts {
        if let Some(name) = part.as_os_str().to_str()
            && is_skip_dir_name(name)
        {
            return (false, REASON_DEFAULT_SKIP.to_string());
        }
    }

    // Layer B: gitignore.
    if is_gitignored(abs_path, gitignore_specs) {
        return (false, REASON_GITIGNORED.to_string());
    }

    // Layer C: cairn.json exclude.
    if let Some(exclude) = exclude_spec
        && match_root_relative(exclude, abs_path, repo_root)
    {
        return (false, REASON_CONFIG_EXCLUDE.to_string());
    }

    // Layer D: minified bundles, then the size cap.
    if is_minified(abs_path) {
        return (false, REASON_MINIFIED.to_string());
    }
    let Ok(meta) = abs_path.metadata() else {
        return (false, REASON_STAT_ERROR.to_string());
    };
    if meta.len() > MAX_FILE_SIZE {
        return (false, REASON_SIZE_CAP.to_string());
    }
    (true, String::new())
}

/// A repository's compiled scan filters: gitignore specs, then the
/// `cairn.json` exclude and include specs.
type RepoFilters = (
    Vec<(PathBuf, GitIgnoreSpec)>,
    Option<GitIgnoreSpec>,
    Option<GitIgnoreSpec>,
);

fn spec_of(lines: &[String]) -> Option<GitIgnoreSpec> {
    (!lines.is_empty()).then(|| {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        GitIgnoreSpec::from_lines(&lines)
    })
}

fn repo_filters(repo_root: &Path) -> Result<RepoFilters, String> {
    let config = load_config(repo_root)?;
    Ok((
        load_gitignores(repo_root),
        spec_of(&config.exclude),
        spec_of(&config.include),
    ))
}

/// The scan's eligibility decision for files outside a scan, each
/// repository's filters loaded once.
#[derive(Default)]
pub struct FileClassifier {
    filters: HashMap<PathBuf, Result<RepoFilters, String>>,
}

impl FileClassifier {
    /// `classify_file`'s decision for `abs_path` under `repo_root`; `None`
    /// when the path does not lie under the root.
    pub fn decide(
        &mut self,
        abs_path: &Path,
        repo_root: &Path,
    ) -> Result<Option<(bool, String)>, String> {
        let filters = self
            .filters
            .entry(repo_root.to_path_buf())
            .or_insert_with(|| repo_filters(repo_root));
        match filters {
            Ok((specs, exclude, include)) => Ok(classify_under(
                abs_path,
                repo_root,
                specs,
                exclude.as_ref(),
                include.as_ref(),
            )),
            Err(e) => Err(e.clone()),
        }
    }
}

/// `classify_file` with no decision for a path outside `repo_root`.
fn classify_under(
    abs_path: &Path,
    repo_root: &Path,
    specs: &[(PathBuf, GitIgnoreSpec)],
    exclude: Option<&GitIgnoreSpec>,
    include: Option<&GitIgnoreSpec>,
) -> Option<(bool, String)> {
    abs_path.strip_prefix(repo_root).ok()?;
    Some(classify_file(abs_path, repo_root, specs, exclude, include))
}

/// One repo's file walk: sorted names, pruned symlink/nested-repo dirs,
/// symlink files skipped. Skip dirs stay pruned unless `include` patterns
/// must reach files inside them; `pruned` dirs are never entered.
fn walk_repo_files(
    repo_path: &Path,
    prune_skip_dirs: bool,
    pruned: &dyn Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut boundaries: HashSet<String> = HashSet::new();
    for dir in descendant_directories(repo_path, pruned) {
        if dir.join(".git").exists()
            && let Ok(resolved) = dir.canonicalize()
        {
            boundaries.insert(resolved.to_string_lossy().into_owned());
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![repo_path.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let mut names: Vec<PathBuf> = match std::fs::read_dir(&directory) {
            Ok(entries) => entries.filter_map(|e| e.ok().map(|e| e.path())).collect(),
            Err(_) => continue,
        };
        names.sort();

        let mut kept_dirs: Vec<PathBuf> = Vec::new();
        for child in &names {
            if !child.is_dir() {
                continue;
            }
            if child.is_symlink() {
                continue;
            }
            let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if (prune_skip_dirs && is_skip_dir_name(name)) || pruned(child) {
                continue;
            }
            if let Ok(resolved) = child.canonicalize()
                && boundaries.contains(&resolved.to_string_lossy().into_owned())
            {
                continue;
            }
            kept_dirs.push(child.clone());
        }
        // Reverse-push keeps lexicographic preorder like os.walk's top-down order.
        for child in kept_dirs.into_iter().rev() {
            stack.push(child);
        }

        for child in &names {
            if !child.is_file() {
                continue;
            }
            if child.is_symlink() {
                continue;
            }
            out.push(child.clone());
        }
    }
    out
}

/// Repository files to index plus records for skipped files, in walk order.
pub fn iter_files_and_skips(
    repo_id: &str,
    repo_path: &Path,
) -> Result<(Vec<FileInfo>, Vec<SkipInfo>), String> {
    iter_files_inner(repo_id, repo_path, true)
}

/// Walk-only variant: same file set and skip classification, `FileInfo.hash`
/// stays empty — no file bytes are read. Freshness probes compare paths only.
pub fn iter_files_walk(
    repo_id: &str,
    repo_path: &Path,
) -> Result<(Vec<FileInfo>, Vec<SkipInfo>), String> {
    iter_files_inner(repo_id, repo_path, false)
}

fn iter_files_inner(
    repo_id: &str,
    repo_path: &Path,
    with_hash: bool,
) -> Result<(Vec<FileInfo>, Vec<SkipInfo>), String> {
    let (specs, exclude_spec, include_spec) = repo_filters(repo_path)?;

    let mut files = Vec::new();
    let mut skips = Vec::new();
    // A probe-only walk never reports skips, so it need not enter ignored dirs.
    let prune_ignored =
        !with_hash && include_spec.is_none() && !specs.iter().any(|(_, spec)| spec.has_negation());
    let pruned = |dir: &Path| prune_ignored && is_ignored_dir(dir, &specs);
    for path in walk_repo_files(repo_path, include_spec.is_none(), &pruned) {
        let Some(suffix) = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
        else {
            continue;
        };
        if extension_language(&suffix).is_none() {
            continue; // not a source file at all; neither indexed nor skipped
        }
        let (should_index, reason) = classify_file(
            &path,
            repo_path,
            &specs,
            exclude_spec.as_ref(),
            include_spec.as_ref(),
        );
        let rel = path
            .strip_prefix(repo_path)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        if should_index {
            let language = resolve_file_language(&suffix, &path);
            if !cairn_parse::registry::is_language_available(&language) {
                skips.push(SkipInfo {
                    repo: repo_id.to_string(),
                    path: path.to_string_lossy().into_owned(),
                    rel_path: rel,
                    reason: REASON_PARSER_UNAVAILABLE.to_string(),
                    size_bytes: None,
                });
                continue;
            }
            // classify_file stat'd the file moments earlier; a read failure
            // in between is the same transient class, not a failed build.
            let hash = if with_hash {
                match file_sha256(&path) {
                    Ok(hash) => hash,
                    Err(_) => {
                        skips.push(SkipInfo {
                            repo: repo_id.to_string(),
                            path: path.to_string_lossy().into_owned(),
                            rel_path: rel,
                            reason: REASON_STAT_ERROR.to_string(),
                            size_bytes: None,
                        });
                        continue;
                    }
                }
            } else {
                String::new()
            };
            files.push(FileInfo {
                repo: repo_id.to_string(),
                repo_path: repo_path.to_string_lossy().into_owned(),
                path: path.to_string_lossy().into_owned(),
                rel_path: rel,
                language,
                hash,
            });
        } else {
            let size_bytes = std::fs::metadata(&path).ok().map(|m| m.len() as i64);
            skips.push(SkipInfo {
                repo: repo_id.to_string(),
                path: path.to_string_lossy().into_owned(),
                rel_path: rel,
                reason,
                size_bytes,
            });
        }
    }
    Ok((files, skips))
}

/// Lowercase hex SHA-256 of a file's bytes.
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex(&hasher.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// All source files selected across the workspace (or one filtered repo).
pub fn scan_workspace(
    workspace: &str,
    repo_filter: Option<&str>,
) -> Result<(Vec<FileInfo>, Vec<SkipInfo>), String> {
    let mut all_files = Vec::new();
    let mut all_skips = Vec::new();
    if let Some(repo_filter) = repo_filter {
        let repo_path = resolve_repo_path(workspace, repo_filter)?;
        if repo_path.join(".git").exists() {
            let repo_id = discover_repo_records(workspace)?
                .into_iter()
                .find(|r| r.path == repo_path)
                .map(|r| r.repo_id)
                .unwrap_or_else(|| dir_repo_id(&repo_path));
            let (files, skips) = iter_files_and_skips(&repo_id, &repo_path)?;
            all_files.extend(files);
            all_skips.extend(skips);
        }
    } else {
        for record in discover_repo_records(workspace)? {
            let (files, skips) = iter_files_and_skips(&record.repo_id, &record.path)?;
            all_files.extend(files);
            all_skips.extend(skips);
        }
    }
    Ok((all_files, all_skips))
}

/// Refuse a repository filter that is not the id of a repository under `workspace`.
pub fn check_repo_known(workspace: &str, repo: &str) -> Result<(), String> {
    let records = discover_repo_records(workspace)?;
    if records.iter().any(|record| record.repo_id == repo) {
        return Ok(());
    }
    let known: Vec<&str> = records.iter().map(|r| r.repo_id.as_str()).collect();
    let known = if known.is_empty() {
        "none".to_string()
    } else {
        known.join(", ")
    };
    Err(format!(
        "repository '{repo}' was not discovered under {workspace}; \
         known repositories: {known}"
    ))
}

/// Map a repository name to its workspace path.
pub fn resolve_repo_path(workspace: &str, repo_name: &str) -> Result<PathBuf, String> {
    for record in discover_repo_records(workspace)? {
        if record.repo_id == repo_name {
            return Ok(record.path);
        }
    }
    let ws = Path::new(workspace);
    if is_single_repo_workspace(workspace) {
        // A relative build filed a nested repository under `/<path>`.
        return Ok(match repo_name.strip_prefix('/') {
            Some(relative) if ws.join(relative).join(".git").exists() => ws.join(relative),
            _ => ws.to_path_buf(),
        });
    }
    Ok(ws.join(repo_name))
}

/// Resolve a stored graph path to an absolute disk path.
pub fn resolve_file_path(workspace: &str, repo_id: &str, stored_path: &str) -> PathBuf {
    let stored = Path::new(stored_path);
    if stored.is_absolute() {
        return stored.to_path_buf();
    }
    resolve_repo_path(workspace, repo_id)
        .unwrap_or_else(|_| PathBuf::from(workspace))
        .join(stored)
}

/// The stable repository id carried by a discovered repo path (dir-name fallback).
pub fn repository_id_for_path(workspace: &str, repo_path: &Path) -> String {
    discover_repo_records(workspace)
        .ok()
        .unwrap_or_default()
        .into_iter()
        .find(|r| r.path == repo_path)
        .map(|r| r.repo_id)
        .unwrap_or_else(|| dir_repo_id(repo_path))
}

/// Symlink-resolving path normalization that tolerates nonexistent leaves
/// (non-strict `Path.resolve()`), so deletion events keep resolving.
pub fn resolve_lenient(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if cur.symlink_metadata().is_ok() {
            break;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) if parent != cur => {
                tail.push(name.to_os_string());
                cur = parent.to_path_buf();
            }
            _ => break,
        }
    }
    let base = cairn_store::paths::strip_verbatim(std::fs::canonicalize(&cur).unwrap_or(cur));
    tail.into_iter()
        .rev()
        .fold(base, |acc, part| acc.join(part))
}

/// Longest owning repository name for an absolute path under the workspace.
pub fn infer_repo_for_path(workspace: &str, abs_path: &Path) -> Option<String> {
    let resolved = resolve_lenient(abs_path);
    let records = discover_repo_records(workspace).ok()?;
    let mut best: Option<(usize, String)> = None;
    for record in records {
        let root = cairn_store::paths::strip_verbatim(std::fs::canonicalize(&record.path).ok()?);
        if resolved != root
            && resolved.starts_with(&root)
            && best
                .as_ref()
                .is_none_or(|(depth, _)| root.components().count() > *depth)
        {
            best = Some((root.components().count(), record.repo_id));
        }
    }
    best.map(|(_, repo)| repo)
}

/// Whether the workspace root itself is the repository.
pub fn is_single_repo_workspace(workspace: &str) -> bool {
    let root = Path::new(workspace);
    if !root.is_dir() || !root.join(".git").exists() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let child = entry.path();
        // A .git file marks a submodule of the root, not a separate repo.
        if child.is_dir() && child.join(".git").is_dir() {
            return false;
        }
    }
    true
}

/// Dominant language for a repo (by file count; first-seen wins ties).
pub fn infer_repo_language(files: &[FileInfo]) -> Option<String> {
    let mut order: Vec<String> = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for f in files {
        if !counts.contains_key(&f.language) {
            order.push(f.language.clone());
        }
        *counts.entry(f.language.clone()).or_insert(0) += 1;
    }
    // First maximum in iteration (first-seen) order wins.
    let mut best: Option<(String, usize)> = None;
    for lang in order {
        let count = counts[&lang];
        if best.as_ref().is_none_or(|(_, c)| count > *c) {
            best = Some((lang, count));
        }
    }
    best.map(|(lang, _)| lang)
}

/// `os.path.normpath` shape: collapse `.`, `..`, and duplicate separators.
pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                let popped = match out.last() {
                    Some(Component::Normal(_)) | Some(Component::CurDir) => {
                        out.pop();
                        true
                    }
                    _ => false,
                };
                if !popped {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out.iter().collect()
}

/// The id a build from a relative workspace files `repo` under in a single-repo
/// workspace: empty for the root repository, `/`-prefixed for one nested under it.
pub(crate) fn legacy_repo_id(workspace: &str, repo: &str) -> Option<String> {
    if !is_single_repo_workspace(workspace) {
        return None;
    }
    let root = dir_repo_id(Path::new(workspace));
    if root.is_empty() {
        return None;
    }
    match repo.strip_prefix(&root)? {
        "" => Some(String::new()),
        nested if nested.starts_with('/') => Some(nested.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_absolute_spellings_name_a_repository_identically() {
        let cwd = std::env::current_dir().expect("cwd");
        let name = cwd.file_name().and_then(|n| n.to_str()).expect("cwd name");
        for spelling in [
            PathBuf::from("."),
            cwd.clone(),
            cwd.join("."),
            cwd.join("src").join(".."),
            cwd.join("missing").join(".."),
        ] {
            assert_eq!(dir_repo_id(&spelling), name, "{}", spelling.display());
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_workspace_reached_through_a_symlink_is_named_after_its_target() {
        let cwd = std::env::current_dir().expect("cwd");
        let name = cwd.file_name().and_then(|n| n.to_str()).expect("cwd name");
        let link = std::env::temp_dir().join(format!("cairn-scanner-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&cwd, &link).expect("symlink");

        assert_eq!(dir_repo_id(&link), name);

        let _ = std::fs::remove_file(&link);
    }

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "cairn-scanner-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("scratch dir");
        root
    }

    #[test]
    fn ignored_and_skip_dirs_are_not_walked_for_specs_or_probes_but_still_reported_as_skips() {
        let root = scratch_dir("prune");
        for dir in ["src", ".cache/deep", "target/debug", "vendor/pkg"] {
            std::fs::create_dir_all(root.join(dir)).expect("fixture");
        }
        std::fs::write(root.join(".gitignore"), ".cache/\n").expect("root spec");
        std::fs::write(root.join(".cache/deep/.gitignore"), "*.gen\n").expect("buried spec");
        std::fs::write(root.join("target/debug/.gitignore"), "*\n").expect("skip-dir spec");
        for file in ["src/app.py", ".cache/deep/hidden.py", "target/debug/out.py"] {
            std::fs::write(root.join(file), "def f():\n    pass\n").expect("source");
        }

        let specs = load_gitignores(&root);
        assert_eq!(specs.len(), 1, "only the root spec is reachable");

        let (probed, _) = iter_files_walk("repo", &root).expect("probe walk");
        let probed: Vec<&str> = probed.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(probed, ["src/app.py"]);

        let (_, skips) = iter_files_and_skips("repo", &root).expect("build walk");
        assert!(
            skips
                .iter()
                .any(|s| s.rel_path == ".cache/deep/hidden.py" && s.reason == REASON_GITIGNORED),
            "a build still reports ignored files as skips: {skips:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_nested_gitignore_re_includes_what_its_parent_ignores() {
        let root = scratch_dir("gitignore");
        std::fs::create_dir_all(root.join("src")).expect("fixture");
        std::fs::write(root.join(".gitignore"), "*.gen.ts\n").expect("root spec");
        std::fs::write(root.join("src").join(".gitignore"), "!api.gen.ts\n").expect("nested spec");
        let specs = load_gitignores(&root);

        assert!(
            !is_gitignored(&root.join("src").join("api.gen.ts"), &specs),
            "the nested spec re-includes the file"
        );
        assert!(is_gitignored(
            &root.join("src").join("other.gen.ts"),
            &specs
        ));
        assert!(is_gitignored(&root.join("top.gen.ts"), &specs));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The scan's eligibility rules, applied one file at a time.
    #[test]
    fn classifier_decides_like_the_scan() {
        let root = scratch_dir("classify");
        for dir in ["keep", "ex", "build", "lib/gen", "lib/src"] {
            std::fs::create_dir_all(root.join(dir)).expect("fixture dir");
        }
        std::fs::write(
            root.join("cairn.json"),
            r#"{"exclude": ["ex/", "lib/src/"], "include": ["ex/keep.py", "build/kept.py"]}"#,
        )
        .expect("config");
        std::fs::write(
            root.join("lib").join("cairn.json"),
            r#"{"exclude": ["gen/"]}"#,
        )
        .expect("nested config");
        std::fs::write(root.join("lib").join(".gitignore"), "*.skip.py\n").expect("nested spec");
        for rel in [
            "keep/y.py",
            "ex/x.py",
            "ex/keep.py",
            "build/z.py",
            "build/kept.py",
            "lib/gen/g.py",
            "lib/src/s.py",
            "lib/x.skip.py",
        ] {
            write_fixture(&root.join(rel), "def f():\n    return 1\n");
        }
        std::fs::write(root.join("big.py"), "#".repeat(MAX_FILE_SIZE as usize + 1))
            .expect("oversized");
        std::fs::write(root.join("app.min.js"), "x").expect("minified");

        let mut classifier = FileClassifier::default();
        let decide = |classifier: &mut FileClassifier, root: &Path, rel: &str| {
            classifier
                .decide(&root.join(rel), root)
                .expect("config loads")
        };
        let kept = || Some((true, String::new()));
        for (rel, expected) in [
            ("keep/y.py", kept()),
            // `include` overrides the exclude and the skip dir.
            ("ex/keep.py", kept()),
            ("build/kept.py", kept()),
            ("ex/x.py", Some((false, REASON_CONFIG_EXCLUDE.to_string()))),
            ("build/z.py", Some((false, REASON_DEFAULT_SKIP.to_string()))),
            ("big.py", Some((false, REASON_SIZE_CAP.to_string()))),
            ("app.min.js", Some((false, REASON_MINIFIED.to_string()))),
        ] {
            assert_eq!(decide(&mut classifier, &root, rel), expected, "{rel}");
        }
        // A nested repository is classified by its own config and gitignore.
        let nested = root.join("lib");
        assert_eq!(
            decide(&mut classifier, &nested, "gen/g.py"),
            Some((false, REASON_CONFIG_EXCLUDE.to_string()))
        );
        assert_eq!(
            decide(&mut classifier, &nested, "x.skip.py"),
            Some((false, REASON_GITIGNORED.to_string()))
        );
        assert_eq!(decide(&mut classifier, &nested, "src/s.py"), kept());
        assert_eq!(
            decide(&mut classifier, &root, "lib/src/s.py"),
            Some((false, REASON_CONFIG_EXCLUDE.to_string())),
            "the owning repository's config decides"
        );
        let outside = root
            .parent()
            .expect("parent")
            .join(format!(
                "{}-outside",
                root.file_name().and_then(|n| n.to_str()).expect("name")
            ))
            .join("a.py");
        assert_eq!(
            classifier.decide(&outside, &root).expect("config loads"),
            None,
            "a path outside the repository carries no decision"
        );

        std::fs::write(root.join("cairn.json"), "{").expect("malformed config");
        assert!(
            FileClassifier::default()
                .decide(&root.join("keep").join("y.py"), &root)
                .is_err(),
            "a malformed cairn.json is an error, never an index decision"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_fixture(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("fixture dir");
        }
        std::fs::write(path, contents).expect("fixture");
    }
}
