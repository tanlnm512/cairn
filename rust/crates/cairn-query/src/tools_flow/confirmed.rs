//! Confirmed story flows: the stored story re-checked against current code, and the skill
//! document each flow renders to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rusqlite::Connection;
use serde_json::{Value, json};
use yaml_rust2::Yaml;

use super::path_cache::{self, CriterionRecord, Hit, Located, PathStep, Provenance};
use super::story::{
    CONFIRMED_WITHOUT_IMPLEMENTATIONS, DEFAULT_MAX_DEPTH, Inferred, Sources, Step, StoryFlow,
    StoryOptions, cached_entry, fingerprint, mermaid, replay, step_hash, story_flow, trace_entry,
};
use super::story_entry::Candidate;
use super::story_gaps::{Status, judge};
use super::story_text::{Vocabulary, parse_story};
use super::terms::Lexicon;
use crate::skillgen::{self, FlowDoc, FlowDocRule, FlowDocStep};
use crate::tools_km::{self, Bundle, Concept, ys};

const SLUG_CHARS: usize = 60;

/// One confirmed story flow as stored.
#[derive(Debug, Clone)]
pub struct ConfirmedFlow {
    pub memory: String,
    pub title: String,
    pub slug: String,
    pub entry: String,
    pub story: Option<String>,
    /// False once a step failed to resolve and the path cache expired the flow.
    pub current: bool,
    steps: Vec<PathStep>,
    criteria: BTreeMap<String, CriterionRecord>,
    fingerprint: Option<String>,
    implementations_missing: bool,
    max_depth: Option<i64>,
    timestamp: String,
}

impl ConfirmedFlow {
    fn from_concept(bundle: &Bundle, concept: &Concept) -> Self {
        let title = concept.ext_str("path_intent").unwrap_or("").to_string();
        let criteria = match concept.ext("path_criteria") {
            Some(Yaml::Array(items)) => items
                .iter()
                .filter_map(|item| {
                    let Yaml::Hash(hash) = item else {
                        return None;
                    };
                    let field = |key: &str| hash.get(&ys(key)).and_then(Yaml::as_str);
                    let id = field("id")?.to_string();
                    let record = CriterionRecord {
                        id: id.clone(),
                        status: field("status")?.to_string(),
                        inferred: hash
                            .get(&ys("inferred"))
                            .and_then(Yaml::as_bool)
                            .unwrap_or(false),
                    };
                    Some((id, record))
                })
                .collect(),
            _ => BTreeMap::new(),
        };
        Self {
            memory: tools_km::rel_cid(bundle, &concept.concept_id),
            slug: flow_slug(&title),
            title,
            entry: concept.ext_str("path_entry").unwrap_or("").to_string(),
            story: concept
                .ext_str("path_story")
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string),
            current: path_cache::is_current(concept),
            steps: path_cache::steps_of(concept),
            criteria,
            fingerprint: concept.ext_str("path_fingerprint").map(str::to_string),
            implementations_missing: path_cache::lacks_implementations(concept),
            max_depth: path_cache::traced_depth(concept),
            timestamp: concept.timestamp.clone().unwrap_or_default(),
        }
    }

    /// The skill directory name: `cairn-flow-<slug>`.
    pub fn skill_name(&self) -> String {
        format!("cairn-flow-{}", self.slug)
    }

    /// True when a step lives in one of `files` (repo-relative paths).
    pub fn touches(&self, files: &[String]) -> bool {
        self.steps.iter().any(|step| {
            files
                .iter()
                .any(|f| f == &step.file || f.ends_with(&format!("/{}", step.file)))
        })
    }

    /// True when `selector` names this flow: its memory id, slug, skill name or title.
    pub fn selected_by(&self, selector: &str) -> bool {
        let wanted = selector.trim();
        let lower = wanted.to_lowercase();
        wanted == self.memory
            || wanted == self.slug
            || wanted == self.skill_name()
            || self.title.to_lowercase().contains(&lower)
    }
}

