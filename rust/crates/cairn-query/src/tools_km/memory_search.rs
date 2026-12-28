//! Memory search: bi-temporal visibility, keyword and vector rankings with their scored fusion, recall references.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;

use crate::tools_search::{
    SemanticEnv, cosine_scan, embed_query, rrf_fuse, semantic_env, semantic_provenance,
};

use super::bundle::Bundle;
use super::concept::{Concept, scalar_repr};
use super::memory::{in_memory_namespace, is_pending, rel_cid, set_ext};
use super::util::{
    BASE_STOP_WORDS, ToolError, instant_key, iso_utc_now, parse_iso_ts, simple_tokenize,
    strip_private_data, unique_ref_id, ys,
};

pub(super) fn parse_instant(value: &str) -> Option<i64> {
    parse_iso_ts(value, true)
}

fn bound_key(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(_) | Yaml::Real(_) | Yaml::Integer(_) => {
            parse_instant(&scalar_repr(value)).map(instant_key)
        }
        _ => None,
    }
}

pub(super) fn valid_at(concept: &Concept, query_key: &str) -> bool {
    if concept
        .ext("valid_from")
        .and_then(bound_key)
        .is_some_and(|vf| vf.as_str() > query_key)
    {
        return false;
    }
    if concept
        .ext("valid_until")
        .and_then(bound_key)
        .is_some_and(|vu| vu.as_str() <= query_key)
    {
        return false;
    }
    true
}

/// True when `concept` is the latest version, reviewed, and valid at `query_key`.
pub fn memory_is_current(concept: &Concept, query_key: &str) -> bool {
    concept.ext_bool("memory_is_latest").unwrap_or(true)
        && !is_pending(concept)
        && valid_at(concept, query_key)
}

/// Which memories a search may return, by memory recall's rules.
#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryFilter<'a> {
    /// Tier prefix; `None` hides pending drafts.
    pub tier: Option<&'a str>,
    pub include_superseded: bool,
    /// ISO-8601 instant the memories must be valid at; `None` is now.
    pub as_of: Option<&'a str>,
}

struct Visibility<'a> {
    tier: Option<&'a str>,
    include_superseded: bool,
    query_key: String,
}

impl<'a> Visibility<'a> {
    fn new(filter: MemoryFilter<'a>) -> Result<Self, ToolError> {
        let instant = match filter.as_of {
            Some(a) => parse_instant(a)
                .ok_or_else(|| ToolError(format!("as_of must be an ISO-8601 date, got {a:?}")))?,
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
        };
        Ok(Self {
            tier: filter.tier,
            include_superseded: filter.include_superseded,
            query_key: instant_key(instant),
        })
    }

    fn visible(&self, concept: &Concept) -> bool {
        if self
            .tier
            .is_some_and(|t| !concept.ext_str("memory_tier").unwrap_or("").starts_with(t))
        {
            return false;
        }
        // Drafts answer only an explicit tier=pending ask.
        if self.tier.is_none() && is_pending(concept) {
            return false;
        }
        if !self.include_superseded && !concept.ext_bool("memory_is_latest").unwrap_or(true) {
            return false;
        }
        valid_at(concept, &self.query_key)
    }
}

/// Record sanitized memory references in one best-effort transaction.
pub fn record_references_batch(conn: &Connection, refs: &[(String, String)], session_id: &str) {
    if refs.is_empty() {
        return;
    }
    let now = iso_utc_now();
    let insert_all = |c: &Connection| {
        for (memory_path, context) in refs {
            let context = strip_private_data(context);
            let context: String = context.chars().take(200).collect();
            let _ = c.execute(
                "INSERT INTO memory_refs (id, memory_path, session_id, referenced_at, context) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![unique_ref_id(), memory_path, session_id, now, context],
            );
        }
    };
    if let Ok(tx) = conn.unchecked_transaction() {
        insert_all(&tx);
        let _ = tx.commit();
    } else {
        insert_all(conn);
    }
}

/// One reference whose context cairn wrote itself, so the privacy filter is skipped.
pub(crate) fn record_internal_reference(
    conn: &Connection,
    memory_path: &str,
    context: &str,
    session_id: &str,
) {
    let _ = conn.execute(
        "INSERT INTO memory_refs (id, memory_path, session_id, referenced_at, context) VALUES (?, ?, ?, ?, ?)",
        rusqlite::params![unique_ref_id(), memory_path, session_id, iso_utc_now(), context],
    );
}

fn lexical_memory_match(concepts: Vec<Concept>, query: &str) -> Vec<Concept> {
    let stop: HashSet<&str> = BASE_STOP_WORDS.iter().copied().collect();
    let tokens: Vec<String> = simple_tokenize(query, None)
        .into_iter()
        .filter(|t| !stop.contains(t.as_str()))
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, Concept)> = Vec::new();
    for c in concepts {
        let hay = format!(
            "{} {} {}",
            c.title.as_deref().unwrap_or_default(),
            c.description.as_deref().unwrap_or_default(),
            c.body
        )
        .to_lowercase();
        let hits = tokens.iter().filter(|t| hay.contains(t.as_str())).count();
        if hits > 0 {
            scored.push((hits, c));
        }
    }
    scored.sort_by_key(|(hits, _concept)| std::cmp::Reverse(*hits));
    scored.into_iter().map(|(_, c)| c).collect()
}

