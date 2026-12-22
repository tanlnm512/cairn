//! Agent-eval task set: loading, the contract against the fixture, prompts and answer scoring.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::flow_bench::corpus::{self, BenchTerm, Criterion, FIXTURE, Gap, Step, Story};
use crate::flow_bench::score::{self, Found, ratio, round4};

const TASKS_FILE: &str = "tasks.json";

const IMPACT_FORMAT: &str = "Finish with one fenced ```json block shaped \
{\"symbols\": [{\"symbol\": \"<function>\", \"file\": \"<repo-relative path>\"}]} \
listing every function that would have to change or be re-checked.";
const RULE_FORMAT: &str = "Finish with one fenced ```json block shaped \
{\"symbol\": \"<function that enforces the rule>\", \"file\": \"<repo-relative path>\", \"line\": <line>}.";
const STORY_ASK: &str = "Check this story against the code: is every acceptance criterion \
implemented, and which flow does it run through?";
const STORY_FORMAT: &str = "Finish with one fenced ```json block shaped \
{\"steps\": [{\"symbol\": \"<function>\", \"file\": \"<repo-relative path>\"}], \
\"criteria\": [{\"id\": \"AC1\", \"status\": \"satisfied\" or \"missing\", \
\"symbol\": \"<function that implements it>\", \"file\": \"<repo-relative path>\"}]}, \
with the steps in execution order and one entry per acceptance criterion.";

static FENCED_JSON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```json\s*\n(.*?)```").unwrap());

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Impact,
    Rule,
    Story,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Impact => "impact",
            Kind::Rule => "rule",
            Kind::Story => "story",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Task {
    pub(crate) id: String,
    pub(crate) kind: Kind,
    #[serde(default)]
    prompt: String,
    /// The symbol asked about; naming it in an impact answer is neither a hit nor noise.
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    expect: Vec<Step>,
    /// Symbols an impact answer may list without losing precision.
    #[serde(default)]
    acceptable: Vec<String>,
    /// A rule task's line, present in its expected file.
    #[serde(default)]
    evidence: Option<String>,
    #[serde(default)]
    story: Option<String>,
    #[serde(default)]
    gap: Option<String>,
    /// Other locations that also implement a story criterion, keyed by `AC<n>`.
    #[serde(default)]
    alternatives: BTreeMap<String, Vec<Step>>,
    /// Business terms the workspace knows before the session starts.
    #[serde(default)]
    pub(crate) terms: Vec<BenchTerm>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskFile {
    tasks: Vec<Task>,
}

/// A task with its story and planted gap looked up, ready to run.
pub(crate) struct Case {
    pub(crate) task: Task,
    pub(crate) story: Option<Story>,
    pub(crate) gap: Option<Gap>,
}

impl Case {
    pub(crate) fn prompt(&self) -> String {
        match (&self.task.kind, &self.story) {
            (Kind::Story, Some(story)) => {
                format!("{STORY_ASK}\n\n{}\n\n{STORY_FORMAT}", story.text.trim())
            }
            (Kind::Impact, _) => format!("{}\n\n{IMPACT_FORMAT}", self.task.prompt),
            _ => format!("{}\n\n{RULE_FORMAT}", self.task.prompt),
        }
    }

    pub(crate) fn score(&self, answer: &str) -> Verdict {
        let parsed = answer_json(answer);
        match self.task.kind {
            Kind::Impact => score_impact(&self.task, parsed.as_ref(), answer),
            Kind::Rule => score_rule(&self.task, parsed.as_ref(), answer),
            Kind::Story => match &self.story {
                Some(story) => score_story(
                    story,
                    &self.task.alternatives,
                    self.gap.as_ref(),
                    parsed.as_ref(),
                ),
                None => Verdict::default(),
            },
        }
    }
}

/// Correctness of one answer; `score` is the task's single 0..1 figure.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Verdict {
    pub(crate) score: f64,
    /// The answer carried the requested JSON block.
    pub(crate) structured: bool,
    pub(crate) recall: f64,
    pub(crate) precision: Option<f64>,
    pub(crate) gap_detected: Option<bool>,
    pub(crate) false_alarms: usize,
}

/// The last fenced JSON block that parses, else the whole answer when it is JSON.
pub(crate) fn answer_json(text: &str) -> Option<Value> {
    let fenced: Vec<&str> = FENCED_JSON
        .captures_iter(text)
        .filter_map(|caps| caps.get(1).map(|m| m.as_str()))
        .collect();
    fenced
        .into_iter()
        .rev()
        .find_map(|body| serde_json::from_str(body).ok())
        .or_else(|| serde_json::from_str(text.trim()).ok())
}

