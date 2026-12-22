//! Generated pages (wiki pages and compass guides): a keyword ranking only,
//! since they hold no vectors.

use super::{DocSource, DocsHit, Gathered, Item, LayerCtx, ListName, unreadable_dir};
use crate::tools_documents::excerpt;
use crate::tools_km::{Bundle, Concept, is_promoted_memory};

const PAGE_PREFIXES: [&str; 2] = ["wiki/pages/", "compass/"];
const PAGES_STORE: &str = "generated pages";

/// One generated page found by the keyword ranking.
pub(super) struct PageItem {
    pub concept_id: String,
    pub title: String,
    pub excerpt: Option<String>,
}

pub(super) fn gather(ctx: &LayerCtx<'_>, out: &mut Gathered) {
    if let Some(reason) = PAGE_PREFIXES
        .iter()
        .find_map(|prefix| unreadable_dir(ctx.bundle, prefix))
    {
        out.docs_store_unavailable(PAGES_STORE, &reason);
        return;
    }
    let entries = keyword_pages(ctx.bundle, &ctx.request.query, ctx.pool)
        .into_iter()
        .map(|page| (format!("wiki:{}", page.concept_id), Item::Page(page)))
        .collect();
    out.add(ListName::Keyword, entries);
}

/// Pages holding every whitespace token of the query anywhere in their title,
/// description, tags or body, ranked by total token occurrences, then id.
fn keyword_pages(bundle: &Bundle, query: &str, pool: usize) -> Vec<PageItem> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(usize, String, Concept)> = Vec::new();
    for prefix in PAGE_PREFIXES {
        for cid in bundle.list_concepts(Some(prefix)) {
            if is_promoted_memory(&cid) {
                continue;
            }
            let Ok(concept) = bundle.read_concept(&cid) else {
                continue;
            };
            let haystack = format!(
                "{} {} {} {}",
                concept.title.as_deref().unwrap_or_default(),
                concept.description.as_deref().unwrap_or_default(),
                concept.tags.join(" "),
                concept.body
            )
            .to_lowercase();
            if !tokens.iter().all(|token| haystack.contains(token.as_str())) {
                continue;
            }
            let count = tokens
                .iter()
                .map(|token| haystack.matches(token.as_str()).count())
                .sum();
            ranked.push((count, cid, concept));
        }
    }
    ranked.sort_by(|(a, a_id, _), (b, b_id, _)| b.cmp(a).then_with(|| a_id.cmp(b_id)));
    ranked
        .into_iter()
        .take(pool)
        .map(|(_, concept_id, concept)| {
            let text = concept
                .description
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or(concept.body.trim());
            PageItem {
                title: concept.title.clone().unwrap_or_else(|| concept_id.clone()),
                excerpt: (!text.is_empty()).then(|| excerpt(text)),
                concept_id,
            }
        })
        .collect()
}

/// Hit details of a generated page: its title at its concept id.
pub(super) fn finish(item: PageItem) -> (String, String, Option<String>, DocsHit) {
    let hit = DocsHit {
        source: DocSource::Page,
        page_id: None,
        heading_path: None,
    };
    (item.title, item.concept_id, item.excerpt, hit)
}
