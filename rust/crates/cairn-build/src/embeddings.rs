//! Embedding of knowledge documents and memories, and the backend it runs on.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use crate::embed_pass::reap_gone;
use crate::timefmt::now_iso;
use cairn_embed::{
    DEFAULT_DIM, EffectiveBackend, NATIVE_MODEL, floats_to_blob, hash_vec, install_hint,
    native_embed_texts, semantic_env, server_base_url, server_embed, server_model,
};

// --- backend resolution -------------------------------------------------------

pub(crate) enum Transport {
    Hash,
    Server {
        base: String,
        model: String,
        api_key: Option<String>,
    },
    Native,
}

pub(crate) struct EmbedEnv {
    pub(crate) transport: Transport,
    /// Row stamp scoping staleness (`current_model()`).
    pub(crate) model: String,
}

/// Resolve the effective backend once: transport, availability, and stamp.
pub(crate) fn resolve_embed_env() -> Result<EmbedEnv, String> {
    let name = cairn_embed::backend_name();
    let known = ["local", "hash", "native", "server", "omlx", "ollama"];
    if !known.contains(&name.as_str()) {
        return Err(format!(
            "unknown CAIRN_EMBED_BACKEND '{name}': expected one of {}",
            known.join(", ")
        ));
    }
    let env = semantic_env();
    match env.backend {
        EffectiveBackend::Hash => Ok(EmbedEnv {
            transport: Transport::Hash,
            model: env.model,
        }),
        EffectiveBackend::Server => Ok(EmbedEnv {
            transport: Transport::Server {
                base: env
                    .server_base_url
                    .clone()
                    .ok_or_else(|| "server backend resolved without a base URL".to_string())?,
                model: server_model(),
                api_key: env.server_api_key.clone(),
            },
            model: env.model,
        }),
        EffectiveBackend::Native => Ok(EmbedEnv {
            transport: Transport::Native,
            model: NATIVE_MODEL.to_string(),
        }),
        EffectiveBackend::Unavailable => {
            let name = cairn_embed::backend_name();
            if name == "native" {
                Err(format!(
                    "embedding backend 'native' unavailable; {}",
                    cairn_embed::native_feature_hint()
                ))
            } else if name == "server" {
                let base = server_base_url(&name).unwrap_or_default();
                Err(format!(
                    "embedding server unavailable: GET {base}/models must return 200 and \
                     list model '{}'; or set CAIRN_EMBED_BACKEND=hash for a dep-free fallback",
                    server_model()
                ))
            } else {
                Err(format!(
                    "embedding backend '{name}' unavailable; {}",
                    install_hint()
                ))
            }
        }
    }
}

/// Embed texts through the effective backend; returns `(blobs, dim)`.
pub(crate) fn embed_texts(
    env: &EmbedEnv,
    texts: &[String],
) -> Result<(Vec<Vec<u8>>, usize), String> {
    match &env.transport {
        Transport::Hash => {
            let blobs = texts
                .iter()
                .map(|t| {
                    let vec = hash_vec(t);
                    let floats: Vec<f32> = vec.iter().map(|&v| v as f32).collect();
                    floats_to_blob(&floats)
                })
                .collect();
            Ok((blobs, DEFAULT_DIM))
        }
        Transport::Server {
            base,
            model,
            api_key,
        } => server_embed(texts, base, model, api_key.as_deref()),
        Transport::Native => native_embed_texts(texts, texts.len()),
    }
}

// --- knowledge corpus -----------------------------------------------------------

/// Counts reported by one knowledge-embed pass (`embed_knowledge` summary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeEmbedSummary {
    pub model: String,
    pub embedded: usize,
    pub skipped: usize,
    pub total: usize,
}

/// Longest document text (title, description, body) sent for embedding.
const KNOWLEDGE_MAX_CHARS: usize = 16_000;

/// Consecutive single-document failures that read as a dead backend.
const KNOWLEDGE_MAX_CONSECUTIVE_FAILURES: usize = 3;

/// The backend stamp for embedding passes (`current_model()`).
pub fn current_model() -> Result<String, String> {
    Ok(resolve_embed_env()?.model)
}

/// The text of one knowledge or memory concept.
#[derive(Debug, Clone, Default)]
pub struct ConceptText {
    pub title: Option<String>,
    pub description: Option<String>,
    pub body: String,
}

/// The concept store the knowledge and memory passes read.
pub trait ConceptSource {
    /// Ids of the concepts under `prefix`.
    fn list(&self, prefix: &str) -> Vec<String>;
    /// The concept's text; None when it cannot be read.
    fn read(&self, concept_id: &str) -> Option<ConceptText>;
    /// Whether the concept's file exists; None when the id names no valid path.
    fn exists(&self, concept_id: &str) -> Option<bool>;
}

/// `text` cut to its first `max_chars` characters.
fn cap_chars(text: String, max_chars: usize) -> String {
    if text.chars().count() > max_chars {
        text.chars().take(max_chars).collect()
    } else {
        text
    }
}

