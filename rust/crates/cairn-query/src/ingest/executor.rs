//! Approved-run executor: write, rollback, embed, link, and dangling-pointer prediction.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yaml_rust2::Yaml;

use crate::entry_links::update::{Computed, Mode, Obstacle, Unlinked, update};
use crate::tools_km::{
    self, Bundle, ToolError, check_bundle, extract_file_refs, extract_symbol_refs, file_exists,
    list_documents, normalize_doc_id, normalize_relationships, search_knowledge_docs,
    strip_private_data, symbol_exists,
};

use super::adr::{
    adr_number_from_relpath, dir_of, existing_adr_numbers, extract_adr_refs, lookup_adr_number,
    rel_entry, staged_slug,
};
use super::parse::ys;
use super::pointers::{DanglingPointer, StagedPointerRow, dangling_manifest_pointers};
use super::staging::{IngestManifest, ManifestRow, StagedRow};

/// Refs verified against the graph: files before symbols.
pub fn resolve_doc_refs(conn: &Connection, body: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for ref_ in extract_file_refs(body) {
        if file_exists(conn, &ref_).unwrap_or(false) {
            entries.push((ref_, "file".to_string()));
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    for ref_ in extract_symbol_refs(body) {
        if seen.insert(ref_.clone()) && symbol_exists(conn, &ref_).unwrap_or(false) {
            entries.push((ref_, "symbol".to_string()));
        }
    }
    entries
}

/// The approved-run report; each verify leg is a named boolean/count.
#[derive(Debug, Clone)]
pub struct ExecutorReport {
    pub written: Vec<String>,
    pub embedded: Option<usize>,
    pub accepted: usize,
    pub skipped: usize,
    pub index_edges: usize,
    pub index_doc_refs: usize,
    pub verified_refs: usize,
    pub doc_link_tasks: usize,
    pub dangling_pointers: Vec<DanglingPointer>,
    pub embed_error: Option<String>,
    pub store_count: usize,
    pub expected_count: usize,
    pub count_ok: bool,
    pub smoke_search_hit: bool,
    pub validate_ok: bool,
    pub validate_errors: usize,
    pub validate_message: String,
}

/// One knowledge-embed pass over the bundle (CLI-supplied backend).
pub type EmbedPass = dyn Fn(&Connection, &Bundle) -> Result<usize, String>;

fn adr_numbers_for_manifest(
    bundle: &Bundle,
    accepted: &[&StagedRow],
) -> HashMap<(String, String, String), String> {
    let mut numbers: HashMap<(String, String, String), String> = HashMap::new();
    let mut sorted: Vec<&StagedRow> = accepted.to_vec();
    sorted.sort_by(|a, b| (&a.repo, &a.source_path).cmp(&(&b.repo, &b.source_path)));
    for row in sorted {
        let relpath = row
            .source_path
            .split_once('/')
            .map(|(_, r)| r)
            .unwrap_or(&row.source_path);
        if let Some(num) = adr_number_from_relpath(relpath) {
            numbers
                .entry((row.repo.clone(), dir_of(relpath), num))
                .or_insert_with(|| row.concept_id.clone());
        }
    }
    for (key, cid) in existing_adr_numbers(bundle) {
        numbers.entry(key).or_insert(cid);
    }
    numbers
}

/// Resolve ADR supersede refs in `row` against `numbers`; return added edges and dangling pointers.
fn resolve_row_adr_refs(
    row: &StagedRow,
    self_id: &str,
    numbers: &HashMap<(String, String, String), String>,
) -> (Vec<Yaml>, Vec<DanglingPointer>) {
    let relpath = row
        .source_path
        .split_once('/')
        .map(|(_, r)| r)
        .unwrap_or(&row.source_path);
    let dir = dir_of(relpath);
    let mut resolved = Vec::new();
    let mut dangling = Vec::new();
    for (target, forward) in extract_adr_refs(&row.body) {
        match lookup_adr_number(numbers, &row.repo, &dir, &target) {
            Ok(Some(target_id)) if target_id != self_id => {
                let relation = if forward {
                    "supersedes"
                } else {
                    "superseded-by"
                };
                resolved.push(rel_entry(&target_id, relation));
            }
            Ok(Some(_)) => {}
            Ok(None) => dangling.push(DanglingPointer {
                doc_id: self_id.to_string(),
                concept_id: format!("adr-{target}"),
                candidates: None,
            }),
            Err(candidates) => dangling.push(DanglingPointer {
                doc_id: self_id.to_string(),
                concept_id: format!("adr-{target}"),
                candidates: Some(candidates),
            }),
        }
    }
    (resolved, dangling)
}

/// A file's current bytes for rollback: `None` when absent, any other read failure is an error.
fn read_for_backup(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot back up '{}': {e}", path.display())),
    }
}

/// Queue `path` for rollback with its current bytes; `None` records an absent file.
fn record_backup(
    backups: &mut Vec<(PathBuf, Option<Vec<u8>>)>,
    seen_paths: &mut HashSet<PathBuf>,
    path: PathBuf,
) -> Result<(), String> {
    if seen_paths.insert(path.clone()) {
        let prev = read_for_backup(&path)?;
        backups.push((path, prev));
    }
    Ok(())
}

/// Restore every backed-up path and the bundle log to their recorded state.
fn rollback_writes(
    backups: &[(PathBuf, Option<Vec<u8>>)],
    log_path: &Path,
    log_backup: &Option<Vec<u8>>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for (path, prev) in backups.iter().rev() {
        match prev {
            Some(bytes) => {
                if let Err(e) = std::fs::write(path, bytes) {
                    errors.push(format!("restore {}: {e}", path.display()));
                }
            }
            None => {
                if let Err(e) = std::fs::remove_file(path)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    errors.push(format!("remove {}: {e}", path.display()));
                }
            }
        }
    }
    match log_backup {
        Some(bytes) => {
            if let Err(e) = std::fs::write(log_path, bytes) {
                errors.push(format!("restore {}: {e}", log_path.display()));
            }
        }
        None => {
            if let Err(e) = std::fs::remove_file(log_path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                errors.push(format!("remove {}: {e}", log_path.display()));
            }
        }
    }
    errors
}

