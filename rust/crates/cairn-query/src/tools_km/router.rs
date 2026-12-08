//! Compass router: intent classification and layered graph, wiki, compass and memory reads.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_search::{is_fts_prefix_pattern, pattern_to_fts};

use super::bundle::{Bundle, count_sub};
use super::compass_module::is_promoted_memory;
use super::concept::Concept;
use super::knowledge_search::doc_visible;
use super::memory_search::search_memory;
use super::refs::escape_like;
use super::util::{BASE_STOP_WORDS, simple_tokenize, ys};

struct IntentPattern {
    re: Regex,
    intent: &'static str,
    layer: &'static str,
}

fn intent_patterns() -> &'static Vec<IntentPattern> {
    static PATTERNS: OnceLock<Vec<IntentPattern>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (
                r"\b(business rule|business policy)\b",
                "knowledge_lookup",
                "L5",
            ),
            (
                r"\b(impact of changing|affects which|what repos)\b",
                "knowledge_impact",
                "L5",
            ),
            (r"\b(requirement|epic)\b", "knowledge_lookup", "L5"),
            (r"\bpolicy\b", "knowledge_lookup", "L5"),
            (
                r"\b(where is|defined|find definition|definition of)\b",
                "definition_lookup",
                "L1",
            ),
            (
                r"\b(calls|callers|callees|who calls|invokes)\b",
                "call_graph",
                "L1",
            ),
            (
                r"\b(impact|breaks|what if i change|blast radius)\b",
                "impact_analysis",
                "L1",
            ),
            (
                r"\b(how does|how do|flow|process|works?)\b",
                "feature_understanding",
                "L2",
            ),
            (r"\b(pattern|architecture|design)\b", "architecture", "L2"),
            (
                r"\b(navigate|where do i start|guide|onboard)\b",
                "module_navigation",
                "L3",
            ),
            (
                r"\b(gotcha|trap|non-obvious|watch out|pitfall)\b",
                "non_obvious_gotchas",
                "L3",
            ),
            (
                r"\b(why did|decision|chose|rationale)\b",
                "past_decisions",
                "L4",
            ),
            (
                r"\b(mistake|error|wrong|forgot|bug we hit)\b",
                "common_mistakes",
                "L4",
            ),
        ]
        .into_iter()
        .map(|(p, intent, layer)| IntentPattern {
            re: Regex::new(p).expect("intent regex"),
            intent,
            layer,
        })
        .collect()
    })
}

/// Classify a natural-language query into `(intent, layer)`.
pub fn classify_intent(query: &str) -> (&'static str, &'static str) {
    let q_lower = query.to_lowercase();
    for p in intent_patterns() {
        if p.re.is_match(&q_lower) {
            return (p.intent, p.layer);
        }
    }
    ("complex", "ALL")
}

const CAMELCASE_STOP: &[&str] = &[
    "The", "How", "Why", "What", "When", "Where", "Layer", "Does", "Did", "Are", "Is",
];

fn router_stop_words() -> HashSet<String> {
    let mut set: HashSet<String> = BASE_STOP_WORDS.iter().map(|s| s.to_string()).collect();
    for w in ["handle", "handles", "handled", "handling"] {
        set.insert(w.to_string());
    }
    set
}

pub(super) fn extract_symbol_token(query: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b([A-Z][a-zA-Z0-9]{2,})\b").expect("camelcase regex"));
    for m in re.captures_iter(query) {
        let m = m[1].to_string();
        if !CAMELCASE_STOP.contains(&m.as_str()) {
            return m;
        }
    }
    String::new()
}

fn extract_query_tokens(query: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b([A-Z][a-zA-Z0-9]{2,})\b").expect("camelcase regex"));
    let stop = router_stop_words();
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_lower = HashSet::new();
    let q = query.trim();
    for m in re.captures_iter(q) {
        let m = m[1].to_string();
        if !CAMELCASE_STOP.contains(&m.as_str()) && !seen.contains(&m) {
            seen_lower.insert(m.to_lowercase());
            seen.insert(m.clone());
            tokens.push(m);
        }
    }
    for tok in simple_tokenize(q, Some(&stop)) {
        if !seen.contains(&tok) && !seen_lower.contains(&tok) {
            seen_lower.insert(tok.clone());
            seen.insert(tok.clone());
            tokens.push(tok);
        }
    }
    tokens
}

