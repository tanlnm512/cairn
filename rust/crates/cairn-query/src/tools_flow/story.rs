//! Story to flow: pick the entry a story describes, trace it into numbered steps with file:line
//! links and a Mermaid diagram, and judge each acceptance criterion against the traced source.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{Value, json};

use super::path_cache::{
    self, CriterionRecord, Hit, Lookup, NewPath, PathStep, Provenance, Recorded, StoryRecord,
};
use super::story_entry::{Candidate, Entry, Ranking, Route, candidates, stored_candidates};
use super::story_gaps::{Status, Verdict, judge};
use super::story_text::{ParsedStory, Vocabulary, concepts, parse_story, recognized};
use super::terms::{Lexicon, terms_line};
use crate::graph::inferred::inferred_callees;
use crate::graph::{FlowNode, SymbolRow, find_definition, find_definition_by_id, trace_flow_opts};
use crate::tools_km::{Bundle, ToolError};

/// A function called from this many sites that only calls other helpers is collapsed.
const HELPER_CALL_SITES: i64 = 3;
const SPAN_LINE_CAP: usize = 150;
const EXITS_SHOWN: usize = 12;
pub(crate) const DEFAULT_MAX_DEPTH: i64 = 8;
pub(crate) const CONFIRMED_WITHOUT_IMPLEMENTATIONS: &str = "implementations of an interface or \
    abstract class may be missing: they were not part of this flow when it was confirmed";

/// Caller choices for one story run.
#[derive(Clone)]
pub struct StoryOptions<'a> {
    /// Entry by handler name, route label (`DELETE /articles/:slug`) or symbol name.
    pub entry: Option<&'a str>,
    /// Entry by candidate id or symbol id.
    pub entry_id: Option<&'a str>,
    /// Candidates listed besides the traced entry.
    pub candidates: usize,
    pub max_depth: i64,
    /// Knowledge bundle holding accepted paths and business terms; None uses neither.
    pub bundle: Option<&'a Bundle>,
    /// Answer from an accepted path when one matches the story.
    pub cache: bool,
    /// Read business terms as the code words they stand for.
    pub terms: bool,
    /// A cache hit may count its reuse and a stale path may expire.
    pub writable: bool,
}

impl Default for StoryOptions<'_> {
    fn default() -> Self {
        Self {
            entry: None,
            entry_id: None,
            candidates: 3,
            max_depth: DEFAULT_MAX_DEPTH,
            bundle: None,
            cache: true,
            terms: true,
            writable: false,
        }
    }
}

/// Source lines per stored file, resolved against each repo root under the workspace.
pub(crate) struct Sources {
    workspace: PathBuf,
    roots: HashMap<String, String>,
    files: HashMap<(String, String), Option<Vec<String>>>,
}

impl Sources {
    pub fn new(conn: &Connection, workspace: &Path) -> Result<Self, rusqlite::Error> {
        let mut stmt = conn.prepare("SELECT id, path FROM repos")?;
        let roots = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(Self {
            workspace: workspace.to_path_buf(),
            roots,
            files: HashMap::new(),
        })
    }

    fn resolve(&self, repo: &str, path: &str) -> PathBuf {
        if Path::new(path).is_absolute() {
            return PathBuf::from(path);
        }
        let root = match self.roots.get(repo) {
            Some(root) if Path::new(root).is_absolute() => PathBuf::from(root),
            Some(root) => self.workspace.join(root),
            None => self.workspace.clone(),
        };
        root.join(path)
    }

    /// The file's path relative to the workspace; None when it lies outside.
    pub fn workspace_path(&self, repo: &str, path: &str) -> Option<String> {
        let full = self.resolve(repo, path);
        let rel = full.strip_prefix(&self.workspace).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    }

    pub fn lines(&mut self, repo: &str, path: &str) -> Option<&[String]> {
        let key = (repo.to_string(), path.to_string());
        if !self.files.contains_key(&key) {
            let content = std::fs::read_to_string(self.resolve(repo, path))
                .ok()
                .map(|text| text.lines().map(str::to_string).collect());
            self.files.insert(key.clone(), content);
        }
        self.files.get(&key).and_then(|lines| lines.as_deref())
    }
}

/// The mark of a step that only an inferred link leads to, directly or through a step above it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Inferred {
    /// Why the link that leads straight to the step exists; None below it.
    pub reason: Option<String>,
    /// An implementation in a test file.
    pub test: bool,
}

impl Inferred {
    fn of(node: &FlowNode) -> Option<Self> {
        node.inferred.then(|| Self {
            reason: node.reason.clone(),
            test: node.test,
        })
    }

    /// What follows the word "inferred": the reason and the test mark.
    pub fn details(&self) -> String {
        let reason = self.reason.iter().map(|reason| format!(" {reason}"));
        let test = self.test.then(|| " [test]".to_string());
        reason.chain(test).collect()
    }
}

/// One numbered flow step.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub n: usize,
    pub id: String,
    pub symbol: String,
    pub qualified: Option<String>,
    pub file: String,
    pub line: i64,
    pub role: &'static str,
    pub detail: String,
    pub depth: usize,
    pub parent: Option<usize>,
    pub evidence_lines: Vec<(i64, String)>,
    /// None for a precise step.
    pub inferred: Option<Inferred>,
}

/// One call of a step that no step or collapsed helper answers for: where the flow leaves the
/// repo, or an interface call whose implementations the story does not show.
#[derive(Debug, Clone)]
pub(crate) struct Exit {
    pub call: String,
    pub from: String,
    pub at: String,
    pub count: usize,
    /// The calling step is an inferred one.
    pub inferred: bool,
    /// The call has implementations in the store that the story does not show.
    pub implementations_missing: bool,
}

/// The pipeline's answer for one story.
#[derive(Debug)]
pub struct StoryFlow {
    text: String,
    story: ParsedStory,
    candidates: Vec<Candidate>,
    shown: usize,
    entry: Option<(Candidate, &'static str)>,
    steps: Vec<Step>,
    helpers: Vec<String>,
    /// Helpers only inferred steps call.
    inferred_helpers: Vec<String>,
    exits: Vec<Exit>,
    verdicts: Vec<Verdict>,
    truncated: bool,
    cached: Option<Provenance>,
    /// The confirmed flow behind a cached answer lacks implementations; its exits are not stored.
    confirmed_without_implementations: bool,
    /// The depth the steps were traced to; None for the default.
    max_depth: Option<i64>,
    /// Asked-for words neither the symbol names nor the traced lines carry.
    unknown_words: Vec<String>,
}

struct Helpers<'a> {
    conn: &'a Connection,
    memo: HashMap<String, bool>,
}

impl Helpers<'_> {
    fn is_helper(&mut self, id: &str) -> bool {
        if let Some(known) = self.memo.get(id) {
            return *known;
        }
        self.memo.insert(id.to_string(), false);
        let sites: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM edges WHERE target_id = ?1 AND kind IN ('calls', 'call')",
                [id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let helper = sites >= HELPER_CALL_SITES && {
            let callees: Vec<String> = self
                .conn
                .prepare(
                    "SELECT DISTINCT target_id FROM edges WHERE source_id = ?1 \
                     AND target_id IS NOT NULL AND kind IN ('calls', 'call') ORDER BY target_id",
                )
                .and_then(|mut stmt| {
                    stmt.query_map([id], |r| r.get(0))?
                        .collect::<Result<Vec<String>, _>>()
                })
                .unwrap_or_default();
            callees.iter().all(|callee| self.is_helper(callee))
        };
        self.memo.insert(id.to_string(), helper);
        helper
    }
}

struct Builder<'a> {
    conn: &'a Connection,
    sources: &'a mut Sources,
    helpers: Helpers<'a>,
    story_concepts: HashSet<String>,
    max_depth: i64,
    steps: Vec<Step>,
    helper_names: Vec<String>,
    inferred_helper_names: Vec<String>,
    /// Ids behind both lists of helper names.
    collapsed: HashSet<String>,
    truncated: bool,
}

/// The nodes of one trace the story shows, and the helpers it collapses.
#[derive(Default)]
struct Kept {
    nodes: Vec<FlowNode>,
    helpers: Vec<String>,
    inferred_helpers: Vec<String>,
    collapsed: Vec<String>,
}

/// `nodes` with each one below the node that calls it; callees of one node keep execution order.
fn below_callers(root_id: &str, mut nodes: Vec<FlowNode>) -> Vec<FlowNode> {
    nodes.sort_by_key(|n| std::cmp::Reverse(n.seq));
    let mut callees: HashMap<String, Vec<FlowNode>> = HashMap::new();
    for node in nodes {
        let caller = node.parent_id.clone().unwrap_or_default();
        callees.entry(caller).or_default().push(node);
    }
    let mut pending = callees.remove(root_id).unwrap_or_default();
    let mut out = Vec::new();
    while let Some(node) = pending.pop() {
        pending.extend(callees.remove(&node.id).unwrap_or_default());
        out.push(node);
    }
    out
}

fn push_new(names: &mut Vec<String>, found: Vec<String>) {
    for name in found {
        if !names.contains(&name) {
            names.push(name);
        }
    }
}

