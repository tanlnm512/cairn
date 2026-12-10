//! Memory upkeep: stance reflect, evolve, batch critic, consolidation and archive purge.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;

use super::bundle::Bundle;
use super::concept::{Concept, str_of};
use super::memory::{
    DEFAULT_CRITIC_SCORE, age_days, append_promotion, create_memory, delete_memory,
    delete_memory_rows, fmt_score, get_memory, list_memories, parse_memory_timestamp, rel_cid,
    relink_supersession, round3, set_ext, store_memory, tier_for_score,
};
use super::memory_capture::mark_superseded;
use super::refs::{extract_file_refs, extract_symbol_refs, symbol_exists};
use super::scoring::{
    apply_score, compute_score, graph_verification, score_memory, seed_refs_baseline, signal_of,
};
use super::util::{ToolError, strip_private_data, title_case, ys};

/// Reflect outcome counts (`reflect_store` summary).
pub struct ReflectSummary {
    pub changed: usize,
    pub unchanged: usize,
    pub contested: usize,
}

/// Recompute stance keys from supersession and citation evidence; idempotent.
pub fn reflect_store(bundle: &Bundle, conn: &Connection) -> Result<ReflectSummary, ToolError> {
    let mut summary = ReflectSummary {
        changed: 0,
        unchanged: 0,
        contested: 0,
    };
    let mut memo: HashMap<String, bool> = HashMap::new();
    let _lock = bundle.lock()?;
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(mut concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_.is_empty() {
            summary.unchanged += 1;
            continue;
        }
        let (changed, final_stance) = reflect_one(bundle, conn, &mut concept, &mut memo)?;
        if changed {
            concept.concept_id = cid;
            bundle.write_concept(&mut concept)?;
            summary.changed += 1;
        } else {
            summary.unchanged += 1;
        }
        if final_stance.as_deref() == Some("contested") {
            summary.contested += 1;
        }
    }
    Ok(summary)
}

fn has_refs(concept: &Concept) -> bool {
    !extract_file_refs(&concept.body).is_empty() || !extract_symbol_refs(&concept.body).is_empty()
}

fn read_peer(bundle: &Bundle, edge: &str) -> Option<Concept> {
    let cid = edge.strip_suffix(".md").unwrap_or(edge);
    bundle.read_concept(cid).ok()
}