/// One query's memory rankings: the keyword and vector lists as concept ids,
/// and every memory in either list with its RRF score (k = 60), best first.
#[derive(Debug, Clone, Default)]
pub struct MemoryRankings {
    pub keyword: Vec<String>,
    pub vector: Vec<String>,
    pub scored: Vec<(Concept, f64)>,
}

/// Rank memories visible under `filter`: a keyword list and, given the
/// pre-embedded `query_vec`, a vector list under `env`'s model, each at most
/// `limit`, plus their scored fusion; records no memory reference.
pub fn rank_memories(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    env: &SemanticEnv,
    query_vec: Option<(&[u8], usize)>,
    filter: MemoryFilter<'_>,
    limit: usize,
) -> Result<MemoryRankings, ToolError> {
    let visibility = Visibility::new(filter)?;
    let mut keyword = keyword_memories(bundle, query, &visibility, limit)?;
    keyword.truncate(limit);
    let vector = query_vec
        .map(|q| vector_memories(conn, bundle, env, q, &visibility, limit))
        .unwrap_or_default();
    Ok(fuse_memories(keyword, vector))
}

/// Whether any memory holds a vector embedded with `env`'s model.
pub fn memory_vectors_exist(conn: &Connection, env: &SemanticEnv) -> bool {
    conn.query_row(
        "SELECT 1 FROM memory_embeddings WHERE model = ? LIMIT 1",
        [&env.model],
        |_| Ok(()),
    )
    .is_ok()
}

/// Search memories ranked by fused lexical + semantic matches (semantic gated
/// on the memory embedding table).
#[allow(clippy::too_many_arguments)]
pub fn search_memory(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    tier: Option<&str>,
    session_id: Option<&str>,
    include_superseded: bool,
    as_of: Option<&str>,
) -> Result<Vec<Concept>, ToolError> {
    let filter = MemoryFilter {
        tier,
        include_superseded,
        as_of,
    };
    let results = recall_for_code(conn, bundle, query, Some(query), filter)?;

    if let Some(sid) = session_id {
        let refs: Vec<(String, String)> = results
            .iter()
            .filter(|c| c.ext_str("memory_tier") == Some("tribal"))
            .map(|c| (rel_cid(bundle, &c.concept_id), query.to_string()))
            .collect();
        record_references_batch(conn, &refs, sid);
    }
    Ok(results)
}

/// Memories matching `words`, or `meaning` where they have vectors. Only `meaning` may reach
/// an embedding server, so text taken from code belongs in `words`.
pub(crate) fn recall_for_code(
    conn: &Connection,
    bundle: &Bundle,
    words: &str,
    meaning: Option<&str>,
    filter: MemoryFilter<'_>,
) -> Result<Vec<Concept>, ToolError> {
    const RECALL_LIMIT: usize = 20;
    let visibility = Visibility::new(filter)?;
    let keyword = keyword_memories(bundle, words, &visibility, RECALL_LIMIT)?;
    let vector = meaning
        .map(|query| memories_by_meaning(conn, bundle, query, &visibility, RECALL_LIMIT))
        .unwrap_or_default();
    let ranked = fuse_memories(keyword, vector).scored;
    Ok(ranked.into_iter().map(|(c, _score)| c).collect())
}

fn memories_by_meaning(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    visibility: &Visibility<'_>,
    limit: usize,
) -> Vec<Concept> {
    let any_vectors = conn
        .query_row("SELECT 1 FROM memory_embeddings LIMIT 1", [], |_| Ok(()))
        .is_ok();
    if !any_vectors {
        return Vec::new();
    }
    // Resolving a backend may contact an embedding server.
    let env = semantic_env();
    if !memory_vectors_exist(conn, &env) {
        return Vec::new();
    }
    let Ok((q_blob, q_dim)) = embed_query(&env, query) else {
        return Vec::new();
    };
    vector_memories(conn, bundle, &env, (&q_blob, q_dim), visibility, limit)
}

/// Substring-ranked visible memories, broadened by token overlap when the
/// substring pass finds two or fewer.
fn keyword_memories(
    bundle: &Bundle,
    query: &str,
    visibility: &Visibility<'_>,
    limit: usize,
) -> Result<Vec<Concept>, ToolError> {
    let mut hits: Vec<Concept> = bundle
        .search(query, Some(limit))?
        .into_iter()
        .filter(|c| c.concept_id.starts_with("memory/") || c.ext("memory_tier").is_some())
        .filter(|c| visibility.visible(c))
        .collect();
    if hits.len() <= 2 {
        let all_mem: Vec<Concept> = bundle
            .list_concepts(Some("memory/"))
            .into_iter()
            .filter_map(|cid| bundle.read_concept(&cid).ok())
            .filter(|c| visibility.visible(c))
            .collect();
        for c in lexical_memory_match(all_mem, query) {
            if !hits.iter().any(|h| h.concept_id == c.concept_id) {
                hits.push(c);
            }
        }
    }
    Ok(hits)
}

