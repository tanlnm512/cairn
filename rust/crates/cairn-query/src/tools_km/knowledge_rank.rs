//! Knowledge document ranking: weighted keyword and vector rankings, their legacy merge, and graph bridging.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_search::{
    SemanticEnv, cosine_scan, embed_query, semantic_env, semantic_provenance,
};

use super::bundle::Bundle;
use super::concept::{Concept, str_vec};
use super::knowledge_docs::normalize_doc_id;
use super::util::{ToolError, simple_tokenize, ys};

const WEIGHT_TITLE: usize = 10;
const WEIGHT_DESCRIPTION: usize = 5;
const WEIGHT_TAGS: usize = 5;
const WEIGHT_BODY: usize = 1;

pub(super) fn doc_visible(concept: &Concept, include_archived: bool) -> bool {
    if include_archived {
        return true;
    }
    concept.ext_str("doc_status").unwrap_or("active") != "archived"
}

/// One scored knowledge-search hit.
#[derive(Debug, Clone)]
pub struct KnowledgeHit {
    pub concept_id: String,
    pub title: String,
    pub doc_type: String,
    pub score: f64,
    pub provenance: String,
    pub affects_modules: Vec<String>,
    pub affects_repos: Vec<String>,
    pub chunk: String,
    pub graph_deps: Vec<(String, Yaml)>,
}

const DEFAULT_KNOWLEDGE_SEMANTIC_THRESHOLD: f64 = 0.1;

/// Scored knowledge search (lexical, semantic hits appended) with graph bridging.
pub fn search_knowledge_docs(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    search_knowledge_docs_with_threshold(
        conn,
        bundle,
        query,
        limit,
        DEFAULT_KNOWLEDGE_SEMANTIC_THRESHOLD,
    )
}

/// Scored knowledge search with an explicit cosine similarity threshold for semantic hits.
pub fn search_knowledge_docs_with_threshold(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
    threshold: f64,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    let mut results = keyword_knowledge_docs(conn, bundle, query, limit)?;
    if results.len() < limit {
        let seen: HashSet<String> = results.iter().map(|r| r.concept_id.clone()).collect();
        for hit in semantic_knowledge_search(conn, bundle, query, limit - results.len(), threshold)
        {
            if seen.contains(&hit.concept_id) {
                continue;
            }
            results.push(hit);
        }
    }
    let mut repo_cache: HashMap<String, Yaml> = HashMap::new();
    let namespaces = if results.iter().any(|r| !r.affects_repos.is_empty()) {
        Some(load_namespaces())
    } else {
        None
    };
    if let Some(namespaces) = namespaces.as_deref() {
        for r in &mut results {
            if !r.affects_repos.is_empty() {
                r.graph_deps =
                    graph_bridge_cached(conn, &r.affects_repos, namespaces, &mut repo_cache);
            }
        }
    }
    Ok(results)
}

fn ext_str_list(concept: &Concept, key: &str) -> Vec<String> {
    match concept.ext(key) {
        Some(v) => str_vec(v).into_iter().filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    }
}

fn chunk_of(concept: &Concept) -> String {
    format!(
        "{}\n{}",
        concept.description.as_deref().unwrap_or_default(),
        concept.body.chars().take(200).collect::<String>()
    )
}