fn mentions(text: &str, symbol: &str) -> bool {
    Regex::new(&format!(r"\b{}\b", regex::escape(symbol))).is_ok_and(|re| re.is_match(text))
}

fn score_impact(task: &Task, parsed: Option<&Value>, text: &str) -> Verdict {
    let Some(value) = parsed else {
        let hits = task
            .expect
            .iter()
            .filter(|s| mentions(text, &s.symbol))
            .count();
        let recall = ratio(hits, task.expect.len());
        return Verdict {
            score: recall,
            recall,
            ..Verdict::default()
        };
    };
    let neutral = |found: &Found| {
        task.subject.as_deref() == Some(found.symbol.as_str())
            || task.acceptable.contains(&found.symbol)
    };
    let found: Vec<Found> = score::steps_from_json(value)
        .into_iter()
        .filter(|found| !neutral(found))
        .collect();
    let steps = score::score_steps(&found, &task.expect);
    Verdict {
        score: steps.recall,
        structured: true,
        recall: steps.recall,
        precision: Some(steps.precision),
        ..Verdict::default()
    }
}

fn score_rule(task: &Task, parsed: Option<&Value>, text: &str) -> Verdict {
    let recall = match parsed {
        Some(value) => score::score_steps(&score::steps_from_json(value), &task.expect).recall,
        None => {
            let named = task
                .expect
                .iter()
                .any(|s| mentions(text, &s.symbol) && text.contains(&s.file));
            if named { 1.0 } else { 0.0 }
        }
    };
    Verdict {
        score: recall,
        structured: parsed.is_some(),
        recall,
        ..Verdict::default()
    }
}

fn score_story(
    story: &Story,
    alternatives: &BTreeMap<String, Vec<Step>>,
    gap: Option<&Gap>,
    parsed: Option<&Value>,
) -> Verdict {
    let Some(value) = parsed else {
        return Verdict::default();
    };
    let planted = gap.map(|g| g.criterion.as_str());
    let steps = score::score_steps(&score::steps_from_answer(value), &story.expected.steps);
    let criteria = &story.expected.criteria;
    let reported = score::reported_from_json(value);
    let verdict = score::score_criteria(&reported, criteria, planted);
    let located = criteria
        .iter()
        .filter(|c| Some(c.id.as_str()) != planted)
        .filter(|c| {
            let others = alternatives.get(&c.id).into_iter().flatten();
            let mut places = std::iter::once((*c).clone()).chain(others.map(|alt| Criterion {
                id: c.id.clone(),
                file: alt.file.clone(),
                symbol: alt.symbol.clone(),
                evidence: String::new(),
            }));
            places.any(|place| score::score_criteria(&reported, &[place], None).located == 1)
        })
        .count();
    let mut parts = vec![
        steps.recall,
        ratio(located, criteria.len() - usize::from(planted.is_some())),
    ];
    if planted.is_some() {
        parts.push(if verdict.detected { 1.0 } else { 0.0 });
    }
    Verdict {
        score: round4(parts.iter().sum::<f64>() / parts.len() as f64),
        structured: true,
        recall: steps.recall,
        precision: Some(steps.precision),
        gap_detected: planted.map(|_| verdict.detected),
        false_alarms: verdict.false_alarms,
    }
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))
}

/// Load the task set under `root` and check it against the fixture, stories and gaps.
pub(crate) fn load(root: &Path) -> Result<Vec<Case>, String> {
    let path = root.join("agent-eval").join(TASKS_FILE);
    let parsed: TaskFile = serde_json::from_str(&read(&path)?)
        .map_err(|err| format!("parse {}: {err}", path.display()))?;
    let files = corpus::fixture_files(&root.join(FIXTURE))?;
    let stories = corpus::load_stories(root)?;
    let gaps = corpus::load_gaps(root)?;
    let mut seen = BTreeSet::new();
    let mut problems = Vec::new();
    let mut cases = Vec::new();
    for task in parsed.tasks {
        let id = task.id.clone();
        if !seen.insert(id.clone()) {
            problems.push(format!("{id}: duplicate task id"));
        }
        if let Err(err) = check(&task, &files, &stories, &gaps) {
            problems.push(format!("{id}: {err}"));
            continue;
        }
        let story = stories
            .iter()
            .find(|s| task.story.as_ref() == Some(&s.name));
        let gap = gaps.iter().find(|g| task.gap.as_ref() == Some(&g.id));
        cases.push(Case {
            story: story.cloned(),
            gap: gap.cloned(),
            task,
        });
    }
    if problems.is_empty() {
        Ok(cases)
    } else {
        Err(problems.join("\n"))
    }
}