fn stem_token(token: &str) -> String {
    const TRANSFORMS: &[(&str, &str)] = &[
        ("ies", "y"),
        ("ied", "y"),
        ("ing", ""),
        ("tion", ""),
        ("ment", ""),
        ("ness", ""),
        ("able", ""),
        ("ible", ""),
        ("ful", ""),
        ("ous", ""),
    ];
    for (suffix, replacement) in TRANSFORMS {
        if let Some(stem) = token.strip_suffix(suffix) {
            let stem = format!("{stem}{replacement}");
            if stem.len() >= 3 {
                return stem;
            }
        }
    }
    if token.ends_with("es") && token.len() > 5 {
        return token[..token.len() - 2].to_string();
    }
    if token.ends_with('s') && token.len() > 4 {
        return token[..token.len() - 1].to_string();
    }
    if token.ends_with("ed") && token.len() > 5 {
        return token[..token.len() - 2].to_string();
    }
    String::new()
}

// --- router graph read (lexical + traversal subset the router needs) ---------------

struct SymbolRow {
    id: String,
    kind: String,
    name: String,
    file_path: String,
    line_start: Option<i64>,
    repo: String,
}

fn like_symbol_rows(
    conn: &Connection,
    pattern: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let mut sql_pattern: String = pattern
        .split('*')
        .map(|s| {
            s.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        })
        .collect::<Vec<_>>()
        .join("%");
    if !pattern.contains('*') {
        sql_pattern = format!("%{sql_pattern}%");
    }
    let mut stmt = conn.prepare(
        "SELECT s.*, f.path AS file_path, f.repo_id AS repo FROM symbols s \
         JOIN files f ON s.file_id = f.id WHERE s.name LIKE ? ESCAPE '\\' \
         ORDER BY s.name LIMIT ?",
    )?;
    let mapped = stmt.query_map(rusqlite::params![sql_pattern, limit], |row| {
        Ok(SymbolRow {
            id: row.get("id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            file_path: row.get("file_path")?,
            line_start: row.get("line_start")?,
            repo: row.get("repo")?,
        })
    })?;
    mapped.collect()
}

fn fts_symbol_rows(
    conn: &Connection,
    fts_query: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT s.*, f.path AS file_path, f.repo_id AS repo, bm25(symbols_fts) AS rank \
         FROM symbols_fts JOIN symbols s ON s.rowid = symbols_fts.rowid \
         JOIN files f ON s.file_id = f.id WHERE symbols_fts MATCH ? \
         ORDER BY rank LIMIT ?",
    )?;
    let mapped = stmt.query_map(rusqlite::params![fts_query, limit], |row| {
        Ok(SymbolRow {
            id: row.get("id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            file_path: row.get("file_path")?,
            line_start: row.get("line_start")?,
            repo: row.get("repo")?,
        })
    })?;
    mapped.collect()
}

/// Router-local `search_symbols` (BM25 FTS with the LIKE fallback + merge).
fn router_search_symbols(conn: &Connection, pattern: &str, limit: i64) -> Vec<SymbolRow> {
    let Some(fts_query) = pattern_to_fts(pattern) else {
        return like_symbol_rows(conn, pattern, limit).unwrap_or_default();
    };
    let mut rows = match fts_symbol_rows(conn, &fts_query, limit) {
        Ok(rows) => rows,
        Err(_) => return like_symbol_rows(conn, pattern, limit).unwrap_or_default(),
    };
    if !is_fts_prefix_pattern(pattern) && (rows.len() as i64) < limit {
        let mut seen: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
        if let Ok(extra) = like_symbol_rows(conn, pattern, limit) {
            for r in extra {
                let id = r.id.clone();
                if seen.insert(id) {
                    rows.push(r);
                    if rows.len() as i64 >= limit {
                        break;
                    }
                }
            }
        }
    }
    rows
}

struct EdgeRef {
    name: String,
    file_path: String,
    edge_line: Option<i64>,
}

fn router_callers(conn: &Connection, name: &str, limit: i64) -> Vec<EdgeRef> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT s.name AS caller_name, f.path AS file_path, e.line AS edge_line \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         WHERE e.target_id IN (SELECT id FROM symbols WHERE name = ?) \
         ORDER BY f.repo_id, f.path, e.line, s.name LIMIT ?",
    ) else {
        return Vec::new();
    };
    let mapped = stmt.query_map(rusqlite::params![name, limit], |row| {
        Ok(EdgeRef {
            name: row.get(0)?,
            file_path: row.get(1)?,
            edge_line: row.get(2)?,
        })
    });
    mapped.map_or_else(
        |_| Vec::new(),
        |rows| rows.collect::<Result<Vec<_>, _>>().unwrap_or_default(),
    )
}

