//! Memory store: tiers, validity, moves, promotion, demotion, deletion and decay.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use super::bundle::Bundle;
use super::concept::{Concept, str_list_yaml, str_of};
use super::entries::{is_promoted_memory, relink_moved_entries};
use super::knowledge_docs::doc_concept_id;
use super::refs::{escape_like, file_exists};
use super::util::{
    ToolError, err, iso_utc_date_now, iso_utc_now, parse_iso_ts, slugify, strip_private_data,
    unique_suffix, ys,
};

pub const TIERS: &[&str] = &["raw", "drafts", "tribal", "archived", "pending"];
pub const STANCES: &[&str] = &["preferred", "tentative", "contested"];
pub const TIER_ORDER: &[&str] = &["tribal", "drafts", "raw", "archived"];

fn tier_dir(tier: &str) -> &'static str {
    match tier {
        "raw" => "memory/raw",
        "drafts" => "memory/drafts",
        "tribal" => "memory/tribal",
        "pending" => "memory/pending",
        _ => "memory/archived",
    }
}

fn tier_type_prefix(tier: &str) -> &'static str {
    match tier {
        "raw" => "Raw",
        "drafts" => "Draft",
        "archived" => "Archived",
        "pending" => "Pending",
        _ => "Tribal",
    }
}

/// Days an auto-captured draft waits for review before it is dropped.
pub const DRAFT_TTL_DAYS: i64 = 14;

/// True for an auto-captured draft no one has reviewed yet: never recalled.
pub fn is_pending(concept: &Concept) -> bool {
    concept.ext_str("memory_tier") == Some("pending")
}

/// Map a memory score to a tier.
pub fn tier_for_score(score: f64) -> &'static str {
    if score < 0.3 {
        "raw"
    } else if score < 0.5 {
        "drafts"
    } else {
        "tribal"
    }
}

/// `round(x, 3)` via scale-and-round.
pub fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Relative-to-root form of a concept id.
pub fn rel_cid(bundle: &Bundle, concept_id: &str) -> String {
    let p = Path::new(concept_id);
    if !p.is_absolute() {
        return concept_id.to_string();
    }
    bundle.relativize_id(concept_id)
}

pub(super) fn in_memory_dir(rel: &str) -> bool {
    rel == "memory/" || rel.starts_with("memory/")
}

pub(super) fn in_memory_namespace(bundle: &Bundle, concept: &Concept) -> bool {
    in_memory_dir(&rel_cid(bundle, &concept.concept_id))
}

/// The bundle-relative candidate id for a memory reference: a `memory/…` id or
/// path passes through, anything else is looked up under `memory/`.
fn memory_ref_cid(path: &str) -> String {
    let bare = path.strip_suffix(".md").unwrap_or(path);
    if bare.starts_with("memory/") || bare.contains("/memory/") {
        bare.to_string()
    } else {
        format!("memory/{bare}")
    }
}

/// Parse a memory timestamp; naive or malformed input is rejected.
pub fn parse_memory_timestamp(ts: &str) -> Option<i64> {
    parse_iso_ts(ts, false)
}

