//! Flow facts and flow-to-workflow.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::bundle::Bundle;
use super::knowledge_docs::{add_document, get_document, resolve_doc_concept_id};
use super::util::{ToolError, strip_private_data};
use super::workflow::WorkflowStep;

/// Default step cap for flow-to-workflow conversion (the MCP tool default).
pub const DEFAULT_FLOW_STEP_LIMIT: usize = 20;

/// Graph-grounded facts for one flow trace.
pub struct FlowFacts {
    pub entry: String,
    pub total_steps: usize,
    pub chain_raw: Vec<crate::graph::FlowNode>,
    pub branches: Vec<(String, Vec<String>)>,
    pub leaves: Vec<String>,
    pub ambiguous_entry: Vec<(String, String, String)>,
    pub(super) branch_by_id: HashMap<String, Vec<String>>,
    pub(super) leaf_ids: HashSet<String>,
    pub(super) has_id_annotations: bool,
}

fn flow_node_annotations(
    conn: &Connection,
    chain: &[crate::graph::FlowNode],
) -> (HashMap<String, Vec<String>>, HashSet<String>) {
    let real_ids: Vec<&str> = chain
        .iter()
        .map(|n| n.id.as_str())
        .filter(|id| !id.is_empty() && !id.starts_with("name:"))
        .collect();
    let mut outgoing_by_id: HashMap<String, (HashSet<String>, Vec<String>)> = HashMap::new();
    for chunk in real_ids.chunks(900) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT e.source_id, e.target_id, COALESCE(t.name, e.target_name) AS callee_name \
             FROM edges e \
             JOIN symbols s ON e.source_id = s.id \
             JOIN files f ON s.file_id = f.id \
             LEFT JOIN symbols t ON e.target_id = t.id \
             WHERE e.source_id IN ({ph}) \
               AND e.target_id IS NOT NULL \
               AND e.kind IN ('calls', 'call', 'extends', 'implements') \
             ORDER BY f.repo_id, f.path, e.line, COALESCE(t.name, e.target_name)"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            break;
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        }) else {
            break;
        };
        for (src_id, tgt_id, callee_name) in rows.flatten() {
            let Some(name) = callee_name.filter(|s| !s.is_empty()) else {
                continue;
            };
            let entry = outgoing_by_id.entry(src_id).or_default();
            if entry.1.len() < crate::graph::CALLEES_LIMIT && entry.0.insert(tgt_id) {
                entry.1.push(name);
            }
        }
    }
    let mut branch_by_id: HashMap<String, Vec<String>> = HashMap::new();
    let mut leaf_ids: HashSet<String> = HashSet::new();
    for node in chain {
        if node.id.is_empty() || node.id.starts_with("name:") {
            continue;
        }
        match outgoing_by_id.get(&node.id) {
            Some((_, callees)) if callees.len() > 1 => {
                branch_by_id.insert(node.id.clone(), callees.clone());
            }
            Some((_, callees)) if !callees.is_empty() => {}
            _ => {
                if node.depth > 0 {
                    leaf_ids.insert(node.id.clone());
                }
            }
        }
    }
    (branch_by_id, leaf_ids)
}

fn repo_roots(conn: &Connection) -> Result<HashMap<String, String>, rusqlite::Error> {
    let mut stmt = conn.prepare("SELECT id, path FROM repos")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.collect()
}

fn rel_path(path: &str, repo: &str, roots: &HashMap<String, String>) -> String {
    if let Some(root) = roots.get(repo)
        && let Some(stripped) = path.strip_prefix(&format!("{root}/"))
    {
        return stripped.to_string();
    }
    path.to_string()
}

pub fn gather_flow_facts(
    conn: &Connection,
    entry: &str,
    entry_id: Option<&str>,
) -> Result<FlowFacts, rusqlite::Error> {
    let flow = crate::graph::trace_flow_opts(conn, entry, 8, entry_id);
    let roots = repo_roots(conn)?;
    let (branch_by_id, leaf_ids) = flow_node_annotations(conn, &flow.chain);
    Ok(FlowFacts {
        entry: entry.to_string(),
        total_steps: flow.total,
        chain_raw: flow
            .chain
            .iter()
            .map(|node| {
                let mut node = node.clone();
                node.file = rel_path(&node.file, &node.repo, &roots);
                node
            })
            .collect(),
        branches: flow.branches,
        leaves: flow.leaves,
        ambiguous_entry: flow.ambiguous_entry,
        branch_by_id,
        leaf_ids,
        has_id_annotations: true,
    })
}

pub(super) fn flow_name_files(
    conn: &Connection,
    name: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT f.path FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name = ?",
    )?;
    let rows = stmt.query_map([name], |r| r.get::<_, String>(0))?;
    rows.collect()
}

