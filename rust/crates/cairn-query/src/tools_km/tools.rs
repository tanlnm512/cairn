//! MCP tool surface for the memory, knowledge and compass tools.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;

use super::bundle::Bundle;
use super::compass_module::{find_compass_concept, is_promoted_memory};
use super::concept::{Concept, scalar_repr, str_of};
use super::critic::{critic_concept, critic_verdict_block};
use super::knowledge_docs::{
    add_document, get_document, refuse_out_of_namespace, resolve_doc_concept_id, update_status,
};
use super::knowledge_search::search_knowledge_docs;
use super::memory::{fmt_score, in_memory_namespace, validate_agent_id};
use super::memory_capture::capture_memory;
use super::memory_search::{parse_instant, search_memory, unembedded_memory_hint, valid_at};
use super::refs::{extract_file_refs, extract_symbol_refs};
use super::router::{
    classify_intent, extract_symbol_token, get_compass_titles, layer_nonempty, query_graph,
    route_knowledge_titles, route_memory_titles, search_wiki,
};
use super::scoring::graph_verification;
use super::util::{ToolError, instant_key, strip_private_data, ys};
use super::workflow::trace_workflow;

fn search_knowledge_data(
    bundle: &Bundle,
    query: &str,
    type_filter: &str,
    limit: usize,
) -> Result<Vec<Concept>, ToolError> {
    let mut results = bundle.search(query, None)?;
    if !type_filter.is_empty() {
        results.retain(|c| c.type_.starts_with(type_filter));
    }
    results.truncate(limit);
    Ok(results)
}

// --- tool functions (the MCP surface) ------------------------------------------------

fn clamp(value: i64, lo: i64, hi: i64) -> i64 {
    i64::max(lo, i64::min(value, hi))
}

/// `recall_memory`: search past decisions/patterns/mistakes/workarounds with
/// live refs-verified fractions.
#[allow(clippy::too_many_arguments)]
pub fn recall_memory(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    tier: &str,
    include_superseded: bool,
    as_of: Option<&str>,
    agent: Option<&str>,
    session_id: Option<&str>,
) -> Result<String, ToolError> {
    if let Some(agent) = agent {
        validate_agent_id(agent)?;
    }
    let tier = if tier.is_empty() { None } else { Some(tier) };
    let mut results = search_memory(
        conn,
        bundle,
        query,
        tier,
        session_id,
        include_superseded,
        as_of,
    )?;

    let mut shared_by_id: HashMap<String, String> = HashMap::new();
    if let Some(agent) = agent {
        let (extra, attribution) = shared_recall_entries(
            conn,
            bundle,
            agent,
            query,
            tier,
            include_superseded,
            as_of,
            &results.iter().map(|c| c.concept_id.clone()).collect(),
        )?;
        shared_by_id = attribution;
        results.extend(extra);
    }

    if results.is_empty() {
        return Ok(format!(
            "No memories matching '{query}'. Nothing was recorded under those \
             tokens. Try broader/fewer keywords, a symbol name instead of prose, \
             or `cairn memory digest` (via the CLI, no query) to see top tribal \
             memories for orientation. If you expected a memory here, it may not \
             have been captured -- see the Memory Capture Workflow in the skill."
        ));
    }
    let mut out = vec![format!("{} memories matching '{query}':", results.len())];
    for c in &results {
        let score = match c.ext("memory_score") {
            Some(Yaml::Real(s)) => s.clone(),
            Some(Yaml::Integer(i)) => i.to_string(),
            _ => "?".to_string(),
        };
        let t = c.ext_str("memory_tier").unwrap_or("?");
        let prov = c.ext_str("provenance").unwrap_or("");
        let prov_tag = if prov.is_empty() {
            String::new()
        } else {
            format!(", {prov}")
        };
        let superseded = !c.ext_bool("memory_is_latest").unwrap_or(true);
        let n_refs = extract_file_refs(&c.body).len() + extract_symbol_refs(&c.body).len();
        let refs_verified = graph_verification(c, conn)
            .map(fmt_score)
            .unwrap_or_else(|_| "?".to_string());
        let refs_display = if n_refs == 0 {
            "n/a (0 refs)".to_string()
        } else {
            refs_verified.clone()
        };
        let is_stale = n_refs > 0
            && refs_verified
                .parse::<f64>()
                .map(|v| v < 1.0)
                .unwrap_or(false);
        let tag = if superseded { " [SUPERSEDED]" } else { "" };
        let stale_tag = if is_stale { " [STALE]" } else { "" };
        let stance = c.ext_str("memory_stance").unwrap_or("");
        let stance_tag = if stance.is_empty() {
            String::new()
        } else {
            format!(", stance={stance}")
        };
        out.push(format!(
            "  [{t} {score}, refs-verified={refs_display}{prov_tag}{stance_tag}] {}{tag}{stale_tag}",
            c.title.as_deref().unwrap_or("?")
        ));
        if is_stale {
            out.push(
                "    ^ a cited file/symbol no longer exists in the graph -- verify before relying on this memory"
                    .to_string(),
            );
        }
        let peer = c.ext_str("memory_stance_peer").unwrap_or("");
        if stance == "contested" && !peer.is_empty() {
            out.push(format!(
                "    ^ contradicted by {peer} -- verify before relying on this memory"
            ));
        }
        if let Some(desc) = c.description.as_deref().filter(|d| !d.is_empty()) {
            out.push(format!("    {desc}"));
        }
        if let Some(attribution) = shared_by_id.get(&c.concept_id) {
            out.push(format!("    {attribution}"));
        }
    }
    let hint = unembedded_memory_hint(conn, bundle)?;
    if !hint.is_empty() {
        out.push(hint);
    }
    Ok(out.join("\n"))
}

