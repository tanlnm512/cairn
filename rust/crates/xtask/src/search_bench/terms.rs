//! Business-word queries over the fixture, before and after the workspace learns its terms.

use std::path::Path;

use cairn_query::search::Tuning;
use cairn_query::tools_flow::{Term, add_term};
use cairn_query::tools_km::Bundle;
use cairn_query::tools_search::SemanticEnv;
use rusqlite::Connection;

use super::corpus::{self, QuerySet, Strictness};
use super::metrics::{self, Scored};
use super::{hit_ids, rank, search};
use crate::flow_bench::corpus::load_terms;

const TOP: usize = 10;

fn ranks(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    set: &QuerySet,
) -> Result<Vec<Scored>, String> {
    set.queries
        .iter()
        .map(|query| {
            let resolved = corpus::resolve(conn, bundle, query, Strictness::Exact)?;
            let found = search(conn, bundle, env, &query.text, Tuning::default())?;
            Ok(metrics::score(&hit_ids(&found), &resolved.relevant))
        })
        .collect()
}

/// Adds the terms to the staged bundle, so it runs last; returns the queries that miss the
/// top hits once the terms are known.
pub(super) fn check(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    bench: &Path,
) -> Result<Vec<String>, String> {
    let set = corpus::load(&bench.join("search").join("term-queries.json"))?;
    let before = ranks(conn, bundle, env, &set)?;
    for term in load_terms(bench)? {
        let term = Term {
            title: term.term,
            meaning: None,
            aliases: term.aliases,
            code: term.code,
        };
        add_term(conn, bundle, &term).map_err(|err| err.0)?;
    }
    let after = ranks(conn, bundle, env, &set)?;
    println!(
        "{:<6} {:>13} {:>10}",
        "query", "without terms", "with terms"
    );
    let mut failed = Vec::new();
    for ((query, before), after) in set.queries.iter().zip(&before).zip(&after) {
        println!("{:<6} {:>13} {:>10}", query.id, rank(before), rank(after));
        if after.first_rank.is_none_or(|found| found > TOP) {
            failed.push(format!(
                "{} terms: the labelled symbol is not in the top {TOP}",
                query.id
            ));
        }
    }
    Ok(failed)
}