/// A knowledge document's embedded text: title, description, and body, capped.
pub(crate) fn knowledge_chunk(concept: &ConceptText) -> String {
    cap_chars(
        [
            concept.title.as_deref(),
            concept.description.as_deref(),
            Some(concept.body.as_str()),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" "),
        KNOWLEDGE_MAX_CHARS,
    )
}

/// Vectors for `texts` in order, a rejected text yielding None: a failed batch
/// is retried one text at a time, and a backend that rejects several texts in
/// a row re-raises its error.
fn embed_each(env: &EmbedEnv, texts: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
    if let Ok((blobs, _dim)) = embed_texts(env, texts) {
        return Ok(blobs.into_iter().map(Some).collect());
    }
    let mut out: Vec<Option<Vec<u8>>> = Vec::with_capacity(texts.len());
    let mut consecutive_failures = 0usize;
    for text in texts {
        let one = embed_texts(env, std::slice::from_ref(text));
        match one {
            Ok((blobs, _dim)) if blobs.len() == 1 => {
                out.push(blobs.into_iter().next());
                consecutive_failures = 0;
            }
            Ok(_) => {
                out.push(None);
                consecutive_failures += 1;
            }
            Err(e) => {
                out.push(None);
                consecutive_failures += 1;
                if consecutive_failures >= KNOWLEDGE_MAX_CONSECUTIVE_FAILURES {
                    return Err(e);
                }
            }
        }
    }
    Ok(out)
}

/// Embed knowledge concepts missing or changed under the current model.
pub fn embed_knowledge(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    batch_size: usize,
    mut progress: impl FnMut(usize, usize),
) -> Result<KnowledgeEmbedSummary, String> {
    if batch_size == 0 {
        return Err("batch_size must be >= 1".to_string());
    }
    let env = resolve_embed_env()?;
    let cids = concepts.list("knowledge/");
    if cids.is_empty() {
        return Ok(KnowledgeEmbedSummary {
            model: env.model,
            embedded: 0,
            skipped: 0,
            total: 0,
        });
    }
    // The stored chunk is the document's content hash: a replaced document re-embeds.
    let mut existing: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT doc_id, chunk FROM knowledge_embeddings \
                 WHERE model = ?1 AND chunk_index = 0",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([&env.model], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in mapped {
            let (doc_id, chunk) = row.map_err(|e| e.to_string())?;
            existing.insert(doc_id, chunk);
        }
    }
    let to_embed: Vec<(String, String)> = cids
        .iter()
        .filter_map(|cid| {
            let concept = concepts.read(cid)?;
            let chunk = knowledge_chunk(&concept);
            (!chunk.trim().is_empty()
                && existing.get(cid).map(String::as_str) != Some(chunk.as_str()))
            .then(|| (cid.clone(), chunk))
        })
        .collect();

    let total = to_embed.len();
    let mut embedded = 0usize;
    let now = now_iso();
    for (i, batch) in to_embed.chunks(batch_size).enumerate() {
        let texts: Vec<String> = batch.iter().map(|(_, c)| c.clone()).collect();
        let blobs = embed_each(&env, &texts)?;
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for ((cid, chunk), blob) in batch.iter().zip(&blobs) {
            let Some(blob) = blob else {
                continue;
            };
            let dim = (blob.len() / 4) as i64;
            tx.execute(
                "INSERT INTO knowledge_embeddings \
                 (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
                 VALUES (?, 0, ?, ?, ?, ?, ?) \
                 ON CONFLICT(doc_id, chunk_index, model) DO UPDATE SET \
                 dim=excluded.dim, vec=excluded.vec, chunk=excluded.chunk, \
                 embedded_at=excluded.embedded_at",
                rusqlite::params![cid, env.model, dim, blob, chunk, now],
            )
            .map_err(|e| e.to_string())?;
            embedded += 1;
        }
        tx.commit().map_err(|e| e.to_string())?;
        progress(std::cmp::min((i + 1) * batch_size, total), total);
    }

    Ok(KnowledgeEmbedSummary {
        model: env.model,
        embedded,
        skipped: total - embedded,
        total,
    })
}

// --- memory corpus ---------------------

/// Cap on how many chunks one memory body contributes.
const MAX_MEMORY_CHUNKS: usize = 5;

/// Split a titled memory body into bounded embeddable chunks (`chunk_memory_body`).
pub fn chunk_memory_body(concept: &ConceptText) -> Vec<String> {
    let body = concept.body.as_str();
    // re.split(r"\n(?=Why:|How to apply:)"): a part boundary before each
    // Why:/How to apply: line (the newline is consumed by the split).
    let lines: Vec<&str> = body.split('\n').collect();
    let mut parts: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 && (line.starts_with("Why:") || line.starts_with("How to apply:")) {
            parts.push(current.join("\n"));
            current.clear();
        }
        current.push(line);
    }
    parts.push(current.join("\n"));
    let mut parts: Vec<String> = parts.into_iter().filter(|p| !p.trim().is_empty()).collect();
    if parts.len() < 2 {
        parts = body
            .split("\n\n")
            .map(str::to_string)
            .filter(|p| !p.trim().is_empty())
            .collect();
    }
    if parts.is_empty() {
        parts = vec![body.to_string()];
    }
    let header = concept.title.clone().unwrap_or_default();
    let mut chunks: Vec<String> = Vec::new();
    for (i, part) in parts.iter().take(MAX_MEMORY_CHUNKS).enumerate() {
        let text = if i == 0 {
            format!("{header} {part}").trim().to_string()
        } else {
            part.trim().to_string()
        };
        if !text.is_empty() {
            chunks.push(text);
        }
    }
    if chunks.is_empty() && !header.is_empty() {
        chunks.push(header);
    }
    chunks
}