fn flow_slug(title: &str) -> String {
    let slug = skillgen::slugify(title);
    let mut cut: String = slug.chars().take(SLUG_CHARS).collect();
    if slug.chars().count() > SLUG_CHARS
        && let Some(dash) = cut.rfind('-')
    {
        cut.truncate(dash);
    }
    if cut.is_empty() {
        "flow".to_string()
    } else {
        cut
    }
}

/// The latest confirmed story flows, one per slug (the newest wins), ordered by slug.
pub fn confirmed_flows(bundle: &Bundle) -> Vec<ConfirmedFlow> {
    let mut by_slug: BTreeMap<String, ConfirmedFlow> = BTreeMap::new();
    for concept in path_cache::story_paths(bundle) {
        let flow = ConfirmedFlow::from_concept(bundle, &concept);
        match by_slug.get(&flow.slug) {
            Some(kept) if kept.timestamp >= flow.timestamp => {}
            _ => {
                by_slug.insert(flow.slug.clone(), flow);
            }
        }
    }
    by_slug.into_values().collect()
}

/// The flow's steps found in the current graph, in stored order; None for a step that
/// was renamed, moved or removed.
fn anchor(conn: &Connection, sources: &mut Sources, flow: &ConfirmedFlow) -> Vec<Option<Located>> {
    flow.steps
        .iter()
        .map(|step| path_cache::locate(conn, sources, step))
        .collect()
}

fn hit(flow: &ConfirmedFlow, located: Vec<Located>) -> Hit {
    Hit {
        provenance: Provenance {
            memory: flow.memory.clone(),
            tool: "story".to_string(),
            intent: flow.title.clone(),
            similarity: 1.0,
            confirmations: 1,
            reuses: 0,
            since: flow.timestamp.clone(),
        },
        steps: flow.steps.clone(),
        located,
        implementations_missing: flow.implementations_missing,
        max_depth: flow.max_depth,
    }
}

fn missing(flow: &ConfirmedFlow, located: &[Option<Located>]) -> Vec<String> {
    flow.steps
        .iter()
        .zip(located)
        .filter(|(_, found)| found.is_none())
        .map(|(step, _)| step_key(&step.symbol, &step.file, step.inferred.as_ref()))
        .collect()
}

/// The flow's steps replayed over the current source; None when an anchor is gone.
fn replayed(
    conn: &Connection,
    sources: &mut Sources,
    flow: &ConfirmedFlow,
) -> Option<(Hit, Vec<Step>)> {
    let located: Option<Vec<Located>> = anchor(conn, sources, flow).into_iter().collect();
    let hit = hit(flow, located?);
    let steps = replay(sources, &hit);
    Some((hit, steps))
}

/// Fingerprint of the code the flow covers now; None when it can no longer be re-derived.
pub fn flow_fingerprint(
    conn: &Connection,
    workspace: &Path,
    flow: &ConfirmedFlow,
) -> Result<Option<String>, rusqlite::Error> {
    let mut sources = Sources::new(conn, workspace)?;
    Ok(replayed(conn, &mut sources, flow).map(|(_, steps)| fingerprint(&steps)))
}

/// How a confirmed flow holds up against the current code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Unchanged,
    /// Code inside the steps changed; the flow and every criterion still hold.
    Changed,
    /// Steps were added or removed, or a criterion found at confirmation is no longer found.
    Drifted,
    /// A step can no longer be found.
    Broken,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Changed => "changed",
            Self::Drifted => "drifted",
            Self::Broken => "broken",
        }
    }
}

/// One confirmed flow re-run against the current code.
#[derive(Debug, Clone)]
pub struct Recheck {
    pub memory: String,
    pub title: String,
    pub slug: String,
    pub health: Health,
    pub missing: Vec<String>,
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub new_gaps: Vec<String>,
    pub resolved: Vec<String>,
    /// False for a flow confirmed before its story and fingerprint were stored.
    pub baseline: bool,
    /// Implementations were not part of the flow when it was confirmed.
    pub implementations_missing: bool,
}

