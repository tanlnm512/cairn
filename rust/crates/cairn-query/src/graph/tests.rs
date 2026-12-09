//! Impact traversal, trace, taint, path, deps and Mermaid contracts on a synthetic store.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::cross_repo::cross_repo_deps;
use super::impact::impact_analysis_seeded;
use super::taint::{
    PATTERN_CAP, TaintPath, find_paths_registry, find_paths_registry_limited, find_symbol_paths,
    find_symbol_paths_limited, intersect_seeds_registry, resolve_pattern_symbols,
    resolve_pattern_symbols_capped,
};
use super::trace::trace_flow_opts;
use super::viz::{get_impact_graph, to_mermaid};
use crate::graph::trace_flow;

fn store() -> rusqlite::Connection {
    let conn =
        cairn_store::schema::open_initialized(std::path::Path::new(":memory:")).expect("store");
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'src/app.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-invoke-a', 'f1', 'invoke', 'A.invoke', 'method', 1, 2),
                  ('s-invoke-b', 'f1', 'invoke', 'B.invoke', 'method', 4, 5),
                  ('s-caller', 'f1', 'caller', 'caller', 'function', 8, 9);
         INSERT INTO edges (id, source_id, target_id, kind, resolution)
           VALUES ('e1', 's-caller', 's-invoke-a', 'call', 'exact'),
                  ('e2', 's-caller', 's-invoke-b', 'call', 'exact');",
    )
    .expect("seed rows");
    conn
}

fn seed(conn: &rusqlite::Connection, sql: &str) {
    conn.execute_batch(sql).expect("extra rows");
}

/// Frontier wider than one `IN_CHUNK` (400): `m0001` lands in the first
/// chunk and `m0450` in the second, all one exact hop from `caller`.
fn wide_store() -> rusqlite::Connection {
    let conn = store();
    seed(
        &conn,
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 450)
         INSERT INTO symbols (id, file_id, name, qualified_name, kind)
           SELECT 's-m' || printf('%04d', i), 'f1', 'm' || printf('%04d', i),
                  'm' || printf('%04d', i), 'function' FROM seq;
         WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 450)
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           SELECT 'e-m' || printf('%04d', i), 's-caller', 's-m' || printf('%04d', i),
                  'm' || printf('%04d', i), 'call', 'exact' FROM seq;",
    );
    conn
}

fn hop_labels(paths: &[super::taint::SymbolPath]) -> Vec<Vec<(String, String)>> {
    paths
        .iter()
        .map(|p| {
            p.hops
                .iter()
                .map(|h| (h.symbol.clone(), h.resolution.clone()))
                .collect()
        })
        .collect()
}

fn ids(values: &[&str]) -> HashSet<String> {
    values.iter().map(|v| (*v).to_string()).collect()
}

#[test]
fn closure_fast_path_keeps_direct_callers_of_an_overloaded_seed() {
    let conn = store();
    // The closure builder dedupes by (source, target name), so only one
    // of the two `invoke` targets survives the build.
    conn.execute(
        "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
         VALUES ('s-caller', 'invoke', 's-invoke-a', 1)",
        [],
    )
    .expect("closure row");
    let impacted: Vec<(String, i64)> =
        impact_analysis_seeded(&conn, "invoke", "s-invoke-b", 2, 100, false)
            .expect("impact")
            .impacted
            .into_iter()
            .map(|e| (e.symbol, e.depth))
            .collect();
    assert_eq!(impacted, vec![("caller".to_string(), 0)]);
}

/// Store with a fresh closure whose only row names the seed's caller.
fn fresh_closure_store(depth: Option<&str>) -> rusqlite::Connection {
    let conn = store();
    conn.execute_batch("INSERT INTO closure_state (key, value) VALUES ('stale', '0')")
        .expect("stale marker");
    if let Some(depth) = depth {
        conn.execute(
            "INSERT INTO closure_state (key, value) VALUES ('depth', ?1)",
            [depth],
        )
        .expect("depth marker");
    }
    conn.execute(
        "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
         VALUES ('s-caller', 'invoke', 's-invoke-a', 1)",
        [],
    )
    .expect("closure row");
    conn
}

