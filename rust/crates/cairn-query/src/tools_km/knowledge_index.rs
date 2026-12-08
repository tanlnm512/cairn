//! Knowledge relationship index: related docs, supersede chains, islands, doc-link tasks.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use yaml_rust2::Yaml;

use super::bundle::Bundle;
use super::concept::{Concept, str_of};
use super::knowledge_docs::{get_document, normalize_doc_id, refuse_out_of_namespace};
use super::util::{ToolError, ys};

/// One normalized relationship neighbor (`related_docs` row).
pub struct RelatedDoc {
    pub doc_id: String,
    pub title: Option<String>,
    pub relation: String,
    pub kind: String,
    pub provenance: Option<String>,
    pub created_at: Option<f64>,
    pub direction: &'static str,
}

/// Raw knowledge_edges row: doc, related, relation, kind, provenance, created_at.
type EdgeRow = (String, String, String, String, Option<String>, Option<f64>);

/// Deterministic normalized neighbors from both knowledge_edges directions.
pub fn related_docs(
    conn: &Connection,
    bundle: &Bundle,
    doc_id: &str,
) -> Result<Vec<RelatedDoc>, ToolError> {
    let normalized = normalize_doc_id(bundle, doc_id);
    let mut neighbors: Vec<RelatedDoc> = Vec::new();
    let mut seen: HashSet<(String, String, String, String)> = HashSet::new();
    for (direction, column, order) in [
        ("outgoing", "doc_id", "related_id"),
        ("incoming", "related_id", "doc_id"),
    ] {
        let sql = format!(
            "SELECT doc_id, related_id, relation, kind, provenance, created_at \
             FROM knowledge_edges WHERE {column} = ? ORDER BY {order}"
        );
        let rows: Vec<EdgeRow> = conn
            .prepare(&sql)
            .and_then(|mut stmt| {
                stmt.query_map(rusqlite::params![normalized], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<f64>>(5)?,
                    ))
                })?
                .collect()
            })
            .map_err(|e| ToolError(e.to_string()))?;
        for (doc_id, related_id, relation, kind, provenance, created_at) in rows {
            let row_key = (
                doc_id.clone(),
                related_id.clone(),
                relation.clone(),
                kind.clone(),
            );
            if !seen.insert(row_key) {
                continue;
            }
            let neighbor = if column == "doc_id" {
                related_id
            } else {
                doc_id
            };
            let Ok(concept) = bundle.read_concept(&neighbor) else {
                continue; // deleted between rebuilds: never a phantom neighbor
            };
            neighbors.push(RelatedDoc {
                doc_id: neighbor,
                title: concept.title,
                relation,
                kind,
                provenance,
                created_at,
                direction,
            });
        }
    }
    Ok(neighbors)
}

/// One member of a supersede chain.
pub struct ChainMember {
    pub concept_id: String,
    pub title: Option<String>,
    pub doc_status: String,
    pub relation: Option<&'static str>,
}

/// Resolve a knowledge doc or reject missing and foreign ids.
pub fn resolve_knowledge_doc(bundle: &Bundle, doc_id: &str) -> Result<Option<Concept>, ToolError> {
    let Some(concept) = get_document(bundle, doc_id)? else {
        return Ok(None);
    };
    refuse_out_of_namespace(bundle, doc_id, Some(&concept))?;
    Ok(Some(concept))
}

/// The oldest-to-newest supersede chain containing `doc_id`.
pub fn supersede_chain(
    conn: &Connection,
    bundle: &Bundle,
    doc_id: &str,
) -> Result<Option<Vec<ChainMember>>, ToolError> {
    let Some(concept) = resolve_knowledge_doc(bundle, doc_id)? else {
        return Ok(None);
    };
    let start = normalize_doc_id(bundle, &concept.concept_id);
    let rows: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT doc_id, related_id, relation FROM knowledge_edges \
             WHERE relation IN ('supersedes', 'superseded-by')",
        )
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect()
        })
        .map_err(|e| ToolError(e.to_string()))?;

    let mut newer_of: HashMap<String, HashSet<String>> = HashMap::new();
    let mut older_of: HashMap<String, HashSet<String>> = HashMap::new();
    let mut concepts: HashMap<String, Option<Concept>> = HashMap::new();
    let concept_for =
        |concepts: &mut HashMap<String, Option<Concept>>, cid: &str| -> Option<Concept> {
            if !concepts.contains_key(cid) {
                concepts.insert(cid.to_string(), bundle.read_concept(cid).ok());
            }
            concepts.get(cid).cloned().flatten()
        };
    for (doc_id, related_id, relation) in rows {
        let (newer, older) = if relation == "supersedes" {
            (doc_id, related_id)
        } else {
            (related_id, doc_id)
        };
        if concept_for(&mut concepts, &newer).is_none()
            || concept_for(&mut concepts, &older).is_none()
        {
            continue;
        }
        newer_of
            .entry(older.clone())
            .or_default()
            .insert(newer.clone());
        older_of.entry(newer).or_default().insert(older);
    }
    concepts
        .entry(start.clone())
        .or_insert_with(|| Some(concept.clone()));

    let mut back: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([start.clone()]);
    let mut current = start.clone();
    loop {
        let mut older: Vec<String> = older_of
            .get(&current)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        older.sort();
        let Some(next) = older.into_iter().find(|c| !seen.contains(c)) else {
            break;
        };
        back.push(next.clone());
        seen.insert(next.clone());
        current = next;
    }
    let mut forward: Vec<String> = Vec::new();
    let mut current = start.clone();
    loop {
        let mut newer: Vec<String> = newer_of
            .get(&current)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        newer.sort();
        let Some(next) = newer.into_iter().find(|c| !seen.contains(c)) else {
            break;
        };
        forward.push(next.clone());
        seen.insert(next.clone());
        current = next;
    }

    back.reverse();
    let mut chain_ids = back;
    chain_ids.push(start);
    chain_ids.extend(forward);

    let mut members = Vec::new();
    for (pos, cid) in chain_ids.iter().enumerate() {
        let member = concepts
            .get(cid)
            .cloned()
            .flatten()
            .or_else(|| bundle.read_concept(cid).ok());
        let (title, doc_status) = match &member {
            Some(c) => (
                c.title.clone(),
                c.ext_str("doc_status").unwrap_or("active").to_string(),
            ),
            None => (None, "active".to_string()),
        };
        members.push(ChainMember {
            concept_id: cid.clone(),
            title,
            doc_status,
            relation: if pos + 1 < chain_ids.len() {
                Some("superseded-by")
            } else {
                None
            },
        });
    }
    Ok(Some(members))
}

