//! Flow-family tools: `explore`, `trace_flow`, `visualize_graph`, `cross_repo_deps`.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;

mod confirmed;
mod path_cache;
mod story;
mod story_entry;
mod story_gaps;
mod story_text;
mod terms;

pub use confirmed::{
    ConfirmedFlow, FlowSkill, Health, Recheck, confirmed_flows, flow_fingerprint, flow_skill,
    recheck,
};
pub use path_cache::{
    CachedAnswer, MATCH_THRESHOLD, Provenance, Recorded, count_cached_reuse, lookup_cached_answer,
    record_answer_text,
};
pub use story::{StoryFlow, StoryOptions, confirm_story_text, story_flow};
pub(crate) use terms::unknown_word_hint;
pub use terms::{Term, Translation, add_term, remove_term, terms, translate};

use crate::graph::inferred::{
    InferredCall, concerns_web_code, inferred_callees, inferred_callers, older_index_note,
};
use crate::graph::{
    cross_repo_deps, find_symbol_paths, get_callees, get_callers, get_deps_graph, get_impact_graph,
    get_module_graph, get_repo_graph, get_symbol_graph, lexical_search_symbols, resolve_namespaces,
    resolve_pattern_symbols, to_dot, to_json, to_mermaid, trace_flow,
};

/// Default source-reading budget for one explore call.
const EXPLORE_MAX_NODES: usize = 20;
const EXPLORE_MAX_SOURCE_LINES: usize = 400;

/// Options controlling `explore_text_with_options` output size and source inclusion.
#[derive(Debug, Clone, Copy)]
pub struct ExploreOptions {
    pub max_lines: usize,
    pub include_source: bool,
    pub budget_tokens: Option<usize>,
    /// Seed from an accepted path when one matches the query.
    pub cache: bool,
}

impl Default for ExploreOptions {
    fn default() -> Self {
        Self {
            max_lines: EXPLORE_MAX_SOURCE_LINES,
            include_source: true,
            budget_tokens: None,
            cache: true,
        }
    }
}
const EXPLORE_EDGE_LIMIT: i64 = 20;
const BLAST_TOP_CALLERS: usize = 5;
const CALL_PATH_SHOWN: usize = 20;
const BLAST_DEPTH: i64 = 2;

fn clamp(value: i64, lo: i64, hi: i64) -> i64 {
    value.max(lo).min(hi)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

// --- explore ----------------------------------------------------------------

/// One source-row tuple: (id, name, kind, line_start, line_end, file_path, repo).
type SourceRow = (
    String,
    String,
    String,
    Option<i64>,
    Option<i64>,
    String,
    String,
);

/// One per-file span group and its symbol tuples.
type FileSpans = (String, String, Vec<(String, String, String, i64, i64)>);

/// One deduped call-path row: (from, to, file_path, line, resolution).
type CallPathRow = (String, String, String, Option<i64>, Option<String>);

/// Verbatim source spans for the given symbol ids, grouped by file in
/// (path, line_start) order.
fn read_source_spans(
    conn: &Connection,
    workspace: &Path,
    symbol_ids: &HashSet<String>,
    budget: usize,
) -> Result<Vec<(String, Vec<SourceEntry>)>, rusqlite::Error> {
    if symbol_ids.is_empty() {
        return Ok(vec![]);
    }
    let ids: Vec<String> = symbol_ids.iter().cloned().collect();
    let ph = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT s.id, s.name, s.kind, s.line_start, s.line_end, \
         f.path AS file_path, f.repo_id AS repo \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.id IN ({ph}) \
         ORDER BY f.path, s.line_start"
    );
    let refs: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|i| i as &dyn rusqlite::ToSql).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows: Vec<SourceRow> = stmt
        .query_map(refs.as_slice(), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?
        .collect::<Result<_, _>>()?;

    // Group symbol metadata by (repo, file_path); each file opens at most once.
    let mut by_file: Vec<FileSpans> = Vec::new();
    let mut index: std::collections::HashMap<(String, String), usize> =
        std::collections::HashMap::new();
    for (id, name, kind, line_start, line_end, file_path, repo) in rows {
        let key = (repo.clone(), file_path.clone());
        let slot = match index.get(&key) {
            Some(&i) => i,
            None => {
                by_file.push((repo.clone(), file_path.clone(), Vec::new()));
                let slot = by_file.len() - 1;
                index.insert(key, slot);
                slot
            }
        };
        by_file[slot].2.push((
            id,
            name,
            kind,
            line_start.unwrap_or(0),
            line_end.unwrap_or(0),
        ));
    }

    let mut out: Vec<(String, Vec<SourceEntry>)> = Vec::new();
    let mut used = 0usize;
    for (repo, file_path, syms) in by_file {
        // Stored paths are repo-relative; single-repo stores resolve against
        // the workspace root (multi-repo resolution is a build-side concern).
        let abs_path = if Path::new(&file_path).is_absolute() {
            file_path.clone()
        } else {
            workspace.join(&file_path).to_string_lossy().to_string()
        };
        let _ = &repo;
        let Ok(all_lines) = std::fs::read_to_string(&abs_path) else {
            continue; // file deleted/moved since index — skip silently
        };
        let lines: Vec<&str> = all_lines.split_inclusive('\n').collect();
        let mut entries: Vec<SourceEntry> = Vec::new();
        for (_id, name, kind, ls, le) in syms {
            if ls < 1 || le < ls {
                continue;
            }
            let span: Vec<String> = lines
                .get((ls - 1) as usize..(le as usize).min(lines.len()))
                .unwrap_or(&[])
                .iter()
                .map(|l| l.trim_end_matches('\n').to_string())
                .collect();
            used += span.len();
            entries.push(SourceEntry {
                symbol: name,
                kind,
                line_start: ls,
                line_end: le,
                lines: span,
            });
        }
        if !entries.is_empty() {
            out.push((file_path, entries));
        }
        if used >= budget {
            break;
        }
    }
    Ok(out)
}