/// Body lines below the signature: the signature names types, not behavior.
fn span(sources: &mut Sources, row: &SymbolRow) -> Vec<(i64, String)> {
    let start = row.line_start.unwrap_or(0);
    let end = row.line_end.unwrap_or(start).max(start);
    let Some(lines) = sources.lines(&row.repo, &row.file_path) else {
        return Vec::new();
    };
    let first = if end > start { start + 1 } else { start };
    (first..=end)
        .take(SPAN_LINE_CAP)
        .filter_map(|n| {
            let text = lines.get(usize::try_from(n - 1).ok()?)?;
            Some((n, text.clone()))
        })
        .collect()
}

impl Builder<'_> {
    fn push(
        &mut self,
        row: &SymbolRow,
        role: &'static str,
        detail: String,
        depth: usize,
        parent: Option<usize>,
        inferred: Option<Inferred>,
    ) -> usize {
        let evidence_lines = span(self.sources, row);
        let n = self.steps.len() + 1;
        self.steps.push(Step {
            n,
            id: row.id.clone(),
            symbol: row.name.clone(),
            qualified: row.qualified_name.clone(),
            file: row.file_path.clone(),
            line: row.line_start.unwrap_or(0),
            role,
            detail,
            depth,
            parent,
            evidence_lines,
            inferred,
        });
        n
    }

    /// Kept nodes in execution order: helpers and everything reached through them are dropped,
    /// and so is an inferred node that stands in `precise`.
    fn kept_nodes(&mut self, root_id: &str, chain: &[FlowNode], precise: &HashSet<String>) -> Kept {
        let mut nodes: Vec<&FlowNode> = chain
            .iter()
            .filter(|n| n.seq > 0 && !n.id.starts_with("name:"))
            .filter(|n| !(n.inferred && precise.contains(&n.id)))
            .collect();
        nodes.sort_by_key(|n| (n.depth, n.seq));
        let mut kept_ids: HashSet<&str> = HashSet::from([root_id]);
        let mut kept = Kept::default();
        for node in nodes {
            let parent_kept = node
                .parent_id
                .as_deref()
                .is_some_and(|parent| kept_ids.contains(parent));
            if !parent_kept {
                continue;
            }
            // The story leads to every implementation, however many callers one has.
            let implementation = node.reason.is_some();
            if !implementation && self.helpers.is_helper(&node.id) {
                let helpers = if node.inferred {
                    &mut kept.inferred_helpers
                } else {
                    &mut kept.helpers
                };
                helpers.push(node.symbol.clone());
                kept.collapsed.push(node.id.clone());
                continue;
            }
            kept_ids.insert(&node.id);
            kept.nodes.push(node.clone());
        }
        kept.nodes = below_callers(root_id, kept.nodes);
        kept
    }

    /// The flow below `root`; empty for a middleware whose precise internals touch no story
    /// concept.
    fn trace_below(
        &mut self,
        root: &SymbolRow,
        relevant_only: bool,
    ) -> rusqlite::Result<Vec<FlowNode>> {
        let flow = trace_flow_opts(self.conn, &root.name, self.max_depth, Some(&root.id))
            .with_inferred(self.conn, self.max_depth)?;
        self.truncated |= flow.truncated;
        if relevant_only {
            let precise: Vec<FlowNode> =
                flow.chain.iter().filter(|n| !n.inferred).cloned().collect();
            let kept = self.kept_nodes(&root.id, &precise, &HashSet::new());
            let relevant = kept.nodes.iter().any(|n| {
                concepts(&n.symbol)
                    .iter()
                    .any(|c| self.story_concepts.contains(c))
            });
            if !relevant {
                return Ok(Vec::new());
            }
        }
        Ok(flow.chain)
    }

    /// Append the kept callees in `chain`, the flow below `root` (already step `root_n`).
    fn add_steps(
        &mut self,
        root: &SymbolRow,
        root_n: usize,
        chain: &[FlowNode],
        precise: &HashSet<String>,
    ) {
        let kept = self.kept_nodes(&root.id, chain, precise);
        push_new(&mut self.helper_names, kept.helpers);
        push_new(&mut self.inferred_helper_names, kept.inferred_helpers);
        self.collapsed.extend(kept.collapsed);
        let base_depth = self.steps[root_n - 1].depth;
        let mut numbered: HashMap<String, usize> = HashMap::from([(root.id.clone(), root_n)]);
        for node in kept.nodes {
            let Some(row) = find_definition_by_id(self.conn, &node.id) else {
                continue;
            };
            let parent = node
                .parent_id
                .as_ref()
                .and_then(|p| numbered.get(p).copied())
                .or(Some(root_n));
            let depth = base_depth + usize::try_from(node.depth).unwrap_or(0);
            let mark = Inferred::of(&node);
            let n = self.push(&row, "call", String::new(), depth, parent, mark);
            numbered.insert(node.id, n);
        }
    }

    fn build(&mut self, candidate: &Candidate) -> rusqlite::Result<()> {
        match &candidate.entry {
            Entry::Route(route) => {
                let detail = format!("{} {}", route.verb, route.path);
                let n = self.steps.len() + 1;
                self.steps.push(Step {
                    n,
                    id: route.owner.id.clone(),
                    symbol: route.owner.name.clone(),
                    qualified: route.owner.qualified_name.clone(),
                    file: route.owner.file_path.clone(),
                    line: route.line,
                    role: "route",
                    detail,
                    depth: 0,
                    parent: None,
                    evidence_lines: route
                        .text
                        .iter()
                        .enumerate()
                        .map(|(i, text)| (route.line + i as i64, text.clone()))
                        .collect(),
                    inferred: None,
                });
                let last = route.handlers.len().saturating_sub(1);
                let mut chains = Vec::new();
                for (i, handler) in route.handlers.iter().enumerate() {
                    chains.push(self.trace_below(handler, i < last)?);
                }
                // One handler can reach precisely what another reaches by an inferred link.
                let precise: HashSet<String> = chains
                    .iter()
                    .flatten()
                    .filter(|node| !node.inferred)
                    .map(|node| node.id.clone())
                    .chain(route.handlers.iter().map(|handler| handler.id.clone()))
                    .collect();
                let mut previous = n;
                for (i, (handler, chain)) in route.handlers.iter().zip(&chains).enumerate() {
                    let role = if i < last { "middleware" } else { "handler" };
                    let step = self.push(handler, role, String::new(), 1, Some(previous), None);
                    self.add_steps(handler, step, chain, &precise);
                    previous = step;
                }
            }
            Entry::Symbol(row) => {
                let step = self.push(row, "entry", String::new(), 0, None, None);
                let chain = self.trace_below(row, false)?;
                self.add_steps(row, step, &chain, &HashSet::new());
            }
        }
        Ok(())
    }
}

/// An unresolved call of one step.
struct OpenCall {
    name: String,
    line: Option<i64>,
    column: Option<i64>,
}

/// Name, line and column of a call that has inferred links.
type LinkedSite = (String, i64, i64);

/// The bare name in a stored SCIP name such as `OrderRepo#save` or `OrderRepo#save(+1`; None for a
/// parser's name, which has no type.
fn scip_member(name: &str) -> Option<&str> {
    let (_, member) = name.rsplit_once('#')?;
    Some(member.split('(').next().unwrap_or(member).trim_matches('`'))
}

/// A column of `line` counted in bytes, as links do, in the UTF-16 units of a SCIP index.
fn utf16_column(source: &[(i64, String)], line: i64, column: i64) -> Option<i64> {
    let (_, text) = source.iter().find(|(n, _)| *n == line)?;
    let before = text.get(..usize::try_from(column).ok()?)?;
    i64::try_from(before.encode_utf16().count()).ok()
}

/// The value of the site each call stands on; None for a call without inferred links.
fn values_at_sites(
    calls: &[OpenCall],
    sites: &BTreeMap<LinkedSite, bool>,
    source: &[(i64, String)],
) -> Vec<Option<bool>> {
    let mut values = vec![None; calls.len()];
    let mut open: Vec<(&LinkedSite, bool)> = sites.iter().map(|(site, v)| (site, *v)).collect();
    let mut scip: BTreeMap<(&str, i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, call) in calls.iter().enumerate() {
        if let Some(member) = scip_member(&call.name) {
            if let (Some(line), Some(column)) = (call.line, call.column) {
                scip.entry((member, line, column)).or_default().push(i);
            }
            continue;
        }
        // The column of a parser's edge is not that of the called name.
        let site = open
            .iter()
            .position(|((member, line, _), _)| *member == call.name && Some(*line) == call.line);
        values[i] = site.map(|site| open.remove(site).1);
    }
    let mut settle = |calls: Option<Vec<usize>>, value: bool| {
        for &call in calls.iter().flatten() {
            values[call] = Some(value);
        }
        calls.is_some()
    };
    open.retain(|&((member, line, column), value)| {
        let scip_column = utf16_column(source, *line, *column).unwrap_or(*column);
        !settle(scip.remove(&(member.as_str(), *line, scip_column)), value)
    });
    // A call broken over lines is linked at its first line, with the column of the name below it.
    open.retain(|&((member, line, column), value)| {
        let next = scip.range((member.as_str(), line + 1, 0)..).next();
        let below = next
            .map(|(&place, _)| place)
            .filter(|&(name, _, below_column)| name == member && below_column == *column);
        !settle(below.and_then(|place| scip.remove(&place)), value)
    });
    values
}

