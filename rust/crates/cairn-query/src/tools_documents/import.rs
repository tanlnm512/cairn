//! The document importer: one page per file with redaction and passage vectors,
//! the remover and the status counter.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cairn_store::schema::SPLIT_VER;
use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::convert::{EMPTY_EXTRACTION, convert_document, document_title};
use crate::ingest::INGEST_MAX_FILE_SIZE;
use crate::tools_documents::split::{Passage, TocEntry, split_passages};
use crate::tools_km::{
    Bundle, Concept, DOCUMENT_PAGES_PREFIX, ToolError, configured_embed_model, delete_doc_vectors,
    iso_utc_now, keep_accepted_links, slug_segment, strip_private_data_counted, ys,
};
use crate::tools_search::{
    DEFAULT_DIM, EffectiveBackend, SemanticEnv, floats_to_blob, hash_vec, native_embed_texts,
    semantic_env, server_embed, server_model,
};

/// One import invocation: the path the user named, the store and bundle to
/// write, and the redaction and preview settings.
pub struct ImportRequest {
    pub path: PathBuf,
    pub db: PathBuf,
    pub knowledge: PathBuf,
    /// False when the import runs with `--no-redact`.
    pub redact: bool,
    pub dry_run: bool,
}

/// The outcome word of one file's report line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Created,
    Updated,
    Unchanged,
    Skipped,
    Failed,
}

/// One file's outcome as the CLI renders it.
pub struct FileOutcome {
    pub kind: OutcomeKind,
    /// The file's path under the imported folder (a single file: its name).
    pub file: String,
    pub page_id: Option<String>,
    pub passages: usize,
    pub embedded: usize,
    pub not_indexed: usize,
    pub redactions: usize,
    pub as_written: bool,
    /// Set when an unchanged page is recorded at this import's location.
    pub now_at: Option<String>,
    pub reason: Option<String>,
}

/// The import's closing counts; `{r}` and `{d}` are the redaction line's, `{a}`
/// the awaiting count for the documents of this run.
#[derive(Debug, Default)]
pub struct ImportReport {
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub failed: usize,
    pub redactions: usize,
    pub redacted_documents: usize,
    pub embedded: usize,
    pub awaiting: usize,
    pub backend_available: bool,
    pub dry_run: bool,
}

/// Why the import did not complete; the CLI prints `Error: …` and exits 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    Missing(String),
    Store(String),
    NothingImported(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Missing(path) => write!(f, "{path} does not exist."),
            ImportError::Store(reason) => write!(f, "cannot write the store: {reason}."),
            ImportError::NothingImported(path) => {
                write!(f, "no document could be imported from {path}.")
            }
        }
    }
}

/// The document line of `cairn wiki status` (FR-020).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DocumentStatus {
    pub pages: usize,
    pub passages: usize,
    pub awaiting: usize,
    pub as_written: usize,
}

/// A removed page: its id and the passage count its vectors carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedPage {
    pub page_id: String,
    pub passages: usize,
}

/// A stored page's passage without a current vector, with the text to embed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPassage {
    pub page_id: String,
    pub index: usize,
    pub text: String,
}

/// The passages of all document pages: those to embed and the count of the rest.
#[derive(Debug, Default)]
pub struct PassageBacklog {
    pub pending: Vec<PendingPassage>,
    pub up_to_date: usize,
}

const EMBED_BATCH: usize = 32;

/// Run the import: one outcome per file through `progress`, then the closing
/// counts, or the error that ends the run (FR-001 to FR-006, FR-010, FR-021 to
/// FR-023, FR-025, FR-030 to FR-032).
pub fn import_documents(
    request: &ImportRequest,
    progress: &mut dyn FnMut(FileOutcome),
) -> Result<ImportReport, ImportError> {
    import_documents_over(request, &HashMap::new(), progress)
}