/// Roll back the write phase after `e`; a rollback that itself fails reports
/// `e` with `(committed, total)` and the rollback errors.
fn abort_write_phase(
    relink: &dyn Fn(),
    backups: &[(PathBuf, Option<Vec<u8>>)],
    log_path: &Path,
    log_backup: &Option<Vec<u8>>,
    progress: (usize, usize),
    e: ToolError,
) -> ToolError {
    let rb_errs = rollback_writes(backups, log_path, log_backup);
    if rb_errs.is_empty() {
        return e;
    }
    relink();
    ToolError(format!(
        "{} (documents committed: {} of {}; rollback incomplete: {})",
        e.0,
        progress.0,
        progress.1,
        rb_errs.join("; ")
    ))
}

/// A failed update leaves the written documents in place, so it warns instead of failing.
fn update_links(conn: &Connection, bundle: &Bundle, workspace: &Path) -> Computed {
    let updated = bundle
        .lock()
        .map_err(|e| e.to_string())
        .and_then(|_lock| update(conn, bundle, workspace, Mode::Always));
    let computed = updated
        .map(Option::unwrap_or_default)
        .unwrap_or_else(|reason| {
            eprintln!(
                "warning: the entry is saved, but its links could not be updated: {reason}. \
             `cairn sync` repairs them."
            );
            Computed::default()
        });
    computed.warn_unreadable();
    computed
}

