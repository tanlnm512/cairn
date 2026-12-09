//! Visualization query layer: gather nodes/edges by scope.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::Connection;
use serde_json::{Map, Value, json};

use super::cross_repo::cross_repo_deps;
use super::escape_like;
use super::impact::impact_analysis;

/// Callers/callees cap per focal row per direction.
const NEIGHBOR_CAP: usize = 30;
const SCOPE_CAP: usize = 50;
const SCOPE_EDGE_CAP: usize = 100;
const REPO_MAX_NODES: usize = 30;

/// A gathered graph: nodes, edges, and scope metadata.
pub type Graph = Value;

fn add_node(
    nodes: &mut Map<String, Value>,
    name: &str,
    kind: &str,
    file: Option<&str>,
    repo: Option<&str>,
) {
    if !name.is_empty() && !nodes.contains_key(name) {
        nodes.insert(
            name.to_string(),
            json!({
                "id": name, "kind": kind,
                "file": file, "repo": repo,
            }),
        );
    }
}

fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    s.chars().take(30).collect()
}

/// Flowchart statement keywords: an id that spells one gets the `n_` prefix.
const MERMAID_KEYWORDS: &[&str] = &[
    "end",
    "style",
    "class",
    "classDef",
    "click",
    "subgraph",
    "graph",
    "flowchart",
    "direction",
    "default",
    "linkStyle",
];

/// `sid` unchanged, or a non-colliding `n_`-prefixed form when it spells a
/// Mermaid statement keyword; `used` holds every id taken so far.
fn mermaid_id(sid: &str, used: &mut HashSet<String>) -> String {
    if !MERMAID_KEYWORDS.contains(&sid) {
        used.insert(sid.to_string());
        return sid.to_string();
    }
    let base = format!("n_{sid}");
    let mut candidate = base.clone();
    let mut i = 1;
    while used.contains(&candidate) {
        candidate = format!("{base}_{i}");
        i += 1;
    }
    used.insert(candidate.clone());
    candidate
}

/// Sanitized renderer ids keyed by node id; distinct nodes never share an id.
fn node_ids(nodes: &[Value]) -> BTreeMap<String, String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut safe = BTreeMap::new();
    for n in nodes {
        let id = n["id"].as_str().unwrap_or_default();
        let base = sanitize(id);
        let mut sid = base.clone();
        let mut i = 1;
        while used.contains(&sid) {
            let cut: String = base.chars().take(28).collect();
            sid = format!("{cut}_{i}");
            i += 1;
        }
        used.insert(sid.clone());
        safe.insert(id.to_string(), sid);
    }
    safe
}

fn esc(s: &str) -> String {
    s.replace('"', "\\\"")
}

fn mermaid_esc(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('|', "\\|")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('\n', " ")
}

fn shape_for_kind(kind: &str) -> &'static str {
    match kind {
        "class" | "property" => "[{}]",
        "interface" | "repo" => "[[{}]]",
        "enum" | "function" | "method" => "({})",
        "module" => "[{}/]",
        _ => "[{}]",
    }
}

