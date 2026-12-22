//! Story to flow: pick the entry a story describes, trace it into numbered steps with file:line
//! links and a Mermaid diagram, and judge each acceptance criterion against the traced source.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{Value, json};

use super::path_cache::{self, Hit, Lookup, NewPath, PathStep, Provenance, Recorded, StoryRecord};
use super::story_entry::{Candidate, Entry, Route, candidates};
use super::story_gaps::{Status, Verdict, judge};
use super::story_text::{ParsedStory, Vocabulary, concepts, parse_story, recognized};
use super::terms::{Lexicon, terms_line};
use crate::graph::{FlowNode, SymbolRow, find_definition, find_definition_by_id, trace_flow_opts};
use crate::tools_km::{Bundle, ToolError};

/// A function called from this many sites that only calls other helpers is collapsed.
const HELPER_CALL_SITES: i64 = 3;
const SPAN_LINE_CAP: usize = 150;
const EXITS_SHOWN: usize = 12;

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
            max_depth: 8,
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
}

/// One call the trace could not resolve inside the store: where the flow leaves the repo.
#[derive(Debug, Clone)]
pub(crate) struct Exit {
    pub call: String,
    pub from: String,
    pub at: String,
    pub count: usize,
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
    exits: Vec<Exit>,
    verdicts: Vec<Verdict>,
    truncated: bool,
    cached: Option<Provenance>,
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
    truncated: bool,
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
        });
        n
    }

    /// Kept nodes in execution order: helpers and everything reached through them are dropped.
    fn kept_nodes(&mut self, root: &SymbolRow, chain: &[FlowNode]) -> (Vec<FlowNode>, Vec<String>) {
        let mut nodes: Vec<&FlowNode> = chain
            .iter()
            .filter(|n| n.seq > 0 && !n.id.starts_with("name:"))
            .collect();
        nodes.sort_by_key(|n| (n.depth, n.seq));
        let mut kept_names: HashSet<String> = HashSet::from([root.name.clone()]);
        let mut kept = Vec::new();
        let mut helpers = Vec::new();
        for node in nodes {
            let parent_kept = node
                .parent
                .as_ref()
                .is_none_or(|parent| kept_names.contains(parent));
            if !parent_kept {
                continue;
            }
            if self.helpers.is_helper(&node.id) {
                helpers.push(node.symbol.clone());
                continue;
            }
            kept_names.insert(node.symbol.clone());
            kept.push(node.clone());
        }
        kept.sort_by_key(|n| n.seq);
        (kept, helpers)
    }

    /// Trace `root` (already step `root_n`) and append its kept callees; a middleware's
    /// internals are kept only when they touch a story concept.
    fn add_trace(&mut self, root: &SymbolRow, root_n: usize, relevant_only: bool) {
        let flow = trace_flow_opts(self.conn, &root.name, self.max_depth, Some(&root.id));
        self.truncated |= flow.truncated;
        let (kept, helpers) = self.kept_nodes(root, &flow.chain);
        if relevant_only
            && !kept.iter().any(|n| {
                concepts(&n.symbol)
                    .iter()
                    .any(|c| self.story_concepts.contains(c))
            })
        {
            return;
        }
        for helper in helpers {
            if !self.helper_names.contains(&helper) {
                self.helper_names.push(helper);
            }
        }
        let base_depth = self.steps[root_n - 1].depth;
        let mut numbered: HashMap<String, usize> = HashMap::from([(root.name.clone(), root_n)]);
        for node in kept {
            let Some(row) = find_definition_by_id(self.conn, &node.id) else {
                continue;
            };
            let parent = node
                .parent
                .as_ref()
                .and_then(|p| numbered.get(p).copied())
                .or(Some(root_n));
            let depth = base_depth + usize::try_from(node.depth).unwrap_or(0);
            let n = self.push(&row, "call", String::new(), depth, parent);
            numbered.entry(node.symbol.clone()).or_insert(n);
        }
    }

    fn build(&mut self, candidate: &Candidate) {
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
                });
                let mut previous = n;
                let last = route.handlers.len().saturating_sub(1);
                for (i, handler) in route.handlers.iter().enumerate() {
                    let role = if i < last { "middleware" } else { "handler" };
                    let step = self.push(handler, role, String::new(), 1, Some(previous));
                    self.add_trace(handler, step, i < last);
                    previous = step;
                }
            }
            Entry::Symbol(row) => {
                let step = self.push(row, "entry", String::new(), 0, None);
                self.add_trace(row, step, false);
            }
        }
    }
}