/// Build a memory concept with lifecycle, stance, and supersession metadata.
#[allow(clippy::too_many_arguments)]
pub fn create_memory(
    type_: &str,
    title: &str,
    body: &str,
    resource: Option<&str>,
    confidence: f64,
    session_origin: Option<&str>,
    tags: Option<Vec<String>>,
    score: Option<f64>,
    supersedes: Option<Vec<String>>,
    stance: Option<&str>,
) -> Result<Concept, ToolError> {
    if let Some(s) = stance.filter(|s| !STANCES.contains(s)) {
        return err(format!(
            "stance must be one of preferred|tentative|contested, got {s:?}"
        ));
    }
    if !confidence.is_finite() {
        return err("confidence must be a finite number between 0 and 1");
    }
    let confidence = confidence.clamp(0.0, 1.0);
    let tier = tier_for_score(score.unwrap_or(confidence));
    let ts = iso_utc_now();
    let mut extensions: Vec<(String, Yaml)> = vec![
        (
            "memory_status".into(),
            ys(if tier == "drafts" { "draft" } else { tier }),
        ),
        (
            "memory_score".into(),
            Yaml::Real(fmt_score(score.unwrap_or(confidence))),
        ),
        (
            "memory_signals".into(),
            Yaml::Hash({
                let mut h = Hash::new();
                h.insert(ys("agent_confidence"), Yaml::Real(fmt_score(confidence)));
                h.insert(ys("freshness"), Yaml::Real("1.0".into()));
                h.insert(ys("staleness_days"), Yaml::Integer(0));
                h
            }),
        ),
        ("memory_tier".into(), ys(tier)),
        ("tier".into(), ys("asserted")),
        ("memory_type".into(), ys(type_)),
        ("session_origin".into(), ys(session_origin.unwrap_or(""))),
        (
            "promotion_history".into(),
            Yaml::Array(vec![Yaml::Hash({
                let mut h = Hash::new();
                h.insert(ys("date"), ys(&ts));
                h.insert(ys("action"), ys("captured"));
                h.insert(ys("score"), Yaml::Real(fmt_score(confidence)));
                h.insert(ys("tier"), ys(tier));
                h
            })]),
        ),
        ("memory_is_latest".into(), Yaml::Boolean(true)),
        (
            "memory_supersedes".into(),
            Yaml::Array(supersedes.unwrap_or_default().into_iter().map(ys).collect()),
        ),
        ("memory_superseded_by".into(), Yaml::Null),
    ];
    if let Some(s) = stance {
        extensions.push(("memory_stance".into(), ys(s)));
    }
    Ok(Concept {
        type_: format!("{}-{type_}", tier_type_prefix(tier)),
        title: Some(title.to_string()),
        description: Some(title.to_string()),
        resource: resource.map(str::to_string),
        tags: tags.unwrap_or_else(|| vec![type_.to_string()]),
        timestamp: Some(ts),
        body: body.to_string(),
        extensions,
        ..Default::default()
    })
}

