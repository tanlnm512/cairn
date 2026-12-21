//! NFR-003: p95 of `search` over every layer under an absolute bound, timed in one run with the
//! symbol hybrid pipeline over the same queries, whose p95 is reported for comparison only.

use std::time::Instant;

use cairn_query::search::{DEFAULT_LIMIT, DEFAULT_THRESHOLD, Tuning};
use cairn_query::tools_km::Bundle;
use cairn_query::tools_search::{SemanticEnv, hybrid_symbols};
use rusqlite::Connection;

use super::metrics::p95;
use super::search;

pub(super) const WARMUPS: usize = 1;
pub(super) const RUNS: usize = 5;
pub(super) const BOUND_MS: f64 = 50.0;
/// The bound is stated for a release build; unoptimized timings are reported without gating.
pub(super) const BOUND_CHECKED: bool = !cfg!(debug_assertions);

pub(super) struct Latency {
    pub search_ms: f64,
    pub symbols_ms: f64,
    pub samples: usize,
}

impl Latency {
    pub(super) fn within_bound(&self) -> bool {
        self.search_ms <= BOUND_MS
    }

    pub(super) fn ratio(&self) -> f64 {
        self.search_ms / self.symbols_ms
    }
}

fn millis(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

pub(super) fn measure(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    queries: &[&str],
) -> Result<Latency, String> {
    let (mut unified, mut symbols) = (Vec::new(), Vec::new());
    for query in queries {
        for run in 0..WARMUPS + RUNS {
            let started = Instant::now();
            search(conn, bundle, env, query, Tuning::default())?;
            let search_ms = millis(started);
            let started = Instant::now();
            hybrid_symbols(conn, query, DEFAULT_LIMIT, DEFAULT_THRESHOLD, env);
            let symbols_ms = millis(started);
            if run >= WARMUPS {
                unified.push(search_ms);
                symbols.push(symbols_ms);
            }
        }
    }
    Ok(Latency {
        search_ms: p95(&unified),
        symbols_ms: p95(&symbols),
        samples: unified.len(),
    })
}
