//! `search-bench`: search quality over the frozen conduit-mini fixture, per query class and for
//! code alone, gated with the release-build p95 latency bound (exit 1 names each failed condition);
//! with `--repo PATH` it only reports.

mod corpus;
mod fixture;
mod latency;
mod metrics;
mod terms;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cairn_query::search::{RawRequest, SearchResponse, Tuning, run_with};
use cairn_query::tools_km::Bundle;
use cairn_query::tools_search::{EffectiveBackend, HASH_MODEL, SemanticEnv, semantic_env};
use cairn_store::paths::{cairn_home, resolve_path, try_load_registry};
use clap::Parser;
use rusqlite::Connection;

use crate::flow_bench::build_cairn;
use crate::flow_bench::corpus::bench_root;
use crate::parity::{Halt, exit_code, make_scratch};
use corpus::{Query, QuerySet, Strictness};
use latency::Latency;
use metrics::{Class, ClassMetrics, Scored};

const CODE_LIMIT: i64 = 10;
const CODE_FIRST_3_FLOOR: usize = 9;
const CODE_FIRST_10_FLOOR: usize = 14;

const OFF: Tuning = Tuning {
    memory_vote_weight: 0.0,
};

fn note(msg: &str) {
    eprintln!("[search-bench] {msg}");
}

#[derive(Parser)]
#[command(
    name = "search-bench",
    about = "Unified-search benchmark: recall@10 and top-3 hit rate with memory re-ranking on and off, \
             the code-scope figures, the quality gate and the p95 latency bound."
)]
struct Args {
    /// Rebuild rust/golden/bench/search/fixture/ from conduit-mini and the seeded corpus.
    #[arg(long, conflicts_with_all = ["repo", "queries", "no_latency"])]
    build_fixture: bool,
    /// Drive this cairn binary for --build-fixture instead of building from the tree.
    #[arg(long, requires = "build_fixture")]
    cairn_exe: Option<PathBuf>,
    /// Build the debug binary for --build-fixture instead of the release one.
    #[arg(long, requires = "build_fixture", conflicts_with = "cairn_exe")]
    debug: bool,
    /// Report over this registered workspace's store with the configured embedder; never gates.
    #[arg(long)]
    repo: Option<PathBuf>,
    /// Labelled query file (default: queries.json, or cairn-queries.json with --repo).
    #[arg(long)]
    queries: Option<PathBuf>,
    /// Leave out the timing and its latency bound.
    #[arg(long)]
    no_latency: bool,
}

fn corpus_root() -> PathBuf {
    bench_root().join("search")
}

fn fixture_dir() -> PathBuf {
    corpus_root().join("fixture")
}

/// The hash embedder pinned explicitly, so the fixture run never reads process configuration.
fn hash_env() -> SemanticEnv {
    SemanticEnv {
        backend: EffectiveBackend::Hash,
        hash_fallback: false,
        native_cold: false,
        model: HASH_MODEL.to_string(),
        server_base_url: None,
        server_api_key: None,
    }
}

/// The defaults (hybrid, every layer) with the route cache left out.
fn defaults(query: &str) -> RawRequest {
    RawRequest {
        query: query.to_string(),
        no_cache: true,
        ..RawRequest::default()
    }
}

fn code_only(query: &str) -> RawRequest {
    RawRequest {
        scope: Some("code".to_string()),
        ..defaults(query)
    }
}

fn run_request(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    raw: RawRequest,
    tuning: Tuning,
) -> Result<SearchResponse, String> {
    let query = raw.query.clone();
    let failed = |message: &str| format!("query {query:?}: {message}");
    let request = raw.validate().map_err(|err| failed(err.message()))?;
    run_with(conn, bundle, &request, None, env, tuning).map_err(|err| failed(err.message()))
}

fn search(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    query: &str,
    tuning: Tuning,
) -> Result<SearchResponse, String> {
    run_request(conn, bundle, env, defaults(query), tuning)
}

fn is_code_query(query: &Query) -> bool {
    query.labels.iter().all(|label| label.starts_with("code:"))
}

/// How many code queries have their labelled symbol among the first code-scope hits.
struct CodeFigures {
    queries: usize,
    first_3: usize,
    first_10: usize,
}

impl CodeFigures {
    fn failures(&self) -> Vec<String> {
        [
            (3, self.first_3, CODE_FIRST_3_FLOOR),
            (10, self.first_10, CODE_FIRST_10_FLOOR),
        ]
        .into_iter()
        .filter(|(_, found, floor)| found < floor)
        .map(|(depth, found, floor)| {
            format!(
                "code scope first {depth}: {found} of {}, at least {floor} required",
                self.queries
            )
        })
        .collect()
    }
}

