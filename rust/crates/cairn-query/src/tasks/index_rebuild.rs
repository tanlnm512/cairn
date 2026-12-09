//! Knowledge index rebuild from bundle frontmatter.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{Bundle, Concept, ToolError, normalize_doc_id};

use super::record::{now_secs, ys};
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

struct EdgeRow {
    doc_id: String,
    related_id: String,
    relation: String,
    kind: String,
    provenance: String,
}

/// One unresolved relates_to pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct DanglingPointer {
    pub doc_id: String,
    pub concept_id: String,
    /// `Some` when the basename matched several resources.
    pub candidates: Option<Vec<String>>,
}

/// Rebuild counts plus dangling pointers (rebuild_knowledge_index report).
#[derive(Debug, Clone, Default)]
pub struct KnowledgeIndexReport {
    pub docs: usize,
    pub edges: usize,
    pub derived: usize,
    pub doc_refs: usize,
    pub dangling: Vec<DanglingPointer>,
}

/// Rebuild knowledge_edges / knowledge_doc_refs from the bundle's frontmatter.
pub fn rebuild_knowledge_index(
    conn: &Connection,
    bundle: &Bundle,
) -> Result<KnowledgeIndexReport, ToolError> {
    let docs = load_docs(bundle);
    let doc_ids: HashSet<String> = docs.iter().map(|d| d.doc_id.clone()).collect();
    let resources = resource_index(&docs);
    let mut edges: Vec<EdgeRow> = Vec::new();
    let mut dangling: Vec<DanglingPointer> = Vec::new();
    for doc in &docs {
        for entry in normalize_relationships(doc.concept.ext("relates_to")) {
            let pointer = hash_str(&entry, "concept_id").unwrap_or_default().trim();
            let (related, ambiguous) =
                resolve_pointer(bundle, pointer, &doc_ids, &resources, &doc.doc_id);
            let Some(related) = related else {
                dangling.push(DanglingPointer {
                    doc_id: doc.doc_id.clone(),
                    concept_id: pointer.to_string(),
                    candidates: ambiguous,
                });
                continue;
            };
            if related == doc.doc_id {
                continue;
            }
            edges.push(EdgeRow {
                doc_id: doc.doc_id.clone(),
                related_id: related.to_string(),
                relation: hash_str(&entry, "relation")
                    .unwrap_or("relates-to")
                    .to_string(),
                kind: hash_str(&entry, "kind").unwrap_or("extracted").to_string(),
                provenance: "frontmatter:relates_to".into(),
            });
        }
    }
    // overlap edges not already declared in either direction
    let declared: HashSet<(&str, &str)> = edges
        .iter()
        .map(|e| (e.doc_id.as_str(), e.related_id.as_str()))
        .collect();
    let mut tag_docs: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut mod_docs: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, doc) in docs.iter().enumerate() {
        let mut seen_tags: HashSet<&str> = HashSet::new();
        for tag in &doc.concept.tags {
            if seen_tags.insert(tag.as_str()) {
                tag_docs.entry(tag.as_str()).or_default().push(idx);
            }
        }
        if let Some(Yaml::Array(items)) = doc.concept.ext("affects_modules") {
            let mut seen_mods: HashSet<&str> = HashSet::new();
            for item in items {
                if let Yaml::String(m) = item
                    && seen_mods.insert(m.as_str())
                {
                    mod_docs.entry(m.as_str()).or_default().push(idx);
                }
            }
        }
    }
    let mut pair_hits: HashMap<(usize, usize), (bool, bool)> = HashMap::new();
    for indices in tag_docs.values() {
        for a in 0..indices.len() {
            for b in (a + 1)..indices.len() {
                pair_hits.entry((indices[a], indices[b])).or_default().0 = true;
            }
        }
    }
    for indices in mod_docs.values() {
        for a in 0..indices.len() {
            for b in (a + 1)..indices.len() {
                pair_hits.entry((indices[a], indices[b])).or_default().1 = true;
            }
        }
    }
    let mut ordered_pairs: Vec<((usize, usize), (bool, bool))> = pair_hits.into_iter().collect();
    ordered_pairs.sort_by_key(|(pair, _)| *pair);
    let mut derived: Vec<EdgeRow> = Vec::new();
    for ((i, j), (tag_hit, mod_hit)) in ordered_pairs {
        let (a, b) = (&docs[i], &docs[j]);
        if declared.contains(&(a.doc_id.as_str(), b.doc_id.as_str()))
            || declared.contains(&(b.doc_id.as_str(), a.doc_id.as_str()))
        {
            continue;
        }
        let provenance = match (tag_hit, mod_hit) {
            (true, true) => "tag+module-overlap",
            (true, false) => "tag-overlap",
            _ => "module-overlap",
        };
        for (src, dst) in [(&a.doc_id, &b.doc_id), (&b.doc_id, &a.doc_id)] {
            derived.push(EdgeRow {
                doc_id: src.clone(),
                related_id: dst.clone(),
                relation: "relates-to".into(),
                kind: "derived".into(),
                provenance: provenance.into(),
            });
        }
    }
    let derived_count = derived.len();
    edges.extend(derived);
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| ToolError(e.to_string()))?;
    let written = write_edges(&tx, &edges)?;
    let refs = write_refs(&tx, &docs)?;
    tx.commit().map_err(|e| ToolError(e.to_string()))?;
    Ok(KnowledgeIndexReport {
        docs: docs.len(),
        edges: written,
        derived: derived_count,
        doc_refs: refs,
        dangling,
    })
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

