//! Knowledge workflows: structured steps, trace, staleness and sync.

use std::collections::HashSet;

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use super::bundle::Bundle;
use super::concept::{Concept, str_of};
use super::flow_workflow::{
    coverage_resource, flow_name_files, flow_same_file_ids, flow_to_workflow, gather_flow_facts,
};
use super::knowledge_docs::{
    add_document, delete_doc_vectors, get_document, list_documents, normalize_doc_id,
};
use super::memory::{set_ext, take_ext};
use super::refs::{file_exists, symbol_exists, symbol_exists_in_file};
use super::util::{ToolError, err, slugify, strip_private_data, ys};

/// One structured workflow step.
#[derive(Debug, Clone, Default)]
pub struct WorkflowStep {
    pub name: Option<String>,
    pub description: Option<String>,
    pub symbol: Option<String>,
    pub file: Option<String>,
}

pub(super) fn steps_yaml(steps: &[WorkflowStep]) -> Yaml {
    Yaml::Array(
        steps
            .iter()
            .map(|s| {
                let mut h = Hash::new();
                if let Some(n) = &s.name {
                    h.insert(ys("name"), ys(n));
                }
                if let Some(d) = &s.description {
                    h.insert(ys("description"), ys(d));
                }
                if let Some(sym) = &s.symbol {
                    h.insert(ys("symbol"), ys(sym));
                }
                if let Some(f) = &s.file {
                    h.insert(ys("file"), ys(f));
                }
                Yaml::Hash(h)
            })
            .collect(),
    )
}

