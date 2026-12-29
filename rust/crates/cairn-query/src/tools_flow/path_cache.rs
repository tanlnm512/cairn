//! Path cache: accepted answers (confirmed story flows, recorded explore and search paths)
//! kept as `path` memories and matched against a new query before any search runs.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use super::story::{Inferred, Sources};
use super::story_entry::{Entry, handler_candidates, parse_registration};
use super::story_text::{Vocabulary, parse_story, spoken_concepts};
use super::terms::Lexicon;
use crate::graph::{SymbolRow, find_definition, find_definition_by_id};
use crate::tools_km::{self, Bundle, Concept, ToolError, ys};

pub(crate) const PATH_TYPE: &str = "path";
/// Weighted cosine (idf over symbol names) a stored intent needs to answer a new query.
pub const MATCH_THRESHOLD: f64 = 0.8;
const CONFIRM_BONUS: f64 = 0.03;
const REUSE_BONUS: f64 = 0.01;
const BONUS_CAP: f64 = 0.15;
const PATH_SCORE: f64 = 0.9;
/// Titles start with this, so stored ids carry it and a lookup reads only path memories.
const TITLE_PREFIX: &str = "Path: ";
const SLUG_MARK: &str = "path-";
const REF_SESSION: &str = "path-cache";
const SEARCH_TOOL: &str = "search";
/// Legacy tool name of stored search paths: they still answer and show as `search`.
const LEGACY_SEARCH_TOOL: &str = "semantic_search";
const IMPLEMENTATIONS_MISSING: &str = "path_implementations_missing";
const MAX_DEPTH: &str = "path_max_depth";
const ALL_TOOLS: [&str; 4] = ["story", "explore", SEARCH_TOOL, LEGACY_SEARCH_TOOL];

/// One stored step: enough to find the symbol again after a rebuild renumbers ids.
#[derive(Debug, Clone)]
pub(crate) struct PathStep {
    pub symbol: String,
    pub qualified: Option<String>,
    pub file: String,
    pub line: i64,
    pub role: String,
    pub detail: String,
    pub depth: usize,
    pub parent: Option<usize>,
    /// Symbol id when the path was recorded; ids change on a rebuild, so it is a hint only.
    pub id: Option<String>,
    /// Hash of the step's source when the path was recorded.
    pub hash: Option<String>,
    /// None for a precise step.
    pub inferred: Option<Inferred>,
}

/// A stored step found in the current graph; `text` holds a route's registration or decorator
/// lines.
#[derive(Debug, Clone)]
pub(crate) struct Located {
    pub row: SymbolRow,
    pub line: i64,
    pub text: Vec<String>,
    /// The id a story candidate that starts at this step has.
    pub entry_id: String,
}

pub(crate) struct NewPath<'a> {
    pub tool: &'a str,
    pub intent: &'a str,
    pub terms: &'a BTreeMap<String, f64>,
    pub entry: &'a str,
    pub steps: Vec<PathStep>,
    pub story: Option<StoryRecord<'a>>,
}

/// What a confirmed story keeps to be re-checked later: its text, each criterion's
/// verdict, and a fingerprint of the code its steps cover.
pub(crate) struct StoryRecord<'a> {
    pub text: &'a str,
    pub criteria: Vec<CriterionRecord>,
    pub fingerprint: String,
    pub implementations_missing: bool,
    /// The deepest call hop traced; None for the default.
    pub max_depth: Option<i64>,
}

/// One criterion's verdict as stored.
#[derive(Debug, Clone)]
pub(crate) struct CriterionRecord {
    pub id: String,
    pub status: String,
    pub inferred: bool,
}

/// Where a cached answer came from.
#[derive(Debug, Clone)]
pub struct Provenance {
    pub memory: String,
    pub tool: String,
    pub intent: String,
    pub similarity: f64,
    pub confirmations: i64,
    pub reuses: i64,
    pub since: String,
}

