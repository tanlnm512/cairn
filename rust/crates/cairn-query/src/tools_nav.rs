//! Navigation-family tools: `find_definition`, callers/callees, impact.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, ToSql};

pub use crate::graph::Precision;
use crate::graph::inferred::{InferredCall, callers_section, inferred_callers};
use crate::graph::inferred_impact::{
    InferredImpact, has_inferred_links, impact_section, inferred_impact,
};
use crate::graph::{CALLERS_LIMIT, STRUCTURAL_EDGE_KINDS, SymbolSet, callee_edges, caller_edges};

/// Cap on traversal depth in the recursive impact walk.
pub const MAX_TRAVERSAL_DEPTH: i64 = 100;

/// Definitions a name resolves to per neighbor or impact lookup; more marks the result capped.
pub const SEED_CAP: usize = 200;

/// Appended to a neighbor or definition listing that filled its cap.
const LIMIT_CAP_NOTE: &str = "  ... hit the limit cap; pass a higher limit for more.";

/// Fallback import-namespace -> repo map when no env/config override resolves.
pub const DEFAULT_REPO_NAMESPACES: &[(&str, &str)] = &[
    ("xyz.be.utils", "be-sdk"),
    ("xyz.be.customer.networking", "be-sdk"),
    ("xyz.be.customer.common", "be-sdk"),
    ("xyz.be.partner.common", "be-sdk"),
    ("xyz.be.common", "be-sdk"),
    ("xyz.be.networking", "be-sdk"),
    ("xyz.be.coreui", "be-core-ui"),
    ("xyz.be.newcoreui", "be-core-ui"),
    ("xyz.be.core_ui_v4", "be-core-ui"),
    ("xyz.be.core.ui", "be-core-ui"),
];

// --- shared helpers ----------------------------------------------------------

/// Clamp an LLM-supplied int to `[lo, hi]`.
pub fn clamp(value: i64, lo: i64, hi: i64) -> i64 {
    value.max(lo).min(hi)
}

fn prepend_banner(text: &str, banner: &str) -> String {
    if banner.is_empty() {
        text.to_string()
    } else {
        format!("{banner}\n{text}")
    }
}

/// `text` with a non-empty `section` below it, one blank line apart.
fn append_section(text: String, section: &str) -> String {
    if section.is_empty() {
        text
    } else {
        format!("{text}\n\n{section}")
    }
}