pub(super) fn flow_same_file_ids(
    conn: &Connection,
    name: &str,
    file: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT s.id FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name = ? AND f.path = ?",
    )?;
    let rows = stmt.query_map(rusqlite::params![name, file], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// The `name#suffix` a workflow stores for an entry whose name is not unique.
pub(super) fn coverage_resource(
    name: &str,
    file: &str,
    files: &[String],
    local_ids: &[String],
    symbol_id: &str,
) -> String {
    if files.len() <= 1 && local_ids.len() <= 1 {
        return name.to_string();
    }
    let base = file.rsplit('/').next().unwrap_or("?");
    let mut bcounts: HashMap<&str, i64> = HashMap::new();
    for f in files {
        let b = f.rsplit('/').next().unwrap_or("?");
        *bcounts.entry(b).or_insert(0) += 1;
    }
    let suffix = if bcounts.get(base).copied().unwrap_or(0) > 1 {
        let parts: Vec<&str> = file.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            parts[parts.len() - 2..].join("/")
        } else {
            base.to_string()
        }
    } else {
        base.to_string()
    };
    let mut suffix = suffix;
    if local_ids.len() > 1 && !symbol_id.is_empty() {
        suffix = format!("{suffix}-{symbol_id}");
    }
    format!("{name}#{suffix}")
}

/// Convert flow facts into bounded annotated workflow steps.
pub fn flow_to_workflow(facts: &FlowFacts, max_steps: usize) -> Vec<WorkflowStep> {
    if max_steps == 0 {
        return Vec::new();
    }
    let branches: HashMap<&str, &Vec<String>> = facts
        .branches
        .iter()
        .map(|(s, c)| (s.as_str(), c))
        .collect();
    let entry = &facts.entry;
    let mut steps: Vec<WorkflowStep> = Vec::new();
    for node in &facts.chain_raw {
        if steps.len() >= max_steps {
            break;
        }
        let sym = &node.symbol;
        let use_id =
            facts.has_id_annotations && !node.id.is_empty() && !node.id.starts_with("name:");
        let mut desc_parts: Vec<String> = Vec::new();
        if *sym == *entry && node.depth == 0 {
            desc_parts.push("Entry point".to_string());
        }
        if !node.kind.is_empty() {
            desc_parts.push(node.kind.clone());
        }
        if let Some(parent) = &node.parent {
            desc_parts.push(format!("called by `{parent}`"));
        }
        let node_callees = if use_id {
            facts.branch_by_id.get(&node.id)
        } else {
            branches.get(sym.as_str()).copied()
        };
        if let Some(callees) = node_callees {
            let mut callee_str = callees
                .iter()
                .take(4)
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ");
            if callees.len() > 4 {
                callee_str += &format!(", +{} more", callees.len() - 4);
            }
            desc_parts.push(format!("branches to {callee_str}"));
        }
        let is_leaf = if use_id {
            facts.leaf_ids.contains(&node.id)
        } else {
            facts.leaves.iter().any(|l| l == sym)
        };
        if is_leaf {
            desc_parts.push("terminal — side effect".to_string());
        }
        steps.push(WorkflowStep {
            name: Some(sym.clone()),
            description: Some(desc_parts.join("; ")),
            symbol: Some(sym.clone()),
            file: Some(node.file.clone()),
        });
    }
    if facts.chain_raw.len() > max_steps {
        let omitted = facts.chain_raw.len() - max_steps;
        steps.push(WorkflowStep {
            name: Some(format!("(trace truncated — {omitted} more steps omitted)")),
            description: Some("Raise --max-steps to include deeper calls.".to_string()),
            symbol: None,
            file: None,
        });
    }
    steps
}

/// `generate_flow`: write the flow from `entry` as a workflow document.
pub fn generate_flow_tool(
    bundle: &Bundle,
    conn: &Connection,
    entry: &str,
    max_steps: usize,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: flow generation writes the knowledge store; \
             run it on the writable side"
                .to_string(),
        );
    }
    let facts = gather_flow_facts(conn, entry, None).map_err(|e| ToolError(e.to_string()))?;
    if facts.total_steps <= 1 {
        return Ok(format!(
            "No outgoing calls traced from '{entry}' — nothing to document."
        ));
    }

    let steps = flow_to_workflow(&facts, max_steps);
    if steps.is_empty() {
        return Err(ToolError("add_workflow requires at least one step".into()));
    }
    let title = format!("Flow: {entry}");
    let mut body_lines = vec![format!("# {title}\n")];
    for (i, step) in steps.iter().enumerate() {
        let name = step
            .name
            .clone()
            .unwrap_or_else(|| format!("Step {}", i + 1));
        body_lines.push(format!("{}. **{name}**", i + 1));
        if let Some(desc) = &step.description
            && !desc.is_empty()
        {
            body_lines.push(format!("   {desc}"));
        }
        if let Some(symbol) = &step.symbol {
            body_lines.push(format!("   - symbol: `{symbol}`"));
        }
        if let Some(file) = &step.file
            && !file.is_empty()
        {
            body_lines.push(format!("   - file: `{file}`"));
        }
    }
    let replaced = get_document(
        bundle,
        &resolve_doc_concept_id(bundle, &strip_private_data(&title), "workflow", None)?,
    )?
    .is_some();
    let last_segment = entry.rsplit('.').next().unwrap_or(entry).to_string();
    let cid = add_document(
        bundle,
        &title,
        &format!("{}\n", body_lines.join("\n")),
        "workflow",
        vec!["flow".to_string(), last_segment],
        Vec::new(),
        Vec::new(),
        Some(entry),
        None,
        None,
        Some(steps),
        None,
        "",
    )?;
    let note = if replaced {
        " (replaced an existing workflow with the same title)"
    } else {
        ""
    };
    Ok(format!("Workflow: {cid} ({max_steps} steps max){note}"))
}
