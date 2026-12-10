//! Install manifest: the agent files cairn wrote under one base, with the
//! version that wrote each and a content hash to tell hand edits apart.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::fs_merge::{remove_symlink, write_agent_file};
use super::templates::{has_marker_line, is_marker_line};
use super::{CAIRN_VERSION, InstallResult};

pub(super) const MANIFEST_FILE: &str = ".cairn-manifest.json";
/// Owner recorded for files in the shared `.agents/` hub.
pub(super) const SHARED: &str = "shared";
/// Directory-name prefix of the skills rendered from confirmed flows.
pub(super) const FLOW_SKILL_PREFIX: &str = "cairn-flow-";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct Manifest {
    pub(super) cairn_version: String,
    #[serde(default)]
    pub(super) clients: BTreeSet<String>,
    /// Keyed by path relative to the install base, or absolute outside it.
    #[serde(default)]
    pub(super) files: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Entry {
    pub(super) client: String,
    pub(super) kind: Kind,
    pub(super) version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    /// Rendered by cairn for this path.
    File,
    /// A hub file copied where a symlink could not be made or was not wanted.
    Copy,
    /// A symlink into the hub.
    Link,
}

/// How an existing path relates to what cairn recorded for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ownership {
    Unmodified,
    /// Recorded, but changed since cairn wrote it.
    Modified,
    /// Not recorded, but stamped by a release that predates the manifest.
    Legacy,
    Foreign,
}

impl Entry {
    pub(super) fn content(client: &str, kind: Kind, bytes: &[u8]) -> Self {
        Self {
            client: client.to_string(),
            kind,
            version: CAIRN_VERSION.to_string(),
            sha256: Some(sha256_hex(bytes)),
            target: None,
        }
    }

    pub(super) fn link(client: &str, target: &Path) -> Self {
        Self {
            client: client.to_string(),
            kind: Kind::Link,
            version: CAIRN_VERSION.to_string(),
            sha256: None,
            target: Some(target.to_string_lossy().into_owned()),
        }
    }

    /// True when `path` still holds what cairn recorded.
    pub(super) fn matches(&self, path: &Path) -> bool {
        match self.kind {
            Kind::Link => std::fs::read_link(path)
                .is_ok_and(|t| Some(t.to_string_lossy().as_ref()) == self.target.as_deref()),
            Kind::File | Kind::Copy => {
                !is_symlink(path)
                    && std::fs::read(path)
                        .is_ok_and(|bytes| Some(sha256_hex(&bytes)) == self.sha256)
            }
        }
    }
}

impl Manifest {
    pub(super) fn entry(&self, base: &Path, path: &Path) -> Option<&Entry> {
        self.files.get(&key(base, path))
    }

    pub(super) fn ownership(&self, base: &Path, path: &Path) -> Ownership {
        match self.entry(base, path) {
            Some(entry) if entry.matches(path) => Ownership::Unmodified,
            Some(_) => Ownership::Modified,
            None if legacy_owned(path) => Ownership::Legacy,
            None => Ownership::Foreign,
        }
    }

    /// True when any recorded copy lives under `dir`.
    pub(super) fn has_copies_under(&self, base: &Path, dir: &Path) -> bool {
        let prefix = format!("{}/", key(base, dir));
        self.files
            .iter()
            .any(|(k, e)| e.kind == Kind::Copy && k.starts_with(&prefix))
    }

    /// Recorded files that no longer hold what cairn wrote.
    pub(super) fn hand_edited(&self, base: &Path) -> Vec<String> {
        self.files
            .iter()
            .filter(|(k, e)| {
                let path = resolve(base, k);
                path.symlink_metadata().is_ok() && !e.matches(&path)
            })
            .map(|(k, _)| k.clone())
            .collect()
    }
}

/// A symlink pointing into a `.agents` hub, or a file cairn wrote.
fn legacy_owned(path: &Path) -> bool {
    match std::fs::read_link(path) {
        Ok(target) => target.components().any(|c| c.as_os_str() == ".agents"),
        Err(_) => std::fs::read_to_string(path).is_ok_and(|text| cairn_written(&text)),
    }
}

/// Body digests of every agent template cairn released; releases before the
/// manifest stamped no marker, so the body is what identifies their files.
const SHIPPED_BODIES: &str = include_str!("shipped_bodies.sha256");

/// True when `text` carries the marker line or is a body some release shipped unedited.
pub(super) fn cairn_written(text: &str) -> bool {
    has_marker_line(text) || shipped_body(text)
}