fn shares_verified_symbol_ref(
    conn: &Connection,
    a: &Concept,
    b: &Concept,
    memo: &mut HashMap<String, bool>,
) -> Result<bool, ToolError> {
    let a_refs: HashSet<String> = extract_symbol_refs(&a.body).into_iter().collect();
    let b_refs: HashSet<String> = extract_symbol_refs(&b.body).into_iter().collect();
    let mut shared: Vec<String> = a_refs.intersection(&b_refs).cloned().collect();
    shared.sort();
    for ref_ in shared {
        if !memo.contains_key(&ref_) {
            let verified = symbol_exists(conn, &ref_).map_err(|e| ToolError(e.to_string()))?;
            memo.insert(ref_.clone(), verified);
        }
        if memo[&ref_] {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One reflect pass over a concept; mutates stance/baseline keys only.
fn reflect_one(
    bundle: &Bundle,
    conn: &Connection,
    concept: &mut Concept,
    memo: &mut HashMap<String, bool>,
) -> Result<(bool, Option<String>), ToolError> {
    let peer = concept
        .ext_str("memory_superseded_by")
        .and_then(|edge| read_peer(bundle, edge));
    let has_refs = has_refs(concept);
    let fraction = round3(graph_verification(concept, conn).map_err(|e| ToolError(e.to_string()))?);
    let recorded = concept.ext_f64("memory_refs_baseline");
    let verdict = if let Some(peer) = &peer
        && shares_verified_symbol_ref(conn, concept, peer, memo)?
    {
        Some(("contested", Some(peer.concept_id.clone())))
    } else if has_refs {
        if let Some(baseline) = recorded
            && fraction < baseline
        {
            Some(("tentative", None))
        } else if fraction >= 1.0 {
            Some(("preferred", None))
        } else {
            None
        }
    } else {
        None
    };

    let mut changed = false;
    if has_refs {
        // Seeding cannot fire the drop rule; a present baseline only rises.
        let updated = recorded.map_or(fraction, |r| r.max(fraction));
        if Some(updated) != recorded {
            set_ext(
                &mut concept.extensions,
                "memory_refs_baseline",
                Yaml::Real(fmt_score(updated)),
            );
            changed = true;
        }
    }
    if let Some((verdict, _)) = &verdict
        && concept.ext_str("memory_stance") != Some(verdict)
    {
        set_ext(&mut concept.extensions, "memory_stance", ys(*verdict));
        changed = true;
    }
    match verdict {
        Some(("contested", Some(ref peer_id))) => {
            let peer_rel = rel_cid(bundle, peer_id);
            if concept.ext_str("memory_stance_peer") != Some(peer_rel.as_str()) {
                set_ext(&mut concept.extensions, "memory_stance_peer", ys(&peer_rel));
                changed = true;
            }
        }
        _ => {
            // The peer key is reflect-owned: drop it whenever no contested
            // verdict holds, even when no verdict fired at all.
            if concept
                .extensions
                .iter()
                .any(|(k, _)| k == "memory_stance_peer")
            {
                concept
                    .extensions
                    .retain(|(k, _)| k != "memory_stance_peer");
                changed = true;
            }
        }
    }
    let final_stance = match verdict {
        Some((verdict, _)) => Some(verdict.to_string()),
        None => concept.ext_str("memory_stance").map(str::to_string),
    };
    Ok((changed, final_stance))
}

// --- evolve + batch critic ---------------------------

/// Evolve outcome: stored path, tier, score, and the superseded id.
pub struct EvolveResult {
    pub path: String,
    pub tier: String,
    pub score: f64,
    pub superseded: String,
}

/// Create a redacted revision that supersedes `memory_path` (`evolve_memory`).
pub fn evolve_memory(
    conn: &Connection,
    bundle: &Bundle,
    memory_path: &str,
    new_title: Option<&str>,
    new_body: Option<&str>,
) -> Result<Option<EvolveResult>, ToolError> {
    let new_body = new_body.map(strip_private_data);
    let new_title = new_title.map(strip_private_data);
    let _lock = bundle.lock()?;
    let Some(old) = get_memory(bundle, memory_path)? else {
        return Ok(None);
    };
    let mtype = old.ext_str("memory_type").unwrap_or("decision").to_string();
    let norm_old = rel_cid(bundle, &old.concept_id);
    let old_chain: Vec<String> = match old.ext("memory_supersedes") {
        Some(Yaml::Array(items)) => items
            .iter()
            .map(|i| rel_cid(bundle, &str_of(Some(i)).unwrap_or_default()))
            .collect(),
        _ => Vec::new(),
    };
    let mut chain = vec![norm_old];
    chain.extend(old_chain);
    let confidence = signal_of(&old, "agent_confidence").unwrap_or(0.7);
    let title = new_title
        .filter(|t| !t.is_empty())
        .or_else(|| old.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "memory".to_string());
    let body = new_body
        .filter(|b| !b.is_empty())
        .or_else(|| Some(old.body.clone()))
        .filter(|b| !b.is_empty())
        .unwrap_or_default();
    let mut concept = create_memory(
        &mtype,
        &title,
        &body,
        old.resource.as_deref(),
        confidence,
        None,
        Some(old.tags.clone()),
        None,
        Some(chain),
        None,
    )?;
    let signals = score_memory(&concept, conn)?;
    apply_score(&mut concept, &signals);
    seed_refs_baseline(&mut concept, &signals);
    let tier = tier_for_score(signals["score"]).to_string();
    append_promotion(&mut concept, "evolve", signals["score"]);
    let new_path = store_memory(&mut concept, bundle, &tier, None, Some(conn))?;
    mark_superseded(bundle, &old.concept_id, &new_path)?;
    Ok(Some(EvolveResult {
        path: new_path,
        tier,
        score: signals["score"],
        superseded: old.concept_id,
    }))
}

/// Batch-critic outcome counts.
pub struct BatchCriticResult {
    pub processed: usize,
    pub tribal: usize,
    pub dropped: usize,
    pub remaining_drafts: usize,
}

/// Run the deterministic critic over queued drafts; promote, drop, or keep.
pub fn batch_critic(conn: &Connection, bundle: &Bundle) -> Result<BatchCriticResult, ToolError> {
    let _lock = bundle.lock()?;
    let drafts = list_memories(bundle, Some("drafts"), None);
    let mut out = BatchCriticResult {
        processed: drafts.len(),
        tribal: 0,
        dropped: 0,
        remaining_drafts: 0,
    };
    for mut concept in drafts {
        if concept.type_.is_empty() {
            out.remaining_drafts += 1;
            continue;
        }
        let mut signals = score_memory(&concept, conn)?;
        signals.insert("critic_score".to_string(), round3(DEFAULT_CRITIC_SCORE));
        let score = round3(compute_score(&signals));
        signals.insert("score".to_string(), score);
        apply_score(&mut concept, &signals);
        let new_tier = tier_for_score(score);
        let old_id = concept.concept_id.clone();
        let decision = if score < 0.3 {
            "archive"
        } else if new_tier == "tribal" {
            "promote"
        } else {
            "keep_draft"
        };
        append_promotion(&mut concept, decision, score);
        let tier = match decision {
            "archive" => {
                out.dropped += 1;
                "archived"
            }
            "promote" => {
                out.tribal += 1;
                "tribal"
            }
            _ => {
                out.remaining_drafts += 1;
                "drafts"
            }
        };
        let _ = store_memory(&mut concept, bundle, tier, Some(&old_id), Some(conn))?;
    }
    Ok(out)
}

// --- consolidate -----------------------------------------

/// Merge same-title raw memories into unified tribal knowledge, archiving
/// their sources; returns the archived source count.
pub fn consolidate_memories(
    bundle: &Bundle,
    conn: Option<&Connection>,
) -> Result<usize, ToolError> {
    let _lock = bundle.lock()?;
    let raw_ids = bundle.list_concepts(Some("memory/raw"));
    if raw_ids.len() < 2 {
        return Ok(0);
    }
    let mut concepts = Vec::new();
    for cid in &raw_ids {
        if let Ok(c) = bundle.read_concept(cid) {
            concepts.push(c);
        }
    }
    // Insertion-ordered groups keyed by the lowercased title.
    let mut groups: Vec<(String, Vec<Concept>)> = Vec::new();
    for c in concepts {
        let key = c.title.as_deref().unwrap_or("").trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push(c),
            None => groups.push((key, vec![c])),
        }
    }
    let mut consolidated = 0usize;
    for (title_key, group) in groups {
        if group.len() < 2 {
            continue;
        }
        let primary = &group[0];
        let mut merged_body_lines = vec![primary.body.clone()];
        for c in &group[1..] {
            if !c.body.is_empty() && !merged_body_lines.contains(&c.body) {
                merged_body_lines.push(c.body.clone());
            }
        }
        let new_title = primary
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| title_case(&title_key));
        let mut tags: Vec<String> = Vec::new();
        for c in &group {
            for t in &c.tags {
                if !tags.contains(t) {
                    tags.push(t.clone());
                }
            }
        }
        let mtype = primary
            .ext_str("memory_type")
            .unwrap_or("decision")
            .to_string();
        let best_score = group
            .iter()
            .filter_map(|c| c.ext_f64("memory_score"))
            .fold(0.0f64, f64::max);
        let mut unified = create_memory(
            &mtype,
            &new_title,
            &merged_body_lines.join("\n\n---\n\n"),
            primary.resource.as_deref(),
            signal_of(primary, "agent_confidence").unwrap_or(0.5),
            None,
            Some(tags),
            Some(best_score),
            None,
            None,
        )?;
        unified.description = Some(
            primary
                .description
                .clone()
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| format!("Consolidated memory for {new_title}")),
        );
        let unified_id = store_memory(&mut unified, bundle, "tribal", None, conn)?;
        let mut archived_ids = Vec::new();
        for source in &group {
            let old_id = rel_cid(bundle, &source.concept_id);
            let mut source = source.clone();
            set_ext(
                &mut source.extensions,
                "memory_is_latest",
                Yaml::Boolean(false),
            );
            set_ext(
                &mut source.extensions,
                "memory_superseded_by",
                ys(&unified_id),
            );
            archived_ids.push(store_memory(
                &mut source,
                bundle,
                "archived",
                Some(&old_id),
                conn,
            )?);
        }
        set_ext(
            &mut unified.extensions,
            "consolidated_from",
            Yaml::Array(archived_ids.into_iter().map(ys).collect()),
        );
        bundle.write_concept(&mut unified)?;
        consolidated += group.len();
    }
    Ok(consolidated)
}