/// `str()`-style float text ("0.578", "1.0").
pub fn fmt_score(x: f64) -> String {
    let r = round3(x);
    let s = format!("{r}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Write validity extensions + the indexed projection row.
pub fn write_validity(
    concept: &mut Concept,
    valid_from: &str,
    valid_until: Option<&str>,
    successor_symbol: Option<&str>,
    bundle: Option<&Bundle>,
    conn: Option<&Connection>,
) -> Result<(), ToolError> {
    if valid_from.is_empty() {
        return err("valid_from is required");
    }
    if concept.concept_id.is_empty() {
        return err("concept_id is required");
    }
    set_ext(&mut concept.extensions, "valid_from", ys(valid_from));
    set_or_remove(&mut concept.extensions, "valid_until", valid_until);
    set_or_remove(
        &mut concept.extensions,
        "successor_symbol",
        successor_symbol,
    );
    if let Some(bundle) = bundle {
        concept.concept_id = rel_cid(bundle, &concept.concept_id);
        bundle.write_concept(concept)?;
    }
    if let Some(conn) = conn {
        conn.execute(
            "INSERT INTO memory_validity (concept_id, valid_from, valid_until, successor_symbol) \
             VALUES (?, ?, ?, ?) ON CONFLICT(concept_id) DO UPDATE SET \
             valid_from = excluded.valid_from, valid_until = excluded.valid_until, \
             successor_symbol = excluded.successor_symbol",
            rusqlite::params![
                concept.concept_id,
                valid_from,
                valid_until,
                successor_symbol
            ],
        )
        .map_err(|e| ToolError(e.to_string()))?;
    }
    Ok(())
}

pub(super) fn set_ext(ext: &mut Vec<(String, Yaml)>, key: &str, value: Yaml) {
    match ext.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => ext.push((key.to_string(), value)),
    }
}

/// Take one value, or its absence, from the concept as the file has it now.
pub(super) fn take_ext(ext: &mut Vec<(String, Yaml)>, current: &Concept, key: &str) {
    match current.ext(key) {
        Some(value) => set_ext(ext, key, value.clone()),
        None => ext.retain(|(k, _)| k != key),
    }
}

fn set_or_remove(ext: &mut Vec<(String, Yaml)>, key: &str, value: Option<&str>) {
    match value {
        Some(v) => set_ext(ext, key, ys(v)),
        None => ext.retain(|(k, _)| k != key),
    }
}

/// The old and new id of a memory whose old file is still there.
pub(super) type Move = (String, String);

/// Write a memory to its tier and move validity and old-file cleanup with it.
pub fn store_memory(
    concept: &mut Concept,
    bundle: &Bundle,
    tier: &str,
    old_id: Option<&str>,
    conn: Option<&Connection>,
) -> Result<String, ToolError> {
    let _lock = bundle.lock()?;
    in_one_pass(bundle, conn, |moves| {
        write_to_tier(concept, bundle, tier, old_id, conn, moves)
    })
}

/// Retire the old files of all moves of a run together, also when the run fails part way.
pub(super) fn in_one_pass<T>(
    bundle: &Bundle,
    conn: Option<&Connection>,
    run: impl FnOnce(&mut Vec<Move>) -> Result<T, ToolError>,
) -> Result<T, ToolError> {
    let mut moves = Vec::new();
    let done = run(&mut moves);
    retire_old_ids(bundle, &moves, false, conn)?;
    done
}

/// `store_memory` that leaves the old file of a move for `in_one_pass` to retire.
pub(super) fn write_to_tier(
    concept: &mut Concept,
    bundle: &Bundle,
    tier: &str,
    old_id: Option<&str>,
    conn: Option<&Connection>,
    moves: &mut Vec<Move>,
) -> Result<String, ToolError> {
    let old_rel = old_id.map(|o| rel_cid(bundle, o));
    let keep_id = old_rel
        .as_ref()
        .is_some_and(|o| o.starts_with(&format!("{}/", tier_dir(tier))));
    if keep_id {
        // Same-tier re-store keeps the id so refs stay attached.
        concept.concept_id = old_rel.as_ref().expect("keep implies old").clone();
    } else {
        let slug = slugify(concept.title.as_deref().unwrap_or(""));
        let slug = if slug.is_empty() {
            "memory".to_string()
        } else {
            slug
        };
        concept.concept_id = if tier == "raw" {
            format!(
                "memory/raw/{}-{slug}-{}",
                iso_utc_date_now(),
                unique_suffix()
            )
        } else {
            format!("{}/{slug}-{}", tier_dir(tier), unique_suffix())
        };
    }
    if let Some(old_rel) = &old_rel {
        refresh_links(bundle, concept, old_rel);
    }
    apply_tier(concept, tier, old_id.is_none());
    let valid_from = concept
        .ext_str("valid_from")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| concept.timestamp.clone())
        .unwrap_or_else(iso_utc_now);
    let valid_until = concept
        .ext_str("valid_until")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let successor = concept
        .ext_str("successor_symbol")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let moved = old_rel.as_deref().is_some_and(|o| o != concept.concept_id);
    if let Err(e) = write_validity(
        concept,
        &valid_from,
        valid_until.as_deref(),
        successor.as_deref(),
        Some(bundle),
        conn,
    ) {
        // A failed store must not leave a newly written file behind.
        if !keep_id {
            let new_file = bundle.root.join(format!("{}.md", concept.concept_id));
            if new_file.exists() {
                let _ = std::fs::remove_file(&new_file);
            }
        }
        return Err(e);
    }
    if moved {
        moves.push((
            old_rel.expect("moved implies old"),
            concept.concept_id.clone(),
        ));
    }
    Ok(concept.concept_id.clone())
}