fn code_figures(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    set: &QuerySet,
    strictness: Strictness,
) -> Result<CodeFigures, String> {
    let mut figures = CodeFigures {
        queries: 0,
        first_3: 0,
        first_10: 0,
    };
    for query in set.queries.iter().filter(|query| is_code_query(query)) {
        let resolved = corpus::resolve(conn, bundle, query, strictness)?;
        let request = RawRequest {
            limit: Some(CODE_LIMIT),
            ..code_only(&query.text)
        };
        let found = run_request(conn, bundle, env, request, Tuning::default())?;
        let scored = metrics::score(&hit_ids(&found), &resolved.relevant);
        figures.queries += 1;
        figures.first_3 += usize::from(scored.top_hit);
        figures.first_10 += usize::from(scored.first_rank.is_some());
    }
    println!(
        "code scope: first 3 {} of {total}, first 10 {} of {total}",
        figures.first_3,
        figures.first_10,
        total = figures.queries
    );
    Ok(figures)
}

fn time_searches(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    set: &QuerySet,
) -> Vec<Latency> {
    let all: Vec<&str> = set.queries.iter().map(|q| q.text.as_str()).collect();
    let code: Vec<&str> = set
        .queries
        .iter()
        .filter(|query| is_code_query(query))
        .map(|query| query.text.as_str())
        .collect();
    let hits = |raw: RawRequest| {
        run_request(conn, bundle, env, raw, Tuning::default()).map(|found| found.hits.len())
    };
    println!(
        "latency: {} warm-up and {} timed rounds per set",
        latency::WARMUPS,
        latency::ROUNDS
    );
    let timed = vec![
        latency::measure("default search", &all, |query| hits(defaults(query))),
        latency::measure("code queries, default search", &code, |query| {
            hits(defaults(query))
        }),
        latency::measure("code queries, code scope", &code, |query| {
            hits(code_only(query))
        }),
    ];
    for set in &timed {
        println!("{}", set.line());
    }
    if !latency::BOUND_CHECKED {
        println!(
            "latency bound: not checked, debug build \
             (run `cargo run --release -p xtask -- search-bench` to check it)"
        );
    }
    timed
}

struct Row<'a> {
    query: &'a Query,
    class: Class,
    run_class: Class,
    boosters: BTreeSet<String>,
    off: Scored,
    on: Scored,
    unresolved: Vec<String>,
}

struct Report<'a> {
    rows: Vec<Row<'a>>,
    embedder: String,
}

impl Report<'_> {
    fn class(&self, class: Class) -> ClassMetrics {
        metrics::aggregate(
            self.rows
                .iter()
                .filter(|row| row.class == class)
                .map(|row| (&row.off, &row.on)),
        )
    }
}

// The response names the configured backend, which is not the embedder a local fallback ran.
fn embedder_label(env: &SemanticEnv, configured: Option<String>) -> String {
    match env.backend {
        EffectiveBackend::Hash => "hash".to_string(),
        EffectiveBackend::Native => "native".to_string(),
        EffectiveBackend::Server | EffectiveBackend::Unavailable => {
            configured.unwrap_or_else(|| "none".to_string())
        }
    }
}

fn hit_ids(response: &SearchResponse) -> Vec<String> {
    response.hits.iter().map(|hit| hit.id.clone()).collect()
}

fn measure<'a>(
    conn: &Connection,
    bundle: &Bundle,
    env: &SemanticEnv,
    set: &'a QuerySet,
    strictness: Strictness,
) -> Result<Report<'a>, String> {
    let mut rows = Vec::with_capacity(set.queries.len());
    let mut configured = None;
    for query in &set.queries {
        let resolved = corpus::resolve(conn, bundle, query, strictness)?;
        let off = search(conn, bundle, env, &query.text, OFF)?;
        let on = search(conn, bundle, env, &query.text, Tuning::default())?;
        configured = configured.or_else(|| on.backend.clone());
        let boosters: BTreeSet<String> = on
            .hits
            .iter()
            .flat_map(|hit| hit.boosted_by.iter().map(|booster| booster.id.clone()))
            .collect();
        let run_class = if boosters.is_empty() {
            Class::Untouched
        } else {
            Class::Touched
        };
        rows.push(Row {
            query,
            class: query.class.unwrap_or(run_class),
            run_class,
            boosters,
            off: metrics::score(&hit_ids(&off), &resolved.relevant),
            on: metrics::score(&hit_ids(&on), &resolved.relevant),
            unresolved: resolved.unresolved,
        });
    }
    Ok(Report {
        rows,
        embedder: embedder_label(env, configured),
    })
}

fn rank(scored: &Scored) -> String {
    scored
        .first_rank
        .map_or_else(|| "-".to_string(), |rank| rank.to_string())
}

fn print_report(set: &QuerySet, report: &Report<'_>) {
    println!(
        "search-bench: {} queries over {}, embedder {}, mode hybrid, scope all (every layer), \
         route cache off",
        report.rows.len(),
        set.fixture,
        report.embedder
    );
    println!(
        "{:<6} {:<10} {:>9} {:>8}",
        "query", "class", "rank off", "rank on"
    );
    for row in &report.rows {
        println!(
            "{:<6} {:<10} {:>9} {:>8}",
            row.query.id,
            row.class.as_str(),
            rank(&row.off),
            rank(&row.on)
        );
    }
    println!(
        "{:<10} {:>7} {:>13} {:>12} {:>9} {:>8}",
        "class", "queries", "recall@10 off", "recall@10 on", "top-3 off", "top-3 on"
    );
    for class in Class::ALL {
        let m = report.class(class);
        println!(
            "{:<10} {:>7} {:>13.4} {:>12.4} {:>9.4} {:>8.4}",
            class.as_str(),
            m.queries,
            m.recall_off,
            m.recall_on,
            m.top_off,
            m.top_on
        );
    }
}

