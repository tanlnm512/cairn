//! Flow compass: flow facts, template body, coverage key and flow-to-workflow.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use super::bundle::Bundle;
use super::concept::Concept;
use super::critic::{critic_concept, critic_verdict_block};
use super::knowledge_docs::add_document;
use super::util::{ToolError, iso_utc_now, ys};
use super::workflow::{WorkflowStep, add_workflow};

/// Default step cap for flow-to-workflow conversion (the MCP tool default).
pub const DEFAULT_FLOW_STEP_LIMIT: usize = 20;

const MAX_FLOW_CHAIN_LINES: usize = 20;

/// Graph-grounded facts for one flow trace.
#[derive(Default)]
pub struct FlowFacts {
    pub entry: String,
    pub total_steps: usize,
    pub truncated: bool,
    pub chain_lines: Vec<String>,
    pub chain_raw: Vec<crate::graph::FlowNode>,
    pub branches: Vec<(String, Vec<String>)>,
    pub leaves: Vec<String>,
    pub modules: Vec<String>,
    pub cycles: Vec<(String, i64)>,
    pub ambiguous_entry: Vec<(String, String, String)>,
    /// The collision-safe coverage key (`name#suffix`), empty when unresolvable.
    pub coverage_key: String,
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
    let mut chain_lines = Vec::new();
    for node in &flow.chain {
        let indent = "  ".repeat(node.depth.max(0) as usize);
        let fname = if node.file.is_empty() {
            "?".to_string()
        } else {
            node.file
                .rsplit('/')
                .next()
                .unwrap_or(&node.file)
                .to_string()
        };
        chain_lines.push(format!(
            "{indent}- `{}` ({}, {}:{})",
            node.symbol, node.kind, fname, node.repo
        ));
    }
    let facts = FlowFacts {
        entry: entry.to_string(),
        total_steps: flow.total,
        truncated: flow.truncated,
        chain_lines,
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
        modules: flow.modules,
        cycles: flow.cycles,
        ambiguous_entry: flow.ambiguous_entry,
        coverage_key: String::new(),
        branch_by_id,
        leaf_ids,
        has_id_annotations: true,
    };
    let coverage_key = flow_coverage_key(conn, entry, entry_id, &facts)?;
    Ok(FlowFacts {
        coverage_key,
        ..facts
    })
}

