//! Passage search: the keyword ranking, the meaning ranking, and their fusion.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use crate::tools_documents::SPLIT_VER;
use crate::tools_documents::keywords::{occurrences, query_words};
use crate::tools_documents::split::{Passage, split_passages};
use crate::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX, ToolError};
use crate::tools_search::{
    EffectiveBackend, cosine_scan, embed_query, rrf_fuse, semantic_env, semantic_provenance,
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
    let page_ids = bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX));
    let mut pages: Vec<(String, Vec<Passage>)> = Vec::new();
    let mut passages_total = 0usize;
    for cid in &page_ids {
        let Ok(concept) = bundle.read_concept(cid) else {
            continue;
        };
        let split = split_passages(&concept.body);
        passages_total += split.passages.len();
        pages.push((cid.clone(), split.passages));
    }

    let mut by_key: HashMap<String, (usize, usize)> = HashMap::with_capacity(passages_total);
    for (page_position, (doc_id, passages)) in pages.iter().enumerate() {
        for passage in passages {
            by_key.insert(
                fusion_key(doc_id, passage.index),
                (page_position, passage.index),
            );
        }
    }

    let words = query_words(query);
    let mut keyword_ranking: Vec<(usize, String)> = Vec::new();
    if !words.is_empty() {
        for (doc_id, passages) in &pages {
            for passage in passages {
                let count = occurrences(&passage.heading_path, &passage.text, &words);
                if count > 0 {
                    keyword_ranking.push((count, fusion_key(doc_id, passage.index)));
                }
            }
        }
        keyword_ranking.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }
    let keyword_keys: Vec<String> = keyword_ranking.into_iter().map(|(_, key)| key).collect();

    let env = semantic_env(None);
    let mut backend_available = env.backend != EffectiveBackend::Unavailable;
    let has_rows = conn
        .query_row(
            "SELECT 1 FROM document_embeddings WHERE model = ?1 AND split_ver = ?2 LIMIT 1",
            rusqlite::params![&env.model, SPLIT_VER],
            |_| Ok(()),
        )
        .is_ok();
    let query_vec = if backend_available && has_rows {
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

    let mut meaning: Vec<(f64, String)> = Vec::new();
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
            let mut ids: Vec<String> = Vec::with_capacity(VECTOR_BATCH);
            let mut vecs: Vec<(Vec<u8>, i64)> = Vec::with_capacity(VECTOR_BATCH);
            {
                let mut scan = |ids: &mut Vec<String>, vecs: &mut Vec<(Vec<u8>, i64)>| {
                    if let Some((blob, dim)) = &query_vec {
                        for (score, index) in cosine_scan(blob, *dim, vecs, threshold) {
                            meaning.push((score, ids[index].clone()));
                        }
                    }
                    ids.clear();
                    vecs.clear();
                };
                for (doc_id, index, vec, dim) in rows.flatten() {
                    if index < 0 {
                        continue;
                    }
                    let key = fusion_key(&doc_id, index as usize);
                    if !by_key.contains_key(&key) {
                        continue;
                    }
                    embedded += 1;
                    ids.push(key);
                    vecs.push((vec, dim));
                    if vecs.len() >= VECTOR_BATCH {
                        scan(&mut ids, &mut vecs);
                    }
                }
                scan(&mut ids, &mut vecs);
            }
        }
    }

    meaning.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    let meaning_keys: Vec<String> = meaning.into_iter().map(|(_, key)| key).collect();
    let meaning_set: HashSet<String> = meaning_keys.iter().cloned().collect();
    let provenance = semantic_provenance(&env);

    let fused = rrf_fuse(&[keyword_keys, meaning_keys], FUSE_K);
    let mut hits = Vec::new();
    for (key, _) in fused.iter().take(limit) {
        let Some((page_position, passage_index)) = by_key.get(key) else {
            continue;
        };
        let (doc_id, passages) = &pages[*page_position];
        let passage = &passages[*passage_index];
        hits.push(PassageHit {
            doc_id: doc_id.clone(),
            passage_index: passage.index,
            heading_path: passage.heading_path.clone(),
            text: passage.text.clone(),
            provenance: if meaning_set.contains(key.as_str()) {
                provenance.clone()
            } else {
                "lexical".to_string()
            },
        });
    }

    Ok(SearchOutcome {
        hits,
        passages_total,
        awaiting: passages_total.saturating_sub(embedded),
        backend_available,
    })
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