impl Recheck {
    /// True when the flow no longer matches what was confirmed.
    pub fn drifted(&self) -> bool {
        matches!(self.health, Health::Drifted | Health::Broken)
    }

    pub fn to_text(&self) -> String {
        let mut out = vec![format!(
            "{}: {}  (cairn-flow-{}; {})",
            self.health.as_str(),
            self.title,
            self.slug,
            self.memory
        )];
        let groups = [
            ("missing steps", &self.missing),
            ("changed code", &self.changed),
            ("new steps", &self.added),
            ("removed steps", &self.removed),
            ("new gaps", &self.new_gaps),
            ("now found", &self.resolved),
        ];
        for (label, items) in groups {
            if !items.is_empty() {
                out.push(format!("  {label}: {}", items.join("; ")));
            }
        }
        if self.implementations_missing {
            out.push(format!("  {CONFIRMED_WITHOUT_IMPLEMENTATIONS}"));
        }
        if !self.baseline {
            out.push(
                "  no stored story or fingerprint: confirm the story again to record one"
                    .to_string(),
            );
        }
        out.join("\n")
    }

    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "memory": self.memory,
            "title": self.title,
            "skill": format!("cairn-flow-{}", self.slug),
            "health": self.health.as_str(),
            "missing": self.missing,
            "changed": self.changed,
            "added": self.added,
            "removed": self.removed,
            "new_gaps": self.new_gaps,
            "resolved": self.resolved,
            "baseline": self.baseline,
        });
        if self.implementations_missing {
            out["implementations_missing"] = json!(true);
        }
        out
    }
}

/// The name `--entry` picks a fresh candidate by: a route's verb and path, else the symbol.
fn entry_name(entry: &str) -> &str {
    entry.split_once(" -> ").map_or(entry, |(route, _)| route)
}

/// The flow's own entry rebuilt from its located steps.
fn stored_entry(hit_steps: &[PathStep], located: &[Option<Located>]) -> Option<Candidate> {
    let first = located.first()?.as_ref()?;
    if hit_steps.first()?.role != "route" {
        return Some(Candidate::symbol(first.row.clone()));
    }
    let all: Option<Vec<Located>> = located.iter().cloned().collect();
    cached_entry(&Hit {
        provenance: Provenance {
            memory: String::new(),
            tool: String::new(),
            intent: String::new(),
            similarity: 0.0,
            confirmations: 0,
            reuses: 0,
            since: String::new(),
        },
        steps: hit_steps.to_vec(),
        located: all?,
        implementations_missing: false,
        max_depth: None,
    })
}

/// The story traced afresh from the flow's entry; None when the entry is gone.
fn fresh_trace(
    conn: &Connection,
    workspace: &Path,
    bundle: &Bundle,
    flow: &ConfirmedFlow,
    text: &str,
    located: &[Option<Located>],
    max_depth: i64,
) -> Result<Option<StoryFlow>, rusqlite::Error> {
    // Two applications can share a route label, so an entry found again is named by its id.
    let entry_id = located
        .first()
        .and_then(|first| first.as_ref())
        .map(|first| first.entry_id.as_str());
    let opts = StoryOptions {
        entry: Some(entry_name(&flow.entry)),
        entry_id,
        candidates: 0,
        max_depth,
        bundle: Some(bundle),
        cache: false,
        ..Default::default()
    };
    let fresh = story_flow(conn, workspace, text, &opts)?;
    if fresh.traced() {
        return Ok(Some(fresh));
    }
    match stored_entry(&flow.steps, located) {
        Some(entry) => {
            let lexicon = Lexicon::load(bundle);
            let flow = trace_entry(conn, workspace, text, &lexicon, entry, max_depth)?;
            Ok(Some(flow))
        }
        None => Ok(None),
    }
}