/// Render an optional SQL line the way an f-string renders `None`.
fn line_text(line: Option<i64>) -> String {
    line.map(|l| l.to_string())
        .unwrap_or_else(|| "None".to_string())
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

// --- find_definition ---------------------------------------------------------

/// One `find_definition` result row.
pub struct DefRow {
    pub id: String,
    pub file_id: String,
    pub kind: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub line_start: Option<i64>,
    pub line_end: Option<i64>,
    pub column_start: Option<i64>,
    pub column_end: Option<i64>,
    pub docstring: Option<String>,
    pub modifiers: Option<String>,
    pub file_path: String,
    pub repo: String,
}

fn def_rows(
    conn: &Connection,
    where_clause: &str,
    bind: &[&dyn ToSql],
) -> rusqlite::Result<Vec<DefRow>> {
    let sql = format!(
        "SELECT s.id AS id, s.file_id AS file_id, s.kind AS kind, s.name AS name, \
         s.qualified_name AS qualified_name, s.line_start AS line_start, \
         s.line_end AS line_end, s.column_start AS column_start, \
         s.column_end AS column_end, s.docstring AS docstring, \
         s.modifiers AS modifiers, \
         f.path AS file_path, f.repo_id AS repo \
         FROM symbols s JOIN files f ON s.file_id = f.id {where_clause}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(bind, |row| {
        Ok(DefRow {
            id: row.get("id")?,
            file_id: row.get("file_id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            qualified_name: row.get("qualified_name")?,
            line_start: row.get("line_start")?,
            line_end: row.get("line_end")?,
            column_start: row.get("column_start")?,
            column_end: row.get("column_end")?,
            docstring: row.get("docstring")?,
            modifiers: row.get("modifiers")?,
            file_path: row.get("file_path")?,
            repo: row.get("repo")?,
        })
    })?;
    rows.collect()
}

/// The rung of the definition ladder that answered a lookup.
#[derive(Debug, PartialEq, Eq)]
enum Rung {
    Exact,
    Qualified,
    Substring,
}

/// Resolve a symbol by exact name, then qualified name, then substring-LIKE.
pub fn find_definition(conn: &Connection, name: &str, limit: i64) -> rusqlite::Result<Vec<DefRow>> {
    Ok(find_definition_rung(conn, name, limit, true)?.0)
}

/// `find_definition` reporting the rung that matched (`None` when nothing
/// did); the substring rung runs only when `allow_substring` is set.
fn find_definition_rung(
    conn: &Connection,
    name: &str,
    limit: i64,
    allow_substring: bool,
) -> rusqlite::Result<(Vec<DefRow>, Option<Rung>)> {
    let exact = def_rows(
        conn,
        "WHERE s.name = ? ORDER BY s.kind LIMIT ?",
        &[&name, &limit],
    )?;
    if !exact.is_empty() {
        return Ok((exact, Some(Rung::Exact)));
    }
    let qual = def_rows(conn, "WHERE s.qualified_name = ? LIMIT ?", &[&name, &limit])?;
    if !qual.is_empty() {
        return Ok((qual, Some(Rung::Qualified)));
    }
    if !allow_substring {
        return Ok((Vec::new(), None));
    }
    let pattern = format!("%{}%", escape_like(name));
    let rows = def_rows(
        conn,
        "WHERE s.name LIKE ? ESCAPE '\\' ORDER BY s.kind LIMIT ?",
        &[&pattern, &limit],
    )?;
    let rung = if rows.is_empty() {
        None
    } else {
        Some(Rung::Substring)
    };
    Ok((rows, rung))
}

/// Render the `find_definition` prose response.
pub fn render_find_definition(
    name: &str,
    rows: &[DefRow],
    limit: i64,
    freshness_banner: &str,
) -> String {
    if rows.is_empty() {
        return prepend_banner(
            &format!(
                "No definition found for '{name}'. The name may be misspelled, \
                 ambiguous, or the symbol lives outside the indexed workspace. \
                 Try search(\"{name}\", mode=keyword) to find near matches."
            ),
            freshness_banner,
        );
    }
    let mut out: Vec<String> = Vec::with_capacity(rows.len() + 1);
    for r in rows {
        let qname = match r.qualified_name.as_deref() {
            Some(q) if !q.is_empty() => q.to_string(),
            _ => r.name.clone(),
        };
        out.push(format!(
            "{}:{}  {} {}  ({})",
            r.file_path,
            line_text(r.line_start),
            r.kind,
            qname,
            r.repo
        ));
    }
    if rows.len() as i64 >= limit {
        out.push(LIMIT_CAP_NOTE.to_string());
    }
    prepend_banner(&out.join("\n"), freshness_banner)
}

/// Tool-level `find_definition`: clamp, query, render.
pub fn find_definition_text(
    conn: &Connection,
    name: &str,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<String> {
    let limit = clamp(limit, 1, 1000);
    let rows = find_definition(conn, name, limit)?;
    Ok(render_find_definition(name, &rows, limit, freshness_banner))
}

// --- callers / callees -------------------------------------------------------

/// One caller edge row.
#[derive(Clone)]
pub struct CallerRow {
    pub caller_id: String,
    pub caller_name: String,
    pub caller_kind: String,
    pub file_path: String,
    pub repo: String,
    pub edge_line: Option<i64>,
    pub edge_column: Option<i64>,
    pub edge_kind: String,
    pub resolution: Option<String>,
}

/// One callee edge row; `resolved` mirrors a non-null `edges.target_id`.
pub struct CalleeRow {
    pub name: Option<String>,
    pub kind: String,
    pub resolved: bool,
    pub target_id: Option<String>,
    pub file_path: String,
    pub repo: String,
    pub edge_line: Option<i64>,
    pub edge_column: Option<i64>,
    pub edge_kind: String,
    pub resolution: Option<String>,
}

/// Edges of any kind whose target is one of `ids` (precise); the fuzzy leg
/// adds a `target_name` match. `ids` comes from the definition ladder upstream.
pub fn get_callers(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    kind: Option<&str>,
    ids: &[String],
) -> rusqlite::Result<Vec<CallerRow>> {
    get_callers_trusting(conn, name, fuzzy.into(), limit, kind, ids)
}

fn get_callers_trusting(
    conn: &Connection,
    name: &str,
    precision: Precision,
    limit: i64,
    kind: Option<&str>,
    ids: &[String],
) -> rusqlite::Result<Vec<CallerRow>> {
    let kinds: &[&str] = match kind {
        Some(ref k) => std::slice::from_ref(k),
        None => &[],
    };
    get_callers_kinds(conn, name, precision, limit, kinds, ids)
}

/// `get_callers` restricted to edges of `kinds` (any kind when empty).
fn get_callers_kinds(
    conn: &Connection,
    name: &str,
    precision: Precision,
    limit: i64,
    kinds: &[&str],
    ids: &[String],
) -> rusqlite::Result<Vec<CallerRow>> {
    let rows = caller_edges(
        conn,
        SymbolSet::Ids(ids),
        (precision == Precision::Fuzzy).then_some(name),
        kinds,
        limit,
        true,
        precision == Precision::Strict,
    )?;
    Ok(rows
        .into_iter()
        .map(|(r, edge_column)| CallerRow {
            caller_id: r.caller_id,
            caller_name: r.caller_name,
            caller_kind: r.caller_kind,
            file_path: r.file_path,
            repo: r.repo,
            edge_line: r.edge_line,
            edge_column,
            edge_kind: r.edge_kind,
            resolution: r.resolution,
        })
        .collect())
}

/// Edges of any kind whose source is one of `ids`, else the symbols named
/// `name` when `ids` is empty (fuzzy adds unresolved targets).
pub fn get_callees(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    kind: Option<&str>,
    ids: &[String],
) -> rusqlite::Result<Vec<CalleeRow>> {
    let source = if ids.is_empty() {
        SymbolSet::Named(name)
    } else {
        SymbolSet::Ids(ids)
    };
    let kinds: &[&str] = match kind {
        Some(ref k) => std::slice::from_ref(k),
        None => &[],
    };
    let rows = callee_edges(conn, source, fuzzy, kinds, limit, true)?;
    Ok(rows
        .into_iter()
        .map(|(r, edge_column)| CalleeRow {
            name: r.callee_name,
            kind: r.callee_kind,
            resolved: r.resolved.is_some(),
            target_id: r.resolved,
            file_path: r.file_path,
            repo: r.repo,
            edge_line: r.edge_line,
            edge_column,
            edge_kind: r.edge_kind,
            resolution: r.resolution,
        })
        .collect())
}

/// Shared precise-then-fuzzy neighbor query outcome.
pub struct NeighborData<T> {
    pub symbol: String,
    pub rows: Vec<T>,
    pub used_fallback: bool,
    pub explicit_fuzzy: bool,
    /// Edges pinned on name uniqueness alone were left out.
    pub strict: bool,
    pub hit_limit: bool,
    pub stale_banner: String,
    /// Calls that may reach the symbol through an interface or abstract class; callers only.
    pub inferred: Vec<InferredCall>,
}

fn neighbor_rows<T, F>(
    conn: &Connection,
    name: &str,
    precision: Precision,
    limit: i64,
    query: F,
    inferred_of: fn(&Connection, &[String]) -> rusqlite::Result<Vec<InferredCall>>,
    freshness_banner: &str,
) -> rusqlite::Result<NeighborData<T>>
where
    F: Fn(&Connection, &[String], Precision, i64) -> rusqlite::Result<Vec<T>>,
{
    let limit = clamp(limit, 1, 1000);
    // Seed the lookup through find_definition's ladder (exact name, then
    // qualified name, then substring) so qualified names resolve here too.
    let (definitions, _) = find_definition_rung(conn, name, SEED_CAP as i64 + 1, true)?;
    let seed_capped = definitions.len() > SEED_CAP;
    let ids: Vec<String> = definitions
        .into_iter()
        .take(SEED_CAP)
        .map(|d| d.id)
        .collect();
    let mut rows = query(conn, &ids, precision, limit)?;
    let inferred = inferred_of(conn, &ids)?;
    let no_answer = rows.is_empty() && inferred.is_empty();
    let mut used_fallback = false;
    if no_answer && precision == Precision::Precise {
        rows = query(conn, &ids, Precision::Fuzzy, limit)?;
        used_fallback = true;
    }
    let banner = if !freshness_banner.is_empty() {
        freshness_banner.to_string()
    } else if rows.is_empty() && inferred.is_empty() {
        String::new()
    } else {
        rebuild_banner(conn)
    };
    // hit_limit only makes sense on the precise path: after a fuzzy fallback a
    // higher limit would not surface more precise results. A capped seed
    // lookup limits every path.
    let hit_limit = seed_capped || (!used_fallback && rows.len() as i64 >= limit);
    Ok(NeighborData {
        symbol: name.to_string(),
        rows,
        used_fallback,
        explicit_fuzzy: precision == Precision::Fuzzy,
        strict: precision == Precision::Strict,
        hit_limit,
        stale_banner: banner,
        inferred,
    })
}

/// Structured core of `get_callers`.
pub fn callers_data(
    conn: &Connection,
    name: &str,
    precision: impl Into<Precision>,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<NeighborData<CallerRow>> {
    neighbor_rows(
        conn,
        name,
        precision.into(),
        limit,
        |conn, ids, precision, limit| get_callers_trusting(conn, name, precision, limit, None, ids),
        inferred_callers,
        freshness_banner,
    )
}

/// Structured core of `get_callees`.
pub fn callees_data(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<NeighborData<CalleeRow>> {
    neighbor_rows(
        conn,
        name,
        fuzzy.into(),
        limit,
        |conn, ids, precision, limit| {
            get_callees(conn, name, precision == Precision::Fuzzy, limit, None, ids)
        },
        |_, _| Ok(Vec::new()),
        freshness_banner,
    )
}

/// Render the structured callers result as the prose return.
pub fn render_callers(data: &NeighborData<CallerRow>) -> String {
    let scope = if data.strict {
        "strict: name-only matches left out"
    } else if data.explicit_fuzzy {
        "fuzzy only"
    } else {
        "checked precise and fuzzy"
    };
    if data.rows.is_empty() && data.inferred.is_empty() {
        let mut out = vec![format!("No callers found for '{}' ({scope}).", data.symbol)];
        if data.hit_limit {
            out.push(LIMIT_CAP_NOTE.to_string());
        }
        return out.join("\n");
    }
    let mut out = vec![callers_header(data)];
    for c in &data.rows {
        out.push(format!(
            "  {} {}  {}:{}  ({})",
            c.caller_kind,
            c.caller_name,
            c.file_path,
            line_text(c.edge_line),
            c.repo
        ));
    }
    if data.hit_limit {
        out.push(LIMIT_CAP_NOTE.to_string());
    }
    let text = append_section(out.join("\n"), &callers_section(&data.inferred));
    prepend_banner(&text, &data.stale_banner)
}

/// Render the structured callees result as the prose return.
pub fn render_callees(data: &NeighborData<CalleeRow>) -> String {
    let scope = if data.explicit_fuzzy {
        "fuzzy only"
    } else {
        "checked precise and fuzzy"
    };
    if data.rows.is_empty() {
        let mut out = vec![format!("No callees found for '{}' ({scope}).", data.symbol)];
        if data.hit_limit {
            out.push(LIMIT_CAP_NOTE.to_string());
        }
        return prepend_banner(&out.join("\n"), &data.stale_banner);
    }
    let mut out = vec![callees_header(data)];
    for c in &data.rows {
        let tag = if c.resolved { "" } else { " (unresolved)" };
        out.push(format!(
            "  {}{}  {}:{}",
            c.name.clone().unwrap_or_else(|| "None".to_string()),
            tag,
            c.file_path,
            line_text(c.edge_line)
        ));
    }
    if data.hit_limit {
        out.push(LIMIT_CAP_NOTE.to_string());
    }
    prepend_banner(&out.join("\n"), &data.stale_banner)
}

/// Tool-level `get_callers` prose return.
pub fn callers_text(
    conn: &Connection,
    name: &str,
    precision: impl Into<Precision>,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<String> {
    Ok(render_callers(&callers_data(
        conn,
        name,
        precision,
        limit,
        freshness_banner,
    )?))
}

/// Tool-level `get_callees` prose return.
pub fn callees_text(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<String> {
    Ok(render_callees(&callees_data(
        conn,
        name,
        fuzzy,
        limit,
        freshness_banner,
    )?))
}

/// Format the non-empty header line for `render_callers` and its compact variant.
fn callers_header(data: &NeighborData<CallerRow>) -> String {
    if data.rows.is_empty() {
        format!("No precise callers for '{}'.", data.symbol)
    } else if data.used_fallback {
        format!(
            "0 precise callers for '{}'; {} fuzzy candidates (name-match only \
             -- verify each against actual code before treating it as a real \
             caller):",
            data.symbol,
            data.rows.len()
        )
    } else {
        format!("{} callers of '{}':", data.rows.len(), data.symbol)
    }
}

/// Format the non-empty header line for `render_callees` and its compact variant.
fn callees_header(data: &NeighborData<CalleeRow>) -> String {
    if data.used_fallback {
        format!(
            "0 precise callees for '{}'; {} fuzzy candidates (includes \
             unresolved/external calls -- verify each before treating it as a \
             real callee):",
            data.symbol,
            data.rows.len()
        )
    } else {
        format!("{} callees of '{}':", data.rows.len(), data.symbol)
    }
}

/// Group neighbor rows under `[repo] file_path:` headers with optional limit notice and banner.
fn render_grouped_neighbors<'a, T, F>(
    header: String,
    rows: &'a [T],
    hit_limit: bool,
    stale_banner: &str,
    describe: F,
) -> String
where
    F: Fn(&'a T) -> ((&'a str, &'a str), String),
{
    let mut grouped: std::collections::BTreeMap<(&str, &str), Vec<String>> =
        std::collections::BTreeMap::new();
    for row in rows {
        let (key, line) = describe(row);
        grouped.entry(key).or_default().push(line);
    }
    let mut out = vec![header];
    for ((repo, file_path), items) in grouped {
        out.push(format!("[{repo}] {file_path}:"));
        out.extend(items);
    }
    if hit_limit {
        out.push(LIMIT_CAP_NOTE.to_string());
    }
    prepend_banner(&out.join("\n"), stale_banner)
}

/// Render `get_callers` rows grouped by `(repo, file_path)` for compact token output.
pub fn render_callers_compact(data: &NeighborData<CallerRow>) -> String {
    if data.rows.is_empty() {
        return render_callers(data);
    }
    let text = render_grouped_neighbors(
        callers_header(data),
        &data.rows,
        data.hit_limit,
        &data.stale_banner,
        |c| {
            (
                (&c.repo, &c.file_path),
                format!(
                    "  {} {} :{}",
                    c.caller_kind,
                    c.caller_name,
                    line_text(c.edge_line)
                ),
            )
        },
    );
    append_section(text, &callers_section(&data.inferred))
}

/// Render `get_callees` rows grouped by `(repo, file_path)` for compact token output.
pub fn render_callees_compact(data: &NeighborData<CalleeRow>) -> String {
    if data.rows.is_empty() {
        return render_callees(data);
    }
    render_grouped_neighbors(
        callees_header(data),
        &data.rows,
        data.hit_limit,
        &data.stale_banner,
        |c| {
            let tag = if c.resolved { "" } else { " (unresolved)" };
            (
                (&c.repo, &c.file_path),
                format!(
                    "  {}{} :{}",
                    c.name.as_deref().unwrap_or("None"),
                    tag,
                    line_text(c.edge_line)
                ),
            )
        },
    )
}

/// Tool-level `get_callers` grouped by file for compact token output.
pub fn callers_text_compact(
    conn: &Connection,
    name: &str,
    precision: impl Into<Precision>,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<String> {
    Ok(render_callers_compact(&callers_data(
        conn,
        name,
        precision,
        limit,
        freshness_banner,
    )?))
}

/// Tool-level `get_callees` grouped by file for compact token output.
pub fn callees_text_compact(
    conn: &Connection,
    name: &str,
    fuzzy: bool,
    limit: i64,
    freshness_banner: &str,
) -> rusqlite::Result<String> {
    Ok(render_callees_compact(&callees_data(
        conn,
        name,
        fuzzy,
        limit,
        freshness_banner,
    )?))
}

// --- rebuild banner ----------------------------------------------------------

/// The repositories an interrupted full build left marked `building`.
pub fn building_repos(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT DISTINCT repo_id FROM repo_build_state WHERE state = 'building'")
        .and_then(|mut stmt| {
            let mapped = stmt.query_map([], |r| r.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default()
}

/// Banner for repositories an interrupted full build left marked `building`; empty otherwise.
fn rebuild_banner(conn: &Connection) -> String {
    let building = building_repos(conn);
    if building.is_empty() {
        return String::new();
    }
    format!(
        "⚠ Rebuild in progress for repo(s) {} — results may be partial until the build completes. ",
        building.join(", ")
    )
}

// --- test-symbol detection ---------------------------------------------------

const TEST_PATH_PATTERNS: &[&str] = &[
    "/src/test/",
    "/src/androidTest/",
    "/test/",
    "/tests/",
    "/__tests__/",
    "/spec/",
    "Test.kt",
    "Test.java",
    "Tests.java",
    "_test.go",
    "_test.dart",
    "_test.py",
    ".spec.ts",
    ".spec.js",
    ".test.ts",
    ".test.js",
    "Test.swift",
    "Spec.swift",
];

const STRONG_TEST_PATH_PATTERNS: &[&str] = &[
    "/src/test/",
    "/src/androidTest/",
    "/test/",
    "/tests/",
    "/__tests__/",
    "/spec/",
    "_test.go",
    "_test.dart",
    "_test.py",
    ".spec.ts",
    ".spec.js",
    ".test.ts",
    ".test.js",
];

const TEST_NAME_SUFFIXES: &[&str] = &["Test", "Spec", "Tests", "Specs"];

fn posix_basename(file_path: &str) -> String {
    file_path
        .replace('\\', "/")
        .trim_end_matches('/')
        .split('/')
        .rfind(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Classify a symbol as a test; `Some` carries the detection method.
pub fn is_test_symbol(
    file_path: &str,
    symbol_name: &str,
    qualified_name: &str,
) -> Option<&'static str> {
    let test_basename = posix_basename(file_path).starts_with("test_");
    let mut path_hit = !file_path.is_empty()
        && (TEST_PATH_PATTERNS.iter().any(|p| file_path.contains(p)) || test_basename);
    if path_hit && file_path.contains("/src/main/") {
        let strong = STRONG_TEST_PATH_PATTERNS
            .iter()
            .any(|p| file_path.contains(p))
            || test_basename;
        if !strong {
            path_hit = false;
        }
    }
    let mut name_hit = false;
    if !symbol_name.is_empty() || !qualified_name.is_empty() {
        let final_seg = if qualified_name.is_empty() {
            String::new()
        } else {
            qualified_name
                .replace('/', ".")
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_string()
        };
        let probe = if !final_seg.is_empty() {
            final_seg
        } else if !symbol_name.is_empty() {
            symbol_name.to_string()
        } else {
            String::new()
        };
        name_hit = TEST_NAME_SUFFIXES.iter().any(|s| probe.ends_with(s));
    }
    if name_hit && !file_path.is_empty() && file_path.contains("/src/main/") && !path_hit {
        name_hit = false;
    }
    match (path_hit, name_hit) {
        (true, true) => Some("path+name"),
        (true, false) => Some("path"),
        (false, true) => Some("name"),
        (false, false) => None,
    }
}

// --- cross-repo dependents ---------------------------------------------------

/// One cross-repo dependent repo and its matching-import count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependent {
    pub repo: String,
    pub count: i64,
}

/// Distinct repos defining `name` (exact-first resolution), sorted.
pub fn definer_repos(conn: &Connection, name: &str) -> rusqlite::Result<Vec<String>> {
    let rows = find_definition(conn, name, 200)?;
    let mut repos: Vec<String> = Vec::new();
    for r in rows {
        if !r.repo.is_empty() && !repos.contains(&r.repo) {
            repos.push(r.repo);
        }
    }
    repos.sort();
    Ok(repos)
}

/// Repos whose imports resolve into `repo`'s namespaces, count-desc (stable).
pub fn cross_repo_dependents(
    conn: &Connection,
    repo: &str,
    namespaces: &[(&str, &str)],
) -> rusqlite::Result<Vec<Dependent>> {
    let my_namespaces: Vec<&str> = namespaces
        .iter()
        .filter(|(_ns, owner)| *owner == repo)
        .map(|(ns, _owner)| *ns)
        .collect();
    if my_namespaces.is_empty() {
        return Ok(Vec::new());
    }
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    for ns in &my_namespaces {
        clauses.push("(imported_path = ? OR substr(imported_path, 1, ?) = ?)".to_string());
        params.push((*ns).to_string());
        params.push((ns.len() + 1).to_string());
        params.push(format!("{ns}."));
    }
    let sql = format!(
        "SELECT imported_path, repo_id \
         FROM imports JOIN files ON imports.file_id = files.id \
         WHERE files.repo_id != ? AND ({})",
        clauses.join(" OR ")
    );
    let mut sbind: Vec<String> = vec![repo.to_string()];
    sbind.extend(params.iter().cloned());
    let bind: Vec<&dyn ToSql> = sbind.iter().map(|s| s as &dyn ToSql).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(bind.as_slice(), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out: Vec<Dependent> = Vec::new();
    for row in rows {
        let (_imported_path, dep_repo) = row?;
        match out.iter_mut().find(|d| d.repo == dep_repo) {
            Some(d) => d.count += 1,
            None => out.push(Dependent {
                repo: dep_repo,
                count: 1,
            }),
        }
    }
    out.sort_by_key(|d| std::cmp::Reverse(d.count));
    Ok(out)
}

/// Cross-repo dependents merged over every repo defining `name`, count-desc.
pub fn cross_repo_xref(
    conn: &Connection,
    name: &str,
    namespaces: &[(&str, &str)],
) -> rusqlite::Result<Vec<Dependent>> {
    let mut merged: Vec<Dependent> = Vec::new();
    for repo in definer_repos(conn, name)? {
        for d in cross_repo_dependents(conn, &repo, namespaces)? {
            match merged.iter_mut().find(|m| m.repo == d.repo) {
                Some(m) => m.count += d.count,
                None => merged.push(d),
            }
        }
    }
    merged.sort_by_key(|d| std::cmp::Reverse(d.count));
    Ok(merged)
}

// --- impact analysis ---------------------------------------------------------

/// One impacted symbol reached by the caller walk.
pub struct ImpactEntry {
    pub id: String,
    pub symbol: String,
    pub file: String,
    pub repo: String,
    pub depth: i64,
}

/// Recursive caller traversal outcome.
pub struct ImpactResult {
    pub impacted: Vec<ImpactEntry>,
    pub cycles: Vec<(String, i64)>,
    pub total: usize,
    pub truncated: bool,
    /// Distinct names of the definitions seeded through the substring rung;
    /// empty when the name resolved exactly or by qualified name.
    pub substring_seeds: Vec<String>,
    /// Definitions the walk started from.
    pub seed_ids: Vec<String>,
}

struct Dfs<'a> {
    conn: &'a Connection,
    allowed: &'static [&'static str],
    precision: Precision,
    /// Id-pinned mode: each hop resolves callers by the symbol's exact id.
    seeded: bool,
    max_depth: i64,
    limit: usize,
    min_depth: HashMap<String, i64>,
    result_index: HashMap<String, usize>,
    results: Vec<ImpactEntry>,
    on_path: HashSet<String>,
    cycles_seen: HashSet<String>,
    cycles: Vec<(String, i64)>,
    truncated: bool,
    /// Set when a caller hop or a hop's definition lookup filled its cap.
    hop_capped: bool,
    callers_memo: HashMap<String, Vec<CallerRow>>,
}

impl Dfs<'_> {
    /// Callers of `ids` through the allowed edge kinds, memoized under `key`.
    fn fetch_callers(&mut self, key: &str, name: &str, ids: &[String]) -> Vec<CallerRow> {
        if let Some(rows) = self.callers_memo.get(key) {
            return rows.clone();
        }
        let kinds = self.allowed;
        let mut rows = get_callers_kinds(
            self.conn,
            name,
            self.precision,
            CALLERS_LIMIT as i64 + 1,
            kinds,
            ids,
        )
        .unwrap_or_default();
        if rows.len() > CALLERS_LIMIT {
            self.hop_capped = true;
            rows.truncate(CALLERS_LIMIT);
        }
        self.callers_memo.insert(key.to_string(), rows.clone());
        rows
    }

    /// Callers of the symbol `sym_id` named `name`: by id when seeded, else of
    /// every definition named exactly or qualified `name`.
    fn hop_callers(&mut self, sym_id: Option<&str>, name: &str) -> Vec<CallerRow> {
        let Some(id) = sym_id.filter(|_| self.seeded) else {
            let (definitions, _) =
                find_definition_rung(self.conn, name, SEED_CAP as i64 + 1, false)
                    .unwrap_or_default();
            if definitions.len() > SEED_CAP {
                self.hop_capped = true;
            }
            let ids: Vec<String> = definitions
                .into_iter()
                .take(SEED_CAP)
                .map(|d| d.id)
                .collect();
            return self.fetch_callers(name, name, &ids);
        };
        self.fetch_callers(&format!("{id}\u{0}{name}"), name, &[id.to_string()])
    }

    fn record_caller(&mut self, c: &CallerRow, depth: i64) {
        let cid = c.caller_id.clone();
        match self.result_index.get(&cid) {
            None => {
                if self.results.len() >= self.limit {
                    self.truncated = true;
                    return;
                }
                self.results.push(ImpactEntry {
                    id: cid.clone(),
                    symbol: c.caller_name.clone(),
                    file: c.file_path.clone(),
                    repo: c.repo.clone(),
                    depth,
                });
                self.result_index
                    .insert(cid.clone(), self.results.len() - 1);
            }
            Some(&idx) => {
                if depth < self.results[idx].depth {
                    self.results[idx].depth = depth;
                }
            }
        }
        // Walk into the caller either way so back-edges surface as cycles.
        self.traverse(&cid, &c.caller_name, depth + 1);
    }

    fn traverse(&mut self, sym_id: &str, sym_name: &str, depth: i64) {
        if self.truncated || depth > self.max_depth {
            return;
        }
        if self.on_path.contains(sym_id) {
            if !self.cycles_seen.contains(sym_id) {
                self.cycles_seen.insert(sym_id.to_string());
                self.cycles.push((sym_name.to_string(), depth));
            }
            return;
        }
        if let Some(&prev) = self.min_depth.get(sym_id)
            && prev < depth
        {
            return;
        }
        self.min_depth.insert(sym_id.to_string(), depth - 1);
        self.on_path.insert(sym_id.to_string());
        let callers = self.hop_callers(Some(sym_id), sym_name);
        for c in &callers {
            self.record_caller(c, depth);
            if self.truncated {
                break;
            }
        }
        self.on_path.remove(sym_id);
    }
}

/// Recursive caller traversal over the structural edge kinds (precise by default).
/// Precise traversals under the closure depth take the precomputed
/// `transitive_edges` fast path; everything else walks the DFS.
pub fn impact_analysis(
    conn: &Connection,
    name: &str,
    max_depth: i64,
    precision: impl Into<Precision>,
    limit: i64,
    seed_id: Option<&str>,
) -> rusqlite::Result<ImpactResult> {
    let precision = precision.into();
    let max_depth = max_depth.min(MAX_TRAVERSAL_DEPTH);
    let limit = clamp(limit, 1, 1000);
    // Seeds: the pinned id, else the name's definitions — exact, qualified, or
    // (only when neither matched) substring matches, which the result reports.
    let (seed_ids, seed_capped, substring_seeds): (Vec<String>, bool, Vec<String>) = match seed_id {
        Some(id) => (vec![id.to_string()], false, Vec::new()),
        None => {
            let (rows, rung) = find_definition_rung(conn, name, SEED_CAP as i64 + 1, true)?;
            let capped = rows.len() > SEED_CAP;
            let mut seeds: Vec<String> = Vec::new();
            if rung == Some(Rung::Substring) {
                for d in &rows {
                    if !seeds.contains(&d.name) {
                        seeds.push(d.name.clone());
                    }
                }
            }
            (
                rows.into_iter().take(SEED_CAP).map(|d| d.id).collect(),
                capped,
                seeds,
            )
        }
    };
    if precision == Precision::Precise
        && seed_id.is_none()
        && max_depth < crate::graph::CLOSURE_MAX_DEPTH
        && crate::graph::closure_ready_for(conn, max_depth)
    {
        // One seeded traversal per resolved definition over the fresh closure
        // table; a caller reached from several seeds is listed once.
        let mut impacted: Vec<ImpactEntry> = Vec::new();
        let mut at: HashMap<(String, String, String), usize> = HashMap::new();
        let mut cycles: Vec<(String, i64)> = Vec::new();
        let mut truncated = seed_capped;
        let mut any = false;
        for id in &seed_ids {
            let Ok(fast) = crate::graph::impact_analysis_seeded(
                conn,
                name,
                id,
                max_depth,
                limit as usize,
                false,
            ) else {
                continue;
            };
            any = true;
            for e in fast.impacted {
                let key = (e.symbol.clone(), e.file.clone(), e.repo.clone());
                match at.get(&key) {
                    Some(&idx) => {
                        if e.depth < impacted[idx].depth {
                            impacted[idx].depth = e.depth;
                        }
                    }
                    None => {
                        at.insert(key, impacted.len());
                        impacted.push(ImpactEntry {
                            id: e.id,
                            symbol: e.symbol,
                            file: e.file,
                            repo: e.repo,
                            depth: e.depth,
                        });
                    }
                }
            }
            cycles.extend(fast.cycles);
            truncated |= fast.truncated;
        }
        if any {
            impacted.sort_by(|a, b| {
                a.depth
                    .cmp(&b.depth)
                    .then_with(|| a.symbol.cmp(&b.symbol))
                    .then_with(|| a.file.cmp(&b.file))
            });
            truncated |= impacted.len() > limit as usize;
            impacted.truncate(limit as usize);
            return Ok(ImpactResult {
                total: impacted.len(),
                impacted,
                cycles,
                truncated,
                substring_seeds,
                seed_ids,
            });
        }
    }
    let mut dfs = Dfs {
        conn,
        allowed: STRUCTURAL_EDGE_KINDS.as_slice(),
        precision,
        seeded: seed_id.is_some(),
        max_depth,
        limit: limit as usize,
        min_depth: HashMap::new(),
        result_index: HashMap::new(),
        results: Vec::new(),
        on_path: HashSet::new(),
        cycles_seen: HashSet::new(),
        cycles: Vec::new(),
        truncated: false,
        hop_capped: seed_capped,
        callers_memo: HashMap::new(),
    };

    // The entry name may resolve to several symbols; mark them all on-path so
    // the traversal never re-enters the seed.
    for id in &seed_ids {
        dfs.on_path.insert(id.clone());
    }
    let callers = dfs.fetch_callers(name, name, &seed_ids);
    for c in &callers {
        dfs.record_caller(c, 0);
        if dfs.truncated {
            break;
        }
    }
    Ok(ImpactResult {
        total: dfs.results.len(),
        truncated: dfs.truncated || dfs.hop_capped,
        impacted: dfs.results,
        cycles: dfs.cycles,
        substring_seeds,
        seed_ids,
    })
}

/// The inferred part of the impact answer `result` for `name`. Fuzzy guesses in `result` do not
/// change it; callers that a strict `result` dropped move here when an inferred link reaches them.
pub fn impact_inferred(
    conn: &Connection,
    name: &str,
    max_depth: i64,
    precision: impl Into<Precision>,
    limit: i64,
    result: &ImpactResult,
    include_tests: bool,
) -> rusqlite::Result<InferredImpact> {
    if !has_inferred_links(conn)? {
        return Ok(InferredImpact::default());
    }
    let ids = |entries: &[ImpactEntry]| entries.iter().map(|e| e.id.clone()).collect();
    let precision = precision.into();
    let precise_ids: HashSet<String> = if precision == Precision::Fuzzy {
        ids(&impact_analysis(conn, name, max_depth, false, limit, None)?.impacted)
    } else {
        ids(&result.impacted)
    };
    inferred_impact(
        conn,
        &result.seed_ids,
        &precise_ids,
        max_depth.min(MAX_TRAVERSAL_DEPTH),
        clamp(limit, 1, 1000) as usize,
        include_tests,
        precision,
    )
}

/// One affected test with how it was detected.
pub struct ImpactTest {
    pub symbol: String,
    pub file: String,
    pub repo: String,
    pub detection_method: String,
}

/// Impact entries classified as tests, in traversal order.
pub fn filter_tests(impacted: &[ImpactEntry]) -> Vec<ImpactTest> {
    impacted
        .iter()
        .filter_map(|r| {
            is_test_symbol(&r.file, &r.symbol, "").map(|detection_method| ImpactTest {
                symbol: r.symbol.clone(),
                file: r.file.clone(),
                repo: r.repo.clone(),
                detection_method: detection_method.to_string(),
            })
        })
        .collect()
}

/// Structured core of the live `impact_analysis` path.
pub struct ImpactData {
    pub symbol: String,
    pub total: usize,
    pub truncated: bool,
    pub substring_seeds: Vec<String>,
    pub fuzzy: bool,
    pub by_depth: Vec<(i64, usize)>,
    pub cycles: Vec<String>,
    pub affected_tests: Vec<ImpactTest>,
    pub cross_repo_dependents: Vec<Dependent>,
    pub stale_banner: String,
    pub inferred: InferredImpact,
}

/// Assemble the structured impact result from a traversal + cross-repo xref.
pub fn impact_data(
    result: &ImpactResult,
    cross_repo_dependents: Vec<Dependent>,
    name: &str,
    fuzzy: bool,
) -> ImpactData {
    let mut depths: Vec<i64> = result.impacted.iter().map(|r| r.depth).collect();
    depths.sort_unstable();
    depths.dedup();
    let by_depth: Vec<(i64, usize)> = depths
        .into_iter()
        .map(|d| (d, result.impacted.iter().filter(|r| r.depth == d).count()))
        .collect();
    ImpactData {
        symbol: name.to_string(),
        total: result.total,
        truncated: result.truncated,
        substring_seeds: result.substring_seeds.clone(),
        fuzzy,
        by_depth,
        cycles: result.cycles.iter().map(|(s, _d)| s.clone()).collect(),
        affected_tests: filter_tests(&result.impacted),
        cross_repo_dependents,
        stale_banner: String::new(),
        inferred: InferredImpact::default(),
    }
}

/// Render the structured impact result as the prose return.
pub fn render_impact(data: &ImpactData, limit: i64) -> String {
    let mut out = vec![format!(
        "Impact of '{}': {} total impacted symbols.",
        data.symbol, data.total
    )];
    if !data.substring_seeds.is_empty() {
        let shown = data
            .substring_seeds
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>();
        let more = data.substring_seeds.len().saturating_sub(shown.len());
        out.push(format!(
            "  (no exact or qualified definition named '{}'; seeded from {} substring \
             matches: {}{})",
            data.symbol,
            data.substring_seeds.len(),
            shown.join(", "),
            if more > 0 {
                format!(", +{more} more")
            } else {
                String::new()
            }
        ));
    }
    if data.truncated {
        out.push(format!(
            "  (traversal stopped early at a cap; pass a limit above {limit} or narrow the \
             query for the full count.)"
        ));
    }
    if !data.cycles.is_empty() {
        let cycles = data
            .cycles
            .iter()
            .map(|c| format!("'{c}'"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push(format!("Cycles: [{cycles}]"));
    }
    for (depth, count) in &data.by_depth {
        out.push(format!("  Depth {depth}: {count} callers"));
    }
    if !data.affected_tests.is_empty() {
        out.push(format!(
            "Affected tests ({} — run these to verify the change):",
            data.affected_tests.len()
        ));
        for t in data.affected_tests.iter().take(15) {
            out.push(format!(
                "  {}  {}  ({}, {})",
                t.symbol, t.file, t.repo, t.detection_method
            ));
        }
        if data.affected_tests.len() > 15 {
            out.push(format!("  ... and {} more", data.affected_tests.len() - 15));
        }
    }
    if data.total == 0 && !data.inferred.is_empty() {
        out.push("(0 precise within-repo callers.)".to_string());
    } else if data.total == 0 && !data.fuzzy {
        out.push(
            "(0 precise within-repo callers — run callers to see name matches before \
             concluding unused.)"
                .to_string(),
        );
    }
    if !data.cross_repo_dependents.is_empty() {
        let consumers = data
            .cross_repo_dependents
            .iter()
            .take(5)
            .map(|d| format!("{} (x{})", d.repo, d.count))
            .collect::<Vec<_>>()
            .join(", ");
        out.push(format!(
            "Cross-repo: {} repo(s) depend — {consumers}",
            data.cross_repo_dependents.len()
        ));
    }
    let text = append_section(out.join("\n"), &impact_section(&data.inferred));
    prepend_banner(&text, &data.stale_banner)
}

/// Tool-level `impact_analysis` prose return (live traversal, no cache path).
pub fn impact_analysis_text(
    conn: &Connection,
    name: &str,
    depth: i64,
    precision: impl Into<Precision>,
    limit: i64,
    freshness_banner: &str,
    namespaces: &[(&str, &str)],
) -> rusqlite::Result<String> {
    let precision = precision.into();
    let depth = clamp(depth, 1, 10);
    let limit = clamp(limit, 1, 1000);
    let result = impact_analysis(conn, name, depth, precision, limit, None)?;
    let dependents = cross_repo_xref(conn, name, namespaces)?;
    let mut data = impact_data(&result, dependents, name, precision != Precision::Precise);
    data.stale_banner = freshness_banner.to_string();
    data.inferred = impact_inferred(conn, name, depth, precision, limit, &result, true)?;
    Ok(render_impact(&data, limit))
}

#[cfg(test)]
mod tests;
