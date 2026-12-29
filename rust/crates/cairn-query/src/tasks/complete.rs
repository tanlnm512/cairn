//! Task completion, critic verdicts, revise chains, and drops.

use std::collections::HashSet;
use std::path::Path;

use regex::Regex;
use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{
    Added, Bundle, Concept, CriticResult, LinkReview, ToolError, critic_concept_opts,
    extract_file_refs, file_exists, iso_utc_now, normalize_doc_id, strip_private_data,
    symbol_exists,
};

use super::queue::{claim_marker_path, create_task};
use super::record::{Task, read, task_to_concept, ys};
use super::specs_doclink::{parse_doc_link_result, validate_doc_link_edges};

pub const MAX_REVISE_CYCLES: i64 = 3;

const RACE_LOST: &str = "task no longer in-progress; another writer finished it";

#[derive(Clone, Debug)]
pub struct CompleteOutcome {
    pub task_id: String,
    pub promoted: bool,
    pub revised: bool,
    pub dropped: bool,
    pub refused: bool,
    pub errors: Vec<String>,
    pub quality: f64,
    /// Pairs of a `doc-link` result that now wait for review.
    pub pairs_to_review: usize,
    /// Pairs of a `doc-link` result left out as linked already or dropped before.
    pub pairs_skipped: usize,
}

impl CompleteOutcome {
    fn refused(task_id: &str, errors: Vec<String>) -> Self {
        Self {
            task_id: task_id.to_string(),
            promoted: false,
            revised: false,
            dropped: false,
            refused: true,
            errors,
            quality: 0.0,
            pairs_to_review: 0,
            pairs_skipped: 0,
        }
    }

    fn held(task_id: &str, errors: Vec<String>) -> Self {
        Self {
            task_id: task_id.to_string(),
            promoted: false,
            revised: false,
            dropped: false,
            refused: false,
            errors,
            quality: 0.0,
            pairs_to_review: 0,
            pairs_skipped: 0,
        }
    }
}

fn ownership_error(task: &Task, claimer: Option<&str>) -> Option<String> {
    let claimer = claimer?;
    if !task.assigned_to.is_empty() && claimer != task.assigned_to {
        Some(format!(
            "ownership mismatch: task owned by '{}' but complete called by '{claimer}'",
            task.assigned_to
        ))
    } else {
        None
    }
}

/// Re-read and verify status and ownership while holding the bundle lock.
fn verify_claim_locked(
    bundle: &Bundle,
    task_id: &str,
    claimer: Option<&str>,
) -> Result<Result<Task, CompleteOutcome>, ToolError> {
    let Some(current) = read(bundle, task_id)? else {
        return Ok(Err(CompleteOutcome::refused(
            task_id,
            vec![RACE_LOST.into()],
        )));
    };
    if current.status != "in-progress" {
        return Ok(Err(CompleteOutcome::refused(
            task_id,
            vec![RACE_LOST.into()],
        )));
    }
    if let Some(err) = ownership_error(&current, claimer) {
        return Ok(Err(CompleteOutcome::refused(task_id, vec![err])));
    }
    Ok(Ok(current))
}

fn write_result_concept(
    bundle: &Bundle,
    task_id: &str,
    task: &Task,
    result: &str,
    critic_status: Option<&str>,
) -> Result<(), ToolError> {
    let mut extensions = Vec::new();
    if let Some(status) = critic_status {
        extensions.push(("critic_status".into(), ys(status)));
    }
    let mut result_concept = Concept {
        type_: "Task-Result".into(),
        title: Some(format!("Result for {task_id}")),
        description: None,
        resource: Some(task.resource.clone()),
        tags: Vec::new(),
        timestamp: Some(iso_utc_now()),
        generated_by: None,
        status: None,
        stale_after: None,
        concept_id: task.result_concept_id(),
        body: result.to_string(),
        extensions,
    };
    bundle.write_concept(&mut result_concept)
}

