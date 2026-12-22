//! Passage search: the keyword ranking, the meaning ranking, and their fusion.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use crate::tools_documents::SPLIT_VER;
use crate::tools_documents::keywords::{occurrences, query_words};
use crate::tools_documents::split::{Passage, split_passages};
use crate::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX, ToolError};
use crate::tools_search::{
    EffectiveBackend, SemanticEnv, cosine_scan, embed_query, rrf_fuse, semantic_env,
    semantic_provenance,
};

/// One matching passage with its page and provenance label.
pub struct PassageHit {
    pub doc_id: String,
    pub passage_index: usize,
    pub heading_path: String,
    pub text: String,
    pub provenance: String,
}

/// One passage-search answer: the fused hits, the corpus size, how many
/// passages await a vector and whether the embedding backend answered.
pub struct SearchOutcome {
    pub hits: Vec<PassageHit>,
    pub passages_total: usize,
    pub awaiting: usize,
    pub backend_available: bool,
}

/// A live passage of an imported document page.
pub struct DocumentPassage {
    pub doc_id: String,
    pub passage: Passage,
}

/// One ranking entry: an index into [`PassageRankings::passages`] and its
/// score — the occurrence count for keyword, the cosine for vector.
pub struct RankedPassage {
    pub passage: usize,
    pub score: f64,
}

/// The separate keyword and vector rankings over every live passage, best
/// first, ties by page id then passage order.
pub struct PassageRankings {
    pub passages: Vec<DocumentPassage>,
    pub keyword: Vec<RankedPassage>,
    pub vector: Vec<RankedPassage>,
    /// Live passages holding a vector for the env's model.
    pub embedded: usize,
}

const FUSE_K: i64 = 60;
const VECTOR_BATCH: usize = 256;

/// Rank document passages for `query`: keyword ranking (D-014), meaning
/// ranking at `threshold`, fused by reciprocal rank, ties by page id and
/// passage order; rows whose page is gone are ignored.
pub fn search_passages(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
    threshold: f64,
) -> Result<SearchOutcome, ToolError> {
    let env = semantic_env(None);
    let mut backend_available = env.backend != EffectiveBackend::Unavailable;
    let query_vec = if backend_available && passage_vectors_exist(conn, &env) {
        match embed_query(&env, query) {
            Ok(pair) => Some(pair),
            Err(_) => {
                backend_available = false;
                None
            }
        }
    } else {
        None
    };
    let rankings = passage_rankings(
        conn,
        bundle,
        query,
        &env,
        query_vec
            .as_ref()
            .map(|(blob, dim)| (blob.as_slice(), *dim)),
        threshold,
    );

    let keys: Vec<String> = rankings
        .passages
        .iter()
        .map(|entry| fusion_key(&entry.doc_id, entry.passage.index))
        .collect();
    let by_key: HashMap<&str, usize> = keys
        .iter()
        .enumerate()
        .map(|(position, key)| (key.as_str(), position))
        .collect();
    let ranked_keys = |ranking: &[RankedPassage]| -> Vec<String> {
        ranking
            .iter()
            .map(|entry| keys[entry.passage].clone())
            .collect()
    };
    let meaning_set: HashSet<usize> = rankings.vector.iter().map(|entry| entry.passage).collect();
    let provenance = semantic_provenance(&env);

    let fused = rrf_fuse(
        &[
            ranked_keys(&rankings.keyword),
            ranked_keys(&rankings.vector),
        ],
        FUSE_K,
    );
    let mut hits = Vec::new();
    for (key, _) in fused.iter().take(limit) {
        let Some(&position) = by_key.get(key.as_str()) else {
            continue;
        };
        let DocumentPassage { doc_id, passage } = &rankings.passages[position];
        hits.push(PassageHit {
            doc_id: doc_id.clone(),
            passage_index: passage.index,
            heading_path: passage.heading_path.clone(),
            text: passage.text.clone(),
            provenance: if meaning_set.contains(&position) {
                provenance.clone()
            } else {
                "lexical".to_string()
            },
        });
    }

    let passages_total = rankings.passages.len();
    Ok(SearchOutcome {
        hits,
        passages_total,
        awaiting: passages_total.saturating_sub(rankings.embedded),
        backend_available,
    })
}