/// The names in `relates_to` of the knowledge documents that made no link.
fn declared_dangling(bundle: &Bundle, unlinked: Vec<Unlinked>) -> Vec<DanglingPointer> {
    let declared: Vec<Unlinked> = unlinked
        .into_iter()
        .filter(|u| u.declared && u.entry.starts_with("knowledge/"))
        .collect();
    // The links only count the fitting entries; the pointer check names them.
    let ambiguous: Vec<(&str, Yaml)> = declared
        .iter()
        .filter(|u| matches!(u.why, Obstacle::Entries(_)))
        .map(|u| (u.entry.as_str(), rel_entry(&u.name, "relates-to")))
        .collect();
    let rows: Vec<StagedPointerRow> = ambiguous
        .iter()
        .map(|(entry, pointer)| StagedPointerRow {
            source_path: Some(entry),
            concept_id: Some(entry),
            relationships: std::slice::from_ref(pointer),
        })
        .collect();
    let named = if rows.is_empty() {
        Vec::new()
    } else {
        dangling_manifest_pointers(bundle, &rows)
    };
    declared
        .into_iter()
        .map(|u| {
            let candidates = match u.why {
                Obstacle::Entries(count) => named
                    .iter()
                    .find(|p| p.concept_id == u.name && p.candidates.is_some())
                    .and_then(|p| p.candidates.clone())
                    .or_else(|| Some(vec![format!("{count} entries")])),
                _ => None,
            };
            DanglingPointer {
                doc_id: u.entry,
                concept_id: u.name,
                candidates,
            }
        })
        .collect()
}