fn write_edges(conn: &Connection, edges: &[EdgeRow]) -> Result<usize, ToolError> {
    let mut existing: HashMap<(String, String, String, String), f64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT doc_id, related_id, relation, kind, created_at FROM knowledge_edges")
            .map_err(|e| ToolError(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                ))
            })
            .map_err(|e| ToolError(e.to_string()))?;
        for row in rows {
            let (doc_id, related_id, relation, kind, created_at) =
                row.map_err(|e| ToolError(e.to_string()))?;
            existing.insert((doc_id, related_id, relation, kind), created_at);
        }
    }
    conn.execute("DELETE FROM knowledge_edges", [])
        .map_err(|e| ToolError(e.to_string()))?;
    let now = now_secs();
    let mut seen: HashSet<(String, String, String, String)> = HashSet::new();
    let mut rows: Vec<(String, String, String, String, String, f64)> = Vec::new();
    for e in edges {
        let key = (
            e.doc_id.clone(),
            e.related_id.clone(),
            e.relation.clone(),
            e.kind.clone(),
        );
        if !seen.insert(key.clone()) {
            continue;
        }
        let created_at = existing.get(&key).copied().unwrap_or(now);
        rows.push((
            e.doc_id.clone(),
            e.related_id.clone(),
            e.relation.clone(),
            e.kind.clone(),
            e.provenance.clone(),
            created_at,
        ));
    }
    let mut insert = conn
        .prepare(
            "INSERT INTO knowledge_edges (doc_id, related_id, relation, kind, provenance, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .map_err(|e| ToolError(e.to_string()))?;
    for row in &rows {
        insert
            .execute(rusqlite::params![row.0, row.1, row.2, row.3, row.4, row.5])
            .map_err(|e| ToolError(e.to_string()))?;
    }
    Ok(rows.len())
}

fn write_refs(conn: &Connection, docs: &[DocRec]) -> Result<usize, ToolError> {
    let mut verified_by_key: HashMap<(String, String, String), i64> = HashMap::new();
    for doc in docs {
        for family in ["verified", "sources"] {
            let Some(Yaml::Array(items)) = doc.concept.ext(family) else {
                continue;
            };
            for item in items {
                let Yaml::Hash(entry) = item else {
                    continue;
                };
                let Some(Yaml::String(ref_)) = entry.get(&ys("ref")) else {
                    continue;
                };
                let ref_ = ref_.trim();
                if ref_.is_empty() {
                    continue;
                }
                let kind = match entry.get(&ys("kind")) {
                    Some(Yaml::String(s)) => s.clone(),
                    _ => "file".into(),
                };
                let verified = matches!(entry.get(&ys("verified")), Some(Yaml::Boolean(true)));
                let key = (doc.doc_id.clone(), ref_.to_string(), kind);
                let flag = if verified { 1 } else { 0 };
                let entry = verified_by_key.entry(key).or_insert(0);
                *entry = (*entry).max(flag);
            }
        }
    }
    conn.execute("DELETE FROM knowledge_doc_refs", [])
        .map_err(|e| ToolError(e.to_string()))?;
    let mut unique: Vec<(&(String, String, String), &i64)> = verified_by_key.iter().collect();
    unique.sort_by(|a, b| a.0.cmp(b.0));
    let mut insert = conn
        .prepare(
            "INSERT INTO knowledge_doc_refs (doc_id, ref, ref_kind, verified) VALUES (?, ?, ?, ?)",
        )
        .map_err(|e| ToolError(e.to_string()))?;
    for ((doc_id, ref_, kind), verified) in unique {
        insert
            .execute(rusqlite::params![doc_id, ref_, kind, verified])
            .map_err(|e| ToolError(e.to_string()))?;
    }
    Ok(verified_by_key.len())
}
