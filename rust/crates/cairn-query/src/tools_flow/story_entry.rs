//! Entry candidates for a story: route registrations and uncalled functions, ranked by story concepts.

use std::collections::{HashMap, HashSet};

use cairn_store::schema::has_type_links;
use rusqlite::Connection;

use super::story::Sources;
use super::story_text::{ParsedStory, Vocabulary, concepts};
use crate::graph::inferred::{StoredRoute, stored_routes};
use crate::graph::{SymbolRow, find_definition_by_id, trace_flow_opts};

const ROUTE_VERBS: [&str; 9] = [
    "get", "post", "put", "patch", "delete", "del", "head", "options", "all",
];
/// Functions kept for flow scoring after the name-only pass.
const NAMED_POOL: usize = 40;
/// Stored routes kept for flow scoring, because each one costs a trace.
const ROUTE_POOL: usize = 200;
/// A function something in the store calls is a step of a longer flow before it is an entry.
const CALLED_FACTOR: f64 = 0.5;
const TEST_MARKERS: [&str; 5] = ["#[test]", "#[tokio::test", "@Test", "@pytest", "#[rstest"];
const SCAN_DEPTH: i64 = 4;
const REGISTRATION_LINES: usize = 6;
const HEAD_BOOST: f64 = 2.0;
const VERB_BONUS: f64 = 1.5;
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

/// One `router.<verb>("/path", ...handlers)` registration, or one stored route, which its handler
/// owns.
#[derive(Debug, Clone)]
pub(crate) struct Route {
    pub verb: String,
    pub path: String,
    pub line: i64,
    pub text: Vec<String>,
    pub owner: SymbolRow,
    pub handlers: Vec<SymbolRow>,
}

#[derive(Debug, Clone)]
pub(crate) enum Entry {
    Route(Route),
    Symbol(SymbolRow),
}

#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub id: String,
    pub entry: Entry,
    pub score: f64,
    pub matched: Vec<String>,
}

impl Candidate {
    pub fn symbol(row: SymbolRow) -> Self {
        Self {
            id: row.id.clone(),
            entry: Entry::Symbol(row),
            score: 0.0,
            matched: Vec::new(),
        }
    }

    pub fn label(&self) -> String {
        match &self.entry {
            Entry::Route(route) => {
                let names: Vec<&str> = route.handlers.iter().map(|h| h.name.as_str()).collect();
                format!("{} {} -> {}", route.verb, route.path, names.join(", "))
            }
            Entry::Symbol(row) => row.name.clone(),
        }
    }

    /// The symbol the flow is traced from: a route's last handler, or the symbol itself.
    pub fn target(&self) -> Option<&SymbolRow> {
        match &self.entry {
            Entry::Route(route) => route.handlers.last(),
            Entry::Symbol(row) => Some(row),
        }
    }

    pub fn at(&self) -> String {
        match &self.entry {
            Entry::Route(route) => format!("{}:{}", route.owner.file_path, route.line),
            Entry::Symbol(row) => format!("{}:{}", row.file_path, row.line_start.unwrap_or(0)),
        }
    }

    fn head_text(&self) -> String {
        match &self.entry {
            Entry::Route(route) => {
                let names: Vec<&str> = route.handlers.iter().map(|h| h.name.as_str()).collect();
                format!("{} {}", route.path, names.join(" "))
            }
            Entry::Symbol(row) => row.name.clone(),
        }
    }
}