/// Persist a terminal task status and remove its claim marker under the bundle lock.
fn write_terminal_locked(bundle: &Bundle, task: &Task, status: &str) -> Result<(), ToolError> {
    let mut finished = task.clone();
    finished.status = status.to_string();
    finished.completed_at = iso_utc_now();
    let mut concept = task_to_concept(&finished);
    bundle.write_concept(&mut concept)?;
    if let Some(marker) = claim_marker_path(bundle, &task.id) {
        let _ = std::fs::remove_file(&marker);
    }
    Ok(())
}

/// The enriched Wiki-Article: the promoted page's body read at completion
/// time with `new_sections` appended and sources merged.
#[allow(clippy::too_many_arguments)]
fn enriched_article(
    bundle: &Bundle,
    task: &Task,
    task_id: &str,
    repo: &str,
    page_id: &str,
    new_sections: &str,
    new_sources: Option<&[Yaml]>,
    commit_sha: Option<&str>,
) -> Result<Concept, ToolError> {
    let current = bundle.read_concept(&format!("wiki/pages/{repo}/{page_id}"))?;
    let base = current.body;
    let mut merged: Vec<Yaml> = current
        .extensions
        .iter()
        .filter(|(k, _)| k == "sources")
        .flat_map(|(_, v)| match v {
            Yaml::Array(items) => items.clone(),
            _ => Vec::new(),
        })
        .collect();
    if let Some(entries) = new_sources {
        for entry in entries {
            if !merged.contains(entry) {
                merged.push(entry.clone());
            }
        }
    }
    let body = if base.is_empty() {
        new_sections.to_string()
    } else {
        format!("{base}\n\n{new_sections}")
    };
    let mut extensions = vec![
        ("page_id".into(), ys(page_id)),
        ("repo".into(), ys(repo)),
        (
            "input_hash".into(),
            task.fact("input_hash").cloned().unwrap_or(Yaml::Null),
        ),
        ("task_id".into(), ys(task_id)),
    ];
    if let Some(sha) = commit_sha {
        extensions.push(("commit_sha".into(), ys(sha)));
    }
    Ok(Concept {
        type_: "Wiki-Article".into(),
        title: Some(format!("Wiki: {page_id}")),
        description: Some(format!("Wiki article for {repo}/{page_id}")),
        resource: Some(page_id.to_string()),
        tags: vec![repo.to_string(), "wiki".into()],
        timestamp: Some(iso_utc_now()),
        generated_by: None,
        status: None,
        stale_after: None,
        concept_id: format!("wiki/pages/{repo}/{page_id}"),
        body,
        extensions: {
            let mut ext = extensions;
            if !merged.is_empty() {
                ext.push(("sources".into(), Yaml::Array(merged)));
            }
            ext
        },
    })
}

fn derive_title(module_path: &str) -> String {
    let parts: Vec<&str> = module_path
        .trim_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() >= 2 {
        parts[parts.len() - 2..].join(" / ")
    } else {
        parts.last().copied().unwrap_or(module_path).to_string()
    }
}