/// Bare concept ids of every parsable knowledge doc, sorted.
pub(crate) fn knowledge_doc_ids(bundle: &Bundle) -> Vec<String> {
    bundle
        .list_concepts(Some("knowledge/"))
        .into_iter()
        .filter(|cid| bundle.read_concept(cid).is_ok())
        .collect()
}

/// Sorted two-doc units pairing consecutive disconnected components by their first doc id; empty when every doc is connected.
pub fn doc_islands(conn: &Connection, bundle: &Bundle) -> Vec<Vec<String>> {
    let ids = knowledge_doc_ids(bundle);
    let node: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut adjacency: HashMap<&str, HashSet<&str>> =
        ids.iter().map(|id| (id.as_str(), HashSet::new())).collect();
    if let Ok(mut stmt) = conn.prepare("SELECT doc_id, related_id FROM knowledge_edges")
        && let Ok(mapped) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    {
        for (doc_id, related_id) in mapped.flatten() {
            if let (Some(a), Some(b)) = (node.get(doc_id.as_str()), node.get(related_id.as_str())) {
                adjacency.get_mut(*a).expect("node").insert(*b);
                adjacency.get_mut(*b).expect("node").insert(*a);
            }
        }
    }

    let mut components: Vec<Vec<String>> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for id in &ids {
        if seen.contains(id.as_str()) {
            continue;
        }
        let mut stack = vec![id.as_str()];
        let mut component: HashSet<&str> = HashSet::new();
        while let Some(current) = stack.pop() {
            if !component.insert(current) {
                continue;
            }
            stack.extend(adjacency[current].difference(&component).copied());
        }
        let mut sorted: Vec<String> = component.iter().map(|c| (*c).to_string()).collect();
        sorted.sort();
        seen.extend(component);
        components.push(sorted);
    }

    if components.len() <= 1 {
        return Vec::new();
    }

    let mut reps: Vec<&str> = components.iter().map(|c| c[0].as_str()).collect();
    reps.sort_unstable();
    let mut units: Vec<Vec<String>> = reps
        .chunks(2)
        .filter(|chunk| chunk.len() == 2)
        .map(|chunk| chunk.iter().map(|rep| rep.to_string()).collect())
        .collect();
    if reps.len() % 2 == 1 {
        let last = reps[reps.len() - 1];
        units.push(vec![reps[0].to_string(), last.to_string()]);
    }
    units
}

/// (task id, status, fact members) for doc-link tasks carrying members.
pub fn doc_link_tasks(bundle: &Bundle) -> Vec<(String, String, Vec<String>)> {
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some("_tasks/")) {
        if cid.ends_with(".result") {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_ != "Task" {
            continue;
        }
        if !concept
            .ext_str("task_kind")
            .unwrap_or("")
            .starts_with("doc-link")
        {
            continue;
        }
        let Some(Yaml::Hash(facts)) = concept.ext("facts") else {
            continue;
        };
        let Some(Yaml::Array(items)) = facts.get(&ys("members")) else {
            continue;
        };
        let members: Vec<String> = items
            .iter()
            .map(|i| str_of(Some(i)).unwrap_or_default())
            .filter(|s| !s.is_empty())
            .collect();
        if members.is_empty() {
            continue;
        }
        let status = concept
            .status
            .clone()
            .unwrap_or_else(|| concept.ext_str("status").unwrap_or("pending").to_string());
        let id = cid.rsplit('/').next().unwrap_or(&cid).to_string();
        out.push((id, status, members));
    }
    out
}