fn step_key(symbol: &str, file: &str, inferred: Option<&Inferred>) -> String {
    let mark = inferred
        .map(|mark| format!(" inferred{}", mark.details()))
        .unwrap_or_default();
    format!("{symbol} ({file}){mark}")
}

/// Re-run a confirmed flow's story against the current code and compare it with what was
/// confirmed: missing anchors, changed code, added or removed steps, and criteria that
/// were found then and are not now.
pub fn recheck(
    conn: &Connection,
    workspace: &Path,
    bundle: &Bundle,
    flow: &ConfirmedFlow,
    max_depth: i64,
) -> Result<Recheck, rusqlite::Error> {
    // The caller's default stands for "as deep as confirmed".
    let max_depth = match flow.max_depth {
        Some(confirmed) if max_depth == DEFAULT_MAX_DEPTH => confirmed,
        _ => max_depth,
    };
    let mut sources = Sources::new(conn, workspace)?;
    let located = anchor(conn, &mut sources, flow);
    let mut out = Recheck {
        memory: flow.memory.clone(),
        title: flow.title.clone(),
        slug: flow.slug.clone(),
        health: Health::Unchanged,
        missing: missing(flow, &located),
        changed: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        new_gaps: Vec::new(),
        resolved: Vec::new(),
        baseline: flow.story.is_some() && flow.fingerprint.is_some(),
        implementations_missing: flow.implementations_missing,
    };
    if out.missing.is_empty() {
        let all: Vec<Located> = located.iter().flatten().cloned().collect();
        let steps = replay(&mut sources, &hit(flow, all));
        for (stored, now) in flow.steps.iter().zip(&steps) {
            if stored.hash.as_deref().is_some_and(|h| h != step_hash(now)) {
                out.changed
                    .push(format!("{} ({}:{})", now.symbol, now.file, now.line));
            }
        }
    }
    if let Some(text) = &flow.story {
        match fresh_trace(conn, workspace, bundle, flow, text, &located, max_depth)? {
            Some(fresh) => {
                let stored: BTreeSet<String> = flow
                    .steps
                    .iter()
                    .map(|s| step_key(&s.symbol, &s.file, s.inferred.as_ref()))
                    .collect();
                let now: BTreeSet<String> = fresh
                    .steps()
                    .iter()
                    .map(|s| step_key(&s.symbol, &s.file, s.inferred.as_ref()))
                    .collect();
                out.added = now.difference(&stored).cloned().collect();
                out.removed = stored.difference(&now).cloned().collect();
                for verdict in fresh.verdicts() {
                    let was = flow.criteria.get(&verdict.id).map(|c| c.status.as_str());
                    let text = fresh.criterion(&verdict.id).unwrap_or("");
                    let line = format!("{} {text}", verdict.id);
                    match verdict.status {
                        Status::NotFound if was != Some("not_found") => out.new_gaps.push(line),
                        Status::Found if was == Some("not_found") => out.resolved.push(line),
                        _ => {}
                    }
                }
            }
            None if out.missing.is_empty() => out.missing.push(format!("entry {}", flow.entry)),
            None => {}
        }
    }
    out.health = if !out.missing.is_empty() {
        Health::Broken
    } else if !(out.added.is_empty() && out.removed.is_empty() && out.new_gaps.is_empty()) {
        Health::Drifted
    } else if !out.changed.is_empty() {
        Health::Changed
    } else {
        Health::Unchanged
    };
    Ok(out)
}

/// A rendered flow skill: its directory name, SKILL.md text (unstamped), and fingerprint.
#[derive(Debug, Clone)]
pub struct FlowSkill {
    pub name: String,
    pub markdown: String,
    pub fingerprint: Option<String>,
    pub stale: bool,
}