fn split_top_level(args: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let (mut depth, mut quote) = (0usize, None::<char>);
    for ch in args.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' | '`' => quote = Some(ch),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    parts.push(String::new());
                    continue;
                }
                _ => {}
            }
        }
        if let Some(last) = parts.last_mut() {
            last.push(ch);
        }
    }
    parts
}

fn string_literal(arg: &str) -> Option<String> {
    let arg = arg.trim();
    let quote = arg
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))?;
    (arg.len() >= 2 && arg.ends_with(quote)).then(|| arg[1..arg.len() - 1].to_string())
}

fn identifier(arg: &str) -> Option<String> {
    let arg = arg.trim();
    let valid = arg
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
        && arg.chars().next().is_some_and(|c| !c.is_ascii_digit());
    let last = arg.rsplit('.').next().unwrap_or(arg);
    (valid && !last.is_empty()).then(|| last.to_string())
}

/// The path literal, handler names and source lines of the call at `line`; None unless its
/// first argument is a string starting with `/`.
pub(crate) fn parse_registration(
    lines: &[String],
    line: i64,
    verb: &str,
) -> Option<(String, Vec<String>, Vec<String>)> {
    let start = usize::try_from(line - 1).ok()?;
    let first = lines.get(start)?;
    let needle = format!(".{verb}(");
    let open = first.to_ascii_lowercase().find(&needle)? + needle.len();
    let (mut args, mut text) = (String::new(), Vec::new());
    let (mut depth, mut quote) = (1usize, None::<char>);
    'lines: for (offset, source) in lines[start..].iter().take(REGISTRATION_LINES).enumerate() {
        text.push(source.trim().to_string());
        let body = if offset == 0 {
            &source[open..]
        } else {
            source.as_str()
        };
        for ch in body.chars() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
            } else {
                match ch {
                    '"' | '\'' | '`' => quote = Some(ch),
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break 'lines;
                        }
                    }
                    _ => {}
                }
            }
            args.push(ch);
        }
        args.push(' ');
    }
    let parts = split_top_level(&args);
    let path = string_literal(parts.first()?)?;
    if !path.starts_with('/') {
        return None;
    }
    let handlers = parts[1..].iter().filter_map(|a| identifier(a)).collect();
    Some((path, handlers, text))
}

fn imported_paths(conn: &Connection, owner: &SymbolRow) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT i.imported_path FROM imports i JOIN files f ON f.id = i.file_id \
         WHERE f.path = ?1 AND f.repo_id = ?2",
    )?;
    let rows = stmt.query_map([&owner.file_path, &owner.repo], |r| r.get::<_, String>(0))?;
    rows.collect()
}

fn imports_file(imports: &[String], file: &str) -> bool {
    let stem = file.rsplit_once('.').map_or(file, |(head, _)| head);
    imports.iter().any(|raw| {
        let mut import = raw.as_str();
        while let Some(rest) = import
            .strip_prefix("./")
            .or_else(|| import.strip_prefix("../"))
        {
            import = rest;
        }
        let import = if import.contains('/') {
            import.to_string()
        } else {
            import.replace('.', "/")
        };
        !import.is_empty() && (import.ends_with(stem) || stem.ends_with(import.as_str()))
    })
}

/// The function a handler name refers to: one the registering file imports, then one in the
/// same file, then one in the same repo.
fn resolve_handler(
    conn: &Connection,
    name: &str,
    owner: &SymbolRow,
    imports: &[String],
) -> Result<Option<SymbolRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
         WHERE s.name = ?1 AND s.kind IN ('function', 'method') \
         ORDER BY f.repo_id, f.path, s.line_start",
    )?;
    let ids: Vec<String> = stmt
        .query_map([name], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let rows: Vec<SymbolRow> = ids
        .iter()
        .filter_map(|id| find_definition_by_id(conn, id))
        .collect();
    let rank = |row: &SymbolRow| {
        (
            !imports_file(imports, &row.file_path),
            row.file_path != owner.file_path,
            row.repo != owner.repo,
        )
    };
    Ok(rows.into_iter().min_by_key(rank))
}

