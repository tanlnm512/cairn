//! Memory capture: bookkeeping triage, explicit supersession, scored store.

use std::sync::OnceLock;

use regex::Regex;
use rusqlite::Connection;
use yaml_rust2::Yaml;

use super::bundle::Bundle;
use super::concept::{Concept, str_of};
use super::entries::inherit_accepted_links;
use super::link_review::LinkReview;
use super::memory::{
    append_promotion, create_memory, get_memory, is_pending, rel_cid, set_ext, store_memory,
    tier_for_score,
};
use super::scoring::{apply_score, score_memory, seed_refs_baseline};
use super::util::{ToolError, strip_private_data, ys};

/// True for a session-bookkeeping capture: a task id, a branch note in a git
/// context, a dated count, or a progress count.
pub(super) fn is_session_bookkeeping(title: &str, body: &str) -> bool {
    struct Bookkeeping {
        task_id: Regex,
        branch: Regex,
        date: Regex,
        count: Regex,
        progress_count: Regex,
    }
    static RES: OnceLock<Bookkeeping> = OnceLock::new();
    let b = RES.get_or_init(|| Bookkeeping {
        task_id: Regex::new(r"\bT\d{3}\b").expect("task id regex"),
        branch: Regex::new(
            r"(?i)(?:^|[^\w/])(?:branch|checkout|switch|merge[ds]?|rebase[ds]?|push(?:ed|es)?|pull(?:ed|s)?|track(?:ing|ed)?|pr)\s+(?:(?:to|from|into|onto|branch)\s+)?(?:origin/)?(?:feature|feat|fix|bugfix|hotfix|chore|release|docs|refactor|spec)/[A-Za-z0-9_-]+(?:/[A-Za-z0-9_-]+)*",
        )
        .expect("branch regex"),
        date: Regex::new(r"\b\d{4}-\d{2}-\d{2}\b").expect("date regex"),
        count: Regex::new(
            r"\b\d+\s+(?:commits?|files?|prs?|tasks?|modules?|specs?|tests?)\b",
        )
        .expect("count regex"),
        progress_count: Regex::new(
            r"\b\d+\s+(?:[\w'-]+\s+){0,3}(?:done|left|remaining|pending|complete|completed|to go)\b",
        )
        .expect("progress regex"),
    });
    let combined = format!("{title}\n{body}");
    if b.task_id.is_match(&combined) || b.branch.is_match(&combined) {
        return true;
    }
    // "Dated count" uses same-line lookaheads: a line carrying
    // both a date and a unit count.
    if combined
        .lines()
        .any(|line| b.date.is_match(line) && b.count.is_match(line))
    {
        return true;
    }
    b.progress_count.is_match(title)
}

/// Supersession lookup: an explicit `supersedes` id (validated same-type,
/// latest) is the only supersede trigger; an exact title match without one is
/// reported as a possible duplicate and never supersedes.
fn find_supersession_candidate(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    supersedes: Option<&str>,
) -> Result<(Option<String>, Option<String>), ToolError> {
    let mut candidates: Vec<Concept> = Vec::new();
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if c.ext_str("memory_type") != Some(type_) {
            continue;
        }
        if !c.ext_bool("memory_is_latest").unwrap_or(true) || is_pending(&c) {
            continue;
        }
        candidates.push(c);
    }
    if let Some(explicit) = supersedes
        && !explicit.trim().is_empty()
    {
        let wanted = rel_cid(bundle, explicit);
        if let Some(c) = candidates
            .iter()
            .find(|c| rel_cid(bundle, &c.concept_id) == wanted)
        {
            let _ = conn;
            return Ok((Some(c.concept_id.clone()), None));
        }
        return Err(ToolError(format!(
            "supersedes id '{explicit}' is not a latest {type_} memory"
        )));
    }
    if candidates.is_empty() {
        let _ = conn;
        return Ok((None, None));
    }
    let title_lower = title.trim().to_lowercase();
    if !title_lower.is_empty() {
        for c in &candidates {
            if c.title.as_deref().unwrap_or("").trim().to_lowercase() == title_lower {
                return Ok((None, Some(c.concept_id.clone())));
            }
        }
    }
    let _ = conn;
    Ok((None, None))
}

pub(crate) fn mark_superseded(
    bundle: &Bundle,
    old_id: &str,
    new_id: &str,
) -> Result<(), ToolError> {
    let Some(mut old) = get_memory(bundle, old_id)? else {
        return Ok(());
    };
    set_ext(
        &mut old.extensions,
        "memory_is_latest",
        Yaml::Boolean(false),
    );
    set_ext(&mut old.extensions, "memory_superseded_by", ys(new_id));
    bundle.write_concept(&mut old)?;
    move_review_pairs(bundle, &rel_cid(bundle, old_id), new_id)
}