impl Provenance {
    pub fn line(&self, rerun: &str) -> String {
        format!(
            "Cached: accepted {} path {} (match {:.2}, confirmed {}x, reused {}x, since {}); {rerun} searches afresh",
            self.tool, self.memory, self.similarity, self.confirmations, self.reuses, self.since
        )
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "memory": self.memory,
            "tool": self.tool,
            "intent": self.intent,
            "similarity": (self.similarity * 10000.0).round() / 10000.0,
            "confirmations": self.confirmations,
            "reuses": self.reuses,
            "since": self.since,
        })
    }
}

pub(crate) struct Hit {
    pub provenance: Provenance,
    pub steps: Vec<PathStep>,
    pub located: Vec<Located>,
    pub implementations_missing: bool,
    pub max_depth: Option<i64>,
}

/// Outcome of storing an accepted path.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub memory: String,
    pub confirmations: i64,
    pub superseded: Option<String>,
    pub steps: usize,
}

impl Recorded {
    pub fn line(&self, what: &str) -> String {
        let superseded = self
            .superseded
            .as_ref()
            .map(|old| format!("; supersedes {old}"))
            .unwrap_or_default();
        format!(
            "Confirmed {what} -> {} ({} steps, confirmed {}x{superseded})",
            self.memory, self.steps, self.confirmations
        )
    }
}

/// Lookup behavior: the tools whose paths may answer, whether a stale path may expire, and
/// whether a hit counts its reuse.
pub(crate) struct Lookup<'a> {
    pub tools: &'a [&'a str],
    pub writable: bool,
    pub count_reuse: bool,
    pub lexicon: &'a Lexicon,
}

fn now_key() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tools_km::instant_key(secs)
}

