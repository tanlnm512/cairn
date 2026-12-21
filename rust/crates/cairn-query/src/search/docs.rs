//! Docs layer: imported document passages and knowledge documents, each with
//! a keyword and a vector ranking; generated pages live in `pages`.

use std::collections::HashMap;

use rusqlite::Connection;

use super::{
    DocSource, DocsHit, Gathered, Item, LayerCtx, ListName, pages, table_error, unreadable_dir,
};
use crate::tools_documents::excerpt;
use crate::tools_documents::search::{passage_rankings, passage_vectors_exist};
use crate::tools_km::{
    Bundle, DOCUMENT_PAGES_PREFIX, KnowledgeHit, keyword_knowledge_docs, knowledge_vectors_exist,
    vector_knowledge_docs,
};
use crate::tools_search::SemanticEnv;

const PASSAGES_STORE: &str = "document passages";
const KNOWLEDGE_STORE: &str = "knowledge documents";
const KNOWLEDGE_PREFIX: &str = "knowledge/";

/// One imported-document passage found by a docs ranking.
pub(super) struct PassageItem {
    pub page_id: String,
    pub index: usize,
    pub heading_path: String,
    pub text: String,
}

/// One knowledge document found by a docs ranking.
pub(super) struct KnowledgeItem {
    pub concept_id: String,
    pub title: String,
    pub chunk: String,
}

/// Whether passages or knowledge documents hold a vector for `env`'s model.
pub(super) fn vectors_exist(conn: &Connection, env: &SemanticEnv) -> bool {
    passage_vectors_exist(conn, env) || knowledge_vectors_exist(conn, env)
}

/// Add the passage, knowledge and generated-page lists the mode asks for; a
/// store that cannot be read becomes a note while the others still answer.
pub(super) fn gather(ctx: &LayerCtx<'_>, out: &mut Gathered) {
    gather_passages(ctx, out);
    gather_knowledge(ctx, out);
    if ctx.request.mode.uses_keyword() {
        pages::gather(ctx, out);
    }
}

fn gather_passages(ctx: &LayerCtx<'_>, out: &mut Gathered) {
    let failure = unreadable_dir(ctx.bundle, DOCUMENT_PAGES_PREFIX).or_else(|| {
        ctx.query_vec
            .and_then(|_| table_error(ctx.conn, "document_embeddings"))
    });
    if let Some(reason) = failure {
        out.docs_store_unavailable(PASSAGES_STORE, &reason);
        return;
    }
    let rankings = passage_rankings(
        ctx.conn,
        ctx.bundle,
        &ctx.request.query,
        ctx.env,
        ctx.query_vec,
        ctx.request.threshold,
    );
    let entries = |ranking: &[crate::tools_documents::search::RankedPassage]| {
        ranking
            .iter()
            .take(ctx.pool)
            .map(|ranked| {
                let entry = &rankings.passages[ranked.passage];
                let item = PassageItem {
                    page_id: entry.doc_id.clone(),
                    index: entry.passage.index,
                    heading_path: entry.passage.heading_path.clone(),
                    text: entry.passage.text.clone(),
                };
                (passage_id(&item.page_id, item.index), Item::Passage(item))
            })
            .collect::<Vec<_>>()
    };
    if ctx.request.mode.uses_keyword() {
        out.add(ListName::Keyword, entries(&rankings.keyword));
    }
    if ctx.query_vec.is_some() {
        out.add(ListName::Vector, entries(&rankings.vector));
    }
}

fn gather_knowledge(ctx: &LayerCtx<'_>, out: &mut Gathered) {
    if let Some(reason) = unreadable_dir(ctx.bundle, KNOWLEDGE_PREFIX) {
        out.docs_store_unavailable(KNOWLEDGE_STORE, &reason);
        return;
    }
    let to_entries = |hits: Vec<KnowledgeHit>| {
        hits.into_iter()
            .map(|hit| {
                let item = KnowledgeItem {
                    concept_id: ctx.bundle.relativize_id(&hit.concept_id),
                    title: hit.title,
                    chunk: hit.chunk,
                };
                (format!("know:{}", item.concept_id), Item::Knowledge(item))
            })
            .collect::<Vec<_>>()
    };
    if ctx.request.mode.uses_keyword() {
        match keyword_knowledge_docs(ctx.conn, ctx.bundle, &ctx.request.query, ctx.pool) {
            Ok(hits) => out.add(ListName::Keyword, to_entries(hits)),
            Err(e) => {
                out.docs_store_unavailable(KNOWLEDGE_STORE, &e.0);
                return;
            }
        }
    }
    if let Some(query_vec) = ctx.query_vec {
        if let Some(reason) = table_error(ctx.conn, "knowledge_embeddings") {
            out.docs_store_unavailable(KNOWLEDGE_STORE, &reason);
            return;
        }
        let hits = vector_knowledge_docs(
            ctx.conn,
            ctx.bundle,
            ctx.env,
            query_vec,
            ctx.request.threshold,
            ctx.pool,
        );
        out.add(ListName::Vector, to_entries(hits));
    }
}

/// `doc:` plus the page id, `#` and the passage index.
fn passage_id(page_id: &str, index: usize) -> String {
    format!("doc:{page_id}#{index}")
}

/// Hit details of a passage: `DOCUMENT TITLE › HEADING PATH` at `page PAGE_ID`.
pub(super) fn finish_passage(
    bundle: &Bundle,
    titles: &mut HashMap<String, String>,
    item: PassageItem,
) -> (String, String, Option<String>, DocsHit) {
    let document_title = titles
        .entry(item.page_id.clone())
        .or_insert_with(|| {
            bundle
                .read_concept(&item.page_id)
                .ok()
                .and_then(|concept| concept.title)
                .unwrap_or_else(|| item.page_id.clone())
        })
        .clone();
    let title = if item.heading_path.is_empty() {
        document_title
    } else {
        format!("{document_title} \u{203a} {}", item.heading_path)
    };
    let location = format!("page {}", item.page_id);
    let hit = DocsHit {
        source: DocSource::Passage,
        page_id: Some(item.page_id),
        heading_path: Some(item.heading_path),
    };
    (title, location, Some(excerpt(&item.text)), hit)
}

/// Hit details of a knowledge document: its title at its concept id.
pub(super) fn finish_knowledge(item: KnowledgeItem) -> (String, String, Option<String>, DocsHit) {
    let title = if item.title.is_empty() {
        item.concept_id.clone()
    } else {
        item.title
    };
    let text = item.chunk.trim();
    let hit = DocsHit {
        source: DocSource::Knowledge,
        page_id: None,
        heading_path: None,
    };
    (
        title,
        item.concept_id,
        (!text.is_empty()).then(|| excerpt(text)),
        hit,
    )
}
