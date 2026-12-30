//! The `.knowledge/` bundle: concept storage, search and the mutation lock.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::concept::Concept;
use super::util::{ToolError, err, iso_utc_now};

/// Manages the `.knowledge/` directory tree of OKF concepts.
pub struct Bundle {
    pub root: PathBuf,
}

/// Resolve a path leniently (non-strict `Path.resolve()` semantics): canonicalize the
/// deepest existing ancestor and re-apply the remaining components.
pub(crate) fn resolve_lenient(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return cairn_store::paths::strip_verbatim(c);
    }
    let mut ancestor = p.parent();
    while let Some(a) = ancestor {
        if let Ok(base) = a.canonicalize() {
            let mut resolved = cairn_store::paths::strip_verbatim(base);
            if let Ok(tail) = p.strip_prefix(a) {
                for comp in tail.components() {
                    match comp {
                        std::path::Component::Normal(seg) => resolved.push(seg),
                        std::path::Component::ParentDir => {
                            resolved.pop();
                        }
                        _ => {}
                    }
                }
            }
            return resolved;
        }
        ancestor = a.parent();
    }
    p.to_path_buf()
}

impl Bundle {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub(super) fn validate_concept_path(&self, concept_id: &str) -> Result<PathBuf, ToolError> {
        let root_abs = resolve_lenient(&self.root);
        let path = self.root.join(format!("{concept_id}.md"));
        let resolved = resolve_lenient(&path);
        if !resolved.starts_with(&root_abs) {
            return err(format!("concept_id escapes bundle root: {concept_id:?}"));
        }
        Ok(resolved)
    }

    /// Read a concept by its ID (path without .md, relative to root).
    pub fn read_concept(&self, concept_id: &str) -> Result<Concept, ToolError> {
        let path = self.validate_concept_path(concept_id)?;
        Concept::from_file(&path).map_err(|e| ToolError(e.to_string()))
    }

    /// The bundle-relative concept file path (escape-checked).
    pub fn concept_file(&self, concept_id: &str) -> Result<PathBuf, ToolError> {
        self.validate_concept_path(concept_id)
    }

    /// Write a concept at `<concept_id>.md`, invalidating the search index.
    pub fn write_concept(&self, concept: &mut Concept) -> Result<(), ToolError> {
        if concept.concept_id.is_empty() {
            return err("concept_id is required to write");
        }
        let path = self.validate_concept_path(&concept.concept_id)?;
        concept
            .to_file(&path)
            .map_err(|e| ToolError(format!("concept write failed: {e}")))?;
        self.update_log("write", &concept.concept_id);
        Ok(())
    }

    /// List concept IDs (relative, no .md), sorted; `index.md`/`log.md` skipped.
    pub fn list_concepts(&self, prefix: Option<&str>) -> Vec<String> {
        let mut ids = Vec::new();
        let Ok(root) = self.root.canonicalize() else {
            return ids;
        };
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "md") {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if name == "index.md" || name == "log.md" {
                        continue;
                    }
                    let rel = p
                        .strip_prefix(&root)
                        .expect("under root")
                        .with_extension("")
                        .to_string_lossy()
                        .replace('\\', "/");
                    if prefix.is_none_or(|pre| rel.starts_with(pre)) {
                        ids.push(rel);
                    }
                }
            }
        }
        ids.sort();
        ids
    }

    /// True when the concept id names a document page.
    pub fn is_document_page(&self, concept_id: &str) -> bool {
        concept_id.starts_with(DOCUMENT_PAGES_PREFIX)
    }

    /// Concept id relative to the bundle root; already-relative ids pass through.
    pub fn relativize_id(&self, concept_id: &str) -> String {
        let p = Path::new(concept_id);
        if !p.is_absolute() {
            return concept_id.to_string();
        }
        match resolve_lenient(p).strip_prefix(resolve_lenient(&self.root)) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => concept_id.to_string(),
        }
    }

    /// Scored substring search over title/description/tags/body (lowercased counts).
    pub fn search(&self, query: &str, limit: Option<usize>) -> Result<Vec<Concept>, ToolError> {
        Ok(self
            .search_scored(query, None, limit)?
            .into_iter()
            .map(|(_, c)| c)
            .collect())
    }

    /// Every match of `search`, taking the concepts in `known`, by id, instead of reading their files.
    pub fn search_known(
        &self,
        query: &str,
        known: &HashMap<&str, &Concept>,
    ) -> Result<Vec<Concept>, ToolError> {
        let scored = self.score_concepts(query, None, None, known)?;
        Ok(scored.into_iter().map(|(_, c)| c).collect())
    }

    pub(super) fn search_scored(
        &self,
        query: &str,
        prefix: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<(usize, Concept)>, ToolError> {
        self.score_concepts(query, prefix, limit, &HashMap::new())
    }

    fn score_concepts(
        &self,
        query: &str,
        prefix: Option<&str>,
        limit: Option<usize>,
        known: &HashMap<&str, &Concept>,
    ) -> Result<Vec<(usize, Concept)>, ToolError> {
        let query_lower = query.to_lowercase();
        let mut results: Vec<(usize, Concept)> = Vec::new();
        let drafts_asked = prefix.is_some_and(|p| p.starts_with(PENDING_PREFIX));
        let documents_asked = prefix.is_some_and(|p| p.starts_with(DOCUMENT_PAGES_PREFIX));
        for cid in self.list_concepts(prefix) {
            // Unreviewed drafts stay out of every search that does not ask for them.
            if !drafts_asked && cid.starts_with(PENDING_PREFIX) {
                continue;
            }
            // Document pages stay out of every search that does not ask for them.
            if !documents_asked && self.is_document_page(&cid) {
                continue;
            }
            let concept = match known.get(cid.as_str()) {
                Some(concept) => Cow::Borrowed(*concept),
                None => match self.read_concept(&cid) {
                    Ok(concept) => Cow::Owned(concept),
                    Err(_) => continue,
                },
            };
            let tags_str = concept.tags.join(" ").to_lowercase();
            let score = count_sub(
                &concept.title.as_deref().unwrap_or_default().to_lowercase(),
                &query_lower,
            ) + count_sub(
                &concept
                    .description
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase(),
                &query_lower,
            ) + count_sub(&concept.body.to_lowercase(), &query_lower)
                + count_sub(&tags_str, &query_lower);
            if score > 0 {
                results.push((score, concept.into_owned()));
            }
        }
        results.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        results.truncate(limit.unwrap_or(usize::MAX));
        Ok(results)
    }

    fn update_log(&self, action: &str, concept_id: &str) {
        let log_path = self.root.join("log.md");
        let entry = format!("- {} | {action} | {concept_id}\n", iso_utc_now());
        use std::io::Write;
        match std::fs::OpenOptions::new().append(true).open(&log_path) {
            Ok(mut f) => {
                let _ = f.write_all(entry.as_bytes());
            }
            Err(_) => {
                let _ = std::fs::create_dir_all(&self.root);
                let _ = std::fs::write(&log_path, format!("# OKF Bundle Log\n\n{entry}"));
            }
        }
    }

    /// Advisory cross-process lock over bundle mutations.
    pub fn lock(&self) -> Result<BundleLockGuard<'_>, ToolError> {
        BundleLockGuard::acquire(self)
    }
}

