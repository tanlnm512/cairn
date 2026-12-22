//! MCP tool surface for the memory, knowledge and compass tools.

use rusqlite::Connection;

use super::bundle::Bundle;
use super::compass_module::find_compass_concept;
use super::knowledge_docs::{
    add_document, get_document, refuse_out_of_namespace, resolve_doc_concept_id, update_status,
};
use super::memory::fmt_score;
use super::memory_capture::capture_memory;
use super::util::{ToolError, strip_private_data};
use super::workflow::trace_workflow;

/// `record_memory`: capture a learning (type: decision|pattern|mistake|workaround).
#[allow(clippy::too_many_arguments)]
pub fn record_memory(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    body: &str,
    resource: &str,
    confidence: f64,
    stance: Option<&str>,
    supersedes: &str,
) -> Result<String, ToolError> {
    let result = capture_memory(
        conn,
        bundle,
        type_,
        title,
        body,
        if resource.is_empty() {
            None
        } else {
            Some(resource)
        },
        confidence,
        None,
        stance,
        if supersedes.is_empty() {
            None
        } else {
            Some(supersedes)
        },
    )?;
    let mut msg = format!(
        "Recorded {type_} '{title}' -> {} (score={}, tier={})",
        result.path,
        fmt_score(result.score),
        result.tier
    );
    if let Some(superseded) = &result.superseded {
        msg.push_str(&format!(" [superseded {superseded}]"));
    }
    if let Some(dup) = &result.possible_duplicate {
        msg.push_str(&format!(
            " [possible_duplicate {dup}: pass supersedes to replace it]"
        ));
    }
    Ok(msg)
}

/// `knowledge_add`: ingest a business document as knowledge.
#[allow(clippy::too_many_arguments)]
pub fn knowledge_add(
    bundle: &Bundle,
    title: &str,
    body: &str,
    doc_type: &str,
    tags: &str,
    affects_modules: &str,
    affects_repos: &str,
    resource: &str,
    epic_link: &str,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: knowledge_add writes the knowledge store; run it on the writable side"
                .to_string(),
        );
    }
    let _ = std::fs::create_dir_all(&bundle.root);
    let replaced = get_document(
        bundle,
        &resolve_doc_concept_id(bundle, &strip_private_data(title), doc_type, None)?,
    )?
    .is_some();
    let cid = add_document(
        bundle,
        title,
        body,
        doc_type,
        split_csv(tags),
        split_csv(affects_modules),
        split_csv(affects_repos),
        if resource.is_empty() {
            None
        } else {
            Some(resource)
        },
        None,
        if epic_link.is_empty() {
            None
        } else {
            Some(epic_link)
        },
        None,
        None,
        "manual",
    )?;
    let note = if replaced {
        " (replaced an existing document with the same title and doc_type)"
    } else {
        ""
    };
    Ok(format!("Stored knowledge document: {cid}{note}"))
}

/// Split a comma-separated CLI value into stripped non-empty entries.
pub fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// `knowledge_status`: update doc_status (active → superseded → archived).
pub fn knowledge_status(
    bundle: &Bundle,
    doc_id: &str,
    new_status: &str,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: knowledge_status writes the knowledge store; run it on the writable side"
                .to_string(),
        );
    }
    let concept = get_document(bundle, doc_id)?;
    if let Err(e) = refuse_out_of_namespace(bundle, doc_id, concept.as_ref()) {
        return Ok(e.0);
    }
    let ok = update_status(bundle, doc_id, new_status)?;
    if !ok {
        return Ok(format!(
            "Not found, unknown status, or backward transition rejected: '{doc_id}' -> '{new_status}'."
        ));
    }
    Ok(format!("Updated '{doc_id}' status -> {new_status}."))
}

/// `trace_workflow`: trace a workflow's ordered steps by title/slug/concept_id.
pub fn trace_workflow_tool(bundle: &Bundle, ref_: &str) -> Result<String, ToolError> {
    let Some(trace) = trace_workflow(bundle, ref_)? else {
        return Ok(format!(
            "No workflow found matching '{ref_}'. Try search('{ref_}', scope=docs) \
             or list workflows via `cairn knowledge list --type workflow`."
        ));
    };
    let status_note = if trace.doc_status != "active" {
        format!(" [{}]", trace.doc_status)
    } else {
        String::new()
    };
    let mut out = vec![format!(
        "{}{status_note} ({})",
        trace.title, trace.concept_id
    )];
    for (i, step) in trace.steps.iter().enumerate() {
        let n = i + 1;
        let name = step.name.clone().unwrap_or_else(|| format!("Step {n}"));
        out.push(format!("  {n}. {name}"));
        if let Some(desc) = &step.description {
            out.push(format!("     {desc}"));
        }
        if let Some(sym) = &step.symbol {
            out.push(format!("     symbol: {sym}"));
        }
        if let Some(file) = &step.file {
            out.push(format!("     file: {file}"));
        }
    }
    Ok(out.join("\n"))
}

/// `get_compass`: get the compass navigation guide for a module.
pub fn get_compass(bundle: &Bundle, module: &str) -> Result<String, ToolError> {
    match find_compass_concept(bundle, module)? {
        Some(concept) => Ok(format!(
            "# {}\n\n{}",
            concept.title.as_deref().unwrap_or(""),
            concept.body
        )),
        None => Ok(format!(
            "No compass file found for '{module}'. Generate with: cairn compass generate {module}"
        )),
    }
}