fn yaml_f64(value: &Yaml) -> Option<f64> {
    match value {
        Yaml::Real(text) => text.parse().ok(),
        Yaml::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

pub(crate) fn ext_i64(concept: &Concept, key: &str) -> i64 {
    concept.ext(key).and_then(Yaml::as_i64).unwrap_or(0)
}

fn shown_tool(stored: &str) -> &str {
    if stored == LEGACY_SEARCH_TOOL {
        SEARCH_TOOL
    } else {
        stored
    }
}

fn is_path_id(cid: &str) -> bool {
    let base = cid.rsplit('/').next().unwrap_or(cid);
    base.starts_with(SLUG_MARK) || base.contains(&format!("-{SLUG_MARK}"))
}

/// Latest, currently valid path memories; decay's archive tier no longer answers.
fn current_paths(bundle: &Bundle) -> Vec<Concept> {
    let key = now_key();
    path_memories(bundle)
        .into_iter()
        .filter(|c| tools_km::memory_is_current(c, &key))
        .collect()
}

/// Every unarchived path memory, current or expired.
fn path_memories(bundle: &Bundle) -> Vec<Concept> {
    bundle
        .list_concepts(Some("memory/"))
        .into_iter()
        .filter(|cid| is_path_id(cid))
        .filter_map(|cid| bundle.read_concept(&cid).ok())
        .filter(|c| {
            c.ext_str("memory_type") == Some(PATH_TYPE)
                && c.ext_str("memory_tier") != Some("archived")
        })
        .collect()
}

/// The latest confirmed story flows, including those expired since: a re-check still
/// reports them.
pub(crate) fn story_paths(bundle: &Bundle) -> Vec<Concept> {
    path_memories(bundle)
        .into_iter()
        .filter(|c| {
            c.ext_str("path_tool") == Some("story")
                && c.ext_bool("memory_is_latest").unwrap_or(true)
        })
        .collect()
}

/// True when implementations were not part of the path at the time it was accepted.
pub(crate) fn lacks_implementations(concept: &Concept) -> bool {
    concept.ext_bool(IMPLEMENTATIONS_MISSING).unwrap_or(false)
}

/// The depth the path was traced to; None for the default.
pub(crate) fn traced_depth(concept: &Concept) -> Option<i64> {
    concept.ext(MAX_DEPTH).and_then(Yaml::as_i64)
}

/// True while no step of the path has failed to resolve.
pub(crate) fn is_current(concept: &Concept) -> bool {
    tools_km::memory_is_current(concept, &now_key())
}

/// The path's weighted concepts. With business terms they are read again from the text it was
/// accepted for, so a term added later applies to it too.
fn terms_of(concept: &Concept, lexicon: &Lexicon) -> BTreeMap<String, f64> {
    if !lexicon.is_empty() {
        if let Some(story) = concept.ext_str("path_story") {
            return parse_story(story, lexicon).weights;
        }
        if concept.ext_str("path_tool") != Some("story")
            && let Some(query) = concept.ext_str("path_intent")
        {
            return query_terms(query, lexicon);
        }
    }
    match concept.ext("path_terms") {
        Some(Yaml::Hash(hash)) => hash
            .iter()
            .filter_map(|(k, v)| Some((k.as_str()?.to_string(), yaml_f64(v)?)))
            .collect(),
        _ => BTreeMap::new(),
    }
}

pub(crate) fn steps_of(concept: &Concept) -> Vec<PathStep> {
    let Some(Yaml::Array(items)) = concept.ext("path_steps") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let Yaml::Hash(hash) = item else {
                return None;
            };
            let get = |key: &str| hash.get(&ys(key));
            let text = |key: &str| get(key).and_then(Yaml::as_str).map(str::to_string);
            let number = |key: &str| get(key).and_then(Yaml::as_i64);
            let flag = |key: &str| get(key).and_then(Yaml::as_bool).unwrap_or(false);
            Some(PathStep {
                symbol: text("symbol")?,
                qualified: text("qualified"),
                file: text("file")?,
                line: number("line").unwrap_or(0),
                role: text("role").unwrap_or_else(|| "call".to_string()),
                detail: text("detail").unwrap_or_default(),
                depth: usize::try_from(number("depth").unwrap_or(0)).unwrap_or(0),
                parent: number("parent").and_then(|p| usize::try_from(p).ok()),
                id: text("id"),
                hash: text("hash"),
                inferred: flag("inferred").then(|| Inferred {
                    reason: text("reason"),
                    test: flag("test"),
                }),
            })
        })
        .collect()
}

fn step_yaml(step: &PathStep) -> Yaml {
    let mut hash = Hash::new();
    hash.insert(ys("symbol"), ys(&step.symbol));
    if let Some(qualified) = &step.qualified {
        hash.insert(ys("qualified"), ys(qualified));
    }
    hash.insert(ys("file"), ys(&step.file));
    hash.insert(ys("line"), Yaml::Integer(step.line));
    hash.insert(ys("role"), ys(&step.role));
    if !step.detail.is_empty() {
        hash.insert(ys("detail"), ys(&step.detail));
    }
    hash.insert(ys("depth"), Yaml::Integer(step.depth as i64));
    if let Some(parent) = step.parent {
        hash.insert(ys("parent"), Yaml::Integer(parent as i64));
    }
    if let Some(id) = &step.id {
        hash.insert(ys("id"), ys(id));
    }
    if let Some(digest) = &step.hash {
        hash.insert(ys("hash"), ys(digest));
    }
    if let Some(mark) = &step.inferred {
        hash.insert(ys("inferred"), Yaml::Boolean(true));
        if let Some(reason) = &mark.reason {
            hash.insert(ys("reason"), ys(reason));
        }
        if mark.test {
            hash.insert(ys("test"), Yaml::Boolean(true));
        }
    }
    Yaml::Hash(hash)
}

/// Concepts of a free-text query, equally weighted.
fn query_terms(query: &str, lexicon: &Lexicon) -> BTreeMap<String, f64> {
    spoken_concepts(query, lexicon)
        .into_iter()
        .map(|c| (c, 1.0))
        .collect()
}

