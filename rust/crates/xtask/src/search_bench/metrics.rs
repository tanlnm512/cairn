//! recall@10, top-3 hit rate, per-class aggregates and the quality gate.

use std::collections::BTreeSet;

const RECALL_DEPTH: usize = 10;
const TOP_DEPTH: usize = 3;
pub(super) const MIN_CLASS_QUERIES: usize = 10;
const EPSILON: f64 = 1e-12;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Class {
    Touched,
    Untouched,
}

impl Class {
    pub(super) const ALL: [Class; 2] = [Class::Touched, Class::Untouched];

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Class::Touched => "touched",
            Class::Untouched => "untouched",
        }
    }

    pub(super) fn parse(name: &str) -> Option<Class> {
        Self::ALL.into_iter().find(|class| class.as_str() == name)
    }
}

/// One query's scores in one arm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scored {
    pub recall: f64,
    pub top_hit: bool,
    /// 1-based rank of the first relevant hit.
    pub first_rank: Option<usize>,
}

pub(super) fn score(hit_ids: &[String], relevant: &BTreeSet<String>) -> Scored {
    let found = hit_ids
        .iter()
        .take(RECALL_DEPTH)
        .filter(|id| relevant.contains(*id))
        .collect::<BTreeSet<_>>()
        .len();
    let first_rank = hit_ids
        .iter()
        .position(|id| relevant.contains(id))
        .map(|index| index + 1);
    Scored {
        recall: if relevant.is_empty() {
            0.0
        } else {
            found as f64 / relevant.len() as f64
        },
        top_hit: first_rank.is_some_and(|rank| rank <= TOP_DEPTH),
        first_rank,
    }
}

/// A class's averages with re-ranking off and on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClassMetrics {
    pub queries: usize,
    pub recall_off: f64,
    pub recall_on: f64,
    pub top_off: f64,
    pub top_on: f64,
}

pub(super) fn aggregate<'a>(arms: impl Iterator<Item = (&'a Scored, &'a Scored)>) -> ClassMetrics {
    let mut sums = ClassMetrics {
        queries: 0,
        recall_off: 0.0,
        recall_on: 0.0,
        top_off: 0.0,
        top_on: 0.0,
    };
    for (off, on) in arms {
        sums.queries += 1;
        sums.recall_off += off.recall;
        sums.recall_on += on.recall;
        sums.top_off += f64::from(u8::from(off.top_hit));
        sums.top_on += f64::from(u8::from(on.top_hit));
    }
    if sums.queries == 0 {
        return sums;
    }
    let count = sums.queries as f64;
    ClassMetrics {
        queries: sums.queries,
        recall_off: sums.recall_off / count,
        recall_on: sums.recall_on / count,
        top_off: sums.top_off / count,
        top_on: sums.top_on / count,
    }
}

/// Each failed gate condition, named with its on and off values.
pub(super) fn gate(touched: &ClassMetrics, untouched: &ClassMetrics) -> Vec<String> {
    let mut failed = Vec::new();
    for (class, metrics) in [("touched", touched), ("untouched", untouched)] {
        if metrics.queries < MIN_CLASS_QUERIES {
            failed.push(format!(
                "{class} queries: {} labelled, at least {MIN_CLASS_QUERIES} required",
                metrics.queries
            ));
        }
    }
    if untouched.recall_on + EPSILON < untouched.recall_off {
        failed.push(format!(
            "untouched recall@10: on {:.4} is below off {:.4}",
            untouched.recall_on, untouched.recall_off
        ));
    }
    if touched.top_on <= touched.top_off + EPSILON {
        failed.push(format!(
            "touched top-3 hit rate: on {:.4} is not above off {:.4}",
            touched.top_on, touched.top_off
        ));
    }
    failed
}

/// Nearest-rank 95th percentile.
pub(super) fn p95(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (0.95 * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn scores_follow_the_definitions_on_a_worked_example() {
        let relevant: BTreeSet<String> = ids(&["a", "k"]).into_iter().collect();
        let ranked = ids(&["x", "y", "z", "a", "b", "c", "d", "e", "f", "g", "k"]);
        let off = score(&ranked, &relevant);
        assert_eq!(
            (off.recall, off.top_hit, off.first_rank),
            (0.5, false, Some(4))
        );
        let on = score(&ids(&["a", "k"]), &relevant);
        assert_eq!((on.recall, on.top_hit, on.first_rank), (1.0, true, Some(1)));
        let class = aggregate([(&off, &on), (&on, &on)].into_iter());
        assert_eq!(
            class,
            ClassMetrics {
                queries: 2,
                recall_off: 0.75,
                recall_on: 1.0,
                top_off: 0.5,
                top_on: 1.0,
            }
        );
        assert_eq!(p95(&[5.0, 1.0, 4.0, 2.0, 3.0]), 5.0);
        let twenty: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(p95(&twenty), 19.0);
    }
}
