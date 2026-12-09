//! Answer extraction and scoring against a story's expected flow and acceptance criteria.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::corpus::{Criterion, Step};

const SYMBOL_KEYS: [&str; 3] = ["symbol", "name", "qualified_name"];
const FILE_KEYS: [&str; 3] = ["file", "file_path", "path"];
const CRITERION_KEYS: [&str; 3] = ["criterion", "criterion_id", "ac"];
const MISSING: [&str; 5] = ["missing", "gap", "unsatisfied", "not_found", "absent"];
const SATISFIED: [&str; 4] = ["satisfied", "found", "met", "covered"];

static LOCATED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z_$][\w$]*)\s+\(?([^\s()]+\.[A-Za-z]+):\d+").unwrap());
static WORKFLOW_STEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\d+\.\s+([A-Za-z_$][\w$.:]*)\s*$").unwrap());

/// One symbol an answer returned; `file` is `None` when the output names the symbol only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) symbol: String,
    pub(crate) file: Option<String>,
}

/// Per-criterion verdicts an answer reported, keyed by `AC<n>`.
#[derive(Debug, Default)]
pub(crate) struct Reported {
    pub(crate) missing: BTreeSet<String>,
    pub(crate) located: BTreeMap<String, Found>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct StepScore {
    pub(crate) recall: f64,
    pub(crate) precision: f64,
    pub(crate) order: f64,
    pub(crate) returned: usize,
}

#[derive(Debug, PartialEq)]
pub(crate) struct CriteriaScore {
    pub(crate) located: usize,
    pub(crate) false_alarms: usize,
    pub(crate) detected: bool,
}

pub(crate) fn tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

pub(crate) fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

pub(crate) fn ratio(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        0.0
    } else {
        round4(part as f64 / whole as f64)
    }
}

fn short_name(name: &str) -> String {
    name.rsplit(['.', ':']).next().unwrap_or(name).to_string()
}

fn clean_file(file: &str) -> String {
    match file.rsplit_once(':') {
        Some((head, line)) if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) => {
            head.to_string()
        }
        _ => file.to_string(),
    }
}

fn first_str<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(Value::as_str))
}

fn walk(value: &Value, visit: &mut impl FnMut(&Map<String, Value>)) {
    match value {
        Value::Object(map) => {
            visit(map);
            map.values().for_each(|child| walk(child, visit));
        }
        Value::Array(items) => items.iter().for_each(|item| walk(item, visit)),
        _ => {}
    }
}