struct SourceEntry {
    symbol: String,
    kind: String,
    line_start: i64,
    line_end: i64,
    lines: Vec<String>,
}

/// `resolution` suffix shared by the call-path rows: `""` or `  [label]`.
fn resolution_suffix(resolution: &Option<String>) -> String {
    match resolution {
        Some(r) => {
            let label = if r.is_empty() { "unknown" } else { r.as_str() };
            format!("  [{label}]")
        }
        None => String::new(),
    }
}

/// One explore seed.
struct Seed {
    id: Option<String>,
    name: Option<String>,
}

/// Lexical seeds, widened with semantic hits when fusion is on or the lexical set is thin.
fn search_seeds(conn: &Connection, query: &str, translation: Option<&Translation>) -> Vec<Seed> {
    let mut patterns = translation.map(Translation::patterns).unwrap_or_default();
    patterns.push(query.to_string());
    let mut found: HashSet<String> = HashSet::new();
    let mut rows: Vec<_> = patterns
        .into_iter()
        .flat_map(|p| lexical_search_symbols(conn, &p, None, EXPLORE_MAX_NODES as i64))
        .filter(|r| found.insert(r.id.clone()))
        .collect();
    if let Some(translation) = translation {
        rows.sort_by_key(|row| std::cmp::Reverse(translation.coverage(&row.name)));
    }
    let mut seeds: Vec<Seed> = rows
        .into_iter()
        .take(EXPLORE_MAX_NODES)
        .map(|r| Seed {
            id: Some(r.id),
            name: Some(r.name),
        })
        .collect();

    // RRF fusion (or a thin FTS5 seed set) expands the seeds with semantic
    // hits before any downstream step.
    let env = crate::tools_search::semantic_env(None);
    if env.fusion_enabled || seeds.len() < 3 {
        let embed_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM embeddings WHERE model = ?",
                [&env.model],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if env.backend != crate::tools_search::EffectiveBackend::Unavailable && embed_count > 0 {
            let mut seen: HashSet<String> = seeds.iter().filter_map(|s| s.id.clone()).collect();
            for m in crate::tools_search::hybrid_symbols(conn, query, EXPLORE_MAX_NODES, 0.3, &env)
            {
                if seen.insert(m.id.clone()) {
                    seeds.push(Seed {
                        id: Some(m.id.clone()),
                        name: Some(m.name.clone()),
                    });
                }
            }
        }
    }
    seeds
}

/// An accepted path's symbols, in path order, as explore seeds.
fn cached_seeds(hit: &path_cache::Hit) -> Vec<Seed> {
    let mut seen: HashSet<String> = HashSet::new();
    hit.located
        .iter()
        .filter(|l| seen.insert(l.row.id.clone()))
        .take(EXPLORE_MAX_NODES)
        .map(|l| Seed {
            id: Some(l.row.id.clone()),
            name: Some(l.row.name.clone()),
        })
        .collect()
}

/// Inferred links into and out of the seeds; test implementations come last.
fn inferred_links(conn: &Connection, seeds: &[Seed]) -> rusqlite::Result<Vec<InferredCall>> {
    let seed_ids: Vec<String> = seeds.iter().filter_map(|s| s.id.clone()).collect();
    let mut links = inferred_callers(conn, &seed_ids)?;
    for id in &seed_ids {
        let outgoing = inferred_callees(conn, id)?;
        links.extend(
            outgoing
                .into_iter()
                .filter(|link| !seed_ids.contains(&link.target_id)),
        );
    }
    links.sort_by_key(|link| link.test);
    Ok(links)
}