/// Render a graph as a Mermaid flowchart.
pub fn to_mermaid(graph: &Graph) -> String {
    let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
    let edges = graph["edges"].as_array().cloned().unwrap_or_default();
    let scope = graph["metadata"]["scope"].as_str().unwrap_or("graph");
    let mut lines = vec![format!(
        "graph {}",
        if ["impact", "module", "repo"].contains(&scope) {
            "TB"
        } else {
            "LR"
        }
    )];
    let safe = node_ids(&nodes);
    let mut used: HashSet<String> = safe.values().cloned().collect();
    let mut mids = safe.clone();
    for (raw, sid) in &safe {
        mids.insert(raw.clone(), mermaid_id(sid, &mut used));
    }
    let mut mid = |raw: &str| {
        if let Some(mid) = mids.get(raw) {
            return mid.clone();
        }
        let mid = mermaid_id(&sanitize(raw), &mut used);
        mids.insert(raw.to_string(), mid.clone());
        mid
    };
    for n in &nodes {
        let id = n["id"].as_str().unwrap_or_default();
        let sid = mid(id);
        let label = mermaid_esc(id);
        let shape = shape_for_kind(n["kind"].as_str().unwrap_or_default());
        lines.push(format!("    {sid}{}", shape.replacen("{}", &label, 1)));
    }
    lines.push(String::new());
    for e in &edges {
        let source = e["source"].as_str().unwrap_or_default();
        let target = e["target"].as_str().unwrap_or_default();
        let s = mid(source);
        let t = mid(target);
        let label = e["label"].as_str().unwrap_or_default();
        let arrow = if label.is_empty() {
            " -->".to_string()
        } else {
            format!(" -->|\"{}\"|", mermaid_esc(label))
        };
        if !s.is_empty() && !t.is_empty() {
            lines.push(format!("    {s}{arrow}{t}"));
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// Render a graph as Graphviz DOT.
pub fn to_dot(graph: &Graph) -> String {
    let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
    let edges = graph["edges"].as_array().cloned().unwrap_or_default();
    let mut lines = vec![
        "digraph cairn {".to_string(),
        "    rankdir=LR;".to_string(),
        "    node [shape=box, style=rounded];".to_string(),
    ];
    let safe = node_ids(&nodes);
    for n in &nodes {
        let id = n["id"].as_str().unwrap_or_default();
        let sid = &safe[id];
        lines.push(format!("    {sid} [label=\"{}\"];", esc(id)));
    }
    for e in &edges {
        let source = e["source"].as_str().unwrap_or_default();
        let target = e["target"].as_str().unwrap_or_default();
        let s = safe
            .get(source)
            .cloned()
            .unwrap_or_else(|| sanitize(source));
        let t = safe
            .get(target)
            .cloned()
            .unwrap_or_else(|| sanitize(target));
        let label = e["label"].as_str().unwrap_or_default();
        let attr = if label.is_empty() {
            String::new()
        } else {
            format!(" [label=\"{}\"]", esc(label))
        };
        if !s.is_empty() && !t.is_empty() {
            lines.push(format!("    {s} -> {t}{attr};"));
        }
    }
    lines.push("}".to_string());
    format!("{}\n", lines.join("\n"))
}

/// Render a graph as pretty-printed JSON.
pub fn to_json(graph: &Graph) -> String {
    serde_json::to_string_pretty(graph).unwrap_or_default()
}

/// Wrap Mermaid output in an OKF-compatible markdown block (`viz --embed`).
pub fn viz_embed(graph: &Graph) -> String {
    let meta = &graph["metadata"];
    let focus = ["symbol", "module", "repo"]
        .iter()
        .find_map(|key| meta[*key].as_str())
        .unwrap_or("");
    let title = format!("{}: {}", meta["scope"].as_str().unwrap_or("graph"), focus);
    let ts = utc_today();
    let mut out = format!("## {title}\n\n```mermaid\n");
    out.push_str(to_mermaid(graph).trim_end());
    out.push_str("\n```\n\n");
    out.push_str(&format!("*Generated by `cairn viz` on {ts}*"));
    out.push('\n');
    out
}

/// One self-contained HTML document (the dashboard's local vis-network
/// viewer, the graph JSON, and the Mermaid source; no network assets).
/// `graph_json` is the compact-separators serialization of `graph`.
pub fn to_html(graph: &Graph, viewer_js: &str, graph_json: &str) -> String {
    let meta = &graph["metadata"];
    let focus = ["symbol", "module", "repo"]
        .iter()
        .find_map(|key| meta[*key].as_str())
        .unwrap_or("");
    let scope = meta["scope"].as_str().unwrap_or("graph");
    let title = if focus.is_empty() {
        format!("cairn viz — {scope}")
    } else {
        format!("cairn viz — {scope}: {focus}")
    };
    let html_title = html_escape(&title);
    let mermaid = to_mermaid(graph);
    let mut out = String::new();
    for line in [
        "<!doctype html>",
        "<html lang=\"en\">",
        "<head>",
        "<meta charset=\"utf-8\">",
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
    ] {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&format!("<title>{html_title}</title>\n"));
    out.push_str(&format!("<style>{HTML_CSS}</style>\n"));
    out.push_str("</head>\n<body>\n");
    out.push_str(&format!("<h1>{html_title}</h1>\n"));
    out.push_str("<div id=\"cairn-graph\" aria-label=\"Selected graph scope\"></div>\n");
    out.push_str("<details>\n<summary>Mermaid source</summary>\n");
    out.push_str(&format!(
        "<pre class=\"mermaid-source\">{}</pre>\n",
        html_text(&mermaid)
    ));
    out.push_str("</details>\n");
    out.push_str("<script type=\"application/json\" id=\"cairn-graph-data\">\n");
    out.push_str(&script_json(graph_json));
    out.push_str("\n</script>\n<script>\n");
    out.push_str(viewer_js);
    out.push_str("\n</script>\n");
    out.push_str(&format!("<script>{HTML_BOOTSTRAP}</script>\n"));
    out.push_str("</body>\n</html>\n");
    out
}

fn empty(scope: &str, name: &str) -> Graph {
    json!({
        "nodes": [], "edges": [],
        "metadata": {"scope": scope, "symbol": name, "node_count": 0, "edge_count": 0}
    })
}

fn query_rows<F, T>(
    conn: &Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
    map: F,
) -> Result<Vec<T>, rusqlite::Error>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
{
    conn.prepare(sql)?.query_map(params, map)?.collect()
}

/// A symbol + its immediate callers and callees.
pub fn get_symbol_graph(conn: &Connection, name: &str) -> Result<Graph, rusqlite::Error> {
    let mut nodes: Map<String, Value> = Map::new();
    let mut edges: Vec<Value> = Vec::new();

    let focal: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT s.name, s.kind, f.path, f.repo_id FROM symbols s \
             JOIN files f ON s.file_id = f.id WHERE s.name = ? LIMIT 1",
            rusqlite::params![name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })?;
    let Some((fname, fkind, fpath, frepo)) = focal else {
        return Ok(empty("symbol", name));
    };
    add_node(&mut nodes, &fname, &fkind, Some(&fpath), Some(&frepo));

    let mut truncated = false;
    let caller_sql = format!(
        "SELECT s.name AS caller, s.kind AS ckind, f.path, f.repo_id, e.kind AS ekind \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         WHERE e.target_id IN (SELECT id FROM symbols WHERE name = ?) \
         LIMIT {}",
        NEIGHBOR_CAP + 1
    );
    let mut callers = query_rows(conn, &caller_sql, &[&name], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    if callers.len() > NEIGHBOR_CAP {
        truncated = true;
        callers.truncate(NEIGHBOR_CAP);
    }
    for (caller, ckind, path, repo, ekind) in callers {
        add_node(&mut nodes, &caller, &ckind, Some(&path), Some(&repo));
        edges.push(json!({"source": caller, "target": name, "kind": ekind}));
    }

    let callee_sql = format!(
        "SELECT COALESCE(t.name, e.target_name) AS callee, t.kind, f.path, f.repo_id, \
         e.target_id AS resolved, e.kind AS ekind \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         LEFT JOIN symbols t ON e.target_id = t.id \
         LEFT JOIN files f ON t.file_id = f.id \
         WHERE s.name = ? \
         LIMIT {}",
        NEIGHBOR_CAP + 1
    );
    let mut callees = query_rows(conn, &callee_sql, &[&name], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    if callees.len() > NEIGHBOR_CAP {
        truncated = true;
        callees.truncate(NEIGHBOR_CAP);
    }
    for (callee, kind, path, repo, ekind) in callees {
        let Some(callee) = callee else { continue };
        if callee.is_empty() {
            continue;
        }
        add_node(
            &mut nodes,
            &callee,
            kind.as_deref().unwrap_or("external"),
            path.as_deref(),
            repo.as_deref(),
        );
        edges.push(json!({"source": name, "target": callee, "kind": ekind}));
    }

    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": edges,
        "metadata": {
            "scope": "symbol", "symbol": name,
            "node_count": nodes.len(), "edge_count": edges.len(),
            "truncated": truncated,
        }
    }))
}

fn is_vendored_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let file = normalized.rsplit('/').next().unwrap_or_default();
    if file.contains(".min.") {
        return true;
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    parts[..parts.len().saturating_sub(1)].iter().any(|p| {
        matches!(
            p.to_ascii_lowercase().as_str(),
            "vendor" | "dist" | "node_modules"
        )
    })
}

// The canonical classifier; viz keeps no local copy.
use crate::tools_nav::is_test_symbol as shared_is_test_symbol;

/// One curated scope: kept nodes, deduped internal edges, honest metadata.
type ScopeGraph = (Map<String, Value>, Vec<Value>, Value);

fn curated_scope_graph(
    conn: &Connection,
    include_tests: bool,
    path_filter: Option<&str>,
) -> Result<ScopeGraph, rusqlite::Error> {
    let where_clause = if path_filter.is_some() {
        "WHERE f.path LIKE ? ESCAPE '\\'"
    } else {
        ""
    };
    let sql = format!(
        "SELECT s.name, s.kind, f.path, f.repo_id, s.qualified_name, \
         (SELECT COUNT(*) FROM edges e WHERE e.target_id = s.id) + \
         (SELECT COUNT(*) FROM edges e WHERE e.source_id = s.id) AS degree \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         {where_clause} \
         ORDER BY degree DESC, s.name ASC"
    );
    let map = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    };
    let rows = match path_filter {
        Some(f) => query_rows(conn, &sql, &[&f], map)?,
        None => query_rows(conn, &sql, &[], map)?,
    };
    let mut nodes: Map<String, Value> = Map::new();
    let mut eligible = 0usize;
    let mut vendored_excluded = 0usize;
    for (name, kind, path, repo, qualified) in rows {
        if is_vendored_path(&path) {
            vendored_excluded += 1;
            continue;
        }
        if !include_tests
            && shared_is_test_symbol(&path, &name, qualified.as_deref().unwrap_or("")).is_some()
        {
            continue;
        }
        eligible += 1;
        if eligible > SCOPE_CAP {
            continue;
        }
        add_node(&mut nodes, &name, &kind, Some(&path), Some(&repo));
    }
    let (edges, edges_truncated) = internal_edges(conn, &nodes)?;
    let mut edge_kinds: Map<String, Value> = Map::new();
    for e in &edges {
        let k = e["kind"].as_str().unwrap_or_default().to_string();
        let count = edge_kinds.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
        edge_kinds.insert(k, Value::from(count));
    }
    let meta = json!({
        "node_count": nodes.len(),
        "edge_count": edges.len(),
        "edge_kinds": edge_kinds,
        "tests_included": include_tests,
        "truncated": eligible > SCOPE_CAP,
        "edges_truncated": edges_truncated,
        "vendored_excluded": vendored_excluded,
    });
    Ok((nodes, edges, meta))
}