/// Keyword-ranked active knowledge docs, at most `limit`: weighted token
/// matches plus graph-related docs, or a substring scan for one-token queries.
pub fn keyword_knowledge_docs(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    let include_archived = false;
    let tokens = simple_tokenize(query, None);
    if tokens.is_empty() {
        return lexical_search_substring(bundle, query, limit, include_archived);
    }
    if tokens.len() == 1 {
        return lexical_search_substring(bundle, &tokens[0], limit, include_archived);
    }
    let knowledge_cids = bundle.list_concepts(Some("knowledge/"));
    let mut ranked: Vec<(usize, String, Concept)> = Vec::new();
    for cid in &knowledge_cids {
        let Ok(concept) = bundle.read_concept(cid) else {
            continue;
        };
        if !doc_visible(&concept, include_archived) {
            continue;
        }
        let title_lower = concept.title.as_deref().unwrap_or_default().to_lowercase();
        let desc_lower = concept
            .description
            .as_deref()
            .unwrap_or_default()
            .to_lowercase();
        let body_lower = concept.body.to_lowercase();
        let tags_joined = concept.tags.join(" ").to_lowercase();
        let mut score = 0;
        for tok in &tokens {
            if title_lower.contains(tok.as_str()) {
                score += WEIGHT_TITLE;
            }
            if desc_lower.contains(tok.as_str()) {
                score += WEIGHT_DESCRIPTION;
            }
            if tags_joined.contains(tok.as_str()) {
                score += WEIGHT_TAGS;
            }
            if body_lower.contains(tok.as_str()) {
                score += WEIGHT_BODY;
            }
        }
        if score > 0 {
            ranked.push((score, cid.clone(), concept));
        }
    }
    ranked.sort_by_key(|(score, _cid, _concept)| std::cmp::Reverse(*score));

    let mut out: Vec<KnowledgeHit> = Vec::new();
    let mut expansion_budget = limit / 2;
    let mut expanded_ids: HashSet<String> = HashSet::new();
    for (score, cid, concept) in ranked.iter().take(limit) {
        out.push(KnowledgeHit {
            concept_id: cid.clone(),
            title: concept.title.clone().unwrap_or_default(),
            doc_type: cid.split('/').nth(1).unwrap_or("unknown").to_string(),
            score: *score as f64,
            provenance: "lexical_knowledge".into(),
            affects_modules: ext_str_list(concept, "affects_modules"),
            affects_repos: ext_str_list(concept, "affects_repos"),
            chunk: chunk_of(concept),
            graph_deps: Vec::new(),
        });
        if expansion_budget > 0 {
            let related = find_related(
                conn,
                bundle,
                cid,
                *score as f64,
                &ranked,
                &expanded_ids,
                include_archived,
            )?;
            for (rel_cid, rel_score, rel_concept) in related.into_iter().take(expansion_budget) {
                out.push(KnowledgeHit {
                    doc_type: rel_cid.split('/').nth(1).unwrap_or("unknown").to_string(),
                    concept_id: rel_cid.clone(),
                    title: rel_concept.title.clone().unwrap_or_default(),
                    score: rel_score,
                    provenance: "lexical_knowledge_expanded".into(),
                    affects_modules: ext_str_list(&rel_concept, "affects_modules"),
                    affects_repos: ext_str_list(&rel_concept, "affects_repos"),
                    chunk: chunk_of(&rel_concept),
                    graph_deps: Vec::new(),
                });
                expanded_ids.insert(rel_cid);
                expansion_budget -= 1;
            }
        }
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                let a_exp = a.provenance == "lexical_knowledge_expanded";
                let b_exp = b.provenance == "lexical_knowledge_expanded";
                a_exp.cmp(&b_exp)
            })
            .then_with(|| a.concept_id.cmp(&b.concept_id))
    });
    out.truncate(limit);
    Ok(out)
}