fn dedup(found: Vec<Found>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for item in found {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

fn normalize_ac(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let digits = trimmed
        .strip_prefix("AC")
        .or_else(|| trimmed.strip_prefix("ac"))
        .unwrap_or(trimmed)
        .trim_start_matches(['-', '_', ' ', '#']);
    digits.parse::<u64>().ok().map(|n| format!("AC{n}"))
}

fn criterion_id(obj: &Map<String, Value>) -> Option<String> {
    let labelled_id = obj.get("id").filter(|id| {
        id.as_str()
            .is_some_and(|s| s.trim().to_ascii_uppercase().starts_with("AC"))
    });
    match CRITERION_KEYS
        .iter()
        .find_map(|key| obj.get(*key))
        .or(labelled_id)?
    {
        Value::Number(n) => n.as_u64().map(|n| format!("AC{n}")),
        Value::String(s) => normalize_ac(s),
        _ => None,
    }
}

fn location(obj: &Map<String, Value>) -> Option<Found> {
    let here = first_str(obj, &SYMBOL_KEYS).map(|symbol| Found {
        symbol: short_name(symbol),
        file: first_str(obj, &FILE_KEYS).map(clean_file),
    });
    here.or_else(|| {
        obj.values().find_map(|child| match child {
            Value::Object(inner) => location(inner),
            Value::Array(items) => items
                .iter()
                .find_map(|item| item.as_object().and_then(location)),
            _ => None,
        })
    })
}

/// Steps from any JSON answer: objects carrying a symbol and a file key, in document order.
pub(crate) fn steps_from_json(value: &Value) -> Vec<Found> {
    let mut found = Vec::new();
    walk(value, &mut |obj| {
        if criterion_id(obj).is_some() {
            return;
        }
        if let (Some(symbol), Some(file)) =
            (first_str(obj, &SYMBOL_KEYS), first_str(obj, &FILE_KEYS))
        {
            found.push(Found {
                symbol: short_name(symbol),
                file: Some(clean_file(file)),
            });
        }
    });
    dedup(found)
}

/// Steps from a JSON answer: its top-level `steps` array when it has one, else every located object.
pub(crate) fn steps_from_answer(value: &Value) -> Vec<Found> {
    match value.get("steps") {
        Some(steps @ Value::Array(_)) => steps_from_json(steps),
        _ => steps_from_json(value),
    }
}

/// Criterion verdicts from any JSON answer: objects with an `AC<n>` id and a `status`.
pub(crate) fn reported_from_json(value: &Value) -> Reported {
    let mut reported = Reported::default();
    walk(value, &mut |obj| {
        let Some(id) = criterion_id(obj) else {
            return;
        };
        let status = obj
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if MISSING.contains(&status.as_str()) {
            reported.missing.insert(id);
        } else if SATISFIED.contains(&status.as_str())
            && let Some(found) = location(obj)
        {
            reported.located.entry(id).or_insert(found);
        }
    });
    reported
}

fn string_leaves<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(items) => items.iter().for_each(|item| string_leaves(item, out)),
        Value::Object(map) => map.values().for_each(|child| string_leaves(child, out)),
        _ => {}
    }
}

/// Steps from `cairn ask --json`: graph seeds, callers and callees rendered as `name path:line`.
pub(crate) fn steps_from_ask(value: &Value) -> Vec<Found> {
    let mut leaves = Vec::new();
    string_leaves(&value["results"]["graph"], &mut leaves);
    let found = leaves
        .into_iter()
        .filter_map(|leaf| LOCATED.captures(leaf))
        .map(|caps| Found {
            symbol: caps[1].to_string(),
            file: Some(caps[2].to_string()),
        })
        .collect();
    dedup(found)
}

/// The first function or method seed of `cairn ask --json`, the entry a flow trace starts from.
pub(crate) fn ask_entry(value: &Value) -> Option<String> {
    value["results"]["graph"]["seeds"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|seed| {
            let mut words = seed.split_whitespace();
            match (words.next(), words.next()) {
                (Some("function" | "method"), Some(name)) => Some(name.to_string()),
                _ => None,
            }
        })
}

/// Numbered steps of `compass flow --as-workflow`, with files borrowed from symbols already located.
pub(crate) fn steps_from_workflow(text: &str, known: &[Found]) -> Vec<Found> {
    let found = text
        .lines()
        .filter_map(|line| WORKFLOW_STEP.captures(line))
        .map(|caps| {
            let symbol = short_name(&caps[1]);
            let file = known
                .iter()
                .find(|item| item.symbol == symbol)
                .and_then(|item| item.file.clone());
            Found { symbol, file }
        })
        .collect();
    dedup(found)
}

fn locates(found: &Found, file: &str, symbol: &str) -> bool {
    found.symbol == symbol
        && found.file.as_deref().is_none_or(|got| {
            got == file || file.ends_with(&format!("/{got}")) || got.ends_with(&format!("/{file}"))
        })
}