/// Waiting and dropped pairs of a replaced memory follow its successor.
pub(super) fn move_review_pairs(
    bundle: &Bundle,
    old_id: &str,
    new_id: &str,
) -> Result<(), ToolError> {
    // The successor is stored already, so a list that cannot be read must not fail the write.
    match LinkReview::load(bundle) {
        Ok(mut review) => {
            review.rename(old_id, new_id);
            review.save(bundle)
        }
        Err(e) => {
            eprintln!("warning: {e}");
            Ok(())
        }
    }
}

/// Create, score, redact, and store a memory; supersede only an explicit
/// `supersedes` id, reporting a same-title latest memory as a possible duplicate.
#[allow(clippy::too_many_arguments)]
pub fn capture_memory(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    body: &str,
    resource: Option<&str>,
    confidence: f64,
    session_origin: Option<&str>,
    stance: Option<&str>,
    supersedes: Option<&str>,
) -> Result<CaptureResult, ToolError> {
    let body = strip_private_data(body);
    let title = strip_private_data(title);
    let _lock = bundle.lock()?;
    let (superseded_id, possible_duplicate) =
        find_supersession_candidate(conn, bundle, type_, &title, supersedes)?;

    let mut supersedes_chain: Vec<String> = Vec::new();
    if let Some(old_id) = &superseded_id
        && let Ok(Some(old)) = get_memory(bundle, old_id)
    {
        let norm_id = rel_cid(bundle, old_id);
        let old_chain: Vec<String> = match old.ext("memory_supersedes") {
            Some(Yaml::Array(items)) => items
                .iter()
                .map(|i| rel_cid(bundle, &str_of(Some(i)).unwrap_or_default()))
                .collect(),
            _ => Vec::new(),
        };
        supersedes_chain = vec![norm_id];
        supersedes_chain.extend(old_chain);
    }

    let mut concept = create_memory(
        type_,
        &title,
        &body,
        resource,
        confidence,
        session_origin,
        None,
        None,
        if supersedes_chain.is_empty() {
            None
        } else {
            Some(supersedes_chain)
        },
        stance,
    )?;
    let signals = score_memory(&concept, conn)?;
    apply_score(&mut concept, &signals);
    seed_refs_baseline(&mut concept, &signals);
    let mut tier = tier_for_score(signals["score"]).to_string();
    if is_session_bookkeeping(&title, &body) {
        tier = "raw".to_string();
        set_ext(
            &mut concept.extensions,
            "memory_triage",
            ys("session-bookkeeping"),
        );
    }
    if superseded_id.is_some() {
        append_promotion(&mut concept, "supersede", signals["score"]);
    }
    if let Some(old_id) = &superseded_id {
        inherit_accepted_links(bundle, &mut concept, std::slice::from_ref(old_id))?;
    }
    let path = store_memory(&mut concept, bundle, &tier, None, Some(conn))?;

    if let Some(old_id) = &superseded_id {
        mark_superseded(bundle, old_id, &path)?;
    }

    Ok(CaptureResult {
        path,
        tier,
        score: signals["score"],
        superseded: superseded_id,
        possible_duplicate,
    })
}

/// Store an auto-captured learning as a pending draft: scored now, recalled
/// only once a review keeps it.
pub fn capture_draft(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    body: &str,
    confidence: f64,
    session_origin: Option<&str>,
) -> Result<String, ToolError> {
    let body = strip_private_data(body);
    let title = strip_private_data(title);
    let mut concept = create_memory(
        type_,
        &title,
        &body,
        None,
        confidence,
        session_origin,
        None,
        None,
        None,
        None,
    )?;
    let signals = score_memory(&concept, conn)?;
    apply_score(&mut concept, &signals);
    seed_refs_baseline(&mut concept, &signals);
    if is_session_bookkeeping(&title, &body) {
        set_ext(
            &mut concept.extensions,
            "memory_triage",
            ys("session-bookkeeping"),
        );
    }
    store_memory(&mut concept, bundle, "pending", None, Some(conn))
}

/// Capture outcome: stored path, tier, score, the superseded id if any, and a
/// same-title latest memory that was deliberately not superseded.
pub struct CaptureResult {
    pub path: String,
    pub tier: String,
    pub score: f64,
    pub superseded: Option<String>,
    pub possible_duplicate: Option<String>,
}