const PENDING_PREFIX: &str = "memory/pending/";
pub const DOCUMENT_PAGES_PREFIX: &str = "wiki/documents/";
const BUNDLE_LOCK_TIMEOUT_S: f64 = 5.0;
// The default timeout renders as str(5.0)
const BUNDLE_LOCK_TIMEOUT_TEXT: &str = "5.0";

thread_local! {
    static LOCK_DEPTH: std::cell::RefCell<std::collections::HashMap<String, u32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// RAII guard for the bundle mutation lock: flock on `.okf.lock`, reentrant
/// per thread (a nested acquire is a no-op).
pub struct BundleLockGuard<'a> {
    bundle: &'a Bundle,
    key: String,
    file: Option<std::fs::File>,
}

/// flock(2)-equivalent exclusive non-blocking take of the lock file.
fn flock_ex_nb(file: &std::fs::File) -> bool {
    // std try_lock is flock(LOCK_EX|LOCK_NB) on Unix and LockFileEx on Windows.
    file.try_lock().is_ok()
}

impl<'a> BundleLockGuard<'a> {
    fn acquire(bundle: &'a Bundle) -> Result<BundleLockGuard<'a>, ToolError> {
        let _ = std::fs::create_dir_all(&bundle.root);
        let key = resolve_lenient(&bundle.root).to_string_lossy().to_string();
        let mut nested = false;
        LOCK_DEPTH.with(|depth| {
            let mut depth = depth.borrow_mut();
            let entry = depth.entry(key.clone()).or_insert(0);
            if *entry > 0 {
                *entry += 1;
                nested = true;
            }
        });
        if nested {
            return Ok(BundleLockGuard {
                bundle,
                key,
                file: None,
            });
        }
        let lock_path = bundle.root.join(".okf.lock");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| ToolError(format!("{}: {e}", lock_path.display())))?;
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs_f64(BUNDLE_LOCK_TIMEOUT_S);
        loop {
            if flock_ex_nb(&file) {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return err(format!(
                    "Timed out after {BUNDLE_LOCK_TIMEOUT_TEXT}s waiting for the OKF \
                     bundle lock at {} -- another process is mutating {key}.",
                    lock_path.display()
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // set only once the flock is held: a failed acquire must not read as
        // nested later
        LOCK_DEPTH.with(|depth| depth.borrow_mut().insert(key.clone(), 1));
        Ok(BundleLockGuard {
            bundle,
            key,
            file: Some(file),
        })
    }
}

impl Drop for BundleLockGuard<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            LOCK_DEPTH.with(|depth| depth.borrow_mut().insert(self.key.clone(), 0));
        } else {
            LOCK_DEPTH.with(|depth| {
                if let Some(entry) = depth.borrow_mut().get_mut(&self.key) {
                    *entry = entry.saturating_sub(1);
                }
            });
        }
        let _ = self.bundle;
    }
}

pub(super) fn count_sub(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack.matches(needle).count()
}
