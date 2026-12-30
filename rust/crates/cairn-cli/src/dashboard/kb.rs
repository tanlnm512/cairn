//! Bundle-driven data: memories and knowledge docs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use yaml_rust2::Yaml;

use cairn_query::entry_links::read::{self, Linked, shown};
use cairn_query::graph;
use cairn_query::tools_km::{self, Bundle, Concept};

use super::markdown::render_markdown_with_toc;

/// Split a concept id into family and slug, keeping malformed ids renderable.
pub fn split_doc_id(doc_id: &str) -> (String, String) {
    let parts: Vec<&str> = doc_id.split('/').collect();
    if parts.len() < 3 {
        return (
            parts.last().copied().unwrap_or("").to_string(),
            String::new(),
        );
    }
    (parts[1].to_string(), parts[2..].join("/"))
}

fn ext_list(concept: &Concept, key: &str) -> Vec<String> {
    match concept.ext(key) {
        Some(Yaml::Array(items)) => items
            .iter()
            .map(|item| match item {
                Yaml::String(s) => s.clone(),
                Yaml::Integer(i) => i.to_string(),
                Yaml::Real(s) => s.clone(),
                Yaml::Boolean(b) => b.to_string(),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn concept_row(concept: &Concept, id: &str, kind_key: &str) -> Value {
    let (tier, slug) = split_doc_id(id);
    let entry_type = concept
        .ext_str(kind_key)
        .map(String::from)
        .unwrap_or_else(|| concept.type_.clone());
    json!({
        "id": id,
        "type": entry_type,
        "title": concept.title.clone().unwrap_or_else(|| id.to_string()),
        "tier": tier,
        "slug": slug,
        "timestamp": concept.timestamp.clone().unwrap_or_default(),
    })
}

fn epoch() -> i64 {
    0
}

fn ts_or_epoch(timestamp: &str) -> i64 {
    super::env::parse_iso_utc(timestamp).unwrap_or_else(epoch)
}

// --- memories ---

/// Readable recent memories, newest first, filtered before the limit.
pub fn get_recent_memories(knowledge_dir: &str, memory_type: Option<&str>) -> Vec<Value> {
    let bundle = Bundle::new(knowledge_dir);
    let mut entries: Vec<Value> = Vec::new();
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let entry_type = concept
            .ext_str("memory_type")
            .map(String::from)
            .unwrap_or_else(|| concept.type_.clone());
        if let Some(want) = memory_type
            && entry_type != want
        {
            continue;
        }
        entries.push(concept_row(&concept, &cid, "memory_type"));
    }
    entries.sort_by(|a, b| {
        let at = ts_or_epoch(a["timestamp"].as_str().unwrap_or(""));
        let bt = ts_or_epoch(b["timestamp"].as_str().unwrap_or(""));
        bt.cmp(&at)
    });
    entries.truncate(20);
    entries
}

/// A supersedes-chain neighbor as `{id, tier, slug, title}`; unreadable
/// neighbors keep their bare id as the title.
fn memory_neighbor(bundle: &Bundle, memory_id: &str) -> Value {
    let (tier, slug) = split_doc_id(memory_id);
    let title = bundle
        .read_concept(memory_id)
        .ok()
        .and_then(|c| c.title)
        .unwrap_or_else(|| memory_id.to_string());
    json!({"id": memory_id, "tier": tier, "slug": slug, "title": title})
}

/// The memory detail payload, or None for an unknown/non-memory id.
pub fn get_memory_detail(knowledge_dir: &str, memory_id: &str) -> Option<Value> {
    let bundle = Bundle::new(knowledge_dir);
    let normalized = normalize_doc_id(&bundle, memory_id);
    if !normalized.starts_with("memory/") {
        return None;
    }
    let concept = bundle.read_concept(&normalized).ok()?;
    let (html, toc) = render_markdown_with_toc(&concept.body);
    let (tier, slug) = split_doc_id(&normalized);
    let supersedes: Vec<Value> = ext_list(&concept, "memory_supersedes")
        .iter()
        .map(|older| memory_neighbor(&bundle, older))
        .collect();
    let superseded_by = concept
        .ext_str("memory_superseded_by")
        .map(|newer| memory_neighbor(&bundle, newer));
    Some(json!({
        "id": normalized,
        "tier": tier,
        "slug": slug,
        "type": concept.ext_str("memory_type").map(String::from).unwrap_or_else(|| concept.type_.clone()),
        "title": concept.title.clone().unwrap_or_else(|| normalized.clone()),
        "description": concept.description.clone().unwrap_or_default(),
        "status": concept.ext_str("memory_status").map(String::from).unwrap_or_else(|| tier.clone()),
        "score": concept.ext_f64("memory_score").map(Value::from).unwrap_or(Value::Null),
        "signals": yaml_to_value(concept.ext("memory_signals")),
        "tags": concept.tags,
        "session_origin": concept.ext_str("session_origin").unwrap_or(""),
        "recorded": concept.timestamp.clone().unwrap_or_default(),
        "valid_from": concept.ext_str("valid_from").unwrap_or(""),
        "valid_until": concept.ext_str("valid_until").unwrap_or(""),
        "is_latest": concept.ext_bool("memory_is_latest").unwrap_or(true),
        "promotion_history": yaml_to_value(concept.ext("promotion_history")),
        "supersedes": supersedes,
        "superseded_by": superseded_by,
        "html": html,
        "toc": toc,
    }))
}

fn yaml_to_value(yaml: Option<&Yaml>) -> Value {
    match yaml {
        None => Value::Null,
        Some(Yaml::String(s)) => Value::from(s.clone()),
        Some(Yaml::Integer(i)) => Value::from(*i),
        Some(Yaml::Real(s)) => s.parse::<f64>().map(Value::from).unwrap_or(Value::Null),
        Some(Yaml::Boolean(b)) => Value::from(*b),
        Some(Yaml::Array(items)) => {
            Value::Array(items.iter().map(|item| yaml_to_value(Some(item))).collect())
        }
        Some(Yaml::Hash(hash)) => {
            let mut map = serde_json::Map::new();
            for (key, value) in hash {
                if let Some(key) = key.as_str() {
                    map.insert(key.to_string(), yaml_to_value(Some(value)));
                }
            }
            Value::Object(map)
        }
        _ => Value::Null,
    }
}

/// The workspace registered to the store owning `knowledge_dir`; None when unregistered.
pub(crate) fn store_workspace(knowledge_dir: &str) -> Option<String> {
    let home = crate::store_paths::current_cairn_home();
    let store_dir = crate::store_paths::resolve_path(Path::new(knowledge_dir).parent()?);
    let registry = crate::store_paths::load_registry();
    registry.into_iter().find_map(|(ws, key)| {
        if !key.is_empty() && crate::store_paths::resolve_path(&home.join(&key)) == store_dir {
            Some(ws)
        } else {
            None
        }
    })
}

// --- knowledge docs ---

/// Deep link to the symbol's graph view (the /graph seam).
fn symbol_graph_href(symbol: &str, store_suffix: &str) -> String {
    format!(
        "/graph?scope=symbol&focus={}{}",
        super::shell::urlencode(symbol),
        store_suffix
    )
}

/// Normalize a doc id to its bare bundle-relative concept id.
fn normalize_doc_id(bundle: &Bundle, concept_id: &str) -> String {
    let cid = concept_id.strip_suffix(".md").unwrap_or(concept_id);
    let path = bundle.root.join(format!("{cid}.md"));
    let resolved = crate::store_paths::resolve_path(&path);
    let root = crate::store_paths::resolve_path(&bundle.root);
    match resolved.strip_prefix(&root) {
        Ok(rel) => rel
            .to_string_lossy()
            .trim_end_matches(".md")
            .replace('\\', "/"),
        Err(_) => cid.to_string(),
    }
}

/// Resolve a knowledge doc or reject missing and foreign ids.
fn resolve_knowledge_doc(bundle: &Bundle, doc_id: &str) -> Option<Concept> {
    tools_km::resolve_knowledge_doc(bundle, doc_id)
        .ok()
        .flatten()
}

/// Distinct neighbors under `knowledge/` per doc, zero on stores without the index.
fn knowledge_link_counts(
    conn: Option<&rusqlite::Connection>,
    doc_ids: &BTreeSet<String>,
) -> BTreeMap<String, i64> {
    let links = conn
        .and_then(|conn| read::all_entry_links(conn).ok())
        .unwrap_or_default();
    let mut neighbors: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for link in links {
        if link.doc_id == link.related_id
            || !doc_ids.contains(&link.doc_id)
            || !doc_ids.contains(&link.related_id)
        {
            continue;
        }
        neighbors
            .entry(link.doc_id.clone())
            .or_default()
            .insert(link.related_id.clone());
        neighbors
            .entry(link.related_id)
            .or_default()
            .insert(link.doc_id);
    }
    neighbors
        .into_iter()
        .map(|(doc_id, seen)| (doc_id, seen.len() as i64))
        .collect()
}

/// Knowledge docs once with corpus-wide filter counts before filtering.
pub fn list_knowledge_docs(
    conn: Option<&rusqlite::Connection>,
    knowledge_dir: &str,
    family: Option<&str>,
    status: Option<&str>,
    tag: Option<&str>,
) -> Value {
    let bundle = Bundle::new(knowledge_dir);
    let cids = bundle.list_concepts(Some("knowledge/"));
    let doc_ids = cids
        .iter()
        .map(|cid| normalize_doc_id(&bundle, cid))
        .collect();
    let link_counts = knowledge_link_counts(conn, &doc_ids);
    let mut docs: Vec<Value> = Vec::new();
    let mut families: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut statuses: serde_json::Map<String, Value> = serde_json::Map::new();
    let bump = |map: &mut serde_json::Map<String, Value>, key: &str| {
        let count = map.get(key).and_then(Value::as_i64).unwrap_or(0) + 1;
        map.insert(key.to_string(), Value::from(count));
    };
    for cid in cids {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let doc_id = normalize_doc_id(&bundle, &cid);
        let (doc_family, slug) = split_doc_id(&doc_id);
        let doc_status = concept
            .ext_str("doc_status")
            .unwrap_or("active")
            .to_string();
        bump(&mut families, &doc_family);
        bump(&mut statuses, &doc_status);
        if let Some(want) = family
            && doc_family != want
        {
            continue;
        }
        if let Some(want) = status
            && doc_status != want
        {
            continue;
        }
        if let Some(want) = tag
            && !concept.tags.iter().any(|t| t == want)
        {
            continue;
        }
        docs.push(json!({
            "id": doc_id,
            "family": doc_family,
            "slug": slug,
            "title": concept.title.clone().unwrap_or(doc_id.clone()),
            "status": doc_status,
            "tags": concept.tags,
            "links": link_counts.get(&doc_id).copied().unwrap_or(0),
            "source": concept.ext_str("doc_source").unwrap_or(""),
            "updated": concept.timestamp.clone().unwrap_or_default(),
        }));
    }
    docs.sort_by(|a, b| {
        a["family"]
            .as_str()
            .unwrap_or("")
            .cmp(b["family"].as_str().unwrap_or(""))
            .then(
                a["title"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["title"].as_str().unwrap_or("")),
            )
    });
    let total: i64 = families.values().filter_map(Value::as_i64).sum();
    json!({
        "docs": docs,
        "families": Value::Object(families),
        "statuses": Value::Object(statuses),
        "total": total,
    })
}

/// One knowledge doc and rendered body, or None outside the namespace.
pub fn get_knowledge_doc(knowledge_dir: &str, doc_id: &str) -> Option<Value> {
    let bundle = Bundle::new(knowledge_dir);
    let concept = resolve_knowledge_doc(&bundle, doc_id)?;
    let (html, toc) = render_markdown_with_toc(&concept.body);
    let bare_id = normalize_doc_id(&bundle, &concept.concept_id);
    let (family, slug) = split_doc_id(&bare_id);
    Some(json!({
        "id": bare_id,
        "family": family,
        "slug": slug,
        "title": concept.title.clone().unwrap_or_else(|| bare_id.clone()),
        "status": concept.ext_str("doc_status").unwrap_or("active"),
        "tags": concept.tags,
        "source": concept.ext_str("doc_source").unwrap_or(""),
        "resource": concept.resource.clone().unwrap_or_default(),
        "updated": concept.timestamp.clone().unwrap_or_default(),
        "html": html,
        "toc": toc,
    }))
}

/// Rows grouped under their relation, groups sorted by relation name.
fn group_related(related: Vec<Value>) -> Vec<Value> {
    let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for row in related {
        let relation = row["relation"].as_str().unwrap_or("").to_string();
        groups.entry(relation).or_default().push(row);
    }
    groups
        .into_iter()
        .map(|(relation, rows)| json!({"relation": relation, "rows": rows}))
        .collect()
}

/// Neighbors under `knowledge/` only: the page links lead nowhere for other entries.
fn related_docs(conn: &rusqlite::Connection, bundle: &Bundle, doc_id: &str) -> Vec<Value> {
    read::neighbours(conn, bundle, doc_id)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|neighbour| {
            let Linked::Entry { id, concept } = neighbour.linked else {
                return None;
            };
            if !id.starts_with("knowledge/") {
                return None;
            }
            let (family, slug) = split_doc_id(&id);
            Some(json!({
                "doc_id": id,
                "title": shown(concept.title.as_deref().unwrap_or("")),
                "relation": shown(&neighbour.relation),
                "kind": neighbour.kind,
                "provenance": neighbour.origin,
                "created_at": neighbour.created_at,
                "direction": neighbour.direction,
                "family": family,
                "slug": slug,
            }))
        })
        .collect()
}

/// The ordered supersede chain, or [] when unavailable or malformed.
fn doc_chain(conn: Option<&rusqlite::Connection>, bundle: &Bundle, doc_id: &str) -> Vec<Value> {
    let Some(conn) = conn else {
        return Vec::new();
    };
    tools_km::supersede_chain(conn, bundle, doc_id)
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|member| {
            let (family, slug) = split_doc_id(&member.concept_id);
            json!({
                "concept_id": member.concept_id,
                "title": member.title.unwrap_or_default(),
                "doc_status": member.doc_status,
                "relation": member.relation.map(Value::from).unwrap_or(Value::Null),
                "family": family,
                "slug": slug,
            })
        })
        .collect()
}

/// The doc's code links; a symbol also carries its place and a graph link.
fn doc_refs(conn: Option<&rusqlite::Connection>, doc_id: &str, store_key: &str) -> Vec<Value> {
    let Some(conn) = conn else { return Vec::new() };
    let store_suffix = if store_key.is_empty() {
        String::new()
    } else {
        format!("&store={}", super::shell::urlencode(store_key))
    };
    read::code_links_of(conn, doc_id)
        .unwrap_or_default()
        .into_iter()
        .map(|link| {
            let (text, place, href) = if link.target_kind == "symbol" {
                let place = match link.line {
                    Some(line) => format!("{}:{line}", link.path),
                    None => link.path,
                };
                // The graph view looks a symbol up by its bare name.
                let bare_name = graph::find_definition(conn, &link.name, 1)
                    .ok()
                    .and_then(|rows| rows.into_iter().next())
                    .map(|row| row.name);
                let focus = bare_name.as_deref().unwrap_or(&link.name);
                let href = symbol_graph_href(focus, &store_suffix);
                (link.name, place, href)
            } else {
                (link.path, String::new(), String::new())
            };
            json!({
                "ref": shown(&text),
                "ref_kind": link.target_kind,
                "place": shown(&place),
                "href": href,
            })
        })
        .collect()
}

/// Ingest provenance, preferring a staged manifest row over recorded resource.
fn doc_provenance(doc: &Value, workspace: Option<&str>) -> Value {
    let mut manifest_path = String::new();
    let mut manifest_exists = false;
    let mut row: Value = Value::Null;
    if let Some(workspace) = workspace {
        let path = Path::new(workspace).join(".cairn/ingest-outbox/manifest.json");
        manifest_path = path.to_string_lossy().into_owned();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(manifest) = serde_json::from_str::<Value>(&text) {
                manifest_exists = true;
                for candidate in manifest
                    .get("rows")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    if candidate.get("concept_id").and_then(Value::as_str) == doc["id"].as_str() {
                        row = candidate.clone();
                        break;
                    }
                }
            }
        } else {
            manifest_exists = path.exists();
        }
    }
    let resource = doc
        .get("resource")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let mut repo = resource.split('/').next().unwrap_or("").to_string();
    let mut source_path = resource.to_string();
    if !row.is_null() {
        repo = row
            .get("repo")
            .and_then(Value::as_str)
            .filter(|r| !r.is_empty())
            .map(String::from)
            .unwrap_or(repo);
        source_path = row
            .get("source_path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or(source_path);
    }
    json!({
        "doc_source": doc.get("source").and_then(Value::as_str).unwrap_or(""),
        "repo": repo,
        "source_path": source_path,
        "manifest": {"path": manifest_path, "exists": manifest_exists, "row": row},
        "staged": !resource.is_empty() || !row.is_null(),
    })
}