fn router_callees(conn: &Connection, name: &str, limit: i64) -> Vec<EdgeRef> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(t.name, e.target_name) AS callee_name, f.path AS file_path, e.line AS edge_line \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         LEFT JOIN symbols t ON e.target_id = t.id \
         WHERE s.name = ? AND e.target_id IS NOT NULL \
         ORDER BY f.repo_id, f.path, e.line, COALESCE(t.name, e.target_name) LIMIT ?",
    ) else {
        return Vec::new();
    };
    let mapped = stmt.query_map(rusqlite::params![name, limit], |row| {
        Ok(EdgeRef {
            name: row.get(0)?,
            file_path: row.get(1)?,
            edge_line: row.get(2)?,
        })
    });
    mapped.map_or_else(
        |_| Vec::new(),
        |rows| rows.collect::<Result<Vec<_>, _>>().unwrap_or_default(),
    )
}

fn opt_or_none(v: &Option<i64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "None".into(),
    }
}

/// Hybrid graph query: multi-token BM25 + 1-hop graph expansion.
pub(super) fn query_graph(conn: &Connection, query: &str, token: &str) -> Yaml {
    let tokens = extract_query_tokens(query);
    if !tokens.is_empty() {
        return query_graph_hybrid(conn, &tokens);
    }
    let mut out = Hash::new();
    if !token.is_empty() {
        let defs = find_definition_rows(conn, token, 5).unwrap_or_default();
        let callers = router_callers(conn, token, 200);
        out.insert(
            ys("definition"),
            Yaml::Array(
                defs.iter()
                    .map(|d| {
                        Yaml::Hash({
                            let mut h = Hash::new();
                            h.insert(ys("name"), ys(&d.name));
                            h.insert(
                                ys("file"),
                                ys(format!("{}:{}", d.file_path, opt_or_none(&d.line_start))),
                            );
                            h.insert(ys("kind"), ys(&d.kind));
                            h
                        })
                    })
                    .collect(),
            ),
        );
        out.insert(ys("callers"), Yaml::Integer(callers.len() as i64));
    }
    Yaml::Hash(out)
}

fn find_definition_rows(
    conn: &Connection,
    name: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let sql = "SELECT s.*, f.path AS file_path, f.repo_id AS repo FROM symbols s \
               JOIN files f ON s.file_id = f.id";
    let map = |row: &rusqlite::Row<'_>| {
        Ok(SymbolRow {
            id: row.get("id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            file_path: row.get("file_path")?,
            line_start: row.get("line_start")?,
            repo: row.get("repo")?,
        })
    };
    let exact = {
        let mut stmt = conn.prepare(&format!("{sql} WHERE s.name = ? ORDER BY s.kind LIMIT ?"))?;
        stmt.query_map(rusqlite::params![name, limit], map)?
            .collect::<Result<Vec<_>, _>>()?
    };
    if !exact.is_empty() {
        return Ok(exact);
    }
    let qual = {
        let mut stmt = conn.prepare(&format!("{sql} WHERE s.qualified_name = ? LIMIT ?"))?;
        stmt.query_map(rusqlite::params![name, limit], map)?
            .collect::<Result<Vec<_>, _>>()?
    };
    if !qual.is_empty() {
        return Ok(qual);
    }
    let mut stmt = conn.prepare(&format!(
        "{sql} WHERE s.name LIKE ? ESCAPE '\\' ORDER BY s.kind LIMIT ?"
    ))?;
    stmt.query_map(
        rusqlite::params![format!("%{}%", escape_like(name)), limit],
        map,
    )?
    .collect()
}