fn internal_edges(
    conn: &Connection,
    nodes: &Map<String, Value>,
) -> Result<(Vec<Value>, bool), rusqlite::Error> {
    if nodes.is_empty() {
        return Ok((vec![], false));
    }
    let names: Vec<String> = nodes.keys().cloned().collect();
    let ph = vec!["?"; names.len()].join(",");
    let sql = format!(
        "SELECT s1.name AS src, COALESCE(s2.name, e.target_name) AS tgt, e.kind \
         FROM edges e JOIN symbols s1 ON e.source_id = s1.id \
         LEFT JOIN symbols s2 ON e.target_id = s2.id \
         WHERE s1.name IN ({ph}) \
         AND COALESCE(s2.name, e.target_name) IN ({ph}) \
         LIMIT {}",
        SCOPE_EDGE_CAP + 1
    );
    let refs: Vec<&dyn rusqlite::ToSql> = names
        .iter()
        .chain(names.iter())
        .map(|n| n as &dyn rusqlite::ToSql)
        .collect();
    let rows: Vec<(String, String, String)> = conn
        .prepare(&sql)?
        .query_map(refs.as_slice(), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let truncated = rows.len() > SCOPE_EDGE_CAP;
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    let mut edges = Vec::new();
    for (src, tgt, kind) in rows.into_iter().take(SCOPE_EDGE_CAP) {
        if nodes.contains_key(&tgt) && seen.insert((src.clone(), tgt.clone(), kind.clone())) {
            edges.push(json!({"source": src, "target": tgt, "kind": kind}));
        }
    }
    Ok((edges, truncated))
}

/// Symbols in a module plus internal edges, degree-ranked and curated.
pub fn get_module_graph(
    conn: &Connection,
    module: &str,
    include_tests: bool,
) -> Result<Graph, rusqlite::Error> {
    let filter = format!("%{}%", escape_like(module));
    let (nodes, edges, meta) = curated_scope_graph(conn, include_tests, Some(filter.as_str()))?;
    let mut metadata = Map::new();
    metadata.insert("scope".into(), Value::from("module"));
    metadata.insert("module".into(), Value::from(module));
    if let Value::Object(m) = meta {
        for (k, v) in m {
            metadata.insert(k, v);
        }
    }
    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": edges,
        "metadata": metadata,
    }))
}