/// [`import_documents`], except for a file in `existing` (a path under `request.path`): it
/// updates the body of the knowledge document named there, or is skipped for the reason there.
pub fn import_documents_over(
    request: &ImportRequest,
    existing: &HashMap<PathBuf, Result<String, String>>,
    progress: &mut dyn FnMut(FileOutcome),
) -> Result<ImportReport, ImportError> {
    let root = cairn_store::paths::resolve_path(&request.path);
    if !root.exists() {
        return Err(ImportError::Missing(named_path(request)));
    }
    let entries = list_entries(&root);
    let existing = under_root(existing, &request.path, &root);
    let bundle = Bundle::new(&request.knowledge);
    let conn = if request.dry_run {
        None
    } else {
        Some(open_store(&request.db)?)
    };
    let _lock = if request.dry_run {
        None
    } else {
        Some(
            bundle
                .lock()
                .map_err(|e| ImportError::Store(e.to_string()))?,
        )
    };
    let env = semantic_env();
    let mut report = ImportReport {
        backend_available: env.backend != EffectiveBackend::Unavailable,
        dry_run: request.dry_run,
        ..ImportReport::default()
    };
    let mut source_to_id: HashMap<String, String> = HashMap::new();
    let mut id_to_concept: HashMap<String, Concept> = HashMap::new();
    for cid in bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX)) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if let Some(source) = concept.ext_str("doc_source") {
            source_to_id
                .entry(source.to_string())
                .or_insert_with(|| cid.clone());
        }
        id_to_concept.entry(cid).or_insert(concept);
    }

    let mut first_failure: Option<String> = None;
    let mut touched: Vec<(String, usize)> = Vec::new();
    for entry in &entries {
        let (outcome, failure) = process_file(
            entry,
            request,
            &bundle,
            conn.as_ref(),
            &env,
            &existing,
            &mut source_to_id,
            &mut id_to_concept,
            &mut report,
            &mut touched,
        );
        if failure.is_some() && first_failure.is_none() {
            first_failure = failure;
        }
        progress(outcome);
    }

    if let Some(conn) = conn.as_ref() {
        if let Err(e) = reap_orphan_vectors(conn, &bundle) {
            eprintln!("cairn: document vector reaping failed: {e}");
        }
        for (page_id, kept) in &touched {
            let embedded = count_stored_vectors(conn, page_id, &env.model, *kept);
            report.awaiting += kept.saturating_sub(embedded);
        }
    }
    if report.failed > 0 {
        return Err(ImportError::Store(
            first_failure.unwrap_or_else(|| "page write failed".to_string()),
        ));
    }
    if report.created + report.updated + report.unchanged == 0 {
        return Err(ImportError::NothingImported(named_path(request)));
    }
    Ok(report)
}

/// Rebase paths below the named folder onto the resolved one the file list uses.
fn under_root(
    existing: &HashMap<PathBuf, Result<String, String>>,
    named: &Path,
    root: &Path,
) -> HashMap<PathBuf, Result<String, String>> {
    existing
        .iter()
        .map(|(file, known)| {
            let file = file
                .strip_prefix(named)
                .map_or_else(|_| file.clone(), |rel| root.join(rel));
            (file, known.clone())
        })
        .collect()
}

fn named_path(request: &ImportRequest) -> String {
    request.path.to_string_lossy().into_owned()
}

fn open_store(db: &Path) -> Result<Connection, ImportError> {
    if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| ImportError::Store(e.to_string()))?;
    }
    cairn_store::schema::open_initialized(db).map_err(|e| ImportError::Store(e.to_string()))
}

enum EntryKind {
    Regular,
    Symlink,
    Other,
}

struct Entry {
    path: PathBuf,
    rel: String,
    kind: EntryKind,
}

