//! Declared relationships of knowledge documents, and the pointers that resolve to none.

use std::collections::{HashMap, HashSet};

use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{Bundle, Concept, normalize_doc_id};

use super::record::ys;
use super::specs_doclink::{hash_str, normalize_relationships};

struct DocRec {
    doc_id: String,
    concept: Concept,
}

fn load_docs(bundle: &Bundle) -> Vec<DocRec> {
    bundle
        .list_concepts(Some("knowledge/"))
        .into_iter()
        .filter_map(|cid| {
            bundle.read_concept(&cid).ok().map(|concept| DocRec {
                doc_id: cid,
                concept,
            })
        })
        .collect()
}

/// One unresolved relates_to pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct DanglingPointer {
    pub doc_id: String,
    pub concept_id: String,
    /// `Some` when the basename matched several resources.
    pub candidates: Option<Vec<String>>,
}

/// Staged relates_to pointers that would not index (dangling_manifest_pointers).
pub fn dangling_manifest_pointers(
    bundle: &Bundle,
    rows: &[StagedPointerRow<'_>],
) -> Vec<DanglingPointer> {
    let docs = if bundle.root.exists() {
        load_docs(bundle)
    } else {
        Vec::new()
    };
    let mut doc_ids: HashSet<String> = docs.iter().map(|d| d.doc_id.clone()).collect();
    let mut resources = resource_index(&docs);
    for row in rows {
        if let (Some(path), Some(cid)) = (row.source_path, row.concept_id) {
            doc_ids.insert(cid.to_string());
            resources
                .entry(path.trim_start_matches('/').to_string())
                .or_insert_with(|| cid.to_string());
        }
    }
    let mut dangling: Vec<DanglingPointer> = Vec::new();
    for row in rows {
        let Some(self_id) = row.concept_id else {
            continue;
        };
        let source = row.source_path.unwrap_or(self_id);
        for entry in normalize_relationships(Some(&Yaml::Array(row.relationships.to_vec()))) {
            let pointer = hash_str(&entry, "concept_id").unwrap_or_default().trim();
            let (related, ambiguous) =
                resolve_pointer(bundle, pointer, &doc_ids, &resources, self_id);
            if related.is_none() {
                dangling.push(DanglingPointer {
                    doc_id: source.to_string(),
                    concept_id: pointer.to_string(),
                    candidates: ambiguous,
                });
            }
        }
    }
    dangling
}

/// One staged manifest row's pointer-relevant fields.
pub struct StagedPointerRow<'a> {
    pub source_path: Option<&'a str>,
    pub concept_id: Option<&'a str>,
    pub relationships: &'a [Yaml],
}

/// Declared relationships read from parsed frontmatter (extract_relationships).
pub fn extract_relationships(extensions: &Hash) -> Vec<Yaml> {
    let mut entries: Vec<Yaml> = Vec::new();
    for (key, forced) in [
        ("relates_to", None),
        ("supersedes", Some("supersedes")),
        ("superseded-by", Some("superseded-by")),
    ] {
        let Some(raw) = extensions.get(&ys(key)) else {
            continue;
        };
        let items: Vec<Yaml> = match raw {
            Yaml::Hash(_) => vec![raw.clone()],
            Yaml::Array(items) => items.clone(),
            other => vec![other.clone()],
        };
        for item in items {
            for mut entry in normalize_relationships(Some(&item)) {
                if let (Some(forced), Yaml::Hash(h)) = (forced, &mut entry) {
                    h.insert(ys("relation"), ys(forced));
                }
                entries.push(entry);
            }
        }
    }
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    entries
        .into_iter()
        .filter(|entry| {
            let key = (
                hash_str(entry, "concept_id")
                    .unwrap_or_default()
                    .to_string(),
                hash_str(entry, "relation").unwrap_or_default().to_string(),
                hash_str(entry, "kind").unwrap_or_default().to_string(),
            );
            seen.insert(key)
        })
        .collect()
}

fn resource_index(docs: &[DocRec]) -> HashMap<String, String> {
    let mut index = HashMap::new();
    for doc in docs {
        if let Some(resource) = &doc.concept.resource {
            let trimmed = resource.trim();
            if trimmed.is_empty() {
                continue;
            }
            index
                .entry(trimmed.trim_start_matches('/').to_string())
                .or_insert_with(|| doc.doc_id.clone());
        }
    }
    index
}

fn resolve_pointer(
    bundle: &Bundle,
    pointer: &str,
    doc_ids: &HashSet<String>,
    resources: &HashMap<String, String>,
    self_id: &str,
) -> (Option<String>, Option<Vec<String>>) {
    let mut related = normalize_doc_id(bundle, pointer);
    let mut ambiguous: Option<Vec<String>> = None;
    if !doc_ids.contains(&related) || related == self_id {
        let bare = pointer.trim_start_matches('/');
        let mut candidate = resources.get(bare).cloned();
        if candidate.is_none() {
            let mut matches: Vec<&String> = resources
                .keys()
                .filter(|r| r.ends_with(&format!("/{bare}")))
                .collect();
            matches.sort_by_key(|r| (r.len(), (*r).to_string()));
            // a unique basename match extends the pointer; two or more is a guess
            match matches.len() {
                1 => candidate = Some(resources[matches[0]].clone()),
                0 => {}
                _ => {
                    ambiguous = Some(
                        matches
                            .into_iter()
                            .map(|r| r.to_string())
                            .collect::<Vec<_>>(),
                    )
                }
            }
        }
        if let Some(found) = candidate {
            related = found;
        }
    }
    if doc_ids.contains(&related) {
        (Some(related), None)
    } else {
        (None, ambiguous)
    }
}