/// True when `text`, minus the frontmatter and marker lines each release
/// rendered differently, is a template body cairn shipped.
fn shipped_body(text: &str) -> bool {
    let digest = sha256_hex(rendered_body(text).as_bytes());
    SHIPPED_BODIES.lines().any(|line| line == digest)
}

fn rendered_body(text: &str) -> String {
    let after_frontmatter = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n").map(|end| &rest[end + 5..]))
        .unwrap_or(text);
    after_frontmatter
        .split('\n')
        .filter(|line| !is_marker_line(line))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub(super) fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn key(base: &Path, path: &Path) -> String {
    match path.strip_prefix(base) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

pub(super) fn resolve(base: &Path, key: &str) -> PathBuf {
    let path = Path::new(key);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

/// The manifest of the install based at `base`; None when absent or unreadable.
pub(super) fn load(base: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(manifest_path(base)).ok()?;
    serde_json::from_str(&text).ok()
}

pub(super) fn manifest_path(base: &Path) -> PathBuf {
    base.join(".agents").join(MANIFEST_FILE)
}

fn save(base: &Path, manifest: &Manifest) -> std::io::Result<()> {
    let body = serde_json::to_string_pretty(manifest).map_err(std::io::Error::other)? + "\n";
    write_agent_file(&manifest_path(base), &body)
}

/// Record this run's files over `prior`, sweep the files cairn stopped
/// shipping for the owners that ran, and save the result.
pub(super) fn commit(
    base: &Path,
    prior: &Manifest,
    clients: &[&str],
    results: &mut [&mut InstallResult],
    dry_run: bool,
) {
    commit_as(CAIRN_VERSION, base, prior, clients, results, dry_run);
}

/// `commit` stamping the manifest with `version`: a run that refreshes only some
/// files must not claim the install is current.
pub(super) fn commit_as(
    version: &str,
    base: &Path,
    prior: &Manifest,
    clients: &[&str],
    results: &mut [&mut InstallResult],
    dry_run: bool,
) {
    let mut next = Manifest {
        cairn_version: version.to_string(),
        clients: prior.clients.clone(),
        files: BTreeMap::new(),
    };
    next.clients.extend(clients.iter().map(|c| c.to_string()));
    let ran: BTreeSet<String> = results.iter().map(|r| r.owner().to_string()).collect();
    for res in results.iter() {
        next.files
            .extend(res.owned.iter().map(|(k, e)| (k.clone(), e.clone())));
    }
    let live: BTreeSet<PathBuf> = next
        .files
        .keys()
        .filter_map(|k| std::fs::canonicalize(resolve(base, k)).ok())
        .collect();
    for (k, entry) in &prior.files {
        if next.files.contains_key(k) {
            continue;
        }
        if !ran.contains(&entry.client) {
            next.files.insert(k.clone(), entry.clone());
            continue;
        }
        let Some(res) = results.iter_mut().find(|r| r.owner() == entry.client) else {
            continue;
        };
        let path = resolve(base, k);
        // A file reached through a link into a live record is that record's file.
        let shadowed = entry.kind != Kind::Link
            && std::fs::canonicalize(&path).is_ok_and(|real| live.contains(&real));
        if !shadowed {
            sweep(base, &path, entry, dry_run, res);
        }
    }
    if dry_run {
        return;
    }
    if let Err(e) = save(base, &next)
        && let Some(res) = results.first_mut()
    {
        res.fail(
            "write",
            &manifest_path(base).display().to_string(),
            &e.to_string(),
        );
    }
}

/// Remove a file cairn no longer ships when it is unchanged; keep and report an edited one.
fn sweep(base: &Path, path: &Path, entry: &Entry, dry_run: bool, res: &mut InstallResult) {
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    // Something else now fills the slot: a link this run replaced, or the user's own file.
    let same_kind = if entry.kind == Kind::Link {
        meta.file_type().is_symlink()
    } else {
        meta.is_file()
    };
    if !same_kind {
        return;
    }
    if !entry.matches(path) {
        res.notes.push(format!(
            "kept {}: cairn no longer ships it, but it was edited",
            path.display()
        ));
        return;
    }
    if dry_run {
        res.written
            .push(format!("would remove stale {}", path.display()));
        return;
    }
    let removed = if entry.kind == Kind::Link {
        remove_symlink(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Ok(()) => {
            res.written
                .push(format!("removed stale {}", path.display()));
            prune_cairn_dirs(base, path);
        }
        Err(e) => res.fail("remove", &path.display().to_string(), &e.to_string()),
    }
}

/// Remove the now-empty directories above `path` that sit inside a `cairn` or flow
/// skill directory.
fn prune_cairn_dirs(base: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(current) = dir {
        let inside_cairn = current.strip_prefix(base).is_ok_and(|rel| {
            rel.components().any(|c| {
                let name = c.as_os_str().to_string_lossy();
                name == "cairn" || name.starts_with(FLOW_SKILL_PREFIX)
            })
        });
        if !inside_cairn || std::fs::remove_dir(current).is_err() {
            return;
        }
        dir = current.parent();
    }
}

/// Forget the files of `clients` an uninstall removed; drop the manifest once nothing is left.
pub(super) fn forget(base: &Path, clients: &[&str]) {
    let Some(mut manifest) = load(base) else {
        return;
    };
    manifest.clients.retain(|c| !clients.contains(&c.as_str()));
    manifest
        .files
        .retain(|k, _| resolve(base, k).symlink_metadata().is_ok());
    if manifest.files.is_empty() {
        let _ = std::fs::remove_file(manifest_path(base));
        let _ = std::fs::remove_dir(base.join(".agents"));
    } else {
        let _ = save(base, &manifest);
    }
}

/// Files earlier releases shipped in the skill directory, with the hashes they shipped with.
const RETIRED_SKILL_FILES: &[(&str, &[&str])] = &[(
    "scripts/impact_guard.py",
    &[
        "87f429cb4017e44e485891bf65ad0d1c7fa8768a7057aee6f30051c792cf4c60",
        "c2972b4ddf2e711b82f87f0c94e1a7061887818f7c88df22ad606744c29a6229",
    ],
)];

/// Agent files earlier releases wrote next to the current ones.
pub(super) const RETIRED_AGENTS: &[&str] = &[
    "cairn-agent.md",
    "cairn-explorer.md",
    "knowledge-steward.md",
];

/// Cursor subagent files earlier releases wrote, with the hashes they shipped
/// with: JSON has no room for the marker line.
pub(super) const RETIRED_CURSOR_SUBAGENTS: &[(&str, &[&str])] = &[
    (
        "cairn-explorer.json",
        &[
            "1f7dd84495cd5138ea56ab527657224ee6d49031956f1a4744ae4151327daa91",
            "af13dc9d1f1ce4bec2e463baca46bff20b84a6cd8946e2ce5a92a081edd7be19",
        ],
    ),
    (
        "knowledge-steward.json",
        &[
            "eb3f7eaf23dc49d1d3e61c7b532e03444fffb2b2176f972e346cf7904e0332a4",
            "87394cd42ef8712af8e7ff009aa903d9d2b7554f659da2a0282c08e56beccb52",
            "19f2ea7200fbb0f2344227a1b380f403851afaaa1cb1ab864834c667f715abff",
        ],
    ),
];

/// Remove files a pre-manifest release left in `skill_dir` when they are as shipped.
pub(super) fn retire_skill_files(skill_dir: &Path, dry_run: bool, res: &mut InstallResult) {
    for (rel, shipped) in RETIRED_SKILL_FILES {
        retire(&skill_dir.join(rel), shipped, dry_run, res);
    }
}

/// Remove `path`, left by a pre-manifest release, when it is as shipped: one of
/// the `shipped` hashes, a file cairn wrote, or a link into `.agents/`.
pub(super) fn retire(path: &Path, shipped: &[&str], dry_run: bool, res: &mut InstallResult) {
    if is_symlink(path) {
        let into_hub = std::fs::read_link(path)
            .is_ok_and(|target| target.components().any(|c| c.as_os_str() == ".agents"));
        if into_hub {
            remove_retired(path, dry_run, res, remove_symlink);
        }
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let written = std::str::from_utf8(&bytes).is_ok_and(cairn_written);
    if !shipped.contains(&sha256_hex(&bytes).as_str()) && !written {
        res.notes.push(format!(
            "kept {}: cairn no longer ships it, but it was edited",
            path.display()
        ));
        return;
    }
    remove_retired(path, dry_run, res, |p| std::fs::remove_file(p));
}

fn remove_retired(
    path: &Path,
    dry_run: bool,
    res: &mut InstallResult,
    remove: impl Fn(&Path) -> std::io::Result<()>,
) {
    if dry_run {
        res.written
            .push(format!("would remove stale {}", path.display()));
        return;
    }
    match remove(path) {
        Ok(()) => {
            res.written
                .push(format!("removed stale {}", path.display()));
            if let Some(parent) = path.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
        Err(e) => res.fail("remove", &path.display().to_string(), &e.to_string()),
    }
}