#[test]
fn a_closure_built_shallower_than_the_query_is_not_served() {
    // A query of `d` hops reads rows through distance `d + 1`, so the
    // closure must be built at least one level deeper than the query.
    let shallow = fresh_closure_store(Some("1"));
    assert!(
        !super::impact::closure_ready_for(&shallow, 1),
        "a depth-1 closure lacks the distance-2 rows a depth-1 query reads"
    );
    assert!(!super::impact::closure_ready_for(&shallow, 3));
    let deep = fresh_closure_store(Some("4"));
    assert!(super::impact::closure_ready_for(&deep, 3));
    assert!(
        super::impact::closure_ready_for(&deep, 1),
        "a deeper closure serves a shallower query"
    );
    // A closure that records no depth was built to the default.
    let undated = fresh_closure_store(None);
    assert!(super::impact::closure_ready_for(&undated, 3));
}

#[test]
fn impact_graph_metadata_reports_a_truncated_traversal() {
    let small = store();
    let graph = get_impact_graph(&small, "invoke", 5).expect("impact graph");
    assert_eq!(graph["metadata"]["truncated"], Value::Bool(false));

    // 600 direct callers overflow the 500-entry impact budget.
    let wide = store();
    seed(
        &wide,
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 600)
         INSERT INTO symbols (id, file_id, name, kind)
           SELECT 's-c' || printf('%04d', i), 'f1', 'c' || printf('%04d', i), 'function' FROM seq;
         WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 600)
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           SELECT 'e-c' || printf('%04d', i), 's-c' || printf('%04d', i), 's-invoke-a',
                  'invoke', 'call', 'exact' FROM seq;",
    );
    let graph = get_impact_graph(&wide, "invoke", 5).expect("impact graph");
    assert_eq!(graph["metadata"]["truncated"], Value::Bool(true));
}

#[test]
fn closure_fast_path_matches_the_dfs_without_a_closure_table() {
    let conn = store();
    for seed in ["s-invoke-a", "s-invoke-b"] {
        let dfs = impact_analysis_seeded(&conn, "invoke", seed, 2, 100, false).expect("dfs impact");
        assert_eq!(dfs.impacted.len(), 1, "seed {seed}");
        assert_eq!(dfs.impacted[0].symbol, "caller");
    }
}

#[test]
fn default_depth_rides_the_closure_fast_path() {
    let conn = store();
    conn.execute(
        "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
         VALUES ('s-caller', 'invoke', 's-invoke-a', 1)",
        [],
    )
    .expect("closure row");
    // The MCP default depth is 3 (< CLOSURE_MAX_DEPTH): both entry points
    // must agree with the DFS result at that depth.
    let dfs = crate::graph::impact_analysis(&conn, "invoke", 3, false, 100).expect("impact");
    assert!(
        dfs.impacted.iter().any(|e| e.symbol == "caller"),
        "closure path must surface the caller: {:?}",
        dfs.impacted
    );
    let nav = crate::tools_nav::impact_analysis(&conn, "invoke", 3, false, 100, None)
        .expect("nav impact");
    assert!(
        nav.impacted.iter().any(|e| e.symbol == "caller"),
        "nav layer must ride the same fast path: {} entries",
        nav.impacted.len()
    );
}

#[test]
fn empty_taint_category_finds_no_paths() {
    let conn = store();
    let sinks = vec![("sql".to_string(), vec!["execute".to_string()])];
    let no_sources = vec![("http".to_string(), Vec::new())];
    assert_eq!(
        find_paths_registry(&conn, &no_sources, &sinks, "http", "sql", false, 4)
            .expect("empty source category")
            .len(),
        0
    );
    assert_eq!(
        find_paths_registry(&conn, &sinks, &no_sources, "sql", "http", false, 4)
            .expect("empty sink category")
            .len(),
        0
    );
    let seeds = HashSet::from(["caller".to_string()]);
    assert_eq!(
        intersect_seeds_registry(&conn, &(no_sources, sinks), &seeds, false,)
            .expect("registry with an empty side")
            .len(),
        0
    );
}