#[allow(clippy::too_many_arguments)]
pub fn shared_recall_entries(
    conn: &Connection,
    bundle: &Bundle,
    agent_id: &str,
    query: &str,
    tier: Option<&str>,
    include_superseded: bool,
    as_of: Option<&str>,
    result_ids: &HashSet<String>,
) -> Result<(Vec<Concept>, HashMap<String, String>), ToolError> {
    let tokens: HashSet<String> = query
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect();
    if tokens.is_empty() {
        return Ok((Vec::new(), HashMap::new()));
    }
    let instant = match as_of {
        Some(a) => parse_instant(a)
            .ok_or_else(|| ToolError(format!("as_of must be an ISO-8601 date, got {a:?}")))?,
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let query_key = instant_key(instant);
    let rows: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, symbol, memory_id FROM agent_symbols \
                 WHERE kind = 'share' AND agent_id <> ? ORDER BY ts",
            )
            .map_err(|e| ToolError(e.to_string()))?;
        stmt.query_map(rusqlite::params![agent_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| ToolError(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ToolError(e.to_string()))?
    };
    let found_ids: HashMap<String, String> = result_ids
        .iter()
        .map(|cid| {
            (
                cid.rsplit('/').next().unwrap_or(cid).to_string(),
                cid.clone(),
            )
        })
        .collect();
    let mut attribution: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut pairs_by_memory: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (row_agent, symbol, memory_id) in rows {
        let Some(memory_id) = memory_id else { continue };
        if !tokens.contains(&symbol.to_lowercase()) {
            continue;
        }
        let key = memory_id
            .rsplit('/')
            .next()
            .unwrap_or(&memory_id)
            .to_string();
        let pair = (row_agent, symbol);
        if let Some(in_results) = found_ids.get(&key) {
            let pairs = attribution.entry(in_results.clone()).or_default();
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
            continue;
        }
        match pairs_by_memory.iter_mut().find(|(k, _)| *k == key) {
            Some((_, pairs)) => {
                if !pairs.contains(&pair) {
                    pairs.push(pair);
                }
            }
            None => pairs_by_memory.push((memory_id.clone(), vec![pair])),
        }
    }
    let mut out = Vec::new();
    for (memory_id, pairs) in &pairs_by_memory {
        let Ok(c) = bundle.read_concept(memory_id) else {
            continue; // orphaned by a since-deleted memory
        };
        if !in_memory_namespace(bundle, &c) {
            continue; // a share row never makes a non-memory concept recallable
        }
        if tier.is_some_and(|t| !c.ext_str("memory_tier").unwrap_or("").starts_with(t)) {
            continue;
        }
        if !include_superseded && !c.ext_bool("memory_is_latest").unwrap_or(true) {
            continue;
        }
        if !valid_at(&c, &query_key) {
            continue;
        }
        attribution.insert(c.concept_id.clone(), pairs.clone());
        out.push(c);
    }
    let mut attribution_fmt: HashMap<String, String> = HashMap::new();
    for (cid, pairs) in attribution {
        let mut by_agent: HashMap<String, Vec<String>> = HashMap::new();
        for (agent, symbol) in pairs {
            by_agent.entry(agent).or_default().push(symbol);
        }
        let parts: Vec<String> = by_agent
            .into_iter()
            .map(|(a, syms)| format!("{a} on '{}'", syms.join(", ")))
            .collect();
        attribution_fmt.insert(cid, format!("shared by {}", parts.join("; ")));
    }
    Ok((out, attribution_fmt))
}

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

/// `knowledge_search`: search business knowledge docs by meaning.
pub fn knowledge_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: i64,
) -> Result<String, ToolError> {
    let limit = clamp(limit, 1, 1000) as usize;
    let results = search_knowledge_docs(conn, bundle, query, limit)?;
    if results.is_empty() {
        return Ok(format!(
            "No knowledge documents matching '{query}'. The PO ingestion path \
             (knowledge_add) may not have indexed docs for this topic, or the \
             corpus isn't embedded yet (run `cairn knowledge embed`). Try broader \
             terms, or search_knowledge(query, ...) for the knowledge layer vs \
             this business-docs layer."
        ));
    }
    let mut out = vec![format!(
        "=== knowledge_search: \"{query}\" ({} doc(s)) ===",
        results.len()
    )];
    for r in &results {
        let score = if r.score < 1.0 {
            format!(" {:.2}", r.score)
        } else {
            String::new()
        };
        out.push(format!(
            "  [{}{}] {}  ({})",
            r.provenance, score, r.title, r.doc_type
        ));
        if !r.affects_repos.is_empty() {
            out.push(format!("    affects_repos: {}", r.affects_repos.join(", ")));
        }
        for (repo, deps) in &r.graph_deps {
            let Some(Yaml::Array(dependencies)) = (match deps {
                Yaml::Hash(h) => h.get(&ys("dependencies")),
                _ => None,
            }) else {
                continue;
            };
            let dep_repos: Vec<String> = dependencies
                .iter()
                .filter_map(|d| match d {
                    Yaml::Hash(dh) => str_of(dh.get(&ys("repo"))).filter(|s| !s.is_empty()),
                    _ => None,
                })
                .collect();
            if !dep_repos.is_empty() {
                out.push(format!("    {repo} → depends on: {}", dep_repos.join(", ")));
            }
        }
    }
    Ok(out.join("\n"))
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
            "No workflow found matching '{ref_}'. Try knowledge_search('{ref_}') \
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

/// `search_knowledge`: search the knowledge base (wiki, compass, patterns, memory).
pub fn search_knowledge(
    bundle: &Bundle,
    query: &str,
    type_filter: &str,
    limit: i64,
    full_body: bool,
) -> Result<String, ToolError> {
    let limit = if limit < 0 { 0 } else { limit as usize };
    let results = search_knowledge_data(bundle, query, type_filter, limit)?;
    if results.is_empty() {
        let label = if type_filter.is_empty() {
            String::new()
        } else {
            format!(" {type_filter}")
        };
        return Ok(format!("No{label} results matching '{query}'."));
    }
    if full_body {
        let blocks: Vec<String> = results
            .iter()
            .map(|c| format!("# {}\n{}", c.title.as_deref().unwrap_or(""), c.body))
            .collect();
        return Ok(blocks.join("\n\n---\n\n"));
    }
    let mut out = vec![format!("{} results matching '{query}':", results.len())];
    for c in &results {
        out.push(format!(
            "  {} ({})",
            c.title.as_deref().unwrap_or(""),
            c.concept_id
        ));
        if let Some(desc) = c.description.as_deref().filter(|d| !d.is_empty()) {
            out.push(format!("    {desc}"));
        }
    }
    Ok(out.join("\n"))
}

/// One routed query across the layers.
pub struct RouteOutcome {
    pub intent: &'static str,
    pub layer: &'static str,
    pub layers_queried: Vec<String>,
    pub results: Vec<(String, Yaml)>,
    pub degraded: bool,
    pub empty: bool,
}

/// Classify a natural-language query and run the targeted layers, degrading
/// across the derived and asserted tiers when the target produced nothing.
pub fn route_query(conn: &Connection, bundle: &Bundle, query: &str) -> RouteOutcome {
    let (intent, layer) = classify_intent(query);
    let token = extract_symbol_token(query);
    let mut results: Vec<(String, Yaml)> = Vec::new();
    if layer == "L1" || layer == "ALL" {
        results.push(("graph".into(), query_graph(conn, query, &token)));
    }
    if layer == "L2" || layer == "ALL" {
        results.push((
            "wiki".into(),
            Yaml::Array(search_wiki(bundle, query).into_iter().map(ys).collect()),
        ));
    }
    if layer == "L3" || layer == "ALL" {
        results.push((
            "compass".into(),
            Yaml::Array(
                get_compass_titles(&token, query, bundle)
                    .into_iter()
                    .map(ys)
                    .collect(),
            ),
        ));
    }
    if layer == "L4" || layer == "ALL" {
        results.push((
            "memory".into(),
            Yaml::Array(
                route_memory_titles(conn, bundle, query)
                    .into_iter()
                    .map(ys)
                    .collect(),
            ),
        ));
    }
    if layer == "L5" || layer == "ALL" {
        results.push((
            "knowledge".into(),
            Yaml::Array(
                route_knowledge_titles(bundle, query)
                    .into_iter()
                    .map(ys)
                    .collect(),
            ),
        ));
    }

    let mut layers_queried: Vec<String> = results.iter().map(|(k, _)| k.clone()).collect();
    let mut degraded = false;
    if !results.iter().any(|(_, v)| layer_nonempty(v)) {
        let mut fb: Vec<(String, Yaml)> = Vec::new();
        let graph = query_graph(conn, query, &token);
        if layer_nonempty(&graph) {
            fb.push(("graph".into(), graph));
        }
        let memory = Yaml::Array(
            route_memory_titles(conn, bundle, query)
                .into_iter()
                .map(ys)
                .collect(),
        );
        if layer_nonempty(&memory) {
            fb.push(("memory".into(), memory));
        }
        let knowledge = Yaml::Array(
            route_knowledge_titles(bundle, query)
                .into_iter()
                .map(ys)
                .collect(),
        );
        if layer_nonempty(&knowledge) {
            fb.push(("knowledge".into(), knowledge));
        }
        layers_queried = fb.iter().map(|(k, _)| k.clone()).collect();
        results = fb;
        degraded = true;
    }
    let empty = !results.iter().any(|(_, v)| layer_nonempty(v));
    RouteOutcome {
        intent,
        layer,
        layers_queried,
        results,
        degraded,
        empty,
    }
}

/// `ask_compass`: route a natural-language query across graph/wiki/compass/memory.
pub fn ask_compass(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    file_path: &str,
) -> Result<String, ToolError> {
    if !file_path.is_empty() && query.is_empty() {
        return ask_compass_file_context(conn, bundle, file_path);
    }
    let outcome = route_query(conn, bundle, query);
    let queried = if outcome.layers_queried.is_empty() {
        String::new()
    } else {
        format!("; queried: {}", outcome.layers_queried.join(", "))
    };
    let mut out = vec![format!(
        "Intent: {} (routed to {}{})",
        outcome.intent, outcome.layer, queried
    )];
    if outcome.degraded {
        out.push("(Showing fallback results — targeted layer had no coverage.)".to_string());
    }
    if outcome.empty {
        out.push(
            "(No results from any layer — coverage for this query is thin. Don't conclude 'no info \
             exists'; drill down with the specific layer tool: explore() for structure, \
             search_knowledge() for docs, or recall_memory() for past decisions.)"
                .to_string(),
        );
    }
    for (layer_name, data) in &outcome.results {
        out.push(String::new());
        out.push(format!("[{layer_name}]"));
        match data {
            Yaml::Hash(h) => {
                for (k, v) in h {
                    // Hash values render as str(value): string-list
                    // members come out single-quoted (the router contract).
                    out.push(format!("  {}: {}", scalar_repr(k), router_repr(v)));
                }
            }
            Yaml::Array(items) => {
                for item in items {
                    out.push(format!("  {}", scalar_repr(item)));
                }
            }
            other => out.push(format!("  {}", scalar_repr(other))),
        }
    }
    if !file_path.is_empty() {
        out.push(String::new());
        out.push(ask_compass_file_context(conn, bundle, file_path)?);
    }
    Ok(out.join("\n"))
}

/// Router payload repr: strings quoted (`"` when they hold only a single quote), nothing escaped.
fn router_repr(v: &Yaml) -> String {
    match v {
        Yaml::Array(items) => {
            let inner: Vec<String> = items.iter().map(router_repr).collect();
            format!("[{}]", inner.join(", "))
        }
        Yaml::Hash(h) => {
            let inner: Vec<String> = h
                .iter()
                .map(|(k, v)| format!("{}: {}", router_repr(k), router_repr(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        Yaml::String(s) => {
            if s.contains('\'') && !s.contains('"') {
                format!("\"{s}\"")
            } else {
                format!("'{s}'")
            }
        }
        other => scalar_repr(other),
    }
}

/// Router payload text: strings bare, other values via `router_repr`.
pub fn router_display(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => s.clone(),
        other => router_repr(other),
    }
}

fn ask_compass_file_context(
    conn: &Connection,
    bundle: &Bundle,
    file_path: &str,
) -> Result<String, ToolError> {
    let parts: Vec<&str> = file_path.split('/').filter(|p| !p.is_empty()).collect();
    let module_guess = if parts.len() >= 4 {
        parts[..4].join("/")
    } else {
        file_path.to_string()
    };
    let mut out = vec![
        format!("Context for {file_path}:"),
        format!("  inferred module: {module_guess}"),
    ];
    let mut loaded = None;
    for cid in bundle.list_concepts(Some("compass/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if c.resource
            .as_deref()
            .is_some_and(|r| file_path.contains(r) || r.contains(file_path))
        {
            out.push(String::new());
            out.push(format!("# Compass: {}", c.title.as_deref().unwrap_or("")));
            out.push(c.body.clone());
            loaded = Some(c);
            break;
        }
    }
    if let Some(verdict) = loaded.as_ref().and_then(|c| critic_concept(c, conn).ok()) {
        out.push(critic_verdict_block(&verdict));
    }
    let seg = parts
        .last()
        .map(|p| p.replace(".kt", "").replace(".java", ""))
        .unwrap_or_default();
    if !seg.is_empty() {
        for c in bundle.search(&seg, Some(3))? {
            if !is_promoted_memory(&c.concept_id)
                && (c.type_ == "Wiki-Article" || c.type_ == "Wiki-Feature")
            {
                out.push(String::new());
                out.push(format!("# Wiki: {}", c.title.as_deref().unwrap_or("")));
                out.push(format!(
                    "{}...",
                    c.body.chars().take(500).collect::<String>()
                ));
                break;
            }
        }
        for c in bundle.search(&seg, Some(3))? {
            if bundle.relativize_id(&c.concept_id).starts_with("memory/") {
                out.push(String::new());
                out.push(format!("# Memory: {}", c.title.as_deref().unwrap_or("")));
                if let Some(desc) = c.description.as_deref().filter(|d| !d.is_empty()) {
                    out.push(format!("  {desc}"));
                }
                break;
            }
        }
    }
    Ok(out.join("\n"))
}