/// Deterministic 5-section body for a flow compass.
pub(super) fn flow_template_body(facts: &FlowFacts) -> String {
    let mut lines: Vec<String> = vec![
        "# What Does This Flow Do?".to_string(),
        format!("- Entry point: `{}`", facts.entry),
        format!(
            "- Traces {} call step(s) across {} module(s).",
            facts.total_steps,
            facts.modules.len()
        ),
    ];
    if facts.truncated {
        lines.push(
            "- (trace truncated at the node or per-node callee limit; some branches omitted)"
                .to_string(),
        );
    }
    lines.push(String::new());

    lines.push("# Call Sequence".to_string());
    if facts.chain_lines.is_empty() {
        lines.push("- (no outgoing calls traced from the entry point)".to_string());
    } else {
        lines.extend(facts.chain_lines.iter().take(MAX_FLOW_CHAIN_LINES).cloned());
        if facts.chain_lines.len() > MAX_FLOW_CHAIN_LINES {
            let omitted = facts.chain_lines.len() - MAX_FLOW_CHAIN_LINES;
            lines.push(format!("- ... (+{omitted} more steps omitted)"));
        }
    }
    lines.push(String::new());

    lines.push("# Failure-Prone Steps".to_string());
    if !facts.branches.is_empty() {
        for (symbol, callees) in facts.branches.iter().take(5) {
            let shown: Vec<String> = callees.iter().take(4).map(|c| format!("`{c}`")).collect();
            lines.push(format!(
                "- `{symbol}` branches to {} -- a change here ripples to \
                 multiple downstream paths.",
                shown.join(", ")
            ));
        }
    }
    if !facts.leaves.is_empty() {
        let sample: Vec<String> = facts
            .leaves
            .iter()
            .take(5)
            .map(|l| format!("`{l}`"))
            .collect();
        lines.push(format!(
            "- Terminal calls (no outgoing structural edges): {}.",
            sample.join(", ")
        ));
    }
    if facts.branches.is_empty() && facts.leaves.is_empty() {
        lines.push("- (no branch points or terminal calls detected)".to_string());
    }
    lines.push(String::new());

    lines.push("# Modules Spanned".to_string());
    let mut seen_files: Vec<String> = Vec::new();
    for node in &facts.chain_raw {
        if !node.file.is_empty() && !seen_files.contains(&node.file) {
            seen_files.push(node.file.clone());
        }
    }
    if !seen_files.is_empty() {
        seen_files.sort();
        for f in seen_files.iter().take(8) {
            let fname = f.rsplit('/').next().unwrap_or(f);
            lines.push(format!("- `{fname}` (`{f}`)"));
        }
    } else if !facts.modules.is_empty() {
        for module in facts.modules.iter().take(6) {
            lines.push(module.clone());
        }
    } else {
        lines.push("- (single module)".to_string());
    }
    lines.push(String::new());

    lines.push("# Tribal Knowledge".to_string());
    if !facts.cycles.is_empty() {
        let cyc: Vec<String> = facts
            .cycles
            .iter()
            .take(3)
            .map(|(s, _)| format!("`{s}`"))
            .collect();
        lines.push(format!(
            "- Recursive/cyclic calls detected at: {}.",
            cyc.join(", ")
        ));
    }
    lines.push("- (populated from code comments and TODOs when an LLM is available)".to_string());
    lines.join("\n") + "\n"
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

/// The collision-safe coverage key shared by detection and generation.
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

pub fn flow_coverage_key(
    conn: &Connection,
    entry: &str,
    entry_id: Option<&str>,
    facts: &FlowFacts,
) -> Result<String, rusqlite::Error> {
    let row = match entry_id {
        Some(id) => crate::graph::find_definition_by_id(conn, id),
        None => crate::graph::find_definition(conn, entry, 1)?
            .into_iter()
            .next(),
    };
    // The key follows the resolved symbol: its bare name, file, and id.
    let (name, entry_file, symbol_id) = match &row {
        Some(r) => (r.name.as_str(), r.file_path.clone(), r.id.as_str()),
        None => (
            entry,
            facts
                .chain_raw
                .first()
                .map(|n| n.file.clone())
                .unwrap_or_default(),
            "",
        ),
    };
    let files = flow_name_files(conn, name)?;
    let local_ids = flow_same_file_ids(conn, name, &entry_file)?;
    Ok(coverage_resource(
        name,
        &entry_file,
        &files,
        &local_ids,
        symbol_id,
    ))
}

/// The flow compass concept for an entry symbol (caller runs the critic).
pub fn generate_flow_compass(
    conn: &Connection,
    entry: &str,
    entry_id: Option<&str>,
    facts: &FlowFacts,
    resource: Option<&str>,
    title: Option<&str>,
) -> Result<Concept, rusqlite::Error> {
    let body = flow_template_body(facts);
    let key = match resource {
        Some(r) => r.to_string(),
        None => flow_coverage_key(conn, entry, entry_id, facts)?,
    };
    let safe_id = key.replace(['/', '.', '#'], "-");
    let last_segment = entry.rsplit('.').next().unwrap_or(entry).to_string();
    Ok(Concept {
        type_: "Compass".to_string(),
        title: Some(title.map_or_else(|| format!("Flow: {entry}"), str::to_string)),
        description: Some(format!("Execution flow traced from `{entry}`")),
        resource: Some(key),
        tags: vec!["flow".to_string(), last_segment],
        timestamp: Some(iso_utc_now()),
        concept_id: format!("compass/flow-{safe_id}"),
        body,
        ..Default::default()
    })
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

/// `generate_flow`: critic-gated flow compass (and optionally a workflow).
pub fn generate_flow_tool(
    bundle: &Bundle,
    conn: &Connection,
    entry: &str,
    as_workflow: bool,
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

    let mut results: Vec<String> = Vec::new();
    if as_workflow {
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
        results.push(format!("Workflow: {cid} ({max_steps} steps max)"));
    }

    let concept = generate_flow_compass(conn, entry, None, &facts, None, None)
        .map_err(|e| ToolError(e.to_string()))?;
    let result = critic_concept(&concept, conn)?;
    if !result.passed {
        results.push(format!(
            "Compass REJECTED by critic (quality={:.2}, {} errors, {} warnings). \
             Workflow (if any) was still written.",
            result.quality_score,
            result.errors.len(),
            result.warnings.len()
        ));
        for e in result.errors.iter().take(8) {
            results.push(format!("  ERROR: {e}"));
        }
        for w in result.warnings.iter().take(4) {
            results.push(format!("  warn: {w}"));
        }
        if result
            .errors
            .iter()
            .any(|e| e.starts_with("Hallucinated/unresolved file path"))
        {
            results.push(
                "The body cited backtick references not found in the graph — \
                 rebuild (cairn build) or fix the references before promoting."
                    .to_string(),
            );
        }
        results.push(critic_verdict_block(&result));
        return Ok(results.join("\n"));
    }

    let mut concept = concept;
    bundle.write_concept(&mut concept)?;
    results.push(format!(
        "Compass: {} (quality={:.2})",
        concept.concept_id, result.quality_score
    ));
    results.push(critic_verdict_block(&result));
    Ok(results.join("\n"))
}

/// The flow facts as a queue-task facts hash.
pub fn flow_facts_yaml(facts: &FlowFacts) -> Hash {
    let mut h = Hash::new();
    h.insert(ys("entry"), ys(&facts.entry));
    h.insert(ys("mode"), ys("flow"));
    h.insert(ys("total_steps"), Yaml::Integer(facts.total_steps as i64));
    h.insert(ys("truncated"), Yaml::Boolean(facts.truncated));
    h.insert(
        ys("chain"),
        Yaml::Array(facts.chain_lines.iter().map(ys).collect()),
    );
    h.insert(
        ys("chain_raw"),
        Yaml::Array(
            facts
                .chain_raw
                .iter()
                .map(|n| {
                    let mut node = Hash::new();
                    node.insert(ys("symbol"), ys(&n.symbol));
                    node.insert(ys("kind"), ys(&n.kind));
                    node.insert(ys("file"), ys(&n.file));
                    node.insert(ys("repo"), ys(&n.repo));
                    node.insert(ys("depth"), Yaml::Integer(n.depth));
                    node.insert(
                        ys("parent"),
                        match &n.parent {
                            Some(p) => ys(p),
                            None => Yaml::Null,
                        },
                    );
                    Yaml::Hash(node)
                })
                .collect(),
        ),
    );
    h.insert(
        ys("branches"),
        Yaml::Array(
            facts
                .branches
                .iter()
                .map(|(symbol, callees)| {
                    let mut b = Hash::new();
                    b.insert(ys("symbol"), ys(symbol));
                    b.insert(ys("callees"), Yaml::Array(callees.iter().map(ys).collect()));
                    Yaml::Hash(b)
                })
                .collect(),
        ),
    );
    h.insert(
        ys("leaves"),
        Yaml::Array(facts.leaves.iter().map(ys).collect()),
    );
    h.insert(
        ys("modules"),
        Yaml::Array(facts.modules.iter().map(ys).collect()),
    );
    h.insert(
        ys("cycles"),
        Yaml::Array(
            facts
                .cycles
                .iter()
                .map(|(symbol, depth)| {
                    let mut c = Hash::new();
                    c.insert(ys("symbol"), ys(symbol));
                    c.insert(ys("depth"), Yaml::Integer(*depth));
                    Yaml::Hash(c)
                })
                .collect(),
        ),
    );
    h
}

/// One traced step as an editable Knowledge-workflow (writes the concept).
pub fn generate_flow_workflow(
    bundle: &Bundle,
    entry: &str,
    facts: &FlowFacts,
    max_steps: usize,
) -> Result<String, ToolError> {
    let steps = flow_to_workflow(facts, max_steps);
    let title = format!("Flow: {entry}");
    let last_segment = entry.rsplit('.').next().unwrap_or(entry).to_string();
    // Key by the collision-safe coverage key when the trace resolved one.
    let resource = if facts.coverage_key.is_empty() {
        entry
    } else {
        facts.coverage_key.as_str()
    };
    add_workflow(
        bundle,
        &title,
        steps,
        vec!["flow".to_string(), last_segment],
        Vec::new(),
        Vec::new(),
        Some(resource),
    )
}