/// A caller may hold a copy loaded before another move rewrote the ids in the file.
fn refresh_links(bundle: &Bundle, concept: &mut Concept, old_id: &str) {
    let Ok(current) = bundle.read_concept(old_id) else {
        return;
    };
    for key in ["relates_to", "memory_supersedes"] {
        take_ext(&mut concept.extensions, &current, key);
    }
    // The caller may have just set a successor, so only one that no longer exists is replaced.
    let successor_gone = concept
        .ext_str("memory_superseded_by")
        .and_then(|id| bundle.concept_file(&rel_cid(bundle, id)).ok())
        .is_some_and(|file| !file.exists());
    if successor_gone && let Some(value) = current.ext("memory_superseded_by") {
        set_ext(
            &mut concept.extensions,
            "memory_superseded_by",
            value.clone(),
        );
    }
}

fn retire_old_ids(
    bundle: &Bundle,
    moves: &[Move],
    rekey_validity: bool,
    conn: Option<&Connection>,
) -> Result<(), ToolError> {
    if moves.is_empty() {
        return Ok(());
    }
    relink_moved_entries(bundle, moves)?;
    for (old_id, new_id) in moves {
        if let Some(conn) = conn {
            rekey_moved_memory(conn, old_id, new_id, rekey_validity)?;
        }
        // Last, so that a run killed before this point leaves every old reference resolvable.
        let old_file = bundle.root.join(format!("{old_id}.md"));
        if old_file.exists() {
            let _ = std::fs::remove_file(&old_file);
        }
    }
    Ok(())
}