/// Unresolved calls of the steps, without those whose implementations are all steps or `collapsed`
/// helpers. Calls with missing implementations come first, then those of precise steps.
fn exits(
    conn: &Connection,
    steps: &[Step],
    collapsed: &HashSet<String>,
) -> rusqlite::Result<Vec<Exit>> {
    let shown: HashSet<&String> = steps.iter().map(|step| &step.id).chain(collapsed).collect();
    let mut out: Vec<Exit> = Vec::new();
    for step in steps.iter().filter(|s| s.role != "route") {
        // A test implementation is not followed.
        if step.inferred.as_ref().is_some_and(|mark| mark.test) {
            continue;
        }
        let calls: Vec<OpenCall> = conn
            .prepare(
                "SELECT target_name, line, \"column\" FROM edges \
                 WHERE source_id = ?1 AND target_id IS NULL AND kind IN ('calls', 'call') \
                 AND target_name IS NOT NULL ORDER BY line, target_name",
            )
            .and_then(|mut stmt| {
                stmt.query_map([&step.id], |r| {
                    Ok(OpenCall {
                        name: r.get(0)?,
                        line: r.get(1)?,
                        column: r.get(2)?,
                    })
                })?
                .collect()
            })
            .unwrap_or_default();
        let mut missing_at: BTreeMap<LinkedSite, bool> = BTreeMap::new();
        for link in inferred_callees(conn, &step.id)? {
            let site = (link.member, link.line, link.column);
            *missing_at.entry(site).or_default() |= !shown.contains(&link.target_id);
        }
        let inferred = step.inferred.is_some();
        let missing = values_at_sites(&calls, &missing_at, &step.evidence_lines);
        for (call, missing) in calls.into_iter().zip(missing) {
            if missing == Some(false) {
                continue;
            }
            let implementations_missing = missing.is_some();
            let at = format!("{}:{}", step.file, call.line.unwrap_or(step.line));
            match out.iter_mut().find(|e| {
                e.call == call.name
                    && e.inferred == inferred
                    && e.implementations_missing == implementations_missing
                    && (!implementations_missing || e.at == at)
            }) {
                Some(exit) => exit.count += 1,
                None => out.push(Exit {
                    call: call.name,
                    from: step.symbol.clone(),
                    at,
                    count: 1,
                    inferred,
                    implementations_missing,
                }),
            }
        }
    }
    out.sort_by_key(|exit| (!exit.implementations_missing, exit.inferred));
    Ok(out)
}

/// True when `wanted` (lower case) is the candidate's whole route label, with or without the
/// handlers.
fn has_route_label(candidate: &Candidate, wanted: &str) -> bool {
    let Entry::Route(route) = &candidate.entry else {
        return false;
    };
    let route_only = format!("{} {}", route.verb, route.path);
    [route_only, candidate.label()]
        .iter()
        .any(|label| label.to_ascii_lowercase() == wanted)
}

fn pick(
    conn: &Connection,
    sources: &mut Sources,
    ranking: &Ranking,
    opts: &StoryOptions<'_>,
) -> Result<Option<(Candidate, &'static str)>, rusqlite::Error> {
    let ranked = &ranking.ranked;
    if let Some(id) = opts.entry_id {
        if let Some(found) = ranked.iter().find(|c| c.id == id) {
            return Ok(Some((found.clone(), "entry_id")));
        }
        let entry = stored_candidates(conn, sources)?
            .into_iter()
            .find(|c| c.id == id)
            .or_else(|| find_definition_by_id(conn, id).map(Candidate::symbol));
        return Ok(entry.map(|entry| (entry, "entry_id")));
    }
    if let Some(name) = opts.entry {
        let wanted = name.trim().to_ascii_lowercase();
        // A whole label goes first: one route's label can be the start of another's.
        if let Some(found) = ranked.iter().find(|c| has_route_label(c, &wanted)) {
            return Ok(Some((found.clone(), "entry")));
        }
        let unranked = stored_candidates(conn, sources)?
            .into_iter()
            .find(|c| has_route_label(c, &wanted));
        if let Some(found) = unranked {
            return Ok(Some((found, "entry")));
        }
        let by_candidate = ranked.iter().chain(&ranking.cut).find(|c| {
            c.target()
                .is_some_and(|t| t.name.to_ascii_lowercase() == wanted)
                || c.label().to_ascii_lowercase().starts_with(&wanted)
        });
        if let Some(found) = by_candidate {
            return Ok(Some((found.clone(), "entry")));
        }
        let row = find_definition(conn, name, 20)?
            .into_iter()
            .find(|r| matches!(r.kind.as_str(), "function" | "method"));
        return Ok(row.map(|row| (Candidate::symbol(row), "entry")));
    }
    Ok(ranked.first().map(|c| (c.clone(), "auto")))
}

fn static_role(role: &str) -> &'static str {
    match role {
        "route" => "route",
        "middleware" => "middleware",
        "handler" => "handler",
        "entry" => "entry",
        _ => "call",
    }
}

/// The accepted path's entry, rebuilt from its located steps.
pub(crate) fn cached_entry(hit: &Hit) -> Option<Candidate> {
    let first = hit.located.first()?;
    let stored = hit.steps.first()?;
    if stored.role != "route" {
        return Some(Candidate::symbol(first.row.clone()));
    }
    let (verb, path) = stored.detail.split_once(' ')?;
    let handlers = hit
        .steps
        .iter()
        .zip(&hit.located)
        .filter(|(s, _)| matches!(s.role.as_str(), "middleware" | "handler"))
        .map(|(_, l)| l.row.clone())
        .collect();
    Some(Candidate {
        id: first.entry_id.clone(),
        entry: Entry::Route(Route {
            verb: verb.to_string(),
            path: path.to_string(),
            line: first.line,
            text: first.text.clone(),
            owner: first.row.clone(),
            handlers,
        }),
        score: 0.0,
        matched: Vec::new(),
    })
}

pub(crate) fn replay(sources: &mut Sources, hit: &Hit) -> Vec<Step> {
    hit.steps
        .iter()
        .zip(&hit.located)
        .enumerate()
        .map(|(i, (stored, located))| {
            let evidence_lines = if stored.role == "route" {
                (located.line..).zip(located.text.iter().cloned()).collect()
            } else {
                span(sources, &located.row)
            };
            Step {
                n: i + 1,
                id: located.row.id.clone(),
                symbol: located.row.name.clone(),
                qualified: located.row.qualified_name.clone(),
                file: located.row.file_path.clone(),
                line: located.line,
                role: static_role(&stored.role),
                detail: stored.detail.clone(),
                depth: stored.depth,
                parent: stored.parent,
                evidence_lines,
                inferred: stored.inferred.clone(),
            }
        })
        .collect()
}

/// Run the pipeline: answer from an accepted path when one matches, else rank entries, trace
/// the picked one; judge every criterion either way.
pub fn story_flow(
    conn: &Connection,
    workspace: &Path,
    text: &str,
    opts: &StoryOptions<'_>,
) -> Result<StoryFlow, rusqlite::Error> {
    let lexicon = match opts.bundle {
        Some(bundle) if opts.terms => Lexicon::load(bundle),
        _ => Lexicon::default(),
    };
    let story = parse_story(text, &lexicon);
    let vocab = Vocabulary::load(conn)?;
    let mut sources = Sources::new(conn, workspace)?;
    let chosen = opts.entry.is_some() || opts.entry_id.is_some();
    if opts.cache
        && !chosen
        && let Some(bundle) = opts.bundle
    {
        let how = Lookup {
            tools: &["story"],
            writable: opts.writable,
            count_reuse: opts.writable,
            lexicon: &lexicon,
        };
        if let Some(hit) =
            path_cache::lookup(conn, bundle, &mut sources, &story.weights, &vocab, &how)
            && let Some(entry) = cached_entry(&hit)
        {
            let steps = replay(&mut sources, &hit);
            let verdicts = judge(&story, &steps, &vocab);
            return Ok(StoryFlow {
                unknown_words: unknown_words(&story, &steps, &vocab),
                text: text.to_string(),
                story,
                shown: 0,
                candidates: Vec::new(),
                entry: Some((entry, "cached")),
                steps,
                helpers: Vec::new(),
                inferred_helpers: Vec::new(),
                exits: Vec::new(),
                verdicts,
                truncated: false,
                cached: Some(hit.provenance),
                confirmed_without_implementations: hit.implementations_missing,
                max_depth: hit.max_depth,
            });
        }
    }
    let ranking = candidates(conn, &mut sources, &story, &vocab)?;
    let entry = pick(conn, &mut sources, &ranking, opts)?;
    let mut flow = trace(
        conn,
        &mut sources,
        text,
        story,
        &vocab,
        entry,
        opts.max_depth,
    )?;
    flow.shown = opts.candidates;
    flow.candidates = ranking.ranked;
    Ok(flow)
}

/// Trace the story from `entry` (a confirmed flow's own entry), skipping the ranking.
pub(crate) fn trace_entry(
    conn: &Connection,
    workspace: &Path,
    text: &str,
    lexicon: &Lexicon,
    entry: Candidate,
    max_depth: i64,
) -> Result<StoryFlow, rusqlite::Error> {
    let vocab = Vocabulary::load(conn)?;
    let mut sources = Sources::new(conn, workspace)?;
    trace(
        conn,
        &mut sources,
        text,
        parse_story(text, lexicon),
        &vocab,
        Some((entry, "entry")),
        max_depth,
    )
}