fn lexical_search_substring(
    bundle: &Bundle,
    query: &str,
    limit: usize,
    include_archived: bool,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    let hits = bundle.search_scored(query, Some("knowledge/"), None)?;
    let mut out = Vec::new();
    for (score, c) in hits {
        if !doc_visible(&c, include_archived) {
            continue;
        }
        let rel_id = bundle.relativize_id(&c.concept_id);
        out.push(KnowledgeHit {
            doc_type: rel_id.split('/').nth(1).unwrap_or("unknown").to_string(),
            concept_id: rel_id,
            title: c.title.clone().unwrap_or_default(),
            score: score as f64,
            provenance: "lexical_knowledge".into(),
            affects_modules: ext_str_list(&c, "affects_modules"),
            affects_repos: ext_str_list(&c, "affects_repos"),
            chunk: chunk_of(&c),
            graph_deps: Vec::new(),
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

fn find_related(
    conn: &Connection,
    bundle: &Bundle,
    parent_id: &str,
    parent_score: f64,
    scored: &[(usize, String, Concept)],
    already_in_results: &HashSet<String>,
    include_archived: bool,
) -> Result<Vec<(String, f64, Concept)>, ToolError> {
    let mut related = Vec::new();
    let mut seen = HashSet::new();
    for cid in declared_neighbors(conn, bundle, parent_id) {
        if seen.contains(&cid)
            || already_in_results.contains(&cid)
            || scored.iter().any(|(_, c, _)| *c == cid)
        {
            continue;
        }
        seen.insert(cid.clone());
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if !doc_visible(&concept, include_archived) {
            continue;
        }
        related.push((cid, (parent_score * 0.5).max(0.5), concept));
    }
    // f64 scores have no Ord; scores are finite so partial_cmp is total here.
    #[allow(clippy::unnecessary_sort_by)]
    related.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    Ok(related)
}

// Declared links between knowledge documents only, so other graph links never change search.
fn declared_neighbors(conn: &Connection, bundle: &Bundle, parent_id: &str) -> Vec<String> {
    let normalized = normalize_doc_id(bundle, parent_id);
    let mut out = Vec::new();
    for (column, other) in [("doc_id", "related_id"), ("related_id", "doc_id")] {
        let sql = format!(
            "SELECT {other} FROM knowledge_edges WHERE {column} = ? AND kind = 'extracted' \
             AND provenance IN ('declared', 'frontmatter:relates_to') \
             AND {other} LIKE 'knowledge/%' ORDER BY {other}"
        );
        let rows: Vec<String> = match conn.prepare(&sql).and_then(|mut stmt| {
            stmt.query_map(rusqlite::params![normalized], |r| r.get(0))?
                .collect()
        }) {
            Ok(rows) => rows,
            Err(_) => return out,
        };
        for cid in rows {
            if bundle.read_concept(&cid).is_err() {
                continue; // deleted between rebuilds: never a phantom neighbor
            }
            out.push(cid);
        }
    }
    out
}

/// Whether any knowledge document holds a vector embedded with `env`'s model.
pub fn knowledge_vectors_exist(conn: &Connection, env: &SemanticEnv) -> bool {
    conn.query_row(
        "SELECT 1 FROM knowledge_embeddings WHERE model = ? LIMIT 1",
        [&env.model],
        |_| Ok(()),
    )
    .is_ok()
}

fn semantic_knowledge_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
    threshold: f64,
) -> Vec<KnowledgeHit> {
    const POOL: usize = 8;
    if limit == 0 {
        return Vec::new();
    }
    let env = semantic_env();
    if !knowledge_vectors_exist(conn, &env) {
        return Vec::new();
    }
    let Ok((q_blob, q_dim)) = embed_query(&env, query) else {
        return Vec::new();
    };
    vector_knowledge_docs(
        conn,
        bundle,
        &env,
        (&q_blob, q_dim),
        threshold,
        POOL.min(limit),
    )
}

/// Active knowledge docs ranked by their best chunk's cosine to the
/// pre-embedded `query_vec` under `env`'s model, at or above `threshold`, at
/// most `limit`; any failure yields an empty list.
pub fn vector_knowledge_docs(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    query_vec: (&[u8], usize),
    threshold: f64,
    limit: usize,
) -> Vec<KnowledgeHit> {
    const SCAN_LIMIT: i64 = 50_000;
    const CHUNK_BATCH: usize = 256;
    if limit == 0 {
        return Vec::new();
    }
    let (q_blob, q_dim) = query_vec;
    let mut best_by_doc: HashMap<String, f64> = HashMap::new();
    let mut score_chunk = |ids: &mut Vec<String>, vecs: &mut Vec<(Vec<u8>, i64)>| {
        if vecs.is_empty() {
            return;
        }
        for (score, index) in cosine_scan(q_blob, q_dim, vecs, threshold) {
            let doc_id = &ids[index];
            best_by_doc
                .entry(doc_id.clone())
                .and_modify(|s| {
                    if score > *s {
                        *s = score;
                    }
                })
                .or_insert(score);
        }
        ids.clear();
        vecs.clear();
    };
    if let Ok(mut stmt) =
        conn.prepare("SELECT doc_id, vec, dim FROM knowledge_embeddings WHERE model = ? LIMIT ?")
        && let Ok(rows) = stmt.query_map(rusqlite::params![&env.model, SCAN_LIMIT], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
    {
        let mut ids: Vec<String> = Vec::with_capacity(CHUNK_BATCH);
        let mut vecs: Vec<(Vec<u8>, i64)> = Vec::with_capacity(CHUNK_BATCH);
        for row in rows.flatten() {
            ids.push(row.0);
            vecs.push((row.1, row.2));
            if vecs.len() >= CHUNK_BATCH {
                score_chunk(&mut ids, &mut vecs);
            }
        }
        score_chunk(&mut ids, &mut vecs);
    }
    let mut ranked: Vec<(String, f64)> = best_by_doc.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let prov = semantic_provenance(env);
    let mut out: Vec<KnowledgeHit> = Vec::new();
    for (doc_id, score) in ranked {
        let Ok(concept) = bundle.read_concept(&doc_id) else {
            continue;
        };
        if !doc_visible(&concept, false) {
            continue;
        }
        out.push(KnowledgeHit {
            doc_type: doc_id.split('/').nth(1).unwrap_or("unknown").to_string(),
            concept_id: doc_id,
            title: concept.title.clone().unwrap_or_default(),
            score,
            provenance: prov.clone(),
            affects_modules: ext_str_list(&concept, "affects_modules"),
            affects_repos: ext_str_list(&concept, "affects_repos"),
            chunk: chunk_of(&concept),
            graph_deps: Vec::new(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn graph_bridge_cached(
    conn: &Connection,
    repos: &[String],
    namespaces: &[(String, String)],
    cache: &mut HashMap<String, Yaml>,
) -> Vec<(String, Yaml)> {
    let mut out = Vec::new();
    for repo in repos {
        let deps = cache.entry(repo.clone()).or_insert_with(|| {
            match cross_repo_deps(conn, repo, namespaces) {
                Ok(deps) => deps,
                Err(_) => Yaml::Hash({
                    let mut h = Hash::new();
                    h.insert(ys("error"), ys("repo not found in graph"));
                    h
                }),
            }
        });
        out.push((repo.clone(), deps.clone()));
    }
    out
}

fn cross_repo_deps(
    conn: &Connection,
    repo: &str,
    namespaces: &[(String, String)],
) -> Result<Yaml, ToolError> {
    // Dependencies: imports in `repo` resolving into another repo's namespace.
    let mut deps: HashMap<String, (String, i64)> = HashMap::new();
    let rows: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT imported_path FROM imports WHERE file_id IN \
                 (SELECT id FROM files WHERE repo_id = ?)",
            )
            .map_err(|e| ToolError(e.to_string()))?;
        stmt.query_map(rusqlite::params![repo], |r| r.get::<_, String>(0))
            .map_err(|e| ToolError(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ToolError(e.to_string()))?
    };
    for path in rows {
        for (ns, owner) in namespaces {
            if (path == *ns || path.starts_with(&format!("{ns}."))) && owner != repo {
                let entry = deps.entry(owner.clone()).or_insert_with(|| (ns.clone(), 0));
                entry.1 += 1;
            }
        }
    }
    let mut dependencies: Vec<(i64, Yaml)> = deps
        .into_iter()
        .map(|(owner, (evidence, count))| {
            let yaml = Yaml::Hash({
                let mut h = Hash::new();
                h.insert(ys("repo"), ys(&owner));
                h.insert(ys("type"), ys("import"));
                h.insert(ys("evidence"), ys(&evidence));
                h.insert(ys("count"), Yaml::Integer(count));
                h
            });
            (count, yaml)
        })
        .collect();
    dependencies.sort_by_key(|(count, _)| std::cmp::Reverse(*count));

    // Dependents: other repos importing this repo's namespaces.
    let my_namespaces: Vec<&String> = namespaces
        .iter()
        .filter(|(_, owner)| owner == repo)
        .map(|(ns, _)| ns)
        .collect();
    let mut dependents: Vec<(i64, Yaml)> = Vec::new();
    if !my_namespaces.is_empty() {
        let where_clause: Vec<String> = my_namespaces
            .iter()
            .map(|_| "(imported_path = ? OR substr(imported_path, 1, ?) = ?)".to_string())
            .collect();
        let mut params: Vec<String> = vec![repo.to_string()];
        for ns in &my_namespaces {
            params.push((*ns).clone());
            params.push((ns.len() + 1).to_string());
            params.push(format!("{ns}."));
        }
        let sql = format!(
            "SELECT imported_path, repo_id FROM imports JOIN files ON imports.file_id = files.id \
             WHERE files.repo_id != ? AND ({})",
            where_clause.join(" OR ")
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            let mapped = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            });
            if let Ok(mapped) = mapped {
                let rows: Vec<(String, String)> =
                    mapped.collect::<Result<Vec<_>, _>>().unwrap_or_default();
                let mut dep_map: HashMap<String, i64> = HashMap::new();
                for (_path, other_repo) in rows {
                    *dep_map.entry(other_repo).or_insert(0) += 1;
                }
                dependents = dep_map
                    .into_iter()
                    .map(|(r, count)| {
                        let yaml = Yaml::Hash({
                            let mut h = Hash::new();
                            h.insert(ys("repo"), ys(&r));
                            h.insert(ys("type"), ys("import"));
                            h.insert(ys("count"), Yaml::Integer(count));
                            h
                        });
                        (count, yaml)
                    })
                    .collect();
                dependents.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
            }
        }
    }
    Ok(Yaml::Hash({
        let mut h = Hash::new();
        h.insert(
            ys("dependencies"),
            Yaml::Array(dependencies.into_iter().map(|(_, y)| y).collect()),
        );
        h.insert(
            ys("dependents"),
            Yaml::Array(dependents.into_iter().map(|(_, y)| y).collect()),
        );
        h
    }))
}

fn load_namespaces() -> Vec<(String, String)> {
    let parsed = std::env::var("CAIRN_REPO_NAMESPACES")
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
    if let Some(serde_json::Value::Object(map)) = parsed {
        let clean: Vec<(String, String)> = map
            .into_iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
            .filter(|(_, v)| !v.trim().is_empty())
            .collect();
        if !clean.is_empty() {
            return clean;
        }
    }
    [
        ("xyz.be.utils", "be-sdk"),
        ("xyz.be.customer.networking", "be-sdk"),
        ("xyz.be.customer.common", "be-sdk"),
        ("xyz.be.partner.common", "be-sdk"),
        ("xyz.be.common", "be-sdk"),
        ("xyz.be.networking", "be-sdk"),
        ("xyz.be.coreui", "be-core-ui"),
        ("xyz.be.newcoreui", "be-core-ui"),
        ("xyz.be.core_ui_v4", "be-core-ui"),
        ("xyz.be.core.ui", "be-core-ui"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}