/// Each embedded memory once at its best-matching chunk, cosine-ranked above
/// 0.1; best-effort — any failure yields an empty list, never an error.
fn vector_memories(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    query_vec: (&[u8], usize),
    visibility: &Visibility<'_>,
    limit: usize,
) -> Vec<Concept> {
    const THRESHOLD: f64 = 0.1;
    let rows: Vec<(String, Vec<u8>, i64)> = (|| {
        let mut stmt = conn
            .prepare("SELECT doc_id, vec, dim FROM memory_embeddings WHERE model = ?")
            .ok()?;
        stmt.query_map([&env.model], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()
    })()
    .unwrap_or_default();
    if rows.is_empty() || limit == 0 {
        return Vec::new();
    }
    let (q_blob, q_dim) = query_vec;
    let vectors: Vec<(Vec<u8>, i64)> = rows
        .iter()
        .map(|(_, vec, dim)| (vec.clone(), *dim))
        .collect();
    let prov = semantic_provenance(env);
    let mut out: Vec<Concept> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (_score, index) in cosine_scan(q_blob, q_dim, &vectors, THRESHOLD) {
        if !seen.insert(rows[index].0.clone()) {
            continue; // keep only the best-scoring chunk per concept
        }
        let Ok(mut concept) = bundle.read_concept(&rows[index].0) else {
            continue; // row orphaned by a since-moved/deleted memory
        };
        if !in_memory_namespace(bundle, &concept) && concept.ext("memory_tier").is_none() {
            continue; // an embedding row left under a non-memory concept
        }
        if !visibility.visible(&concept) {
            continue;
        }
        set_ext(&mut concept.extensions, "provenance", ys(prov.as_str()));
        out.push(concept);
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn fuse_memories(keyword: Vec<Concept>, mut vector: Vec<Concept>) -> MemoryRankings {
    let keyword_ids: Vec<String> = keyword.iter().map(|c| c.concept_id.clone()).collect();
    let vector_ids: Vec<String> = vector.iter().map(|c| c.concept_id.clone()).collect();
    // The vector copy carries the provenance stamp that must survive into the
    // result, so it wins for any id found both ways; dual hits upgrade to "fused".
    let keyword_id_set: HashSet<&str> = keyword_ids.iter().map(String::as_str).collect();
    for c in &mut vector {
        if keyword_id_set.contains(c.concept_id.as_str()) {
            let prov = c
                .ext_str("provenance")
                .unwrap_or_default()
                .replace("semantic", "fused");
            set_ext(&mut c.extensions, "provenance", ys(prov.as_str()));
        }
    }
    let mut resolved: HashMap<String, Concept> = HashMap::new();
    for c in keyword.into_iter().chain(vector) {
        resolved.insert(c.concept_id.clone(), c);
    }
    let scored = rrf_fuse(&[keyword_ids.clone(), vector_ids.clone()], 60)
        .into_iter()
        .filter_map(|(cid, score)| resolved.remove(&cid).map(|c| (c, score)))
        .collect();
    MemoryRankings {
        keyword: keyword_ids,
        vector: vector_ids,
        scored,
    }
}

/// Count of memories (chunk-0 rows under `memory/`) embedded with `model`.
fn embed_memory_count(conn: &Connection, model: &str) -> Result<i64, rusqlite::Error> {
    conn.query_row(
        "SELECT COUNT(*) FROM memory_embeddings \
         WHERE model = ? AND chunk_index = 0 AND doc_id LIKE ?",
        rusqlite::params![model, "memory/%"],
        |r| r.get(0),
    )
}

/// The configured embedding model stamp, derived without probing any backend.
pub fn configured_embed_model() -> String {
    let name = crate::tools_search::backend_name();
    match name.as_str() {
        "local" | "hash" => crate::tools_search::HASH_MODEL.to_string(),
        "native" => crate::tools_search::NATIVE_MODEL.to_string(),
        "server" | "omlx" | "ollama" => crate::tools_search::server_model_stamp(&name)
            .unwrap_or_else(|_| crate::tools_search::HASH_MODEL.to_string()),
        _ => crate::tools_search::HASH_MODEL.to_string(),
    }
}

/// The "not yet embedded" hint under the configured embedding model, or empty.
pub fn unembedded_memory_hint(conn: &Connection, bundle: &Bundle) -> Result<String, ToolError> {
    let total = bundle.list_concepts(Some("memory/")).len();
    if total == 0 {
        return Ok(String::new());
    }
    let embedded = embed_memory_count(conn, &configured_embed_model())
        .map_err(|e| ToolError(e.to_string()))?;
    if embedded < total as i64 {
        return Ok(format!(
            "({} of {total} memories not yet embedded -- run `cairn memory embed` for semantic recall)",
            total as i64 - embedded
        ));
    }
    Ok(String::new())
}