/// Embed selected memory concepts in one batch and replace their rows
/// (`embed_memory_concepts`).
pub fn embed_memory_concepts(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    concept_ids: &[String],
) -> Result<usize, String> {
    let env = resolve_embed_env()?;
    let model = env.model.clone();
    let now = now_iso();
    let mut plan: Vec<(String, Vec<String>)> = Vec::new();
    for cid in concept_ids {
        let Some(concept) = concepts.read(cid) else {
            continue; // deleted/moved since being queued -- nothing to embed
        };
        let chunks = chunk_memory_body(&concept);
        if !chunks.is_empty() {
            plan.push((cid.clone(), chunks));
        }
    }
    if plan.is_empty() {
        return Ok(0);
    }
    let all_chunks: Vec<String> = plan
        .iter()
        .flat_map(|(_, chunks)| chunks.iter().cloned())
        .collect();
    let (blobs, _dim) = embed_texts(&env, &all_chunks)?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut offset = 0usize;
    let mut embedded = 0usize;
    for (cid, chunks) in &plan {
        tx.execute(
            "DELETE FROM memory_embeddings WHERE doc_id = ?1 AND model = ?2",
            rusqlite::params![cid, model],
        )
        .map_err(|e| e.to_string())?;
        for (idx, (chunk, blob)) in chunks
            .iter()
            .zip(&blobs[offset..offset + chunks.len()])
            .enumerate()
        {
            let dim = (blob.len() / 4) as i64;
            tx.execute(
                "INSERT INTO memory_embeddings \
                 (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![cid, idx as i64, model, dim, blob, chunk, now],
            )
            .map_err(|e| e.to_string())?;
        }
        offset += chunks.len();
        embedded += 1;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(embedded)
}

/// Backfill memory concepts missing embeddings under the current model.
pub fn embed_memory(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    batch_size: usize,
) -> Result<KnowledgeEmbedSummary, String> {
    let env = resolve_embed_env()?;
    let model = env.model.clone();
    let cids = concepts.list("memory/");
    if cids.is_empty() {
        return Ok(KnowledgeEmbedSummary {
            model,
            embedded: 0,
            skipped: 0,
            total: 0,
        });
    }
    let mut existing: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT doc_id FROM memory_embeddings \
                 WHERE model = ?1 AND chunk_index = 0",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([&model], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in mapped {
            existing.insert(row.map_err(|e| e.to_string())?);
        }
    }
    let to_embed: Vec<String> = cids
        .iter()
        .filter(|cid| !existing.contains(*cid))
        .cloned()
        .collect();
    let total = to_embed.len();
    let mut embedded = 0usize;
    for batch in to_embed.chunks(batch_size.max(1)) {
        embedded += embed_memory_concepts(conn, concepts, batch)?;
    }
    Ok(KnowledgeEmbedSummary {
        model,
        embedded,
        skipped: total - embedded,
        total,
    })
}

/// Delete memory embeddings whose concepts are gone, skipping unreadable ones.
pub fn reap_orphaned_memory_embeddings(
    conn: &Connection,
    concepts: &dyn ConceptSource,
) -> Result<usize, String> {
    reap_gone(
        conn,
        concepts,
        "SELECT DISTINCT doc_id FROM memory_embeddings",
        "DELETE FROM memory_embeddings WHERE doc_id = ?1",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_concept(title: &str, body: &str) -> ConceptText {
        ConceptText {
            title: Some(title.into()),
            body: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn chunk_memory_body_splits_headers_and_caps_chunks() {
        let c = mem_concept("Titled", "Intro\nWhy: the reason\nHow to apply: the rule\n");
        assert_eq!(
            chunk_memory_body(&c),
            vec!["Titled Intro", "Why: the reason", "How to apply: the rule"]
        );
        let long = "p0\n".to_string() + &["Why: p\n"; 8].concat();
        assert_eq!(chunk_memory_body(&mem_concept("H", &long)).len(), 5);
        assert_eq!(
            chunk_memory_body(&mem_concept("Only Title", "")),
            vec!["Only Title"]
        );
        assert!(chunk_memory_body(&mem_concept("", "")).is_empty());
    }

    #[test]
    fn knowledge_chunk_caps_the_document_text() {
        let concept = ConceptText {
            title: Some("Long".into()),
            body: "x".repeat(KNOWLEDGE_MAX_CHARS * 3),
            ..Default::default()
        };
        let chunk = knowledge_chunk(&concept);
        assert_eq!(chunk.chars().count(), KNOWLEDGE_MAX_CHARS);
        assert!(chunk.starts_with("Long "), "{chunk}");
    }
}
