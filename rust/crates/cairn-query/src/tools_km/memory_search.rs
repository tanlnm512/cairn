//! Memory search: bi-temporal visibility, lexical and semantic fusion, recall references.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;

use crate::tools_search::{cosine_scan, embed_query, rrf_fuse, semantic_env, semantic_provenance};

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

fn visible(
    concept: &Concept,
    tier: Option<&str>,
    include_superseded: bool,
    query_key: &str,
) -> bool {
    if tier.is_some_and(|t| !concept.ext_str("memory_tier").unwrap_or("").starts_with(t)) {
        return false;
    }
    // Drafts answer only an explicit tier=pending ask.
    if tier.is_none() && is_pending(concept) {
        return false;
    }
    if !include_superseded && !concept.ext_bool("memory_is_latest").unwrap_or(true) {
        return false;
    }
    valid_at(concept, query_key)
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
    let instant = match as_of {
        Some(a) => parse_instant(a)
            .ok_or_else(|| ToolError(format!("as_of must be an ISO-8601 date, got {a:?}")))?,
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let query_key = instant_key(instant);

    let mut lexical_hits: Vec<Concept> = bundle
        .search(query, Some(20))?
        .into_iter()
        .filter(|c| c.concept_id.starts_with("memory/") || c.ext("memory_tier").is_some())
        .filter(|c| visible(c, tier, include_superseded, &query_key))
        .collect();

    let mut resolved: HashMap<String, Concept> = HashMap::new();
    for c in &lexical_hits {
        resolved.insert(c.concept_id.clone(), c.clone());
    }

    // Lexical broaden when substring search alone came up thin.
    if lexical_hits.len() <= 2 {
        let mut all_mem = Vec::new();
        for cid in bundle.list_concepts(Some("memory/")) {
            let c = match bundle.read_concept(&cid) {
                Ok(c) if visible(&c, tier, include_superseded, &query_key) => c,
                _ => continue,
            };
            all_mem.push(c);
        }
        for c in &all_mem {
            resolved
                .entry(c.concept_id.clone())
                .or_insert_with(|| c.clone());
        }
        for c in lexical_memory_match(all_mem, query) {
            if !lexical_hits.iter().any(|h| h.concept_id == c.concept_id) {
                resolved
                    .entry(c.concept_id.clone())
                    .or_insert_with(|| c.clone());
                lexical_hits.push(c);
            }
        }
    }

    let mut semantic_hits =
        semantic_memory_search(conn, bundle, query, tier, include_superseded, &query_key);
    let lexical_ids: Vec<String> = lexical_hits.iter().map(|c| c.concept_id.clone()).collect();

    let mut results = Vec::new();
    if semantic_hits.is_empty() {
        // Without semantic hits the fused order is the lexical order.
        for c in &lexical_hits {
            if let Some(rc) = resolved.get(&c.concept_id) {
                results.push(rc.clone());
            }
        }
    } else {
        // The semantic object carries the provenance stamp that must survive
        // into the result, so it wins for any id found both ways; dual hits
        // upgrade to "fused".
        let semantic_ids: Vec<String> =
            semantic_hits.iter().map(|c| c.concept_id.clone()).collect();
        let lexical_id_set: HashSet<&str> = lexical_ids.iter().map(String::as_str).collect();
        for c in &mut semantic_hits {
            if lexical_id_set.contains(c.concept_id.as_str()) {
                let prov = c
                    .ext_str("provenance")
                    .unwrap_or_default()
                    .replace("semantic", "fused");
                set_ext(&mut c.extensions, "provenance", ys(prov.as_str()));
            }
        }
        for c in semantic_hits {
            resolved.insert(c.concept_id.clone(), c);
        }
        for (cid, _score) in rrf_fuse(&[lexical_ids, semantic_ids], 60) {
            if let Some(rc) = resolved.get(&cid) {
                results.push(rc.clone());
            }
        }
    }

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

/// Each embedded memory once at its best-matching chunk, cosine-ranked above
/// 0.1; best-effort — any failure yields an empty list, never an error.
fn semantic_memory_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    tier: Option<&str>,
    include_superseded: bool,
    query_key: &str,
) -> Vec<Concept> {
    const THRESHOLD: f64 = 0.1;
    const LIMIT: usize = 20;
    let env = semantic_env(None);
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
    if rows.is_empty() {
        return Vec::new();
    }
    let Ok((q_blob, q_dim)) = embed_query(&env, query) else {
        return Vec::new();
    };
    let vectors: Vec<(Vec<u8>, i64)> = rows
        .iter()
        .map(|(_, vec, dim)| (vec.clone(), *dim))
        .collect();
    let prov = semantic_provenance(&env);
    let mut out: Vec<Concept> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (_score, index) in cosine_scan(&q_blob, q_dim, &vectors, THRESHOLD) {
        if !seen.insert(rows[index].0.clone()) {
            continue; // keep only the best-scoring chunk per concept
        }
        let Ok(mut concept) = bundle.read_concept(&rows[index].0) else {
            continue; // row orphaned by a since-moved/deleted memory
        };
        if !in_memory_namespace(bundle, &concept) && concept.ext("memory_tier").is_none() {
            continue; // an embedding row left under a non-memory concept
        }
        if !visible(&concept, tier, include_superseded, query_key) {
            continue;
        }
        set_ext(&mut concept.extensions, "provenance", ys(prov.as_str()));
        out.push(concept);
        if out.len() >= LIMIT {
            break;
        }
    }
    out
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