/// Every non-hidden entry under `path` in path order; hidden entries are not
/// looked at and not reported (D-013). A single file is the whole list, and a
/// symlinked PATH is never followed.
fn list_entries(root: &Path) -> Vec<Entry> {
    let rel = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let single = |kind| {
        vec![Entry {
            path: root.to_path_buf(),
            rel,
            kind,
        }]
    };
    let meta = match std::fs::symlink_metadata(root) {
        Ok(meta) => meta,
        Err(_) => return single(EntryKind::Other),
    };
    if meta.file_type().is_symlink() {
        return single(EntryKind::Symlink);
    }
    if !meta.is_dir() {
        let kind = if meta.is_file() {
            EntryKind::Regular
        } else {
            EntryKind::Other
        };
        return single(kind);
    }
    let mut out = Vec::new();
    walk_dir(root, root, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn walk_dir(dir: &Path, root: &Path, out: &mut Vec<Entry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<std::fs::DirEntry> = entries.flatten().collect();
    items.sort_by_key(|item| item.path());
    for item in items {
        if item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = item.path();
        if item.file_type().is_ok_and(|ft| ft.is_dir()) {
            walk_dir(&path, root, out);
            continue;
        }
        let kind = match item.file_type() {
            Ok(ft) if ft.is_symlink() => EntryKind::Symlink,
            Ok(ft) if ft.is_file() => EntryKind::Regular,
            _ => EntryKind::Other,
        };
        out.push(Entry {
            path,
            rel: rel_under(&item.path(), root),
            kind,
        });
    }
}

fn rel_under(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
}

enum Action {
    Write(String),
    Unchanged(String, Option<String>),
    Conflict(String),
}

#[allow(clippy::too_many_arguments)]
fn process_file(
    entry: &Entry,
    request: &ImportRequest,
    bundle: &Bundle,
    conn: Option<&Connection>,
    env: &SemanticEnv,
    existing: &HashMap<PathBuf, Result<String, String>>,
    source_to_id: &mut HashMap<String, String>,
    id_to_concept: &mut HashMap<String, Concept>,
    report: &mut ImportReport,
    touched: &mut Vec<(String, usize)>,
) -> (FileOutcome, Option<String>) {
    let mut outcome = FileOutcome {
        file: entry.rel.clone(),
        ..FileOutcome::blank()
    };

    match entry.kind {
        EntryKind::Symlink => {
            return skip_outcome(outcome, "symbolic link (not followed)", report);
        }
        EntryKind::Other => {
            return skip_outcome(outcome, "cannot be read: not a regular file", report);
        }
        EntryKind::Regular => {}
    }
    let document = match existing.get(&entry.path) {
        Some(Err(reason)) => return skip_outcome(outcome, reason.clone(), report),
        known => known.and_then(|known| known.as_ref().ok()),
    };
    let suffix = entry
        .path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    if !matches!(suffix.as_str(), ".md" | ".pdf" | ".docx") {
        let shown = if suffix.is_empty() { "none" } else { &suffix };
        return skip_outcome(outcome, format!("unsupported file type ({shown})"), report);
    }
    let meta = match std::fs::metadata(&entry.path) {
        Ok(meta) => meta,
        Err(e) => return skip_outcome(outcome, format!("cannot be read: {e}"), report),
    };
    if meta.len() > INGEST_MAX_FILE_SIZE {
        return skip_outcome(
            outcome,
            format!("file is larger than 10 MiB ({} bytes)", meta.len()),
            report,
        );
    }
    let bytes = match std::fs::read(&entry.path) {
        Ok(bytes) => bytes,
        Err(e) => return skip_outcome(outcome, format!("cannot be read: {e}"), report),
    };

    let raw;
    let format_title_raw;
    if suffix == ".md" {
        match String::from_utf8(bytes) {
            Ok(text) => raw = text,
            Err(_) => return skip_outcome(outcome, "not valid UTF-8", report),
        }
        format_title_raw = None;
    } else {
        format_title_raw = document_title(&suffix, &bytes);
        match convert_document(&suffix, &bytes) {
            Ok(text) => raw = text,
            Err(detail) => {
                let detail = detail
                    .strip_prefix("conversion failed: ")
                    .unwrap_or(&detail);
                let reason = if detail == EMPTY_EXTRACTION {
                    "no extractable text".to_string()
                } else {
                    format!("cannot be converted: {detail}")
                };
                return skip_outcome(outcome, reason, report);
            }
        }
    }

    let text = normalize_text(&raw);
    if text.trim().is_empty() {
        return skip_outcome(outcome, "no extractable text", report);
    }
    // A knowledge document is never stored as written.
    let redact = request.redact || document.is_some();
    let (text, mut redactions) = if redact {
        let (text, counts) = strip_private_data_counted(&text);
        (text, counts.total())
    } else {
        (text, 0)
    };
    if let Some(id) = document {
        return update_document(outcome, id, text, redactions, bundle, conn, report);
    }
    let split = split_passages(&text);
    let stem = entry
        .path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = match split.title.clone() {
        Some(title) => title,
        None => match format_title_raw {
            Some(raw_title) if request.redact => {
                let (title, counts) = strip_private_data_counted(&raw_title);
                redactions += counts.total();
                title
            }
            Some(raw_title) => raw_title,
            None => {
                if stem.is_empty() {
                    entry.rel.clone()
                } else {
                    stem
                }
            }
        },
    };

    let doc_rel = entry.rel.clone();
    let doc_source = entry.path.to_string_lossy().into_owned();
    let derived_id = page_id_for(&doc_rel);
    let action = if let Some(cid) = source_to_id.get(&doc_source).cloned() {
        let same = id_to_concept
            .get(&cid)
            .is_some_and(|concept| concept.body == text);
        if same {
            Action::Unchanged(cid, None)
        } else {
            Action::Write(cid)
        }
    } else if let Some(concept) = id_to_concept.get(&derived_id) {
        if concept.body == text {
            let moved = concept
                .ext_str("doc_source")
                .is_some_and(|recorded| !Path::new(recorded).exists());
            Action::Unchanged(derived_id.clone(), moved.then(|| doc_source.clone()))
        } else {
            let recorded = concept
                .ext_str("doc_source")
                .unwrap_or("another location")
                .to_string();
            Action::Conflict(format!(
                "page id {derived_id} is already imported from {recorded}; \
                 remove it first with cairn wiki remove {derived_id}"
            ))
        }
    } else {
        Action::Write(derived_id.clone())
    };

    let action = match action {
        Action::Conflict(reason) => return skip_outcome(outcome, reason, report),
        Action::Unchanged(cid, now_at) => {
            if let Some(new_source) = &now_at
                && !request.dry_run
                && let Some(concept) = id_to_concept.get_mut(&cid)
            {
                let old_source = concept.ext_str("doc_source").map(String::from);
                set_ext(concept, "doc_source", ys(new_source));
                set_ext(concept, "doc_rel", ys(&doc_rel));
                let mut to_write = concept.clone();
                if let Err(e) = bundle.write_concept(&mut to_write) {
                    return write_failed(outcome, &cid, &e.to_string(), report);
                }
                *concept = to_write;
                if let Some(old) = old_source
                    && source_to_id.get(&old).is_some_and(|mapped| mapped == &cid)
                {
                    source_to_id.remove(&old);
                }
                source_to_id.insert(new_source.clone(), cid.clone());
            }
            if let Some(conn) = conn {
                let to_embed = missing_passages(conn, &cid, &env.model, &split.passages);
                let embedded = embed_and_store(conn, env, &cid, &to_embed);
                report.embedded += embedded;
                touched.push((cid.clone(), split.passages.len()));
                outcome.embedded = embedded;
            }
            report.unchanged += 1;
            outcome.kind = OutcomeKind::Unchanged;
            outcome.page_id = Some(cid);
            outcome.now_at = now_at;
            return (outcome, None);
        }
        Action::Write(cid) => cid,
    };

    let kind = if id_to_concept.contains_key(&action) {
        OutcomeKind::Updated
    } else {
        OutcomeKind::Created
    };
    let Some(conn) = conn else {
        count_imported(report, kind, redactions);
        outcome.kind = kind;
        outcome.page_id = Some(action);
        outcome.passages = split.passages.len();
        outcome.not_indexed = split.not_indexed;
        outcome.redactions = redactions;
        outcome.as_written = !request.redact;
        return (outcome, None);
    };

    if let Err(e) = conn.execute(
        "DELETE FROM document_embeddings WHERE doc_id = ?1",
        rusqlite::params![&action],
    ) {
        return write_failed(outcome, &action, &e.to_string(), report);
    }
    let mut concept = Concept {
        type_: "Document".to_string(),
        title: Some(title.clone()),
        concept_id: action.clone(),
        body: text.clone(),
        ..Concept::default()
    };
    let doc_format = if suffix == ".md" {
        "markdown"
    } else {
        &suffix[1..]
    };
    concept.extensions = vec![
        ("doc_source".to_string(), ys(&doc_source)),
        ("doc_rel".to_string(), ys(&doc_rel)),
        ("doc_format".to_string(), ys(doc_format)),
        ("doc_redacted".to_string(), Yaml::Boolean(request.redact)),
        (
            "doc_passages".to_string(),
            Yaml::Integer(split.passages.len() as i64),
        ),
        ("doc_toc".to_string(), toc_yaml(&split.toc)),
    ];
    if let Some(old) = id_to_concept.get(&action) {
        keep_accepted_links(&mut concept, old);
    }
    if let Err(e) = bundle.write_concept(&mut concept) {
        return write_failed(outcome, &action, &e.to_string(), report);
    }
    id_to_concept.insert(action.clone(), concept);
    source_to_id.insert(doc_source, action.clone());

    let to_embed: Vec<&Passage> = split.passages.iter().collect();
    let embedded = embed_and_store(conn, env, &action, &to_embed);
    touched.push((action.clone(), split.passages.len()));
    count_imported(report, kind, redactions);
    report.embedded += embedded;

    outcome.kind = kind;
    outcome.page_id = Some(action);
    outcome.passages = split.passages.len();
    outcome.embedded = embedded;
    outcome.not_indexed = split.not_indexed;
    outcome.redactions = redactions;
    outcome.as_written = !request.redact;
    (outcome, None)
}

/// Replace the body of a knowledge document; its frontmatter stays.
fn update_document(
    mut outcome: FileOutcome,
    id: &str,
    text: String,
    redactions: usize,
    bundle: &Bundle,
    conn: Option<&Connection>,
    report: &mut ImportReport,
) -> (FileOutcome, Option<String>) {
    let mut concept = match bundle.read_concept(id) {
        Ok(concept) => concept,
        Err(e) => return write_failed(outcome, id, &e.to_string(), report),
    };
    outcome.page_id = Some(id.to_string());
    if normalize_text(&concept.body) == text {
        report.unchanged += 1;
        outcome.kind = OutcomeKind::Unchanged;
        return (outcome, None);
    }
    if let Some(conn) = conn {
        if let Err(e) = delete_doc_vectors(conn, id) {
            return write_failed(outcome, id, &e.to_string(), report);
        }
        concept.concept_id = id.to_string();
        concept.body = text;
        concept.timestamp = None;
        if let Err(e) = bundle.write_concept(&mut concept) {
            return write_failed(outcome, id, &e.to_string(), report);
        }
    }
    count_imported(report, OutcomeKind::Updated, redactions);
    outcome.kind = OutcomeKind::Updated;
    outcome.redactions = redactions;
    (outcome, None)
}

fn count_imported(report: &mut ImportReport, kind: OutcomeKind, redactions: usize) {
    match kind {
        OutcomeKind::Created => report.created += 1,
        _ => report.updated += 1,
    }
    if redactions > 0 {
        report.redactions += redactions;
        report.redacted_documents += 1;
    }
}

fn skip_outcome(
    mut outcome: FileOutcome,
    reason: impl Into<String>,
    report: &mut ImportReport,
) -> (FileOutcome, Option<String>) {
    outcome.reason = Some(reason.into());
    report.skipped += 1;
    (outcome, None)
}

fn write_failed(
    mut outcome: FileOutcome,
    page_id: &str,
    reason: &str,
    report: &mut ImportReport,
) -> (FileOutcome, Option<String>) {
    outcome.kind = OutcomeKind::Failed;
    outcome.page_id = Some(page_id.to_string());
    outcome.reason = Some(format!("store write failed: {reason}"));
    report.failed += 1;
    (outcome, Some(reason.to_string()))
}

impl FileOutcome {
    fn blank() -> Self {
        Self {
            kind: OutcomeKind::Skipped,
            file: String::new(),
            page_id: None,
            passages: 0,
            embedded: 0,
            not_indexed: 0,
            redactions: 0,
            as_written: false,
            now_at: None,
            reason: None,
        }
    }
}

/// One leading byte-order mark, then the blank lines that open the text, are
/// not held by the page (D-010): the text begins at the first content line.
fn normalize_text(text: &str) -> String {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut started = false;
    for line in text.split_inclusive('\n') {
        if !started && line.trim().is_empty() {
            continue;
        }
        started = true;
        out.push_str(line);
    }
    out
}

/// The page id: `wiki/documents/` plus one `slug_segment` per component of the
/// source path under the imported folder, extension dropped.
fn page_id_for(doc_rel: &str) -> String {
    let components: Vec<&str> = doc_rel.split('/').collect();
    let last = components.len().saturating_sub(1);
    let segments: Vec<String> = components
        .iter()
        .enumerate()
        .map(|(position, component)| {
            let text = if position == last {
                Path::new(component)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(component)
            } else {
                component
            };
            slug_segment(text)
        })
        .collect();
    format!("{DOCUMENT_PAGES_PREFIX}{}", segments.join("/"))
}

fn set_ext(concept: &mut Concept, key: &str, value: Yaml) {
    match concept.extensions.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => concept.extensions.push((key.to_string(), value)),
    }
}

fn toc_yaml(toc: &[TocEntry]) -> Yaml {
    Yaml::Array(
        toc.iter()
            .map(|entry| {
                let mut hash = Hash::new();
                hash.insert(ys("level"), Yaml::Integer(i64::from(entry.level)));
                hash.insert(ys("text"), ys(&entry.text));
                Yaml::Hash(hash)
            })
            .collect(),
    )
}

/// The stored text a passage embeds: the heading path (cut at 512 characters),
/// a newline, and the passage text.
fn embedded_text(passage: &Passage) -> String {
    let path: String = passage.heading_path.chars().take(512).collect();
    if path.is_empty() {
        passage.text.clone()
    } else {
        format!("{path}\n{}", passage.text)
    }
}

/// `embed_query` over a batch, dispatched the same way: hash, server or native
/// transport; the caller checks `Unavailable` first.
fn embed_passages(env: &SemanticEnv, texts: &[String]) -> Result<(Vec<Vec<u8>>, usize), String> {
    match env.backend {
        EffectiveBackend::Hash => {
            let blobs: Vec<Vec<u8>> = texts
                .iter()
                .map(|text| {
                    let vector = hash_vec(text);
                    let floats: Vec<f32> = vector.iter().map(|value| *value as f32).collect();
                    floats_to_blob(&floats)
                })
                .collect();
            Ok((blobs, DEFAULT_DIM))
        }
        EffectiveBackend::Server => {
            let base = env
                .server_base_url
                .clone()
                .ok_or_else(|| "server backend resolved without a base URL".to_string())?;
            server_embed(texts, &base, &server_model(), env.server_api_key.as_deref())
        }
        EffectiveBackend::Native => native_embed_texts(texts, EMBED_BATCH),
        EffectiveBackend::Unavailable => Err("embedding backend unavailable".to_string()),
    }
}

/// Passage-index rows the page already carries under `model` and [`SPLIT_VER`].
fn stored_indexes(conn: &Connection, page_id: &str, model: &str) -> HashSet<i64> {
    let mut out = HashSet::new();
    let mut stmt = match conn.prepare(
        "SELECT passage_index FROM document_embeddings \
         WHERE doc_id = ?1 AND model = ?2 AND split_ver = ?3",
    ) {
        Ok(stmt) => stmt,
        Err(_) => return out,
    };
    if let Ok(rows) = stmt.query_map(rusqlite::params![page_id, model, SPLIT_VER], |row| {
        row.get::<_, i64>(0)
    }) {
        out.extend(rows.flatten());
    }
    out
}

fn missing_passages<'a>(
    conn: &Connection,
    page_id: &str,
    model: &str,
    passages: &'a [Passage],
) -> Vec<&'a Passage> {
    let existing = stored_indexes(conn, page_id, model);
    passages
        .iter()
        .filter(|passage| !existing.contains(&(passage.index as i64)))
        .collect()
}