/// Cosine of the idf-weighted concept vectors.
pub(crate) fn similarity(
    a: &BTreeMap<String, f64>,
    b: &BTreeMap<String, f64>,
    vocab: &Vocabulary,
) -> f64 {
    let weigh = |terms: &BTreeMap<String, f64>| -> BTreeMap<String, f64> {
        terms
            .iter()
            .map(|(c, w)| (c.clone(), w * vocab.idf(c)))
            .collect()
    };
    let (va, vb) = (weigh(a), weigh(b));
    let dot: f64 = va
        .iter()
        .filter_map(|(c, x)| vb.get(c).map(|y| x * y))
        .sum();
    let norm = |v: &BTreeMap<String, f64>| v.values().map(|x| x * x).sum::<f64>().sqrt();
    let denominator = norm(&va) * norm(&vb);
    if denominator > 0.0 {
        dot / denominator
    } else {
        0.0
    }
}

fn reuses(conn: &Connection, memory: &str, carried: i64) -> i64 {
    let counted: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM memory_refs WHERE memory_path = ?1",
            [memory],
            |r| r.get(0),
        )
        .unwrap_or(0);
    counted + carried
}

fn find_in_file(conn: &Connection, step: &PathStep) -> Option<SymbolRow> {
    let id: String = conn
        .query_row(
            "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE s.name = ?1 AND f.path = ?2 \
             ORDER BY (s.qualified_name IS ?3) DESC, abs(coalesce(s.line_start, 0) - ?4), s.id \
             LIMIT 1",
            rusqlite::params![step.symbol, step.file, step.qualified, step.line],
            |r| r.get(0),
        )
        .ok()?;
    find_definition_by_id(conn, &id)
}

fn verb_aliases(verb: &str) -> Vec<String> {
    match verb {
        "DELETE" => vec!["delete".to_string(), "del".to_string()],
        other => vec![other.to_ascii_lowercase()],
    }
}

/// The registration of `verb path` inside the owner's body: its line and source lines.
fn find_registration(
    sources: &mut Sources,
    owner: &SymbolRow,
    detail: &str,
) -> Option<(i64, Vec<String>)> {
    let (verb, path) = detail.split_once(' ')?;
    let lines = sources.lines(&owner.repo, &owner.file_path)?;
    let start = owner.line_start.unwrap_or(1);
    let end = owner.line_end.unwrap_or(start).max(start);
    let aliases = verb_aliases(verb);
    (start..=end).find_map(|line| {
        aliases.iter().find_map(|alias| {
            let (found, _, text) = parse_registration(lines, line, alias)?;
            (found == path).then_some((line, text))
        })
    })
}

/// The stored route `verb path` that `handler` handles.
fn find_decorator(
    conn: &Connection,
    sources: &mut Sources,
    handler: &SymbolRow,
    detail: &str,
) -> Option<Located> {
    handler_candidates(conn, sources, &handler.id)
        .ok()?
        .into_iter()
        .find_map(|candidate| {
            let Entry::Route(route) = candidate.entry else {
                return None;
            };
            let same = detail.split_once(' ') == Some((route.verb.as_str(), route.path.as_str()));
            same.then_some(Located {
                row: route.owner,
                line: route.line,
                text: route.text,
                entry_id: candidate.id,
            })
        })
}

pub(crate) fn locate(conn: &Connection, sources: &mut Sources, step: &PathStep) -> Option<Located> {
    let row = find_in_file(conn, step)?;
    if step.role == "route" {
        return find_decorator(conn, sources, &row, &step.detail).or_else(|| {
            let (line, text) = find_registration(sources, &row, &step.detail)?;
            Some(Located {
                entry_id: format!("{}@{line}", row.id),
                row,
                line,
                text,
            })
        });
    }
    // The reason names one class, so a method of that name in another class is not the step.
    let names_class = step.inferred.as_ref().is_some_and(|m| m.reason.is_some());
    if names_class && row.qualified_name != step.qualified {
        return None;
    }
    Some(Located {
        line: row.line_start.unwrap_or(0),
        entry_id: row.id.clone(),
        row,
        text: Vec::new(),
    })
}