/// Move SQLite rows (`memory_validity`, `memory_refs`, `memory_embeddings`) from `old_id` to `new_id`.
fn rekey_moved_memory(
    conn: &Connection,
    old_id: &str,
    new_id: &str,
    rekey_validity: bool,
) -> Result<(), ToolError> {
    if rekey_validity {
        conn.execute(
            "UPDATE memory_validity SET concept_id = ? WHERE concept_id = ?",
            rusqlite::params![new_id, old_id],
        )
        .map_err(|e| ToolError(e.to_string()))?;
    } else {
        conn.execute(
            "DELETE FROM memory_validity WHERE concept_id = ?",
            rusqlite::params![old_id],
        )
        .map_err(|e| ToolError(e.to_string()))?;
    }
    // Refs and embeddings follow the memory to its new id.
    conn.execute(
        "UPDATE memory_refs SET memory_path = ?3 \
         WHERE (memory_path = ?1 OR memory_path LIKE ?2 ESCAPE '\\')",
        rusqlite::params![old_id, format!("%/{}", escape_like(old_id)), new_id],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    conn.execute(
        "UPDATE memory_embeddings SET doc_id = ? WHERE doc_id = ?",
        rusqlite::params![new_id, old_id],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    Ok(())
}

/// Stamp the tier-derived metadata (`memory_tier`, `memory_status`, `type`),
/// set the capture entry's tier on a first store, and record an archive move.
fn apply_tier(concept: &mut Concept, tier: &str, capture: bool) {
    set_ext(&mut concept.extensions, "memory_tier", ys(tier));
    set_ext(
        &mut concept.extensions,
        "memory_status",
        ys(if tier == "drafts" { "draft" } else { tier }),
    );
    let memory_type = concept
        .ext_str("memory_type")
        .unwrap_or("decision")
        .to_string();
    concept.type_ = format!("{}-{memory_type}", tier_type_prefix(tier));
    if capture
        && let Some((_, Yaml::Array(items))) = concept
            .extensions
            .iter_mut()
            .find(|(k, _)| k == "promotion_history")
        && let Some(Yaml::Hash(first)) = items.first_mut()
        && first.get(&ys("action")) == Some(&ys("captured"))
    {
        first.insert(ys("tier"), ys(tier));
    }
    if tier == "archived" {
        let score = concept
            .ext_f64("memory_score")
            .filter(|s| s.is_finite())
            .unwrap_or(0.0);
        append_promotion(concept, "archived", score);
    }
}

/// Clear every memory's supersession links to a memory that is about to be deleted.
pub(super) fn unlink_supersession(bundle: &Bundle, old_id: &str) -> Result<(), ToolError> {
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(mut concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let mut changed = false;
        if concept
            .ext_str("memory_superseded_by")
            .is_some_and(|s| rel_cid(bundle, s) == old_id)
        {
            concept
                .extensions
                .retain(|(k, _)| k != "memory_superseded_by");
            set_ext(
                &mut concept.extensions,
                "memory_is_latest",
                Yaml::Boolean(true),
            );
            changed = true;
        }
        let before: Vec<String> = match concept.ext("memory_supersedes") {
            Some(Yaml::Array(items)) => items
                .iter()
                .map(|i| str_of(Some(i)).unwrap_or_default())
                .collect(),
            _ => Vec::new(),
        };
        let after: Vec<String> = before
            .iter()
            .filter(|s| rel_cid(bundle, s) != old_id)
            .cloned()
            .collect();
        if after != before {
            set_ext(
                &mut concept.extensions,
                "memory_supersedes",
                Yaml::Array(after.into_iter().map(ys).collect()),
            );
            changed = true;
        }
        if changed {
            concept.concept_id = cid;
            bundle.write_concept(&mut concept)?;
        }
    }
    Ok(())
}

/// Read a memory-namespaced concept by full concept id or path.
pub fn get_memory(bundle: &Bundle, path: &str) -> Result<Option<Concept>, ToolError> {
    let bare = path.strip_suffix(".md").unwrap_or(path);
    let concept = match bundle.read_concept(&memory_ref_cid(path)) {
        Ok(c) => Some(c),
        Err(_) => bundle.read_concept(bare).ok(),
    };
    Ok(concept.filter(|c| in_memory_namespace(bundle, c)))
}

/// List memory concepts, optionally filtered by tier or tag.
pub fn list_memories(bundle: &Bundle, tier: Option<&str>, tag: Option<&str>) -> Vec<Concept> {
    let prefix = tier.map_or_else(|| "memory/".to_string(), |t| format!("{}/", tier_dir(t)));
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some(&prefix)) {
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if tag.is_some_and(|tag| !c.tags.iter().any(|t| t == tag)) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Delete only a memory-namespaced concept and its exact reference rows.
pub fn delete_memory(
    bundle: &Bundle,
    memory_path: &str,
    conn: Option<&Connection>,
) -> Result<bool, ToolError> {
    if memory_path.contains("..") {
        return Ok(false);
    }
    let _lock = bundle.lock()?;
    let (concept_id, rel) = match get_memory(bundle, memory_path)? {
        Some(c) => (c.concept_id.clone(), rel_cid(bundle, &c.concept_id)),
        // An unread concept is deletable only when its path resolves under memory/.
        None => {
            let bare = memory_path.strip_suffix(".md").unwrap_or(memory_path);
            let cid = if is_promoted_memory(bare) {
                bare.to_string()
            } else {
                memory_ref_cid(memory_path)
            };
            let Ok(file) = bundle.validate_concept_path(&cid) else {
                return Ok(false);
            };
            let concept_id = file.with_extension("").to_string_lossy().to_string();
            let rel = rel_cid(bundle, &concept_id);
            (concept_id, rel)
        }
    };
    if !in_memory_dir(&rel) && !is_promoted_memory(&rel) {
        return Ok(false);
    }
    let Ok(file_path) = bundle.validate_concept_path(&rel) else {
        return Ok(false);
    };
    if !file_path.exists() {
        return Ok(false);
    }
    unlink_supersession(bundle, &rel)?;
    std::fs::remove_file(&file_path).map_err(|e| ToolError(e.to_string()))?;
    if let Some(conn) = conn {
        delete_memory_rows(bundle, &concept_id, conn)?;
    }
    Ok(true)
}

pub(super) fn delete_memory_rows(
    bundle: &Bundle,
    concept_id: &str,
    conn: &Connection,
) -> Result<(), ToolError> {
    let rel = rel_cid(bundle, concept_id);
    // Refs also drop rows keyed by any absolute-path form of the id.
    conn.execute(
        "DELETE FROM memory_refs WHERE memory_path IN (?1, ?2) OR memory_path LIKE ?3 ESCAPE '\\'",
        rusqlite::params![rel, concept_id, format!("%/{}", escape_like(&rel))],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    let mut ids = vec![rel];
    if ids[0] != concept_id {
        ids.push(concept_id.to_string());
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let params: Vec<&str> = ids.iter().map(String::as_str).collect();
    for (table, column) in [
        ("memory_validity", "concept_id"),
        ("memory_embeddings", "doc_id"),
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE {column} IN ({placeholders})"),
            rusqlite::params_from_iter(params.iter()),
        )
        .map_err(|e| ToolError(e.to_string()))?;
    }
    Ok(())
}

/// Move a memory to a strictly lower tier and return its new path.
pub fn demote_memory(
    bundle: &Bundle,
    memory_path: &str,
    target_tier: &str,
    conn: Option<&Connection>,
) -> Result<Option<String>, ToolError> {
    let _lock = bundle.lock()?;
    let Some(mut concept) = get_memory(bundle, memory_path)? else {
        return Ok(None);
    };
    let current = concept
        .ext_str("memory_tier")
        .unwrap_or("drafts")
        .to_string();
    let (Some(ti), Some(ci)) = (
        TIER_ORDER.iter().position(|t| *t == target_tier),
        TIER_ORDER.iter().position(|t| *t == current),
    ) else {
        return Ok(None);
    };
    if ti <= ci {
        return Ok(None);
    }
    let old_id = rel_cid(bundle, &concept.concept_id);
    set_ext(&mut concept.extensions, "memory_tier", ys(target_tier));
    let new_id = store_memory(&mut concept, bundle, target_tier, Some(&old_id), conn)?;
    Ok(Some(new_id))
}

/// Promote a memory to a knowledge document and return the document's id.
pub fn promote_memory(
    bundle: &Bundle,
    memory_path: &str,
    conn: Option<&Connection>,
) -> Result<Option<String>, ToolError> {
    let _lock = bundle.lock()?;
    let Some(memory) = get_memory(bundle, memory_path)? else {
        return Ok(None);
    };
    let old_id = rel_cid(bundle, &memory.concept_id);
    let mut document = decision_document(&memory, conn);
    let title = document.title.as_deref().unwrap_or_default();
    document.concept_id = unused_decision_id(bundle, title)?;
    bundle.write_concept(&mut document)?;
    let new_id = document.concept_id;
    relink_moved_entries(bundle, &[(old_id.clone(), new_id.clone())])?;
    if let Some(conn) = conn {
        delete_memory_rows(bundle, &old_id, conn)?;
    }
    // Last, so that a run stopped before this point leaves the memory whole.
    std::fs::remove_file(bundle.concept_file(&old_id)?).map_err(|e| ToolError(e.to_string()))?;
    Ok(Some(new_id))
}

/// What a memory loses when it becomes a document; every other field stays.
const MEMORY_ONLY_FIELDS: [&str; 4] = [
    "memory_tier",
    "memory_status",
    "memory_type",
    "memory_score",
];

/// Step values that come from the graph; redaction takes some file names for keys.
const STEP_CODE_FIELDS: [&str; 5] = ["symbol", "qualified", "file", "id", "hash"];

/// Every text in `value` redacted, except under the keys `exact`.
fn redacted_value(value: &Yaml, exact: &[&str]) -> Yaml {
    match value {
        Yaml::String(text) => ys(strip_private_data(text)),
        Yaml::Array(items) => Yaml::Array(items.iter().map(|v| redacted_value(v, exact)).collect()),
        Yaml::Hash(fields) => Yaml::Hash(
            fields
                .iter()
                .map(|(key, value)| {
                    let is_exact = key.as_str().is_some_and(|key| exact.contains(&key));
                    let value = if is_exact {
                        value.clone()
                    } else {
                        redacted_value(value, exact)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The resource redacted, except a path of the index: redaction takes some file names for keys.
fn redacted_resource(memory: &Concept, conn: Option<&Connection>) -> Option<String> {
    let resource = memory.resource.as_deref()?;
    let file = resource.rsplit('#').next().unwrap_or(resource);
    let path = match file.rsplit_once(':') {
        Some((path, lines)) if lines.bytes().all(|b| b.is_ascii_digit() || b == b'-') => path,
        _ => file,
    };
    let path = path.trim().trim_start_matches("./");
    let is_indexed = conn.is_some_and(|conn| file_exists(conn, path).unwrap_or(false));
    match resource.rfind(path) {
        Some(at) if is_indexed => {
            let (before, after) = (&resource[..at], &resource[at + path.len()..]);
            let (before, after) = (strip_private_data(before), strip_private_data(after));
            Some(format!("{before}{path}{after}"))
        }
        _ => Some(strip_private_data(resource)),
    }
}

/// The redacted knowledge document a memory becomes, still without an id.
fn decision_document(memory: &Concept, conn: Option<&Connection>) -> Concept {
    let redacted = |text: &Option<String>| text.as_deref().map(strip_private_data);
    let memory_type = strip_private_data(memory.ext_str("memory_type").unwrap_or("decision"));
    let mut tags: Vec<String> = memory.tags.iter().map(|t| strip_private_data(t)).collect();
    if !tags.contains(&memory_type) {
        tags.push(memory_type);
    }
    let mut extensions: Vec<(String, Yaml)> = vec![
        ("tier".into(), ys("asserted")),
        ("doc_status".into(), ys("active")),
        ("doc_owner".into(), ys("")),
        ("doc_source".into(), ys("")),
        ("epic_link".into(), ys("")),
        ("affects_modules".into(), str_list_yaml(&[])),
        ("affects_repos".into(), str_list_yaml(&[])),
    ];
    // The terms are words of the accepted text, so a secret in it would show in them.
    let secret_in_terms = ["path_story", "path_intent"]
        .iter()
        .filter_map(|key| memory.ext_str(key))
        .any(|text| strip_private_data(text) != text);
    for (key, value) in &memory.extensions {
        let replaced = extensions.iter().any(|(set, _)| set == key);
        if replaced
            || MEMORY_ONLY_FIELDS.contains(&key.as_str())
            || (key == "path_terms" && secret_in_terms)
        {
            continue;
        }
        let value = match key.as_str() {
            "relates_to" | "memory_supersedes" | "memory_superseded_by" | "promotion_history" => {
                value.clone()
            }
            "path_steps" => redacted_value(value, &STEP_CODE_FIELDS),
            _ => redacted_value(value, &[]),
        };
        extensions.push((key.clone(), value));
    }
    let mut document = Concept {
        type_: "Knowledge-decision".to_string(),
        title: redacted(&memory.title),
        description: redacted(&memory.description),
        resource: redacted_resource(memory, conn),
        tags,
        body: strip_private_data(&memory.body),
        extensions,
        concept_id: String::new(),
        ..memory.clone()
    };
    let score = memory.ext_f64("memory_score").unwrap_or(0.0);
    append_promotion(&mut document, "force_promote", score);
    document
}

/// `add_document` replaces a document of the same title, so a taken id gets a suffix.
fn unused_decision_id(bundle: &Bundle, title: &str) -> Result<String, ToolError> {
    let base = doc_concept_id(title, "decision", None);
    let mut id = base.clone();
    while bundle.concept_file(&id)?.exists() {
        id = format!("{}-{}", base.trim_end_matches('-'), unique_suffix());
    }
    Ok(id)
}

/// The deterministic critic's fixed score when no LLM critic is wired.
pub const DEFAULT_CRITIC_SCORE: f64 = 0.5;

pub(super) fn append_promotion(concept: &mut Concept, action: &str, score: f64) {
    let entry = Yaml::Hash({
        let mut h = Hash::new();
        h.insert(ys("date"), ys(iso_utc_now()));
        h.insert(ys("action"), ys(action));
        h.insert(ys("score"), Yaml::Real(fmt_score(score)));
        h
    });
    match concept
        .extensions
        .iter_mut()
        .find(|(k, _)| k == "promotion_history")
    {
        Some((_, Yaml::Array(items))) => items.push(entry),
        Some(slot) => slot.1 = Yaml::Array(vec![entry]),
        None => concept
            .extensions
            .push(("promotion_history".into(), Yaml::Array(vec![entry]))),
    }
}

/// `memory_refs` rows are keyed by the bundle-relative memory id; a row written
/// under an absolute path still matches through its relative suffix.
const MEMORY_PATH_MATCH: &str = "(memory_path = ?1 OR memory_path LIKE ?2 ESCAPE '\\')";

/// The predicate + params selecting one concept's `memory_refs` rows in either
/// stored form (bundle-relative or absolute path).
pub(super) fn memory_refs_match(concept_id: &str) -> Option<(String, Vec<String>)> {
    if concept_id.is_empty() {
        return None;
    }
    // Stored rows and the relative suffix are `/`-separated; an id may carry `\`.
    let concept_id = concept_id.replace('\\', "/");
    let rel = if Path::new(&concept_id).is_absolute() {
        concept_id.find("memory/").map(|pos| &concept_id[pos..])
    } else {
        Some(concept_id.as_str())
    };
    Some(match rel {
        None => ("memory_path = ?1".to_string(), vec![concept_id.to_string()]),
        Some(rel) if rel == concept_id => (
            MEMORY_PATH_MATCH.to_string(),
            vec![rel.to_string(), format!("%/{}", escape_like(rel))],
        ),
        Some(rel) => (
            "(memory_path = ?1 OR memory_path = ?2 OR memory_path LIKE ?3 ESCAPE '\\')".to_string(),
            vec![
                concept_id.to_string(),
                rel.to_string(),
                format!("%/{}", escape_like(rel)),
            ],
        ),
    })
}

/// Borrowed SQL values for a slice of owned strings.
pub(super) fn sql_values(params: &[String]) -> Vec<&dyn rusqlite::ToSql> {
    params.iter().map(|p| p as &dyn rusqlite::ToSql).collect()
}

/// The most recent memory_refs row's referenced_at for one memory path.
fn last_recalled(conn: &Connection, memory_path: &str) -> Option<String> {
    let (predicate, params) = memory_refs_match(memory_path)?;
    let params = sql_values(&params);
    conn.query_row(
        &format!("SELECT MAX(referenced_at) FROM memory_refs WHERE {predicate}"),
        params.as_slice(),
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

pub(super) fn age_days(ts: &str) -> f64 {
    let Some(secs) = parse_memory_timestamp(ts) else {
        return 0.0;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (now - secs) as f64 / 86_400.0
}

/// Expire raw and stale tribal memories into the archived tier.
pub fn decay(
    bundle: &Bundle,
    raw_max_days: i64,
    tribal_max_stale: i64,
    conn: Option<&Connection>,
) -> Result<(usize, usize), ToolError> {
    let _lock = bundle.lock()?;
    in_one_pass(bundle, conn, |moves| {
        let mut expired = 0;
        let mut archived = 0;
        for concept in list_memories(bundle, Some("raw"), None) {
            let expire = concept
                .timestamp
                .as_deref()
                .is_some_and(|ts| age_days(ts) > raw_max_days as f64);
            if expire {
                let mut c = concept;
                let old_id = c.concept_id.clone();
                write_to_tier(&mut c, bundle, "archived", Some(&old_id), conn, moves)?;
                expired += 1;
            }
        }
        for concept in list_memories(bundle, Some("tribal"), None) {
            // A memory that is still recalled stays: staleness runs from the last
            // recall, falling back to the creation timestamp when never recalled.
            let last_seen = conn
                .and_then(|conn| last_recalled(conn, &rel_cid(bundle, &concept.concept_id)))
                .or_else(|| concept.timestamp.clone());
            let stale = last_seen
                .as_deref()
                .is_some_and(|ts| age_days(ts) > tribal_max_stale as f64);
            if stale {
                let mut c = concept;
                let old_id = c.concept_id.clone();
                write_to_tier(&mut c, bundle, "archived", Some(&old_id), conn, moves)?;
                archived += 1;
            }
        }
        Ok((expired, archived))
    })
}
