//! The MCP tool surface: catalog and dispatch over the cairn-query ports.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rmcp::model::{Tool, ToolAnnotations};
use rusqlite::Connection;
use serde_json::Value;

use cairn_query::tools_documents as documents;
use cairn_query::tools_federation as federations;
use cairn_query::tools_flow as flow;
use cairn_query::tools_km as km;
use cairn_query::tools_nav as nav;
use cairn_query::tools_repo as repo;
use cairn_query::tools_search as search;

use crate::conn_pool::{ConnLease, ConnPool};

/// Called with the store, bundle and workspace after a flow is confirmed.
pub type FlowConfirmedHook = fn(&Connection, &km::Bundle, &Path) -> Vec<String>;

/// Per-call context a server instance resolves once and dispatch threads through.
#[derive(Clone)]
pub struct ToolCtx {
    pub db_path: PathBuf,
    pub workspace: PathBuf,
    pub knowledge_path: PathBuf,
    pub read_only: bool,
    /// Write tools allowed: a key is configured or --allow-writes was passed.
    writes_allowed: bool,
    /// `mcp-<pid>-<date>` when writable; None gates recall's read-through refs write.
    pub session_id: Option<String>,
    conns: Arc<ConnPool>,
    flow_confirmed: Option<FlowConfirmedHook>,
}

impl ToolCtx {
    /// Set the write gate: keyed daemons always allow writes; a keyless
    /// daemon needs the explicit --allow-writes opt-in.
    pub fn with_write_gate(mut self, keyed: bool, allow_writes: bool) -> Self {
        self.writes_allowed = keyed || allow_writes;
        self
    }

    pub fn with_flow_confirmed(mut self, hook: Option<FlowConfirmedHook>) -> Self {
        self.flow_confirmed = hook;
        self
    }

    fn refuse_writes(&self) -> Option<String> {
        if !self.writes_allowed {
            return Some(
                "write tools require an API key or `serve --allow-writes`; this daemon is \
                 keyless and read-gated"
                    .to_string(),
            );
        }
        None
    }

    pub fn new(db_path: &Path, workspace: &Path, knowledge_path: &Path, read_only: bool) -> Self {
        let session_id = if read_only {
            None
        } else {
            Some(format!(
                "mcp-{}-{}",
                std::process::id(),
                km::iso_utc_date_now()
            ))
        };
        Self {
            db_path: db_path.to_path_buf(),
            workspace: workspace.to_path_buf(),
            knowledge_path: knowledge_path.to_path_buf(),
            read_only,
            writes_allowed: false,
            session_id,
            conns: Arc::new(ConnPool::new(db_path, read_only)),
            flow_confirmed: None,
        }
    }

    /// Clone with a distinct per-session suffix (`mcp-<pid>-<date>-s<seq>`).
    pub fn with_session_seq(&self, seq: u64) -> Self {
        let mut cloned = self.clone();
        cloned.session_id = self
            .session_id
            .as_ref()
            .map(|base| format!("{base}-s{seq}"));
        cloned
    }

    fn conn(&self) -> Result<ConnLease, String> {
        self.conns.primary()
    }

    fn read_conn(&self) -> Result<ConnLease, ToolFailure> {
        self.conns.read().map_err(ToolFailure)
    }

    fn bundle(&self) -> km::Bundle {
        km::Bundle::new(self.knowledge_path.clone())
    }

    /// Best-effort telemetry row for one dispatched call; never fails the tool result.
    pub(crate) fn record_tool_metrics(&self, call: ToolCallMetrics<'_>) {
        if self.read_only || telemetry_off() {
            return;
        }
        let Ok(conn) = self.conn() else {
            return;
        };
        let invoked_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let session = self.session_id.as_deref().unwrap_or("unknown");
        let (from_chars, to_chars) = call.truncated.map(|(f, t)| (f as i64, t as i64)).unzip();
        let inserted = conn.execute(
            "INSERT INTO tool_metrics (tool_name, session_id, invoked_at, duration_ms, \
             status, error_message, req_chars, resp_chars, args_summary, source, \
             truncated_from_chars, truncated_to_chars) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'mcp', ?10, ?11)",
            rusqlite::params![
                call.tool,
                session,
                invoked_at,
                call.duration_ms,
                call.status,
                call.error,
                call.req_chars as i64,
                call.resp_chars as i64,
                call.args_summary,
                from_chars,
                to_chars,
            ],
        );
        if inserted.is_ok() {
            record_quality_events(&conn, &call, invoked_at, session);
            prune_tool_metrics(&conn, invoked_at);
        }
    }
}

fn telemetry_off() -> bool {
    cairn_query::tools_search::telemetry_off()
}

fn record_quality_events(
    conn: &rusqlite::Connection,
    call: &ToolCallMetrics<'_>,
    ts: f64,
    session: &str,
) {
    if call.truncated.is_some() {
        let attrs = serde_json::json!({ "tool": call.tool }).to_string();
        let _ = conn.execute(
            "INSERT INTO events (ts, name, session_id, attrs) \
             VALUES (?1, 'truncate_result', ?2, ?3)",
            rusqlite::params![ts, session, attrs],
        );
    }
    if call.empty_result {
        let attrs = serde_json::json!({ "query_kind": call.tool }).to_string();
        let _ = conn.execute(
            "INSERT INTO events (ts, name, session_id, attrs) \
             VALUES (?1, 'empty_result', ?2, ?3)",
            rusqlite::params![ts, session, attrs],
        );
    }
    if call.tool == "semantic_search" {
        let attrs = serde_json::json!({ "backend": search::backend_name() }).to_string();
        let _ = conn.execute(
            "INSERT INTO events (ts, name, session_id, attrs) \
             VALUES (?1, 'semantic_backend', ?2, ?3)",
            rusqlite::params![ts, session, attrs],
        );
    }
}

fn prune_tool_metrics(conn: &rusqlite::Connection, now: f64) {
    let max_age = std::env::var("CAIRN_TOOL_METRICS_MAX_AGE_SECONDS")
        .ok()
        .and_then(|raw| raw.trim().parse::<f64>().ok().filter(|v| *v >= 0.0));
    if let Some(age) = max_age {
        let _ = conn.execute(
            "DELETE FROM tool_metrics WHERE invoked_at < ?1",
            rusqlite::params![now - age],
        );
    }
    let max_rows = std::env::var("CAIRN_TOOL_METRICS_MAX_ROWS")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok().filter(|v| *v >= 0))
        .unwrap_or(50_000);
    if max_rows > 0 && (max_rows <= 1000 || conn.last_insert_rowid() % 64 == 0) {
        let _ = conn.execute(
            "DELETE FROM tool_metrics WHERE id NOT IN \
             (SELECT id FROM tool_metrics ORDER BY invoked_at DESC, id DESC LIMIT ?1)",
            rusqlite::params![max_rows],
        );
    }
}