/// Every step found again, or None when one was renamed, moved or removed.
fn locate_all(
    conn: &Connection,
    sources: &mut Sources,
    steps: &[PathStep],
) -> Option<Vec<Located>> {
    if steps.is_empty() {
        return None;
    }
    steps.iter().map(|s| locate(conn, sources, s)).collect()
}

/// Close the path's validity now, linking the successor symbol when one is unambiguous.
fn expire(conn: &Connection, bundle: &Bundle, found: Concept) {
    let Ok(_lock) = bundle.lock() else {
        return;
    };
    // The memory may have gained a link, or moved away, since it was read.
    let Ok(mut concept) = bundle.read_concept(&found.concept_id) else {
        return;
    };
    let successor = tools_km::resolve_successor(conn, &concept.body);
    let valid_from = concept
        .ext_str("valid_from")
        .map(str::to_string)
        .or_else(|| concept.timestamp.clone())
        .unwrap_or_else(tools_km::iso_utc_now);
    let until = tools_km::iso_utc_now();
    let _ = tools_km::write_validity(
        &mut concept,
        &valid_from,
        Some(&until),
        successor.as_deref(),
        Some(bundle),
        Some(conn),
    );
}

struct Match {
    rank: f64,
    similarity: f64,
    memory: String,
    confirmations: i64,
    reuses: i64,
    concept: Concept,
}

/// The best current path for `terms` whose every step still resolves; stale ones expire.
pub(crate) fn lookup(
    conn: &Connection,
    bundle: &Bundle,
    sources: &mut Sources,
    terms: &BTreeMap<String, f64>,
    vocab: &Vocabulary,
    how: &Lookup<'_>,
) -> Option<Hit> {
    best(
        conn,
        bundle,
        sources,
        current_paths(bundle),
        terms,
        vocab,
        how,
    )
}

fn best(
    conn: &Connection,
    bundle: &Bundle,
    sources: &mut Sources,
    paths: Vec<Concept>,
    terms: &BTreeMap<String, f64>,
    vocab: &Vocabulary,
    how: &Lookup<'_>,
) -> Option<Hit> {
    let mut matches: Vec<Match> = paths
        .into_iter()
        .filter(|c| how.tools.contains(&c.ext_str("path_tool").unwrap_or("")))
        .filter_map(|concept| {
            let similarity = similarity(terms, &terms_of(&concept, how.lexicon), vocab);
            if similarity < MATCH_THRESHOLD {
                return None;
            }
            let memory = tools_km::rel_cid(bundle, &concept.concept_id);
            let confirmations = ext_i64(&concept, "path_confirmations").max(1);
            let reuses = reuses(conn, &memory, ext_i64(&concept, "path_reuses"));
            let bonus = (CONFIRM_BONUS * (confirmations - 1) as f64 + REUSE_BONUS * reuses as f64)
                .min(BONUS_CAP);
            Some(Match {
                rank: similarity + bonus,
                similarity,
                memory,
                confirmations,
                reuses,
                concept,
            })
        })
        .collect();
    matches.sort_by(|a, b| {
        b.rank
            .total_cmp(&a.rank)
            .then_with(|| a.memory.cmp(&b.memory))
    });
    for found in matches {
        let steps = steps_of(&found.concept);
        let Some(located) = locate_all(conn, sources, &steps) else {
            if how.writable {
                expire(conn, bundle, found.concept);
            }
            continue;
        };
        if how.count_reuse {
            count_reuse(conn, &found.memory);
        }
        let since = found
            .concept
            .ext_str("valid_from")
            .map(str::to_string)
            .or_else(|| found.concept.timestamp.clone())
            .unwrap_or_default();
        return Some(Hit {
            implementations_missing: lacks_implementations(&found.concept),
            max_depth: traced_depth(&found.concept),
            provenance: Provenance {
                tool: shown_tool(found.concept.ext_str("path_tool").unwrap_or("")).to_string(),
                intent: found
                    .concept
                    .ext_str("path_intent")
                    .unwrap_or("")
                    .to_string(),
                memory: found.memory,
                similarity: found.similarity,
                confirmations: found.confirmations,
                reuses: found.reuses,
                since,
            },
            steps,
            located,
        });
    }
    None
}