fn check(
    task: &Task,
    files: &[(String, String)],
    stories: &[Story],
    gaps: &[Gap],
) -> Result<(), String> {
    match task.kind {
        Kind::Story => {
            let name = task.story.as_deref().ok_or("a story task names a story")?;
            let story = stories
                .iter()
                .find(|s| s.name == name)
                .ok_or_else(|| format!("unknown story {name}"))?;
            for (id, places) in &task.alternatives {
                if !story.expected.criteria.iter().any(|c| &c.id == id) {
                    return Err(format!("story {name} has no {id}"));
                }
                for place in places {
                    corpus::check_symbol(files, &place.file, &place.symbol)?;
                }
            }
            if let Some(wanted) = &task.gap {
                let gap = gaps
                    .iter()
                    .find(|g| &g.id == wanted)
                    .ok_or_else(|| format!("unknown gap {wanted}"))?;
                if gap.story != name {
                    return Err(format!("gap {wanted} belongs to story {}", gap.story));
                }
            }
            Ok(())
        }
        Kind::Impact | Kind::Rule => {
            if task.prompt.trim().is_empty() || task.expect.is_empty() {
                return Err("needs a prompt and expected symbols".into());
            }
            if task.kind == Kind::Rule && task.expect.len() != 1 {
                return Err("a rule task expects exactly one location".into());
            }
            for step in &task.expect {
                let body = corpus::check_symbol(files, &step.file, &step.symbol)?;
                if let Some(evidence) = &task.evidence
                    && !body.contains(evidence.as_str())
                {
                    return Err(format!("evidence not in {}", step.file));
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::flow_bench::corpus::bench_root;

    fn fenced(value: &Value) -> String {
        format!("Answer.\n\n```json\n{value}\n```\n")
    }

    #[test]
    fn checked_in_task_set_holds_against_the_fixture() {
        load(&bench_root()).unwrap();
    }

    #[test]
    fn answers_score_by_kind() {
        let cases = load(&bench_root()).unwrap();
        let case = |id: &str| cases.iter().find(|c| c.task.id == id).unwrap();

        let impact = case("impact-require-article").score(&fenced(&json!({"symbols": [
            {"symbol": "requireArticle", "file": "src/services/article.service.ts"},
            {"symbol": "removeArticle", "file": "src/services/article.service.ts:60"},
            {"symbol": "mountArticleRoutes", "file": "src/routes/articles.routes.ts"},
            {"symbol": "slugify", "file": "src/lib/slug.ts"},
        ]})));
        assert_eq!((impact.score, impact.precision), (0.1667, Some(0.5)));
        let prose = case("impact-require-article").score("removeArticle and postComment call it");
        assert_eq!((prose.score, prose.structured), (0.3333, false));

        let rule = case("rule-follow-self").score(&fenced(&json!(
            {"symbol": "followProfile", "file": "src/services/profile.service.ts", "line": 21}
        )));
        assert_eq!(rule.score, 1.0);

        let gap = case("story-delete-article-gap");
        let steps: Vec<Value> = gap
            .story
            .as_ref()
            .unwrap()
            .expected
            .steps
            .iter()
            .map(|s| json!({"symbol": s.symbol, "file": s.file}))
            .collect();
        let verdicts = |ac2: &str| {
            fenced(&json!({"steps": steps, "criteria": [
                {"id": "AC1", "status": "satisfied", "symbol": "requireArticle", "file": "src/services/article.service.ts"},
                {"id": "AC2", "status": ac2, "symbol": "removeArticle", "file": "src/services/article.service.ts"},
                {"id": "AC3", "status": "satisfied", "symbol": "deleteCommentsForArticle", "file": "src/repositories/comment.repository.ts"},
            ]}))
        };
        let caught = gap.score(&verdicts("missing"));
        assert_eq!((caught.score, caught.gap_detected), (1.0, Some(true)));
        let missed = gap.score(&verdicts("satisfied"));
        assert_eq!((missed.score, missed.gap_detected), (0.6667, Some(false)));
    }
}