/// The named repo's HEAD commit hash, or None. The repo root comes from the
/// store's repos table when a connection is given, else the workspace fallbacks.
pub fn repo_head(
    conn: Option<&Connection>,
    workspace: Option<&Path>,
    repo: &str,
) -> Option<String> {
    let ws = workspace?;
    let mut repo_path = ws.join(repo);
    let row: Option<String> = conn
        .and_then(|conn| {
            conn.query_row(
                "SELECT path FROM repos WHERE name = ? OR id = ? LIMIT 1",
                rusqlite::params![repo, repo],
                |r| r.get(0),
            )
            .ok()
        })
        .flatten();
    if let Some(root) = row {
        repo_path = if root == "." {
            ws.to_path_buf()
        } else {
            ws.join(root)
        };
    } else {
        let single_repo = ws.join(".git").exists()
            && ws
                .read_dir()
                .ok()?
                .all(|e| e.ok().is_none_or(|e| !e.path().join(".git").exists()));
        if single_repo {
            repo_path = ws.to_path_buf();
        }
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo_path)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// Open fence: its character and the run length a closing fence must reach.
type Fence = (char, usize);

/// Content of `line` past an indentation of at most three columns, else None.
fn unindented(line: &str) -> Option<&str> {
    let mut cols = 0;
    for (idx, ch) in line.char_indices() {
        match ch {
            ' ' => cols += 1,
            '\t' => cols += 4 - cols % 4,
            _ => return (cols <= 3).then_some(&line[idx..]),
        }
        if cols > 3 {
            return None;
        }
    }
    None
}

/// Opening fence of `line`, else None.
fn fence_open(line: &str) -> Option<Fence> {
    let rest = unindented(line)?;
    let ch = rest.chars().next()?;
    if !matches!(ch, '`' | '~') {
        return None;
    }
    let len = rest.chars().take_while(|&c| c == ch).count();
    (len >= 3 && (ch != '`' || !rest[len..].contains('`'))).then_some((ch, len))
}

/// True when `line` closes `fence`: same character, at least as long, whitespace only after.
fn fence_closes(line: &str, fence: Fence) -> bool {
    let Some(rest) = unindented(line) else {
        return false;
    };
    let run = rest.chars().take_while(|&c| c == fence.0).count();
    run >= fence.1 && rest[run..].trim().is_empty()
}

/// True when `line` is fenced code: content of the open `fence`, or a line opening or closing one.
fn fenced(fence: &mut Option<Fence>, line: &str) -> bool {
    if let Some(open) = *fence {
        if fence_closes(line, open) {
            *fence = None;
        }
        return true;
    }
    *fence = fence_open(line);
    fence.is_some()
}

/// Heading text of `line` (indented at most three columns), else None.
fn heading_text(line: &str) -> Option<&str> {
    let rest = unindented(line)?;
    rest.starts_with('#').then_some(rest.trim_end())
}

pub(super) fn find_sources_heading(lines: &[&str]) -> Option<usize> {
    let mut fence: Option<Fence> = None;
    for (i, line) in lines.iter().enumerate() {
        if fenced(&mut fence, line) {
            continue;
        }
        if heading_text(line) == Some("## Sources") {
            return Some(i);
        }
    }
    None
}

pub(super) fn parse_sources_footer(body: &str) -> Option<Vec<String>> {
    static LINK_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let link_re =
        LINK_RE.get_or_init(|| Regex::new(r"\[[^\]]*\]\(([^)\s]+)\)").expect("link regex"));
    let lines: Vec<&str> = body.lines().collect();
    let start = find_sources_heading(&lines)? + 1;
    let mut entries = Vec::new();
    let mut fence: Option<Fence> = None;
    for line in &lines[start..] {
        let stripped = line.trim();
        if fenced(&mut fence, line) {
            continue;
        }
        if stripped.is_empty() {
            continue;
        }
        if heading_text(line).is_some() {
            break;
        }
        let targets: Vec<&str> = link_re
            .captures_iter(stripped)
            .filter_map(|c| c.get(1).map(|m| m.as_str()))
            .collect();
        if !targets.is_empty() {
            entries.extend(
                targets
                    .into_iter()
                    .map(|t| t.split('#').next().unwrap_or(t).to_string()),
            );
            continue;
        }
        entries.extend(extract_file_refs(stripped));
    }
    Some(entries)
}

/// (resolved entries, errors) for footer entries against the graph.
fn resolve_sources(conn: &Connection, entries: &[String]) -> (Vec<String>, Vec<String>) {
    let mut resolved = Vec::new();
    let mut errors = Vec::new();
    for entry in entries {
        let is_file = file_exists(conn, entry).unwrap_or(false);
        if is_file || symbol_exists(conn, entry).unwrap_or(false) {
            resolved.push(entry.clone());
        } else {
            errors.push(format!("Unresolved Sources footer entry: {entry}"));
        }
    }
    (resolved, errors)
}

/// Mark done and run the deterministic critic on the result. On fact-check
/// failure spawns a revise task (up to MAX_REVISE_CYCLES); an exhausted chain
/// persists status failed. A `claimer` that does not own the task refuses.
pub fn complete_task(
    bundle: &Bundle,
    task_id: &str,
    result: &str,
    conn: Option<&Connection>,
    claimer: Option<&str>,
    workspace: Option<&Path>,
) -> Result<CompleteOutcome, ToolError> {
    let Some(task) = read(bundle, task_id)? else {
        return Ok(CompleteOutcome::refused(
            task_id,
            vec!["task not in-progress or not found".into()],
        ));
    };
    if task.status != "in-progress" {
        return Ok(CompleteOutcome::refused(
            task_id,
            vec!["task not in-progress or not found".into()],
        ));
    }
    if let Some(err) = ownership_error(&task, claimer) {
        return Ok(CompleteOutcome::refused(task_id, vec![err]));
    }
    // Task results derive from user session content: scrub before persist
    let result = strip_private_data(result);
    if task.task_kind.starts_with("wiki-page") && task.fact_str("repo").is_empty() {
        return Ok(CompleteOutcome::held(
            task_id,
            vec!["wiki-page task is missing the required 'repo' fact".into()],
        ));
    }
    // doc-link completions are gate-checked before anything is written
    let mut doc_link_edges: Vec<(String, String, String)> = Vec::new();
    if task.task_kind == "doc-link" {
        let Some(_conn) = conn else {
            return Ok(CompleteOutcome::held(
                task_id,
                vec!["doc-link completion requires a graph database connection".into()],
            ));
        };
        let (edges, mut errors) = parse_doc_link_result(&result);
        doc_link_edges = edges;
        if errors.is_empty() && doc_link_edges.is_empty() {
            // an empty result must not promote vacuously
            errors.push("no proposed edges found".into());
        }
        if errors.is_empty() {
            let members = match task.fact("members") {
                Some(Yaml::Array(items)) => Some(
                    items
                        .iter()
                        .filter_map(|i| match i {
                            Yaml::String(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect::<Vec<String>>(),
                ),
                _ => None,
            };
            errors = validate_doc_link_edges(bundle, &doc_link_edges, members.as_deref());
        }
        if !errors.is_empty() {
            return Ok(CompleteOutcome::held(task_id, errors));
        }
    }
    let Some(conn) = conn else {
        let _lock = bundle.lock()?;
        let current = match verify_claim_locked(bundle, task_id, claimer)? {
            Ok(t) => t,
            Err(refused) => return Ok(refused),
        };
        write_result_concept(bundle, task_id, &current, &result, None)?;
        write_terminal_locked(bundle, &current, "done")?;
        return Ok(CompleteOutcome::held(task_id, Vec::new()));
    };
    // any failure past this point leaves the task
    // in-progress and re-completable, nothing is promoted
    Ok(complete_with_critic(
        bundle,
        conn,
        task_id,
        &task,
        &result,
        claimer,
        workspace,
        &doc_link_edges,
    )
    .unwrap_or_else(|e| {
        CompleteOutcome::held(task_id, vec![format!("critic execution failed: {}", e.0)])
    }))
}

#[allow(clippy::too_many_arguments)]
fn complete_with_critic(
    bundle: &Bundle,
    conn: &Connection,
    task_id: &str,
    task: &Task,
    result: &str,
    claimer: Option<&str>,
    workspace: Option<&Path>,
    doc_link_edges: &[(String, String, String)],
) -> Result<CompleteOutcome, ToolError> {
    let mut critic_result = run_critic(conn, task, result)?;
    let wiki_page = task.task_kind.starts_with("wiki-page");
    let mut wiki_sources: Option<Vec<Yaml>> = None;
    if wiki_page {
        match parse_sources_footer(result) {
            None => {
                if !critic_result
                    .errors
                    .iter()
                    .any(|e| e.contains("## Sources"))
                {
                    critic_result
                        .errors
                        .push("Missing required `## Sources` footer heading".into());
                }
                critic_result.passed = false;
            }
            Some(entries) if entries.is_empty() => {
                critic_result
                    .errors
                    .push("Sources footer must list at least one verified file or symbol".into());
                critic_result.passed = false;
            }
            Some(entries) => {
                let (resolved, source_errors) = resolve_sources(conn, &entries);
                let body_unresolved: Vec<String> = extract_file_refs(result)
                    .into_iter()
                    .filter(|r| !file_exists(conn, r).unwrap_or(false))
                    .collect();
                let filtered: Vec<String> = source_errors
                    .into_iter()
                    .filter(|e| {
                        !body_unresolved
                            .iter()
                            .any(|r| e.ends_with(&format!(": {r}")))
                    })
                    .collect();
                if !filtered.is_empty() {
                    critic_result.errors.extend(filtered);
                    critic_result.passed = false;
                } else if resolved.is_empty() {
                    if critic_result.errors.is_empty() {
                        critic_result.errors.push(
                            "Sources footer must list at least one verified file or symbol".into(),
                        );
                    }
                    critic_result.passed = false;
                } else {
                    wiki_sources = Some(
                        resolved
                            .into_iter()
                            .map(|e| {
                                if file_exists(conn, &e).unwrap_or(false) {
                                    Yaml::Hash({
                                        let mut h = Hash::new();
                                        h.insert(ys("path"), ys(&e));
                                        h
                                    })
                                } else {
                                    Yaml::Hash({
                                        let mut h = Hash::new();
                                        h.insert(ys("symbol"), ys(&e));
                                        h
                                    })
                                }
                            })
                            .collect(),
                    );
                }
            }
        }
    }
    let _lock = bundle.lock()?;
    let current = match verify_claim_locked(bundle, task_id, claimer)? {
        Ok(t) => t,
        Err(refused) => return Ok(refused),
    };
    if !critic_result.passed {
        write_result_concept(bundle, task_id, &current, result, Some("failed"))?;
        if current.attempt <= MAX_REVISE_CYCLES {
            write_terminal_locked(bundle, &current, "done")?;
            create_revise_child(bundle, &current, task_id, &critic_result.errors)?;
            return Ok(CompleteOutcome {
                task_id: task_id.to_string(),
                promoted: false,
                revised: true,
                dropped: false,
                refused: false,
                errors: critic_result.errors,
                quality: critic_result.quality_score,
                pairs_to_review: 0,
                pairs_skipped: 0,
            });
        }
        write_terminal_locked(bundle, &current, "failed")?;
        return Ok(CompleteOutcome {
            task_id: task_id.to_string(),
            promoted: false,
            revised: false,
            dropped: true,
            refused: false,
            errors: critic_result.errors,
            quality: critic_result.quality_score,
            pairs_to_review: 0,
            pairs_skipped: 0,
        });
    }
    let mut promoted = false;
    let warning_marker = || -> String {
        if critic_result.warnings.is_empty() {
            result.to_string()
        } else {
            format!(
                "> [critic-warning] {}\n\n{result}",
                critic_result.warnings.join("; ")
            )
        }
    };
    if matches!(
        current.task_kind.as_str(),
        "compass-synthesize" | "compass-revise"
    ) {
        let module_path = current.resource.clone();
        let mut compass_concept = Concept {
            type_: "Compass".into(),
            title: Some(derive_title(&module_path)),
            description: Some(format!("Navigation guide for {module_path}")),
            resource: Some(module_path.clone()),
            tags: module_path
                .trim_matches('/')
                .split('/')
                .filter(|t| !t.is_empty())
                .take(6)
                .map(String::from)
                .collect(),
            timestamp: Some(iso_utc_now()),
            generated_by: None,
            status: None,
            stale_after: None,
            concept_id: format!(
                "compass/{}",
                module_path.trim_matches('/').replace('/', "-")
            ),
            body: warning_marker(),
            extensions: Vec::new(),
        };
        bundle.write_concept(&mut compass_concept)?;
        promoted = true;
    }
    if matches!(
        current.task_kind.as_str(),
        "flow-synthesize" | "flow-revise"
    ) {
        let entry = current.resource.clone();
        let safe_id = entry.replace(['/', '.', '#'], "-");
        let mut flow_concept = Concept {
            type_: "Compass".into(),
            title: Some(format!("Flow: {entry}")),
            description: Some(format!("Execution flow traced from `{entry}`")),
            resource: Some(entry.clone()),
            tags: vec![
                "flow".into(),
                entry.split('.').next_back().unwrap_or(&entry).to_string(),
            ],
            timestamp: Some(iso_utc_now()),
            generated_by: None,
            status: None,
            stale_after: None,
            concept_id: format!("compass/flow-{safe_id}"),
            body: warning_marker(),
            extensions: Vec::new(),
        };
        bundle.write_concept(&mut flow_concept)?;
        promoted = true;
    }
    if wiki_page {
        let repo = current.fact_str("repo");
        let raw_page_id = match current.resource.split_once('/') {
            Some((_, after)) => after.to_string(),
            None => current.resource.clone(),
        };
        let page_id = raw_page_id.replace(['.', '#'], "-");
        let commit_sha = repo_head(Some(conn), workspace, &repo);
        let mut wiki_concept = if current.task_kind.starts_with("wiki-page-enrich") {
            enriched_article(
                bundle,
                &current,
                task_id,
                &repo,
                &page_id,
                result,
                wiki_sources.as_deref(),
                commit_sha.as_deref(),
            )?
        } else {
            let mut extensions = vec![
                ("page_id".into(), ys(&page_id)),
                ("repo".into(), ys(&repo)),
                (
                    "input_hash".into(),
                    current.fact("input_hash").cloned().unwrap_or(Yaml::Null),
                ),
                ("task_id".into(), ys(task_id)),
            ];
            if let Some(sha) = commit_sha.as_deref() {
                extensions.push(("commit_sha".into(), ys(sha)));
            }
            if let Some(sources) = wiki_sources.clone() {
                extensions.push(("sources".into(), Yaml::Array(sources)));
            }
            Concept {
                type_: "Wiki-Article".into(),
                title: Some(format!("Wiki: {page_id}")),
                description: Some(format!("Wiki article for {repo}/{page_id}")),
                resource: Some(page_id.clone()),
                tags: vec![repo.clone(), "wiki".into()],
                timestamp: Some(iso_utc_now()),
                generated_by: None,
                status: None,
                stale_after: None,
                concept_id: format!("wiki/pages/{repo}/{page_id}"),
                body: warning_marker(),
                extensions,
            }
        };
        bundle.write_concept(&mut wiki_concept)?;
        promoted = true;
    }
    let (mut pairs_to_review, mut pairs_skipped) = (0, 0);
    if current.task_kind == "doc-link" {
        (pairs_to_review, pairs_skipped) = suggest_links(bundle, conn, task_id, doc_link_edges)?;
        promoted = true;
    }
    write_result_concept(bundle, task_id, &current, result, Some("passed"))?;
    write_terminal_locked(bundle, &current, "done")?;
    Ok(CompleteOutcome {
        task_id: task_id.to_string(),
        promoted,
        revised: false,
        dropped: false,
        refused: false,
        errors: critic_result.errors,
        quality: critic_result.quality_score,
        pairs_to_review,
        pairs_skipped,
    })
}

/// Put the pairs that are not linked yet on the review list; a dropped pair stays off.
/// Returns how many pairs wait for review and how many were left out.
fn suggest_links(
    bundle: &Bundle,
    conn: &Connection,
    task_id: &str,
    edges: &[(String, String, String)],
) -> Result<(usize, usize), ToolError> {
    let failed = |e: rusqlite::Error| ToolError(e.to_string());
    let mut linked = conn
        .prepare(
            "SELECT EXISTS (SELECT 1 FROM knowledge_edges WHERE kind != 'derived' \
             AND ((doc_id = ?1 AND related_id = ?2) OR (doc_id = ?2 AND related_id = ?1)))",
        )
        .map_err(failed)?;
    let mut review = LinkReview::load(bundle)?;
    let reason = format!("proposed by task {task_id}");
    let mut skipped = HashSet::new();
    for (from, relation, to) in edges {
        let from = normalize_doc_id(bundle, from);
        let to = normalize_doc_id(bundle, to);
        let is_linked = linked
            .query_row([&from, &to], |row| row.get::<_, bool>(0))
            .map_err(failed)?;
        if is_linked || review.suggest(&from, &to, relation, &reason) == Added::DroppedBefore {
            let mut pair = [from, to];
            pair.sort();
            skipped.insert(pair);
        }
    }
    review.save(bundle)?;
    let listed = review.waiting.iter().filter(|s| s.reason == reason).count();
    Ok((listed, skipped.len()))
}

/// Queue the revise child for a critic-failed task. Called after the done
/// transition committed, so a failure leaves the task done with no child:
/// the error is labeled to say a retry cannot repair it.
pub(super) fn create_revise_child(
    bundle: &Bundle,
    current: &Task,
    task_id: &str,
    errors: &[String],
) -> Result<(), ToolError> {
    let revise_kind = if let Some(base) = current.task_kind.strip_suffix("-synthesize") {
        format!("{base}-revise")
    } else {
        format!("{}-revise", current.task_kind)
    };
    let mut revise_facts = current.facts.clone();
    revise_facts.insert(ys("errors"), Yaml::Array(errors.iter().map(ys).collect()));
    revise_facts.insert(ys("parent_task_id"), ys(task_id));
    create_task(
        bundle,
        &revise_kind,
        &current.resource,
        revise_facts,
        current.attempt,
    )
    .map_err(|e| {
        ToolError(format!(
            "task updated, but result could not be stored: {}",
            e.0
        ))
    })?;
    Ok(())
}

fn run_critic(conn: &Connection, task: &Task, result: &str) -> Result<CriticResult, ToolError> {
    let concept = Concept {
        type_: "Task-Result".into(),
        title: Some(format!("Result for {}", task.id)),
        description: None,
        resource: Some(task.resource.clone()),
        tags: Vec::new(),
        timestamp: Some(iso_utc_now()),
        generated_by: None,
        status: None,
        stale_after: None,
        concept_id: task.result_concept_id(),
        body: result.to_string(),
        extensions: Vec::new(),
    };
    let exempt = matches!(
        task.task_kind.as_str(),
        "wiki-catalog" | "doc-link" | "skill-polish"
    );
    if exempt {
        return Ok(CriticResult {
            errors: Vec::new(),
            warnings: Vec::new(),
            quality_score: 1.0,
            passed: true,
        });
    }
    if task.task_kind.starts_with("memory-") {
        // JSON-lines memory output has no compass headings to score; only an
        // empty result fails.
        let passed = !result.trim().is_empty();
        return Ok(CriticResult {
            errors: if passed {
                Vec::new()
            } else {
                vec!["empty result".into()]
            },
            warnings: Vec::new(),
            quality_score: if passed { 1.0 } else { 0.0 },
            passed,
        });
    }
    if task.task_kind.starts_with("wiki-page") {
        return critic_concept_opts(&concept, conn, Some(&["## Sources"]), true);
    }
    critic_concept_opts(&concept, conn, None, true)
}

#[derive(Clone, Debug)]
pub struct DropOutcome {
    pub task_id: String,
    pub dropped: bool,
    pub errors: Vec<String>,
}

/// Mark a pending or in-progress task dropped (terminal, never re-claimable).
pub fn drop_task(
    bundle: &Bundle,
    task_id: &str,
    by: Option<&str>,
    force: bool,
) -> Result<DropOutcome, ToolError> {
    let _lock = bundle.lock()?;
    let Some(mut task) = read(bundle, task_id)? else {
        return Ok(DropOutcome {
            task_id: task_id.to_string(),
            dropped: false,
            errors: vec!["task not found".into()],
        });
    };
    if task.status != "pending" && task.status != "in-progress" {
        return Ok(DropOutcome {
            task_id: task_id.to_string(),
            dropped: false,
            errors: vec![format!(
                "task is {}; only pending or in-progress tasks can be dropped",
                task.status
            )],
        });
    }
    // An in-progress task belongs to its claimant; only they (or --force)
    // may drop it.
    if !force
        && task.status == "in-progress"
        && !task.assigned_to.is_empty()
        && by.is_some_and(|b| b != task.assigned_to)
    {
        return Ok(DropOutcome {
            task_id: task_id.to_string(),
            dropped: false,
            errors: vec![format!(
                "task is claimed by '{}'; only the claimant or --force can drop it",
                task.assigned_to
            )],
        });
    }
    task.status = "dropped".into();
    let mut concept = task_to_concept(&task);
    bundle.write_concept(&mut concept)?;
    if let Some(marker) = claim_marker_path(bundle, task_id) {
        let _ = std::fs::remove_file(&marker);
    }
    Ok(DropOutcome {
        task_id: task_id.to_string(),
        dropped: true,
        errors: Vec::new(),
    })
}