/// Knowledge identity, body, relationships, refs, and provenance.
pub fn get_knowledge_doc_detail(
    conn: Option<&rusqlite::Connection>,
    knowledge_dir: &str,
    doc_id: &str,
    workspace: Option<&str>,
    store_key: &str,
) -> Option<Value> {
    let mut doc = get_knowledge_doc(knowledge_dir, doc_id)?;
    let bundle = Bundle::new(knowledge_dir);
    let bare_id = doc["id"].as_str().unwrap_or("").to_string();
    let related = match conn {
        Some(conn) => related_docs(conn, &bundle, &bare_id),
        None => Vec::new(),
    };
    doc["related"] = Value::from(related.clone());
    doc["related_groups"] = Value::from(group_related(related));
    doc["chain"] = Value::from(doc_chain(conn, &bundle, &bare_id));
    doc["refs"] = Value::from(doc_refs(conn, &bare_id, store_key));
    doc["provenance"] = doc_provenance(&doc, workspace);
    Some(doc)
}

/// Resolvable knowledge/memory nodes and deduplicated relationship edges.
pub fn get_knowledge_graph(conn: Option<&rusqlite::Connection>, knowledge_dir: &str) -> Value {
    let bundle = Bundle::new(knowledge_dir);
    let mut nodes: Vec<Value> = Vec::new();
    let mut memories: Vec<(String, Concept)> = Vec::new();
    for cid in bundle.list_concepts(Some("knowledge/")) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let doc_id = normalize_doc_id(&bundle, &cid);
        let (family, _slug) = split_doc_id(&doc_id);
        nodes.push(json!({
            "id": doc_id,
            "title": concept.title.clone().unwrap_or_else(|| doc_id.clone()),
            "family": family,
            "status": concept.ext_str("doc_status").unwrap_or("active"),
            "kind": "doc",
        }));
    }
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let (tier, _slug) = split_doc_id(&cid);
        nodes.push(json!({
            "id": cid,
            "title": concept.title.clone().unwrap_or_else(|| cid.clone()),
            "family": tier.clone(),
            "status": concept.ext_str("memory_status").map(String::from).unwrap_or(tier),
            "kind": "memory",
        }));
        memories.push((cid, concept));
    }
    nodes.sort_by(|a, b| {
        a["id"]
            .as_str()
            .unwrap_or("")
            .cmp(b["id"].as_str().unwrap_or(""))
    });
    let node_ids: std::collections::BTreeSet<String> = nodes
        .iter()
        .filter_map(|n| n["id"].as_str().map(String::from))
        .collect();
    let mut edges: Vec<Value> = Vec::new();
    let mut seen: std::collections::BTreeSet<(String, String, String, String)> = Default::default();
    let mut add_edge = |source: &str, target: &str, relation: &str, kind: &str| {
        let key = (
            source.to_string(),
            target.to_string(),
            relation.to_string(),
            kind.to_string(),
        );
        if seen.contains(&key) || !node_ids.contains(source) || !node_ids.contains(target) {
            return;
        }
        seen.insert(key);
        edges.push(json!({
            "source": source, "target": target,
            "relation": relation, "kind": kind,
        }));
    };
    if let Some(conn) = conn {
        let Ok(links) = read::all_entry_links(conn) else {
            return Value::Null;
        };
        for link in links {
            add_edge(
                &link.doc_id,
                &link.related_id,
                &shown(&link.relation),
                &link.kind,
            );
        }
    }
    // Memory supersedes pairs drawn two-way, matching the index's mirrored rows.
    for (cid, concept) in &memories {
        let mut pairs: Vec<(String, String)> = ext_list(concept, "memory_supersedes")
            .into_iter()
            .map(|older| (cid.clone(), older))
            .collect();
        if let Some(newer) = concept.ext_str("memory_superseded_by") {
            pairs.push((newer.to_string(), cid.clone()));
        }
        for (newer, older) in pairs {
            add_edge(&newer, &older, "supersedes", "extracted");
            add_edge(&older, &newer, "superseded-by", "extracted");
        }
    }
    let count = edges.len();
    json!({
        "nodes": nodes,
        "edges": edges,
        "metadata": {"node_count": nodes.len(), "edge_count": count},
    })
}