fn query_graph_hybrid(conn: &Connection, tokens: &[String]) -> Yaml {
    let mut search_terms: Vec<String> = Vec::new();
    for tok in tokens {
        search_terms.push(tok.clone());
        let stemmed = stem_token(tok);
        if !stemmed.is_empty() && stemmed != *tok {
            search_terms.push(stemmed);
        }
    }
    let per_token_limit = i64::max(3, 10 / search_terms.len().max(1) as i64);

    // (kind, name, file, repo)
    let mut seeds: Vec<(String, String, String, String)> = Vec::new();
    let mut seen_ids = HashSet::new();
    for term in &search_terms {
        for r in router_search_symbols(conn, term, per_token_limit) {
            if !r.id.is_empty() {
                if seen_ids.contains(&r.id) {
                    continue;
                }
                seen_ids.insert(r.id.clone());
            }
            seeds.push((
                r.kind,
                r.name,
                format!("{}:{}", r.file_path, opt_or_none(&r.line_start)),
                r.repo,
            ));
        }
    }

    let mut callers_out: Vec<String> = Vec::new();
    let mut callees_out: Vec<String> = Vec::new();
    let mut seen_caller_keys: HashSet<(String, String, String, String)> = HashSet::new();
    let mut seen_callee_keys: HashSet<(String, String, String, String)> = HashSet::new();
    for (_kind, name, _file, _repo) in seeds.iter().take(5) {
        if name.is_empty() {
            continue;
        }
        for c in router_callers(conn, name, 5) {
            let key = (
                c.name.clone(),
                name.clone(),
                c.file_path.clone(),
                opt_or_none(&c.edge_line),
            );
            if seen_caller_keys.contains(&key) {
                continue;
            }
            seen_caller_keys.insert(key);
            callers_out.push(format!(
                "{} ({}:{})",
                c.name,
                c.file_path,
                opt_or_none(&c.edge_line)
            ));
        }
        for c in router_callees(conn, name, 5) {
            let key = (
                name.clone(),
                c.name.clone(),
                c.file_path.clone(),
                opt_or_none(&c.edge_line),
            );
            if seen_callee_keys.contains(&key) {
                continue;
            }
            seen_callee_keys.insert(key);
            callees_out.push(format!(
                "{} ({}:{})",
                c.name,
                c.file_path,
                opt_or_none(&c.edge_line)
            ));
        }
    }

    Yaml::Hash({
        let mut h = Hash::new();
        h.insert(
            ys("seeds"),
            Yaml::Array(
                seeds
                    .iter()
                    .map(|(kind, name, file, repo)| ys(format!("{kind} {name}  {file}  [{repo}]")))
                    .collect(),
            ),
        );
        h.insert(ys("seed_count"), Yaml::Integer(seeds.len() as i64));
        h.insert(
            ys("callers"),
            Yaml::Array(callers_out.iter().map(ys).collect()),
        );
        h.insert(
            ys("callees"),
            Yaml::Array(callees_out.iter().map(ys).collect()),
        );
        h.insert(
            ys("neighbor_count"),
            Yaml::Integer((callers_out.len() + callees_out.len()) as i64),
        );
        h
    })
}