fn callees_within(
    conn: &Connection,
    names: &[String],
) -> Result<HashMap<String, Vec<String>>, rusqlite::Error> {
    let mut callees: HashMap<String, Vec<String>> = HashMap::new();
    for chunk in names.chunks(200) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT DISTINCT s1.name AS src, COALESCE(s2.name, e.target_name) AS tgt \
             FROM edges e JOIN symbols s1 ON e.source_id = s1.id \
             LEFT JOIN symbols s2 ON e.target_id = s2.id \
             WHERE s1.name IN ({ph}) \
             AND COALESCE(s2.name, e.target_name) IN ({ph})"
        );
        let refs: Vec<&dyn rusqlite::ToSql> = chunk
            .iter()
            .chain(chunk.iter())
            .map(|n| n as &dyn rusqlite::ToSql)
            .collect();
        let rows: Vec<(String, String)> = conn
            .prepare(&sql)?
            .query_map(refs.as_slice(), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (src, tgt) in rows {
            callees.entry(src).or_default().push(tgt);
        }
    }
    Ok(callees)
}

/// Edge target for a depth>0 impact entry: its shallowest in-impact
/// callee, never itself.
fn parent_edge(
    entry: &str,
    entry_depth: i64,
    depths: &HashMap<String, i64>,
    callees: &HashMap<String, Vec<String>>,
    root: &str,
) -> String {
    let my_depth = depths.get(entry).copied().unwrap_or(entry_depth);
    let mut toward: Vec<(i64, String)> = Vec::new();
    let mut lateral: Vec<(i64, String)> = Vec::new();
    for callee in callees.get(entry).map(Vec::as_slice).unwrap_or(&[]) {
        if callee == entry {
            continue;
        }
        let Some(d) = depths.get(callee).copied() else {
            continue;
        };
        if d < my_depth {
            toward.push((d, callee.clone()));
        } else {
            lateral.push((d, callee.clone()));
        }
    }
    let pool = if !toward.is_empty() {
        &toward
    } else {
        &lateral
    };
    pool.iter()
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(_, n)| n.clone())
        .unwrap_or_else(|| root.to_string())
}