/// Memory identity and readable supersedes neighbors without phantoms.
fn memory_inspect(bundle: &Bundle, memory_id: &str) -> Option<Value> {
    let normalized = normalize_doc_id(bundle, memory_id);
    if !normalized.starts_with("memory/") {
        return None;
    }
    let concept = bundle.read_concept(&normalized).ok()?;
    let (tier, slug) = split_doc_id(&normalized);
    let mut related: Vec<Value> = Vec::new();
    let mut add_neighbor = |neighbor_id: &str, relation: &str, direction: &str| {
        let Ok(neighbor) = bundle.read_concept(neighbor_id) else {
            return;
        };
        let (family, slug) = split_doc_id(neighbor_id);
        related.push(json!({
            "doc_id": neighbor_id,
            "title": neighbor.title.clone().unwrap_or_else(|| neighbor_id.to_string()),
            "relation": relation,
            "kind": "extracted",
            "direction": direction,
            "family": family,
            "slug": slug,
        }));
    };
    for older in ext_list(&concept, "memory_supersedes") {
        add_neighbor(&older, "supersedes", "outgoing");
    }
    if let Some(newer) = concept.ext_str("memory_superseded_by") {
        add_neighbor(newer, "superseded-by", "incoming");
    }
    let groups = group_related(related.clone());
    Some(json!({
        "found": true,
        "kind": "memory",
        "id": normalized,
        "family": tier,
        "slug": slug,
        "title": concept.title.clone().unwrap_or_else(|| normalized.clone()),
        "status": concept.ext_str("memory_status").map(String::from).unwrap_or_else(|| tier.clone()),
        "tags": concept.tags,
        "related": related,
        "related_groups": groups,
    }))
}