#[test]
fn a_taint_budget_returns_a_prefix_of_the_paths_with_hop_lines() {
    let conn = store();
    seed(
        &conn,
        "INSERT INTO symbols (id, file_id, name, kind, line_start, line_end) VALUES
            ('s-a', 'f1', 'a', 'function', 12, 13),
            ('s-b', 'f1', 'b', 'function', 16, 17),
            ('s-step', 'f1', 'step', 'function', 20, 21);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution, line) VALUES
            ('e-ca', 's-caller', 's-a', 'a', 'calls', 'exact', 9),
            ('e-cb', 's-caller', 's-b', 'b', 'calls', 'exact', 10),
            ('e-as', 's-a', 's-step', 'step', 'calls', 'exact', 12),
            ('e-bs', 's-b', 's-step', 'step', 'calls', 'exact', 16);",
    );
    let sources = vec![("src".to_string(), vec!["invoke".to_string()])];
    let sinks = vec![("sink".to_string(), vec!["step".to_string()])];
    let all =
        find_paths_registry(&conn, &sources, &sinks, "src", "sink", false, 4).expect("every path");
    assert_eq!(all.len(), 2, "{all:?}");
    let registry = (sources, sinks);

    let one = find_paths_registry_limited(&conn, &registry, "src", "sink", false, 4, 1)
        .expect("budgeted paths");
    assert_eq!(one.len(), 1, "{one:?}");
    let chain = |path: &TaintPath| {
        path.hops
            .iter()
            .map(|hop| (hop.symbol.clone(), hop.line))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        chain(&one[0]),
        chain(&all[0]),
        "a budget keeps the first paths"
    );
    assert_eq!(
        all[0].hops[0].line,
        Some(8),
        "the entry carries its definition line"
    );
    assert_eq!(
        find_paths_registry_limited(&conn, &registry, "src", "sink", false, 4, 0)
            .expect("zero budget")
            .len(),
        0
    );
}

#[test]
fn seed_intersection_keeps_paths_that_start_or_end_at_a_seed_only() {
    let conn = store();
    seed(
        &conn,
        "INSERT INTO symbols (id, file_id, name, kind, line_start, line_end) VALUES
            ('s-a', 'f1', 'a', 'function', 12, 13),
            ('s-b', 'f1', 'b', 'function', 16, 17),
            ('s-step', 'f1', 'step', 'function', 20, 21);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution, line) VALUES
            ('e-ca', 's-caller', 's-a', 'a', 'calls', 'exact', 9),
            ('e-cb', 's-caller', 's-b', 'b', 'calls', 'exact', 10),
            ('e-as', 's-a', 's-step', 'step', 'calls', 'exact', 12),
            ('e-bs', 's-b', 's-step', 'step', 'calls', 'exact', 16);",
    );
    let registry = (
        vec![("src".to_string(), vec!["invoke".to_string()])],
        vec![("sink".to_string(), vec!["step".to_string()])],
    );
    let paths_for = |name: &str| {
        let seeds = HashSet::from([name.to_string()]);
        intersect_seeds_registry(&conn, &registry, &seeds, false).expect("intersection")
    };
    assert_eq!(
        paths_for("caller").len(),
        2,
        "an entry seed keeps its paths"
    );
    let ends_at_a = paths_for("a");
    assert_eq!(ends_at_a.len(), 1, "{ends_at_a:?}");
    assert_eq!(ends_at_a[0].hops.last().expect("hop").symbol, "a");
    assert!(
        paths_for("step").is_empty(),
        "a callee of the sink is no seed"
    );
    assert!(paths_for("unrelated").is_empty());
}

#[test]
fn trace_flow_with_an_unknown_entry_id_is_empty() {
    let conn = store();
    seed(
        &conn,
        "INSERT INTO files (id, repo_id, path, language) VALUES ('f2', 'r', 'src/run.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind)
           VALUES ('s-run', 'f2', 'run', 'run', 'function'),
                  ('s-step', 'f2', 'step', 'step', 'function');
         INSERT INTO edges (id, source_id, target_id, kind, resolution)
           VALUES ('e-run', 's-run', 's-step', 'call', 'exact');",
    );
    let known = trace_flow_opts(&conn, "run", 5, Some("s-run"));
    assert_eq!(known.total, 2);
    // A stale or mistyped id must not degrade to the by-name trace.
    let unknown = trace_flow_opts(&conn, "run", 5, Some("stale-or-typo"));
    assert!(unknown.chain.is_empty());
    assert_eq!(
        (unknown.total, unknown.truncated, unknown.cycles.len()),
        (0, false, 0)
    );
}