fn exits(conn: &Connection, steps: &[Step]) -> Vec<Exit> {
    let mut out: Vec<Exit> = Vec::new();
    for step in steps.iter().filter(|s| s.role != "route") {
        let rows: Vec<(String, Option<i64>)> = conn
            .prepare(
                "SELECT target_name, line FROM edges WHERE source_id = ?1 AND target_id IS NULL \
                 AND kind IN ('calls', 'call') AND target_name IS NOT NULL ORDER BY line, target_name",
            )
            .and_then(|mut stmt| {
                stmt.query_map([&step.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .unwrap_or_default();
        for (call, line) in rows {
            match out.iter_mut().find(|e| e.call == call) {
                Some(exit) => exit.count += 1,
                None => out.push(Exit {
                    call,
                    from: step.symbol.clone(),
                    at: format!("{}:{}", step.file, line.unwrap_or(step.line)),
                    count: 1,
                }),
            }
        }
    }
    out
}

fn pick(
    conn: &Connection,
    ranked: &[Candidate],
    opts: &StoryOptions<'_>,
) -> Result<Option<(Candidate, &'static str)>, rusqlite::Error> {
    if let Some(id) = opts.entry_id {
        if let Some(found) = ranked.iter().find(|c| c.id == id) {
            return Ok(Some((found.clone(), "entry_id")));
        }
        return Ok(find_definition_by_id(conn, id).map(|row| (Candidate::symbol(row), "entry_id")));
    }
    if let Some(name) = opts.entry {
        let wanted = name.trim().to_ascii_lowercase();
        let by_candidate = ranked.iter().find(|c| {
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
        id: format!("{}@{}", first.row.id, first.line),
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
                exits: Vec::new(),
                verdicts,
                truncated: false,
                cached: Some(hit.provenance),
            });
        }
    }
    let ranked = candidates(conn, &mut sources, &story, &vocab)?;
    let entry = pick(conn, &ranked, opts)?;
    let mut flow = trace(
        conn,
        &mut sources,
        text,
        story,
        &vocab,
        entry,
        opts.max_depth,
    );
    flow.shown = opts.candidates;
    flow.candidates = ranked;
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
    Ok(trace(
        conn,
        &mut sources,
        text,
        parse_story(text, lexicon),
        &vocab,
        Some((entry, "entry")),
        max_depth,
    ))
}

fn trace(
    conn: &Connection,
    sources: &mut Sources,
    text: &str,
    story: ParsedStory,
    vocab: &Vocabulary,
    entry: Option<(Candidate, &'static str)>,
    max_depth: i64,
) -> StoryFlow {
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
        truncated: false,
    };
    if let Some((candidate, _)) = &entry {
        builder.build(candidate);
    }
    let (steps, helpers, truncated) = (builder.steps, builder.helper_names, builder.truncated);
    let exits = exits(conn, &steps);
    let verdicts = if steps.is_empty() {
        Vec::new()
    } else {
        judge(&story, &steps, vocab)
    };
    StoryFlow {
        unknown_words: unknown_words(&story, &steps, vocab),
        text: text.to_string(),
        story,
        shown: 0,
        candidates: Vec::new(),
        entry,
        steps,
        helpers,
        exits,
        verdicts,
        truncated,
        cached: None,
    }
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

/// `story_flow` rendered as the text report (the MCP surface).
pub fn story_flow_text(
    conn: &Connection,
    workspace: &Path,
    text: &str,
    opts: &StoryOptions<'_>,
) -> Result<String, rusqlite::Error> {
    Ok(story_flow(conn, workspace, text, opts)?.to_text())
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
    let label = if step.detail.is_empty() {
        format!("{}. {}", step.n, step.symbol)
    } else {
        format!("{}. {} {}", step.n, step.symbol, step.detail)
    };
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
            })
            .collect();
        let criteria = self
            .verdicts
            .iter()
            .map(|v| (v.id.clone(), v.status.as_str().to_string()))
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
            out.push(format!(
                "  {}. {indent}{}  {}:{}{role}",
                step.n, step.symbol, step.file, step.line
            ));
        }
        if self.truncated {
            out.push("  (trace truncated at the node or per-node callee limit)".to_string());
        }
        if !self.helpers.is_empty() {
            out.push(format!("Helpers (collapsed): {}", self.helpers.join(", ")));
        }
        if !self.exits.is_empty() {
            let shown: Vec<String> = self
                .exits
                .iter()
                .take(EXITS_SHOWN)
                .map(|e| format!("{} ({} {})", e.call, e.from, e.at))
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
            let status = match verdict.status {
                Status::Found => "found",
                Status::NotFound => "NOT FOUND",
                Status::Unclear => "unclear",
            };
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
                value
            })
            .collect();
        let criteria: Vec<Value> = self
            .verdicts
            .iter()
            .map(|v| {
                json!({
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
                })
            })
            .collect();
        let exits: Vec<Value> = self
            .exits
            .iter()
            .map(|e| json!({"call": e.call, "from": e.from, "at": e.at, "count": e.count}))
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
        let dir = std::env::temp_dir().join(format!(
            "cairn-story-{}-{}",
            std::process::id(),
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
}