fn trace(
    conn: &Connection,
    sources: &mut Sources,
    text: &str,
    story: ParsedStory,
    vocab: &Vocabulary,
    entry: Option<(Candidate, &'static str)>,
    max_depth: i64,
) -> Result<StoryFlow, rusqlite::Error> {
    let mut builder = Builder {
        conn,
        sources,
        helpers: Helpers {
            conn,
            memo: HashMap::new(),
        },
        story_concepts: story.weights.keys().cloned().collect(),
        max_depth: max_depth.clamp(1, 20),
        steps: Vec::new(),
        helper_names: Vec::new(),
        inferred_helper_names: Vec::new(),
        collapsed: HashSet::new(),
        truncated: false,
    };
    if let Some((candidate, _)) = &entry {
        builder.build(candidate)?;
    }
    let (steps, helpers, truncated) = (builder.steps, builder.helper_names, builder.truncated);
    let mut inferred_helpers = builder.inferred_helper_names;
    inferred_helpers.retain(|name| !helpers.contains(name));
    let exits = exits(conn, &steps, &builder.collapsed)?;
    let verdicts = if steps.is_empty() {
        Vec::new()
    } else {
        judge(&story, &steps, vocab)
    };
    Ok(StoryFlow {
        unknown_words: unknown_words(&story, &steps, vocab),
        text: text.to_string(),
        story,
        shown: 0,
        candidates: Vec::new(),
        entry,
        steps,
        helpers,
        inferred_helpers,
        exits,
        verdicts,
        truncated,
        cached: None,
        confirmed_without_implementations: false,
        max_depth: Some(max_depth).filter(|depth| *depth != DEFAULT_MAX_DEPTH),
    })
}

/// Words the story asks about that the code never uses, in alphabetical order.
fn unknown_words(story: &ParsedStory, steps: &[Step], vocab: &Vocabulary) -> Vec<String> {
    let traced: HashSet<String> = steps
        .iter()
        .flat_map(|s| &s.evidence_lines)
        .flat_map(|(_, text)| concepts(text))
        .collect();
    let mut words: Vec<String> = story
        .asked()
        .filter(|c| !vocab.names(c) && !traced.contains(*c) && !recognized(c))
        .map(|c| story.word(c).to_string())
        .collect();
    words.sort();
    words.dedup();
    words
}

/// The source a step covers, hashed with where it sits.
pub(crate) fn step_hash(step: &Step) -> String {
    let mut text = format!("{}:{}\n", step.file, step.line);
    for (n, line) in &step.evidence_lines {
        text.push_str(&format!("{n}\t{line}\n"));
    }
    sha256_hex(&text)
}

/// One hash over every step's source: equal only while the flow's code is unchanged.
pub(crate) fn fingerprint(steps: &[Step]) -> String {
    sha256_hex(&steps.iter().map(step_hash).collect::<Vec<_>>().join("\n"))
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// Run the story and store its flow as a confirmed path (the MCP `record_memory` type=flow).
pub fn confirm_story_text(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    text: &str,
    opts: &StoryOptions<'_>,
) -> Result<String, ToolError> {
    let opts = StoryOptions {
        bundle: Some(bundle),
        ..opts.clone()
    };
    let flow = story_flow(conn, workspace, text, &opts).map_err(|e| ToolError(e.to_string()))?;
    if !flow.traced() {
        return Err(ToolError(
            "no entry point matches this story; pass entry_id from a story report".into(),
        ));
    }
    let recorded = flow.confirm(conn, bundle)?;
    Ok(recorded.line(&format!("story flow '{}'", flow.story.title)))
}

fn mermaid_label(step: &Step) -> String {
    let mut label = if step.detail.is_empty() {
        format!("{}. {}", step.n, step.symbol)
    } else {
        format!("{}. {} {}", step.n, step.symbol, step.detail)
    };
    if let Some(mark) = &step.inferred {
        label.push_str(&format!(" (inferred){}", mark.details()));
    }
    label.replace('"', "#quot;")
}

pub(crate) fn mermaid(steps: &[Step]) -> String {
    let mut out = vec!["flowchart TD".to_string()];
    for step in steps {
        out.push(format!("  s{}[\"{}\"]", step.n, mermaid_label(step)));
    }
    for step in steps {
        if let Some(parent) = step.parent {
            out.push(format!("  s{parent} --> s{}", step.n));
        }
    }
    out.join("\n")
}

impl StoryFlow {
    /// True when an entry was picked and traced.
    pub fn traced(&self) -> bool {
        !self.steps.is_empty()
    }

    /// Where a cached answer came from; None for a fresh search.
    pub fn cached(&self) -> Option<&Provenance> {
        self.cached.as_ref()
    }

    /// Store this flow as a confirmed story path, keyed to the symbols its steps name.
    pub fn confirm(&self, conn: &Connection, bundle: &Bundle) -> Result<Recorded, ToolError> {
        let Some((entry, _)) = &self.entry else {
            return Err(ToolError("no traced flow to confirm".into()));
        };
        let vocab = Vocabulary::load(conn).map_err(|e| ToolError(e.to_string()))?;
        let steps = self
            .steps
            .iter()
            .map(|s| PathStep {
                symbol: s.symbol.clone(),
                qualified: s.qualified.clone(),
                file: s.file.clone(),
                line: s.line,
                role: s.role.to_string(),
                detail: s.detail.clone(),
                depth: s.depth,
                parent: s.parent,
                id: Some(s.id.clone()),
                hash: Some(step_hash(s)),
                inferred: s.inferred.clone(),
            })
            .collect();
        let criteria = self
            .verdicts
            .iter()
            .map(|v| CriterionRecord {
                id: v.id.clone(),
                status: v.status.as_str().to_string(),
                inferred: v.inferred,
            })
            .collect();
        path_cache::record(
            conn,
            bundle,
            &vocab,
            NewPath {
                tool: "story",
                intent: &self.story.title,
                terms: &self.story.weights,
                entry: &entry.label(),
                steps,
                story: Some(StoryRecord {
                    text: &self.text,
                    criteria,
                    fingerprint: fingerprint(&self.steps),
                    implementations_missing: self.implementations_missing(),
                    max_depth: self.max_depth,
                }),
            },
        )
    }

    pub(crate) fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub(crate) fn verdicts(&self) -> &[Verdict] {
        &self.verdicts
    }

    /// The text of the criterion with `id`.
    pub(crate) fn criterion(&self, id: &str) -> Option<&str> {
        self.story
            .criteria
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.text.as_str())
    }

    pub fn mermaid(&self) -> String {
        mermaid(&self.steps)
    }

    fn words(&self, concepts: &[String]) -> String {
        concepts
            .iter()
            .map(|c| self.story.word(c))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn to_text(&self) -> String {
        let mut out = vec![format!("Story: {}", self.story.title)];
        let Some((entry, picked)) = &self.entry else {
            out.push(
                "No entry point matches this story. Name one with --entry / entry, or check that \
                 the repo is indexed."
                    .to_string(),
            );
            return out.join("\n");
        };
        out.push(format!(
            "Entry: {}  {}  [{picked}; id={}]",
            entry.label(),
            entry.at(),
            entry.id
        ));
        if let Some(cached) = &self.cached {
            out.push(cached.line("--no-cache (cache=false)"));
        }
        let used = self.story.terms_used();
        if !used.is_empty() {
            out.push(terms_line(used));
        }
        let others: Vec<&Candidate> = self
            .candidates
            .iter()
            .filter(|c| c.id != entry.id)
            .take(self.shown)
            .collect();
        if !others.is_empty() {
            out.push("Other candidates (pick with --entry-id / entry_id):".to_string());
            for c in others {
                out.push(format!(
                    "  {:.2}  {}  {}  id={}  [{}]",
                    c.score,
                    c.label(),
                    c.at(),
                    c.id,
                    self.words(&c.matched)
                ));
            }
        }
        out.push("Steps:".to_string());
        for step in &self.steps {
            let indent = "  ".repeat(step.depth);
            let role = match step.role {
                "call" => String::new(),
                role if step.detail.is_empty() => format!("  {role}"),
                role => format!("  {role} {}", step.detail),
            };
            let mark = step
                .inferred
                .as_ref()
                .map(|mark| format!("  inferred{}", mark.details()))
                .unwrap_or_default();
            out.push(format!(
                "  {}. {indent}{}  {}:{}{role}{mark}",
                step.n, step.symbol, step.file, step.line
            ));
        }
        if self.truncated {
            out.push("  (trace truncated at the node or per-node callee limit)".to_string());
        }
        if self.confirmed_without_implementations {
            out.push(format!("  ({CONFIRMED_WITHOUT_IMPLEMENTATIONS})"));
        } else if self.implementations_missing() {
            out.push(
                "  (implementations of an interface or abstract class may be missing; \
                 their calls stand under \"Leaves the repo\")"
                    .to_string(),
            );
        }
        let inferred_helpers = self
            .inferred_helpers
            .iter()
            .map(|name| format!("{name} (inferred)"));
        let helpers: Vec<String> = self
            .helpers
            .iter()
            .cloned()
            .chain(inferred_helpers)
            .collect();
        if !helpers.is_empty() {
            out.push(format!("Helpers (collapsed): {}", helpers.join(", ")));
        }
        if !self.exits.is_empty() {
            let shown: Vec<String> = self
                .exits
                .iter()
                .take(EXITS_SHOWN)
                .map(|e| {
                    let mark = if e.inferred { ", inferred" } else { "" };
                    let missing = if e.implementations_missing {
                        ", implementations not shown"
                    } else {
                        ""
                    };
                    format!("{} ({} {}{mark}{missing})", e.call, e.from, e.at)
                })
                .collect();
            let more = self.exits.len().saturating_sub(EXITS_SHOWN);
            let tail = if more > 0 {
                format!(" +{more} more")
            } else {
                String::new()
            };
            out.push(format!(
                "Leaves the repo (unresolved calls): {}{tail}",
                shown.join(", ")
            ));
        }
        if !self.verdicts.is_empty() {
            out.push("Criteria:".to_string());
        }
        for verdict in &self.verdicts {
            let mark = if verdict.inferred { " (inferred)" } else { "" };
            let status = match verdict.status {
                Status::Found => "found",
                Status::NotFound => "NOT FOUND",
                Status::Unclear => "unclear",
            };
            let status = format!("{status}{mark}");
            let line = match &verdict.evidence {
                Some(e) => {
                    let lacks = if verdict.missing.is_empty() || verdict.status == Status::Found {
                        String::new()
                    } else {
                        format!("  (lacks: {})", self.words(&verdict.missing))
                    };
                    format!(
                        "step {} {}  {}:{}  {}{lacks}",
                        e.step, e.symbol, e.file, e.line, e.text
                    )
                }
                None if verdict.missing.is_empty() => "no distinctive term to look for".to_string(),
                None => format!("no traced step mentions: {}", self.words(&verdict.missing)),
            };
            out.push(format!("  {} {status:<9} {line}", verdict.id));
        }
        if !self.unknown_words.is_empty() {
            out.push(format!(
                "Words not in the code: {}",
                self.unknown_words.join(", ")
            ));
        }
        out.push("Diagram:".to_string());
        out.push(self.mermaid());
        out.join("\n")
    }

    fn implementations_missing(&self) -> bool {
        self.confirmed_without_implementations
            || self.exits.iter().any(|exit| exit.implementations_missing)
    }

    pub fn to_json(&self) -> Value {
        let candidate = |c: &Candidate| {
            json!({
                "id": c.id,
                "label": c.label(),
                "at": c.at(),
                "score": c.score,
                "matched": c.matched.iter().map(|m| self.story.word(m)).collect::<Vec<_>>(),
            })
        };
        let entry = self.entry.as_ref().map(|(c, picked)| {
            let mut value = candidate(c);
            value["picked"] = json!(picked);
            value
        });
        let others: Vec<Value> = self
            .candidates
            .iter()
            .filter(|c| self.entry.as_ref().is_none_or(|(e, _)| e.id != c.id))
            .take(self.shown)
            .map(candidate)
            .collect();
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(|s| {
                let mut value = json!({
                    "n": s.n,
                    "symbol": s.symbol,
                    "file": s.file,
                    "line": s.line,
                    "role": s.role,
                    "depth": s.depth,
                });
                if !s.detail.is_empty() {
                    value["detail"] = json!(s.detail);
                }
                if let Some(parent) = s.parent {
                    value["parent"] = json!(parent);
                }
                if let Some(mark) = &s.inferred {
                    value["inferred"] = json!(true);
                    if let Some(reason) = &mark.reason {
                        value["reason"] = json!(reason);
                    }
                    if mark.test {
                        value["test"] = json!(true);
                    }
                }
                value
            })
            .collect();
        let criteria: Vec<Value> = self
            .verdicts
            .iter()
            .map(|v| {
                let mut value = json!({
                    "id": v.id,
                    "status": v.status.as_str(),
                    "evidence": v.evidence.as_ref().map(|e| json!({
                        "step": e.step,
                        "symbol": e.symbol,
                        "file": e.file,
                        "line": e.line,
                        "text": e.text,
                    })),
                    "missing": v.missing.iter().map(|m| self.story.word(m)).collect::<Vec<_>>(),
                });
                if v.inferred {
                    value["inferred"] = json!(true);
                }
                value
            })
            .collect();
        let exits: Vec<Value> = self
            .exits
            .iter()
            .map(|e| {
                let mut value =
                    json!({"call": e.call, "from": e.from, "at": e.at, "count": e.count});
                if e.inferred {
                    value["inferred"] = json!(true);
                }
                if e.implementations_missing {
                    value["implementations_missing"] = json!(true);
                }
                value
            })
            .collect();
        let mut out = json!({
            "story": {"title": self.story.title, "criteria": self.story.criteria.len()},
            "entry": entry,
            "candidates": others,
            "steps": steps,
            "helpers": self.helpers,
            "exits": exits,
            "criteria": criteria,
            "truncated": self.truncated,
            "mermaid": self.mermaid(),
        });
        if self.implementations_missing() {
            out["implementations_missing"] = json!(true);
        }
        if !self.inferred_helpers.is_empty() {
            out["inferred_helpers"] = json!(self.inferred_helpers);
        }
        if let Some(cached) = &self.cached {
            out["cached"] = cached.to_json();
        }
        let used = self.story.terms_used();
        if !used.is_empty() {
            out["terms_used"] = used
                .iter()
                .map(|u| json!({"phrase": u.phrase, "term": u.term, "code": u.code}))
                .collect();
        }
        if !self.unknown_words.is_empty() {
            out["unknown_words"] = json!(self.unknown_words);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTES: &str =
        "export function mountRoutes(router) {\n  router.delete(\"/items/:id\", removeItem);\n}\n";
    const ITEMS: &str = "export function removeItem(req, res) {\n  const item = findItem(req.params.id);\n  if (!item) {\n    throw notFound(\"item\");\n  }\n  deleteItem(item.id);\n}\nexport function findItem(id) {\n  return null;\n}\nexport function deleteItem(id) {\n  return id;\n}\nexport function notFound(what) {\n  return what;\n}\n";

    fn fixture() -> (PathBuf, Connection) {
        static FIXTURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cairn-story-{}-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("routes.ts"), ROUTES).expect("routes");
        std::fs::write(dir.join("items.ts"), ITEMS).expect("items");
        let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("db");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
               ('fr', 'r', 'routes.ts', 'typescript'), ('fi', 'r', 'items.ts', 'typescript');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) VALUES
               ('mount', 'fr', 'mountRoutes', 'mountRoutes', 'function', 1, 3),
               ('remove', 'fi', 'removeItem', 'removeItem', 'function', 1, 7),
               ('find', 'fi', 'findItem', 'findItem', 'function', 8, 10),
               ('del', 'fi', 'deleteItem', 'deleteItem', 'function', 11, 13),
               ('nf', 'fi', 'notFound', 'notFound', 'function', 14, 16);
             INSERT INTO edges (id, source_id, target_id, target_name, kind, line, resolution) VALUES
               ('e1', 'mount', NULL, 'delete', 'calls', 2, 'unresolved'),
               ('e2', 'remove', 'find', 'findItem', 'calls', 2, 'exact'),
               ('e3', 'remove', 'nf', 'notFound', 'calls', 4, 'exact'),
               ('e4', 'remove', 'del', 'deleteItem', 'calls', 6, 'exact'),
               ('e5', 'remove', NULL, 'audit', 'calls', 6, 'unresolved');
             INSERT INTO imports (id, file_id, imported_path, line) VALUES ('i1', 'fr', './items', 1);",
        )
        .expect("rows");
        (dir, conn)
    }

    #[test]
    fn story_traces_the_route_and_judges_each_criterion() {
        let (dir, conn) = fixture();
        let story = "# Delete an item\n\nAs an owner, I want to delete an item.\n\n\
                     ## Acceptance criteria\n\n\
                     1. Deleting an item that does not exist returns not found.\n\
                     2. Only the owner can delete it; anyone else is forbidden.\n";
        let flow = story_flow(&conn, &dir, story, &StoryOptions::default()).expect("story");
        let json = flow.to_json();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(json["entry"]["label"], "DELETE /items/:id -> removeItem");
        let steps: Vec<(&str, &str)> = json["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .map(|s| (s["symbol"].as_str().unwrap(), s["role"].as_str().unwrap()))
            .collect();
        assert_eq!(
            steps,
            [
                ("mountRoutes", "route"),
                ("removeItem", "handler"),
                ("findItem", "call"),
                ("notFound", "call"),
                ("deleteItem", "call"),
            ]
        );
        assert_eq!(json["steps"][0]["line"], 2);
        assert_eq!(json["exits"][0]["call"], "audit");
        let criteria = &json["criteria"];
        assert_eq!(criteria[0]["status"], "found");
        assert_eq!(criteria[0]["evidence"]["symbol"], "removeItem");
        assert_eq!(criteria[0]["evidence"]["line"], 4);
        assert_eq!(criteria[1]["status"], "not_found");
        assert!(flow.mermaid().contains("s1 --> s2"));
    }

    fn symbols(flow: &StoryFlow) -> Vec<(String, i64)> {
        flow.steps
            .iter()
            .map(|s| (s.symbol.clone(), s.line))
            .collect()
    }

    #[test]
    fn a_confirmed_flow_answers_again_until_a_step_symbol_is_renamed() {
        let (dir, conn) = fixture();
        let bundle = Bundle::new(dir.join(".knowledge"));
        let opts = StoryOptions {
            bundle: Some(&bundle),
            writable: true,
            ..StoryOptions::default()
        };
        let story = "# Delete an item\n\nAC1: Deleting a missing item returns not found.\n";
        let fresh = story_flow(&conn, &dir, story, &opts).expect("fresh");
        assert!(fresh.cached().is_none());
        let first = fresh.confirm(&conn, &bundle).expect("confirm");
        assert_eq!((first.confirmations, first.steps), (1, 5));

        let cached = story_flow(&conn, &dir, story, &opts).expect("cached");
        let provenance = cached.cached().expect("answered from the confirmed flow");
        assert_eq!(provenance.memory, first.memory);
        assert_eq!(symbols(&cached), symbols(&fresh));
        assert_eq!(cached.to_json()["criteria"][0]["status"], "found");
        assert!(
            cached.to_json()["candidates"]
                .as_array()
                .expect("list")
                .is_empty()
        );

        let again = cached.confirm(&conn, &bundle).expect("reconfirm");
        assert_eq!(again.confirmations, 2);
        assert_eq!(again.superseded.as_deref(), Some(first.memory.as_str()));
        let reused = story_flow(&conn, &dir, story, &opts).expect("reused");
        assert_eq!(reused.cached().expect("hit").reuses, 1);

        conn.execute_batch(
            "UPDATE symbols SET name = 'eraseItem', qualified_name = 'eraseItem' WHERE id = 'del';",
        )
        .expect("rename");
        let renamed = story_flow(&conn, &dir, story, &opts).expect("renamed");
        let expired = bundle.read_concept(&again.memory).expect("path memory");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(renamed.cached().is_none());
        assert!(renamed.steps.iter().any(|s| s.symbol == "eraseItem"));
        assert!(expired.ext_str("valid_until").is_some());
    }

    #[test]
    fn a_recheck_reports_changed_code_new_gaps_and_lost_anchors_against_the_stored_story() {
        use crate::tools_flow::{Health, confirmed_flows, recheck};
        let (dir, conn) = fixture();
        let bundle = Bundle::new(dir.join(".knowledge"));
        let story =
            "# Delete an item\n\nAC1: Deleting an item that does not exist returns not found.\n";
        let fresh = story_flow(&conn, &dir, story, &StoryOptions::default()).expect("fresh");
        fresh.confirm(&conn, &bundle).expect("confirm");
        let flows = confirmed_flows(&bundle);
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].story.as_deref(), Some(story));
        let check =
            || recheck(&conn, &dir, &bundle, &confirmed_flows(&bundle)[0], 8).expect("recheck");
        assert_eq!(check().health, Health::Unchanged, "{:?}", check());

        std::fs::write(
            dir.join("items.ts"),
            ITEMS.replace(
                "  if (!item) {\n    throw notFound(\"item\");\n  }\n",
                "  audit(item);\n  audit(item);\n  audit(item);\n",
            ),
        )
        .expect("edit");
        conn.execute_batch("DELETE FROM edges WHERE id = 'e3';")
            .expect("reindex");
        let drifted = check();
        assert_eq!(drifted.health, Health::Drifted, "{drifted:?}");
        assert!(
            drifted.changed.iter().any(|c| c.starts_with("removeItem")),
            "{drifted:?}"
        );
        assert_eq!(drifted.removed, ["notFound (items.ts)"]);
        assert_eq!(drifted.new_gaps.len(), 1, "{drifted:?}");
        assert!(drifted.new_gaps[0].starts_with("AC1 "), "{drifted:?}");

        conn.execute_batch("UPDATE symbols SET name = 'eraseItem' WHERE id = 'del';")
            .expect("rename");
        let broken = check();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(broken.health, Health::Broken, "{broken:?}");
        assert!(
            broken
                .missing
                .contains(&"deleteItem (items.ts)".to_string()),
            "{broken:?}"
        );
    }

    const CONTROLLER: &str = "@Controller(\"orders\")
export class OrdersController {
  @Post()
  create(order) {
    return this.orders.create(order);
  }
  @Post([\"bulk\", \"import\"])
  importAll(orders) {
    return this.orders.create(orders);
  }
}
";
    const SERVICE: &str = "export class OrdersService {
  create(order) {
    if (!order.total) throw new ValidationError(\"total\");
    this.repo.save(order); this.backup.save(order);
    this.trail.record(order);
  }
}
";
    const REPO: &str = "export interface OrderRepo { save(order); }
export class SqlOrderRepo implements OrderRepo {
  save(order) {
    return encrypt(order);
  }
}
export class FileOrderRepo implements OrderRepo {
  save(order) {
    if (order.total < this.minimum) throw new ValidationError(\"total\");
    this.disk.append(order);
  }
}
export function encrypt(order) {
  return hash(order.card);
}
";
    const SPEC: &str = "export class FakeOrderRepo implements OrderRepo {
  save(order) {
    this.rows.push(order);
  }
}
";

    /// Two routes reach `OrdersService.create`, which saves through the interface `OrderRepo`.
    fn shop() -> (PathBuf, Connection) {
        let (dir, conn) = fixture();
        for (name, text) in [
            ("orders.controller.ts", CONTROLLER),
            ("orders.service.ts", SERVICE),
            ("order.repo.ts", REPO),
            ("orders.spec.ts", SPEC),
        ] {
            std::fs::write(dir.join(name), text).expect("source");
        }
        cairn_store::schema::create_type_links(&conn).expect("type links");
        conn.execute_batch(
            "INSERT INTO files (id, repo_id, path, language) VALUES
               ('fc', 'r', 'orders.controller.ts', 'typescript'),
               ('fs', 'r', 'orders.service.ts', 'typescript'),
               ('fo', 'r', 'order.repo.ts', 'typescript'),
               ('ft', 'r', 'orders.spec.ts', 'typescript');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) VALUES
               ('C.create', 'fc', 'create', 'OrdersController.create', 'method', 4, 6),
               ('C.import', 'fc', 'importAll', 'OrdersController.importAll', 'method', 8, 10),
               ('S.create', 'fs', 'create', 'OrdersService.create', 'method', 2, 6),
               ('OrderRepo', 'fo', 'OrderRepo', 'OrderRepo', 'interface', 1, 1),
               ('Sql', 'fo', 'SqlOrderRepo', 'SqlOrderRepo', 'class', 2, 6),
               ('Sql.save', 'fo', 'save', 'SqlOrderRepo.save', 'method', 3, 5),
               ('File', 'fo', 'FileOrderRepo', 'FileOrderRepo', 'class', 7, 12),
               ('File.save', 'fo', 'save', 'FileOrderRepo.save', 'method', 8, 11),
               ('encrypt', 'fo', 'encrypt', 'encrypt', 'function', 13, 15),
               ('Fake', 'ft', 'FakeOrderRepo', 'FakeOrderRepo', 'class', 1, 5),
               ('Fake.save', 'ft', 'save', 'FakeOrderRepo.save', 'method', 2, 4);
             INSERT INTO edges (id, source_id, target_id, target_name, kind, line) VALUES
               ('h1', 'Sql', 'Sql.save', 'save', 'contains', 3),
               ('h2', 'File', 'File.save', 'save', 'contains', 8),
               ('h3', 'Fake', 'Fake.save', 'save', 'contains', 2),
               ('o1', 'C.create', 'S.create', 'create', 'calls', 5),
               ('o2', 'C.import', 'S.create', 'create', 'calls', 9),
               ('o3', 'S.create', NULL, 'save', 'calls', 4),
               ('o4', 'S.create', NULL, 'save', 'calls', 4),
               ('o5', 'S.create', NULL, 'record', 'calls', 5),
               ('o6', 'Sql.save', 'encrypt', 'encrypt', 'calls', 4),
               ('o7', 'File.save', NULL, 'append', 'calls', 10),
               ('o8', 'Fake.save', NULL, 'push', 'calls', 3);
             INSERT INTO routes (handler_id, method, path, line) VALUES
               ('C.create', 'POST', '/orders', 3),
               ('C.import', 'POST', '/orders/bulk', 7), ('C.import', 'POST', '/orders/import', 7);
             INSERT INTO inferred_links VALUES
               ('S.create', 4, 14, 'save', 'Sql.save', 'OrderRepo', 'Sql'),
               ('S.create', 4, 14, 'save', 'File.save', 'OrderRepo', 'File'),
               ('S.create', 4, 14, 'save', 'Fake.save', 'OrderRepo', 'Fake');",
        )
        .expect("shop rows");
        (dir, conn)
    }

    const ORDER_STORY: &str = "# Take an order\n\n\
        AC1: An order total below the minimum is a validation error.\n\
        AC2: The card number is hashed.\n";

    fn lines_between<'a>(text: &'a str, from: &str, to: &str) -> Vec<&'a str> {
        text.lines()
            .skip_while(|line| *line != from)
            .skip(1)
            .take_while(|line| *line != to)
            .collect()
    }

    #[test]
    fn a_route_story_marks_the_steps_only_an_inferred_link_reaches() {
        let (dir, conn) = shop();
        let opts = StoryOptions {
            entry: Some("POST /orders"),
            ..StoryOptions::default()
        };
        let flow = story_flow(&conn, &dir, ORDER_STORY, &opts).expect("story");
        let _ = std::fs::remove_dir_all(&dir);

        let text = flow.to_text();
        assert_eq!(
            lines_between(&text, "Steps:", "Words not in the code: below, take"),
            [
                "  1. create  orders.controller.ts:3  route POST /orders",
                "  2.   create  orders.controller.ts:4  handler",
                "  3.     create  orders.service.ts:2",
                "  4.       save  order.repo.ts:8  inferred via OrderRepo, implemented by FileOrderRepo",
                "  5.       save  order.repo.ts:3  inferred via OrderRepo, implemented by SqlOrderRepo",
                "  6.         encrypt  order.repo.ts:13  inferred",
                "  7.       save  orders.spec.ts:2  inferred via OrderRepo, implemented by FakeOrderRepo [test]",
                "Leaves the repo (unresolved calls): save (create orders.service.ts:4), \
                 record (create orders.service.ts:5), append (save order.repo.ts:10, inferred)",
                "Criteria:",
                "  AC1 found     step 3 create  orders.service.ts:3  \
                 if (!order.total) throw new ValidationError(\"total\");",
                "  AC2 found (inferred) step 6 encrypt  order.repo.ts:14  return hash(order.card);",
            ]
        );
        let diagram = flow.mermaid();
        for line in [
            "  s3[\"3. create\"]",
            "  s5[\"5. save (inferred) via OrderRepo, implemented by SqlOrderRepo\"]",
            "  s6[\"6. encrypt (inferred)\"]",
            "  s2 --> s3",
            "  s3 --> s5",
            "  s5 --> s6",
        ] {
            assert!(diagram.lines().any(|l| l == line), "{line} in {diagram}");
        }

        let json = flow.to_json();
        let marks: Vec<Value> = json["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .map(|s| json!([s["parent"], s["inferred"], s["reason"], s["test"]]))
            .collect();
        assert_eq!(
            json!(marks),
            json!([
                [null, null, null, null],
                [1, null, null, null],
                [2, null, null, null],
                [3, true, "via OrderRepo, implemented by FileOrderRepo", null],
                [3, true, "via OrderRepo, implemented by SqlOrderRepo", null],
                [5, true, null, null],
                [3, true, "via OrderRepo, implemented by FakeOrderRepo", true],
            ])
        );
        assert_eq!(json["criteria"][0]["inferred"], Value::Null);
        assert_eq!(json["criteria"][1]["inferred"], true);
    }

    #[test]
    fn an_interface_call_stays_an_exit_when_a_limit_keeps_implementations_out() {
        let note = "  (implementations of an interface or abstract class may be missing; \
                    their calls stand under \"Leaves the repo\")";
        let wide =
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 60)
             INSERT INTO symbols (id, file_id, name, kind)
                 SELECT 'n' || i, 'fs', 'n' || i, 'function' FROM seq;
             INSERT INTO edges (id, source_id, target_id, target_name, kind, line)
                 SELECT 'w' || id, 'S.create', id, name, 'calls', 5
                 FROM symbols WHERE id GLOB 'n[0-9]*';";
        for (limit, rows, max_depth) in [("callees", wide, 8), ("depth", "", 1)] {
            let (dir, conn) = shop();
            conn.execute_batch(rows).expect("rows");
            let opts = StoryOptions {
                entry: Some("POST /orders"),
                max_depth,
                ..StoryOptions::default()
            };
            let flow = story_flow(&conn, &dir, ORDER_STORY, &opts).expect("story");
            let _ = std::fs::remove_dir_all(&dir);
            assert!(flow.steps.iter().all(|s| s.symbol != "save"), "{limit}");

            let text = flow.to_text();
            assert!(text.lines().any(|line| line == note), "{limit}: {text}");
            let exits = "\nLeaves the repo (unresolved calls): \
                 save (create orders.service.ts:4, implementations not shown), \
                 save (create orders.service.ts:4), record (create orders.service.ts:5)\n";
            assert!(text.contains(exits), "{limit}: {text}");
            let json = flow.to_json();
            assert_eq!(json["implementations_missing"], true, "{limit}");
            assert_eq!(json["exits"][0]["implementations_missing"], true, "{limit}");
            assert_eq!(json["exits"][1]["implementations_missing"], Value::Null);
        }

        let (dir, conn) = shop();
        let opts = StoryOptions {
            entry: Some("POST /orders"),
            ..StoryOptions::default()
        };
        let whole = story_flow(&conn, &dir, ORDER_STORY, &opts).expect("story");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!whole.to_text().contains("implementations"));
        assert_eq!(whole.to_json()["implementations_missing"], Value::Null);
    }

    #[test]
    fn a_scip_call_name_meets_the_inferred_links_of_its_place() {
        let note = "implementations of an interface or abstract class may be missing";
        let cases = [
            ("same place", "OrderRepo#save", (4, 14), 8, ""),
            ("overload", "OrderRepo#save(+1", (4, 14), 8, ""),
            ("broken over lines", "OrderRepo#save", (5, 14), 8, ""),
            (
                "another line",
                "OrderRepo#save",
                (5, 9),
                8,
                "OrderRepo#save (create orders.service.ts:5)",
            ),
            (
                "depth limit",
                "OrderRepo#save",
                (4, 14),
                1,
                "OrderRepo#save (create orders.service.ts:4, implementations not shown)",
            ),
        ];
        for (case, name, (line, column), max_depth, listed) in cases {
            let (dir, conn) = shop();
            conn.execute(
                "UPDATE edges SET target_name = ?1, line = ?2, \"column\" = ?3 WHERE id = 'o3'",
                (name, line, column),
            )
            .expect("interface call");
            conn.execute_batch(
                "UPDATE edges SET target_name = 'Cache#save', \"column\" = 39 WHERE id = 'o4'",
            )
            .expect("other call");
            let opts = StoryOptions {
                entry: Some("POST /orders"),
                max_depth,
                ..StoryOptions::default()
            };
            let flow = story_flow(&conn, &dir, ORDER_STORY, &opts).expect("story");
            let _ = std::fs::remove_dir_all(&dir);

            let text = flow.to_text();
            let exits = text
                .lines()
                .find_map(|line| line.strip_prefix("Leaves the repo (unresolved calls): "))
                .expect("exits");
            let shown: Vec<&str> = exits
                .split_inclusive("), ")
                .map(|exit| exit.trim_end_matches(", "))
                .filter(|exit| exit.contains("#save"))
                .collect();
            let mut expected = vec!["Cache#save (create orders.service.ts:4)"];
            expected.extend(Some(listed).filter(|exit| !exit.is_empty()));
            expected.sort_by_key(|exit| !exit.contains("not shown"));
            assert_eq!(shown, expected, "{case}");
            assert_eq!(text.contains(note), max_depth == 1, "{case}");
        }
    }

    /// The shop with `count` more routes `GET /r<i> -> h<i>`, whose names say nothing, and then
    /// `POST /p -> settle`; all of them call `ledger`. The last route is `GET /ledger`.
    fn shop_with_routes(count: usize) -> (PathBuf, Connection) {
        let (dir, conn) = shop();
        conn.execute_batch(&format!(
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {count})
             INSERT INTO symbols (id, file_id, name, kind, line_start, line_end)
                 SELECT 'h' || i, 'fc', 'h' || i, 'method', 100 + i, 100 + i FROM seq;
             INSERT INTO routes (handler_id, method, path, line)
                 SELECT id, 'GET', '/r' || substr(id, 2), line_start FROM symbols
                 WHERE id GLOB 'h[0-9]*';
             INSERT INTO symbols (id, file_id, name, kind, line_start, line_end) VALUES
                 ('ledger', 'fo', 'ledger', 'function', 1, 1),
                 ('settle', 'fc', 'settle', 'method', 900, 900),
                 ('close', 'fc', 'closeAll', 'method', 901, 901);
             INSERT INTO routes (handler_id, method, path, line) VALUES
                 ('settle', 'POST', '/p', 900), ('close', 'GET', '/ledger', 901);
             INSERT INTO edges (id, source_id, target_id, target_name, kind, line)
                 SELECT 'q' || id, id, 'ledger', 'ledger', 'calls', line_start FROM symbols
                 WHERE id GLOB 'h[0-9]*' OR id = 'settle';"
        ))
        .expect("routes");
        (dir, conn)
    }

    #[test]
    fn a_story_is_compared_in_full_with_the_two_hundred_best_named_routes() {
        let mut expected: Vec<String> = (1..=195).map(|i| format!("GET /r{i} -> h{i}")).collect();
        expected.extend(["GET /ledger -> closeAll", "POST /p -> settle"].map(String::from));
        expected.sort();
        for generated in [195, 260] {
            let (dir, conn) = shop_with_routes(generated);
            let flow = story_flow(&conn, &dir, "# Close the ledger", &StoryOptions::default());
            let _ = std::fs::remove_dir_all(&dir);
            let mut compared: Vec<String> = flow
                .expect("story")
                .candidates
                .iter()
                .filter(|c| matches!(c.entry, Entry::Route(_)))
                .map(Candidate::label)
                .collect();
            compared.sort();
            assert_eq!(compared, expected, "{generated} generated routes");
        }
    }

    #[test]
    fn an_entry_reaches_a_route_the_story_is_not_compared_with() {
        let (dir, conn) = shop_with_routes(260);
        for (entry, entry_id) in [
            (Some("GET /r260"), None),
            (Some("get /r260 -> h260"), None),
            (Some("GET /r260 ->"), None),
            (Some("h260"), None),
            (None, Some("h260@360")),
        ] {
            let opts = StoryOptions {
                entry,
                entry_id,
                ..StoryOptions::default()
            };
            let flow = story_flow(&conn, &dir, "# Close the ledger", &opts).expect("story");
            let label = &flow.to_json()["entry"]["label"];
            assert_eq!(label, "GET /r260 -> h260", "{entry:?} {entry_id:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stored_route_step_is_found_from_its_own_controller_alone() {
        let (dir, conn) = shop();
        std::fs::write(dir.join("users.controller.ts"), CONTROLLER).expect("controller");
        conn.execute_batch(
            "INSERT INTO files (id, repo_id, path, language)
                 VALUES ('fu', 'r', 'users.controller.ts', 'typescript');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
                 VALUES ('U.create', 'fu', 'create', 'UsersController.create', 'method', 4, 6);
             INSERT INTO routes (handler_id, method, path, line)
                 VALUES ('U.create', 'POST', '/users', 3);",
        )
        .expect("another controller");
        let step = PathStep {
            symbol: "importAll".to_string(),
            qualified: Some("OrdersController.importAll".to_string()),
            file: "orders.controller.ts".to_string(),
            line: 7,
            role: "route".to_string(),
            detail: "POST /orders/import".to_string(),
            depth: 0,
            parent: None,
            id: None,
            hash: None,
            inferred: None,
        };
        let mut sources = Sources::new(&conn, &dir).expect("sources");
        let located = path_cache::locate(&conn, &mut sources, &step).expect("located");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(located.entry_id, "C.import@7.1");
        assert_eq!(located.text, ["@Post([\"bulk\", \"import\"])"]);
        let read: Vec<&str> = sources
            .files
            .keys()
            .map(|(_, path)| path.as_str())
            .collect();
        assert_eq!(read, ["orders.controller.ts"]);
    }

    #[test]
    fn a_whole_route_label_or_id_picks_its_route_ranked_or_not() {
        let (dir, conn) = shop();
        let picked = |story: &str, entry: Option<&str>, entry_id: Option<&str>| {
            let opts = StoryOptions {
                entry,
                entry_id,
                ..StoryOptions::default()
            };
            let flow = story_flow(&conn, &dir, story, &opts).expect("story");
            flow.to_json()["entry"]["label"].clone()
        };
        let ranks_bulk_first = "# Import orders in bulk";
        let ranks_no_route = "# Reset the password";
        assert_eq!(
            picked(ranks_bulk_first, None, None),
            "POST /orders/bulk -> importAll"
        );
        for story in [ranks_bulk_first, ranks_no_route] {
            for label in ["POST /orders", "post /orders -> create"] {
                assert_eq!(
                    picked(story, Some(label), None),
                    "POST /orders -> create",
                    "{label} for {story}"
                );
            }
            assert_eq!(
                picked(story, None, Some("C.import@7.1")),
                "POST /orders/import -> importAll"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_confirmed_decorator_route_answers_again_with_its_marks() {
        use crate::tools_flow::{
            Health, confirmed_flows, flow_skill, lookup_cached_answer, recheck,
        };
        let (dir, conn) = shop();
        let bundle = Bundle::new(dir.join(".knowledge"));
        let opts = StoryOptions {
            entry: Some("POST /orders/import"),
            bundle: Some(&bundle),
            ..StoryOptions::default()
        };
        let fresh = story_flow(&conn, &dir, ORDER_STORY, &opts).expect("fresh");
        fresh.confirm(&conn, &bundle).expect("confirm");
        let check =
            || recheck(&conn, &dir, &bundle, &confirmed_flows(&bundle)[0], 8).expect("recheck");
        assert_eq!(check().health, Health::Unchanged, "{:?}", check());

        std::fs::write(
            dir.join("orders.controller.ts"),
            format!("// Orders\n{CONTROLLER}"),
        )
        .expect("shift");
        conn.execute_batch(
            "UPDATE routes SET line = line + 1;
             UPDATE symbols SET line_start = line_start + 1, line_end = line_end + 1
                 WHERE file_id = 'fc';",
        )
        .expect("reindex");
        let again = StoryOptions {
            entry: None,
            ..opts.clone()
        };
        let cached = story_flow(&conn, &dir, ORDER_STORY, &again).expect("cached");
        assert!(cached.cached().is_some());
        let entry = cached.to_json()["entry"].clone();
        assert_eq!(entry["label"], "POST /orders/import -> importAll");
        assert_eq!(entry["id"], "C.import@8.1");
        assert_eq!(entry["at"], "orders.controller.ts:8");
        let marks = |flow: &StoryFlow| -> Vec<Option<Inferred>> {
            flow.steps.iter().map(|s| s.inferred.clone()).collect()
        };
        assert_eq!(marks(&cached), marks(&fresh));
        assert_eq!(cached.to_json()["criteria"][1]["inferred"], true);

        let skill =
            flow_skill(&conn, &dir, &bundle, &confirmed_flows(&bundle)[0]).expect("flow skill");
        assert!(
            skill
                .markdown
                .contains("— inferred via OrderRepo, implemented by SqlOrderRepo")
        );
        assert!(skill.markdown.contains("AC2 (enforced (inferred))"));

        let answer = lookup_cached_answer(&conn, &bundle, &dir, "Take an order", false)
            .expect("the confirmed flow answers a search");
        let ids: Vec<&str> = answer.symbols.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["C.import", "S.create"]);

        // `FileOrderRepo.save` stays in the same file under the same method name.
        conn.execute_batch(
            "DELETE FROM edges WHERE id IN ('h1', 'o6'); DELETE FROM symbols WHERE id = 'Sql.save';",
        )
        .expect("remove one implementation");
        let broken = check();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            broken.missing,
            ["save (order.repo.ts) inferred via OrderRepo, implemented by SqlOrderRepo"]
        );
    }

    #[test]
    fn a_much_called_implementation_stays_a_step_and_its_helper_is_marked() {
        let (dir, conn) = shop();
        conn.execute_batch(
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 3)
             INSERT INTO edges (id, source_id, target_id, target_name, kind, line)
                 SELECT 'm' || i || t.id, 'mount', t.id, t.name, 'calls', i
                 FROM seq, symbols t WHERE t.id IN ('Sql.save', 'encrypt');",
        )
        .expect("callers");
        let opts = StoryOptions {
            entry: Some("POST /orders"),
            ..StoryOptions::default()
        };
        let flow = story_flow(&conn, &dir, ORDER_STORY, &opts).expect("story");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(flow.steps.iter().any(|s| s.id == "Sql.save"));
        assert!(flow.steps.iter().all(|s| s.id != "encrypt"));
        assert!(
            flow.to_text()
                .contains("\nHelpers (collapsed): encrypt (inferred)\n")
        );
        let json = flow.to_json();
        assert_eq!(json["helpers"], json!([]));
        assert_eq!(json["inferred_helpers"], json!(["encrypt"]));
    }

    #[test]
    fn a_step_one_handler_reaches_precisely_is_not_marked_for_another() {
        let (dir, conn) = shop();
        std::fs::write(
            dir.join("routes.ts"),
            "export function mountRoutes(router) {\n  \
             router.delete(\"/items/:id\", create, removeItem);\n}\n",
        )
        .expect("routes");
        conn.execute_batch(
            "INSERT INTO symbols (id, file_id, name, kind, line_start, line_end)
                 VALUES ('order', 'fi', 'loadOrder', 'function', 17, 18);
             INSERT INTO edges (id, source_id, target_id, target_name, kind, line) VALUES
                 ('p1', 'S.create', 'order', 'loadOrder', 'calls', 3),
                 ('p2', 'del', 'Sql.save', 'save', 'calls', 12);",
        )
        .expect("rows");
        let opts = StoryOptions {
            entry_id: Some("mount@2"),
            ..StoryOptions::default()
        };
        let story = "# Delete an item of an order";
        let flow = story_flow(&conn, &dir, story, &opts).expect("story");
        let _ = std::fs::remove_dir_all(&dir);
        let steps: Vec<(&str, Option<&str>, bool)> = flow
            .steps
            .iter()
            .map(|s| {
                let parent = s.parent.map(|n| flow.steps[n - 1].id.as_str());
                (s.id.as_str(), parent, s.inferred.is_some())
            })
            .collect();
        assert_eq!(
            steps,
            [
                ("mount", None, false),
                ("C.create", Some("mount"), false),
                ("S.create", Some("C.create"), false),
                ("order", Some("S.create"), false),
                ("File.save", Some("S.create"), true),
                ("Fake.save", Some("S.create"), true),
                ("remove", Some("C.create"), false),
                ("find", Some("remove"), false),
                ("nf", Some("remove"), false),
                ("del", Some("remove"), false),
                ("Sql.save", Some("del"), false),
                ("encrypt", Some("Sql.save"), false),
            ]
        );
    }

    #[test]
    fn a_step_stands_below_its_nearest_caller_when_two_paths_reach_it() {
        let (dir, conn) = fixture();
        conn.execute_batch(
            "INSERT INTO edges (id, source_id, target_id, target_name, kind, line) VALUES
                 ('d1', 'find', 'nf', 'notFound', 'calls', 9),
                 ('d2', 'nf', 'mount', 'mountRoutes', 'calls', 15),
                 ('d3', 'del', 'mount', 'mountRoutes', 'calls', 12);
             DELETE FROM edges WHERE id = 'e3';",
        )
        .expect("rows");
        let flow = story_flow(&conn, &dir, "# Delete an item", &StoryOptions::default());
        let _ = std::fs::remove_dir_all(&dir);
        let text = flow.expect("story").to_text();
        assert_eq!(
            lines_between(&text, "Steps:", "Diagram:")[..6],
            [
                "  1. mountRoutes  routes.ts:2  route DELETE /items/:id",
                "  2.   removeItem  items.ts:1  handler",
                "  3.     findItem  items.ts:8",
                "  4.       notFound  items.ts:14",
                "  5.     deleteItem  items.ts:11",
                "  6.       mountRoutes  routes.ts:1",
            ]
        );
    }
}
