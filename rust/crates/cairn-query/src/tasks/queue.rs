//! Task queue: create, update, list, claim.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{self, Bundle, ToolError, iso_utc_now, parse_iso_ts, strip_private_data};

use super::record::{
    TASK_DIR, Task, concept_to_task, new_task_id, now_secs, read, task_to_concept, ys,
};

pub const CLAIM_STALE_SECONDS: i64 = 3600;

/// Queue a new task; returns it already written to the bundle.
pub fn create_task(
    bundle: &Bundle,
    task_kind: &str,
    resource: &str,
    facts: Hash,
    parent_attempt: i64,
) -> Result<Task, ToolError> {
    // Task facts derive from session content: scrub secret-shaped substrings;
    // non-string facts pass through.
    let facts = if !facts.is_empty() {
        facts
            .iter()
            .map(|(k, v)| {
                let scrubbed = match v {
                    Yaml::String(s) => ys(strip_private_data(s)),
                    other => other.clone(),
                };
                (k.clone(), scrubbed)
            })
            .collect::<Hash>()
    } else {
        facts
    };
    let _lock = bundle.lock()?;
    let id = (0..16)
        .find_map(|_| {
            let candidate = new_task_id();
            let path = bundle.root.join(format!("{TASK_DIR}/{candidate}.md"));
            (!path.exists()).then_some(candidate)
        })
        .ok_or_else(|| ToolError("failed to allocate a unique task id".into()))?;
    let task = Task {
        id,
        task_kind: task_kind.to_string(),
        resource: resource.to_string(),
        attempt: parent_attempt + 1,
        created_at: iso_utc_now(),
        facts,
        ..Default::default()
    };
    let mut concept = task_to_concept(&task);
    bundle.write_concept(&mut concept)?;
    Ok(task)
}

/// Apply an in-place update to a task record under the bundle lock.
pub(crate) fn update_task(
    bundle: &Bundle,
    task_id: &str,
    mutate: impl FnOnce(&mut Task),
) -> Result<bool, ToolError> {
    let _lock = bundle.lock()?;
    let Some(mut task) = read(bundle, task_id)? else {
        return Ok(false);
    };
    mutate(&mut task);
    let mut concept = task_to_concept(&task);
    bundle.write_concept(&mut concept)?;
    Ok(true)
}

/// List tasks, optionally filtered by status, exact kind, or kind prefix.
pub fn list_tasks(
    bundle: &Bundle,
    status: Option<&str>,
    kind: Option<&str>,
    kind_prefix: Option<&str>,
) -> Result<Vec<Task>, ToolError> {
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some(&format!("{TASK_DIR}/"))) {
        if cid.ends_with(".result") {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_ != "Task" {
            continue;
        }
        let task = concept_to_task(&concept);
        if status.is_some_and(|s| task.status != s)
            || kind.is_some_and(|k| task.task_kind != k)
            || kind_prefix.is_some_and(|p| !task.task_kind.starts_with(p))
        {
            continue;
        }
        out.push(task);
    }
    Ok(out)
}

pub(super) fn claim_marker_path(bundle: &Bundle, task_id: &str) -> Option<PathBuf> {
    let marker = bundle.root.join(format!("{TASK_DIR}/{task_id}.claim"));
    let root = tools_km::resolve_lenient(&bundle.root);
    let resolved = tools_km::resolve_lenient(&marker);
    // a TASK_ID escaping the bundle root must not write outside it
    resolved.starts_with(&root).then_some(marker)
}

pub(super) fn try_remove_stale_marker(marker: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(marker) else {
        // vanished between create_new failure and stat: retry the create
        return true;
    };
    let Ok(mtime) = meta.modified() else {
        return false;
    };
    // signed: a future mtime (clock skew) reads as fresh
    let mtime_secs = mtime
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let age = now_secs() - mtime_secs;
    if age < CLAIM_STALE_SECONDS as f64 {
        return false;
    }
    std::fs::remove_file(marker).is_ok()
}

/// `claimed_at` in the exact `%Y-%m-%dT%H:%M:%SZ` shape, as epoch seconds.
fn parse_claimed_at(value: &str) -> Option<i64> {
    let b = value.as_bytes();
    let shape = b.len() == 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z';
    if !shape {
        return None;
    }
    parse_iso_ts(value, false)
}

fn claim_is_stale(task: &Task) -> bool {
    match parse_claimed_at(&task.claimed_at) {
        None => true,
        Some(secs) => now_secs() - secs as f64 >= CLAIM_STALE_SECONDS as f64,
    }
}

fn create_marker_exclusive(marker: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
}

/// Claim a pending task under its marker; None when unclaimable or the
/// claimant is live.
pub fn claim_task(
    bundle: &Bundle,
    task_id: &str,
    assigned_to: &str,
) -> Result<Option<Task>, ToolError> {
    let Some(marker) = claim_marker_path(bundle, task_id) else {
        return Ok(None);
    };
    match create_marker_exclusive(&marker) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // marker exists: only a leaked (stale) one may be reclaimed
            if !try_remove_stale_marker(&marker) {
                return Ok(None);
            }
            if create_marker_exclusive(&marker).is_err() {
                return Ok(None);
            }
        }
        Err(_) => return Ok(None),
    }
    let claimed = (|| -> Result<Option<Task>, ToolError> {
        // read-check-write under the bundle lock so a concurrent drop or
        // completion cannot interleave
        let _lock = bundle.lock()?;
        let task = read(bundle, task_id)?;
        // An in-progress task is reclaimable when its claim went stale —
        // a leaked marker (stale_collision) or no marker at all.
        let reclaimable = task.as_ref().is_some_and(|t| t.status == "in-progress")
            && task.as_ref().is_some_and(claim_is_stale);
        match task {
            Some(mut task) if task.status == "pending" || reclaimable => {
                task.status = "in-progress".into();
                task.assigned_to = assigned_to.to_string();
                task.claimed_at = iso_utc_now();
                let mut concept = task_to_concept(&task);
                bundle.write_concept(&mut concept)?;
                Ok(Some(task))
            }
            _ => Ok(None),
        }
    })();
    if claimed.is_err() {
        let _ = std::fs::remove_file(&marker);
    }
    match claimed {
        Ok(None) => {
            let _ = std::fs::remove_file(&marker);
            Ok(None)
        }
        other => other,
    }
}

/// Newest task by (created_at, attempt) -- the head of a revise chain.
pub fn latest_task(tasks: &[Task]) -> Option<&Task> {
    tasks
        .iter()
        .max_by_key(|t| (t.created_at.clone(), t.attempt))
}

/// The task result's critic verdict, or `default` when the result never landed.
pub fn result_critic_status(
    bundle: &Bundle,
    task_id: &str,
    default: Option<&str>,
) -> Option<String> {
    let task = Task {
        id: task_id.to_string(),
        ..Default::default()
    };
    match bundle.read_concept(&task.result_concept_id()) {
        // An unreadable result falls back to the default; a stored result
        // without a verdict is None, never the default.
        Err(_) => default.map(str::to_string),
        Ok(concept) => concept.ext_str("critic_status").map(str::to_string),
    }
}