#[test]
fn flow_chain_breaks_name_ties_by_repo_file_and_id() {
    let conn = store();
    seed(
        &conn,
        "INSERT INTO repos (id, name, path, language) VALUES ('z', 'z', '.', 'rust');
         INSERT INTO files (id, repo_id, path, language) VALUES
            ('fd', 'r', 'd.rs', 'rust'), ('fc', 'r', 'c.rs', 'rust'),
            ('fb', 'r', 'b.rs', 'rust'), ('fa', 'r', 'a.rs', 'rust'),
            ('fz', 'z', 'z.rs', 'rust');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind) VALUES
            ('s-entry', 'f1', 'entry', 'entry', 'function'),
            ('s-fmt-d', 'fd', 'fmt', 'fmt', 'function'),
            ('s-fmt-c', 'fc', 'fmt', 'fmt', 'function'),
            ('s-fmt-b', 'fb', 'fmt', 'fmt', 'function'),
            ('s-fmt-a2', 'fa', 'fmt', 'fmt', 'function'),
            ('s-fmt-a1', 'fa', 'fmt', 'fmt', 'function'),
            ('s-fmt-z', 'fz', 'fmt', 'fmt', 'function');
         INSERT INTO edges (id, source_id, target_id, kind, resolution) VALUES
            ('e-d', 's-entry', 's-fmt-d', 'call', 'exact'),
            ('e-c', 's-entry', 's-fmt-c', 'call', 'exact'),
            ('e-b', 's-entry', 's-fmt-b', 'call', 'exact'),
            ('e-a2', 's-entry', 's-fmt-a2', 'call', 'exact'),
            ('e-a1', 's-entry', 's-fmt-a1', 'call', 'exact'),
            ('e-z', 's-entry', 's-fmt-z', 'call', 'exact');",
    );
    let flow = trace_flow(&conn, "entry", 3);
    let order: Vec<(&str, &str, &str)> = flow
        .chain
        .iter()
        .map(|n| (n.repo.as_str(), n.file.as_str(), n.id.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            ("r", "src/app.py", "s-entry"),
            ("r", "a.rs", "s-fmt-a1"),
            ("r", "a.rs", "s-fmt-a2"),
            ("r", "b.rs", "s-fmt-b"),
            ("r", "c.rs", "s-fmt-c"),
            ("r", "d.rs", "s-fmt-d"),
            ("z", "z.rs", "s-fmt-z"),
        ]
    );
}

#[test]
fn path_fuzzy_prefers_an_exact_edge_of_equal_length() {
    let conn = wide_store();
    seed(
        &conn,
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind)
           VALUES ('s-x', 'f1', 'x', 'x', 'function');
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution) VALUES
            ('e-amb', 's-m0001', 's-x', 'x', 'call', 'ambiguous'),
            ('e-exact', 's-m0450', 's-x', 'x', 'call', 'exact');",
    );
    let paths =
        find_symbol_paths(&conn, &ids(&["s-caller"]), &ids(&["s-x"]), true, 3).expect("paths");
    assert_eq!(
        hop_labels(&paths),
        vec![vec![
            ("caller".to_string(), "exact".to_string()),
            ("m0450".to_string(), "exact".to_string()),
            ("x".to_string(), "exact".to_string()),
        ]]
    );
}