/// One knowledge/memory inspect payload, None for an unknown id.
pub fn get_knowledge_graph_inspect(
    conn: Option<&rusqlite::Connection>,
    knowledge_dir: &str,
    doc_id: &str,
) -> Option<Value> {
    let bundle = Bundle::new(knowledge_dir);
    if doc_id.starts_with("memory/") {
        return memory_inspect(&bundle, doc_id);
    }
    let concept = resolve_knowledge_doc(&bundle, doc_id)?;
    let bare_id = normalize_doc_id(&bundle, &concept.concept_id);
    let (family, slug) = split_doc_id(&bare_id);
    let related = match conn {
        Some(conn) => related_docs(conn, &bundle, &bare_id),
        None => Vec::new(),
    };
    let groups = group_related(related.clone());
    Some(json!({
        "found": true,
        "kind": "doc",
        "id": bare_id,
        "family": family,
        "slug": slug,
        "title": concept.title.clone().unwrap_or_else(|| bare_id.clone()),
        "status": concept.ext_str("doc_status").unwrap_or("active"),
        "tags": concept.tags,
        "related": related,
        "related_groups": groups,
    }))
}

// --- editor file payload ---

/// Memories mentioning the path or module, newest first.
fn relevant_memories(bundle: &Bundle, path: &str, module: &str) -> Vec<Value> {
    let needles: Vec<String> = {
        let mut set: std::collections::BTreeSet<String> = Default::default();
        if !path.is_empty() {
            set.insert(path.to_string());
        }
        if !module.is_empty() {
            set.insert(module.to_string());
        }
        set.into_iter().collect()
    };
    if needles.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(i64, String, Concept)> = Vec::new();
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let haystacks = [
            concept.resource.clone().unwrap_or_default(),
            concept.title.clone().unwrap_or_default(),
            concept.body.clone(),
        ];
        if !needles
            .iter()
            .any(|needle| haystacks.iter().any(|hay| hay.contains(needle.as_str())))
        {
            continue;
        }
        let ts = concept
            .timestamp
            .as_deref()
            .and_then(super::env::parse_iso_utc)
            .unwrap_or_else(epoch);
        scored.push((ts, cid, concept));
    }
    scored.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    scored
        .into_iter()
        .map(|(_, cid, concept)| {
            json!({
                "id": cid,
                "type": concept.ext_str("memory_type").map(String::from).unwrap_or(concept.type_.clone()),
                "title": concept.title.clone().unwrap_or_default(),
                "body": concept.body,
            })
        })
        .collect()
}