/// Recall and precision over distinct returned symbols; order is the share of consecutive
/// matched expected steps the answer returned in the same relative order.
pub(crate) fn score_steps(found: &[Found], expected: &[Step]) -> StepScore {
    let ranked: Vec<usize> = expected
        .iter()
        .filter_map(|step| {
            found
                .iter()
                .position(|f| locates(f, &step.file, &step.symbol))
        })
        .collect();
    let relevant = found
        .iter()
        .filter(|f| {
            expected
                .iter()
                .any(|step| locates(f, &step.file, &step.symbol))
        })
        .count();
    let in_order = ranked.windows(2).filter(|pair| pair[0] < pair[1]).count();
    StepScore {
        recall: ratio(ranked.len(), expected.len()),
        precision: ratio(relevant, found.len()),
        order: ratio(in_order, ranked.len().saturating_sub(1)),
        returned: found.len(),
    }
}

pub(crate) fn score_criteria(
    reported: &Reported,
    criteria: &[Criterion],
    planted: Option<&str>,
) -> CriteriaScore {
    let located = criteria
        .iter()
        .filter(|c| Some(c.id.as_str()) != planted)
        .filter(|c| {
            reported
                .located
                .get(&c.id)
                .is_some_and(|found| locates(found, &c.file, &c.symbol))
        })
        .count();
    CriteriaScore {
        located,
        false_alarms: reported
            .missing
            .iter()
            .filter(|id| Some(id.as_str()) != planted)
            .count(),
        detected: planted.is_some_and(|id| reported.missing.contains(id)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn step(file: &str, symbol: &str) -> Step {
        Step {
            file: file.into(),
            symbol: symbol.into(),
        }
    }

    #[test]
    fn step_score_matches_by_symbol_and_file() {
        let expected = [
            step("src/a.ts", "route"),
            step("src/b.ts", "handle"),
            step("src/c.ts", "save"),
        ];
        let found = steps_from_json(&json!({"steps": [
            {"symbol": "b.handle", "file": "src/b.ts:4"},
            {"symbol": "route", "file": "src/other.ts"},
            {"symbol": "save", "file": "src/c.ts"},
            {"symbol": "noise", "file": "src/d.ts"},
        ]}));
        let score = score_steps(&found, &expected);
        let declared = json!({"steps": [{"symbol": "save", "file": "src/c.ts"}],
                              "candidates": [{"symbol": "noise", "file": "src/d.ts"}]});
        assert_eq!(steps_from_answer(&declared).len(), 1);
        assert_eq!(
            score,
            StepScore {
                recall: 0.6667,
                precision: 0.5,
                order: 1.0,
                returned: 4
            }
        );
    }

    #[test]
    fn criteria_verdicts_normalize_ids_and_count_alarms() {
        let reported = reported_from_json(&json!({"criteria": [
            {"id": "AC1", "status": "satisfied", "evidence": {"symbol": "check", "file": "src/a.ts"}},
            {"criterion": 2, "status": "missing"},
            {"criterion": "ac-3", "status": "MISSING"},
        ]}));
        let criteria = [1, 2, 3].map(|n| Criterion {
            id: format!("AC{n}"),
            file: "src/a.ts".into(),
            symbol: "check".into(),
            evidence: String::new(),
        });
        assert_eq!(
            score_criteria(&reported, &criteria, Some("AC2")),
            CriteriaScore {
                located: 1,
                false_alarms: 1,
                detected: true
            }
        );
    }

    #[test]
    fn ask_and_workflow_outputs_yield_located_steps() {
        let ask = json!({"results": {"graph": {
            "seeds": ["interface Row  src/db.ts:1  [repo]", "function remove  src/s.ts:9  [repo]"],
            "callers": ["handle (src/c.ts:3)"],
        }}});
        let known = steps_from_ask(&ask);
        assert_eq!(ask_entry(&ask).as_deref(), Some("remove"));
        assert_eq!(known.len(), 3);
        let flow = steps_from_workflow("  1. remove\n     function\n  2. unknown\n", &known);
        assert_eq!(
            flow,
            [
                Found {
                    symbol: "remove".into(),
                    file: Some("src/s.ts".into())
                },
                Found {
                    symbol: "unknown".into(),
                    file: None
                },
            ]
        );
    }
}