fn count_reuse(conn: &Connection, memory: &str) {
    tools_km::record_internal_reference(conn, memory, "path cache hit", REF_SESSION);
}

/// Free-text lookup for explore: any tool's accepted path may answer with its precise steps.
pub(crate) fn lookup_query(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    query: &str,
    writable: bool,
) -> Option<Hit> {
    let how = Lookup {
        tools: &ALL_TOOLS,
        writable,
        count_reuse: writable,
        lexicon: &Lexicon::load(bundle),
    };
    lookup_text(conn, bundle, workspace, query, &how)
}

fn lookup_text(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    query: &str,
    how: &Lookup<'_>,
) -> Option<Hit> {
    let paths = current_paths(bundle);
    if paths.is_empty() {
        return None;
    }
    let vocab = Vocabulary::load(conn).ok()?;
    let mut sources = Sources::new(conn, workspace).ok()?;
    let mut hit = best(
        conn,
        bundle,
        &mut sources,
        paths,
        &query_terms(query, how.lexicon),
        &vocab,
        how,
    )?;
    // A list of symbols has no place for the inferred mark.
    (hit.steps, hit.located) = hit
        .steps
        .into_iter()
        .zip(hit.located)
        .filter(|(step, _)| step.inferred.is_none())
        .unzip();
    Some(hit)
}

fn body(path: &NewPath<'_>) -> String {
    let mut out = vec![
        format!("Accepted {} path for: {}", path.tool, path.intent),
        format!("Entry: {}", path.entry),
        String::new(),
    ];
    for (i, step) in path.steps.iter().enumerate() {
        let role = match (step.role.as_str(), step.detail.as_str()) {
            ("call" | "result", _) => String::new(),
            (role, "") => format!(" ({role})"),
            (role, detail) => format!(" ({role} {detail})"),
        };
        let mark = step
            .inferred
            .as_ref()
            .map(|mark| format!(" (inferred{})", mark.details()))
            .unwrap_or_default();
        out.push(format!(
            "{}. `{}` in `{}`{role}{mark}",
            i + 1,
            step.symbol,
            step.file
        ));
    }
    out.join("\n")
}