/// Tool failure surfaced as an isError tool result (the FastMCP exception path).
pub struct ToolFailure(pub String);

/// One dispatched call's telemetry payload.
pub(crate) struct ToolCallMetrics<'a> {
    pub(crate) tool: &'a str,
    pub(crate) duration_ms: f64,
    pub(crate) status: &'a str,
    pub(crate) error: Option<&'a str>,
    pub(crate) req_chars: usize,
    pub(crate) resp_chars: usize,
    pub(crate) args_summary: &'a str,
    pub(crate) truncated: Option<(usize, usize)>,
    pub(crate) empty_result: bool,
}

impl From<String> for ToolFailure {
    fn from(message: String) -> Self {
        Self(message)
    }
}

// --- argument extraction -----------------------------------------------------

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn arg_str_or<'a>(args: &'a Value, key: &str, default: &'a str) -> &'a str {
    arg_str(args, key).unwrap_or(default)
}

fn arg_i64_or(args: &Value, key: &str, default: i64) -> i64 {
    args.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn arg_bool_or(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn caller_precision(conn: &Connection, args: &Value) -> Result<nav::Precision, ToolFailure> {
    let fuzzy = arg_bool_or(args, "fuzzy", false);
    if !arg_bool_or(args, "strict", false) {
        return Ok(fuzzy.into());
    }
    if fuzzy {
        return Err(ToolFailure("strict and fuzzy cannot be combined".into()));
    }
    if !cairn_query::graph::strict_ready(conn) {
        return Err(ToolFailure(
            "strict needs a graph that records how each exact edge was resolved; run `cairn build` first"
                .into(),
        ));
    }
    Ok(nav::Precision::Strict)
}

/// Extract one or more symbol names from `"name"` (comma-separated) or `"names"` (array).
fn extract_symbol_names(args: &Value, tool: &str) -> Result<Vec<String>, ToolFailure> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    };
    if let Some(arr) = args.get("names").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str() {
                push_unique(s);
            }
        }
    }
    if let Some(single) = arg_str(args, "name") {
        for part in single.split(',') {
            push_unique(part);
        }
    }
    if out.is_empty() {
        return Err(ToolFailure(format!(
            "{tool} requires a non-empty string name or names array"
        )));
    }
    Ok(out)
}

/// Run a symbol lookup once or join labeled batch sections when multiple symbols are given.
fn run_symbol_batch<F>(symbols: &[String], mut f: F) -> Result<String, ToolFailure>
where
    F: FnMut(&str) -> Result<String, ToolFailure>,
{
    if symbols.len() == 1 {
        return f(&symbols[0]);
    }
    let mut sections = Vec::with_capacity(symbols.len());
    for symbol in symbols {
        let body = f(symbol)?;
        sections.push(format!("=== {symbol} ===\n{body}"));
    }
    Ok(sections.join("\n\n"))
}

/// JSON Schema property describing an array of strings.
fn prop_string_array(description: &str) -> Value {
    serde_json::json!({
        "type": "array",
        "items": { "type": "string" },
        "description": description,
    })
}

// --- catalog -----------------------------------------------------------------

#[allow(clippy::field_reassign_with_default)]
fn text_tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
    destructive: bool,
    idempotent: bool,
) -> Tool {
    let Value::Object(props) = properties else {
        unreachable!("properties is an object literal");
    };
    let mut schema = serde_json::Map::new();
    schema.insert("type".into(), Value::String("object".into()));
    schema.insert("properties".into(), Value::Object(props));
    if !required.is_empty() {
        schema.insert(
            "required".into(),
            Value::Array(
                required
                    .iter()
                    .map(|r| Value::String((*r).into()))
                    .collect(),
            ),
        );
    }
    let mut tool = Tool::new(name.to_string(), description.to_string(), schema);
    tool.output_schema = Some(Arc::new(result_output_schema()));
    let mut annotations = ToolAnnotations::default();
    annotations.read_only_hint = Some(read_only);
    annotations.destructive_hint = Some(destructive);
    annotations.idempotent_hint = Some(idempotent);
    tool.annotations = Some(annotations);
    tool
}

/// The `{"result": string}` envelope every tool returns as structured content.
fn result_output_schema() -> serde_json::Map<String, Value> {
    let Value::Object(schema) = serde_json::json!({
        "type": "object",
        "properties": { "result": { "type": "string" } },
        "required": ["result"],
    }) else {
        unreachable!("output schema is an object literal");
    };
    schema
}

fn prop(_name: &str, type_: &str, description: &str) -> Value {
    serde_json::json!({ "type": type_, "description": description })
}

fn prop_default(name: &str, type_: &str, description: &str, default: Value) -> Value {
    let mut value = prop(name, type_, description);
    value["default"] = default;
    value
}

/// The full registered tool surface (one entry per cairn-query tool).
pub fn catalog() -> Vec<Tool> {
    catalog_with_options(true)
}

/// Registered tool catalog, optionally omitting `outputSchema` for compact mode.
pub fn catalog_with_options(include_output_schema: bool) -> Vec<Tool> {
    let mut tools = catalog_entries();
    if !include_output_schema {
        for tool in &mut tools {
            tool.output_schema = None;
        }
    }
    tools
}