fn inferred_block(links: &[InferredCall]) -> Vec<String> {
    if links.is_empty() {
        return Vec::new();
    }
    let total = links.len();
    let mut out = vec![format!("=== Inferred ({total}) ===")];
    for link in links.iter().take(CALL_PATH_SHOWN) {
        let test_mark = if link.test { "  [test]" } else { "" };
        out.push(format!(
            "  {}  <- may be called by  {}  ({}:{})  {}{test_mark}",
            link.member,
            link.caller_name,
            basename(&link.file_path),
            link.line,
            link.reason(),
        ));
    }
    if total > CALL_PATH_SHOWN {
        let hidden = total - CALL_PATH_SHOWN;
        out.push(format!("  ... and {hidden} more ({total} in total)"));
    }
    out.push(String::new());
    out
}

/// `explore`: source, call paths, inferred links, blast radius, dispatch, tribal memory;
/// `bundle`/`read_only`/`session_id` gate the tribal section.
pub fn explore_text_with_options(
    conn: &Connection,
    bundle: Option<&crate::tools_km::Bundle>,
    workspace: &Path,
    query: &str,
    read_only: bool,
    session_id: Option<&str>,
    opts: ExploreOptions,
) -> Result<String, rusqlite::Error> {
    let cached = if opts.cache {
        bundle.and_then(|b| path_cache::lookup_query(conn, b, workspace, query, !read_only))
    } else {
        None
    };
    let translation = match &cached {
        Some(_) => None,
        None => bundle.and_then(|b| translate(conn, b, query)),
    };
    let seeds: Vec<Seed> = match &cached {
        Some(hit) => cached_seeds(hit),
        None => search_seeds(conn, query, translation.as_ref()),
    };

    if seeds.is_empty() {
        let mut reply = format!(
            "No symbols matching '{query}'. Try a broader query or use search with mode=keyword."
        );
        if translation.is_none()
            && let Some(hint) = unknown_word_hint(conn, query)
        {
            reply.push('\n');
            reply.push_str(&hint);
        }
        return Ok(reply);
    }

    // --- 1-hop neighborhood per seed, deduped on (from, to, file, line) ------
    let mut neighbor_ids: HashSet<String> = HashSet::new();
    let mut callers_out: Vec<CallPathRow> = Vec::new();
    let mut callees_out: Vec<CallPathRow> = Vec::new();
    let mut seen_caller: HashSet<(String, String, String, Option<i64>)> = HashSet::new();
    let mut seen_callee: HashSet<(String, String, String, Option<i64>)> = HashSet::new();
    for seed in &seeds {
        let Some(name) = seed.name.clone() else {
            continue;
        };
        for c in get_callers(conn, &name, false, EXPLORE_EDGE_LIMIT, None)? {
            let key = (
                c.caller_name.clone(),
                name.clone(),
                c.file_path.clone(),
                c.edge_line,
            );
            if seen_caller.insert(key) {
                callers_out.push((
                    c.caller_name.clone(),
                    name.clone(),
                    c.file_path.clone(),
                    c.edge_line,
                    c.resolution.clone(),
                ));
                neighbor_ids.insert(c.caller_id.clone());
            }
        }
        for c in get_callees(conn, &name, false, EXPLORE_EDGE_LIMIT, None)? {
            let key = (
                name.clone(),
                c.callee_name.clone().unwrap_or_default(),
                c.file_path.clone(),
                c.edge_line,
            );
            if seen_callee.insert(key) {
                callees_out.push((
                    name.clone(),
                    c.callee_name.clone().unwrap_or_default(),
                    c.file_path.clone(),
                    c.edge_line,
                    c.resolution.clone(),
                ));
            }
        }
    }

    // --- source spans for seeds + neighbors ---------------------------------
    let effective_max_lines = match opts.budget_tokens {
        Some(budget) => {
            (budget.saturating_mul(4) / 80).clamp(5.min(opts.max_lines), opts.max_lines)
        }
        None => opts.max_lines,
    };
    let seed_ids: HashSet<String> = seeds.iter().filter_map(|s| s.id.clone()).collect();
    let files = if opts.include_source {
        read_source_spans(
            conn,
            workspace,
            &(seed_ids.union(&neighbor_ids).cloned().collect()),
            effective_max_lines,
        )?
    } else {
        Vec::new()
    };

    // --- blast radius per seed (shallow depth 2) -----------------------------
    let mut blast: Vec<(String, i64, Vec<String>, usize)> = Vec::new();
    for seed in &seeds {
        let Some(name) = seed.name.clone() else {
            continue;
        };
        let result = crate::graph::impact_analysis(conn, &name, BLAST_DEPTH, false, 500)?;
        let mut top: Vec<String> = Vec::new();
        let mut seen_top: HashSet<String> = HashSet::new();
        for entry in &result.impacted {
            if !entry.symbol.is_empty() && seen_top.insert(entry.symbol.clone()) {
                top.push(entry.symbol.clone());
            }
            if top.len() >= BLAST_TOP_CALLERS {
                break;
            }
        }
        let repos: Vec<String> = {
            let mut set: HashSet<String> = result
                .impacted
                .iter()
                .filter(|e| !e.repo.is_empty())
                .map(|e| e.repo.clone())
                .collect();
            let mut v: Vec<String> = set.drain().collect();
            v.sort();
            v
        };
        let repo_count = repos.len();
        // Seeds are keyed by name: duplicate names collapse
        // into one entry at the first insertion position.
        match blast.iter_mut().find(|(n, _, _, _)| *n == name) {
            Some(slot) => *slot = (name, result.total as i64, top, repo_count),
            None => blast.push((name, result.total as i64, top, repo_count)),
        }
    }

    // --- ambiguous dispatch hops for seed names ------------------------------
    let seed_names: Vec<String> = seeds.iter().filter_map(|s| s.name.clone()).collect();
    let dispatch_hops = ambiguous_dispatch(conn, &seed_names)?;

    // --- render ---------------------------------------------------------------
    let mut out: Vec<String> = Vec::new();
    out.push(format!("=== explore: \"{query}\" ==="));
    out.push(format!("{} symbol(s) matched.", seeds.len()));
    if let Some(translation) = &translation {
        out.push(translation.line());
    }
    if let Some(note) = older_index_note(conn)
        && concerns_web_code(conn, &seed_names)
    {
        out.push(note.to_string());
    }
    out.push(String::new());

    if !opts.include_source {
        out.push("=== Source (omitted: include_source=false) ===".to_string());
        out.push(String::new());
    } else {
        out.push(format!(
            "=== Source ({} file(s), {} line(s)) ===",
            files.len(),
            files
                .iter()
                .map(|(_, es)| es
                    .iter()
                    .map(|e| e.line_end - e.line_start + 1)
                    .sum::<i64>())
                .sum::<i64>()
        ));
    }
    if !files.is_empty() {
        for (file_path, entries) in &files {
            out.push(file_path.clone());
            for e in entries {
                out.push(format!(
                    "  [{} {}  lines {}-{}]",
                    e.kind, e.symbol, e.line_start, e.line_end
                ));
                let width = e.line_end.to_string().len();
                for (i, line) in e.lines.iter().enumerate() {
                    let lineno = e.line_start + i as i64;
                    out.push(format!("  {lineno:>width$}  {line}"));
                }
            }
            out.push(String::new());
        }
    } else if opts.include_source {
        out.push("  (source unavailable — files moved since index)".to_string());
        out.push(String::new());
    }

    out.push("=== Call paths ===".to_string());
    if !callers_out.is_empty() || !callees_out.is_empty() {
        for c in callers_out.iter().take(CALL_PATH_SHOWN) {
            let (from, to, file_path, line, resolution) = c;
            out.push(format!(
                "  {to}  <- called by  {from}  ({}:{}){}",
                basename(file_path),
                line.map(|l| l.to_string())
                    .unwrap_or_else(|| "None".to_string()),
                resolution_suffix(resolution),
            ));
        }
        for c in callees_out.iter().take(CALL_PATH_SHOWN) {
            let (from, to, file_path, line, resolution) = c;
            out.push(format!(
                "  {from}  -> calls  {to}  ({}:{}){}",
                basename(file_path),
                line.map(|l| l.to_string())
                    .unwrap_or_else(|| "None".to_string()),
                resolution_suffix(resolution),
            ));
        }
        if callers_out.len() > CALL_PATH_SHOWN {
            out.push(format!(
                "  ... and {} more caller edges",
                callers_out.len() - CALL_PATH_SHOWN
            ));
        }
        if callees_out.len() > CALL_PATH_SHOWN {
            out.push(format!(
                "  ... and {} more callee edges",
                callees_out.len() - CALL_PATH_SHOWN
            ));
        }
    } else {
        out.push("  (no resolved call edges among the matched symbols)".to_string());
    }
    out.push(String::new());

    out.extend(inferred_block(&inferred_links(conn, &seeds)?));

    out.push("=== Blast radius (depth 2) ===".to_string());
    if !blast.is_empty() {
        for (name, total, top, repo_count) in blast.iter().take(5) {
            let repos_str = if *repo_count > 0 {
                format!(", {repo_count} repo(s)")
            } else {
                String::new()
            };
            out.push(format!("  {name}: {total} caller(s){repos_str}"));
            if !top.is_empty() {
                out.push(format!(
                    "    top: {}",
                    top.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        }
    } else {
        out.push("  (no callers within depth 2)".to_string());
    }
    out.push(String::new());

    out.push("=== Ambiguous dispatch ===".to_string());
    if !dispatch_hops.is_empty() {
        for (target, candidates) in &dispatch_hops {
            out.push(format!(
                "  \"{target}\" could dispatch to: {}",
                candidates.join(", ")
            ));
        }
    } else {
        out.push("  (none — all call edges were precisely resolved)".to_string());
    }

    // Tribal memory renders its header even when the memory layer is absent.
    let tribal = if let Some(bundle) = bundle {
        crate::tools_km::search_memory(
            conn,
            bundle,
            &seed_names
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(" "),
            Some("tribal"),
            None,
            false,
            None,
        )
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let tribal: Vec<_> = tribal.into_iter().take(3).collect();
    if !read_only
        && let Some(bundle) = bundle
        && let Some(session_id) = session_id
    {
        let refs: Vec<(String, String)> = tribal
            .iter()
            .map(|c| {
                (
                    crate::tools_km::rel_cid(bundle, &c.concept_id),
                    query.to_string(),
                )
            })
            .collect();
        // Ref counting is analytics: a lock collision degrades to an
        // uncredited surface, never a failed tool call.
        crate::tools_km::record_references_batch(conn, &refs, session_id);
    }
    out.push(format!("=== Tribal memory ({}) ===", tribal.len()));
    if tribal.is_empty() {
        out.push("  (none)".to_string());
    } else {
        for c in &tribal {
            let mut title = c.title.clone().unwrap_or_else(|| {
                bundle.map_or_else(
                    || c.concept_id.clone(),
                    |b| crate::tools_km::rel_cid(b, &c.concept_id),
                )
            });
            let stance = c.ext_str("memory_stance").unwrap_or("");
            if !stance.is_empty() {
                title.push_str(&format!(", stance={stance}"));
                let peer = c.ext_str("memory_stance_peer").unwrap_or("");
                if stance == "contested" && !peer.is_empty() {
                    title.push_str(&format!(" (peer: {peer})"));
                }
            }
            out.push(format!("  {title}"));
            let apply_line = how_to_apply_line(&c.body)
                .or_else(|| c.description.as_deref().map(str::trim))
                .filter(|s| !s.is_empty());
            if let Some(apply) = apply_line {
                out.push(format!("    How to apply: {apply}"));
            }
        }
    }

    let mut rendered = out.join("\n");
    if let Some(hit) = &cached {
        rendered = format!("{}\n{rendered}", hit.provenance.line("cache=false"));
    }
    if let Some(budget) = opts.budget_tokens {
        let est = rendered.chars().count() / 4;
        rendered.push_str(&format!("\n[token budget: ~{est} / {budget} tokens]"));
    }
    Ok(rendered)
}

/// First `How to apply:` line's remainder, trimmed (the memory body contract).
fn how_to_apply_line(body: &str) -> Option<&str> {
    body.lines()
        .find_map(|line| line.strip_prefix("How to apply:"))
        .map(|rest| rest.trim())
        .filter(|rest| !rest.is_empty())
}

/// `resolution='ambiguous'` edges grouped by target.
fn ambiguous_dispatch(
    conn: &Connection,
    target_names: &[String],
) -> Result<Vec<(String, Vec<String>)>, rusqlite::Error> {
    let names: Vec<String> = target_names
        .iter()
        .filter(|t| !t.is_empty())
        .cloned()
        .collect();
    if names.is_empty() {
        return Ok(vec![]);
    }
    let ph = vec!["?"; names.len()].join(",");
    let sql = format!(
        "SELECT e.target_name AS target, \
         GROUP_CONCAT(DISTINCT s.name) AS candidates \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         WHERE e.resolution = 'ambiguous' \
           AND e.target_name IN ({ph}) \
         GROUP BY e.target_name \
         ORDER BY e.target_name"
    );
    let refs: Vec<&dyn rusqlite::ToSql> = names.iter().map(|n| n as &dyn rusqlite::ToSql).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows: Vec<(String, Option<String>)> = stmt
        .query_map(refs.as_slice(), |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (target, candidates) in rows {
        let cands: Vec<String> = candidates
            .unwrap_or_default()
            .split(',')
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect();
        if !cands.is_empty() {
            out.push((target, cands));
        }
    }
    Ok(out)
}

// --- trace_flow -------------------------------------------------------------

/// `trace_flow`: ordered chain, branch points, terminal calls, cycles.
pub fn trace_flow_text(
    conn: &Connection,
    entry: &str,
    max_depth: i64,
) -> Result<String, rusqlite::Error> {
    let flow = trace_flow(conn, entry, max_depth);
    if flow.total <= 1 {
        return Ok(format!("No outgoing calls traced from '{entry}'."));
    }
    let mut out: Vec<String> = Vec::new();
    if !flow.ambiguous_entry.is_empty() {
        out.push(format!(
            "Ambiguous entry '{}': {} same-named definitions — the first was traced. Candidates:",
            entry,
            flow.ambiguous_entry.len()
        ));
        for (repo, path, kind) in flow.ambiguous_entry.iter().take(8) {
            out.push(format!("  [{repo}] {path} ({kind})"));
        }
    }
    out.push(format!(
        "Traced {} step(s) from '{}' ({} branches, {} terminals):",
        flow.total,
        entry,
        flow.branches.len(),
        flow.leaves.len()
    ));
    for node in &flow.chain {
        let indent = "  ".repeat(node.depth.max(0) as usize);
        out.push(format!("{indent}- `{}` ({})", node.symbol, node.kind));
    }
    if !flow.branches.is_empty() {
        out.push("\nBranch points:".to_string());
        for (symbol, callees) in flow.branches.iter().take(8) {
            let shown: Vec<String> = callees.iter().take(4).map(|c| format!("`{c}`")).collect();
            out.push(format!("  `{symbol}` -> {}", shown.join(", ")));
        }
    }
    if !flow.leaves.is_empty() {
        let shown: Vec<String> = flow
            .leaves
            .iter()
            .take(8)
            .map(|l| format!("`{l}`"))
            .collect();
        out.push(format!("\nTerminal calls: {}", shown.join(", ")));
    }
    if !flow.cycles.is_empty() {
        let shown: Vec<String> = flow
            .cycles
            .iter()
            .take(3)
            .map(|(s, _)| format!("`{s}`"))
            .collect();
        out.push(format!("\nCyclic calls: {}", shown.join(", ")));
    }
    if flow.truncated {
        out.push("\n(trace truncated at node limit)".to_string());
    }
    Ok(out.join("\n"))
}

// --- path -------------------------------------------------------------------

/// `path`: shortest structural paths between two symbol patterns; fuzzy
/// follows ambiguous hops. The freshness banner is a daemon-layer integration
/// and is not part of this render.
#[allow(clippy::too_many_arguments)]
pub fn path_text(
    conn: &Connection,
    from_pattern: &str,
    to_pattern: &str,
    fuzzy: bool,
    max_depth: i64,
    limit: i64,
) -> Result<String, rusqlite::Error> {
    let max_depth = clamp(max_depth, 1, 10);
    let limit = clamp(limit, 1, 1000);
    let from_ids: HashSet<String> = resolve_pattern_symbols(conn, from_pattern)?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let to_ids: HashSet<String> = resolve_pattern_symbols(conn, to_pattern)?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let paths = find_symbol_paths(conn, &from_ids, &to_ids, fuzzy, max_depth)?;

    if from_ids.is_empty() || to_ids.is_empty() {
        let mut missing: Vec<String> = Vec::new();
        if from_ids.is_empty() {
            missing.push(format!("no symbols match from pattern '{from_pattern}'"));
        }
        if to_ids.is_empty() {
            missing.push(format!("no symbols match to pattern '{to_pattern}'"));
        }
        return Ok(missing.join("\n"));
    }
    if paths.is_empty() {
        return Ok(format!(
            "no path within {max_depth} hops from '{from_pattern}' to '{to_pattern}'"
        ));
    }
    let mut out: Vec<String> = Vec::new();
    for (i, symbol_path) in paths.iter().take(limit as usize).enumerate() {
        out.push(format!(
            "path {} ({from_pattern} -> {to_pattern}, {} hops):",
            i + 1,
            symbol_path.hops.len()
        ));
        for hop in &symbol_path.hops {
            let line = hop
                .line
                .map(|l| l.to_string())
                .unwrap_or_else(|| "?".to_string());
            out.push(format!(
                "  {}:{line} {} [{}]",
                hop.file, hop.symbol, hop.resolution
            ));
        }
    }
    Ok(out.join("\n"))
}

// --- visualize_graph --------------------------------------------------------

/// One visualize_graph query: scope plus its focal filters.
pub struct VizQuery<'a> {
    pub scope: &'a str,
    pub symbol: &'a str,
    pub module: &'a str,
    pub repo: &'a str,
    pub depth: i64,
    pub format: &'a str,
}

/// `visualize_graph`: a Mermaid/DOT/JSON diagram of a graph scope
/// (symbol|impact|module|repo|deps). JSON output stays banner-free.
pub fn visualize_graph_text(
    conn: &Connection,
    workspace: &Path,
    query: VizQuery<'_>,
) -> Result<String, rusqlite::Error> {
    let VizQuery {
        scope,
        symbol,
        module,
        repo,
        depth,
        format,
    } = query;
    let depth = clamp(depth, 1, 10);
    let graph = match scope {
        "symbol" => get_symbol_graph(conn, symbol)?,
        "impact" => get_impact_graph(conn, symbol, depth)?,
        "module" => get_module_graph(conn, module, false)?,
        "repo" => get_repo_graph(conn, repo)?,
        "deps" => {
            let namespaces = resolve_namespaces(
                workspace,
                crate::graph::repo_namespaces_env_raw().as_deref(),
            );
            get_deps_graph(conn, &namespaces)?
        }
        _ => {
            return Ok(format!(
                "Unknown scope '{scope}'. Available: symbol, impact, module, repo, deps"
            ));
        }
    };
    match format {
        "dot" => Ok(to_dot(&graph)),
        "json" => Ok(to_json(&graph)),
        _ => Ok(to_mermaid(&graph)),
    }
}

// --- cross_repo_deps --------------------------------------------------------

/// `cross_repo_deps`: what the repo depends on and what depends on it.
pub fn cross_repo_deps_text(
    conn: &Connection,
    workspace: &Path,
    repo: &str,
    limit: i64,
) -> Result<String, rusqlite::Error> {
    let limit = clamp(limit, 1, 1000);
    let namespaces = resolve_namespaces(
        workspace,
        crate::graph::repo_namespaces_env_raw().as_deref(),
    );
    let result = cross_repo_deps(conn, repo, &namespaces)?;
    let mut out: Vec<String> = Vec::new();
    out.push(format!("=== {repo} depends on ==="));
    let deps = &result.dependencies;
    if !deps.is_empty() {
        let take = (limit as usize).min(deps.len());
        for d in &deps[..take] {
            out.push(format!("  {} ({}) x{}", d.repo, d.evidence, d.count));
        }
        if deps.len() > limit as usize {
            out.push(format!("  ... and {} more", deps.len() - limit as usize));
        }
    } else {
        out.push("  (none)".to_string());
    }
    out.push(format!("=== Dependents of {repo} ==="));
    let dependents = &result.dependents;
    if !dependents.is_empty() {
        let take = (limit as usize).min(dependents.len());
        for d in &dependents[..take] {
            out.push(format!("  {} x{}", d.repo, d.count));
        }
        if dependents.len() > limit as usize {
            out.push(format!(
                "  ... and {} more",
                dependents.len() - limit as usize
            ));
        }
    } else {
        out.push("  (none)".to_string());
    }
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store holding the one symbol `needle_sym`, and its directory.
    fn needle_store(tag: &str) -> (std::path::PathBuf, Connection) {
        let dir = std::env::temp_dir().join(format!(
            "cairn-explore-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("knowledge/memory/tribal")).expect("dirs");
        let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("db");
        conn.execute(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.')",
            [],
        )
        .expect("repo");
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'a.py', 'python')",
            [],
        )
        .expect("file");
        conn.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES ('s1', 'f', 'needle_sym', 'needle_sym', 'function', 1, 2)",
            [],
        )
        .expect("sym");
        (dir, conn)
    }

    #[test]
    fn explore_reads_business_terms_and_says_how_to_add_a_missing_one() {
        let (dir, conn) = needle_store("terms");
        let bundle = crate::tools_km::Bundle::new(dir.join("knowledge"));
        let explore = |query: &str| {
            let opts = ExploreOptions::default();
            explore_text_with_options(&conn, Some(&bundle), &dir, query, true, None, opts)
                .expect("explore")
        };
        let missing = explore("gizmos");
        let term = Term {
            title: "Gizmo".to_string(),
            meaning: None,
            aliases: Vec::new(),
            code: "needle".to_string(),
        };
        add_term(&conn, &bundle, &term).expect("term");
        let found = explore("gizmos rules");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            missing.contains("cairn term add \"gizmos\" --code"),
            "{missing}"
        );
        assert!(found.contains("Terms used: gizmos = needle"), "{found}");
        assert!(found.contains("1 symbol(s) matched."), "{found}");
    }

    const SHOP: &str = "
        INSERT INTO files (id, repo_id, path, language) VALUES
            ('ts', 'r', 'src/service.ts', 'typescript'),
            ('repo', 'r', 'src/repo.ts', 'typescript'),
            ('spec', 'r', 'src/repo.spec.ts', 'typescript');
        INSERT INTO symbols (id, file_id, name, kind, line_start, line_end) VALUES
            ('create', 'ts', 'createOrder', 'method', 3, 5),
            ('Port', 'repo', 'OrderRepo', 'interface', 1, 1),
            ('Sql', 'repo', 'SqlOrderRepo', 'class', 2, 4),
            ('Sql.save', 'repo', 'save', 'method', 3, 3),
            ('Fake', 'spec', 'FakeOrderRepo', 'class', 1, 3),
            ('Fake.save', 'spec', 'save', 'method', 2, 2);
        INSERT INTO edges (id, source_id, target_id, target_name, kind) VALUES
            ('c1', 'Sql', 'Sql.save', 'save', 'contains'),
            ('c2', 'Fake', 'Fake.save', 'save', 'contains'),
            ('i1', 'Sql', 'Port', 'OrderRepo', 'implements');";

    fn explore_without_bundle(conn: &Connection, dir: &Path, query: &str) -> String {
        let opts = ExploreOptions::default();
        explore_text_with_options(conn, None, dir, query, true, None, opts).expect("explore")
    }

    #[test]
    fn explore_lists_inferred_links_in_their_own_block() {
        let (dir, conn) = needle_store("inferred");
        conn.execute_batch(SHOP).expect("shop");
        cairn_store::schema::create_type_links(&conn).expect("type links");
        let explore = |query: &str| explore_without_bundle(&conn, &dir, query);
        let without_links = explore("save");
        conn.execute_batch(
            "INSERT INTO inferred_links VALUES
                 ('create', 4, 10, 'save', 'Fake.save', 'Port', 'Fake'),
                 ('create', 4, 10, 'save', 'Sql.save', 'Port', 'Sql');",
        )
        .expect("links");
        let implementation = explore("save");
        let caller = explore("createOrder");
        for line in 5..25 {
            conn.execute(
                "INSERT INTO inferred_links VALUES
                     ('create', ?1, 10, 'save', 'Sql.save', 'Port', 'Sql')",
                [line],
            )
            .expect("link");
        }
        let cut = explore("save");
        let _ = std::fs::remove_dir_all(&dir);

        let block = "=== Inferred (2) ===\n\
            \x20 save  <- may be called by  createOrder  (service.ts:4)  \
            via OrderRepo, implemented by SqlOrderRepo\n\
            \x20 save  <- may be called by  createOrder  (service.ts:4)  \
            via OrderRepo, implemented by FakeOrderRepo  [test]\n\n";
        let in_place = format!("{block}=== Blast radius");
        assert!(implementation.contains(&in_place), "{implementation}");
        assert_eq!(implementation.replace(block, ""), without_links);
        assert!(caller.contains(&in_place), "{caller}");

        assert!(cut.contains("=== Inferred (22) ===\n"), "{cut}");
        assert_eq!(cut.matches("<- may be called by").count(), 20, "{cut}");
        assert!(
            cut.contains("\n  ... and 2 more (22 in total)\n\n=== Blast radius"),
            "{cut}"
        );
    }

    #[test]
    fn explore_notes_an_older_index_only_for_typescript_or_javascript() {
        let (dir, conn) = needle_store("older");
        conn.execute_batch(SHOP).expect("shop");
        let note = "This index has no routes or inferred links. Run `cairn index` to add them.";
        let notes = |query: &str| {
            explore_without_bundle(&conn, &dir, query)
                .matches(note)
                .count()
        };
        let (typescript, python) = (notes("save"), notes("needle_sym"));
        cairn_store::schema::create_type_links(&conn).expect("type links");
        let reindexed = notes("save");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((typescript, python, reindexed), (1, 0, 0));
    }

    #[test]
    fn explore_records_relative_memory_ref_paths() {
        let (dir, conn) = needle_store("relcid");
        std::fs::write(
            dir.join("knowledge/memory/tribal/note.md"),
            "---\ntitle: needle_sym quirk\ndescription: remember needle_sym\nmemory_tier: tribal\n---\n\nHow to apply: check needle_sym\n",
        )
        .expect("memory");

        let bundle = crate::tools_km::Bundle::new(dir.join("knowledge"));
        let out = explore_text_with_options(
            &conn,
            Some(&bundle),
            &dir,
            "needle_sym",
            false,
            Some("sess-1"),
            ExploreOptions::default(),
        )
        .expect("explore");
        assert!(out.contains("needle_sym quirk"), "{out}");

        let recorded: String = conn
            .query_row("SELECT memory_path FROM memory_refs LIMIT 1", [], |r| {
                r.get(0)
            })
            .expect("memory_ref row");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(recorded, "memory/tribal/note");
    }
}