/// Recursive caller tree for impact analysis.
pub fn get_impact_graph(
    conn: &Connection,
    name: &str,
    max_depth: i64,
) -> Result<Graph, rusqlite::Error> {
    let result = impact_analysis(conn, name, max_depth, false, 500)?;
    let mut nodes: Map<String, Value> = Map::new();
    let mut edges: Vec<Value> = Vec::new();
    add_node(&mut nodes, name, "focus", Some(""), Some(""));
    let mut depths: HashMap<String, i64> = HashMap::from([(name.to_string(), 0)]);
    for entry in &result.impacted {
        match depths.get(&entry.symbol).copied() {
            Some(cur) if entry.depth >= cur => {}
            _ => {
                depths.insert(entry.symbol.clone(), entry.depth);
            }
        }
    }
    let all_names: Vec<String> = depths.keys().cloned().collect();
    let callees = callees_within(conn, &all_names)?;
    for entry in &result.impacted {
        add_node(
            &mut nodes,
            &entry.symbol,
            "caller",
            Some(&entry.file),
            Some(&entry.repo),
        );
        let target = if entry.depth == 0 {
            name.to_string()
        } else {
            parent_edge(&entry.symbol, entry.depth, &depths, &callees, name)
        };
        edges.push(json!({"source": entry.symbol, "target": target, "kind": "calls"}));
    }
    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": edges,
        "metadata": {
            "scope": "impact", "symbol": name, "depth": max_depth,
            "node_count": nodes.len(), "edge_count": edges.len(),
            "total": result.total, "truncated": result.truncated,
        }
    }))
}

