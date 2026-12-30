//! Outbox staging, manifest rows, and the staged ingest run.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yaml_rust2::Yaml;

use crate::textfmt::repr_single_quoted;
use crate::tools_km::{
    self, Bundle, Concept, doc_type_slug, normalize_relationships, strip_private_data,
};

use super::adapters::{
    CONVERT_SUFFIXES, CONVERTED_ORIGIN, DEFAULT_DOC_DIRS, FED_ORIGIN, FED_REPO, SourcedDoc,
    fed_binary_docs, fed_markdown_docs, repo_scan_docs,
};
use super::adr::detect_supersede_relationships;
use super::classify::{Classification, classify_doc};
use super::config::{IngestConfig, load_ingest_config};
use super::identity::{DocIdentity, build_identity};
use super::parse::{ParsedDoc, parse_source_doc, ys, ystr};
use super::pointers::extract_relationships;

pub const MANIFEST_NAME: &str = "manifest.json";

/// One source document ready to stage.
pub struct StagedEntry {
    pub repo: String,
    pub relpath: String,
    pub origin: String,
    pub parsed: ParsedDoc,
    pub classification: Classification,
    pub identity: DocIdentity,
}

/// One staged manifest row.
#[derive(Debug, Clone)]
pub struct StagedRow {
    pub concept_id: String,
    pub title: String,
    pub doc_type: String,
    pub doc_status: String,
    pub tags: Vec<String>,
    pub description: String,
    pub resource: String,
    pub affects_repos: Vec<String>,
    pub affects_modules: Vec<String>,
    pub origin: String,
    pub repo: String,
    pub source_path: String,
    pub body: String,
    pub staged_path: String,
    pub relationships: Vec<Yaml>,
}

/// One skipped manifest row.
#[derive(Debug, Clone)]
pub struct SkippedRow {
    pub source_path: String,
    pub skip: String,
}

/// The parsed staging manifest.
#[derive(Debug, Clone)]
pub struct IngestManifest {
    pub workspace: PathBuf,
    pub accepted: usize,
    pub skipped: usize,
    pub rows: Vec<ManifestRow>,
}

#[derive(Debug, Clone)]
pub enum ManifestRow {
    Skipped(SkippedRow),
    Staged(Box<StagedRow>),
}

fn bump_count(counts: &mut Vec<(String, usize)>, key: &str) {
    match counts.iter_mut().find(|(k, _)| k == key) {
        Some((_, n)) => *n += 1,
        None => counts.push((key.to_string(), 1)),
    }
}

fn source_path_of(entry: &StagedEntry) -> String {
    format!("{}/{}", entry.repo, entry.relpath)
}

fn merged_tags(base: &[String], extra: &[String]) -> Vec<String> {
    let mut merged = base.to_vec();
    for tag in extra {
        if !merged.contains(tag) {
            merged.push(tag.clone());
        }
    }
    merged
}