/// Store an accepted path as a tribal `path` memory; a current path from the same tool and
/// entry for a matching intent is superseded and its confirmations and reuses carried over.
pub(crate) fn record(
    conn: &Connection,
    bundle: &Bundle,
    vocab: &Vocabulary,
    path: NewPath<'_>,
) -> Result<Recorded, ToolError> {
    if path.steps.is_empty() {
        return Err(ToolError("an accepted path needs at least one step".into()));
    }
    let _lock = bundle.lock()?;
    let lexicon = Lexicon::load(bundle);
    let previous = current_paths(bundle)
        .into_iter()
        .filter(|c| {
            c.ext_str("path_tool").map(shown_tool) == Some(path.tool)
                && c.ext_str("path_entry") == Some(path.entry)
        })
        .map(|c| (similarity(path.terms, &terms_of(&c, &lexicon), vocab), c))
        .filter(|(sim, _)| *sim >= MATCH_THRESHOLD)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c);
    let (confirmations, carried, superseded) = match &previous {
        Some(old) => {
            let id = tools_km::rel_cid(bundle, &old.concept_id);
            let carried = reuses(conn, &id, ext_i64(old, "path_reuses"));
            (
                ext_i64(old, "path_confirmations").max(1) + 1,
                carried,
                Some(id),
            )
        }
        None => (1, 0, None),
    };
    let mut concept = tools_km::create_memory(
        PATH_TYPE,
        &format!("{TITLE_PREFIX}{}", path.intent),
        &body(&path),
        None,
        PATH_SCORE,
        Some(REF_SESSION),
        Some(vec![PATH_TYPE.to_string(), path.tool.to_string()]),
        Some(PATH_SCORE),
        superseded.clone().map(|id| vec![id]),
        None,
    )?;
    let terms: Hash = path
        .terms
        .iter()
        .map(|(c, w)| (ys(c), Yaml::Real(format!("{w:?}"))))
        .collect();
    let steps: Vec<Yaml> = path.steps.iter().map(step_yaml).collect();
    concept.extensions.extend([
        ("path_tool".to_string(), ys(path.tool)),
        ("path_intent".to_string(), ys(path.intent)),
        ("path_entry".to_string(), ys(path.entry)),
        ("path_terms".to_string(), Yaml::Hash(terms)),
        ("path_steps".to_string(), Yaml::Array(steps)),
        (
            "path_confirmations".to_string(),
            Yaml::Integer(confirmations),
        ),
        ("path_reuses".to_string(), Yaml::Integer(carried)),
    ]);
    if let Some(story) = &path.story {
        let criteria = story
            .criteria
            .iter()
            .map(|criterion| {
                let mut hash = Hash::new();
                hash.insert(ys("id"), ys(&criterion.id));
                hash.insert(ys("status"), ys(&criterion.status));
                if criterion.inferred {
                    hash.insert(ys("inferred"), Yaml::Boolean(true));
                }
                Yaml::Hash(hash)
            })
            .collect();
        concept.extensions.extend([
            ("path_story".to_string(), ys(story.text)),
            ("path_criteria".to_string(), Yaml::Array(criteria)),
            ("path_fingerprint".to_string(), ys(&story.fingerprint)),
        ]);
        if story.implementations_missing {
            let mark = (IMPLEMENTATIONS_MISSING.to_string(), Yaml::Boolean(true));
            concept.extensions.extend([mark]);
        }
        if let Some(depth) = story.max_depth {
            let depth = (MAX_DEPTH.to_string(), Yaml::Integer(depth));
            concept.extensions.extend([depth]);
        }
    }
    if let Some(old) = &superseded {
        tools_km::inherit_accepted_links(bundle, &mut concept, std::slice::from_ref(old))?;
    }
    let memory = tools_km::store_memory(&mut concept, bundle, "tribal", None, Some(conn))?;
    if let Some(old) = &superseded {
        tools_km::mark_superseded(bundle, old, &memory)?;
    }
    Ok(Recorded {
        memory,
        confirmations,
        superseded,
        steps: path.steps.len(),
    })
}

/// Names from a recorded answer: backtick refs when present, else comma- or line-separated.
fn answer_names(answer: &str) -> Vec<String> {
    let quoted = tools_km::extract_symbol_refs(answer);
    let names: Vec<String> = if quoted.is_empty() {
        answer
            .split([',', '\n'])
            .map(|n| {
                n.trim()
                    .trim_start_matches(['-', '*', ' '])
                    .trim()
                    .to_string()
            })
            .filter(|n| !n.is_empty())
            .collect()
    } else {
        quoted
    };
    let mut unique = Vec::new();
    for name in names {
        let bare = name.strip_suffix("()").unwrap_or(&name).to_string();
        if !unique.contains(&bare) {
            unique.push(bare);
        }
    }
    unique
}

