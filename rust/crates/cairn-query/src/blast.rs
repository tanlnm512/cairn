//! Diff-seeded reverse dependency radius.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use regex::Regex;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::graph::{self, TaintPath, TaintRegistryTables, intersect_seeds_registry};

// Fails hung git, not large diffs.
const GIT_TIMEOUT_S: u64 = 120;

/// Flowchart statement keywords: an id that spells one gets the `n_` prefix.
const MERMAID_KEYWORDS: &[&str] = &[
    "end",
    "style",
    "class",
    "classDef",
    "click",
    "subgraph",
    "graph",
    "flowchart",
    "direction",
    "default",
    "linkStyle",
];

#[derive(Clone, Debug)]
pub struct ParsedHunk {
    pub start: i64,
    pub end: i64,
    pub count: i64,
    pub header: String,
    old_start: i64,
    old_end: i64,
    old_count: i64,
}

impl ParsedHunk {
    fn is_pure_deletion(&self) -> bool {
        self.count == 0 && self.old_count > 0
    }
}

#[derive(Clone, Debug)]
pub struct ChangedFile {
    pub repo: String,
    pub path: Option<String>,
    pub old_path: Option<String>,
    pub deleted: bool,
    pub renamed: bool,
    pub hunks: Vec<ParsedHunk>,
    /// `path` falling back to `old_path`; never None for a kept entry.
    pub effective_path: String,
}

#[derive(Clone, Debug)]
pub struct SeedHunk {
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Debug)]
pub struct BlastSeed {
    pub id: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub kind: String,
    pub file_path: String,
    pub repo: String,
    pub line_start: i64,
    pub line_end: i64,
    pub hunks: Vec<SeedHunk>,
}

#[derive(Clone, Debug, Default)]
pub struct RadiusRow {
    pub symbol: String,
    pub file: String,
    pub repo: String,
    pub depth: i64,
    pub symbol_id: Option<String>,
    pub depends_on: Vec<String>,
    pub depends_on_ids: Vec<String>,
    pub resolution: String,
}

#[derive(Clone, Debug)]
pub struct BlastCycle {
    pub symbol: String,
    pub depth: i64,
}

pub struct BlastArea {
    pub name: String,
    pub seeds: Vec<BlastSeed>,
    pub radius: Vec<RadiusRow>,
}

pub struct BlastResult {
    pub basis_kind: String,
    pub basis_base: String,
    pub basis_merge_base: Option<String>,
    pub changed_files: Vec<ChangedFile>,
    pub seeds: Vec<BlastSeed>,
    pub areas: Vec<BlastArea>,
    pub radius: Vec<RadiusRow>,
    pub cycles: Vec<BlastCycle>,
    pub unindexed_files: Vec<String>,
    pub deleted_files: Vec<String>,
    pub truncated: bool,
    pub stale_graph: String,
    pub taint_paths: Vec<TaintPath>,
}

