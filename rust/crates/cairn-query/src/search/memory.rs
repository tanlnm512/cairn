//! Memory layer: memory recall's keyword and vector rankings under its
//! visibility filters and its own vector cutoff.

use std::collections::HashMap;

use rusqlite::Connection;

use super::{Gathered, Item, LayerCtx, ListName, MemoryHit, unreadable_dir};
use crate::tools_documents::excerpt;
use crate::tools_km::{
    Concept, extract_file_refs, extract_symbol_refs, fmt_score, graph_verification, rank_memories,
    rel_cid,
};

const MEMORY_PREFIX: &str = "memory/";

/// Add the memory keyword and vector lists the mode asks for.
pub(super) fn gather(ctx: &LayerCtx<'_>, out: &mut Gathered) {
    if let Some(reason) = unreadable_dir(ctx.bundle, MEMORY_PREFIX) {
        out.layer_unavailable("memory", &reason);
        return;
    }
    let rankings = match rank_memories(
        ctx.conn,
        ctx.bundle,
        &ctx.request.query,
        ctx.env,
        ctx.query_vec,
        ctx.request.memory_filter(),
        ctx.pool,
    ) {
        Ok(rankings) => rankings,
        Err(e) => {
            out.layer_unavailable("memory", &e.0);
            return;
        }
    };
    let concepts: HashMap<String, Concept> = rankings
        .scored
        .into_iter()
        .map(|(concept, _)| (concept.concept_id.clone(), concept))
        .collect();
    let entries = |ids: &[String]| {
        ids.iter()
            .take(ctx.pool)
            .filter_map(|cid| {
                let concept = concepts.get(cid)?.clone();
                let id = format!("mem:{}", rel_cid(ctx.bundle, cid));
                Some((id, Item::Memory(Box::new(concept))))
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

/// Hit details of a memory as memory recall shows it: `TYPE "TITLE"` at
/// `(TIER, refs-verified=FRACTION[, stance=STANCE])` with its marks.
pub(super) fn finish(
    conn: &Connection,
    concept: Concept,
) -> (String, String, Option<String>, MemoryHit) {
    let tier = concept.ext_str("memory_tier").unwrap_or("?").to_string();
    let memory_type = concept
        .ext_str("memory_type")
        .map(str::to_string)
        .unwrap_or_else(|| concept.type_.clone());
    let stance = concept
        .ext_str("memory_stance")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let superseded = !concept.ext_bool("memory_is_latest").unwrap_or(true);
    let ref_count =
        extract_file_refs(&concept.body).len() + extract_symbol_refs(&concept.body).len();
    let verified = graph_verification(&concept, conn).ok();
    let refs_verified = if ref_count == 0 { None } else { verified };
    let refs_display = match (ref_count, verified) {
        (0, _) => "n/a (0 refs)".to_string(),
        (_, Some(fraction)) => fmt_score(fraction),
        (_, None) => "?".to_string(),
    };
    let stale = refs_verified.is_some_and(|fraction| fraction < 1.0);
    let stance_tag = stance
        .as_deref()
        .map_or_else(String::new, |s| format!(", stance={s}"));
    let marks = format!(
        "{}{}",
        if superseded { " [SUPERSEDED]" } else { "" },
        if stale { " [STALE]" } else { "" }
    );
    let location = format!("({tier}, refs-verified={refs_display}{stance_tag}){marks}");
    let title = format!(
        "{memory_type} \"{}\"",
        concept.title.as_deref().unwrap_or("?")
    );
    let text = concept
        .description
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or(concept.body.trim());
    let hit = MemoryHit {
        memory_type,
        tier,
        stance,
        refs_verified,
        superseded,
        stale,
    };
    (
        title,
        location,
        (!text.is_empty()).then(|| excerpt(text)),
        hit,
    )
}