fn group_by_top_level(
    conn: &Connection,
    repo: &str,
) -> Result<Vec<(String, i64)>, rusqlite::Error> {
    let repo_root: Option<String> = if repo.is_empty() {
        None
    } else {
        conn.query_row(
            "SELECT path FROM repos WHERE id = ?",
            rusqlite::params![repo],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })?
    };
    let sql = if repo.is_empty() {
        "SELECT f.path AS path, COUNT(s.id) AS symbols \
         FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
         GROUP BY f.id"
    } else {
        "SELECT f.path AS path, COUNT(s.id) AS symbols \
         FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
         WHERE f.repo_id = ? \
         GROUP BY f.id"
    };
    let map = |r: &rusqlite::Row<'_>| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?));
    let rows: Vec<(String, i64)> = if repo.is_empty() {
        query_rows(conn, sql, &[], map)?
    } else {
        query_rows(conn, sql, &[&repo], map)?
    };
    let mut buckets: HashMap<String, i64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for (mut p, count) in rows {
        if let Some(root) = &repo_root {
            let prefix = format!("{root}/");
            if p.starts_with(&prefix) {
                p = p[prefix.len()..].to_string();
            }
        }
        let parts: Vec<&str> = p.split('/').collect();
        let key = if parts.len() >= 4 {
            parts[..3].join("/")
        } else if parts.len() >= 2 {
            parts[..parts.len() - 1].join("/")
        } else {
            parts[0].to_string()
        };
        if !buckets.contains_key(&key) {
            order.push(key.clone());
        }
        *buckets.entry(key).or_insert(0) += count;
    }
    let mut out: Vec<(String, i64)> = order
        .into_iter()
        .map(|k| (k.clone(), buckets[&k]))
        .collect();
    out.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    Ok(out)
}

/// Module structure of a repo with symbol counts; empty `repo` buckets every repo.
pub fn get_repo_graph(conn: &Connection, repo: &str) -> Result<Graph, rusqlite::Error> {
    let buckets = group_by_top_level(conn, repo)?;
    let mut nodes: Map<String, Value> = Map::new();
    for (key, count) in buckets.iter().take(REPO_MAX_NODES) {
        let label = format!("{key} ({count})");
        add_node(&mut nodes, &label, "module", Some(""), Some(repo));
    }
    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": [],
        "metadata": {
            "scope": "repo", "repo": repo,
            "node_count": nodes.len(),
            "truncated": buckets.len() > REPO_MAX_NODES,
        }
    }))
}

/// The workspace's most-connected symbols as one canvas — the answer to
/// an empty focal name for the scopes that dispatch here.
pub fn get_symbol_overview(
    conn: &Connection,
    include_tests: bool,
    scope: &str,
) -> Result<Graph, rusqlite::Error> {
    let (nodes, edges, meta) = curated_scope_graph(conn, include_tests, None)?;
    let mut metadata = Map::new();
    metadata.insert("scope".into(), Value::from(scope));
    metadata.insert("focus".into(), Value::from(""));
    if let Value::Object(m) = meta {
        for (k, v) in m {
            metadata.insert(k, v);
        }
    }
    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": edges,
        "metadata": metadata,
    }))
}