/// Render the flow's skill from the current code; a flow whose anchors are gone renders
/// as stale from what was confirmed.
pub fn flow_skill(
    conn: &Connection,
    workspace: &Path,
    bundle: &Bundle,
    flow: &ConfirmedFlow,
) -> Result<FlowSkill, rusqlite::Error> {
    let mut sources = Sources::new(conn, workspace)?;
    let located = anchor(conn, &mut sources, flow);
    let gone = missing(flow, &located);
    let story = parse_story(
        flow.story.as_deref().unwrap_or(&flow.title),
        &Lexicon::load(bundle),
    );
    let mut doc = FlowDoc {
        name: flow.skill_name(),
        slug: flow.slug.clone(),
        title: flow.title.clone(),
        entry: flow.entry.clone(),
        memory: flow.memory.clone(),
        fingerprint: None,
        stale: None,
        implementations_missing: flow.implementations_missing,
        mermaid: None,
        steps: Vec::new(),
        rules: Vec::new(),
        story: flow.story.clone(),
    };
    let rule = |id: &str, status: &str, inferred: bool, evidence: Option<String>| FlowDocRule {
        id: id.to_string(),
        text: story
            .criteria
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.text.clone())
            .unwrap_or_default(),
        status: if inferred {
            format!("{status} (inferred)")
        } else {
            status.to_string()
        },
        evidence,
    };
    if gone.is_empty() {
        let hit = hit(flow, located.into_iter().flatten().collect());
        let steps = replay(&mut sources, &hit);
        let vocab = Vocabulary::load(conn)?;
        doc.fingerprint = Some(fingerprint(&steps));
        doc.mermaid = Some(mermaid(&steps));
        doc.steps = steps
            .iter()
            .zip(&hit.located)
            .map(|(s, at)| FlowDocStep {
                n: s.n,
                depth: s.depth,
                symbol: s.symbol.clone(),
                location: format!("{}:{}", s.file, s.line),
                link: sources
                    .workspace_path(&at.row.repo, &s.file)
                    .map(|rel| format!("../../../{rel}#L{}", s.line)),
                role: role_text(s.role, &s.detail, s.inferred.as_ref()),
            })
            .collect();
        doc.rules = judge(&story, &steps, &vocab)
            .iter()
            .map(|v| {
                let evidence = v.evidence.as_ref().map(|e| {
                    format!(
                        "step {} `{}` {}:{}: {}",
                        e.step,
                        e.symbol,
                        e.file,
                        e.line,
                        e.text.trim()
                    )
                });
                rule(&v.id, status_text(&v.status), v.inferred, evidence)
            })
            .collect();
    } else {
        doc.stale = Some(format!("No longer in the code: {}", gone.join(", ")));
        doc.steps = flow
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| FlowDocStep {
                n: i + 1,
                depth: s.depth,
                symbol: s.symbol.clone(),
                location: format!("{}:{}", s.file, s.line),
                link: None,
                role: role_text(&s.role, &s.detail, s.inferred.as_ref()),
            })
            .collect();
        doc.rules = flow
            .criteria
            .values()
            .map(|c| rule(&c.id, &c.status, c.inferred, None))
            .collect();
    }
    Ok(FlowSkill {
        name: doc.name.clone(),
        markdown: skillgen::render_flow_skill(&doc),
        fingerprint: doc.fingerprint.clone(),
        stale: doc.stale.is_some(),
    })
}

fn status_text(status: &Status) -> &'static str {
    match status {
        Status::Found => "enforced",
        Status::NotFound => "NOT FOUND in the traced code",
        Status::Unclear => "unclear",
    }
}

fn role_text(role: &str, detail: &str, inferred: Option<&Inferred>) -> String {
    if let Some(mark) = inferred {
        return format!("inferred{}", mark.details());
    }
    match (role, detail) {
        ("call" | "result", _) => String::new(),
        (role, "") => role.to_string(),
        (role, detail) => format!("{role} {detail}"),
    }
}