#[test]
fn path_endpoints_are_capped_and_the_walk_stops_at_the_limit() {
    let conn = wide_store();
    let (capped, truncated) = resolve_pattern_symbols_capped(&conn, "m0").expect("capped");
    assert_eq!((capped.len(), truncated), (PATTERN_CAP, true));
    assert_eq!(
        resolve_pattern_symbols(&conn, "m0")
            .expect("uncapped")
            .len(),
        450
    );

    // `zzz` is one hop away and `aaa` two; the sort orders by target name.
    seed(
        &conn,
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind) VALUES
            ('s-mid', 'f1', 'mid', 'mid', 'function'),
            ('s-zzz', 'f1', 'zzz', 'zzz', 'function'),
            ('s-aaa', 'f1', 'aaa', 'aaa', 'function');
         INSERT INTO edges (id, source_id, target_id, kind, resolution) VALUES
            ('e-mid', 's-caller', 's-mid', 'call', 'exact'),
            ('e-zzz', 's-caller', 's-zzz', 'call', 'exact'),
            ('e-aaa', 's-mid', 's-aaa', 'call', 'exact');",
    );
    let (from, to) = (ids(&["s-caller"]), ids(&["s-zzz", "s-aaa"]));
    let first = find_symbol_paths_limited(&conn, &from, &to, false, 3, 1).expect("one path");
    assert_eq!(
        hop_labels(&first),
        vec![vec![
            ("caller".to_string(), "exact".to_string()),
            ("zzz".to_string(), "exact".to_string()),
        ]]
    );
    let both = find_symbol_paths(&conn, &from, &to, false, 3).expect("every path");
    assert_eq!(
        hop_labels(&both),
        vec![
            vec![
                ("caller".to_string(), "exact".to_string()),
                ("mid".to_string(), "exact".to_string()),
                ("aaa".to_string(), "exact".to_string()),
            ],
            vec![
                ("caller".to_string(), "exact".to_string()),
                ("zzz".to_string(), "exact".to_string()),
            ],
        ]
    );
    let two = find_symbol_paths_limited(&conn, &from, &to, false, 3, 2).expect("two paths");
    assert_eq!(hop_labels(&two), hop_labels(&both));
    assert!(
        find_symbol_paths_limited(&conn, &from, &to, false, 3, 0)
            .expect("no budget")
            .is_empty()
    );
}

#[test]
fn deps_list_every_matching_namespace_and_name_unknown_repos() {
    let conn = store();
    seed(
        &conn,
        "INSERT INTO repos (id, name, path, language) VALUES ('sdk', 'sdk', '.', 'kotlin');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f-app', 'r', 'app.py', 'python');
         INSERT INTO imports (id, file_id, imported_path) VALUES
            ('i1', 'f-app', 'ns.zeta'),
            ('i2', 'f-app', 'ns.alpha'),
            ('i3', 'f-app', 'ns.zeta'),
            ('i4', 'f-app', 'ns.alpha.x'),
            ('i5', 'f-app', 'ghost.ns'),
            ('i6', 'f-app', 'ghost.ns');",
    );
    let namespaces = [
        ("ns.alpha", "sdk"),
        ("ns.zeta", "sdk"),
        ("ghost.ns", "ghost-sdk"),
    ]
    .map(|(ns, owner)| (ns.to_string(), owner.to_string()))
    .to_vec();
    let deps = cross_repo_deps(&conn, "r", &namespaces).expect("deps");
    let rows: Vec<(String, String, i64)> = deps
        .dependencies
        .iter()
        .map(|d| (d.repo.clone(), d.evidence.clone(), d.count))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("sdk".to_string(), "ns.alpha, ns.zeta".to_string(), 4),
            ("ghost-sdk".to_string(), "ghost.ns".to_string(), 2),
        ]
    );
    // `ghost-sdk` owns a namespace but is not a repo: a typo in the namespace table.
    assert_eq!(deps.unknown_repos, ["ghost-sdk"]);
    assert!(deps.dependents.is_empty());
    let unknown = cross_repo_deps(&conn, "no-such-repo", &namespaces).expect("unknown repo");
    assert_eq!(unknown.unknown_repos, ["no-such-repo"]);
    assert!(unknown.dependencies.is_empty() && unknown.dependents.is_empty());
}