impl BlastResult {
    /// The `--format json` payload (`json.dumps(..., sort_keys=True)` shape).
    pub fn to_json(&self) -> Value {
        fn seed_json(s: &BlastSeed) -> Value {
            json!({
                "id": s.id,
                "name": s.name,
                "qualified_name": s.qualified_name,
                "kind": s.kind,
                "file_path": s.file_path,
                "repo": s.repo,
                "line_start": s.line_start,
                "line_end": s.line_end,
                "hunks": s.hunks.iter()
                    .map(|h| json!({"start": h.start, "end": h.end}))
                    .collect::<Vec<_>>(),
            })
        }
        fn radius_json(r: &RadiusRow) -> Value {
            json!({
                "symbol": r.symbol,
                "file": r.file,
                "repo": r.repo,
                "depth": r.depth,
                "symbol_id": r.symbol_id,
                "depends_on": r.depends_on,
                "depends_on_ids": r.depends_on_ids,
                "resolution": r.resolution,
            })
        }
        let mut basis = json!({"kind": self.basis_kind, "base": self.basis_base});
        if let Some(merge_base) = &self.basis_merge_base {
            basis["merge_base"] = json!(merge_base);
        }
        let mut cycles = serde_json::Map::new();
        for cycle in &self.cycles {
            cycles.insert(
                cycle.symbol.clone(),
                json!({"symbol": cycle.symbol, "depth": cycle.depth}),
            );
        }
        json!({
            "basis": basis,
            "changed_files": self.changed_files.iter().map(changed_file_json).collect::<Vec<_>>(),
            "seeds": self.seeds.iter().map(seed_json).collect::<Vec<_>>(),
            "areas": self.areas.iter().map(|a| json!({
                "name": a.name,
                "seeds": a.seeds.iter().map(seed_json).collect::<Vec<_>>(),
                "radius": a.radius.iter().map(radius_json).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "radius": self.radius.iter().map(radius_json).collect::<Vec<_>>(),
            "cycles": Value::Object(cycles),
            "unindexed_files": self.unindexed_files,
            "deleted_files": self.deleted_files,
            "truncated": self.truncated,
            "stale_graph": self.stale_graph,
            "taint_paths": self.taint_paths.iter().map(|p| json!({
                "hops": p.hops.iter()
                    .map(|h| json!({"file": h.file, "symbol": h.symbol, "resolution": h.resolution}))
                    .collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
}

fn run_git(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut child = Command::new("git")
        .arg("-c")
        .arg("core.quotePath=false")
        .args(args)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    // Drain both pipes from reader threads as raw bytes so non-UTF-8 content
    // neither truncates the stream nor blocks the child on a full pipe.
    fn drain<R: std::io::Read + Send + 'static>(
        pipe: Option<R>,
    ) -> std::thread::JoinHandle<Result<Vec<u8>, String>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut src) = pipe {
                src.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            }
            Ok(buf)
        })
    }
    let out_handle = drain(child.stdout.take());
    let err_handle = drain(child.stderr.take());
    let deadline = Instant::now() + Duration::from_secs(GIT_TIMEOUT_S);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = out_handle
                    .join()
                    .map_err(|_| "git stdout reader thread panicked".to_string())??;
                let stderr = err_handle
                    .join()
                    .map_err(|_| "git stderr reader thread panicked".to_string())??;
                return Ok(std::process::Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("git {} timed out", args.first().unwrap_or(&"")));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("git {args:?}: {e}")),
        }
    }
}

fn git_stdout(repo: &Path, args: &[&str], check: bool) -> Result<String, String> {
    let output = run_git(repo, args)?;
    if check && !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "git command failed".to_string()
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_bytes(repo: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, String> {
    let output = run_git(repo, args)?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(output.stdout))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Decode git's C-style quoted path; octal escapes decode as UTF-8 bytes.
fn unquote_git_path(value: &str) -> String {
    if value.len() < 2 || !value.starts_with('"') || !value.ends_with('"') {
        return value.to_string();
    }
    let body = &value[1..value.len() - 1];
    let escape_re = Regex::new(r"\\(?:(?P<octal>[0-7]{3})|(?P<char>.))").unwrap();
    let mut raw: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    for mat in escape_re.captures_iter(body) {
        let whole = mat.get(0).expect("group 0");
        raw.extend_from_slice(&body.as_bytes()[pos..whole.start()]);
        if let Some(octal) = mat.name("octal") {
            raw.push(u8::from_str_radix(octal.as_str(), 8).unwrap_or(0));
        } else if let Some(ch) = mat.name("char").and_then(|m| m.as_str().chars().next()) {
            let decoded = match ch {
                'n' => "\n".to_string(),
                't' => "\t".to_string(),
                'r' => "\r".to_string(),
                'a' => "\u{7}".to_string(),
                'b' => "\u{8}".to_string(),
                'f' => "\u{c}".to_string(),
                'v' => "\u{b}".to_string(),
                other => other.to_string(),
            };
            raw.extend_from_slice(decoded.as_bytes());
        }
        pos = whole.end();
    }
    raw.extend_from_slice(&body.as_bytes()[pos..]);
    String::from_utf8_lossy(&raw).into_owned()
}

fn diff_path(value: &str) -> Option<String> {
    if value == "/dev/null" {
        return None;
    }
    let value = unquote_git_path(value);
    let value = value
        .strip_prefix("a/")
        .or_else(|| value.strip_prefix("b/"))
        .unwrap_or(&value);
    Some(value.to_string())
}

fn parse_diff(text: &str) -> Vec<(Option<String>, Option<String>, Vec<ParsedHunk>)> {
    let hunk_re =
        Regex::new(r"^@@ -(?P<o1>\d+)(?:,(?P<o2>\d+))? \+(?P<g1>\d+)(?:,(?P<g2>\d+))? @@").unwrap();
    let mut files: Vec<(Option<String>, Option<String>, Vec<ParsedHunk>)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut in_hunk = false;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            files.push((None, None, Vec::new()));
            current = files.len().checked_sub(1);
            in_hunk = false;
        } else if current.is_none()
            || (in_hunk
                && matches!(
                    line.as_bytes().first(),
                    Some(b' ') | Some(b'+') | Some(b'-') | Some(b'\\')
                ))
        {
            continue;
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if let Some(idx) = current {
                files[idx].0 = diff_path(rest);
            }
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            if let Some(idx) = current {
                files[idx].1 = diff_path(rest);
            }
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            if let Some(idx) = current {
                files[idx].0 = diff_path(&format!("b/{}", unquote_git_path(rest)));
            }
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            if let Some(idx) = current {
                files[idx].1 = diff_path(&format!("b/{}", unquote_git_path(rest)));
            }
        } else if let Some(idx) = current
            && line.starts_with("@@ ")
            && let Some(captures) = hunk_re.captures(line)
        {
            let old_start: i64 = captures["o1"].parse().unwrap_or(1);
            let old_count: i64 = captures
                .name("o2")
                .and_then(|m| m.as_str().parse().ok())
                .unwrap_or(1);
            let start: i64 = captures["g1"].parse().unwrap_or(1);
            let count: i64 = captures
                .name("g2")
                .and_then(|m| m.as_str().parse().ok())
                .unwrap_or(1);
            files[idx].2.push(ParsedHunk {
                start,
                end: start + (count - 1).max(0),
                count,
                header: line.to_string(),
                old_start,
                old_end: old_start + (old_count - 1).max(0),
                old_count,
            });
            in_hunk = true;
        }
    }
    files
}

fn repo_path(workspace: &Path, stored_path: &str) -> PathBuf {
    let path = Path::new(stored_path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    }
}

fn resolve_base(repo: &Path, base: &str) -> Result<String, String> {
    let verify = run_git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    if !verify.status.success() {
        return Err(format!(
            "Unknown base ref '{base}'. Fetch the ref and full history \
             (git fetch <remote> <ref>; in CI avoid shallow clones or use fetch-depth: 0)."
        ));
    }
    let merge_base = git_stdout(repo, &["merge-base", base, "HEAD"], false)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if merge_base.is_empty() {
        return Err(format!(
            "Base ref '{base}' has no common ancestor with HEAD."
        ));
    }
    Ok(merge_base)
}

fn changed_entry(
    repo_id: &str,
    parsed: &(Option<String>, Option<String>, Vec<ParsedHunk>),
) -> Option<ChangedFile> {
    // parse_diff fills .0 from `--- `/`rename from` (old) and .1 from
    // `+++ `/`rename to` (new).
    let (old_path, path, hunks) = parsed;
    let effective_path = path.clone().or_else(|| old_path.clone())?;
    Some(ChangedFile {
        repo: repo_id.to_string(),
        path: path.clone(),
        old_path: old_path.clone(),
        deleted: path.is_none(),
        renamed: old_path.is_some() && path.is_some() && old_path != path,
        hunks: hunks.clone(),
        effective_path,
    })
}

struct DiffBasis {
    basis_kind: String,
    basis_base: String,
    basis_merge_base: Option<String>,
    changed: Vec<ChangedFile>,
    repo_dirs: HashMap<String, PathBuf>,
    repo_merge_bases: HashMap<String, String>,
}

fn changed_files(
    conn: &Connection,
    workspace: &Path,
    base: Option<&str>,
) -> Result<DiffBasis, String> {
    let mut repos: Vec<(String, String)> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, path FROM repos ORDER BY path, id")
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        for row in mapped {
            repos.push(row.map_err(|e| e.to_string())?);
        }
    }
    let basis_kind = if base.is_none() {
        "worktree"
    } else {
        "merge-base"
    }
    .to_string();
    let basis_base = base.unwrap_or("HEAD").to_string();
    let mut merge_base: Option<String> = None;
    let mut changed: Vec<ChangedFile> = Vec::new();
    let mut repo_dirs: HashMap<String, PathBuf> = HashMap::new();
    let mut repo_merge_bases: HashMap<String, String> = HashMap::new();
    let mut validated = 0usize;
    for (repo_id, stored) in &repos {
        let repo_dir = repo_path(workspace, stored);
        if !repo_dir.join(".git").exists() {
            continue;
        }
        validated += 1;
        repo_dirs.insert(repo_id.clone(), repo_dir.clone());
        let args: Vec<String> = match base {
            None => vec!["diff".into(), "--unified=0".into(), "HEAD".into()],
            Some(base) => {
                let left = resolve_base(&repo_dir, base)?;
                merge_base = Some(left.clone());
                repo_merge_bases.insert(repo_id.clone(), left.clone());
                vec!["diff".into(), "--unified=0".into(), format!("{left}..HEAD")]
            }
        };
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let diff = git_stdout(&repo_dir, &arg_refs, true)?;
        for parsed in parse_diff(&diff) {
            if let Some(entry) = changed_entry(repo_id, &parsed) {
                changed.push(entry);
            }
        }
    }
    if validated == 0 {
        return Err(match base {
            Some(base) => format!(
                "Base ref '{base}' could not be validated: no registered \
                 repository with a .git directory exists under the workspace; run from the \
                 workspace root or re-index with 'cairn update'."
            ),
            None => "No registered repository with a .git directory exists under \
                     the workspace; run from the workspace root or re-index with \
                     'cairn update'."
                .to_string(),
        });
    }
    Ok(DiffBasis {
        basis_kind,
        basis_base,
        basis_merge_base: merge_base,
        changed,
        repo_dirs,
        repo_merge_bases,
    })
}

fn worktree_diffs_for_repos(
    repo_dirs: &HashMap<String, PathBuf>,
    repo_ids: &BTreeSet<String>,
) -> Result<HashMap<(String, String), ChangedFile>, String> {
    let mut out: HashMap<(String, String), ChangedFile> = HashMap::new();
    for repo_id in repo_ids {
        let Some(repo_dir) = repo_dirs.get(repo_id) else {
            continue;
        };
        let diff = git_stdout(repo_dir, &["diff", "--unified=0", "HEAD"], true)?;
        for parsed in parse_diff(&diff) {
            if let Some(entry) = changed_entry(repo_id, &parsed) {
                let head_path = entry
                    .old_path
                    .clone()
                    .unwrap_or_else(|| entry.effective_path.clone());
                out.insert((repo_id.clone(), head_path), entry);
            }
        }
    }
    Ok(out)
}

fn file_hash_in_db(conn: &Connection, repo: &str, path: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT hash FROM files WHERE repo_id = ?1 AND path = ?2",
        rusqlite::params![repo, path],
        |r| r.get::<_, Option<String>>(0),
    )
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(other),
    })
    .map_err(|e| e.to_string())
}

/// Return true when SQLite's stored `files.hash` matches `rev:path` in git.
fn db_matches_git_blob(
    conn: &Connection,
    repo_dir: &Path,
    repo: &str,
    rev: &str,
    path: &str,
) -> Result<bool, String> {
    let Some(blob_bytes) = git_bytes(repo_dir, &["show", &format!("{rev}:{path}")])? else {
        return Ok(false);
    };
    let blob_hash = sha256_hex(&blob_bytes);
    Ok(file_hash_in_db(conn, repo, path)?.as_deref() == Some(blob_hash.as_str()))
}