fn routes(conn: &Connection, sources: &mut Sources) -> Result<Vec<Route>, rusqlite::Error> {
    let placeholders = vec!["?"; ROUTE_VERBS.len()].join(",");
    let sql = format!(
        "SELECT e.source_id, lower(e.target_name), e.line FROM edges e \
         JOIN symbols s ON s.id = e.source_id JOIN files f ON f.id = s.file_id \
         WHERE e.target_id IS NULL AND e.kind IN ('calls', 'call') AND e.line IS NOT NULL \
           AND lower(e.target_name) IN ({placeholders}) \
         ORDER BY f.repo_id, f.path, e.line"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows: Vec<(String, String, i64)> = stmt
        .query_map(rusqlite::params_from_iter(ROUTE_VERBS), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut seen: HashSet<(String, i64)> = HashSet::new();
    let mut out = Vec::new();
    for (source_id, verb, line) in rows {
        if !seen.insert((source_id.clone(), line)) {
            continue;
        }
        let Some(owner) = find_definition_by_id(conn, &source_id) else {
            continue;
        };
        let Some(parsed) = sources
            .lines(&owner.repo, &owner.file_path)
            .and_then(|lines| parse_registration(lines, line, &verb))
        else {
            continue;
        };
        let (path, names, text) = parsed;
        let imports = imported_paths(conn, &owner)?;
        let mut handlers = Vec::new();
        for name in &names {
            if let Some(row) = resolve_handler(conn, name, &owner, &imports)? {
                handlers.push(row);
            }
        }
        if handlers.is_empty() {
            continue;
        }
        let verb = match verb.as_str() {
            "del" => "DELETE".to_string(),
            other => other.to_ascii_uppercase(),
        };
        out.push(Route {
            verb,
            path,
            line,
            text,
            owner,
            handlers,
        });
    }
    Ok(out)
}

/// The route's decorator and what stands between it and the method it decorates.
fn decorator_lines(sources: &mut Sources, handler: &SymbolRow, line: i64) -> Vec<String> {
    let Some(lines) = sources.lines(&handler.repo, &handler.file_path) else {
        return Vec::new();
    };
    let above_handler = handler.line_start.unwrap_or(line) - line;
    let count = usize::try_from(above_handler)
        .unwrap_or(0)
        .clamp(1, REGISTRATION_LINES);
    let start = usize::try_from(line - 1).unwrap_or(0);
    lines
        .iter()
        .skip(start)
        .take(count)
        .map(|text| text.trim().to_string())
        .collect()
}

/// One candidate per stored route, by file and line, whether or not a story ranks it.
pub(crate) fn stored_candidates(
    conn: &Connection,
    sources: &mut Sources,
) -> Result<Vec<Candidate>, rusqlite::Error> {
    Ok(route_candidates(conn, sources, stored_routes(conn)?))
}

/// The [`stored_candidates`] that `handler_id` handles, under the same ids.
pub(crate) fn handler_candidates(
    conn: &Connection,
    sources: &mut Sources,
    handler_id: &str,
) -> Result<Vec<Candidate>, rusqlite::Error> {
    if !has_type_links(conn) {
        return Ok(Vec::new());
    }
    let routes = conn
        .prepare(
            "SELECT method, path, line FROM routes WHERE handler_id = ?1 \
             ORDER BY line, path, method",
        )?
        .query_map([handler_id], |row| {
            Ok(StoredRoute {
                method: row.get(0)?,
                path: row.get(1)?,
                line: row.get(2)?,
                handler_id: handler_id.to_string(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(route_candidates(conn, sources, routes))
}

/// `routes` as candidates; each handler's routes must come by line, path and method, because
/// their ids count along that order.
fn route_candidates(
    conn: &Connection,
    sources: &mut Sources,
    routes: Vec<StoredRoute>,
) -> Vec<Candidate> {
    let mut on_line: HashMap<(String, i64), usize> = HashMap::new();
    let mut out = Vec::new();
    for stored in routes {
        let Some(handler) = find_definition_by_id(conn, &stored.handler_id) else {
            continue;
        };
        let earlier = on_line
            .entry((stored.handler_id.clone(), stored.line))
            .or_insert(0);
        // A path list puts several routes on one decorator line.
        let id = match *earlier {
            0 => format!("{}@{}", stored.handler_id, stored.line),
            n => format!("{}@{}.{n}", stored.handler_id, stored.line),
        };
        *earlier += 1;
        out.push(Candidate {
            id,
            entry: Entry::Route(Route {
                verb: stored.method,
                path: stored.path,
                line: stored.line,
                text: decorator_lines(sources, &handler, stored.line),
                owner: handler.clone(),
                handlers: vec![handler],
            }),
            score: 0.0,
            matched: Vec::new(),
        });
    }
    out
}

fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        "test/",
        "tests/",
        "spec/",
        "__tests__/",
        ".test.",
        ".spec.",
        "_test.",
        "test_",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Every non-test function and method, flagged when something in the store calls it.
fn functions(
    conn: &Connection,
    exclude: &HashSet<String>,
) -> Result<Vec<(SymbolRow, bool)>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.kind, s.qualified_name, s.line_start, s.line_end, f.path, \
                f.repo_id, EXISTS (SELECT 1 FROM edges e WHERE e.target_id = s.id \
                                   AND e.kind IN ('calls', 'call')) \
         FROM symbols s JOIN files f ON f.id = s.file_id \
         WHERE s.kind IN ('function', 'method') \
         ORDER BY f.repo_id, f.path, s.line_start",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            SymbolRow {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                qualified_name: r.get(3)?,
                line_start: r.get(4)?,
                line_end: r.get(5)?,
                file_path: r.get(6)?,
                repo: r.get(7)?,
            },
            r.get::<_, bool>(8)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (symbol, called) = row?;
        let test_name = symbol.name.starts_with("test_") || symbol.name.starts_with("Test");
        if !exclude.contains(&symbol.id) && !test_name && !is_test_path(&symbol.file_path) {
            out.push((symbol, called));
        }
    }
    Ok(out)
}

/// A test attribute on the lines just above the definition.
fn is_test_fn(sources: &mut Sources, row: &SymbolRow) -> bool {
    let start = row.line_start.unwrap_or(1);
    let Some(lines) = sources.lines(&row.repo, &row.file_path) else {
        return false;
    };
    (start - 3..start)
        .filter_map(|n| lines.get(usize::try_from(n - 1).ok()?))
        .any(|line| TEST_MARKERS.iter().any(|m| line.contains(m)))
}

fn counts(words: Vec<String>) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for word in words {
        *out.entry(word).or_insert(0.0) += 1.0;
    }
    out
}

fn saturate(tf: f64, length_ratio: f64) -> f64 {
    if tf <= 0.0 {
        return 0.0;
    }
    tf * (BM25_K1 + 1.0) / (tf + BM25_K1 * (1.0 - BM25_B + BM25_B * length_ratio))
}

/// HTTP verbs the story title's action implies.
fn story_verbs(story: &ParsedStory) -> &'static [&'static str] {
    let titled = |concept: &str| story.weights.get(concept).is_some_and(|w| *w >= 3.0);
    if titled("delete") {
        &["DELETE"]
    } else if titled("update") {
        &["PUT", "PATCH"]
    } else if titled("read") {
        &["GET"]
    } else {
        &["POST"]
    }
}

struct Scored {
    head: HashMap<String, f64>,
    flow: HashMap<String, f64>,
    flow_len: f64,
}

fn flow_words(conn: &Connection, candidate: &Candidate) -> Vec<String> {
    let mut words = Vec::new();
    if let Entry::Route(route) = &candidate.entry {
        for handler in &route.handlers[..route.handlers.len().saturating_sub(1)] {
            words.extend(concepts(&handler.name));
        }
    }
    if let Some(target) = candidate.target() {
        let flow = trace_flow_opts(conn, &target.name, SCAN_DEPTH, Some(&target.id));
        for node in flow.chain.iter().filter(|n| n.seq > 0) {
            words.extend(concepts(&node.symbol));
        }
    }
    words
}

fn rank(
    story: &ParsedStory,
    vocab: &Vocabulary,
    candidates: Vec<(Candidate, Scored)>,
) -> Vec<Candidate> {
    let avg = (candidates.iter().map(|(_, s)| s.flow_len).sum::<f64>()
        / candidates.len().max(1) as f64)
        .max(1.0);
    let verbs = story_verbs(story);
    let mut ranked: Vec<Candidate> = candidates
        .into_iter()
        .map(|(mut candidate, scored)| {
            let mut parts: Vec<(f64, String)> = Vec::new();
            for (concept, weight) in &story.weights {
                let head = saturate(scored.head.get(concept).copied().unwrap_or(0.0), 1.0);
                let flow = saturate(
                    scored.flow.get(concept).copied().unwrap_or(0.0),
                    scored.flow_len / avg,
                );
                let part = weight * vocab.idf(concept) * (HEAD_BOOST * head + flow);
                if part > 0.0 {
                    parts.push((part, concept.clone()));
                }
            }
            let mut score: f64 = parts.iter().map(|(p, _)| p).sum();
            if let Entry::Route(route) = &candidate.entry
                && verbs.contains(&route.verb.as_str())
                && score > 0.0
            {
                score += VERB_BONUS;
            }
            parts.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            candidate.matched = parts.into_iter().take(4).map(|(_, c)| c).collect();
            candidate.score = (score * 100.0).round() / 100.0;
            candidate
        })
        .filter(|c| c.score > 0.0)
        .collect();
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    ranked
}

/// How well the names a stored route shows fit the story, without a trace.
fn name_fit(candidate: &Candidate, story: &ParsedStory, vocab: &Vocabulary) -> f64 {
    let Entry::Route(route) = &candidate.entry else {
        return 0.0;
    };
    let names = counts(concepts(&format!(
        "{} {}",
        route.verb,
        candidate.head_text()
    )));
    let words: f64 = story
        .weights
        .iter()
        .filter_map(|(concept, weight)| {
            let count = names.get(concept)?;
            Some(weight * vocab.idf(concept) * HEAD_BOOST * saturate(*count, 1.0))
        })
        .sum();
    let verb_implied = story_verbs(story).contains(&route.verb.as_str());
    words + if verb_implied { VERB_BONUS } else { 0.0 }
}

/// Takes the routes past [`ROUTE_POOL`] out of `stored`; the best-named stay, and of equal ones
/// the first.
fn cut_routes(
    stored: &mut Vec<Candidate>,
    story: &ParsedStory,
    vocab: &Vocabulary,
) -> Vec<Candidate> {
    if stored.len() <= ROUTE_POOL {
        return Vec::new();
    }
    let mut by_fit: Vec<(f64, Candidate)> = std::mem::take(stored)
        .into_iter()
        .map(|candidate| (name_fit(&candidate, story, vocab), candidate))
        .collect();
    by_fit.sort_by(|a, b| b.0.total_cmp(&a.0));
    stored.extend(by_fit.into_iter().map(|(_, candidate)| candidate));
    stored.split_off(ROUTE_POOL)
}

/// The entries of one story.
pub(crate) struct Ranking {
    pub ranked: Vec<Candidate>,
    /// Stored routes over the limit, which the story was not compared with.
    pub cut: Vec<Candidate>,
}

/// The routes and the best-named uncalled functions, ranked for the story.
pub(crate) fn candidates(
    conn: &Connection,
    sources: &mut Sources,
    story: &ParsedStory,
    vocab: &Vocabulary,
) -> Result<Ranking, rusqlite::Error> {
    let routes = routes(conn, sources)?;
    let mut stored = stored_candidates(conn, sources)?;
    let cut = cut_routes(&mut stored, story, vocab);
    let mut handler_ids: HashSet<String> = routes
        .iter()
        .flat_map(|r| r.handlers.iter().map(|h| h.id.clone()))
        .collect();
    let pool_size = NAMED_POOL + handler_ids.len() + stored.len();
    handler_ids.extend(
        stored
            .iter()
            .chain(&cut)
            .filter_map(|c| c.target().map(|handler| handler.id.clone())),
    );
    let mut pool: Vec<Candidate> = routes
        .into_iter()
        .map(|route| Candidate {
            id: format!("{}@{}", route.owner.id, route.line),
            entry: Entry::Route(route),
            score: 0.0,
            matched: Vec::new(),
        })
        .chain(stored)
        .collect();
    let name_score = |row: &SymbolRow| -> f64 {
        concepts(&row.name)
            .iter()
            .map(|c| story.weights.get(c).copied().unwrap_or(0.0) * vocab.idf(c))
            .sum()
    };
    let mut named: Vec<(f64, SymbolRow, bool)> = functions(conn, &handler_ids)?
        .into_iter()
        .map(|(row, called)| {
            let factor = if called { CALLED_FACTOR } else { 1.0 };
            (name_score(&row) * factor, row, called)
        })
        .filter(|(score, _, _)| *score > 0.0)
        .collect();
    named.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let mut called_ids: HashSet<String> = HashSet::new();
    let mut places: HashSet<(String, String, i64)> = HashSet::new();
    for (_, row, called) in named {
        if pool.len() >= pool_size {
            break;
        }
        let place = (
            row.name.clone(),
            row.file_path.clone(),
            row.line_start.unwrap_or(0),
        );
        if !places.insert(place) || is_test_fn(sources, &row) {
            continue;
        }
        if called {
            called_ids.insert(row.id.clone());
        }
        pool.push(Candidate::symbol(row));
    }
    let scored: Vec<(Candidate, Scored)> = pool
        .into_iter()
        .map(|candidate| {
            let flow = flow_words(conn, &candidate);
            let scored = Scored {
                head: counts(concepts(&candidate.head_text())),
                flow_len: flow.len() as f64,
                flow: counts(flow),
            };
            (candidate, scored)
        })
        .collect();
    let mut ranked = rank(story, vocab, scored);
    for candidate in &mut ranked {
        if called_ids.contains(&candidate.id) {
            candidate.score = (candidate.score * CALLED_FACTOR * 100.0).round() / 100.0;
        }
    }
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    Ok(Ranking { ranked, cut })
}

#[cfg(test)]
mod tests {
    use super::super::story_text::parse_story;
    use super::super::terms::Lexicon;
    use super::*;

    const CONTROLLER: &str = "@Controller(\"items\")
export class ItemsController {
  @Post([\"bulk\", \"import\"])
  @UseGuards(OwnerGuard)
  create() {}
  @Get() findAll() {}
  @Get(\"bulk\") listBulk() {}
}
";

    fn shop() -> (std::path::PathBuf, Connection) {
        static SHOPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cairn-story-entry-{}-{}-{}",
            std::process::id(),
            SHOPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("items.controller.ts"), CONTROLLER).expect("controller");
        let conn = cairn_store::schema::open_initialized(std::path::Path::new(":memory:"))
            .expect("open store");
        cairn_store::schema::create_type_links(&conn).expect("type links");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('f', 'r', 'items.controller.ts', 'typescript');
             INSERT INTO symbols (id, file_id, name, kind, line_start, line_end) VALUES
                 ('create', 'f', 'create', 'method', 5, 5),
                 ('findAll', 'f', 'findAll', 'method', 6, 6),
                 ('listBulk', 'f', 'listBulk', 'method', 7, 7);
             INSERT INTO routes (handler_id, method, path, line) VALUES
                 ('create', 'POST', '/items/import', 3), ('create', 'POST', '/items/bulk', 3),
                 ('findAll', 'GET', '/items', 6), ('listBulk', 'GET', '/items/bulk', 7);",
        )
        .expect("rows");
        (dir, conn)
    }

    #[test]
    fn every_stored_route_is_one_candidate_with_its_own_id() {
        let (dir, conn) = shop();
        let mut sources = Sources::new(&conn, &dir).expect("sources");
        let story = parse_story("# Create items in bulk", &Lexicon::default());
        let vocab = Vocabulary::load(&conn).expect("vocabulary");
        let ranked = candidates(&conn, &mut sources, &story, &vocab)
            .expect("candidates")
            .ranked;
        let _ = std::fs::remove_dir_all(&dir);

        let mut found: Vec<(String, String, String)> = ranked
            .iter()
            .map(|c| (c.at(), c.label(), c.id.clone()))
            .collect();
        found.sort();
        let expected = [
            (3, "POST /items/bulk -> create", "create@3"),
            (3, "POST /items/import -> create", "create@3.1"),
            (6, "GET /items -> findAll", "findAll@6"),
            (7, "GET /items/bulk -> listBulk", "listBulk@7"),
        ]
        .map(|(line, label, id)| {
            let at = format!("items.controller.ts:{line}");
            (at, label.to_string(), id.to_string())
        });
        assert_eq!(found, expected);
        assert_eq!(ranked[0].label(), "POST /items/bulk -> create");
        let Entry::Route(route) = &ranked[0].entry else {
            panic!("not a route: {:?}", ranked[0]);
        };
        assert_eq!(
            route.text,
            ["@Post([\"bulk\", \"import\"])", "@UseGuards(OwnerGuard)"]
        );
    }

    #[test]
    fn a_stored_route_keeps_its_label_when_the_story_does_not_rank_it() {
        let (dir, conn) = shop();
        let mut sources = Sources::new(&conn, &dir).expect("sources");
        let story = parse_story("# Reset the password", &Lexicon::default());
        let vocab = Vocabulary::load(&conn).expect("vocabulary");
        let ranked = candidates(&conn, &mut sources, &story, &vocab)
            .expect("candidates")
            .ranked;
        let stored = stored_candidates(&conn, &mut sources).expect("stored routes");
        let _ = std::fs::remove_dir_all(&dir);

        assert!(ranked.is_empty(), "{ranked:?}");
        let labels: Vec<String> = stored.iter().map(Candidate::label).collect();
        assert_eq!(
            labels,
            [
                "POST /items/bulk -> create",
                "POST /items/import -> create",
                "GET /items -> findAll",
                "GET /items/bulk -> listBulk",
            ]
        );
    }

    #[test]
    fn registrations_yield_path_and_handlers() {
        let lines: Vec<String> = [
            "export function mount(router) {",
            "  router.post(\"/articles/:slug/comments\", requireAuth, ctrl.addComment);",
            "  router.get(",
            "    '/feed', (req, res) => res.json([]));",
            "  cache.get(key);",
        ]
        .map(String::from)
        .to_vec();
        let (path, handlers, text) = parse_registration(&lines, 2, "post").expect("route");
        assert_eq!(path, "/articles/:slug/comments");
        assert_eq!(handlers, ["requireAuth", "addComment"]);
        assert_eq!(text.len(), 1);
        let (path, handlers, text) = parse_registration(&lines, 3, "get").expect("multi-line");
        assert_eq!((path.as_str(), handlers.len(), text.len()), ("/feed", 0, 2));
        assert!(parse_registration(&lines, 5, "get").is_none());
    }

    #[test]
    fn handler_imports_match_relative_and_dotted_paths() {
        let imports = [
            "../controllers/comments.controller".to_string(),
            "app.views".to_string(),
        ];
        assert!(imports_file(
            &imports,
            "src/controllers/comments.controller.ts"
        ));
        assert!(imports_file(&imports, "app/views.py"));
        assert!(!imports_file(
            &imports,
            "src/controllers/users.controller.ts"
        ));
    }
}