/// Each requested symbol (all its same-name rows) + 1-hop callers/callees,
/// capped per row per direction; blank names yield an empty graph.
pub fn get_symbol_neighbors(conn: &Connection, names: &[String]) -> Result<Graph, rusqlite::Error> {
    let mut requested: Vec<String> = Vec::new();
    for name in names {
        let trimmed = name.trim();
        if !trimmed.is_empty() && !requested.iter().any(|n| n == trimmed) {
            requested.push(trimmed.to_string());
        }
    }
    let mut nodes: Map<String, Value> = Map::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut truncated = false;
    if !requested.is_empty() {
        let ph = vec!["?"; requested.len()].join(",");
        let refs: Vec<&dyn rusqlite::ToSql> = requested
            .iter()
            .map(|n| n as &dyn rusqlite::ToSql)
            .collect();
        let focal_rows: Vec<(String, String, String, String, String)> = query_rows(
            conn,
            &format!(
                "SELECT s.id AS sid, s.name, s.kind, f.path, f.repo_id \
                 FROM symbols s JOIN files f ON s.file_id = f.id \
                 WHERE s.name IN ({ph})"
            ),
            &refs,
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                ))
            },
        )?;
        for (sid, name, kind, path, repo) in focal_rows {
            add_node(&mut nodes, &name, &kind, Some(&path), Some(&repo));
            let caller_sql = format!(
                "SELECT s.name AS caller, s.kind AS ckind, f.path, f.repo_id, e.kind AS ekind \
                 FROM edges e JOIN symbols s ON e.source_id = s.id \
                 JOIN files f ON s.file_id = f.id \
                 WHERE e.target_id = ? LIMIT {}",
                NEIGHBOR_CAP + 1
            );
            let callers: Vec<(String, String, String, String, String)> =
                query_rows(conn, &caller_sql, &[&sid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?;
            let mut callers = callers;
            if callers.len() > NEIGHBOR_CAP {
                truncated = true;
                callers.truncate(NEIGHBOR_CAP);
            }
            for (caller, ckind, path, repo, ekind) in callers {
                add_node(&mut nodes, &caller, &ckind, Some(&path), Some(&repo));
                edges.push(json!({"source": caller, "target": name, "kind": ekind}));
            }
            let callee_sql = format!(
                "SELECT COALESCE(t.name, e.target_name) AS callee, t.kind, f.path, f.repo_id, \
                 e.kind AS ekind \
                 FROM edges e LEFT JOIN symbols t ON e.target_id = t.id \
                 LEFT JOIN files f ON t.file_id = f.id \
                 WHERE e.source_id = ? LIMIT {}",
                NEIGHBOR_CAP + 1
            );
            type CalleeRow = (
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                String,
            );
            let callees: Vec<CalleeRow> = query_rows(conn, &callee_sql, &[&sid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            let mut callees = callees;
            if callees.len() > NEIGHBOR_CAP {
                truncated = true;
                callees.truncate(NEIGHBOR_CAP);
            }
            for (callee, kind, path, repo, ekind) in callees {
                let Some(callee) = callee else { continue };
                add_node(
                    &mut nodes,
                    &callee,
                    kind.as_deref().unwrap_or("external"),
                    path.as_deref(),
                    repo.as_deref(),
                );
                edges.push(json!({"source": name, "target": callee, "kind": ekind}));
            }
        }
    }
    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": edges,
        "metadata": {
            "scope": "neighbors", "requested": requested,
            "node_count": nodes.len(), "edge_count": edges.len(),
            "truncated": truncated,
        }
    }))
}

/// Cross-repo dependency map over a resolved namespace map.
pub fn get_deps_graph(
    conn: &Connection,
    namespaces: &[(String, String)],
) -> Result<Graph, rusqlite::Error> {
    let repos: Vec<String> = query_rows(conn, "SELECT id FROM repos", &[], |r| r.get(0))?;
    let mut nodes: Map<String, Value> = Map::new();
    let mut edges: Vec<Value> = Vec::new();
    for repo in &repos {
        add_node(&mut nodes, repo, "repo", Some(""), Some(repo));
        let deps = cross_repo_deps(conn, repo, namespaces)?;
        for d in &deps.dependencies {
            edges.push(json!({
                "source": repo, "target": d.repo, "kind": "depends",
                "label": d.evidence,
            }));
        }
    }
    Ok(json!({
        "nodes": nodes.values().cloned().collect::<Vec<_>>(),
        "edges": edges,
        "metadata": {"scope": "deps", "node_count": nodes.len(), "edge_count": edges.len()},
    }))
}

const HTML_CSS: &str = "\n:root { color-scheme: light dark; }\nbody { margin: 0; padding: 1rem; font: 14px/1.5 system-ui, sans-serif; }\n#cairn-graph { height: 75vh; border: 1px solid #888; border-radius: 8px; }\ndetails { margin-top: 1rem; }\npre { overflow-x: auto; padding: 0.75rem; border: 1px solid #888; border-radius: 8px; }\n";

const HTML_BOOTSTRAP: &str = "\n(function () {\n  var payload = JSON.parse(\n    document.getElementById(\"cairn-graph-data\").textContent\n  );\n  var nodes = payload.nodes.map(function (n) {\n    var tip = n.kind ? n.id + \" (\" + n.kind + \")\" : n.id;\n    return { id: n.id, label: n.id, title: tip };\n  });\n  var edges = payload.edges\n    .filter(function (e) { return e.source && e.target; })\n    .map(function (e) {\n      return {\n        from: e.source,\n        to: e.target,\n        label: e.label || e.kind || undefined,\n        arrows: \"to\",\n      };\n    });\n  new vis.Network(\n    document.getElementById(\"cairn-graph\"),\n    { nodes: nodes, edges: edges },\n    { interaction: { hover: true } }\n  );\n})();\n";

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// Escape for an HTML text node while keeping `-->` readable.
fn html_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// The pre-serialized graph JSON escaped for a `<script>` element.
fn script_json(graph_json: &str) -> String {
    graph_json.replace('<', "\\u003c")
}

fn utc_today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0);
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