/// Which passages of the stored pages lack a vector under `model`.
pub fn passage_backlog(conn: &Connection, bundle: &Bundle, model: &str) -> PassageBacklog {
    let mut backlog = PassageBacklog::default();
    for cid in bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX)) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let passages = split_passages(&concept.body).passages;
        let missing = missing_passages(conn, &cid, model, &passages);
        backlog.up_to_date += passages.len() - missing.len();
        backlog
            .pending
            .extend(missing.into_iter().map(|passage| PendingPassage {
                page_id: cid.clone(),
                index: passage.index,
                text: embedded_text(passage),
            }));
    }
    backlog
}

/// The text each passage of the stored page embeds, by index; none for an unreadable page.
pub fn passage_texts(bundle: &Bundle, page_id: &str) -> HashMap<usize, String> {
    let Ok(concept) = bundle.read_concept(page_id) else {
        return HashMap::new();
    };
    let passages = split_passages(&concept.body).passages;
    passages
        .iter()
        .map(|passage| (passage.index, embedded_text(passage)))
        .collect()
}

/// Store one passage's vector, given as little-endian `f32` values.
pub fn store_passage_vector(
    conn: &Connection,
    model: &str,
    page_id: &str,
    index: usize,
    vector: &[u8],
) -> Result<(), String> {
    let dim = vector.len() / size_of::<f32>();
    conn.execute(
        "INSERT OR REPLACE INTO document_embeddings \
         (doc_id, passage_index, model, dim, vec, split_ver, embedded_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            page_id,
            index as i64,
            model,
            dim as i64,
            vector,
            SPLIT_VER,
            iso_utc_now()
        ],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn count_stored_vectors(conn: &Connection, page_id: &str, model: &str, kept: usize) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM document_embeddings \
         WHERE doc_id = ?1 AND model = ?2 AND split_ver = ?3 AND passage_index < ?4",
        rusqlite::params![page_id, model, SPLIT_VER, kept as i64],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count as usize)
    .unwrap_or(0)
}

