//! Memory votes: tribal memories that match the query re-order the code
//! candidates they reference, as one more fusion list with a bounded weight.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::code::Symbol;
use super::fuse::{Fused, ListName, RRF_K};
use super::{Item, LayerCtx};
use crate::tools_km::{
    Concept, MemoryFilter, extract_file_refs, extract_symbol_refs, graph_verification,
    rank_memories, rel_cid,
};

/// Fusion weight of the memory vote list, against 1.0 for each keyword and vector list.
pub const MEMORY_VOTE_WEIGHT: f64 = 0.5;

const VOTING_TIER: &str = "tribal";
const TENTATIVE_FACTOR: f64 = 0.5;

/// A memory whose vote lifted a hit.
#[derive(Debug, Clone, PartialEq)]
pub struct Booster {
    /// `mem:` plus the bundle-relative concept id.
    pub id: String,
    pub title: String,
    pub stance: Option<String>,
}

/// One candidate's summed vote and the memories behind it.
pub(super) struct Ballot {
    key: String,
    votes: f64,
    boosters: Vec<Booster>,
}

struct Voter {
    booster: Booster,
    vote: f64,
    symbol_refs: Vec<String>,
    file_refs: Vec<String>,
}

impl Voter {
    fn references(&self, symbol: &Symbol) -> bool {
        let names_symbol = |reference: &String| {
            *reference == symbol.name
                || symbol.qualified_name.as_deref().is_some_and(|qualified| {
                    qualified == reference
                        || qualified
                            .strip_suffix(reference.as_str())
                            .is_some_and(|head| head.ends_with('.'))
                })
        };
        let names_file = |reference: &String| {
            symbol.file_path == *reference
                || symbol
                    .file_path
                    .strip_suffix(reference.as_str())
                    .is_some_and(|head| head.ends_with('/'))
        };
        self.symbol_refs.iter().any(names_symbol) || self.file_refs.iter().any(names_file)
    }
}

/// The vote list: every code candidate some voter references, by summed
/// vote descending, then file path, line and key. Candidates are the symbols the code
/// lists hold, which already stop at the pool size.
pub(super) fn tally(ctx: &LayerCtx<'_>, items: &HashMap<String, Item>) -> Vec<Ballot> {
    let mut candidates: Vec<(&String, &Symbol)> = items
        .iter()
        .filter_map(|(key, item)| match item {
            Item::Symbol(symbol) => Some((key, symbol)),
            _ => None,
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let voters = voters(ctx);
    if voters.is_empty() {
        return Vec::new();
    }
    candidates.sort_by_key(|(key, symbol)| (symbol.file_path.as_str(), symbol.line, key.as_str()));
    let mut ballots: Vec<Ballot> = candidates
        .into_iter()
        .filter_map(|(key, symbol)| {
            let behind: Vec<&Voter> = voters.iter().filter(|v| v.references(symbol)).collect();
            (!behind.is_empty()).then(|| Ballot {
                key: key.clone(),
                votes: behind.iter().map(|v| v.vote).sum(),
                boosters: behind.iter().map(|v| v.booster.clone()).collect(),
            })
        })
        .collect();
    ballots.sort_by(|a, b| b.votes.partial_cmp(&a.votes).unwrap_or(Ordering::Equal));
    ballots
}

/// Fuse the vote list into `fused` at `weight` and order by score; equal scores
/// keep the order they had. Only entries already fused can gain a vote, so no hit is ever added.
/// Returns each lifted key's boosting memories.
pub(super) fn apply(
    fused: &mut [Fused],
    ballots: Vec<Ballot>,
    weight: f64,
) -> HashMap<String, Vec<Booster>> {
    if ballots.is_empty() {
        return HashMap::new();
    }
    let mut ranked: HashMap<String, (usize, Vec<Booster>)> = ballots
        .into_iter()
        .enumerate()
        .map(|(position, ballot)| (ballot.key, (position, ballot.boosters)))
        .collect();
    let mut boosts = HashMap::new();
    for entry in fused.iter_mut() {
        if let Some((position, boosters)) = ranked.remove(&entry.key) {
            entry.score += weight / (RRF_K + position as f64 + 1.0);
            entry.via.push(ListName::Memory);
            boosts.insert(entry.key.clone(), boosters);
        }
    }
    fused.sort_by(|a, b| b.score.total_cmp(&a.score));
    boosts
}

/// Latest tribal revisions that match the query in a ranking the mode
/// uses, are not contested, and whose every reference resolves.
fn voters(ctx: &LayerCtx<'_>) -> Vec<Voter> {
    let filter = MemoryFilter {
        tier: Some(VOTING_TIER),
        include_superseded: false,
        as_of: None,
    };
    let Ok(rankings) = rank_memories(
        ctx.conn,
        ctx.bundle,
        &ctx.request.query,
        ctx.env,
        ctx.query_vec,
        filter,
        ctx.pool,
    ) else {
        return Vec::new();
    };
    let mut matched: HashSet<&str> = rankings.vector.iter().map(String::as_str).collect();
    if ctx.request.mode.uses_keyword() {
        matched.extend(rankings.keyword.iter().map(String::as_str));
    }
    rankings
        .scored
        .iter()
        .filter(|(concept, _)| matched.contains(concept.concept_id.as_str()))
        .filter_map(|(concept, score)| voter(ctx, concept, *score))
        .collect()
}

fn voter(ctx: &LayerCtx<'_>, concept: &Concept, match_score: f64) -> Option<Voter> {
    if concept.ext_str("memory_tier") != Some(VOTING_TIER) {
        return None;
    }
    let stance = concept
        .ext_str("memory_stance")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let factor = match stance.as_deref() {
        Some("contested") => return None,
        Some("tentative") => TENTATIVE_FACTOR,
        _ => 1.0,
    };
    let symbol_refs: Vec<String> = extract_symbol_refs(&concept.body)
        .into_iter()
        .map(|r| r.strip_suffix("()").map(str::to_string).unwrap_or(r))
        .collect();
    let file_refs: Vec<String> = extract_file_refs(&concept.body)
        .into_iter()
        .map(|r| r.trim_matches('/').to_string())
        .collect();
    if (symbol_refs.is_empty() && file_refs.is_empty()) || !all_refs_resolve(ctx.conn, concept) {
        return None;
    }
    Some(Voter {
        booster: Booster {
            id: format!("mem:{}", rel_cid(ctx.bundle, &concept.concept_id)),
            title: concept.title.clone().unwrap_or_else(|| "?".to_string()),
            stance,
        },
        vote: match_score * factor,
        symbol_refs,
        file_refs,
    })
}

fn all_refs_resolve(conn: &Connection, concept: &Concept) -> bool {
    graph_verification(concept, conn).is_ok_and(|fraction| fraction >= 1.0)
}