/// Each query whose labelled class or voter the run contradicts.
fn class_disagreements(report: &Report<'_>) -> Vec<String> {
    let mut failed = Vec::new();
    for row in &report.rows {
        if row.class != row.run_class {
            failed.push(format!(
                "{} class: labelled {}, the run gives {}",
                row.query.id,
                row.class.as_str(),
                row.run_class.as_str()
            ));
        }
        if let Some(voter) = &row.query.voter
            && !row.boosters.contains(voter)
        {
            failed.push(format!("{} voter: {voter} boosted no hit", row.query.id));
        }
    }
    failed
}

fn open(db: &Path) -> Result<Connection, String> {
    cairn_store::conn::open_read_only(db).map_err(|err| format!("open {}: {err}", db.display()))
}

fn fixture_run(args: &Args, scratch: &Path) -> Result<u8, Halt> {
    let queries = args
        .queries
        .clone()
        .unwrap_or_else(|| corpus_root().join("queries.json"));
    let set = corpus::load(&queries)?;
    let (db, bundle_dir) = fixture::stage(&fixture_dir(), scratch)?;
    let conn = open(&db)?;
    let bundle = Bundle::new(bundle_dir);
    let env = hash_env();
    let report = measure(&conn, &bundle, &env, &set, Strictness::Exact)?;
    print_report(&set, &report);
    let code = code_figures(&conn, &bundle, &env, &set, Strictness::Exact)?;
    let mut failed = class_disagreements(&report);
    failed.extend(metrics::gate(
        &report.class(Class::Touched),
        &report.class(Class::Untouched),
    ));
    failed.extend(code.failures());
    if !args.no_latency {
        for timed in time_searches(&conn, &bundle, &env, &set) {
            failed.extend(timed.failures());
        }
    }
    failed.extend(terms::check(&conn, &bundle, &env, &bench_root())?);
    if failed.is_empty() {
        println!("gate: pass");
        return Ok(0);
    }
    for condition in &failed {
        println!("FAIL {condition}");
    }
    Ok(1)
}

fn registered_store_home(workspace: &Path) -> Result<PathBuf, String> {
    let key = try_load_registry()?
        .into_iter()
        .find(|(registered, _)| resolve_path(Path::new(registered)) == workspace)
        .map(|(_, key)| key);
    cairn_home()
        .zip(key)
        .map(|(home, key)| home.join(key))
        .ok_or_else(|| {
            format!(
                "{} is not a registered workspace; run `cairn index` there first",
                workspace.display()
            )
        })
}

fn repo_run(args: &Args, repo: &Path) -> Result<u8, Halt> {
    let queries = args
        .queries
        .clone()
        .unwrap_or_else(|| corpus_root().join("cairn-queries.json"));
    let set = corpus::load(&queries)?;
    let home = registered_store_home(&resolve_path(repo))?;
    let conn = open(&home.join(".kg"))?;
    let bundle = Bundle::new(home.join(".knowledge"));
    let env = semantic_env();
    let report = measure(&conn, &bundle, &env, &set, Strictness::Lenient)?;
    print_report(&set, &report);
    for row in &report.rows {
        if !row.unresolved.is_empty() {
            println!("{} unresolved: {}", row.query.id, row.unresolved.join(", "));
        }
    }
    code_figures(&conn, &bundle, &env, &set, Strictness::Lenient)?;
    if !args.no_latency {
        time_searches(&conn, &bundle, &env, &set);
    }
    println!("gate: not checked, a repository run only reports");
    Ok(0)
}

fn execute(args: &Args) -> Result<u8, Halt> {
    if args.build_fixture {
        let exe = match &args.cairn_exe {
            Some(exe) => exe.clone(),
            None => build_cairn(args.debug)?,
        };
        let scratch = make_scratch("cairn-search-fixture-")?;
        let built = fixture::build(
            &exe,
            &bench_root(),
            &corpus_root(),
            &fixture_dir(),
            &scratch,
        );
        let _ = fs::remove_dir_all(&scratch);
        built?;
        note(&format!("wrote {}", fixture_dir().display()));
        return Ok(0);
    }
    if let Some(repo) = &args.repo {
        return repo_run(args, repo);
    }
    let scratch = make_scratch("cairn-search-bench-")?;
    let outcome = fixture_run(args, &scratch);
    let _ = fs::remove_dir_all(&scratch);
    outcome
}

pub fn run(args: &[String]) -> ExitCode {
    let args = match Args::try_parse_from(
        std::iter::once("search-bench".to_string()).chain(args.iter().cloned()),
    ) {
        Ok(args) => args,
        Err(err) => {
            let _ = err.print();
            return ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(2));
        }
    };
    exit_code(execute(&args))
}