/// Embed `to_embed` in batches of 32, each batch's inserts committing in one
/// transaction; the count covers only rows that actually stored, and a backend
/// failure leaves the remaining passages awaiting embedding.
fn embed_and_store(
    conn: &Connection,
    env: &SemanticEnv,
    page_id: &str,
    to_embed: &[&Passage],
) -> usize {
    if env.backend == EffectiveBackend::Unavailable {
        return 0;
    }
    let mut embedded = 0;
    for batch in to_embed.chunks(EMBED_BATCH) {
        let texts: Vec<String> = batch.iter().map(|passage| embedded_text(passage)).collect();
        let Ok((blobs, _)) = embed_passages(env, &texts) else {
            break;
        };
        let Ok(tx) = conn.unchecked_transaction() else {
            break;
        };
        let mut stored = 0;
        for (passage, blob) in batch.iter().zip(&blobs) {
            if store_passage_vector(&tx, &env.model, page_id, passage.index, blob).is_err() {
                break;
            }
            stored += 1;
        }
        if tx.commit().is_ok() {
            embedded += stored;
        }
    }
    embedded
}

/// Delete vectors whose page file is gone and count them. Only a file confirmed missing
/// counts as gone: a listing or resolution failure keeps the row.
pub fn reap_orphan_vectors(conn: &Connection, bundle: &Bundle) -> Result<usize, String> {
    let doc_ids: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT DISTINCT doc_id FROM document_embeddings")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let mut orphaned = Vec::new();
    for doc_id in &doc_ids {
        let Ok(path) = bundle.concept_file(doc_id) else {
            continue;
        };
        if !path.exists() {
            orphaned.push(doc_id.clone());
        }
    }
    if orphaned.is_empty() {
        return Ok(0);
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut removed = 0;
    for doc_id in &orphaned {
        removed += tx
            .execute(
                "DELETE FROM document_embeddings WHERE doc_id = ?1",
                rusqlite::params![doc_id],
            )
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(removed)
}

/// Remove one document page: its vectors first, then its file; an unknown id
/// removes nothing (FR-007, D-005).
pub fn remove_document(
    conn: &Connection,
    bundle: &Bundle,
    page_id: &str,
) -> Result<RemovedPage, ToolError> {
    let _lock = bundle.lock()?;
    if !super::id_stays_in_document_area(page_id) {
        return Err(ToolError(format!("no document page with id '{page_id}'.")));
    }
    let concept = match bundle.read_concept(page_id) {
        Ok(concept) => concept,
        Err(_) => return Err(ToolError(format!("no document page with id '{page_id}'."))),
    };
    let passages = concept
        .ext_f64("doc_passages")
        .map(|value| value as usize)
        .unwrap_or_else(|| split_passages(&concept.body).passages.len());
    conn.execute(
        "DELETE FROM document_embeddings WHERE doc_id = ?1",
        rusqlite::params![page_id],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    let path = bundle.concept_file(page_id)?;
    std::fs::remove_file(&path).map_err(|e| ToolError(format!("{}: {e}", path.display())))?;
    Ok(RemovedPage {
        page_id: page_id.to_string(),
        passages,
    })
}

/// Page, passage, awaiting-embedding and as-written counts for `cairn wiki
/// status` (FR-020); the model is read without probing any backend.
pub fn document_status(conn: &Connection, bundle: &Bundle) -> Result<DocumentStatus, ToolError> {
    let ids = bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX));
    let model = configured_embed_model();
    let mut status = DocumentStatus {
        pages: ids.len(),
        ..DocumentStatus::default()
    };
    for cid in &ids {
        let Ok(concept) = bundle.read_concept(cid) else {
            continue;
        };
        if concept.ext_bool("doc_redacted") == Some(false) {
            status.as_written += 1;
        }
        let kept = split_passages(&concept.body).passages.len();
        status.passages += kept;
        let embedded = count_stored_vectors(conn, cid, &model, kept);
        status.awaiting += kept.saturating_sub(embedded);
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ids_derive_from_the_path_and_never_from_the_extension() {
        assert_eq!(page_id_for("sub/report.md"), "wiki/documents/sub/report");
        assert_eq!(page_id_for("notes.PDF"), "wiki/documents/notes");
        assert_eq!(page_id_for("plain"), "wiki/documents/plain");
    }

    #[test]
    fn normalize_text_drops_the_byte_order_mark_and_opening_blank_lines() {
        assert_eq!(normalize_text("\u{FEFF}\r\n\r\ncontent\n"), "content\n");
        assert_eq!(normalize_text("first\n"), "first\n");
        assert_eq!(normalize_text("\n\n   \n"), "");
    }

    #[test]
    fn backlog_lists_the_passages_without_a_current_vector() {
        let dir = tempfile::tempdir().expect("temp dir");
        let bundle = Bundle::new(dir.path().join("bundle"));
        let page = "wiki/documents/guide";
        let mut concept = Concept {
            type_: "Document".to_string(),
            concept_id: page.to_string(),
            body: "# Guide\nintro\n## One\nfirst\n## Two\nsecond\n".to_string(),
            ..Concept::default()
        };
        bundle.write_concept(&mut concept).expect("page");
        let conn =
            cairn_store::schema::open_initialized(&dir.path().join("store.kg")).expect("store");
        store_passage_vector(&conn, "current", page, 0, &[0u8; 8]).expect("current vector");
        store_passage_vector(&conn, "earlier", page, 1, &[0u8; 8]).expect("other model");
        store_passage_vector(&conn, "current", page, 2, &[0u8; 8]).expect("vector");
        conn.execute(
            "UPDATE document_embeddings SET split_ver = split_ver - 1 WHERE passage_index = 2",
            [],
        )
        .expect("age the split");

        let backlog = passage_backlog(&conn, &bundle, "current");
        assert_eq!(backlog.up_to_date, 1);
        let pending: Vec<(&str, usize, &str)> = backlog
            .pending
            .iter()
            .map(|p| (p.page_id.as_str(), p.index, p.text.as_str()))
            .collect();
        assert_eq!(pending, [(page, 1, "One\nfirst"), (page, 2, "Two\nsecond")]);

        for passage in &backlog.pending {
            store_passage_vector(&conn, "current", page, passage.index, &[0u8; 8]).expect("store");
        }
        let after = passage_backlog(&conn, &bundle, "current");
        assert_eq!((after.pending.len(), after.up_to_date), (0, 3));
        let dims: i64 = conn
            .query_row(
                "SELECT SUM(dim) FROM document_embeddings WHERE model = 'current'",
                [],
                |row| row.get(0),
            )
            .expect("dims");
        assert_eq!(dims, 6, "two values per eight-byte vector");
    }

    #[cfg(unix)]
    fn vector_row(conn: &Connection, doc_id: &str) {
        conn.execute(
            "INSERT INTO document_embeddings \
             (doc_id, passage_index, model, dim, vec, split_ver, embedded_at) \
             VALUES (?1, 0, 'hash', 1, ?2, 1, '2026-01-01T00:00:00Z')",
            rusqlite::params![doc_id, vec![0u8]],
        )
        .expect("insert vector row");
    }

    #[cfg(unix)]
    fn stored_rows(conn: &Connection, doc_id: &str) -> usize {
        conn.query_row(
            "SELECT COUNT(*) FROM document_embeddings WHERE doc_id = ?1",
            rusqlite::params![doc_id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0) as usize
    }

    #[cfg(unix)]
    #[test]
    fn reap_keeps_rows_whose_page_file_is_not_confirmed_missing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let bundle = Bundle::new(dir.path().join("bundle"));
        let pages = bundle.root.join("wiki/documents");
        std::fs::create_dir_all(pages.join("sub")).expect("pages tree");
        std::fs::write(pages.join("kept.md"), "kept\n").expect("kept page");
        std::fs::write(pages.join("sub/locked.md"), "locked\n").expect("locked page");
        std::fs::set_permissions(
            pages.join("sub"),
            std::os::unix::fs::PermissionsExt::from_mode(0o300),
        )
        .expect("deny listing of the sub directory");
        let conn =
            cairn_store::schema::open_initialized(&dir.path().join("store.kg")).expect("store");
        for doc_id in [
            "wiki/documents/kept",
            "wiki/documents/sub/locked",
            "wiki/documents/gone-a",
            "wiki/documents/gone-b",
            "wiki/documents/../../../elsewhere",
        ] {
            vector_row(&conn, doc_id);
        }
        store_passage_vector(&conn, "hash", "wiki/documents/gone-a", 1, &[0u8; 4])
            .expect("second passage");
        let removed = reap_orphan_vectors(&conn, &bundle).expect("reap");
        assert_eq!(removed, 3, "vectors are counted, not pages");
        assert_eq!(stored_rows(&conn, "wiki/documents/kept"), 1);
        assert_eq!(
            stored_rows(&conn, "wiki/documents/sub/locked"),
            1,
            "a page the listing cannot see is kept"
        );
        assert_eq!(
            stored_rows(&conn, "wiki/documents/../../../elsewhere"),
            1,
            "a page id that cannot resolve is kept"
        );
        assert_eq!(
            stored_rows(&conn, "wiki/documents/gone-a"),
            0,
            "a confirmed-missing page is reaped"
        );
        assert_eq!(stored_rows(&conn, "wiki/documents/gone-b"), 0);
    }
}