fn score_concept_tokens(
    concept: &Concept,
    cid: &str,
    tokens: &[String],
    query_lower: &str,
) -> usize {
    let title = concept.title.as_deref().unwrap_or_default().to_lowercase();
    let desc = concept
        .description
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    let tags = concept.tags.join(" ").to_lowercase();
    let resource = concept
        .resource
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    let cid_lower = cid.to_lowercase();
    let body = concept.body.to_lowercase();
    if tokens.is_empty() {
        if query_lower.is_empty() {
            return 0;
        }
        return count_sub(&title, query_lower)
            + count_sub(&desc, query_lower)
            + count_sub(&tags, query_lower)
            + count_sub(&body, query_lower);
    }
    let mut score = 0;
    for tok in tokens {
        let t = tok.as_str();
        if title.contains(t) {
            score += 3;
        }
        if desc.contains(t) || tags.contains(t) || resource.contains(t) || cid_lower.contains(t) {
            score += 2;
        }
        if body.contains(t) {
            score += 1;
        }
    }
    score
}

pub(super) fn search_wiki(bundle: &Bundle, query: &str) -> Vec<String> {
    let tokens = simple_tokenize(query, None);
    let query_lower = query.to_lowercase();
    let mut scored: Vec<(usize, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("wiki/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if c.type_ != "Wiki-Article" && c.type_ != "Wiki-Feature" {
            continue;
        }
        let score = score_concept_tokens(&c, &cid, &tokens, &query_lower);
        if score > 0 {
            scored.push((score, c.title.unwrap_or_default()));
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().take(3).map(|(_, title)| title).collect()
}

pub(super) fn get_compass_titles(token: &str, query: &str, bundle: &Bundle) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    if !token.is_empty() {
        terms.push(token.to_ascii_lowercase());
    }
    for tok in simple_tokenize(query, None) {
        if !terms.contains(&tok) {
            terms.push(tok);
        }
    }
    if terms.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("compass/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        let cid_lower = cid.to_lowercase();
        let res_lower = c.resource.as_deref().unwrap_or_default().to_lowercase();
        let title_lower = c.title.as_deref().unwrap_or_default().to_lowercase();
        let tags_lower = c.tags.join(" ").to_lowercase();
        let score = terms
            .iter()
            .filter(|t| {
                let t = t.as_str();
                res_lower.contains(t)
                    || cid_lower.contains(t)
                    || title_lower.contains(t)
                    || tags_lower.contains(t)
            })
            .count();
        if score > 0 {
            scored.push((score, c.title.unwrap_or_default()));
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(_, title)| title).collect()
}

pub(super) fn route_memory_titles(conn: &Connection, bundle: &Bundle, query: &str) -> Vec<String> {
    let titles: Vec<String> = search_memory(conn, bundle, query, None, None, false, None)
        .unwrap_or_default()
        .into_iter()
        .take(3)
        .map(|c| c.title.unwrap_or_default())
        .collect();
    titles
}

pub(super) fn route_knowledge_titles(bundle: &Bundle, query: &str) -> Vec<String> {
    let tokens = simple_tokenize(query, None);
    let query_lower = query.to_lowercase();
    let mut scored: Vec<(usize, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("knowledge/")) {
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if !doc_visible(&c, false) {
            continue;
        }
        let score = score_concept_tokens(&c, &cid, &tokens, &query_lower);
        if score > 0 {
            scored.push((score, c.title.unwrap_or_default()));
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().take(5).map(|(_, title)| title).collect()
}

pub(super) fn layer_nonempty(v: &Yaml) -> bool {
    match v {
        Yaml::Hash(h) => {
            if let Some(Yaml::Integer(n)) = h.get(&ys("seed_count")) {
                return *n > 0;
            }
            h.values().any(layer_nonempty)
        }
        Yaml::Array(a) => !a.is_empty(),
        Yaml::String(s) => !s.is_empty(),
        Yaml::Integer(n) => *n != 0,
        Yaml::Real(x) => x.parse::<f64>().map(|v| v != 0.0).unwrap_or(true),
        Yaml::Boolean(b) => *b,
        Yaml::Null => false,
        // Alias/BadValue never appear in router-built payloads.
        _ => false,
    }
}