/// Whether the store holds any passage vector for `env`'s model at the
/// current split version.
pub fn passage_vectors_exist(conn: &Connection, env: &SemanticEnv) -> bool {
    conn.query_row(
        "SELECT 1 FROM document_embeddings WHERE model = ?1 AND split_ver = ?2 LIMIT 1",
        rusqlite::params![&env.model, SPLIT_VER],
        |_| Ok(()),
    )
    .is_ok()
}

/// Rank every live passage for `query` by keyword occurrences and, given the
/// pre-embedded `query_vec`, by cosine to vectors of `env`'s model at or above
/// `threshold`; without a vector the vector ranking is empty. Embeds nothing.
pub fn passage_rankings(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    env: &SemanticEnv,
    query_vec: Option<(&[u8], usize)>,
    threshold: f64,
) -> PassageRankings {
    let mut passages: Vec<DocumentPassage> = Vec::new();
    for doc_id in bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX)) {
        let Ok(concept) = bundle.read_concept(&doc_id) else {
            continue;
        };
        for passage in split_passages(&concept.body).passages {
            passages.push(DocumentPassage {
                doc_id: doc_id.clone(),
                passage,
            });
        }
    }
    let keys: Vec<String> = passages
        .iter()
        .map(|entry| fusion_key(&entry.doc_id, entry.passage.index))
        .collect();
    let by_key: HashMap<&str, usize> = keys
        .iter()
        .enumerate()
        .map(|(position, key)| (key.as_str(), position))
        .collect();
    let best_first = |a: &RankedPassage, b: &RankedPassage| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| keys[a.passage].cmp(&keys[b.passage]))
    };

    let words = query_words(query);
    let mut keyword: Vec<RankedPassage> = Vec::new();
    if !words.is_empty() {
        for (position, entry) in passages.iter().enumerate() {
            let count = occurrences(&entry.passage.heading_path, &entry.passage.text, &words);
            if count > 0 {
                keyword.push(RankedPassage {
                    passage: position,
                    score: count as f64,
                });
            }
        }
        keyword.sort_by(best_first);
    }

    let mut vector: Vec<RankedPassage> = Vec::new();
    let mut embedded = 0usize;
    if let Ok(mut stmt) = conn.prepare(
        "SELECT doc_id, passage_index, vec, dim FROM document_embeddings \
         WHERE model = ?1 AND split_ver = ?2",
    ) {
        let map = |row: &rusqlite::Row<'_>| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, i64>(3)?,
            ))
        };
        if let Ok(rows) = stmt.query_map(rusqlite::params![&env.model, SPLIT_VER], map) {
            let mut ids: Vec<usize> = Vec::with_capacity(VECTOR_BATCH);
            let mut vecs: Vec<(Vec<u8>, i64)> = Vec::with_capacity(VECTOR_BATCH);
            {
                let mut scan = |ids: &mut Vec<usize>, vecs: &mut Vec<(Vec<u8>, i64)>| {
                    if let Some((blob, dim)) = query_vec {
                        for (score, index) in cosine_scan(blob, dim, vecs, threshold) {
                            vector.push(RankedPassage {
                                passage: ids[index],
                                score,
                            });
                        }
                    }
                    ids.clear();
                    vecs.clear();
                };
                for (doc_id, index, vec, dim) in rows.flatten() {
                    if index < 0 {
                        continue;
                    }
                    let Some(&position) = by_key.get(fusion_key(&doc_id, index as usize).as_str())
                    else {
                        continue;
                    };
                    embedded += 1;
                    ids.push(position);
                    vecs.push((vec, dim));
                    if vecs.len() >= VECTOR_BATCH {
                        scan(&mut ids, &mut vecs);
                    }
                }
                scan(&mut ids, &mut vecs);
            }
        }
    }
    vector.sort_by(best_first);

    PassageRankings {
        passages,
        keyword,
        vector,
        embedded,
    }
}

/// The fusion key: page id, `#`, passage index padded to six digits; `#` sorts
/// below every character an id can hold, so `rrf_fuse`'s tie-break is exactly
/// page id then passage order.
fn fusion_key(doc_id: &str, passage_index: usize) -> String {
    format!("{doc_id}#{passage_index:06}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fusion_keys_order_by_page_id_then_passage_index() {
        let mut keys = [
            fusion_key("wiki/documents/b", 2),
            fusion_key("wiki/documents/a", 10),
            fusion_key("wiki/documents/a", 2),
        ];
        keys.sort();
        assert_eq!(
            keys,
            [
                "wiki/documents/a#000002",
                "wiki/documents/a#000010",
                "wiki/documents/b#000002"
            ]
        );
    }
}