fn catalog_entries() -> Vec<Tool> {
    vec![
        text_tool(
            "search_symbols",
            "Lexical symbol search (FTS5/BM25, wildcards, optional kind filter) — the default discovery entry point.",
            serde_json::json!({
                "pattern": { "type": "string", "description": "Symbol name pattern with optional trailing * wildcard." },
                "kind": prop_default("kind", "string", "Filter by symbol kind (function, class, ...).", Value::String(String::new())),
                "compact": prop_default("compact", "boolean", "Group matches under file headers to reduce tokens.", Value::Bool(false)),
            }),
            &["pattern"],
            true,
            false,
            true,
        ),
        text_tool(
            "semantic_search",
            "Search symbols by meaning (BM25+vector fusion by default, CAIRN_FUSION=0 for cosine; optional rerank).",
            serde_json::json!({
                "query": prop("query", "string", "Natural-language query."),
                "limit": prop_default("limit", "integer", "Maximum matches to return (1-1000).", serde_json::json!(20)),
                "rerank": { "type": "boolean", "description": "Force on/off the cross-encoder rerank stage when enabled.", "nullable": true },
                "cache": prop_default("cache", "boolean", "Answer from an accepted path (record_memory type=path or flow) when one matches the query; false searches afresh.", Value::Bool(true)),
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "find_definition",
            "Where a symbol is defined (file:line, kind, qualified name; exact -> qualified -> substring fallback). Use to resolve an ambiguous name before get_callers/impact_analysis; use search_symbols for wildcard discovery.",
            serde_json::json!({
                "name": prop("name", "string", "Symbol name (or comma-separated names) to locate."),
                "names": prop_string_array("Batch lookup: symbol names, merged with `name` and de-duplicated."),
                "limit": prop_default("limit", "integer", "Maximum rows (1-1000).", serde_json::json!(50)),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "get_callers",
            "Direct callers of a symbol (one hop). Use for 'who calls X'; use impact_analysis for the transitive blast radius. Precise by default, auto-retrying fuzzy when precise is empty.",
            serde_json::json!({
                "name": prop("name", "string", "Symbol name (or comma-separated names)."),
                "names": prop_string_array("Batch lookup: symbol names, merged with `name` and de-duplicated."),
                "fuzzy": prop_default("fuzzy", "boolean", "Include unresolved name-match candidates.", Value::Bool(false)),
                "limit": prop_default("limit", "integer", "Maximum rows (1-1000).", serde_json::json!(200)),
                "compact": prop_default("compact", "boolean", "Group callers under file headers to reduce tokens.", Value::Bool(false)),
                "strict": prop_default("strict", "boolean", "Leave out callers pinned on name uniqueness alone; not with fuzzy.", Value::Bool(false)),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "get_callees",
            "Direct callees of a symbol (one hop). Use for 'what does X call'; use trace_flow for the ordered execution of an entry point. Precise by default, fuzzy adds unresolved edges.",
            serde_json::json!({
                "name": prop("name", "string", "Symbol name (or comma-separated names)."),
                "names": prop_string_array("Batch lookup: symbol names, merged with `name` and de-duplicated."),
                "fuzzy": prop_default("fuzzy", "boolean", "Include unresolved name-match candidates.", Value::Bool(false)),
                "limit": prop_default("limit", "integer", "Maximum rows (1-1000).", serde_json::json!(200)),
                "compact": prop_default("compact", "boolean", "Group callees under file headers to reduce tokens.", Value::Bool(false)),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "impact_analysis",
            "Transitive callers up to depth: the blast radius of changing a symbol. Use for non-leaf symbols (get_callers for one hop) and pair with cross_repo_deps for cross-repo consumers. Precise by default; fuzzy adds unresolved edges.",
            serde_json::json!({
                "name": prop("name", "string", "Symbol name (or comma-separated names) to analyze blast radius for."),
                "names": prop_string_array("Batch lookup: symbol names, merged with `name` and de-duplicated."),
                "depth": prop_default("depth", "integer", "Traversal depth (1-10; the default 3 rides the transitive-closure fast path).", serde_json::json!(3)),
                "fuzzy": prop_default("fuzzy", "boolean", "Traverse unresolved name-match edges too.", Value::Bool(false)),
                "limit": prop_default("limit", "integer", "Maximum impacted rows (1-1000).", serde_json::json!(500)),
                "strict": prop_default("strict", "boolean", "Skip edges pinned on name uniqueness alone; not with fuzzy.", Value::Bool(false)),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "path",
            "Trace the shortest structural path between two symbol patterns; fuzzy follows ambiguous hops.",
            serde_json::json!({
                "from_pattern": prop("from_pattern", "string", "Origin symbol pattern (substring, case-insensitive)."),
                "to_pattern": prop("to_pattern", "string", "Destination symbol pattern (substring, case-insensitive)."),
                "fuzzy": prop_default("fuzzy", "boolean", "Follow ambiguous/unresolved hops within a repo.", Value::Bool(false)),
                "max_depth": prop_default("max_depth", "integer", "Maximum hops (1-10).", serde_json::json!(4)),
                "limit": prop_default("limit", "integer", "Maximum paths shown (1-1000).", serde_json::json!(50)),
            }),
            &["from_pattern", "to_pattern"],
            true,
            false,
            true,
        ),
        text_tool(
            "explore",
            "Answer 'how does X work' in one call: matching source, call paths, blast radius, memory, and rationale.",
            serde_json::json!({
                "query": prop("query", "string", "Symbol name or natural-language question."),
                "budget": { "type": "integer", "description": "Optional approximate output token budget." },
                "include_source": prop_default("include_source", "boolean", "Include source excerpts for matched symbols.", Value::Bool(true)),
                "max_lines": prop_default("max_lines", "integer", "Maximum source lines across matched files.", serde_json::json!(400)),
                "cache": prop_default("cache", "boolean", "Seed from an accepted path (record_memory type=path or flow) when one matches the query; false searches afresh.", Value::Bool(true)),
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "trace_flow",
            "Execution order for an entry point: ordered chain, branch points, terminal calls. With story, maps a user story or requirement to its flow: ranked entry candidates, numbered steps with file:line, a Mermaid diagram, and found / not_found / unclear per acceptance criterion; use it for 'does the code match this story'.",
            serde_json::json!({
                "entry": prop("entry", "string", "Entry-point symbol name (HTTP handler, CLI command, ...); with story, picks a candidate by handler name or route label."),
                "story": prop("story", "string", "User story or requirement text, optionally with acceptance criteria lines; switches to the story report."),
                "entry_id": prop("entry_id", "string", "Candidate id or symbol id from a previous story report: the entry to trace."),
                "max_depth": prop_default("max_depth", "integer", "Deepest call hop to follow.", serde_json::json!(8)),
                "cache": prop_default("cache", "boolean", "With story, answer from a confirmed flow (record_memory type=flow) when one matches; false searches afresh.", Value::Bool(true)),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "cross_repo_deps",
            "Cross-repo dependency map: what the repo depends on and what depends on it.",
            serde_json::json!({
                "repo": prop("repo", "string", "Repo name in the graph."),
                "limit": prop_default("limit", "integer", "Max rows per section (1-1000).", serde_json::json!(50)),
            }),
            &["repo"],
            true,
            false,
            true,
        ),
        text_tool(
            "visualize_graph",
            "Generate a Mermaid/DOT/JSON diagram of a graph scope (symbol|module|impact|repo|deps).",
            serde_json::json!({
                "scope": prop_default("scope", "string", "Diagram scope: symbol|impact|module|repo|deps.", Value::String("symbol".into())),
                "symbol": prop_default("symbol", "string", "Focal symbol for symbol/impact scopes.", Value::String(String::new())),
                "module": prop_default("module", "string", "Module for the module scope.", Value::String(String::new())),
                "repo": prop_default("repo", "string", "Repo for the repo scope.", Value::String(String::new())),
                "depth": prop_default("depth", "integer", "Depth for the impact scope (1-10).", serde_json::json!(3)),
                "format": prop_default("format", "string", "Output format: mermaid|dot|json.", Value::String("mermaid".into())),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "recall_memory",
            "Recall past decisions, patterns, mistakes, and workarounds by symbol or title tokens, with live refs-verified fractions. Use before editing; use search_knowledge for wiki/compass content.",
            serde_json::json!({
                "query": prop("query", "string", "Symbol name or title tokens."),
                "tier": prop_default("tier", "string", "Filter by memory tier: raw|drafts|tribal|archived|pending (auto-captured, awaiting review).", Value::String(String::new())),
                "include_superseded": prop_default("include_superseded", "boolean", "Include the full revision history.", Value::Bool(false)),
                "as_of": { "type": "string", "description": "Point-in-time recall (YYYY-MM-DD).", "nullable": true },
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "record_memory",
            "Capture a learning (type: decision|pattern|mistake|workaround); Why:/How to apply: body lines make it durable; stance optional. type=flow confirms a story flow (body: the story text; entry_id optional); type=path records an accepted explore/semantic_search answer (title: the query; body: the answering symbols; tool). Accepted paths answer similar later queries from the path cache and expire when their symbols are renamed or removed.",
            serde_json::json!({
                "type": prop("type", "string", "decision|pattern|mistake|workaround, or flow|path for an accepted answer."),
                "title": prop("title", "string", "Short title."),
                "body": prop("body", "string", "The learning; Why:/How to apply: lines for decisions/mistakes/workarounds."),
                "resource": prop_default("resource", "string", "Optional resource path or URL.", Value::String(String::new())),
                "confidence": prop_default("confidence", "number", "0.0-1.0.", serde_json::json!(0.7)),
                "stance": { "type": "string", "description": "Optional stance: preferred | tentative | contested.", "nullable": true },
                "supersedes": prop_default("supersedes", "string", "Concept id of the latest memory this one replaces; a same-title match alone never supersedes.", Value::String(String::new())),
                "entry_id": prop("entry_id", "string", "type=flow: the story report's candidate id to confirm instead of the top entry."),
                "tool": prop_default("tool", "string", "type=path: the tool whose answer is accepted (explore | semantic_search).", Value::String("explore".into())),
            }),
            &["type", "title", "body"],
            false,
            false,
            false,
        ),
        text_tool(
            "knowledge_add",
            "Ingest a business document as knowledge. doc_type: business-rule | spec | decision.",
            serde_json::json!({
                "title": prop("title", "string", "Document title."),
                "body": prop("body", "string", "Document body."),
                "doc_type": prop("doc_type", "string", "business-rule | spec | decision."),
                "tags": prop_default("tags", "string", "Comma-separated tags.", Value::String(String::new())),
                "affects_modules": prop_default("affects_modules", "string", "Comma-separated modules.", Value::String(String::new())),
                "affects_repos": prop_default("affects_repos", "string", "Comma-separated repos.", Value::String(String::new())),
                "resource": prop_default("resource", "string", "Optional resource path.", Value::String(String::new())),
                "epic_link": prop_default("epic_link", "string", "Optional epic link.", Value::String(String::new())),
            }),
            &["title", "body", "doc_type"],
            false,
            false,
            false,
        ),
        text_tool(
            "knowledge_search",
            "Search business knowledge docs by meaning.",
            serde_json::json!({
                "query": prop("query", "string", "Meaning-based query."),
                "limit": prop_default("limit", "integer", "Maximum docs (1-1000).", serde_json::json!(20)),
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "knowledge_status",
            "Update doc_status on a knowledge document (active → superseded → archived).",
            serde_json::json!({
                "doc_id": prop("doc_id", "string", "Concept id of the document."),
                "new_status": prop("new_status", "string", "active | superseded | archived."),
            }),
            &["doc_id", "new_status"],
            false,
            false,
            false,
        ),
        text_tool(
            "trace_workflow",
            "Trace a procedural workflow's ordered steps by title, slug, or concept_id.",
            serde_json::json!({
                "ref": prop("ref", "string", "Workflow title, slug, or concept id."),
            }),
            &["ref"],
            true,
            false,
            true,
        ),
        text_tool(
            "get_compass",
            "Get the compass navigation guide for a module. Returns the OKF compass body.",
            serde_json::json!({
                "module": prop("module", "string", "Module name."),
            }),
            &["module"],
            true,
            false,
            true,
        ),
        text_tool(
            "search_knowledge",
            "Search the knowledge base (wiki, compass, patterns, memory).",
            serde_json::json!({
                "query": prop("query", "string", "Query string."),
                "type_filter": prop_default("type_filter", "string", "Wiki|Pattern|Compass|Memory or empty for all.", Value::String(String::new())),
                "limit": prop_default("limit", "integer", "Maximum results.", serde_json::json!(10)),
                "full_body": prop_default("full_body", "boolean", "Return full concept bodies.", Value::Bool(false)),
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "ask_compass",
            "Natural language across all layers. Routes to graph/wiki/compass/memory.",
            serde_json::json!({
                "query": prop_default("query", "string", "Natural language question, e.g. 'where do we handle retries'.", Value::String(String::new())),
                "file_path": prop_default("file_path", "string", "Optional source file for file-path-aware mode.", Value::String(String::new())),
            }),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "repo_map",
            "Return a deterministic repository orientation map (clusters, hubs, hotspots, dropped counts).",
            serde_json::json!({}),
            &[],
            true,
            false,
            true,
        ),
        text_tool(
            "file_api",
            "Return every stored symbol in one indexed file (no bodies); repo disambiguates duplicate relative paths.",
            serde_json::json!({
                "path": prop("path", "string", "File path as stored in the graph (workspace-relative)."),
                "repo": { "type": "string", "description": "Repo id when the path exists in several repos.", "nullable": true },
            }),
            &["path"],
            true,
            false,
            true,
        ),
        text_tool(
            "generate_flow",
            "Generate a flow compass (and optionally a workflow) from a call-graph trace.",
            serde_json::json!({
                "entry": prop("entry", "string", "Entry-point symbol name."),
                "as_workflow": prop_default("as_workflow", "boolean", "Also write a Knowledge-workflow doc.", Value::Bool(false)),
                "max_steps": prop_default("max_steps", "integer", "Workflow step cap.", serde_json::json!(20)),
            }),
            &["entry"],
            false,
            false,
            true,
        ),
        text_tool(
            "federated_search",
            "Search every registered store by meaning, merging rank-fused hits attributed per workspace; unavailable stores are named, never fatal.",
            serde_json::json!({
                "query": prop("query", "string", "Natural-language phrase."),
                "limit": prop_default("limit", "integer", "Maximum merged hits (1-1000).", serde_json::json!(20)),
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "wiki_search",
            "Search imported document pages for passages, by meaning and by keyword. Each result names the page id and heading path to read with wiki_read.",
            serde_json::json!({
                "query": prop("query", "string", "Question or keywords."),
                "limit": prop_default("limit", "integer", "Most passages to return.", serde_json::json!(10)),
                "threshold": prop_default("threshold", "number", "Similarity a passage found by meaning must reach, from 0.0 to 1.0.", serde_json::json!(0.3)),
            }),
            &["query"],
            true,
            false,
            true,
        ),
        text_tool(
            "wiki_read",
            "Read an imported document page: its table of contents and text, or the text of one section named by its heading path, as wiki_search prints it.",
            serde_json::json!({
                "page": prop("page", "string", "Document page id."),
                "section": prop("section", "string", "Heading path of one section."),
            }),
            &["page"],
            true,
            false,
            true,
        ),
    ]
}

// --- dispatch ----------------------------------------------------------------

/// Run one named tool; unknown names and store failures surface as ToolFailure.
pub fn dispatch(ctx: &ToolCtx, name: &str, args: &Value) -> Result<String, ToolFailure> {
    match name {
        "search_symbols" => {
            let conn = ctx.read_conn()?;
            let kind = arg_str_or(args, "kind", "");
            let kind = if kind.is_empty() { None } else { Some(kind) };
            let pattern = arg_str(args, "pattern")
                .ok_or_else(|| ToolFailure("search_symbols requires a string pattern".into()))?;
            if arg_bool_or(args, "compact", false) {
                Ok(search::search_symbols_response_compact(
                    &conn, pattern, kind,
                ))
            } else {
                Ok(search::search_symbols_response(&conn, pattern, kind))
            }
        }
        "semantic_search" => {
            let query = arg_str(args, "query")
                .ok_or_else(|| ToolFailure("semantic_search requires a string query".into()))?;
            let limit = arg_i64_or(args, "limit", 20).clamp(1, 1000) as usize;
            let rerank = args.get("rerank").and_then(Value::as_bool);
            if arg_bool_or(args, "cache", true) {
                // A writable-capable conn: a hit counts its reuse, a stale path expires.
                let conn = ctx.conn()?;
                let cached = flow::cached_search_text(
                    &conn,
                    &ctx.bundle(),
                    &ctx.workspace,
                    query,
                    limit,
                    !ctx.read_only,
                );
                if let Some(text) = cached {
                    return Ok(text);
                }
            }
            let conn = ctx.read_conn()?;
            Ok(search::semantic_search_response(
                &conn, query, limit, rerank,
            ))
        }
        "find_definition" => {
            let conn = ctx.read_conn()?;
            let symbols = extract_symbol_names(args, "find_definition")?;
            let limit = arg_i64_or(args, "limit", 50);
            run_symbol_batch(&symbols, |symbol| {
                nav::find_definition_text(&conn, symbol, limit, "")
                    .map_err(|e| ToolFailure(e.to_string()))
            })
        }
        "get_callers" | "get_callees" => {
            let conn = ctx.read_conn()?;
            let symbols = extract_symbol_names(args, name)?;
            let fuzzy = arg_bool_or(args, "fuzzy", false);
            let precision = if name == "get_callers" {
                caller_precision(&conn, args)?
            } else {
                fuzzy.into()
            };
            let limit = arg_i64_or(args, "limit", 200);
            let compact = arg_bool_or(args, "compact", false);
            run_symbol_batch(&symbols, |symbol| {
                let result = match (name, compact) {
                    ("get_callers", false) => {
                        nav::callers_text(&conn, symbol, precision, limit, "")
                    }
                    ("get_callers", true) => {
                        nav::callers_text_compact(&conn, symbol, precision, limit, "")
                    }
                    (_, false) => nav::callees_text(&conn, symbol, fuzzy, limit, ""),
                    (_, true) => nav::callees_text_compact(&conn, symbol, fuzzy, limit, ""),
                };
                result.map_err(|e| ToolFailure(e.to_string()))
            })
        }
        "impact_analysis" => {
            let conn = ctx.read_conn()?;
            let symbols = extract_symbol_names(args, "impact_analysis")?;
            let depth = arg_i64_or(args, "depth", 3);
            let precision = caller_precision(&conn, args)?;
            let limit = arg_i64_or(args, "limit", 500);
            let namespaces = cairn_query::graph::resolve_namespaces(
                &ctx.workspace,
                cairn_query::graph::repo_namespaces_env_raw().as_deref(),
            );
            let ns_refs: Vec<(&str, &str)> = namespaces
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            run_symbol_batch(&symbols, |symbol| {
                nav::impact_analysis_text(&conn, symbol, depth, precision, limit, "", &ns_refs)
                    .map_err(|e| ToolFailure(e.to_string()))
            })
        }
        "path" => {
            let conn = ctx.read_conn()?;
            flow::path_text(
                &conn,
                arg_str(args, "from_pattern")
                    .ok_or_else(|| ToolFailure("path requires a string from_pattern".into()))?,
                arg_str(args, "to_pattern")
                    .ok_or_else(|| ToolFailure("path requires a string to_pattern".into()))?,
                arg_bool_or(args, "fuzzy", false),
                arg_i64_or(args, "max_depth", 4),
                arg_i64_or(args, "limit", 50),
            )
            .map_err(|e| ToolFailure(e.to_string()))
        }
        "repo_map" => {
            let conn = ctx.read_conn()?;
            repo::repo_map_text(&conn).map_err(|e| ToolFailure(e.to_string()))
        }
        "file_api" => {
            let conn = ctx.read_conn()?;
            repo::file_api_text(
                &conn,
                arg_str(args, "path")
                    .ok_or_else(|| ToolFailure("file_api requires a string path".into()))?,
                arg_str(args, "repo"),
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "explore" => {
            // A writable-capable conn: explore credits the tribal memories it
            // renders (analytics write, `_conn()` contract).
            let conn = ctx.conn()?;
            let opts = flow::ExploreOptions {
                max_lines: arg_i64_or(args, "max_lines", 400).clamp(0, 5000) as usize,
                include_source: arg_bool_or(args, "include_source", true),
                budget_tokens: args
                    .get("budget")
                    .and_then(Value::as_i64)
                    .filter(|&v| v > 0)
                    .map(|v| v as usize),
                cache: arg_bool_or(args, "cache", true),
            };
            flow::explore_text_with_options(
                &conn,
                Some(&ctx.bundle()),
                &ctx.workspace,
                arg_str(args, "query")
                    .ok_or_else(|| ToolFailure("explore requires a string query".into()))?,
                ctx.read_only,
                ctx.session_id.as_deref(),
                opts,
            )
            .map_err(|e| ToolFailure(e.to_string()))
        }
        "trace_flow" => {
            let max_depth = arg_i64_or(args, "max_depth", 8);
            if let Some(story) = arg_str(args, "story").filter(|s| !s.trim().is_empty()) {
                // A writable-capable conn: a cache hit counts its reuse, a stale flow expires.
                let conn = ctx.conn()?;
                let bundle = ctx.bundle();
                let opts = flow::StoryOptions {
                    entry: arg_str(args, "entry"),
                    entry_id: arg_str(args, "entry_id"),
                    max_depth,
                    bundle: Some(&bundle),
                    cache: arg_bool_or(args, "cache", true),
                    writable: !ctx.read_only,
                    ..Default::default()
                };
                return flow::story_flow_text(&conn, &ctx.workspace, story, &opts)
                    .map_err(|e| ToolFailure(e.to_string()));
            }
            let conn = ctx.read_conn()?;
            flow::trace_flow_text(
                &conn,
                arg_str(args, "entry").ok_or_else(|| {
                    ToolFailure("trace_flow requires a string entry or story".into())
                })?,
                max_depth,
            )
            .map_err(|e| ToolFailure(e.to_string()))
        }
        "cross_repo_deps" => {
            let conn = ctx.read_conn()?;
            flow::cross_repo_deps_text(
                &conn,
                &ctx.workspace,
                arg_str(args, "repo")
                    .ok_or_else(|| ToolFailure("cross_repo_deps requires a string repo".into()))?,
                arg_i64_or(args, "limit", 50),
            )
            .map_err(|e| ToolFailure(e.to_string()))
        }
        "visualize_graph" => {
            let conn = ctx.read_conn()?;
            flow::visualize_graph_text(
                &conn,
                &ctx.workspace,
                flow::VizQuery {
                    scope: arg_str_or(args, "scope", "symbol"),
                    symbol: arg_str_or(args, "symbol", ""),
                    module: arg_str_or(args, "module", ""),
                    repo: arg_str_or(args, "repo", ""),
                    depth: arg_i64_or(args, "depth", 3),
                    format: arg_str_or(args, "format", "mermaid"),
                },
            )
            .map_err(|e| ToolFailure(e.to_string()))
        }
        "recall_memory" => {
            let conn = ctx.conn()?;
            km::recall_memory(
                &conn,
                &ctx.bundle(),
                arg_str(args, "query")
                    .ok_or_else(|| ToolFailure("recall_memory requires a string query".into()))?,
                arg_str_or(args, "tier", ""),
                arg_bool_or(args, "include_superseded", false),
                arg_str(args, "as_of"),
                ctx.session_id.as_deref(),
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "record_memory" => {
            if let Some(msg) = ctx.refuse_writes() {
                return Err(ToolFailure(msg));
            }
            if ctx.read_only {
                return Ok(
                    "read-only server: record_memory writes the knowledge store; \
                     run it on the writable side"
                        .to_string(),
                );
            }
            let conn = ctx.conn()?;
            let kind = arg_str(args, "type")
                .ok_or_else(|| ToolFailure("record_memory requires a string type".into()))?;
            let title = arg_str(args, "title")
                .ok_or_else(|| ToolFailure("record_memory requires a string title".into()))?;
            let body = arg_str(args, "body")
                .ok_or_else(|| ToolFailure("record_memory requires a string body".into()))?;
            let bundle = ctx.bundle();
            match kind {
                "flow" => {
                    let opts = flow::StoryOptions {
                        entry_id: arg_str(args, "entry_id"),
                        writable: true,
                        ..Default::default()
                    };
                    let mut reply =
                        flow::confirm_story_text(&conn, &bundle, &ctx.workspace, body, &opts)
                            .map_err(|e| ToolFailure(e.0))?;
                    if let Some(hook) = ctx.flow_confirmed {
                        for line in hook(&conn, &bundle, &ctx.workspace) {
                            reply.push('\n');
                            reply.push_str(&line);
                        }
                    }
                    return Ok(reply);
                }
                "path" => {
                    let tool = arg_str_or(args, "tool", "explore");
                    return flow::record_answer_text(&conn, &bundle, tool, title, body)
                        .map_err(|e| ToolFailure(e.0));
                }
                _ => {}
            }
            km::record_memory(
                &conn,
                &bundle,
                kind,
                title,
                body,
                arg_str_or(args, "resource", ""),
                args.get("confidence")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.7),
                arg_str(args, "stance"),
                arg_str_or(args, "supersedes", ""),
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "knowledge_add" => {
            if let Some(msg) = ctx.refuse_writes() {
                return Err(ToolFailure(msg));
            }
            km::knowledge_add(
                &ctx.bundle(),
                arg_str(args, "title")
                    .ok_or_else(|| ToolFailure("knowledge_add requires a string title".into()))?,
                arg_str(args, "body")
                    .ok_or_else(|| ToolFailure("knowledge_add requires a string body".into()))?,
                arg_str(args, "doc_type").ok_or_else(|| {
                    ToolFailure("knowledge_add requires a string doc_type".into())
                })?,
                arg_str_or(args, "tags", ""),
                arg_str_or(args, "affects_modules", ""),
                arg_str_or(args, "affects_repos", ""),
                arg_str_or(args, "resource", ""),
                arg_str_or(args, "epic_link", ""),
                ctx.read_only,
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "knowledge_search" => {
            let conn = ctx.read_conn()?;
            km::knowledge_search(
                &conn,
                &ctx.bundle(),
                arg_str(args, "query").ok_or_else(|| {
                    ToolFailure("knowledge_search requires a string query".into())
                })?,
                arg_i64_or(args, "limit", 20),
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "knowledge_status" => {
            if let Some(msg) = ctx.refuse_writes() {
                return Err(ToolFailure(msg));
            }
            km::knowledge_status(
                &ctx.bundle(),
                arg_str(args, "doc_id").ok_or_else(|| {
                    ToolFailure("knowledge_status requires a string doc_id".into())
                })?,
                arg_str(args, "new_status").ok_or_else(|| {
                    ToolFailure("knowledge_status requires a string new_status".into())
                })?,
                ctx.read_only,
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "trace_workflow" => km::trace_workflow_tool(
            &ctx.bundle(),
            arg_str(args, "ref")
                .ok_or_else(|| ToolFailure("trace_workflow requires a string ref".into()))?,
        )
        .map_err(|e| ToolFailure(e.0)),
        "get_compass" => km::get_compass(
            &ctx.bundle(),
            arg_str(args, "module")
                .ok_or_else(|| ToolFailure("get_compass requires a string module".into()))?,
        )
        .map_err(|e| ToolFailure(e.0)),
        "search_knowledge" => km::search_knowledge(
            &ctx.bundle(),
            arg_str(args, "query")
                .ok_or_else(|| ToolFailure("search_knowledge requires a string query".into()))?,
            arg_str_or(args, "type_filter", ""),
            arg_i64_or(args, "limit", 10),
            arg_bool_or(args, "full_body", false),
        )
        .map_err(|e| ToolFailure(e.0)),
        "ask_compass" => {
            let conn = ctx.read_conn()?;
            let query = arg_str_or(args, "query", "");
            let file_path = arg_str_or(args, "file_path", "");
            if query.is_empty() && file_path.is_empty() {
                return Err(ToolFailure(
                    "ask_compass requires a string query or non-empty file_path".into(),
                ));
            }
            km::ask_compass(&conn, &ctx.bundle(), query, file_path).map_err(|e| ToolFailure(e.0))
        }
        "generate_flow" => {
            if let Some(msg) = ctx.refuse_writes() {
                return Err(ToolFailure(msg));
            }
            let conn = ctx.conn()?;
            km::generate_flow_tool(
                &ctx.bundle(),
                &conn,
                arg_str(args, "entry")
                    .ok_or_else(|| ToolFailure("generate_flow requires a string entry".into()))?,
                arg_bool_or(args, "as_workflow", false),
                arg_i64_or(args, "max_steps", km::DEFAULT_FLOW_STEP_LIMIT as i64) as usize,
                ctx.read_only,
            )
            .map_err(|e| ToolFailure(e.0))
        }
        "federated_search" => federations::federated_search_text(
            arg_str(args, "query")
                .ok_or_else(|| ToolFailure("federated_search requires a string query".into()))?,
            arg_i64_or(args, "limit", 20),
        )
        .map_err(ToolFailure),
        "wiki_search" => {
            let query = arg_str(args, "query")
                .ok_or_else(|| ToolFailure("wiki_search requires a string query".into()))?;
            let limit = arg_i64_or(args, "limit", 10).clamp(1, 1000) as usize;
            let threshold = args.get("threshold").and_then(Value::as_f64).unwrap_or(0.3);
            let bundle = ctx.bundle();
            if bundle
                .list_concepts(Some(km::DOCUMENT_PAGES_PREFIX))
                .is_empty()
            {
                return Ok(DOCUMENT_IMPORT_HINT.to_string());
            }
            let outcome = match ctx.read_conn() {
                Ok(conn) => {
                    documents::search::search_passages(&conn, &bundle, query, limit, threshold)
                        .map_err(|e| e.0)
                }
                Err(failure) => Err(failure.0),
            };
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(reason) => return Ok(document_store_note(ctx.db_path.exists(), &reason)),
            };
            Ok(render_wiki_search(&bundle, query, &outcome))
        }
        "wiki_read" => {
            let page = arg_str(args, "page")
                .ok_or_else(|| ToolFailure("wiki_read requires a string page".into()))?;
            let section = arg_str_or(args, "section", "");
            let bundle = ctx.bundle();
            Ok(wiki_read_text(&bundle, page, section))
        }
        other => Err(ToolFailure(format!("Unknown tool: {other}"))),
    }
}

const DOCUMENT_IMPORT_HINT: &str = "No document pages are imported in this workspace. \
Documents are imported from the terminal: cairn wiki import PATH";

const AS_WRITTEN_LINE: &str = "Imported as written (--no-redact): private blocks and \
credential-shaped strings are not redacted.";

fn document_store_note(store_exists: bool, reason: &str) -> String {
    if store_exists {
        format!(
            "Note: document search is unavailable: the store database could not be read ({reason})."
        )
    } else {
        "Note: document search is unavailable: this workspace has no store database yet."
            .to_string()
    }
}

fn format_label(format: &str) -> &str {
    match format {
        "md" | "markdown" => "Markdown",
        "pdf" => "PDF",
        "docx" => "Word",
        other => other,
    }
}

fn heading_path_display(heading_path: &str) -> &str {
    if heading_path.is_empty() {
        "(start of document)"
    } else {
        heading_path
    }
}

fn page_title(
    bundle: &km::Bundle,
    titles: &mut HashMap<String, String>,
    doc_id: &str,
) -> Option<String> {
    if let Some(title) = titles.get(doc_id) {
        return Some(title.clone());
    }
    let title = documents::read::read_document(bundle, doc_id).ok()?.title;
    titles.insert(doc_id.to_string(), title.clone());
    Some(title)
}

fn render_wiki_search(
    bundle: &km::Bundle,
    query: &str,
    outcome: &documents::search::SearchOutcome,
) -> String {
    let mut titles = HashMap::new();
    let mut entries: Vec<String> = Vec::new();
    for hit in &outcome.hits {
        let Some(title) = page_title(bundle, &mut titles, &hit.doc_id) else {
            continue;
        };
        let number = entries.len() + 1;
        entries.push(format!(
            "{number}. {title} > {}\n   page: {}\n   match: {}\n   {}",
            heading_path_display(&hit.heading_path),
            hit.doc_id,
            hit.provenance,
            documents::excerpt(&hit.text),
        ));
    }
    if entries.is_empty() {
        return format!("No document passages matching '{query}'.");
    }
    let mut out = format!("{} document passages matching '{query}':\n", entries.len());
    out.push_str(&entries.join("\n"));
    if !outcome.backend_available {
        out.push_str(
            "\nNote: the embedding backend is unavailable; these are keyword matches only.",
        );
    } else if outcome.awaiting > 0 {
        out.push_str(&format!(
            "\nNote: {} of {} passages are not embedded and match by keyword only. \
             Importing the documents again from the terminal with an embedding backend \
             available enables search by meaning.",
            outcome.awaiting, outcome.passages_total
        ));
    }
    out
}

fn wiki_read_text(bundle: &km::Bundle, page_id: &str, section: &str) -> String {
    let page = match documents::read::read_document(bundle, page_id) {
        Ok(page) => page,
        Err(documents::read::ReadError::NothingImported) => {
            return DOCUMENT_IMPORT_HINT.to_string();
        }
        Err(documents::read::ReadError::Unreadable(reason)) => {
            return format!("Note: the page file could not be read ({reason}).");
        }
        Err(_) => {
            return format!(
                "No document page found for '{page_id}'. Use wiki_search to find document pages."
            );
        }
    };
    if section.is_empty() {
        page_answer(page_id, &page)
    } else {
        section_answer(page_id, &page, section)
    }
}

fn append_cut(out: &mut String, page_id: &str, text: &str) {
    let (cut, notice) = documents::read::cap_read(page_id, text);
    out.push_str("\n\n");
    out.push_str(&cut);
    if let Some(notice) = notice {
        out.push_str("\n\n");
        out.push_str(&notice);
    }
}

fn page_answer(page_id: &str, page: &documents::read::DocumentPage) -> String {
    let mut out = format!(
        "# {}\nSource: {} ({}, {} passages)",
        page.title,
        page.source,
        format_label(&page.format),
        page.passages
    );
    if page.as_written {
        out.push('\n');
        out.push_str(AS_WRITTEN_LINE);
    }
    let contents = documents::read::contents_block(&page.toc);
    if !contents.is_empty() {
        out.push_str("\n\n");
        out.push_str(&contents);
    }
    append_cut(&mut out, page_id, &page.text);
    out
}

fn section_answer(page_id: &str, page: &documents::read::DocumentPage, section: &str) -> String {
    let Some(text) = documents::read::section_of(&page.text, section) else {
        return unknown_section_answer(
            page_id,
            section,
            &documents::read::section_paths(&page.text),
        );
    };
    let mut out = format!(
        "# {} > {section}\nSource: {} ({})",
        page.title,
        page.source,
        format_label(&page.format)
    );
    if page.as_written {
        out.push('\n');
        out.push_str(AS_WRITTEN_LINE);
    }
    append_cut(&mut out, page_id, &text);
    out
}

fn unknown_section_answer(page_id: &str, section: &str, paths: &[String]) -> String {
    let mut out = format!("No section '{section}' in document page '{page_id}'.");
    if paths.is_empty() {
        return out;
    }
    let mut list = paths
        .iter()
        .take(50)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > 50 {
        list.push_str(&format!(", and {} more", paths.len() - 50));
    }
    out.push_str(" Sections: ");
    out.push_str(&list);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn temp_ctx(tag: &str) -> (std::path::PathBuf, ToolCtx) {
        let dir = std::env::temp_dir().join(format!(
            "cairn-daemon-tools-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let ctx = ToolCtx::new(&dir.join("t.kg"), &dir, &dir.join(".knowledge"), false);
        (dir, ctx)
    }

    fn create_marker_store(path: &std::path::Path, value: &str) {
        let conn = cairn_store::conn::open_writable(path).expect("create store");
        conn.execute_batch(&format!(
            "CREATE TABLE marker (v TEXT); INSERT INTO marker VALUES ('{value}');"
        ))
        .expect("marker table");
    }

    fn probe_count(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_temp_master WHERE name = 'reuse_probe'",
            [],
            |r| r.get(0),
        )
        .expect("probe count")
    }

    #[test]
    fn writable_conn_carries_the_store_pragmas() {
        let (dir, ctx) = temp_ctx("conn");
        create_marker_store(&dir.join("t.kg"), "v");
        let conn = ctx.conn().expect("writable conn");
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .expect("journal_mode");
        let mmap: i64 = conn
            .query_row("PRAGMA mmap_size", [], |r| r.get(0))
            .expect("mmap_size");
        assert_eq!((journal.as_str(), mmap), ("wal", 268_435_456));
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conn_refuses_a_storeless_workspace_without_creating_the_store() {
        let (dir, ctx) = temp_ctx("storeless");
        let err = match ctx.conn() {
            Ok(_) => panic!("writable-flavored tools must refuse a storeless workspace"),
            Err(err) => err,
        };
        assert!(err.contains("not initialized"), "{err}");
        assert!(err.contains("cairn build"), "{err}");
        assert!(
            !dir.join("t.kg").exists(),
            "a tool call must not materialize an empty store that blocks the next boot"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequential_conns_reuse_one_connection() {
        let (dir, ctx) = temp_ctx("reuse");
        create_marker_store(&dir.join("t.kg"), "original");
        {
            let conn = ctx.conn().expect("first conn");
            conn.execute("CREATE TEMP TABLE reuse_probe (x)", [])
                .expect("probe");
            let marker: String = conn
                .query_row("SELECT v FROM marker", [], |r| r.get(0))
                .expect("marker");
            assert_eq!(marker, "original");
        }
        let conn = ctx.conn().expect("second conn");
        assert_eq!(
            probe_count(&conn),
            1,
            "sequential tool calls must reuse the parked connection"
        );
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_swap_invalidates_the_reused_connection() {
        let (dir, ctx) = temp_ctx("swap");
        let db = dir.join("t.kg");
        create_marker_store(&db, "original");
        let staged = cairn_store::swap::staging_path(&db);
        {
            let conn = ctx.conn().expect("pre-swap conn");
            conn.execute("CREATE TEMP TABLE reuse_probe (x)", [])
                .expect("probe");
        }
        {
            let conn = Connection::open(&staged).expect("staged store");
            conn.execute_batch(
                "CREATE TABLE marker (v TEXT); INSERT INTO marker VALUES ('rebuilt');",
            )
            .expect("staged marker");
        }
        cairn_store::swap::swap_db_file(&staged, &db).expect("swap");
        let conn = ctx.conn().expect("post-swap conn");
        let marker: String = conn
            .query_row("SELECT v FROM marker", [], |r| r.get(0))
            .expect("marker");
        assert_eq!(
            marker, "rebuilt",
            "a swapped store must be reopened, not served from the unlinked inode"
        );
        assert_eq!(
            probe_count(&conn),
            0,
            "the post-swap connection must be a fresh open"
        );
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
