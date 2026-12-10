//! Repeat runs: every story answered, confirmed with `cairn story --confirm`, then answered
//! again from the path cache; tokens and latency of run 1 against run 2.

use std::time::Instant;

use serde_json::{Map, Value, json};

use super::score::{self, ratio};
use super::{Bench, Store, charged_tokens, mean, parse};

/// Timed runs per phase; the median is reported, so one slow process start does not skew it.
const TIMED_RUNS: usize = 3;
const HIGHER_IS_WORSE: [&str; 1] = ["early_hits"];
const LOWER_IS_WORSE: [&str; 4] = [
    "cache_hits",
    "run2_mean_recall",
    "run2_mean_precision",
    "run2_criteria_located",
];

fn median(mut values: Vec<u128>) -> u128 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

impl Bench<'_> {
    fn story_run(&self, store: &Store, story: &str, confirm: bool) -> Result<String, String> {
        let mut args = vec!["story", "--json", "--db", &store.db];
        args.extend(["--knowledge", &store.knowledge]);
        if confirm {
            args.push("--confirm");
        }
        args.push(story);
        self.cairn.run(&store.repo, &args)
    }

    /// The first run's output and the median wall time over `TIMED_RUNS`.
    fn timed(&self, store: &Store, story: &str) -> Result<(Value, String, u128), String> {
        let (mut first, mut times) = (None, Vec::new());
        for _ in 0..TIMED_RUNS {
            let start = Instant::now();
            let output = self.story_run(store, story, false)?;
            times.push(start.elapsed().as_millis());
            first.get_or_insert(output);
        }
        let output = first.unwrap_or_default();
        Ok((parse(&output, "story")?, output, median(times)))
    }

    pub(super) fn repeat_block(&self, clean: &Store) -> Result<Value, String> {
        let mut stories = Map::new();
        let (mut recall, mut precision, mut order) = (Vec::new(), Vec::new(), Vec::new());
        let (mut run1_tokens, mut run2_tokens, mut run1_ms, mut run2_ms) = (0, 0, 0, 0);
        let (mut hits, mut early, mut located, mut criteria) = (0, 0, 0, 0);
        for story in self.stories {
            let (first, first_out, first_ms) = self.timed(clean, &story.text)?;
            self.story_run(clean, &story.text, true)?;
            let (second, second_out, second_ms) = self.timed(clean, &story.text)?;
            let steps =
                score::score_steps(&score::steps_from_answer(&second), &story.expected.steps);
            let verdict = score::score_criteria(
                &score::reported_from_json(&second),
                &story.expected.criteria,
                None,
            );
            let (tokens1, tokens2) = (
                charged_tokens(&first_out, self.scratch),
                charged_tokens(&second_out, self.scratch),
            );
            let hit = second["cached"].is_object();
            let early_hit = first["cached"].is_object();
            hits += usize::from(hit);
            early += usize::from(early_hit);
            recall.push(steps.recall);
            precision.push(steps.precision);
            order.push(steps.order);
            located += verdict.located;
            criteria += story.expected.criteria.len();
            run1_tokens += tokens1;
            run2_tokens += tokens2;
            run1_ms += first_ms;
            run2_ms += second_ms;
            stories.insert(
                story.name.clone(),
                json!({
                    "cached": hit,
                    "run1_cached": early_hit,
                    "run1_tokens": tokens1,
                    "run2_tokens": tokens2,
                    "run2_recall": steps.recall,
                    "run2_precision": steps.precision,
                    "run2_criteria_located": verdict.located,
                    "latency_ms": {"run1": first_ms, "run2": second_ms},
                }),
            );
        }
        Ok(json!({
            "stories": stories,
            "totals": {
                "cache_hits": hits,
                "early_hits": early,
                "run1_tokens": run1_tokens,
                "run2_tokens": run2_tokens,
                "run2_token_ratio": ratio(run2_tokens, run1_tokens),
                "run2_mean_recall": mean(&recall),
                "run2_mean_precision": mean(&precision),
                "run2_mean_order": mean(&order),
                "run2_criteria_located": located,
                "criteria_total": criteria,
                "latency_ms": {
                    "runs_per_phase": TIMED_RUNS,
                    "run1": run1_ms,
                    "run2": run2_ms,
                },
            },
        }))
    }
}

/// Cache regressions: fewer hits, a hit before any confirmation, a worse cached answer, or
/// cached tokens past the tolerance. Latency is reported, never gated.
pub(super) fn regressions(baseline: &Value, now: &Value, tolerance: f64) -> Vec<String> {
    let Some(base) = baseline.get("repeat").filter(|v| v.is_object()) else {
        return Vec::new();
    };
    let Some(current) = now.get("repeat").filter(|v| v.is_object()) else {
        return vec!["repeat: the confirm-and-rerun pass no longer runs".to_string()];
    };
    let metric = |block: &Value, key: &str| block["totals"][key].as_f64().unwrap_or(0.0);
    let mut found = Vec::new();
    for key in LOWER_IS_WORSE {
        let (was, is) = (metric(base, key), metric(current, key));
        if is + 1e-9 < was {
            found.push(format!("repeat: {key} fell {was} -> {is}"));
        }
    }
    for key in HIGHER_IS_WORSE {
        let (was, is) = (metric(base, key), metric(current, key));
        if is > was {
            found.push(format!("repeat: {key} rose {was} -> {is}"));
        }
    }
    let (was, is) = (metric(base, "run2_tokens"), metric(current, "run2_tokens"));
    if is > was * tolerance {
        found.push(format!(
            "repeat: run2_tokens {was} -> {is} exceed {tolerance}x"
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(hits: u64, early: u64, tokens: u64) -> Value {
        json!({"repeat": {"totals": {
            "cache_hits": hits, "early_hits": early, "run2_tokens": tokens,
            "run2_mean_recall": 1.0, "run2_mean_precision": 1.0, "run2_criteria_located": 3,
        }}})
    }

    #[test]
    fn compare_flags_lost_hits_early_hits_and_token_growth() {
        let base = report(8, 0, 100);
        assert!(regressions(&base, &report(8, 0, 110), 1.1).is_empty());
        assert_eq!(regressions(&base, &report(7, 1, 111), 1.1).len(), 3);
        assert_eq!(regressions(&base, &json!({}), 1.1).len(), 1);
        assert!(regressions(&json!({}), &json!({}), 1.1).is_empty());
    }
}