fn steps_of(concept: &Concept) -> Vec<WorkflowStep> {
    match concept.ext("steps") {
        Some(Yaml::Array(items)) => items
            .iter()
            .map(|item| match item {
                Yaml::Hash(h) => WorkflowStep {
                    name: str_of(h.get(&ys("name"))),
                    description: str_of(h.get(&ys("description"))),
                    symbol: str_of(h.get(&ys("symbol"))),
                    file: str_of(h.get(&ys("file"))),
                },
                _ => WorkflowStep::default(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

// --- workflow ---------------------------------------

pub fn resolve_workflow(bundle: &Bundle, ref_: &str) -> Result<Option<Concept>, ToolError> {
    if ref_.starts_with("knowledge/workflow/") {
        return get_document(bundle, ref_);
    }
    let by_slug_id = format!("knowledge/workflow/{}", slugify(ref_));
    if let Some(c) = get_document(bundle, &by_slug_id)? {
        return Ok(Some(c));
    }
    for c in list_documents(bundle, Some("workflow"), None, None) {
        if c.title.as_deref().unwrap_or("").trim().to_lowercase() == ref_.trim().to_lowercase() {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// Resolved workflow projection.
pub struct WorkflowTrace {
    pub title: String,
    pub concept_id: String,
    pub doc_status: String,
    pub steps: Vec<WorkflowStep>,
}

/// Resolve a workflow by title/slug/concept id into its ordered projection.
pub fn trace_workflow(bundle: &Bundle, ref_: &str) -> Result<Option<WorkflowTrace>, ToolError> {
    let Some(concept) = resolve_workflow(bundle, ref_)? else {
        return Ok(None);
    };
    Ok(Some(WorkflowTrace {
        title: concept.title.clone().unwrap_or_default(),
        concept_id: normalize_doc_id(bundle, &concept.concept_id),
        doc_status: concept
            .ext_str("doc_status")
            .unwrap_or("active")
            .to_string(),
        steps: steps_of(&concept),
    }))
}

/// Render the authoritative structured steps as a markdown body.
pub fn render_steps_body(title: &str, steps: &[WorkflowStep]) -> String {
    let mut lines = vec![format!("# {title}\n")];
    for (i, step) in steps.iter().enumerate() {
        let n = i + 1;
        let name = match &step.name {
            Some(name) if !name.is_empty() => name.clone(),
            _ => format!("Step {n}"),
        };
        lines.push(format!("{n}. **{name}**"));
        if let Some(desc) = &step.description
            && !desc.is_empty()
        {
            lines.push(format!("   {desc}"));
        }
        if let Some(sym) = &step.symbol
            && !sym.is_empty()
        {
            lines.push(format!("   - symbol: `{sym}`"));
        }
        if let Some(file) = &step.file
            && !file.is_empty()
        {
            lines.push(format!("   - file: `{file}`"));
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// Store one nonempty workflow and return its concept id.
pub fn add_workflow(
    bundle: &Bundle,
    title: &str,
    steps: Vec<WorkflowStep>,
    tags: Vec<String>,
    affects_modules: Vec<String>,
    affects_repos: Vec<String>,
    resource: Option<&str>,
) -> Result<String, ToolError> {
    if steps.is_empty() {
        return err("add_workflow requires at least one step");
    }
    let body = render_steps_body(title, &steps);
    add_document(
        bundle,
        title,
        &body,
        "workflow",
        tags,
        affects_modules,
        affects_repos,
        resource,
        None,
        None,
        Some(steps),
        None,
        "manual",
    )
}

// --- workflow staleness + sync ---------------------

/// One stale step anchor.
pub struct StaleStep {
    pub step: String,
    pub symbol: String,
    pub file: String,
    pub symbol_ok: bool,
    pub file_ok: bool,
}

/// Staleness report for a workflow's graph anchors.
pub struct WorkflowStalenessReport {
    pub concept_id: String,
    pub title: String,
    pub resource: String,
    pub total_steps: usize,
    pub stale_details: Vec<StaleStep>,
}

impl WorkflowStalenessReport {
    pub fn stale_count(&self) -> usize {
        self.stale_details.len()
    }
}

/// Staleness report for one workflow, resolved by ref; None when unresolved.
pub fn check_workflow_staleness(
    conn: &Connection,
    bundle: &Bundle,
    ref_: &str,
) -> Result<Option<WorkflowStalenessReport>, ToolError> {
    let Some(concept) = resolve_workflow(bundle, ref_)? else {
        return Ok(None);
    };
    let steps = steps_of(&concept);
    let mut stale_details = Vec::new();
    for step in &steps {
        let sym = step.symbol.clone().unwrap_or_default();
        let file = step.file.clone().unwrap_or_default();
        // Skip anchorless steps and truncation-notice pseudo-steps.
        if (sym.is_empty() && file.is_empty()) || sym.starts_with('(') {
            continue;
        }
        let file_ok = if file.is_empty() {
            true
        } else {
            file_exists(conn, &file).map_err(|e| ToolError(e.to_string()))?
        };
        let symbol_ok = if sym.is_empty() {
            true
        } else if !file.is_empty() && file_ok {
            symbol_exists_in_file(conn, &sym, &file).map_err(|e| ToolError(e.to_string()))?
        } else {
            symbol_exists(conn, &sym).map_err(|e| ToolError(e.to_string()))?
        };
        if !symbol_ok || !file_ok {
            stale_details.push(StaleStep {
                step: step.name.clone().unwrap_or_else(|| "?".to_string()),
                symbol: sym,
                file,
                symbol_ok,
                file_ok,
            });
        }
    }
    Ok(Some(WorkflowStalenessReport {
        concept_id: normalize_doc_id(bundle, &concept.concept_id),
        title: concept.title.clone().unwrap_or_default(),
        resource: concept.resource.clone().unwrap_or_default(),
        total_steps: steps.len(),
        stale_details,
    }))
}

/// Staleness reports for every workflow with stale steps, most stale first.
pub fn check_all_workflows(
    conn: &Connection,
    bundle: &Bundle,
) -> Result<Vec<WorkflowStalenessReport>, ToolError> {
    let mut reports = Vec::new();
    for concept in list_documents(bundle, Some("workflow"), None, None) {
        // Resolve each doc by its own concept id: title resolution lets
        // same-title docs shadow each other.
        let cid = normalize_doc_id(bundle, &concept.concept_id);
        if let Some(report) = check_workflow_staleness(conn, bundle, &cid)?
            && report.stale_count() > 0
        {
            reports.push(report);
        }
    }
    reports.sort_by_key(|r| std::cmp::Reverse(r.stale_count()));
    Ok(reports)
}

/// Sync outcome: step delta, or the reason the workflow was left unchanged.
pub struct WorkflowSyncResult {
    pub concept_id: String,
    pub title: String,
    pub resource: String,
    pub old_step_count: usize,
    pub new_step_count: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub error: Option<String>,
}

enum SyncEntryResolution {
    Unique(String, String),
    Ambiguous(Vec<(String, String, String)>),
    NotFound,
}

fn resolve_sync_entry(
    conn: &Connection,
    resource: &str,
) -> Result<SyncEntryResolution, rusqlite::Error> {
    if let Some((name_part, _)) = resource.split_once('#') {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, f.repo_id, f.path, s.kind \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.name = ?1 ORDER BY f.repo_id, f.path, s.id",
        )?;
        let rows: Vec<(String, String, String, String, String)> = stmt
            .query_map([name_part], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if rows.is_empty() {
            return Ok(SyncEntryResolution::NotFound);
        }
        let files = flow_name_files(conn, name_part)?;
        let mut matched = Vec::new();
        for row in rows {
            let local_ids = flow_same_file_ids(conn, name_part, &row.3)?;
            if coverage_resource(name_part, &row.3, &files, &local_ids, &row.0) == resource {
                matched.push(row);
            }
        }
        return Ok(match matched.len() {
            0 => SyncEntryResolution::NotFound,
            1 => SyncEntryResolution::Unique(matched[0].0.clone(), matched[0].1.clone()),
            _ => SyncEntryResolution::Ambiguous(
                matched
                    .into_iter()
                    .map(|(_, _, repo, path, kind)| (repo, path, kind))
                    .collect(),
            ),
        });
    }
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, f.repo_id, f.path, s.kind \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name = ?1 OR s.qualified_name = ?1 \
         ORDER BY f.repo_id, f.path, s.id",
    )?;
    let rows: Vec<(String, String, String, String, String)> = stmt
        .query_map([resource], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match rows.len() {
        0 => SyncEntryResolution::NotFound,
        1 => SyncEntryResolution::Unique(rows[0].0.clone(), rows[0].1.clone()),
        _ => SyncEntryResolution::Ambiguous(
            rows.into_iter()
                .map(|(_, _, repo, path, kind)| (repo, path, kind))
                .collect(),
        ),
    })
}

/// Re-trace a workflow and replace only its steps and rendered body.
pub fn sync_workflow(
    conn: &Connection,
    bundle: &Bundle,
    ref_: &str,
    max_steps: usize,
) -> Result<Option<WorkflowSyncResult>, ToolError> {
    sync_workflow_opts(conn, bundle, ref_, max_steps, true)
}

/// Compute a workflow sync delta, persisting the rewritten concept only when `write` is true.
pub fn sync_workflow_opts(
    conn: &Connection,
    bundle: &Bundle,
    ref_: &str,
    max_steps: usize,
    write: bool,
) -> Result<Option<WorkflowSyncResult>, ToolError> {
    let Some(concept) = resolve_workflow(bundle, ref_)? else {
        return Ok(None);
    };
    let resource = concept.resource.clone().unwrap_or_default();
    let old_steps = steps_of(&concept);
    let old_names: HashSet<String> = old_steps
        .iter()
        .map(|s| s.name.clone().unwrap_or_default())
        .collect();

    let error_result = |error: String, removed: Vec<String>| WorkflowSyncResult {
        concept_id: normalize_doc_id(bundle, &concept.concept_id),
        title: concept.title.clone().unwrap_or_default(),
        resource: resource.clone(),
        old_step_count: old_steps.len(),
        new_step_count: 0,
        added: Vec::new(),
        removed,
        error: Some(error),
    };

    if resource.is_empty() {
        return Ok(Some(error_result(
            "Workflow has no resource (entry symbol) recorded — nothing to \
             re-trace. Workflow left unchanged."
                .to_string(),
            Vec::new(),
        )));
    }
    let (entry_id, entry_name) = match resolve_sync_entry(conn, &resource)
        .map_err(|e| ToolError(e.to_string()))?
    {
        SyncEntryResolution::Unique(id, name) => (id, name),
        SyncEntryResolution::Ambiguous(defs) => {
            let sample: Vec<String> = defs
                .iter()
                .take(5)
                .map(|(repo, path, kind)| format!("{repo}:{path} ({kind})"))
                .collect();
            return Ok(Some(error_result(
                format!(
                    "Entry symbol '{resource}' is ambiguous ({} definitions: {}). \
                     Record a qualified name or coverage key in `resource`. Workflow left unchanged.",
                    defs.len(),
                    sample.join(", ")
                ),
                sorted_set(&old_names),
            )));
        }
        SyncEntryResolution::NotFound => {
            return Ok(Some(error_result(
                format!(
                    "Entry symbol '{resource}' no longer traces — it may have been \
                     renamed or removed. Workflow left unchanged."
                ),
                sorted_set(&old_names),
            )));
        }
    };
    let facts = gather_flow_facts(conn, &entry_name, Some(&entry_id))
        .map_err(|e| ToolError(e.to_string()))?;
    if !facts.ambiguous_entry.is_empty() {
        return Ok(Some(error_result(
            format!(
                "Entry symbol '{resource}' is ambiguous ({} definitions). Workflow left unchanged.",
                facts.ambiguous_entry.len()
            ),
            sorted_set(&old_names),
        )));
    }
    if facts.total_steps <= 1 {
        return Ok(Some(error_result(
            format!(
                "Entry symbol '{resource}' no longer traces — it may have been \
                 renamed or removed. Workflow left unchanged."
            ),
            sorted_set(&old_names),
        )));
    }
    let new_steps = flow_to_workflow(&facts, max_steps);
    let new_names: HashSet<String> = new_steps
        .iter()
        .map(|s| s.name.clone().unwrap_or_default())
        .collect();
    let added = sorted_diff(&new_names, &old_names);
    let removed = sorted_diff(&old_names, &new_names);

    let redacted: Vec<WorkflowStep> = new_steps
        .iter()
        .map(|s| {
            let mut s = s.clone();
            if let Some(desc) = &s.description
                && !desc.is_empty()
            {
                s.description = Some(strip_private_data(desc));
            }
            s
        })
        .collect();
    let norm_cid = normalize_doc_id(bundle, &concept.concept_id);
    if write {
        let _lock = bundle.lock()?;
        let mut ext = concept.extensions.clone();
        // A link may have been accepted while the flow was traced.
        if let Ok(current) = bundle.read_concept(&concept.concept_id) {
            take_ext(&mut ext, &current, "relates_to");
        }
        set_ext(&mut ext, "steps", flow_steps_yaml(&redacted));
        let title = concept
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(&resource);
        let new_body = strip_private_data(&render_steps_body(title, &redacted));
        let mut updated = Concept {
            type_: concept.type_.clone(),
            title: concept.title.clone(),
            description: concept.description.clone(),
            resource: concept.resource.clone(),
            tags: concept.tags.clone(),
            concept_id: concept.concept_id.clone(),
            body: new_body,
            extensions: ext,
            ..Default::default()
        };
        bundle.write_concept(&mut updated)?;
        if let Err(e) = delete_doc_vectors(conn, &norm_cid)
            && !e.0.contains("no such table")
        {
            return Err(e);
        }
    }
    Ok(Some(WorkflowSyncResult {
        concept_id: norm_cid,
        title: concept.title.clone().unwrap_or_default(),
        resource,
        old_step_count: old_steps.len(),
        new_step_count: redacted.len(),
        added,
        removed,
        error: None,
    }))
}

fn sorted_set(names: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = names.iter().cloned().collect();
    out.sort();
    out
}

fn sorted_diff(from: &HashSet<String>, without: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = from.difference(without).cloned().collect();
    out.sort();
    out
}

/// Steps yaml in flow_to_workflow's dict order (name, symbol, file, description).
fn flow_steps_yaml(steps: &[WorkflowStep]) -> Yaml {
    Yaml::Array(
        steps
            .iter()
            .map(|s| {
                let mut h = Hash::new();
                if let Some(n) = &s.name {
                    h.insert(ys("name"), ys(n));
                }
                if let Some(sym) = &s.symbol {
                    h.insert(ys("symbol"), ys(sym));
                }
                if let Some(f) = &s.file {
                    h.insert(ys("file"), ys(f));
                }
                if let Some(d) = &s.description {
                    h.insert(ys("description"), ys(d));
                }
                Yaml::Hash(h)
            })
            .collect(),
    )
}