/// Project a 1-based inclusive HEAD line range through `git diff -U0 HEAD` hunks.
/// Returns `None` when every line in `[start, end]` was deleted in the working tree.
fn project_head_range(start: i64, end: i64, wt_hunks: &[ParsedHunk]) -> Option<(i64, i64)> {
    if start > end {
        return None;
    }
    let mut mapped_min: Option<i64> = None;
    let mut mapped_max: Option<i64> = None;
    let mut record = |lo: i64, hi: i64| {
        mapped_min = Some(mapped_min.map_or(lo, |m| m.min(lo)));
        mapped_max = Some(mapped_max.map_or(hi, |m| m.max(hi)));
    };

    for h in wt_hunks {
        if h.old_count > 0 && h.count > 0 && h.old_end >= start && h.old_start <= end {
            record(h.start, h.end);
        }
    }

    let mut first_cand = start;
    for h in wt_hunks {
        if h.old_count == 0 || h.old_end < first_cand {
            continue;
        }
        if h.old_start > first_cand {
            break;
        }
        first_cand = h.old_end + 1;
    }
    if first_cand <= end {
        let mut last_cand = end;
        for h in wt_hunks.iter().rev() {
            if h.old_count == 0 || h.old_start > last_cand {
                continue;
            }
            if h.old_end < last_cand {
                break;
            }
            last_cand = h.old_start - 1;
        }
        if last_cand >= first_cand {
            let map_line = |line: i64| -> i64 {
                let mut delta: i64 = 0;
                for h in wt_hunks {
                    if h.old_count == 0 {
                        if h.old_start < line {
                            delta += h.count;
                        }
                    } else if h.old_end < line {
                        delta += h.count - h.old_count;
                    } else if h.old_start > line {
                        break;
                    }
                }
                line + delta
            };
            record(map_line(first_cand), map_line(last_cand));
        }
    }

    match (mapped_min, mapped_max) {
        (Some(lo), Some(hi)) if lo <= hi => Some((lo, hi)),
        _ => None,
    }
}

struct HunkQuery {
    query_start: i64,
    query_end: i64,
    report_start: i64,
    report_end: i64,
}

struct SeedFileSpec {
    repo: String,
    lookup_path: String,
    report_path: String,
    whole_file: bool,
    hunks: Vec<HunkQuery>,
}

struct SeedSelection {
    seeds: Vec<BlastSeed>,
    unindexed: Vec<String>,
    indexed: HashSet<String>,
}

fn seed_record(row: &rusqlite::Row<'_>, repo: &str, report_path: &str) -> BlastSeed {
    BlastSeed {
        id: row.get("id").unwrap_or_default(),
        name: row.get("name").unwrap_or_default(),
        qualified_name: row.get("qualified_name").unwrap_or(None),
        kind: row.get("kind").unwrap_or_default(),
        file_path: report_path.to_string(),
        repo: repo.to_string(),
        line_start: row.get("line_start").unwrap_or_default(),
        line_end: row.get("line_end").unwrap_or_default(),
        hunks: Vec::new(),
    }
}

/// Keep every overlapping candidate that does not strictly enclose another.
fn innermost_candidates(candidates: Vec<BlastSeed>) -> Vec<BlastSeed> {
    let mut keep: Vec<BlastSeed> = candidates
        .iter()
        .filter(|outer| {
            let outer_span = outer.line_end - outer.line_start;
            !candidates.iter().any(|inner| {
                inner.id != outer.id
                    && outer.line_start <= inner.line_start
                    && outer.line_end >= inner.line_end
                    && outer_span > (inner.line_end - inner.line_start)
            })
        })
        .cloned()
        .collect();
    keep.sort_by(|a, b| {
        a.line_start
            .cmp(&b.line_start)
            .then_with(|| (a.line_end - a.line_start).cmp(&(b.line_end - b.line_start)))
            .then_with(|| a.name.cmp(&b.name))
    });
    keep
}