/// Absolute lenient resolution: a relative `path` is anchored at the current directory first.
fn absolute_resolve_lenient(path: &Path) -> PathBuf {
    tools_km::resolve_lenient(&cairn_store::paths::resolve_path(path))
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn validate_outbox_path(
    outbox_dir: &Path,
    workspace: &Path,
    files: &[PathBuf],
    dirs: &[PathBuf],
    repos: &[PathBuf],
) -> Result<(), String> {
    let outbox_abs = absolute_resolve_lenient(outbox_dir);
    if outbox_abs
        .file_name()
        .is_some_and(|n| n == std::ffi::OsStr::new(".knowledge"))
        || outbox_abs.join(".okf.lock").exists()
        || paths_overlap(
            &outbox_abs,
            &absolute_resolve_lenient(&workspace.join(".knowledge")),
        )
    {
        return Err(format!(
            "Outbox path '{}' overlaps a live knowledge bundle",
            outbox_dir.display()
        ));
    }
    if let Some(env_knowledge) = std::env::var_os("CAIRN_KNOWLEDGE").filter(|v| !v.is_empty())
        && paths_overlap(
            &outbox_abs,
            &absolute_resolve_lenient(Path::new(&env_knowledge)),
        )
    {
        return Err(format!(
            "Outbox path '{}' overlaps CAIRN_KNOWLEDGE",
            outbox_dir.display()
        ));
    }
    for dir in dirs {
        if paths_overlap(&outbox_abs, &absolute_resolve_lenient(dir)) {
            return Err(format!(
                "Outbox path '{}' overlaps source directory '{}'",
                outbox_dir.display(),
                dir.display()
            ));
        }
    }
    for file in files {
        let file_abs = absolute_resolve_lenient(file);
        if paths_overlap(&outbox_abs, &file_abs) {
            return Err(format!(
                "Outbox path '{}' overlaps source file '{}'",
                outbox_dir.display(),
                file.display()
            ));
        }
    }
    for repo in repos {
        let repo_abs = absolute_resolve_lenient(repo);
        let overlaps_doc_dir = DEFAULT_DOC_DIRS
            .iter()
            .any(|doc_dir| paths_overlap(&outbox_abs, &repo_abs.join(doc_dir)));
        if outbox_abs == repo_abs || repo_abs.starts_with(&outbox_abs) || overlaps_doc_dir {
            return Err(format!(
                "Outbox path '{}' overlaps repository source '{}'",
                outbox_dir.display(),
                repo.display()
            ));
        }
    }
    Ok(())
}

/// Remove stale `.md` files and empty directories under a previously staged
/// outbox's `knowledge/`; an outbox without a manifest is left alone.
fn prune_stale_outbox(outbox_dir: &Path, keep: &HashSet<PathBuf>) {
    if !outbox_dir.join(MANIFEST_NAME).is_file() {
        return;
    }
    let knowledge_dir = outbox_dir.join("knowledge");
    if !knowledge_dir.is_dir() {
        return;
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut stack = vec![knowledge_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let p = entry.path();
            if ft.is_dir() {
                dirs.push(p.clone());
                stack.push(p);
            } else if ft.is_file() && p.extension().is_some_and(|e| e == "md") {
                let norm = absolute_resolve_lenient(&p);
                if !keep.contains(&norm) {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for dir in dirs {
        let _ = std::fs::remove_dir(&dir);
    }
}

fn discover_existing_bundle(workspace: &Path) -> Option<Bundle> {
    if let Some(env_path) = std::env::var_os("CAIRN_KNOWLEDGE").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(env_path);
        if path.is_dir() {
            return Some(Bundle::new(path));
        }
    }
    let local = workspace.join(".knowledge");
    if local.is_dir() {
        return Some(Bundle::new(local));
    }
    None
}

/// Stage a deterministic OKF outbox and return its manifest.
fn stage_outbox_with_bundle(
    entries: Vec<StagedEntry>,
    outbox_dir: &Path,
    existing_bundle: Option<&Bundle>,
) -> Result<IngestManifest, String> {
    std::fs::create_dir_all(outbox_dir).map_err(|e| e.to_string())?;
    let detected = detect_supersede_relationships(&entries, existing_bundle);
    let mut sorted = entries;
    sorted.sort_by(|a, b| (&a.repo, &a.relpath).cmp(&(&b.repo, &b.relpath)));

    let mut rows: Vec<ManifestRow> = Vec::new();
    let mut by_type: Vec<(String, usize)> = Vec::new();
    let mut by_repo: Vec<(String, usize)> = Vec::new();
    let mut accepted = 0usize;
    let mut skipped = 0usize;
    let mut staged_files: HashSet<PathBuf> = HashSet::new();
    for entry in &sorted {
        let source_path = source_path_of(entry);
        if entry.classification.skip_reason.is_some() {
            rows.push(ManifestRow::Skipped(SkippedRow {
                source_path,
                skip: entry.classification.skip_reason.clone().unwrap_or_default(),
            }));
            skipped += 1;
            continue;
        }
        let detected_rels = detected
            .get(&(entry.repo.clone(), entry.relpath.clone()))
            .cloned()
            .unwrap_or_default();
        let staged = stage_document(entry, &source_path, outbox_dir, &detected_rels)?;
        staged_files.insert(absolute_resolve_lenient(
            &outbox_dir.join(&staged.staged_path),
        ));
        bump_count(&mut by_type, &staged.doc_type);
        bump_count(&mut by_repo, &staged.repo);
        rows.push(ManifestRow::Staged(Box::new(staged)));
        accepted += 1;
    }
    prune_stale_outbox(outbox_dir, &staged_files);

    let count_object = |counts: &[(String, usize)]| -> serde_json::Map<String, Value> {
        counts.iter().map(|(k, v)| (k.clone(), json!(v))).collect()
    };
    let manifest = json!({
        "version": 1,
        "generated_at": tools_km::iso_utc_micros(),
        "workspace": outbox_dir.to_string_lossy(),
        "counts": {
            "accepted": accepted,
            "skipped": skipped,
            "by_type": Value::Object(count_object(&by_type)),
            "by_repo": Value::Object(count_object(&by_repo)),
        },
        "rows": rows.iter().map(row_json).collect::<Vec<_>>(),
    });
    let serialized = format!(
        "{}\n",
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?
    );
    tools_km::write_file_atomic(&outbox_dir.join(MANIFEST_NAME), serialized.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(IngestManifest {
        workspace: outbox_dir.to_path_buf(),
        accepted,
        skipped,
        rows,
    })
}

fn row_json(row: &ManifestRow) -> Value {
    match row {
        ManifestRow::Skipped(s) => json!({
            "source_path": s.source_path,
            "skip": s.skip,
        }),
        ManifestRow::Staged(s) => {
            let mut obj = serde_json::Map::new();
            obj.insert("concept_id".into(), json!(s.concept_id));
            obj.insert("title".into(), json!(s.title));
            obj.insert("doc_type".into(), json!(s.doc_type));
            obj.insert("doc_status".into(), json!(s.doc_status));
            obj.insert("tags".into(), json!(s.tags));
            obj.insert("description".into(), json!(s.description));
            obj.insert("resource".into(), json!(s.resource));
            obj.insert("affects_repos".into(), json!(s.affects_repos));
            obj.insert("affects_modules".into(), json!(s.affects_modules));
            obj.insert("origin".into(), json!(s.origin));
            obj.insert("repo".into(), json!(s.repo));
            obj.insert("source_path".into(), json!(s.source_path));
            obj.insert("body".into(), json!(s.body));
            obj.insert("staged_path".into(), json!(s.staged_path));
            if !s.relationships.is_empty() {
                obj.insert("relationships".into(), relationships_json(&s.relationships));
            }
            Value::Object(obj)
        }
    }
}

fn relationships_json(entries: &[Yaml]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| match e {
                Yaml::Hash(h) => {
                    let mut obj = serde_json::Map::new();
                    for (k, v) in h {
                        let key = ystr(Some(k)).unwrap_or_default();
                        obj.insert(key, yaml_to_json(v));
                    }
                    Value::Object(obj)
                }
                other => yaml_to_json(other),
            })
            .collect(),
    )
}

fn yaml_to_json(v: &Yaml) -> Value {
    match v {
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Real(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        Yaml::Integer(i) => Value::from(*i),
        Yaml::Boolean(b) => Value::from(*b),
        Yaml::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        Yaml::Hash(h) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in h {
                obj.insert(ystr(Some(k)).unwrap_or_default(), yaml_to_json(v));
            }
            Value::Object(obj)
        }
        _ => Value::Null,
    }
}

fn stage_document(
    entry: &StagedEntry,
    source_path: &str,
    outbox_dir: &Path,
    detected: &[Yaml],
) -> Result<StagedRow, String> {
    let doc_type = doc_type_slug(&entry.classification.doc_type);
    let doc_status = entry.classification.doc_status.clone();
    let identity = &entry.identity;
    let title = strip_private_data(&identity.title);
    let concept_id = tools_km::doc_concept_id(&title, &doc_type, Some(&identity.slug));
    let staged_path = format!("{concept_id}.md");
    let description = strip_private_data(&identity.description);
    let stripped_body = entry.parsed.body.trim_end();
    let body = if stripped_body.is_empty() {
        format!("Source: {source_path}\n")
    } else {
        format!("{stripped_body}\n\nSource: {source_path}\n")
    };
    let body = strip_private_data(&body);
    let tags = merged_tags(&identity.tags, &entry.classification.extra_tags);
    let relationships = normalize_relationships(Some(&Yaml::Array(
        extract_relationships(&entry.parsed.extensions)
            .into_iter()
            .chain(detected.iter().cloned())
            .collect(),
    )));
    let mut extensions: Vec<(String, Yaml)> = vec![
        ("tier".into(), ys("asserted")),
        ("doc_status".into(), ys(&doc_status)),
        ("doc_source".into(), ys("imported")),
        (
            "affects_modules".into(),
            str_list_yaml(&identity.affects_modules),
        ),
        (
            "affects_repos".into(),
            str_list_yaml(&identity.affects_repos),
        ),
    ];
    if !relationships.is_empty() {
        extensions.push(("relates_to".into(), Yaml::Array(relationships.clone())));
    }
    let concept = Concept {
        type_: format!("Knowledge-{doc_type}"),
        title: Some(title.clone()),
        description: Some(description.clone()),
        resource: Some(source_path.to_string()),
        tags: tags.clone(),
        concept_id: concept_id.clone(),
        body: body.clone(),
        extensions,
        ..Default::default()
    };
    let staged_file = outbox_dir.join(&staged_path);
    concept.to_file(&staged_file).map_err(|e| e.to_string())?;
    let staged_back = Concept::from_file(&staged_file).map_err(|e| e.to_string())?;
    let expected_type = format!("Knowledge-{doc_type}");
    if staged_back.title != Some(title.clone()) || staged_back.type_ != expected_type {
        return Err(format!(
            "staging cross-check failed for {staged_path}: expected title={} type={}, staged \
             title={} type={}",
            repr_single_quoted(&title),
            repr_single_quoted(&expected_type),
            repr_single_quoted(staged_back.title.as_deref().unwrap_or("None")),
            repr_single_quoted(&staged_back.type_)
        ));
    }
    Ok(StagedRow {
        concept_id,
        title,
        doc_type,
        doc_status,
        tags,
        description,
        resource: source_path.to_string(),
        affects_repos: identity.affects_repos.clone(),
        affects_modules: identity.affects_modules.clone(),
        origin: entry.origin.clone(),
        repo: entry.repo.clone(),
        source_path: source_path.to_string(),
        body,
        staged_path,
        relationships,
    })
}

fn str_list_yaml(items: &[String]) -> Yaml {
    Yaml::Array(items.iter().map(|i| ys(i.clone())).collect())
}

/// Stage fed and scanned documents without touching the knowledge store; resolves ADR pointers
/// against the bundle the caller names, else one found from the environment or the workspace.
pub fn run_ingest(
    workspace: &Path,
    files: &[PathBuf],
    dirs: &[PathBuf],
    repos: &[PathBuf],
    outbox: Option<&Path>,
    include_drafts: bool,
) -> Result<IngestManifest, String> {
    let existing_bundle = discover_existing_bundle(workspace);
    run_ingest_with_bundle(
        workspace,
        files,
        dirs,
        repos,
        outbox,
        include_drafts,
        existing_bundle.as_ref(),
    )
}

/// `run_ingest` with the existing bundle given by the caller; `None` resolves ADR pointers against nothing.
pub fn run_ingest_with_bundle(
    workspace: &Path,
    files: &[PathBuf],
    dirs: &[PathBuf],
    repos: &[PathBuf],
    outbox: Option<&Path>,
    include_drafts: bool,
    existing_bundle: Option<&Bundle>,
) -> Result<IngestManifest, String> {
    let overrides = load_ingest_config(workspace);
    let outbox_dir = outbox
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workspace.join(".cairn").join("ingest-outbox"));
    validate_outbox_path(&outbox_dir, workspace, files, dirs, repos)?;
    let (docs, scan_skips) = sourced(workspace, files, dirs, repos, &overrides)?;
    let mut seen_slugs: HashSet<String> = HashSet::new();
    let mut entries: Vec<StagedEntry> = Vec::new();
    let mut sorted_docs = docs;
    sorted_docs.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    for (repo, relpath, text, origin) in sorted_docs {
        let parsed = parse_source_doc(&text);
        let mut classification = classify_doc(&parsed, &relpath, include_drafts, &overrides);
        apply_fed_tag(&origin, &parsed, &mut classification);
        let identity = build_identity(&repo, &relpath, &parsed, Some(&mut seen_slugs));
        entries.push(StagedEntry {
            repo,
            relpath,
            origin,
            parsed,
            classification,
            identity,
        });
    }
    for (repo, relpath, reason) in scan_skips {
        let identity = build_identity(&repo, &relpath, &ParsedDoc::default(), None);
        entries.push(StagedEntry {
            origin: repo.clone(),
            relpath,
            parsed: ParsedDoc::default(),
            classification: Classification {
                doc_type: "spec".to_string(),
                doc_status: "active".to_string(),
                extra_tags: Vec::new(),
                skip_reason: Some(reason),
            },
            identity,
            repo,
        });
    }
    stage_outbox_with_bundle(entries, &outbox_dir, existing_bundle)
}

/// Scan-level skips as (repo, relpath, reason) triples.
type ScanSkip = (String, String, String);

fn sourced(
    workspace: &Path,
    files: &[PathBuf],
    dirs: &[PathBuf],
    repos: &[PathBuf],
    overrides: &IngestConfig,
) -> Result<(Vec<SourcedDoc>, Vec<ScanSkip>), String> {
    let suffix_of = |p: &Path| {
        p.extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
    };
    let binary: Vec<PathBuf> = files
        .iter()
        .filter(|p| suffix_of(p).is_some_and(|s| CONVERT_SUFFIXES.contains(&s.as_str())))
        .cloned()
        .collect();
    let markdown: Vec<PathBuf> = files
        .iter()
        .filter(|p| !binary.contains(p))
        .cloned()
        .collect();

    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let (mut docs, skips) = fed_markdown_docs(
        &[markdown, dirs.to_vec()].concat(),
        Some(workspace),
        &mut seen_files,
    )?;
    let mut scan_skips: Vec<ScanSkip> = skips
        .into_iter()
        .map(|(relpath, reason)| (FED_REPO.to_string(), relpath, reason))
        .collect();
    if !binary.is_empty() {
        let (bin_docs, bin_skips) = fed_binary_docs(&binary, Some(workspace), &mut seen_files)?;
        docs.extend(bin_docs);
        scan_skips.extend(
            bin_skips
                .into_iter()
                .map(|(relpath, reason)| (FED_REPO.to_string(), relpath, reason)),
        );
    }
    for repo_root in repos {
        let (repo_name, repo_docs, repo_skips) = repo_scan_docs(
            repo_root,
            &overrides.skip_add,
            &overrides.skip_disable,
            &mut seen_files,
        )?;
        docs.extend(repo_docs);
        scan_skips.extend(
            repo_skips
                .into_iter()
                .map(|(relpath, reason)| (repo_name.clone(), relpath, reason)),
        );
    }
    Ok((docs, scan_skips))
}

/// Origin tags: status-less fed docs get `fed`; converted get `converted`.
fn apply_fed_tag(origin: &str, parsed: &ParsedDoc, classification: &mut Classification) {
    if origin == CONVERTED_ORIGIN {
        if !classification
            .extra_tags
            .iter()
            .any(|t| t == CONVERTED_ORIGIN)
        {
            classification.extra_tags.push(CONVERTED_ORIGIN.to_string());
        }
        return;
    }
    if origin != FED_ORIGIN || parsed.status.is_some() {
        return;
    }
    if !classification.extra_tags.iter().any(|t| t == FED_ORIGIN) {
        classification.extra_tags.push(FED_ORIGIN.to_string());
    }
}