// --- draft review ----------------------------------------

/// Pending drafts, oldest first.
pub fn pending_drafts(bundle: &Bundle) -> Vec<Concept> {
    let mut drafts = list_memories(bundle, Some("pending"), None);
    drafts.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    drafts
}

/// The id a review names a draft by: its file stem.
pub fn draft_id(bundle: &Bundle, concept: &Concept) -> String {
    let rel = rel_cid(bundle, &concept.concept_id);
    rel.rsplit('/').next().unwrap_or(&rel).to_string()
}

/// Review outcome: the kept drafts' new ids, the dropped drafts, and ids matching no draft.
#[derive(Debug, Default)]
pub struct DraftReview {
    pub kept: Vec<String>,
    pub dropped: Vec<String>,
    pub unknown: Vec<String>,
}

/// Keep drafts as tribal memories and delete dropped ones; an id may be a
/// draft's stem or its full memory id.
pub fn review_drafts(
    bundle: &Bundle,
    keep: &[String],
    drop: &[String],
    conn: Option<&Connection>,
) -> Result<DraftReview, ToolError> {
    if let Some(both) = keep.iter().find(|id| drop.contains(id)) {
        return Err(ToolError(format!(
            "draft '{both}' is both kept and dropped"
        )));
    }
    let _lock = bundle.lock()?;
    let drafts = pending_drafts(bundle);
    let find = |id: &str| {
        let id = id.trim().trim_end_matches(".md");
        drafts
            .iter()
            .find(|c| draft_id(bundle, c) == id || rel_cid(bundle, &c.concept_id) == id)
    };
    let mut out = DraftReview::default();
    for id in keep {
        let Some(draft) = find(id) else {
            out.unknown.push(id.clone());
            continue;
        };
        let mut concept = draft.clone();
        let old_id = rel_cid(bundle, &concept.concept_id);
        let score = concept.ext_f64("memory_score").unwrap_or(0.0);
        append_promotion(&mut concept, "reviewed", score);
        out.kept.push(store_memory(
            &mut concept,
            bundle,
            "tribal",
            Some(&old_id),
            conn,
        )?);
    }
    for id in drop {
        let Some(draft) = find(id) else {
            out.unknown.push(id.clone());
            continue;
        };
        if delete_memory(bundle, &rel_cid(bundle, &draft.concept_id), conn)? {
            out.dropped.push(id.clone());
        }
    }
    Ok(out)
}