/// The file's module and relevant memories.
pub fn editor_file_payload(knowledge_dir: &str, path: &str) -> Value {
    let bundle = Bundle::new(knowledge_dir);
    let module = std::path::Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    json!({
        "path": path,
        "module": module,
        "memories": relevant_memories(&bundle, path, &module),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle_dir(tag: &str) -> String {
        let root = std::env::temp_dir().join(format!("cairn-kb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root.to_string_lossy().into_owned()
    }

    fn write_concept(root: &str, id: &str, frontmatter: &str, body: &str) {
        let path = std::path::Path::new(root).join(format!("{id}.md"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("---\n{frontmatter}---\n{body}")).unwrap();
    }

    #[test]
    fn memories_list_filter_and_sort() {
        let root = bundle_dir("mem");
        write_concept(
            &root,
            "memory/tribal/alpha",
            "type: decision\ntitle: Alpha\ngenerated:\n  at: 2026-01-02T00:00:00Z\nmemory_type: decision\n",
            "alpha body",
        );
        write_concept(
            &root,
            "memory/raw/beta",
            "type: pattern\ntitle: Beta\ngenerated:\n  at: 2026-01-03T00:00:00Z\nmemory_type: pattern\n",
            "beta body",
        );
        let all = get_recent_memories(&root, None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["id"], "memory/raw/beta", "newest first");
        let decisions = get_recent_memories(&root, Some("decision"));
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0]["tier"], "tribal");
        assert_eq!(decisions[0]["slug"], "alpha");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn memory_detail_renders_body_and_neighbors() {
        let root = bundle_dir("memdetail");
        write_concept(
            &root,
            "memory/tribal/new",
            "type: decision\ntitle: New\ngenerated:\n  at: 2026-01-02T00:00:00Z\nmemory_supersedes:\n  - memory/tribal/old\n",
            "# Heading\n\nbody text\n",
        );
        write_concept(
            &root,
            "memory/tribal/old",
            "type: decision\ntitle: Old\n",
            "old body",
        );
        let detail = get_memory_detail(&root, "memory/tribal/new").unwrap();
        assert_eq!(detail["title"], "New");
        assert!(
            detail["html"].as_str().unwrap().contains("<h1"),
            "{}",
            detail["html"]
        );
        assert_eq!(detail["supersedes"][0]["title"], "Old");
        assert_eq!(detail["supersedes"][0]["tier"], "tribal");
        assert_eq!(detail["status"], "tribal");
        assert!(get_memory_detail(&root, "knowledge/nope").is_none());
        assert!(get_memory_detail(&root, "memory/tribal/missing").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn knowledge_docs_catalog_counts_filters() {
        let root = bundle_dir("kbdocs");
        write_concept(
            &root,
            "knowledge/business-rule/rule-a",
            "type: business-rule\ntitle: Rule A\ndoc_status: active\ntags:\n  - auth\n",
            "body",
        );
        write_concept(
            &root,
            "knowledge/spec/spec-b",
            "type: spec\ntitle: Spec B\ndoc_status: superseded\n",
            "body",
        );
        let catalog = list_knowledge_docs(None, &root, None, None, None);
        assert_eq!(catalog["total"], 2);
        assert_eq!(catalog["families"]["business-rule"], 1);
        assert_eq!(catalog["statuses"]["superseded"], 1);
        let filtered = list_knowledge_docs(None, &root, Some("spec"), Some("superseded"), None);
        assert_eq!(filtered["docs"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["docs"][0]["title"], "Spec B");
        let tagged = list_knowledge_docs(None, &root, None, None, Some("auth"));
        assert_eq!(tagged["docs"].as_array().unwrap().len(), 1);
        let doc = get_knowledge_doc(&root, "knowledge/business-rule/rule-a").unwrap();
        assert_eq!(doc["family"], "business-rule");
        assert_eq!(doc["slug"], "rule-a");
        assert!(
            get_knowledge_doc(&root, "memory/tribal/x").is_none(),
            "foreign namespace refused"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn knowledge_graph_draws_supersede_pairs_two_way() {
        let root = bundle_dir("kg");
        write_concept(
            &root,
            "knowledge/decision/kd-1",
            "type: decision\ntitle: KD1\n",
            "body",
        );
        write_concept(
            &root,
            "memory/tribal/m1",
            "type: decision\ntitle: M1\nmemory_supersedes:\n  - memory/tribal/m2\n",
            "body",
        );
        write_concept(
            &root,
            "memory/tribal/m2",
            "type: decision\ntitle: M2\n",
            "body",
        );
        let graph = get_knowledge_graph(None, &root);
        assert_eq!(graph["metadata"]["node_count"], 3);
        assert_eq!(
            graph["metadata"]["edge_count"], 2,
            "supersedes + superseded-by"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editor_file_finds_memories() {
        let root = bundle_dir("editor");
        write_concept(
            &root,
            "memory/raw/m",
            "type: mistake\ntitle: M\nresource: src/cairn/dashboard/app.py\n",
            "watch out",
        );
        let payload = editor_file_payload(&root, "src/cairn/dashboard/app.py");
        assert_eq!(payload["module"], "src/cairn/dashboard");
        assert_eq!(payload["memories"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn related_docs_preserve_real_created_at_timestamps() {
        let root = bundle_dir("related-real");
        write_concept(
            &root,
            "knowledge/spec/doc-a",
            "type: spec\ntitle: Doc A\n",
            "body a",
        );
        write_concept(
            &root,
            "knowledge/spec/doc-b",
            "type: spec\ntitle: Doc B\n",
            "body b",
        );
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE knowledge_edges (
                doc_id TEXT NOT NULL, related_id TEXT NOT NULL,
                relation TEXT NOT NULL, kind TEXT NOT NULL,
                provenance TEXT, created_at REAL
             );
             INSERT INTO knowledge_edges (doc_id, related_id, relation, kind, provenance, created_at)
             VALUES ('knowledge/spec/doc-a', 'knowledge/spec/doc-b', 'relates-to', 'curated', 'frontmatter', 1732924800.5);",
        )
        .unwrap();
        let detail =
            get_knowledge_doc_detail(Some(&conn), &root, "knowledge/spec/doc-a", None, "").unwrap();
        let related = detail["related"].as_array().unwrap();
        assert_eq!(related.len(), 1, "REAL created_at row must not be dropped");
        assert_eq!(related[0]["doc_id"], "knowledge/spec/doc-b");
        assert_eq!(related[0]["created_at"].as_f64(), Some(1732924800.5));
        let inspect =
            get_knowledge_graph_inspect(Some(&conn), &root, "knowledge/spec/doc-a").unwrap();
        assert_eq!(inspect["related"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn memory_detail_blocks_traversal() {
        let root = bundle_dir("traversal");
        write_concept(
            &root,
            "compass/src-app",
            "type: Compass\ntitle: App Guide\nresource: src/app\n",
            "real compass guide",
        );
        assert!(
            get_memory_detail(&root, "memory/compass/src-app").is_none(),
            "parent traversal must not read outside memory/"
        );
        assert!(
            get_knowledge_graph_inspect(None, &root, "memory/compass/src-app").is_none(),
            "inspect must not read outside memory/"
        );
        assert!(
            get_memory_detail(&root, "memory/tribal/missing").is_none(),
            "unknown memory id stays None"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
