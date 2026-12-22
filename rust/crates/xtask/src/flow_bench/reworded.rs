//! Reworded runs: the stories told in business words, answered without and then with the
//! terms that map those words to the code's.

use serde_json::{Map, Value, json};

use super::corpus::{Retold, Reworded};
use super::score;
use super::{Bench, Store, mean, parse};

const LOWER_IS_WORSE: [&str; 3] = ["criteria_located", "flows_reused", "mean_recall"];

struct Run {
    located: usize,
    recall: f64,
    reused: bool,
}

impl Bench<'_> {
    fn reworded_run(&self, store: &Store, told: &Retold) -> Result<Run, String> {
        let story = &told.story;
        let base = ["story", "--json", "--db", &store.db];
        let tail = ["--knowledge", &store.knowledge, &story.text];
        let run = |extra: &[&str]| -> Result<Value, String> {
            let output = self
                .cairn
                .run(&store.repo, &[&base[..], extra, &tail[..]].concat())?;
            parse(&output, "reworded story")
        };
        let fresh = run(&["--no-cache"])?;
        let cached = run(&[])?;
        let verdict = score::score_criteria(
            &score::reported_from_json(&fresh),
            &story.expected.criteria,
            None,
        );
        let steps = score::score_steps(&score::steps_from_answer(&fresh), &story.expected.steps);
        Ok(Run {
            located: verdict.located,
            recall: steps.recall,
            reused: cached["cached"]["intent"].as_str() == Some(told.original_title.as_str()),
        })
    }

    /// Needs the original stories confirmed in the store's bundle; leaves the terms there.
    pub(super) fn reworded_block(
        &self,
        store: &Store,
        reworded: &Reworded,
    ) -> Result<Value, String> {
        let answer = || -> Result<Vec<Run>, String> {
            reworded
                .stories
                .iter()
                .map(|told| self.reworded_run(store, told))
                .collect()
        };
        let without = answer()?;
        for term in &reworded.terms {
            let mut args = term.add_args();
            args.extend(["--db", &store.db, "--knowledge", &store.knowledge]);
            self.cairn.run(&store.repo, &args)?;
        }
        let with = answer()?;
        let mut stories = Map::new();
        for ((told, before), after) in reworded.stories.iter().zip(&without).zip(&with) {
            stories.insert(
                told.story.name.clone(),
                json!({
                    "criteria_located": {"without_terms": before.located, "with_terms": after.located},
                    "flow_reused": {"without_terms": before.reused, "with_terms": after.reused},
                }),
            );
        }
        let located = |runs: &[Run]| runs.iter().map(|r| r.located).sum::<usize>();
        let reused = |runs: &[Run]| runs.iter().filter(|r| r.reused).count();
        let recall: Vec<f64> = with.iter().map(|r| r.recall).collect();
        Ok(json!({
            "stories": stories,
            "totals": {
                "stories": reworded.stories.len(),
                "criteria_located": located(&with),
                "criteria_located_without_terms": located(&without),
                "flows_reused": reused(&with),
                "flows_reused_without_terms": reused(&without),
                "mean_recall": mean(&recall),
            },
        }))
    }
}

/// Business terms helping less than the baseline recorded.
pub(super) fn regressions(baseline: &Value, now: &Value) -> Vec<String> {
    let base = &baseline["reworded"]["totals"];
    let current = &now["reworded"]["totals"];
    LOWER_IS_WORSE
        .into_iter()
        .filter_map(|key| {
            let (was, is) = (base[key].as_f64()?, current[key].as_f64().unwrap_or(0.0));
            (is + 1e-9 < was).then(|| format!("reworded: {key} fell {was} -> {is}"))
        })
        .collect()
}