/// Record an accepted explore / search answer: `query` -> the symbols that answered it.
pub fn record_answer_text(
    conn: &Connection,
    bundle: &Bundle,
    tool: &str,
    query: &str,
    answer: &str,
) -> Result<String, ToolError> {
    if !matches!(tool, "explore" | SEARCH_TOOL) {
        return Err(ToolError(format!(
            "tool must be explore or search, got {tool:?}"
        )));
    }
    let mut steps = Vec::new();
    let mut unknown = Vec::new();
    for name in answer_names(answer) {
        let row = find_definition(conn, &name, 1)
            .map_err(|e| ToolError(e.to_string()))?
            .into_iter()
            .next();
        match row {
            Some(row) => steps.push(PathStep {
                symbol: row.name.clone(),
                qualified: row.qualified_name.clone(),
                file: row.file_path.clone(),
                line: row.line_start.unwrap_or(0),
                role: "result".to_string(),
                detail: String::new(),
                depth: 0,
                parent: None,
                id: Some(row.id.clone()),
                hash: None,
                inferred: None,
            }),
            None => unknown.push(name),
        }
    }
    if !unknown.is_empty() {
        return Err(ToolError(format!(
            "not in the graph: {}; name the symbols that answered the query",
            unknown.join(", ")
        )));
    }
    let vocab = Vocabulary::load(conn).map_err(|e| ToolError(e.to_string()))?;
    let entry = steps.first().map(|s| s.symbol.clone()).unwrap_or_default();
    let recorded = record(
        conn,
        bundle,
        &vocab,
        NewPath {
            tool,
            intent: query.trim(),
            terms: &query_terms(query, &Lexicon::load(bundle)),
            entry: &entry,
            steps,
            story: None,
        },
    )?;
    Ok(recorded.line(&format!("{tool} path for '{}'", query.trim())))
}

/// An accepted path answering a free-text query, with its symbols where they are now.
#[derive(Debug, Clone)]
pub struct CachedAnswer {
    pub provenance: Provenance,
    /// Each symbol once, in path order.
    pub symbols: Vec<SymbolRow>,
}

/// The best accepted path of any tool for `query` whose every symbol still resolves;
/// `writable` lets a stale path expire. The caller counts a reuse with
/// [`count_cached_reuse`] once it actually answers with the path.
pub fn lookup_cached_answer(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    query: &str,
    writable: bool,
) -> Option<CachedAnswer> {
    let how = Lookup {
        tools: &ALL_TOOLS,
        writable,
        count_reuse: false,
        lexicon: &Lexicon::load(bundle),
    };
    let hit = lookup_text(conn, bundle, workspace, query, &how)?;
    let mut seen = HashSet::new();
    let symbols = hit
        .located
        .into_iter()
        .map(|located| located.row)
        .filter(|row| seen.insert(row.id.clone()))
        .collect();
    Some(CachedAnswer {
        provenance: hit.provenance,
        symbols,
    })
}

/// Counts one reuse of the accepted path behind `answer`.
pub fn count_cached_reuse(conn: &Connection, answer: &CachedAnswer) {
    count_reuse(conn, &answer.provenance.memory);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_path_keeps_a_link_accepted_after_it_was_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conn =
            cairn_store::schema::open_initialized(&dir.path().join("store.kg")).expect("store");
        let bundle = Bundle::new(dir.path().join(".knowledge"));
        let id = "memory/tribal/path";
        let file = bundle.root.join(format!("{id}.md"));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        std::fs::write(&file, "---\ntype: T\n---\n\nbody\n").expect("write");
        let read_before = bundle.read_concept(id).expect("path");
        let linked = "---\ntype: T\nrelates_to: knowledge/spec/a\n---\n\nbody\n";
        std::fs::write(&file, linked).expect("accept");

        expire(&conn, &bundle, read_before);

        let expired = std::fs::read_to_string(&file).expect("read");
        assert!(expired.contains("knowledge/spec/a"), "{expired}");
        assert!(expired.contains("valid_until"), "{expired}");
    }

    #[test]
    fn answers_name_backtick_refs_or_listed_symbols() {
        assert_eq!(
            answer_names("Uses `createArticle` then `ArticleRepo.save()`."),
            ["createArticle", "ArticleRepo.save"]
        );
        assert_eq!(
            answer_names("- login\n- issueToken, login"),
            ["login", "issueToken"]
        );
    }
}
