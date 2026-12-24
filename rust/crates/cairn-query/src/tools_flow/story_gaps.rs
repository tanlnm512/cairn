//! Acceptance-criterion verdicts: deterministic concept matching over the traced steps' source.

use std::collections::HashSet;

use super::story::Step;
use super::story_text::{ParsedStory, Vocabulary, WEAK_CONCEPTS, concepts, recognized};

/// Share of a criterion's weighted concepts one evidence window must cover to count as found.
const FOUND_COVERAGE: f64 = 0.5;
const TOPIC_FACTOR: f64 = 0.3;
const SHARED_FACTOR: f64 = 0.6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    Found,
    NotFound,
    Unclear,
}

impl Status {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Found => "found",
            Self::NotFound => "not_found",
            Self::Unclear => "unclear",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Evidence {
    pub step: usize,
    pub symbol: String,
    pub file: String,
    pub line: i64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Verdict {
    pub id: String,
    pub status: Status,
    pub evidence: Option<Evidence>,
    /// Distinctive concepts the evidence lacks (all of them when nothing matched).
    pub missing: Vec<String>,
    /// The precise steps alone do not give this verdict.
    pub inferred: bool,
}

impl Verdict {
    fn strength(&self) -> u8 {
        match (&self.status, &self.evidence) {
            (Status::Found, _) => 2,
            (_, Some(_)) => 1,
            _ => 0,
        }
    }
}

/// One to three adjacent source lines of a step, with their concepts; three only around a
/// guard (`value = ...; if (!value) { throw ... }`).
struct Window {
    step: usize,
    lines: Vec<(i64, String, HashSet<String>)>,
    concepts: HashSet<String>,
}

impl Window {
    /// The line carrying most of the matched concepts: the one to show as evidence.
    fn shown(&self, matched: &[&String]) -> (i64, &str) {
        let hits = |words: &HashSet<String>| matched.iter().filter(|c| words.contains(**c)).count();
        let mut best = &self.lines[0];
        for line in &self.lines[1..] {
            if hits(&line.2) > hits(&best.2) {
                best = line;
            }
        }
        (best.0, best.1.as_str())
    }
}

fn is_comment(text: &str) -> bool {
    ["//", "#", "/*", "*", "--"]
        .iter()
        .any(|marker| text.starts_with(marker))
}

fn is_guard(text: &str) -> bool {
    ["if ", "if(", "unless ", "guard ", "elif ", "else if"]
        .iter()
        .any(|marker| text.starts_with(marker))
}

fn windows(steps: &[&Step]) -> Vec<Window> {
    let mut out = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let lines: Vec<(i64, &str, HashSet<String>)> = step
            .evidence_lines
            .iter()
            .map(|(n, text)| (*n, text.trim(), concepts(text).into_iter().collect()))
            .filter(|(_, text, _)| !text.is_empty() && !is_comment(text))
            .collect();
        let owned =
            |(n, text, words): &(i64, &str, HashSet<String>)| (*n, text.to_string(), words.clone());
        for (i, first) in lines.iter().enumerate() {
            let mut window = Window {
                step: index,
                lines: vec![owned(first)],
                concepts: first.2.clone(),
            };
            out.push(Window {
                step: index,
                lines: window.lines.clone(),
                concepts: window.concepts.clone(),
            });
            for (offset, next) in lines.iter().skip(i + 1).take(2).enumerate() {
                let adjacent = next.0 == first.0 + 1 + offset as i64;
                if !adjacent || (offset == 1 && !is_guard(lines[i + 1].1)) {
                    break;
                }
                window.lines.push(owned(next));
                window.concepts.extend(next.2.iter().cloned());
                out.push(Window {
                    step: index,
                    lines: window.lines.clone(),
                    concepts: window.concepts.clone(),
                });
            }
        }
    }
    out
}

struct Judged<'a> {
    window: &'a Window,
    score: f64,
    anchors: usize,
}

/// Verdict per criterion; the rules are spelled out in docs/cli-reference.md#story. An inferred
/// step counts only where it gives a better verdict than the precise steps.
pub(crate) fn judge(story: &ParsedStory, steps: &[Step], vocab: &Vocabulary) -> Vec<Verdict> {
    let precise: Vec<&Step> = steps.iter().filter(|s| s.inferred.is_none()).collect();
    let verdicts = judge_steps(story, &precise, vocab);
    if precise.len() == steps.len() {
        return verdicts;
    }
    let all: Vec<&Step> = steps.iter().collect();
    verdicts
        .into_iter()
        .zip(judge_steps(story, &all, vocab))
        .map(|(precise, any)| {
            if any.strength() > precise.strength() {
                Verdict {
                    inferred: true,
                    ..any
                }
            } else {
                precise
            }
        })
        .collect()
}