/// Write approved rows, embed when available, and update the links of all entries.
pub fn execute_manifest(
    manifest: &IngestManifest,
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    embed: Option<&EmbedPass>,
) -> Result<ExecutorReport, ToolError> {
    let accepted: Vec<&StagedRow> = manifest
        .rows
        .iter()
        .filter_map(|r| match r {
            ManifestRow::Staged(row) => Some(row.as_ref()),
            ManifestRow::Skipped(_) => None,
        })
        .collect();
    let pre_ids = pre_existing_docs(bundle);
    if accepted.is_empty() {
        let store_count = pre_ids.len();
        return Ok(ExecutorReport {
            written: Vec::new(),
            embedded: None,
            accepted: 0,
            skipped: manifest.skipped,
            index_edges: 0,
            index_doc_refs: 0,
            verified_refs: 0,
            doc_link_tasks: 0,
            dangling_pointers: Vec::new(),
            embed_error: None,
            count_ok: true,
            smoke_search_hit: true,
            validate_ok: true,
            validate_errors: 0,
            validate_message: String::new(),
            expected_count: store_count,
            store_count,
        });
    }

    let mut sorted: Vec<&StagedRow> = accepted.clone();
    sorted.sort_by(|a, b| (&a.repo, &a.source_path).cmp(&(&b.repo, &b.source_path)));
    let adr_numbers = adr_numbers_for_manifest(bundle, &sorted);

    let mut written: Vec<String> = Vec::new();
    let mut overwritten = 0usize;
    let mut seen_overwritten: HashSet<String> = HashSet::new();
    let mut verified_refs_total = 0usize;
    let mut unresolved_adr_pointers: Vec<DanglingPointer> = Vec::new();

    {
        let _lock = bundle.lock()?;
        let log_path = bundle.root.join("log.md");
        let log_backup = read_for_backup(&log_path).map_err(ToolError)?;
        let mut backups: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
        let mut backed_up_paths: HashSet<PathBuf> = HashSet::new();
        let relink = || {
            update_links(conn, bundle, workspace);
        };

        for row in &sorted {
            let slug = staged_slug(&row.concept_id);
            let stripped_title = strip_private_data(&row.title);
            let predicted_id = match tools_km::resolve_doc_concept_id(
                bundle,
                &stripped_title,
                &row.doc_type,
                slug,
            ) {
                Ok(id) => id,
                Err(e) => {
                    return Err(abort_write_phase(
                        &relink,
                        &backups,
                        &log_path,
                        &log_backup,
                        (written.len(), sorted.len()),
                        e,
                    ));
                }
            };
            let predicted_path = match bundle.concept_file(&predicted_id) {
                Ok(path) => path,
                Err(e) => {
                    return Err(abort_write_phase(
                        &relink,
                        &backups,
                        &log_path,
                        &log_backup,
                        (written.len(), sorted.len()),
                        e,
                    ));
                }
            };
            if let Err(e) = record_backup(&mut backups, &mut backed_up_paths, predicted_path) {
                return Err(abort_write_phase(
                    &relink,
                    &backups,
                    &log_path,
                    &log_backup,
                    (written.len(), sorted.len()),
                    ToolError(e),
                ));
            }

            let verified_refs = resolve_doc_refs(conn, &row.body);
            verified_refs_total += verified_refs.len();
            let (resolved_adr, row_dangling) =
                resolve_row_adr_refs(row, &predicted_id, &adr_numbers);
            unresolved_adr_pointers.extend(row_dangling);
            let declared: Vec<Yaml> = row
                .relationships
                .iter()
                .cloned()
                .chain(resolved_adr)
                .collect();
            let relationships = merge_existing_inferred(bundle, &predicted_id, &declared);
            let description = if row.description.is_empty() {
                None
            } else {
                Some(row.description.as_str())
            };
            let stored_id = match tools_km::add_document_with_slug(
                bundle,
                &row.title,
                &row.body,
                &row.doc_type,
                row.tags.clone(),
                row.affects_modules.clone(),
                row.affects_repos.clone(),
                Some(&row.resource),
                None,
                None,
                None,
                description,
                "imported",
                slug,
                Some(&relationships),
                Some(&verified_refs),
            ) {
                Ok(id) => id,
                Err(e) => {
                    return Err(abort_write_phase(
                        &relink,
                        &backups,
                        &log_path,
                        &log_backup,
                        (written.len(), sorted.len()),
                        e,
                    ));
                }
            };
            if stored_id != predicted_id
                && let Ok(actual_path) = bundle.concept_file(&stored_id)
                && backed_up_paths.insert(actual_path.clone())
            {
                backups.push((actual_path, None));
            }
            if row.doc_status != "active"
                && let Err(e) = tools_km::update_status(bundle, &stored_id, &row.doc_status)
            {
                return Err(abort_write_phase(
                    &relink,
                    &backups,
                    &log_path,
                    &log_backup,
                    (written.len(), sorted.len()),
                    e,
                ));
            }
            let norm_id = normalize_doc_id(bundle, &stored_id);
            if pre_ids.contains(&norm_id) && seen_overwritten.insert(norm_id) {
                overwritten += 1;
            }
            written.push(stored_id);
        }
    }

    let mut embedded: Option<usize> = None;
    let mut embed_error: Option<String> = None;
    if let Some(embed) = embed {
        match embed(conn, bundle) {
            Ok(count) => embedded = Some(count),
            Err(e) => embed_error = Some(e),
        }
    }

    let links = update_links(conn, bundle, workspace);
    let written_ids: HashSet<String> = written
        .iter()
        .map(|cid| normalize_doc_id(bundle, cid))
        .collect();
    let mut dangling_pointers = declared_dangling(bundle, links.unlinked);
    dangling_pointers.extend(unresolved_adr_pointers);

    let expected = pre_ids.len() + accepted.len() - overwritten;
    let store_count = if bundle.root.exists() {
        list_documents(bundle, None, None, None).len()
    } else {
        0
    };
    let mut smoke_search_hit = false;
    if let Some(first_active) = accepted.iter().find(|r| r.doc_status != "archived") {
        let probe = first_active
            .title
            .rsplit(" — ")
            .next()
            .unwrap_or(&first_active.title)
            .to_string();
        smoke_search_hit = search_knowledge_docs(conn, bundle, &probe, 5)
            .map(|rows| !rows.is_empty())
            .unwrap_or(false);
    } else if let Some(first_id) = written.first() {
        smoke_search_hit = tools_km::get_document(bundle, first_id)
            .ok()
            .flatten()
            .is_some();
    }

    let written_prefixes: HashSet<String> =
        written_ids.iter().map(|cid| format!("{cid}.md:")).collect();
    let all_validate_errors = check_bundle(&bundle.root);
    let (mut validate_errors, unrelated_errors): (Vec<String>, Vec<String>) =
        if !bundle.root.is_dir() {
            (all_validate_errors, Vec::new())
        } else {
            all_validate_errors
                .into_iter()
                .partition(|err| written_prefixes.iter().any(|pre| err.starts_with(pre)))
        };
    for cid in &written {
        let missing = bundle
            .concept_file(cid)
            .map(|p| !p.exists())
            .unwrap_or(true);
        if missing {
            validate_errors.push(format!("{cid}.md: File not found"));
        }
    }
    if !unrelated_errors.is_empty() {
        let count = unrelated_errors.len();
        let concepts = if count == 1 { "concept" } else { "concepts" };
        eprintln!(
            "warning: {count} unrelated bundle {concepts} failed validation: {}",
            unrelated_errors[0]
        );
    }
    let validate_message = validate_errors.first().cloned().unwrap_or_default();

    Ok(ExecutorReport {
        written,
        embedded,
        accepted: accepted.len(),
        skipped: manifest.skipped,
        index_edges: links.entry_links.len(),
        index_doc_refs: links.code_links.len(),
        verified_refs: verified_refs_total,
        doc_link_tasks: 0,
        dangling_pointers,
        embed_error,
        // Strict equality against the whole-store expectation.
        count_ok: store_count == expected,
        smoke_search_hit,
        validate_ok: validate_errors.is_empty(),
        validate_errors: validate_errors.len(),
        validate_message,
        expected_count: expected,
        store_count,
    })
}