#[test]
fn mermaid_ids_never_collide_with_statement_keywords() {
    // Every statement keyword is prefixed; every other id stays as it was.
    let keywords = [
        "end",
        "style",
        "class",
        "classDef",
        "click",
        "subgraph",
        "graph",
        "flowchart",
        "direction",
        "default",
        "linkStyle",
    ];
    let mut nodes: Vec<serde_json::Value> = keywords
        .iter()
        .map(|id| json!({"id": id, "kind": "function"}))
        .collect();
    nodes.push(json!({"id": "endpoint", "kind": "function"}));
    nodes.push(json!({"id": "defaults", "kind": "class"}));
    let graph = json!({
        "nodes": nodes,
        "edges": [
            {"source": "click", "target": "end"},
            {"source": "defaults", "target": "endpoint"},
        ],
        "metadata": {"scope": "symbol"},
    });
    let mut expected = String::from("graph LR\n");
    for keyword in keywords {
        expected.push_str(&format!("    n_{keyword}({keyword})\n"));
    }
    expected.push_str(
        "    endpoint(endpoint)\n    \
         defaults[defaults]\n\n    \
         n_click -->n_end\n    \
         defaults -->endpoint\n",
    );
    assert_eq!(to_mermaid(&graph), expected);

    // The prefixed form never takes an id another node already has.
    let taken = json!({
        "nodes": [
            {"id": "end", "kind": "function"},
            {"id": "n_end", "kind": "function"},
        ],
        "edges": [],
        "metadata": {"scope": "symbol"},
    });
    assert_eq!(
        to_mermaid(&taken),
        "graph LR\n    n_end_1(end)\n    n_end(n_end)\n\n"
    );

    // An endpoint missing from the nodes keeps one id across all of its edges.
    let dangling = json!({
        "nodes": [
            {"id": "a", "kind": "function"},
            {"id": "b", "kind": "function"},
        ],
        "edges": [
            {"source": "a", "target": "end"},
            {"source": "b", "target": "end"},
        ],
        "metadata": {"scope": "symbol"},
    });
    assert_eq!(
        to_mermaid(&dangling),
        "graph LR\n    a(a)\n    b(b)\n\n    a -->n_end\n    b -->n_end\n"
    );

    // A dangling keyword endpoint never reuses an id already taken by an earlier dangling edge.
    let dangling_taken = json!({
        "nodes": [{"id": "a", "kind": "function"}],
        "edges": [
            {"source": "a", "target": "n_end"},
            {"source": "a", "target": "end"},
            {"source": "a", "target": "end"},
        ],
        "metadata": {"scope": "symbol"},
    });
    assert_eq!(
        to_mermaid(&dangling_taken),
        "graph LR\n    a(a)\n\n    a -->n_end\n    a -->n_end_1\n    a -->n_end_1\n"
    );
}

#[test]
fn graph_edge_queries_omit_edge_column_while_nav_reads_it() {
    let minimal = rusqlite::Connection::open_in_memory().expect("in-memory db");
    minimal
        .execute_batch(
            "CREATE TABLE repos (id TEXT PRIMARY KEY, name TEXT, path TEXT);
             CREATE TABLE files (id TEXT PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id TEXT, name TEXT,
                 qualified_name TEXT, kind TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id TEXT PRIMARY KEY, source_id TEXT, target_id TEXT,
                 target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('r', 'r', '.');
             INSERT INTO files VALUES ('f1', 'r', 'a.py');
             INSERT INTO symbols VALUES
                 ('s1', 'f1', 'caller', 'caller', 'function', 1, 5),
                 ('s2', 'f1', 'callee', 'callee', 'function', 6, 9);
             INSERT INTO edges VALUES ('e1', 's1', 's2', 'callee', 'calls', 3, 'exact');",
        )
        .expect("minimal schema");
    let callers = super::get_callers(&minimal, "callee", false, 10, None).expect("callers");
    assert_eq!(callers.len(), 1);
    assert_eq!(callers[0].caller_name, "caller");
    let callees = super::get_callees(&minimal, "caller", false, 10, None).expect("callees");
    assert_eq!(callees.len(), 1);
    assert_eq!(callees[0].callee_name.as_deref(), Some("callee"));
    let impact = super::impact_analysis(&minimal, "callee", 3, false, 10).expect("impact");
    assert_eq!(impact.total, 1);

    let full = store();
    full.execute("UPDATE edges SET \"column\" = 7 WHERE id = 'e1'", [])
        .expect("set edge column");
    let nav_callers =
        crate::tools_nav::get_callers(&full, "invoke", false, 10, None, &["s-invoke-a".into()])
            .expect("nav callers");
    assert_eq!(nav_callers[0].edge_column, Some(7));
    let nav_callees =
        crate::tools_nav::get_callees(&full, "caller", false, 10, None, &["s-caller".into()])
            .expect("nav callees");
    assert!(nav_callees.iter().any(|c| c.edge_column == Some(7)));
}