fn judge_steps(story: &ParsedStory, steps: &[&Step], vocab: &Vocabulary) -> Vec<Verdict> {
    let windows = windows(steps);
    let seen: HashSet<&String> = windows.iter().flat_map(|w| w.concepts.iter()).collect();
    let known = |c: &String| vocab.names(c) || seen.contains(c);
    story
        .criteria
        .iter()
        .map(|criterion| {
            let mut own: Vec<String> = Vec::new();
            for concept in &criterion.concepts {
                if !own.contains(concept) {
                    own.push(concept.clone());
                }
            }
            let shared = |c: &String| {
                story
                    .criteria
                    .iter()
                    .any(|other| other.id != criterion.id && other.concepts.contains(c))
            };
            let weight = |c: &String| {
                let mut w = vocab.weight(c);
                if story.is_topic(c) {
                    w *= TOPIC_FACTOR;
                }
                if shared(c) {
                    w *= SHARED_FACTOR;
                }
                w
            };
            let distinctive = |c: &String| {
                !story.is_topic(c) && !vocab.generic(c) && !WEAK_CONCEPTS.contains(&c.as_str())
            };
            let in_code: Vec<&String> = own.iter().filter(|c| known(c)).collect();
            let keys: Vec<&String> = in_code.iter().copied().filter(|c| distinctive(c)).collect();
            let anchors: Vec<&String> = keys.iter().copied().filter(|c| !shared(c)).collect();
            let verdict = |status, evidence, missing| Verdict {
                id: criterion.id.clone(),
                status,
                evidence,
                missing,
                inferred: false,
            };
            if keys.is_empty() {
                let absent: Vec<String> = own
                    .iter()
                    .filter(|c| !known(c) && distinctive(c) && recognized(c))
                    .cloned()
                    .collect();
                let status = if absent.is_empty() {
                    Status::Unclear
                } else {
                    Status::NotFound
                };
                return verdict(status, None, absent);
            }
            let total: f64 = in_code.iter().map(|c| weight(c)).sum();
            let judged: Vec<Judged> = windows
                .iter()
                .filter(|w| keys.iter().any(|k| w.concepts.contains(*k)))
                .map(|window| Judged {
                    window,
                    score: in_code
                        .iter()
                        .filter(|c| window.concepts.contains(**c))
                        .map(|c| weight(c))
                        .sum(),
                    anchors: anchors
                        .iter()
                        .filter(|a| window.concepts.contains(**a))
                        .count(),
                })
                .collect();
            let key_names = || keys.iter().map(|k| (*k).clone()).collect::<Vec<_>>();
            if judged.is_empty() {
                return verdict(Status::NotFound, None, key_names());
            }
            let rich = in_code.iter().filter(|c| !story.is_topic(c)).count() >= 2;
            let anchored_alone = rich
                && judged.iter().any(|j| j.anchors > 0)
                && judged.iter().filter(|j| j.anchors > 0).all(|j| {
                    in_code
                        .iter()
                        .filter(|c| !story.is_topic(c) && j.window.concepts.contains(**c))
                        .count()
                        <= 1
                });
            if anchored_alone {
                return verdict(Status::NotFound, None, key_names());
            }
            let best = judged
                .iter()
                .max_by(|a, b| {
                    a.anchors
                        .cmp(&b.anchors)
                        .then(a.score.total_cmp(&b.score))
                        .then(b.window.step.cmp(&a.window.step))
                        .then(b.window.lines[0].0.cmp(&a.window.lines[0].0))
                })
                .expect("judged is non-empty");
            let coverage = if total > 0.0 { best.score / total } else { 0.0 };
            let found = coverage >= FOUND_COVERAGE && (anchors.is_empty() || best.anchors > 0);
            let step = steps[best.window.step];
            let matched: Vec<&String> = in_code
                .iter()
                .copied()
                .filter(|c| best.window.concepts.contains(*c))
                .collect();
            let (line, text) = best.window.shown(&matched);
            let missing = keys
                .iter()
                .filter(|k| !best.window.concepts.contains(**k))
                .map(|k| (*k).clone())
                .collect();
            verdict(
                if found {
                    Status::Found
                } else {
                    Status::Unclear
                },
                Some(Evidence {
                    step: step.n,
                    symbol: step.symbol.clone(),
                    file: step.file.clone(),
                    line,
                    text: text.to_string(),
                }),
                missing,
            )
        })
        .collect()
}