/// Delete drafts left unreviewed longer than `max_days`; returns the count.
pub fn expire_drafts(
    bundle: &Bundle,
    max_days: i64,
    conn: Option<&Connection>,
) -> Result<usize, ToolError> {
    let _lock = bundle.lock()?;
    let mut expired = 0;
    for draft in pending_drafts(bundle) {
        let old = draft
            .timestamp
            .as_deref()
            .is_some_and(|ts| age_days(ts) > max_days as f64);
        if old && delete_memory(bundle, &rel_cid(bundle, &draft.concept_id), conn)? {
            expired += 1;
        }
    }
    Ok(expired)
}

/// Epoch seconds of a memory's latest move into the archived tier: the last
/// `archived` promotion entry, else the file's modification time.
pub fn archived_secs(concept: &Concept, bundle: &Bundle) -> Option<f64> {
    let archived = match concept.ext("promotion_history") {
        Some(Yaml::Array(items)) => items.iter().rev().find_map(|item| match item {
            Yaml::Hash(h) if h.get(&ys("action")) == Some(&ys("archived")) => {
                str_of(h.get(&ys("date")))
            }
            _ => None,
        }),
        _ => None,
    };
    if let Some(ts) = archived.and_then(|ts| parse_memory_timestamp(&ts)) {
        return Some(ts as f64);
    }
    let modified = std::fs::metadata(bundle.root.join(format!("{}.md", concept.concept_id)))
        .ok()?
        .modified()
        .ok()?;
    Some(
        modified
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0),
    )
}

/// Delete archived memories older than max_days, aged from their archive date;
/// returns the count purged.
pub fn purge_archived(
    bundle: &Bundle,
    max_days: i64,
    conn: Option<&Connection>,
) -> Result<usize, ToolError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let _lock = bundle.lock()?;
    let mut purged = 0;
    for concept in list_memories(bundle, Some("archived"), None) {
        let Some(ts) = archived_secs(&concept, bundle) else {
            continue;
        };
        let age = ((now - ts) / 86_400.0).floor() as i64;
        if age <= max_days {
            continue;
        }
        let file_path = bundle.root.join(format!("{}.md", concept.concept_id));
        if !file_path.exists() {
            continue;
        }
        relink_supersession(bundle, &rel_cid(bundle, &concept.concept_id), None)?;
        std::fs::remove_file(&file_path).map_err(|e| ToolError(e.to_string()))?;
        purged += 1;
        if let Some(conn) = conn {
            delete_memory_rows(bundle, &concept.concept_id, conn)?;
        }
    }
    Ok(purged)
}
