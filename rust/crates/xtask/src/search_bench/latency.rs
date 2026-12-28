//! NFR-002: the p95 of a set of searches, over all timed rounds and per round.

use std::time::Instant;

use super::metrics::p95;

pub(super) const WARMUPS: usize = 1;
pub(super) const ROUNDS: usize = 5;
pub(super) const BOUND_MS: f64 = 50.0;
/// The bound is stated for a release build; unoptimized timings are reported without gating.
pub(super) const BOUND_CHECKED: bool = !cfg!(debug_assertions);

pub(super) struct Latency {
    pub name: &'static str,
    pub queries: usize,
    pub round_p95_ms: Vec<f64>,
    /// Over the searches of every timed round.
    pub p95_ms: f64,
    pub errors: usize,
    /// Queries that found at least one hit.
    pub answered: usize,
}

impl Latency {
    fn sorted(&self) -> Vec<f64> {
        let mut sorted = self.round_p95_ms.clone();
        sorted.sort_by(f64::total_cmp);
        sorted
    }

    pub(super) fn median_ms(&self) -> f64 {
        self.sorted()[self.round_p95_ms.len() / 2]
    }

    fn spread_ms(&self) -> f64 {
        let sorted = self.sorted();
        sorted[sorted.len() - 1] - sorted[0]
    }

    pub(super) fn line(&self) -> String {
        let rounds: Vec<String> = self
            .round_p95_ms
            .iter()
            .map(|ms| format!("{ms:.2}"))
            .collect();
        format!(
            "latency {}: {} queries, p95 per round {} ms, median {:.2} ms, spread {:.2} ms, \
             errors {}, answered {}, bound {BOUND_MS} ms\n\
             overall p95 {}: {:.2} ms",
            self.name,
            self.queries,
            rounds.join(" "),
            self.median_ms(),
            self.spread_ms(),
            self.errors,
            self.answered,
            self.name,
            self.p95_ms
        )
    }

    pub(super) fn failures(&self) -> Vec<String> {
        let mut failed = Vec::new();
        if self.errors > 0 {
            failed.push(format!(
                "latency {}: {} searches failed",
                self.name, self.errors
            ));
        }
        let slowest = self.p95_ms.max(self.median_ms());
        if BOUND_CHECKED && slowest > BOUND_MS {
            failed.push(format!(
                "latency {}: p95 {slowest:.2} ms is above the {BOUND_MS} ms bound",
                self.name
            ));
        }
        failed
    }
}

/// `search` returns how many hits a query found.
pub(super) fn measure(
    name: &'static str,
    queries: &[&str],
    search: impl Fn(&str) -> Result<usize, String>,
) -> Latency {
    let mut round_p95_ms = Vec::with_capacity(ROUNDS);
    let mut all = Vec::with_capacity(ROUNDS * queries.len());
    let mut errors = 0;
    let mut answered = vec![false; queries.len()];
    for round in 0..WARMUPS + ROUNDS {
        let mut samples = Vec::with_capacity(queries.len());
        for (query, answered) in queries.iter().zip(&mut answered) {
            let started = Instant::now();
            let found = search(query);
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            match found {
                Ok(hits) => *answered |= hits > 0,
                Err(why) => {
                    errors += 1;
                    super::note(&why);
                }
            }
        }
        if round >= WARMUPS {
            round_p95_ms.push(p95(&samples));
            all.append(&mut samples);
        }
    }
    Latency {
        name,
        queries: queries.len(),
        round_p95_ms,
        p95_ms: p95(&all),
        errors,
        answered: answered.into_iter().filter(|found| *found).count(),
    }
}