fn pre_existing_docs(bundle: &Bundle) -> HashSet<String> {
    if !bundle.root.exists() {
        return HashSet::new();
    }
    bundle
        .list_concepts(Some("knowledge/"))
        .into_iter()
        .map(|cid| normalize_doc_id(bundle, &cid))
        .collect()
}

/// Merge declared relationships with an existing concept's inferred ones.
fn merge_existing_inferred(bundle: &Bundle, concept_id: &str, declared: &[Yaml]) -> Vec<Yaml> {
    let merged = normalize_relationships(Some(&Yaml::Array(declared.to_vec())));
    if !bundle.root.exists() {
        return merged;
    }
    let Ok(existing) = bundle.read_concept(concept_id) else {
        return merged;
    };
    let inferred: Vec<Yaml> = normalize_relationships(existing.ext("relates_to"))
        .into_iter()
        .filter(
            |entry| matches!(entry, Yaml::Hash(h) if h.get(&ys("kind")) == Some(&ys("inferred"))),
        )
        .collect();
    normalize_relationships(Some(&Yaml::Array(
        merged.into_iter().chain(inferred).collect(),
    )))
}

/// Staged relates_to pointers that would not index (dry-run prediction).
pub fn predict_dangling(bundle: &Bundle, manifest: &IngestManifest) -> Vec<DanglingPointer> {
    let accepted: Vec<&StagedRow> = manifest
        .rows
        .iter()
        .filter_map(|r| match r {
            ManifestRow::Staged(row) => Some(row.as_ref()),
            ManifestRow::Skipped(_) => None,
        })
        .collect();
    let rows: Vec<StagedPointerRow<'_>> = accepted
        .iter()
        .map(|row| StagedPointerRow {
            source_path: Some(&row.source_path),
            concept_id: Some(&row.concept_id),
            relationships: &row.relationships,
        })
        .collect();
    let mut dangling = dangling_manifest_pointers(bundle, &rows);
    let adr_numbers = adr_numbers_for_manifest(bundle, &accepted);
    for row in accepted {
        let (_, row_dangling) = resolve_row_adr_refs(row, &row.source_path, &adr_numbers);
        dangling.extend(row_dangling);
    }
    dangling
}