fn seed_symbols(conn: &Connection, specs: &[SeedFileSpec]) -> Result<SeedSelection, String> {
    let mut order: Vec<String> = Vec::new();
    let mut seeds: BTreeMap<String, BlastSeed> = BTreeMap::new();
    let mut unindexed: BTreeSet<String> = BTreeSet::new();
    let mut indexed: HashSet<String> = HashSet::new();
    let mut hunk_stmt = conn
        .prepare(
            "SELECT id, name, qualified_name, kind, line_start, line_end \
             FROM symbols WHERE file_id = ?1 AND kind != 'module' \
             AND line_start IS NOT NULL AND line_end IS NOT NULL \
             AND line_start <= ?2 AND line_end >= ?3",
        )
        .map_err(|e| e.to_string())?;
    for spec in specs {
        let rel = format!("{}:{}", spec.repo, spec.report_path);
        let file_row: Option<String> = conn
            .query_row(
                "SELECT id FROM files WHERE repo_id = ?1 AND path = ?2",
                rusqlite::params![spec.repo, spec.lookup_path],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
            .map_err(|e| e.to_string())?;
        let Some(file_id) = file_row else {
            unindexed.insert(rel);
            continue;
        };
        indexed.insert(rel);
        if spec.whole_file {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, qualified_name, kind, line_start, line_end \
                     FROM symbols WHERE file_id = ?1 AND kind != 'module' \
                     AND line_start IS NOT NULL AND line_end IS NOT NULL \
                     ORDER BY line_start, name",
                )
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map(rusqlite::params![file_id], |r| {
                    Ok((
                        seed_record(r, &spec.repo, &spec.report_path),
                        r.get::<_, i64>("line_start")?,
                        r.get::<_, i64>("line_end")?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in mapped {
                let (seed, line_start, line_end) = row.map_err(|e| e.to_string())?;
                let seed_id = seed.id.clone();
                if !seeds.contains_key(&seed_id) {
                    order.push(seed_id.clone());
                    seeds.insert(seed_id.clone(), seed);
                }
                seeds
                    .get_mut(&seed_id)
                    .expect("seed inserted above")
                    .hunks
                    .push(SeedHunk {
                        start: line_start,
                        end: line_end,
                    });
            }
            continue;
        }
        for hunk in &spec.hunks {
            let mapped = hunk_stmt
                .query_map(
                    rusqlite::params![file_id, hunk.query_end, hunk.query_start],
                    |r| Ok(seed_record(r, &spec.repo, &spec.report_path)),
                )
                .map_err(|e| e.to_string())?;
            let candidates: Vec<BlastSeed> = mapped
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?;
            if candidates.is_empty() {
                continue;
            }
            for selected in innermost_candidates(candidates) {
                let seed_hunk = SeedHunk {
                    start: hunk.report_start,
                    end: hunk.report_end,
                };
                match seeds.get_mut(&selected.id) {
                    Some(seed) => seed.hunks.push(seed_hunk),
                    None => {
                        order.push(selected.id.clone());
                        let mut seed = selected;
                        seed.hunks.push(seed_hunk);
                        seeds.insert(seed.id.clone(), seed);
                    }
                }
            }
        }
    }
    let mut ordered: Vec<BlastSeed> = order
        .into_iter()
        .map(|id| seeds.get(&id).expect("ordered ids exist").clone())
        .collect();
    ordered.sort_by(|a, b| {
        a.repo
            .cmp(&b.repo)
            .then_with(|| a.file_path.cmp(&b.file_path))
            .then_with(|| a.line_start.cmp(&b.line_start))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(SeedSelection {
        seeds: ordered,
        unindexed: unindexed.into_iter().collect(),
        indexed,
    })
}

type RadiusKey = (String, String, String);
type ReachingSeeds = HashMap<RadiusKey, Vec<(String, String)>>;

struct RadiusOutcome {
    radius: Vec<RadiusRow>,
    cycles: Vec<BlastCycle>,
    truncated: bool,
    reaching_seeds: ReachingSeeds,
}

fn radius(
    conn: &Connection,
    seeds: &[BlastSeed],
    fuzzy: bool,
    limit: usize,
) -> Result<RadiusOutcome, String> {
    let mut by_key: BTreeMap<RadiusKey, RadiusRow> = BTreeMap::new();
    let mut reaching_seeds: ReachingSeeds = HashMap::new();
    let mut cycles: BTreeMap<String, BlastCycle> = BTreeMap::new();
    let mut truncated = false;
    for seed in seeds {
        let result = graph::impact_analysis_seeded(conn, &seed.name, &seed.id, 10, limit, fuzzy)
            .map_err(|e| e.to_string())?;
        truncated = truncated || result.truncated;
        for (symbol, depth) in &result.cycles {
            cycles.entry(symbol.clone()).or_insert(BlastCycle {
                symbol: symbol.clone(),
                depth: *depth,
            });
        }
        for row in &result.impacted {
            let key = (row.symbol.clone(), row.file.clone(), row.repo.clone());
            let pair = (seed.id.clone(), seed.name.clone());
            match by_key.get(&key) {
                None => {
                    by_key.insert(
                        key.clone(),
                        RadiusRow {
                            symbol: row.symbol.clone(),
                            file: row.file.clone(),
                            repo: row.repo.clone(),
                            depth: row.depth,
                            ..Default::default()
                        },
                    );
                    reaching_seeds.insert(key, vec![pair]);
                }
                Some(previous) if row.depth < previous.depth => {
                    by_key.insert(
                        key.clone(),
                        RadiusRow {
                            symbol: row.symbol.clone(),
                            file: row.file.clone(),
                            repo: row.repo.clone(),
                            depth: row.depth,
                            ..Default::default()
                        },
                    );
                    reaching_seeds.insert(key, vec![pair]);
                }
                Some(previous) if row.depth == previous.depth => {
                    let entry = reaching_seeds.entry(key).or_default();
                    if !entry.contains(&pair) {
                        entry.push(pair);
                    }
                }
                _ => {}
            }
        }
    }
    let mut rows: Vec<RadiusRow> = by_key.into_values().collect();
    rows.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| a.repo.cmp(&b.repo))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    Ok(RadiusOutcome {
        radius: rows,
        cycles: cycles.into_values().collect(),
        truncated,
        reaching_seeds,
    })
}

struct AnnotateMatch {
    source_id: String,
    target_id: Option<String>,
    target: String,
    target_file: Option<String>,
    target_repo: Option<String>,
    resolution: String,
}

fn annotate_radius(
    conn: &Connection,
    seeds: &[BlastSeed],
    radius: &mut [RadiusRow],
    reaching_seeds: &ReachingSeeds,
    fuzzy: bool,
) -> Result<(), String> {
    if radius.is_empty() {
        return Ok(());
    }
    let seed_ids: HashSet<String> = seeds.iter().map(|s| s.id.clone()).collect();
    let seed_names: HashSet<String> = seeds.iter().map(|s| s.name.clone()).collect();
    let mut depth_buckets: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (idx, row) in radius.iter().enumerate() {
        depth_buckets.entry(row.depth).or_default().push(idx);
    }
    let mut earlier_names: HashSet<String> = HashSet::new();
    let mut earlier_keys: HashSet<(String, String, String)> = HashSet::new();
    let mut stmt = conn
        .prepare(
            "SELECT source.id AS source_id, e.target_id, \
             COALESCE(t.name, e.target_name) AS target, \
             target_file.path AS target_file, \
             target_file.repo_id AS target_repo, e.resolution \
             FROM edges e \
             JOIN symbols source ON e.source_id = source.id \
             JOIN files source_file ON source.file_id = source_file.id \
             LEFT JOIN symbols t ON e.target_id = t.id \
             LEFT JOIN files target_file ON t.file_id = target_file.id \
             WHERE source.name = ?1 AND source_file.path = ?2 \
             AND source_file.repo_id = ?3",
        )
        .map_err(|e| e.to_string())?;

    for (_depth, indices) in depth_buckets {
        for &idx in &indices {
            let row = &mut radius[idx];
            let mapped = stmt
                .query_map(rusqlite::params![row.symbol, row.file, row.repo], |r| {
                    Ok(AnnotateMatch {
                        source_id: r.get(0)?,
                        target_id: r.get(1)?,
                        target: r.get(2)?,
                        target_file: r.get(3)?,
                        target_repo: r.get(4)?,
                        resolution: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    })
                })
                .map_err(|e| e.to_string())?;
            let matches: Vec<AnnotateMatch> = mapped
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?;

            let identity_in = |m: &AnnotateMatch, set: &HashSet<(String, String, String)>| match (
                &m.target_file,
                &m.target_repo,
            ) {
                (Some(file), Some(repo)) => {
                    set.contains(&(m.target.clone(), file.clone(), repo.clone()))
                }
                _ => false,
            };
            let is_applicable = |m: &AnnotateMatch| match &m.target_id {
                None => seed_names.contains(&m.target) || earlier_names.contains(&m.target),
                Some(target_id) => seed_ids.contains(target_id) || identity_in(m, &earlier_keys),
            };
            let mut applicable: Vec<&AnnotateMatch> =
                matches.iter().filter(|m| is_applicable(m)).collect();
            row.symbol_id = matches.first().map(|m| m.source_id.clone());
            if !applicable.is_empty() {
                applicable.sort_by_key(|m| m.resolution != "exact");
                let mut depends_on: BTreeSet<String> = BTreeSet::new();
                for m in &applicable {
                    depends_on.insert(m.target.clone());
                }
                row.depends_on = depends_on.into_iter().collect();
                let mut depends_on_ids: BTreeSet<String> = BTreeSet::new();
                for m in &applicable {
                    if let Some(target_id) = &m.target_id
                        && (seed_ids.contains(target_id) || identity_in(m, &earlier_keys))
                    {
                        depends_on_ids.insert(target_id.clone());
                    }
                }
                row.depends_on_ids = depends_on_ids.into_iter().collect();
                row.resolution = if applicable[0].resolution.is_empty() {
                    "unresolved".to_string()
                } else {
                    applicable[0].resolution.clone()
                };
            } else if fuzzy {
                let name_collisions: BTreeSet<String> = matches
                    .iter()
                    .filter(|m| {
                        m.target_id.is_some()
                            && (seed_names.contains(&m.target) || earlier_names.contains(&m.target))
                    })
                    .map(|m| m.target.clone())
                    .collect();
                if !name_collisions.is_empty() {
                    row.depends_on = name_collisions.into_iter().collect();
                } else {
                    let key = (row.symbol.clone(), row.file.clone(), row.repo.clone());
                    let reached = reaching_seeds.get(&key);
                    row.depends_on = reached
                        .map(|pairs| {
                            pairs
                                .iter()
                                .map(|(_, name)| name.clone())
                                .collect::<BTreeSet<_>>()
                                .into_iter()
                                .collect()
                        })
                        .filter(|v: &Vec<String>| !v.is_empty())
                        .unwrap_or_else(|| {
                            seed_names
                                .iter()
                                .cloned()
                                .collect::<BTreeSet<_>>()
                                .into_iter()
                                .collect()
                        });
                }
                row.depends_on_ids = Vec::new();
                row.resolution = "ambiguous".to_string();
            } else {
                let key = (row.symbol.clone(), row.file.clone(), row.repo.clone());
                let reached = reaching_seeds.get(&key);
                row.depends_on = reached
                    .map(|pairs| {
                        pairs
                            .iter()
                            .map(|(_, name)| name.clone())
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect()
                    })
                    .filter(|v: &Vec<String>| !v.is_empty())
                    .unwrap_or_else(|| {
                        seed_names
                            .iter()
                            .cloned()
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect()
                    });
                row.depends_on_ids = reached
                    .map(|pairs| {
                        pairs
                            .iter()
                            .map(|(id, _)| id.clone())
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect()
                    })
                    .filter(|v: &Vec<String>| !v.is_empty())
                    .unwrap_or_else(|| {
                        seed_ids
                            .iter()
                            .cloned()
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect()
                    });
                row.resolution = "exact".to_string();
            }
        }
        for &idx in &indices {
            let row = &radius[idx];
            earlier_names.insert(row.symbol.clone());
            earlier_keys.insert((row.symbol.clone(), row.file.clone(), row.repo.clone()));
        }
    }
    Ok(())
}

fn areas(seeds: &[BlastSeed], radius: &[RadiusRow]) -> Vec<BlastArea> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    names.extend(seeds.iter().map(|s| s.repo.clone()));
    names.extend(radius.iter().map(|r| r.repo.clone()));
    names
        .into_iter()
        .map(|name| BlastArea {
            seeds: seeds.iter().filter(|s| s.repo == name).cloned().collect(),
            radius: radius.iter().filter(|r| r.repo == name).cloned().collect(),
            name,
        })
        .collect()
}

fn result_notes(result: &BlastResult) -> Vec<String> {
    let mut notes = Vec::new();
    if !result.stale_graph.is_empty() {
        notes.push(result.stale_graph.clone());
    }
    if result.truncated {
        notes.push("Truncated: results hit the radius cap; some dependents are missing.".into());
    }
    notes
}

fn mermaid_esc(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('|', "\\|")
        .replace('\n', " ")
}

fn mermaid_id(name: &str, used: &mut HashSet<String>) -> String {
    let raw: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .take(80)
        .collect();
    let base = if raw.is_empty() {
        "node".to_string()
    } else if MERMAID_KEYWORDS.contains(&raw.as_str()) {
        format!("n_{raw}")
    } else {
        raw
    };
    let mut candidate = base.clone();
    let mut suffix = 2;
    while used.contains(&candidate) {
        candidate = format!("{base}_{suffix}");
        suffix += 1;
    }
    used.insert(candidate.clone());
    candidate
}

fn render_text(result: &BlastResult) -> String {
    let mut lines = vec![
        "Blast radius".to_string(),
        format!("Basis: {} ({})", result.basis_kind, result.basis_base),
    ];
    for area in &result.areas {
        lines.push(String::new());
        lines.push(format!("Area: {}", area.name));
        lines.push("Changed symbols:".to_string());
        if area.seeds.is_empty() {
            lines.push("  (none)".to_string());
        } else {
            for seed in &area.seeds {
                lines.push(format!(
                    "  {} ({}:{}-{})",
                    seed.name, seed.file_path, seed.line_start, seed.line_end
                ));
            }
        }
        lines.push("Dependents:".to_string());
        if area.radius.is_empty() {
            lines.push("  No dependents".to_string());
        } else {
            for row in &area.radius {
                lines.push(format!(
                    "  {} (depth {}) {} [{}]",
                    row.symbol, row.depth, row.file, row.resolution
                ));
            }
        }
    }
    if result.areas.is_empty() {
        lines.push(String::new());
        lines.push("Dependents:".to_string());
        lines.push("  No dependents".to_string());
    }
    let notes = result_notes(result);
    if !notes.is_empty() {
        lines.push(String::new());
        lines.extend(notes);
    }
    format!("{}\n", lines.join("\n"))
}

fn render_markdown(result: &BlastResult) -> String {
    let mut lines = vec!["# Blast radius".to_string(), String::new()];
    for area in &result.areas {
        lines.push(format!("## Area: {}", area.name));
        lines.push(String::new());
        lines.push("### Changed symbols".to_string());
        if area.seeds.is_empty() {
            lines.push("- none".to_string());
        } else {
            for seed in &area.seeds {
                lines.push(format!("- `{}` (`{}`)", seed.name, seed.file_path));
            }
        }
        lines.push(String::new());
        lines.push("### Dependents".to_string());
        if area.radius.is_empty() {
            lines.push("- No dependents".to_string());
        } else {
            for row in &area.radius {
                lines.push(format!(
                    "- `{}` — depth {} (`{}`, {})",
                    row.symbol, row.depth, row.file, row.resolution
                ));
            }
        }
        lines.push(String::new());
    }
    if result.areas.is_empty() {
        lines.push("## Dependents".to_string());
        lines.push(String::new());
        lines.push("- No dependents".to_string());
        lines.push(String::new());
    }
    let notes = result_notes(result);
    if !notes.is_empty() {
        lines.push(String::new());
        for note in notes {
            lines.push(format!("_{note}_"));
        }
    }
    let joined = lines.join("\n");
    format!("{}\n", joined.trim_end())
}

fn render_mermaid(result: &BlastResult) -> String {
    let mut lines = vec!["flowchart TD".to_string()];
    for note in result_notes(result) {
        lines.push(format!("    %% {note}"));
    }
    if result.radius.is_empty() {
        lines.push("    %% No dependents".to_string());
        return format!("{}\n", lines.join("\n"));
    }
    struct NodeTable {
        ids: HashMap<String, String>,
        by_name: HashMap<String, Vec<String>>,
        by_symbol_id: HashMap<String, String>,
        used: HashSet<String>,
    }
    impl NodeTable {
        fn add(
            &mut self,
            key: &str,
            symbol: &str,
            label: &str,
            symbol_id: Option<&str>,
            lines: &mut Vec<String>,
        ) {
            let node_id = mermaid_id(symbol, &mut self.used);
            self.by_name
                .entry(symbol.to_string())
                .or_default()
                .push(node_id.clone());
            if let Some(symbol_id) = symbol_id {
                self.by_symbol_id
                    .insert(symbol_id.to_string(), node_id.clone());
            }
            self.ids.insert(key.to_string(), node_id);
            lines.push(format!("    {}[\"{}\"]", self.ids[key], mermaid_esc(label)));
        }
    }
    let mut nodes = NodeTable {
        ids: HashMap::new(),
        by_name: HashMap::new(),
        by_symbol_id: HashMap::new(),
        used: HashSet::new(),
    };

    let radius_key = |row: &RadiusRow| {
        row.symbol_id
            .clone()
            .unwrap_or_else(|| format!("radius:{}:{}:{}", row.repo, row.file, row.symbol))
    };
    for seed in &result.seeds {
        nodes.add(
            &format!("seed:{}", seed.id),
            &seed.name,
            &format!("{} ({})", seed.name, seed.file_path),
            Some(&seed.id),
            &mut lines,
        );
    }
    for row in &result.radius {
        let key = radius_key(row);
        if !nodes.ids.contains_key(&key) {
            nodes.add(
                &key,
                &row.symbol,
                &format!("{} ({})", row.symbol, row.file),
                row.symbol_id.as_deref(),
                &mut lines,
            );
        }
    }
    for row in &result.radius {
        let target_key = radius_key(row);
        let target = nodes.ids[&target_key].clone();
        let mut sources: BTreeSet<String> = BTreeSet::new();
        for symbol_id in &row.depends_on_ids {
            if let Some(source) = nodes.by_symbol_id.get(symbol_id) {
                sources.insert(source.clone());
            }
        }
        if sources.is_empty() {
            for dependency in &row.depends_on {
                if let Some(list) = nodes.by_name.get(dependency) {
                    sources.extend(list.iter().cloned());
                }
            }
        }
        for source in sources {
            lines.push(format!("    {source} --> {target}"));
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// Render a computed blast result without another graph traversal.
pub fn render_blast(result: &BlastResult, output_format: &str) -> Result<String, String> {
    match output_format {
        "text" => Ok(render_text(result)),
        "markdown" => Ok(render_markdown(result)),
        "mermaid" => Ok(render_mermaid(result)),
        other => Err(format!("unsupported blast format: {other}")),
    }
}

/// True when at least one seed symbol has an outgoing call edge to a taint source or sink.
fn any_seed_touches_taint_endpoint(
    conn: &Connection,
    registry: &TaintRegistryTables,
    seed_names: &HashSet<String>,
) -> Result<bool, String> {
    if seed_names.is_empty() {
        return Ok(false);
    }
    let endpoints: HashSet<&str> = registry
        .0
        .iter()
        .chain(registry.1.iter())
        .flat_map(|(_, names)| names.iter().map(String::as_str))
        .collect();
    if endpoints.is_empty() {
        return Ok(false);
    }
    let names: Vec<&str> = seed_names.iter().map(String::as_str).collect();
    for chunk in names.chunks(400) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT DISTINCT COALESCE(t.name, e.target_name) \
             FROM edges e \
             JOIN symbols s ON s.id = e.source_id \
             LEFT JOIN symbols t ON t.id = e.target_id \
             WHERE s.name IN ({ph}) AND e.kind IN ('call', 'calls')"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|n| n as &dyn rusqlite::ToSql).collect();
        let rows = stmt
            .query_map(refs.as_slice(), |r| r.get::<_, Option<String>>(0))
            .map_err(|e| e.to_string())?;
        for row in rows {
            if let Some(target) = row.map_err(|e| e.to_string())?
                && endpoints.contains(target.as_str())
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Merge pre-refresh and live seeds; returns merged seeds and any remapped pre-refresh ids.
fn merge_seeds(
    pre_seeds: Vec<BlastSeed>,
    live_seeds: Vec<BlastSeed>,
) -> (Vec<BlastSeed>, HashMap<String, String>) {
    let mut merged: Vec<BlastSeed> = live_seeds;
    let mut by_id: HashMap<String, usize> = merged
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();
    let mut by_identity: HashMap<(String, String, String, Option<String>, String), usize> = merged
        .iter()
        .enumerate()
        .map(|(i, s)| {
            (
                (
                    s.repo.clone(),
                    s.file_path.clone(),
                    s.name.clone(),
                    s.qualified_name.clone(),
                    s.kind.clone(),
                ),
                i,
            )
        })
        .collect();
    let mut id_remap: HashMap<String, String> = HashMap::new();
    for seed in pre_seeds {
        if let Some(&idx) = by_id.get(&seed.id) {
            merged[idx].hunks.extend(seed.hunks);
            continue;
        }
        let identity = (
            seed.repo.clone(),
            seed.file_path.clone(),
            seed.name.clone(),
            seed.qualified_name.clone(),
            seed.kind.clone(),
        );
        if let Some(&idx) = by_identity.get(&identity) {
            id_remap.insert(seed.id, merged[idx].id.clone());
            merged[idx].hunks.extend(seed.hunks);
            continue;
        }
        let idx = merged.len();
        by_id.insert(seed.id.clone(), idx);
        by_identity.insert(identity, idx);
        merged.push(seed);
    }
    merged.sort_by(|a, b| {
        a.repo
            .cmp(&b.repo)
            .then_with(|| a.file_path.cmp(&b.file_path))
            .then_with(|| a.line_start.cmp(&b.line_start))
            .then_with(|| a.name.cmp(&b.name))
    });
    (merged, id_remap)
}

fn merge_radius_row(
    by_key: &mut HashMap<(String, String, String), RadiusRow>,
    incoming: RadiusRow,
) {
    let key = (
        incoming.symbol.clone(),
        incoming.file.clone(),
        incoming.repo.clone(),
    );
    match by_key.get_mut(&key) {
        None => {
            by_key.insert(key, incoming);
        }
        Some(existing) if incoming.depth < existing.depth => {
            *existing = incoming;
        }
        Some(existing) if incoming.depth == existing.depth => {
            let mut deps: BTreeSet<String> = existing.depends_on.iter().cloned().collect();
            deps.extend(incoming.depends_on);
            existing.depends_on = deps.into_iter().collect();
            let mut dep_ids: BTreeSet<String> = existing.depends_on_ids.iter().cloned().collect();
            dep_ids.extend(incoming.depends_on_ids);
            existing.depends_on_ids = dep_ids.into_iter().collect();
            if incoming.resolution == "exact" && existing.resolution != "exact" {
                existing.resolution = incoming.resolution;
            }
            if incoming.symbol_id.is_some() {
                existing.symbol_id = incoming.symbol_id;
            }
        }
        _ => {}
    }
}

/// Refresh stored spans and return the reverse radius of a git diff.
/// `refresh` runs between the pre-refresh and live seed legs and returns the
/// stale-graph banner ("" when the graph is current).
pub fn compute_blast(
    conn: &mut Connection,
    workspace: &str,
    base: Option<&str>,
    fuzzy: bool,
    limit: usize,
    registry: &TaintRegistryTables,
    refresh: &mut dyn FnMut(&mut Connection) -> Result<String, String>,
) -> Result<BlastResult, String> {
    let workspace_path = Path::new(workspace)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(workspace));
    let DiffBasis {
        basis_kind,
        basis_base,
        basis_merge_base,
        changed,
        repo_dirs,
        repo_merge_bases,
    } = changed_files(conn, &workspace_path, base)?;

    // In commit-range mode, detect working-tree edits on changed files so HEAD
    // hunks are never misaligned against working-tree-refreshed line spans.
    let wt_diffs: HashMap<(String, String), ChangedFile> = if base.is_some() {
        let live_repos: BTreeSet<String> = changed
            .iter()
            .filter(|c| !c.deleted)
            .map(|c| c.repo.clone())
            .collect();
        if live_repos.is_empty() {
            HashMap::new()
        } else {
            worktree_diffs_for_repos(&repo_dirs, &live_repos)?
        }
    } else {
        HashMap::new()
    };

    let mut pre_specs: Vec<SeedFileSpec> = Vec::new();
    let mut head_seeded_pre: HashSet<(String, String)> = HashSet::new();
    let mut pure_del_seeded_pre: HashSet<(String, String)> = HashSet::new();
    for item in &changed {
        if item.deleted {
            pre_specs.push(SeedFileSpec {
                repo: item.repo.clone(),
                lookup_path: item.effective_path.clone(),
                report_path: item.effective_path.clone(),
                whole_file: true,
                hunks: Vec::new(),
            });
            continue;
        }
        let pure_del_hunks: Vec<HunkQuery> = item
            .hunks
            .iter()
            .filter(|h| h.is_pure_deletion())
            .map(|h| HunkQuery {
                query_start: h.old_start,
                query_end: h.old_end,
                report_start: h.old_start,
                report_end: h.old_end,
            })
            .collect();
        let key = (item.repo.clone(), item.effective_path.clone());
        if !pure_del_hunks.is_empty() {
            let lookup_path = item
                .old_path
                .clone()
                .unwrap_or_else(|| item.effective_path.clone());
            let old_rev = if base.is_none() {
                Some("HEAD")
            } else {
                repo_merge_bases.get(&item.repo).map(String::as_str)
            };
            if let (Some(repo_dir), Some(rev)) = (repo_dirs.get(&item.repo), old_rev)
                && db_matches_git_blob(conn, repo_dir, &item.repo, rev, &lookup_path)?
            {
                pre_specs.push(SeedFileSpec {
                    repo: item.repo.clone(),
                    lookup_path,
                    report_path: item.effective_path.clone(),
                    whole_file: false,
                    hunks: pure_del_hunks,
                });
                pure_del_seeded_pre.insert(key.clone());
            }
        }
        if wt_diffs.contains_key(&key)
            && let Some(repo_dir) = repo_dirs.get(&item.repo)
            && db_matches_git_blob(conn, repo_dir, &item.repo, "HEAD", &item.effective_path)?
        {
            let live_hunks: Vec<HunkQuery> = item
                .hunks
                .iter()
                .filter(|h| !h.is_pure_deletion())
                .map(|h| HunkQuery {
                    query_start: h.start,
                    query_end: h.end,
                    report_start: h.start,
                    report_end: h.end,
                })
                .collect();
            pre_specs.push(SeedFileSpec {
                repo: item.repo.clone(),
                lookup_path: item.effective_path.clone(),
                report_path: item.effective_path.clone(),
                whole_file: false,
                hunks: live_hunks,
            });
            head_seeded_pre.insert(key);
        }
    }

    let pre_selection = seed_symbols(conn, &pre_specs)?;
    let mut pre_outcome = radius(conn, &pre_selection.seeds, fuzzy, limit)?;
    annotate_radius(
        conn,
        &pre_selection.seeds,
        &mut pre_outcome.radius,
        &pre_outcome.reaching_seeds,
        fuzzy,
    )?;

    let stale_graph = refresh(conn)?;

    let mut live_specs: Vec<SeedFileSpec> = Vec::new();
    for item in changed.iter().filter(|c| !c.deleted) {
        let key = (item.repo.clone(), item.effective_path.clone());
        if head_seeded_pre.contains(&key) {
            continue;
        }
        let raw_live: Vec<&ParsedHunk> = item
            .hunks
            .iter()
            .filter(|h| !h.is_pure_deletion())
            .collect();
        if raw_live.is_empty() && !item.hunks.is_empty() {
            if !pure_del_seeded_pre.contains(&key) {
                live_specs.push(SeedFileSpec {
                    repo: item.repo.clone(),
                    lookup_path: item.effective_path.clone(),
                    report_path: item.effective_path.clone(),
                    whole_file: false,
                    hunks: Vec::new(),
                });
            }
            continue;
        }
        if let Some(wt_entry) = wt_diffs.get(&key) {
            let lookup_path = wt_entry.effective_path.clone();
            let wt_disk_hash = repo_dirs
                .get(&item.repo)
                .and_then(|d| std::fs::read(d.join(&lookup_path)).ok())
                .map(|b| sha256_hex(&b));
            let db_hash = file_hash_in_db(conn, &item.repo, &lookup_path)?;
            let db_is_wt = match (&db_hash, &wt_disk_hash) {
                (Some(db), Some(wt)) => db == wt,
                (None, _) => stale_graph.is_empty(),
                _ => false,
            };
            if db_is_wt {
                if wt_entry.deleted {
                    continue;
                }
                let projected: Vec<HunkQuery> = raw_live
                    .into_iter()
                    .filter_map(|h| {
                        project_head_range(h.start, h.end, &wt_entry.hunks).map(|(qs, qe)| {
                            HunkQuery {
                                query_start: qs,
                                query_end: qe,
                                report_start: h.start,
                                report_end: h.end,
                            }
                        })
                    })
                    .collect();
                live_specs.push(SeedFileSpec {
                    repo: item.repo.clone(),
                    lookup_path,
                    report_path: item.effective_path.clone(),
                    whole_file: false,
                    hunks: projected,
                });
                continue;
            }
        }
        let live_hunks: Vec<HunkQuery> = raw_live
            .into_iter()
            .map(|h| HunkQuery {
                query_start: h.start,
                query_end: h.end,
                report_start: h.start,
                report_end: h.end,
            })
            .collect();
        live_specs.push(SeedFileSpec {
            repo: item.repo.clone(),
            lookup_path: item.effective_path.clone(),
            report_path: item.effective_path.clone(),
            whole_file: false,
            hunks: live_hunks,
        });
    }

    let live_selection = seed_symbols(conn, &live_specs)?;
    let mut live_outcome = radius(conn, &live_selection.seeds, fuzzy, limit)?;
    annotate_radius(
        conn,
        &live_selection.seeds,
        &mut live_outcome.radius,
        &live_outcome.reaching_seeds,
        fuzzy,
    )?;

    let (seeds, id_remap) = merge_seeds(pre_selection.seeds, live_selection.seeds);
    let indexed_all: HashSet<String> = pre_selection
        .indexed
        .into_iter()
        .chain(live_selection.indexed)
        .collect();
    let mut unindexed: BTreeSet<String> = BTreeSet::new();
    for u in pre_selection
        .unindexed
        .into_iter()
        .chain(live_selection.unindexed)
    {
        if !indexed_all.contains(&u) {
            unindexed.insert(u);
        }
    }

    let mut radius_by_key: HashMap<(String, String, String), RadiusRow> = HashMap::new();
    for mut row in pre_outcome.radius {
        if !id_remap.is_empty() {
            let mut remapped: BTreeSet<String> = BTreeSet::new();
            for dep_id in row.depends_on_ids {
                remapped.insert(id_remap.get(&dep_id).cloned().unwrap_or(dep_id));
            }
            row.depends_on_ids = remapped.into_iter().collect();
        }
        merge_radius_row(&mut radius_by_key, row);
    }
    for row in live_outcome.radius {
        merge_radius_row(&mut radius_by_key, row);
    }
    let mut radius_rows: Vec<RadiusRow> = radius_by_key.into_values().collect();
    radius_rows.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| a.repo.cmp(&b.repo))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    let mut cycles: BTreeMap<String, BlastCycle> = BTreeMap::new();
    for cycle in pre_outcome.cycles.iter().chain(live_outcome.cycles.iter()) {
        cycles
            .entry(cycle.symbol.clone())
            .or_insert_with(|| cycle.clone());
    }
    let truncated = pre_outcome.truncated || live_outcome.truncated;
    let seed_names: HashSet<String> = seeds.iter().map(|s| s.name.clone()).collect();
    let taint_paths = if any_seed_touches_taint_endpoint(conn, registry, &seed_names)? {
        intersect_seeds_registry(conn, registry, &seed_names, fuzzy).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    let mut deleted: BTreeSet<String> = BTreeSet::new();
    for item in &changed {
        if item.deleted {
            deleted.insert(format!("{}:{}", item.repo, item.effective_path));
        }
    }
    let areas = areas(&seeds, &radius_rows);
    Ok(BlastResult {
        basis_kind,
        basis_base,
        basis_merge_base,
        changed_files: changed,
        seeds,
        areas,
        radius: radius_rows,
        cycles: cycles.into_values().collect(),
        unindexed_files: unindexed.into_iter().collect(),
        deleted_files: deleted.into_iter().collect(),
        truncated,
        stale_graph,
        taint_paths,
    })
}

/// The taint-path warning the text/markdown renderers append.
pub fn taint_warning(paths: &[TaintPath]) -> String {
    graph::format_taint_warning(paths)
}

/// One changed-file JSON record; `path` is the effective (new-or-old) path.
fn changed_file_json(c: &ChangedFile) -> Value {
    json!({
        "repo": c.repo,
        "path": c.effective_path,
        "old_path": c.old_path,
        "deleted": c.deleted,
        "renamed": c.renamed,
        "hunks": c.hunks.iter()
            .map(|h| json!({"start": h.start, "end": h.end, "count": h.count, "header": h.header}))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_diff_without_a_git_repo_is_an_error() {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE repos (id TEXT PRIMARY KEY, path TEXT);
             INSERT INTO repos VALUES ('r', 'no-such-repo');",
        )
        .expect("seed");
        let ws = std::env::temp_dir().join(format!("cairn-blast-nogit-{}", std::process::id()));
        let err = match changed_files(&conn, &ws, None) {
            Err(err) => err,
            Ok(_) => panic!("worktree mode without a .git repo must error"),
        };
        assert!(err.contains("No registered repository"), "{err}");
        let err = match changed_files(&conn, &ws, Some("main")) {
            Err(err) => err,
            Ok(_) => panic!("base mode without a .git repo must error"),
        };
        assert!(err.contains("Base ref 'main'"), "{err}");
    }

    #[test]
    fn parse_diff_extracts_paths_renames_and_hunks() {
        let text = "diff --git a/src/a.py b/src/a.py\nindex 1..2 100644\n--- a/src/a.py\n+++ b/src/a.py\n@@ -10,2 +11,3 @@ def x():\n context\n+added\n@@ -0,0 +1 @@\n+new file line\ndiff --git a/old.rs b/new.rs\nsimilarity index 90%\nrename from old.rs\nrename to new.rs\n@@ -3,1 +3,1 @@\n-old\n+new\n";
        let files = parse_diff(text);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].0.as_deref(), Some("src/a.py"));
        assert_eq!(files[0].1.as_deref(), Some("src/a.py"));
        assert_eq!(files[0].2.len(), 2);
        assert_eq!((files[0].2[0].start, files[0].2[0].end), (11, 13));
        assert_eq!((files[0].2[1].start, files[0].2[1].end), (1, 1));
        assert_eq!(files[1].0.as_deref(), Some("old.rs"));
        assert_eq!(files[1].1.as_deref(), Some("new.rs"));
    }

    #[test]
    fn hunks_inside_a_hunk_body_are_not_headers() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n--- not a header\n+++ not a header\n@@ -9,1 +9,1 @@\n-real\n+real\n";
        let files = parse_diff(text);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].2.len(), 2);
    }

    #[test]
    fn changed_entry_classifies_deletion_addition_and_rename() {
        // parse_diff fills .0 from `--- ` (old) and .1 from `+++ ` (new).
        let deletion = parse_diff(
            "diff --git a/gone.py b/gone.py\n--- a/gone.py\n+++ /dev/null\n@@ -1,5 +0,0 @@\n-def f():\n    pass\n",
        );
        let entry = changed_entry("r", &deletion[0]).expect("entry");
        assert!(entry.deleted, "+++ /dev/null is a deletion");
        assert_eq!(entry.effective_path, "gone.py");
        assert_eq!(entry.old_path.as_deref(), Some("gone.py"));
        assert!(entry.path.is_none());

        let addition = parse_diff(
            "diff --git a/new.py b/new.py\nnew file mode 100644\n--- /dev/null\n+++ b/new.py\n@@ -0,0 +1,2 @@\n+def g():\n+    pass\n",
        );
        let entry = changed_entry("r", &addition[0]).expect("entry");
        assert!(!entry.deleted, "--- /dev/null is not a deletion");
        assert!(entry.old_path.is_none());
        assert_eq!(entry.path.as_deref(), Some("new.py"));

        let rename = parse_diff(
            "diff --git a/old.py b/new.py\nsimilarity index 90%\nrename from old.py\nrename to new.py\n",
        );
        let entry = changed_entry("r", &rename[0]).expect("entry");
        assert!(entry.renamed);
        assert_eq!(entry.old_path.as_deref(), Some("old.py"));
        assert_eq!(entry.path.as_deref(), Some("new.py"));
        assert_eq!(entry.effective_path, "new.py");
        assert_eq!(changed_file_json(&entry)["path"], json!("new.py"));
    }

    #[test]
    fn unquote_decodes_octal_and_simple_escapes() {
        assert_eq!(unquote_git_path("plain.rs"), "plain.rs");
        assert_eq!(unquote_git_path("\"a\\303\\251b\""), "a\u{e9}b");
        assert_eq!(unquote_git_path("\"a\\tb\""), "a\tb");
    }

    #[test]
    fn mermaid_id_sanitizes_and_dedupes() {
        let mut used = HashSet::new();
        let first = mermaid_id("src/cairn:run(1)", &mut used);
        assert_eq!(first, "src_cairn_run_1_");
        let second = mermaid_id("src/cairn:run(1)", &mut used);
        assert_eq!(second, "src_cairn_run_1__2");
        assert_eq!(mermaid_id("end", &mut used), "n_end");
        assert_eq!(mermaid_id("end", &mut used), "n_end_2");
        assert_eq!(mermaid_id("class", &mut used), "n_class");
        assert_eq!(mermaid_id("subgraph", &mut used), "n_subgraph");
    }

    #[test]
    fn project_head_range_handles_shifts_and_deletions() {
        let ins_before = parse_diff("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -0,0 +1,10 @@\n+a\n");
        assert_eq!(project_head_range(5, 6, &ins_before[0].2), Some((15, 16)));
        let del_before = parse_diff("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -2,2 +1,0 @@\n-a\n");
        assert_eq!(project_head_range(5, 6, &del_before[0].2), Some((3, 4)));
        let del_all = parse_diff("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,2 +4,0 @@\n-a\n");
        assert_eq!(project_head_range(5, 6, &del_all[0].2), None);
        let del_half = parse_diff("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,1 +4,0 @@\n-a\n");
        assert_eq!(project_head_range(5, 6, &del_half[0].2), Some((5, 5)));
    }

    #[test]
    fn project_head_range_preserves_interior_lines_when_both_endpoints_deleted() {
        let both_ends = parse_diff(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,1 +4,0 @@\n-a\n@@ -10,1 +8,0 @@\n-b\n",
        );
        assert_eq!(project_head_range(5, 10, &both_ends[0].2), Some((5, 8)));

        let ends_and_mid = parse_diff(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,1 +4,0 @@\n-a\n@@ -7,1 +5,0 @@\n-m\n@@ -10,1 +7,0 @@\n-b\n",
        );
        assert_eq!(project_head_range(5, 10, &ends_and_mid[0].2), Some((5, 7)));

        let all_deleted_split = parse_diff(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,2 +4,0 @@\n-a\n@@ -7,4 +4,0 @@\n-b\n",
        );
        assert_eq!(project_head_range(5, 10, &all_deleted_split[0].2), None);
    }

    #[test]
    fn compute_blast_seeds_from_a_worktree_diff_and_annotates_the_radius() {
        let dir = std::env::temp_dir().join(format!(
            "cairn-blast-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .status()
                .expect("git binary");
            assert!(ok.success(), "git {args:?} failed");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        let baseline = "def bottom():\n    return 1\n\n\ndef mid():\n    return bottom()\n\n\ndef top():\n    return mid()\n";
        std::fs::write(dir.join("a.py"), baseline).expect("source");
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);

        let db = dir.join("store.kg");
        let mut conn = cairn_store::schema::open_initialized(&db).expect("store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'a.py', 'python');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
               VALUES ('s-bottom', 'f1', 'bottom', 'bottom', 'function', 1, 2),
                      ('s-mid', 'f1', 'mid', 'mid', 'function', 5, 6),
                      ('s-top', 'f1', 'top', 'top', 'function', 9, 10);
             INSERT INTO edges (id, source_id, target_id, kind, resolution)
               VALUES ('e1', 's-mid', 's-bottom', 'call', 'exact'),
                      ('e2', 's-top', 's-mid', 'call', 'exact');",
        )
        .expect("seed rows");

        // Edit inside mid's span: `git diff HEAD` seeds mid, never bottom/top.
        std::fs::write(
            dir.join("a.py"),
            baseline.replace("return bottom()", "x = 1\n    return bottom()"),
        )
        .expect("edit");

        let registry = crate::graph::merged_registry(&[], &[]);
        let mut no_refresh = |_conn: &mut Connection| Ok::<String, String>(String::new());
        let result = compute_blast(
            &mut conn,
            &dir.to_string_lossy(),
            None,
            false,
            500,
            &registry,
            &mut no_refresh,
        )
        .expect("blast");
        assert_eq!(result.seeds.len(), 1);
        assert_eq!(result.seeds[0].name, "mid");
        assert_eq!(result.seeds[0].hunks.len(), 1);
        assert_eq!(result.radius.len(), 1);
        assert_eq!(result.radius[0].symbol, "top");
        assert_eq!(result.radius[0].depth, 0);
        assert_eq!(result.radius[0].resolution, "exact");
        assert!(result.radius[0].depends_on.contains(&"mid".to_string()));
        let text = render_blast(&result, "text").expect("text");
        assert!(text.contains("Changed symbols:"));
        assert!(text.contains("mid (a.py:5-6)"));
        assert!(text.contains("top (depth 0) a.py [exact]"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
