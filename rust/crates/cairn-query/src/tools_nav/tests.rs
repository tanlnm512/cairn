//! Nav-tool semantics on a synthetic store: fallback chains, precise/fuzzy
//! resolution, DFS cycles/truncation, test detection, rebuild banner, cross-repo.

use rusqlite::Connection;

use super::{
    CalleeRow, CallerRow, DefRow, Precision, SEED_CAP, callees_data, callers_data, callers_text,
    callers_text_compact, cross_repo_dependents, cross_repo_xref, find_definition, impact_analysis,
    impact_analysis_text, impact_inferred, impact_section, is_test_symbol, rebuild_banner,
    render_callees, render_callers, render_find_definition,
};

const SCHEMA: &str = r#"
CREATE TABLE repos (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL,
    language TEXT, git_remote TEXT, indexed_at TIMESTAMP);
CREATE TABLE files (
    id TEXT PRIMARY KEY, repo_id TEXT NOT NULL REFERENCES repos(id),
    path TEXT NOT NULL, language TEXT NOT NULL, hash TEXT,
    line_count INTEGER, indexed_at TIMESTAMP, UNIQUE(repo_id, path));
CREATE TABLE symbols (
    id TEXT PRIMARY KEY, file_id TEXT NOT NULL REFERENCES files(id),
    name TEXT NOT NULL, qualified_name TEXT, kind TEXT NOT NULL,
    line_start INTEGER, line_end INTEGER, column_start INTEGER,
    column_end INTEGER, docstring TEXT, modifiers TEXT);
CREATE TABLE edges (
    id TEXT PRIMARY KEY, source_id TEXT NOT NULL REFERENCES symbols(id),
    target_id TEXT REFERENCES symbols(id), target_name TEXT,
    kind TEXT NOT NULL, line INTEGER, "column" INTEGER);
ALTER TABLE edges ADD COLUMN resolution TEXT;
CREATE TABLE imports (
    id TEXT PRIMARY KEY, file_id TEXT NOT NULL REFERENCES files(id),
    imported_path TEXT NOT NULL, resolved_symbol_id TEXT REFERENCES symbols(id),
    line INTEGER);
"#;

fn store() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(SCHEMA).expect("schema");
    conn.execute_batch(
        r#"
        INSERT INTO repos VALUES ('cairn', 'cairn', '/ws/cairn', 'python', NULL, NULL);
        INSERT INTO repos VALUES ('consumer', 'consumer', '/ws/consumer', 'kotlin', NULL, NULL);
        INSERT INTO repos VALUES ('other', 'other', '/ws/other', 'python', NULL, NULL);
        INSERT INTO files VALUES
            ('f1', 'cairn', 'src/app.py', 'python', NULL, 10, NULL),
            ('f2', 'cairn', 'src/main_pkg/main.py', 'python', NULL, 10, NULL),
            ('f3', 'cairn', 'tests/test_app.py', 'python', NULL, 10, NULL),
            ('f4', 'consumer', 'src/consumer/MainActivity.kt', 'kotlin', NULL, 10, NULL),
            ('f5', 'other', 'lib.py', 'python', NULL, 10, NULL);
        INSERT INTO symbols VALUES
            ('s_usecase', 'f1', 'UseCase', 'app.UseCase', 'class', 1, 20, NULL, NULL, NULL, NULL),
            ('s_invoke', 'f1', 'invoke', 'app.UseCase.invoke', 'method', 5, 9, NULL, NULL, NULL, NULL),
            ('s_caller', 'f1', 'caller_fn', 'caller_fn', 'function', 10, 15, NULL, NULL, NULL, NULL),
            ('s_helper', 'f1', 'helper', 'helper', 'function', 16, 20, NULL, NULL, NULL, NULL),
            ('s_worker', 'f2', 'worker', 'main_pkg.worker', 'function', 1, 9, NULL, NULL, NULL, NULL),
            ('s_test', 'f3', 'test_helper', 'test_helper', 'function', 1, 5, NULL, NULL, NULL, NULL),
            ('s_view', 'f4', 'onCreate', NULL, 'method', 1, 9, NULL, NULL, NULL, NULL),
            ('s_lib', 'f5', 'lib_fn', NULL, 'function', 1, 5, NULL, NULL, NULL, NULL);
        INSERT INTO edges VALUES
            ('e1', 's_caller', 's_invoke', NULL, 'calls', 10, NULL, 'exact'),
            ('e2', 's_caller', 's_usecase', NULL, 'calls', 11, NULL, 'exact'),
            ('e3', 's_caller', NULL, 'missing_thing', 'calls', 12, NULL, 'unresolved'),
            ('e4', 's_worker', 's_helper', NULL, 'calls', 20, NULL, 'exact'),
            ('e5', 's_caller', 's_helper', NULL, 'calls', 13, NULL, 'exact'),
            ('e6', 's_test', 's_caller', NULL, 'calls', 2, NULL, 'exact'),
            ('e7', 's_helper', 's_worker', NULL, 'calls', 18, NULL, 'exact');
        INSERT INTO imports VALUES
            ('i1', 'f4', 'com.acme.core.util', NULL, 1),
            ('i2', 'f4', 'com.acme.core', NULL, 2),
            ('i3', 'f4', 'com.acme.core_extra', NULL, 3),
            ('i4', 'f5', 'com.acme.core', NULL, 1),
            ('i5', 'f5', 'unrelated.lib', NULL, 2);
        "#,
    )
    .expect("fixture rows");
    conn
}

fn names(rows: &[DefRow]) -> Vec<String> {
    rows.iter().map(|r| r.name.clone()).collect()
}

#[test]
fn find_definition_falls_back_exact_qualified_substring() {
    let conn = store();
    // Exact name wins even with a qualified-name hit available.
    assert_eq!(
        names(&find_definition(&conn, "UseCase", 50).unwrap()),
        vec!["UseCase"]
    );
    // Qualified-name match for a bare name that never appears as `name`.
    assert_eq!(
        names(&find_definition(&conn, "main_pkg.worker", 50).unwrap()),
        vec!["worker"]
    );
    // Substring-LIKE fallback with LIKE metacharacters taken literally.
    assert_eq!(
        names(&find_definition(&conn, "ork_", 50).unwrap()),
        Vec::<String>::new()
    );
    assert_eq!(
        names(&find_definition(&conn, "orker", 50).unwrap()),
        vec!["worker"]
    );
    // Miss renders the keyword-search hint.
    let miss = render_find_definition("zzz", &[], 50, "");
    assert_eq!(
        miss,
        "No definition found for 'zzz'. The name may be misspelled, ambiguous, \
         or the symbol lives outside the indexed workspace. Try \
         search(\"zzz\", mode=keyword) to find near matches."
    );
}

#[test]
fn callers_follow_resolved_class_targets_and_split_precise_fuzzy() {
    let conn = store();
    // Kotlin operator-invoke style: a bare call resolving to the class symbol
    // surfaces as a precise caller edge targeting `kind=class`.
    let precise = callers_data(&conn, "UseCase", false, 200, "").unwrap();
    assert!(!precise.used_fallback);
    let kinds: Vec<(String, String)> = precise
        .rows
        .iter()
        .map(|r: &CallerRow| (r.caller_kind.clone(), r.resolution.clone().unwrap()))
        .collect();
    assert_eq!(kinds, vec![("function".to_string(), "exact".to_string())]);

    // Unresolved name-only edge stays out of precise and enters via fallback;
    // an ambiguous edge (resolver declined) behaves the same way.
    conn.execute(
        "INSERT INTO edges VALUES ('e8', 's_view', NULL, 'missing_thing', \
         'calls', 4, NULL, 'ambiguous')",
        [],
    )
    .expect("ambiguous edge");
    let data = callers_data(&conn, "missing_thing", false, 200, "").unwrap();
    assert!(data.used_fallback);
    let labels: Vec<Option<&str>> = data.rows.iter().map(|r| r.resolution.as_deref()).collect();
    assert_eq!(labels, vec![Some("unresolved"), Some("ambiguous")]);
    assert_eq!(data.rows[0].caller_name, "caller_fn");
    let rendered = render_callers(&data);
    assert_eq!(
        rendered,
        "0 precise callers for 'missing_thing'; 2 fuzzy candidates (name-match \
         only -- verify each against actual code before treating it as a real \
         caller):\n  function caller_fn  src/app.py:12  (cairn)\n  method \
         onCreate  src/consumer/MainActivity.kt:4  (consumer)"
    );
    // Explicit fuzzy skips the fallback flag.
    let explicit = callers_data(&conn, "missing_thing", true, 200, "").unwrap();
    assert!(!explicit.used_fallback);
}

#[test]
fn strict_leaves_out_edges_pinned_by_name_alone() {
    let conn = store();
    conn.execute_batch(
        "ALTER TABLE edges ADD COLUMN resolution_basis TEXT;
         ALTER TABLE edges ADD COLUMN source TEXT;",
    )
    .unwrap();
    assert!(!crate::graph::strict_ready(&conn));
    conn.execute_batch(
        "UPDATE edges SET resolution_basis = 'same_file' WHERE id = 'e4';
         UPDATE edges SET resolution_basis = 'global' WHERE id = 'e5';",
    )
    .unwrap();
    assert!(
        !crate::graph::strict_ready(&conn),
        "a partly backfilled graph"
    );
    conn.execute_batch(
        "UPDATE edges SET resolution_basis = 'import' WHERE resolution = 'exact' AND resolution_basis IS NULL;",
    )
    .unwrap();
    assert!(crate::graph::strict_ready(&conn));

    let callers = |precision: Precision| -> Vec<String> {
        callers_data(&conn, "helper", precision, 200, "")
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.caller_name)
            .collect()
    };
    assert_eq!(callers(Precision::Precise), vec!["caller_fn", "worker"]);
    assert_eq!(callers(Precision::Strict), vec!["worker"]);

    let impacted = |precision: Precision| -> Vec<String> {
        let mut symbols: Vec<String> = impact_analysis(&conn, "helper", 5, precision, 100, None)
            .unwrap()
            .impacted
            .into_iter()
            .map(|e| e.symbol)
            .collect();
        symbols.sort();
        symbols
    };
    assert_eq!(
        impacted(Precision::Precise),
        vec!["caller_fn", "helper", "test_helper", "worker"]
    );
    assert_eq!(impacted(Precision::Strict), vec!["helper", "worker"]);

    let none = callers_data(&conn, "missing_thing", Precision::Strict, 200, "").unwrap();
    assert!(none.rows.is_empty() && !none.used_fallback);
    assert_eq!(
        render_callers(&none),
        "No callers found for 'missing_thing' (strict: name-only matches left out)."
    );
}

#[test]
fn callees_omit_unresolved_precise_and_tag_them_fuzzy() {
    let conn = store();
    let precise = callees_data(&conn, "caller_fn", false, 200, "").unwrap();
    let names: Vec<(String, bool)> = precise
        .rows
        .iter()
        .map(|r: &CalleeRow| (r.name.clone().unwrap(), r.resolved))
        .collect();
    assert_eq!(
        names,
        vec![
            ("invoke".to_string(), true),
            ("UseCase".to_string(), true),
            ("helper".to_string(), true),
        ]
    );
    assert_eq!(
        render_callees(&precise),
        "3 callees of 'caller_fn':\n  invoke  src/app.py:10\n  UseCase  \
         src/app.py:11\n  helper  src/app.py:13"
    );
    let fuzzy = callees_data(&conn, "caller_fn", true, 200, "").unwrap();
    let unresolved = &fuzzy.rows[2];
    assert_eq!(unresolved.name.as_deref(), Some("missing_thing"));
    assert!(!unresolved.resolved);
    assert!(render_callees(&fuzzy).contains("  missing_thing (unresolved)  src/app.py:12"));
}

#[test]
fn impact_walks_depths_marks_cycles_and_truncates() {
    let conn = store();
    let result = impact_analysis(&conn, "helper", 5, false, 500, None).unwrap();
    let rows: Vec<(String, i64)> = result
        .impacted
        .iter()
        .map(|r| (r.symbol.clone(), r.depth))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("caller_fn".to_string(), 0),
            ("test_helper".to_string(), 1),
            ("worker".to_string(), 0),
            // The seed re-enters through the worker back-edge.
            ("helper".to_string(), 1),
        ]
    );
    assert_eq!(result.total, 4);
    assert!(!result.truncated);
    assert_eq!(result.cycles, vec![("helper".to_string(), 2)]);

    // Limit cap stops discovery mid-walk and flips the truncation flag.
    let capped = impact_analysis(&conn, "helper", 5, false, 2, None).unwrap();
    assert_eq!(capped.total, 2);
    assert!(capped.truncated);

    // Depth grouping reads the final (possibly back-edge-relaxed) depths.
    let data = super::impact_data(&result, Vec::new(), "helper", false);
    assert_eq!(data.by_depth, vec![(0, 2), (1, 2)]);
    assert_eq!(data.cycles, vec!["helper"]);
}

#[test]
fn impact_renders_tests_cycles_and_zero_caller_note() {
    let conn = store();
    let result = impact_analysis(&conn, "helper", 5, false, 500, None).unwrap();
    let data = super::impact_data(&result, Vec::new(), "helper", false);
    let text = super::render_impact(&data, 500);
    assert!(text.contains("Affected tests (1 — run these to verify the change):"));
    assert!(text.contains("  test_helper  tests/test_app.py  (cairn, path)"));
    assert!(text.contains("Cycles: ['helper']"));
    assert!(text.contains("  Depth 0: 2 callers"));
    assert!(text.contains("  Depth 1: 2 callers"));

    // No callers, no tests: the fuzzy-retry note, then the cross-repo line.
    let empty = impact_analysis(&conn, "zzz", 3, false, 500, None).unwrap();
    let empty_data = super::impact_data(
        &empty,
        vec![super::Dependent {
            repo: "be-sdk".to_string(),
            count: 3,
        }],
        "zzz",
        false,
    );
    let text = super::render_impact(&empty_data, 500);
    assert!(
        text.contains(
            "(0 precise within-repo callers — retry fuzzy=True before concluding unused.)"
        )
    );
    assert!(text.contains("Cross-repo: 1 repo(s) depend — be-sdk (x3)"));
}

#[test]
fn test_symbol_detection_uses_path_basename_and_name_signals() {
    assert_eq!(
        is_test_symbol("tests/test_app.py", "helper", ""),
        Some("path")
    );
    assert_eq!(is_test_symbol("src/main.py", "FooTest", ""), Some("name"));
    assert_eq!(is_test_symbol("src/app.py", "helper", ""), None);
    // Filename-only signals do not survive a production src/main root.
    assert_eq!(is_test_symbol("app/src/main/FooTest.kt", "", ""), None);
    assert_eq!(
        is_test_symbol("app/src/test/FooTest.kt", "", ""),
        Some("path")
    );
    // A test_ basename is a strong signal even under src/main.
    assert_eq!(
        is_test_symbol("app/src/main/test_util.py", "", ""),
        Some("path")
    );
    // Qualified-name final segment carries the name signal.
    assert_eq!(
        is_test_symbol("pkg/mod.py", "runner", "pkg.mod.LoginSpec"),
        Some("name")
    );
}

#[test]
fn rebuild_banner_names_repositories_an_interrupted_build_left_marked() {
    let conn = store();
    assert_eq!(rebuild_banner(&conn), "");
    conn.execute_batch(
        "CREATE TABLE repo_build_state (
            repo_id TEXT PRIMARY KEY,
            state TEXT NOT NULL,
            started_at TIMESTAMP NOT NULL
        );
        INSERT INTO repo_build_state VALUES ('cairn', 'building', '2026-01-01T00:00:00Z');",
    )
    .expect("build state");
    assert_eq!(
        rebuild_banner(&conn),
        "⚠ Rebuild in progress for repo(s) cairn — results may be partial until the build completes. "
    );
    conn.execute_batch("UPDATE repo_build_state SET state = 'done'")
        .expect("clear marker");
    assert_eq!(rebuild_banner(&conn), "");
}

#[test]
fn cross_repo_dependents_match_namespace_dot_boundaries() {
    let conn = store();
    let ns = [("com.acme.core", "cairn")];
    let deps = cross_repo_dependents(&conn, "cairn", &ns).unwrap();
    // core_extra sits outside the dot boundary; counts sort desc.
    assert_eq!(
        deps,
        vec![
            super::Dependent {
                repo: "consumer".to_string(),
                count: 2,
            },
            super::Dependent {
                repo: "other".to_string(),
                count: 1,
            },
        ]
    );
    // A repo owning no namespace has no dependents.
    assert!(
        cross_repo_dependents(&conn, "other", &ns)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cross_repo_xref_sorts_merged_dependents_by_count() {
    let conn = store();
    // `shared` is defined by two repos; the first definer's consumers are the smaller ones.
    conn.execute_batch(
        "INSERT INTO repos VALUES ('a-sdk', 'a-sdk', '/ws/a-sdk', 'kotlin', NULL, NULL);
        INSERT INTO files VALUES ('fa', 'a-sdk', 'A.kt', 'kotlin', NULL, 10, NULL);
        INSERT INTO symbols VALUES
            ('s_shared_a', 'fa', 'shared', 'shared', 'class', 1, 2, NULL, NULL, NULL, NULL),
            ('s_shared_b', 'f5', 'shared', 'shared', 'class', 1, 2, NULL, NULL, NULL, NULL);
        INSERT INTO imports VALUES
            ('i6', 'f1', 'ns.a', NULL, 4),
            ('i7', 'f1', 'ns.a', NULL, 5),
            ('i8', 'f4', 'ns.b', NULL, 6),
            ('i9', 'f4', 'ns.b', NULL, 7),
            ('i10', 'f4', 'ns.b', NULL, 8);",
    )
    .expect("xref rows");
    let merged = cross_repo_xref(&conn, "shared", &[("ns.a", "a-sdk"), ("ns.b", "other")]).unwrap();
    let counts: Vec<(String, i64)> = merged.into_iter().map(|d| (d.repo, d.count)).collect();
    assert_eq!(
        counts,
        vec![("consumer".to_string(), 3), ("cairn".to_string(), 2)]
    );
}

#[test]
fn neighbors_flag_a_capped_definition_lookup() {
    let conn = store();
    // One caller among more definitions than the lookup reads; the row limit never fills.
    conn.execute_batch(&format!(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {})
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           SELECT 's_dup' || i, 'f1', 'dup', 'dup', 'function', i, i FROM seq;
         WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {})
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           SELECT 's_quiet' || i, 'f1', 'quiet', 'quiet', 'function', i, i FROM seq;
         INSERT INTO edges VALUES
            ('e_dup', 's_caller', 's_dup1', NULL, 'calls', 14, NULL, 'exact');",
        SEED_CAP + 1,
        SEED_CAP + 1
    ))
    .expect("duplicate definitions");
    let callers = callers_data(&conn, "dup", false, 200, "").unwrap();
    assert_eq!(callers.rows.len(), 1);
    assert!(callers.hit_limit);
    let note = "  ... hit the limit cap; pass a higher limit for more.";
    assert!(render_callers(&callers).ends_with(note));
    // No rows at all still carries the note.
    assert_eq!(
        render_callers(&callers_data(&conn, "quiet", false, 200, "").unwrap()),
        format!("No callers found for 'quiet' (checked precise and fuzzy).\n{note}")
    );
    assert_eq!(
        render_callees(&callees_data(&conn, "dup", false, 200, "").unwrap()),
        format!("No callees found for 'dup' (checked precise and fuzzy).\n{note}")
    );

    // Exactly the cap's worth of definitions is complete, so nothing is flagged.
    conn.execute_batch(&format!(
        "DELETE FROM symbols WHERE id IN ('s_dup{n}', 's_quiet{n}')",
        n = SEED_CAP + 1
    ))
    .expect("drop one definition of each");
    let complete = callers_data(&conn, "dup", false, 200, "").unwrap();
    assert_eq!(complete.rows.len(), 1);
    assert!(!complete.hit_limit);
    assert!(
        !callers_data(&conn, "helper", false, 200, "")
            .unwrap()
            .hit_limit
    );
}

#[test]
fn impact_reports_substring_seeds_and_keeps_named_seeds_exact() {
    let conn = store();
    conn.execute_batch(
        "INSERT INTO symbols VALUES
            ('s_handle', 'f1', 'handle', 'handle', 'class', 30, 40, NULL, NULL, NULL, NULL),
            ('s_handler', 'f1', 'handler', 'handler', 'function', 50, 60, NULL, NULL, NULL, NULL),
            ('s_u1', 'f2', 'u1', 'u1', 'function', 30, 40, NULL, NULL, NULL, NULL),
            ('s_u2', 'f2', 'u2', 'u2', 'function', 50, 60, NULL, NULL, NULL, NULL);
        INSERT INTO edges VALUES
            ('e9', 's_u1', 's_handle', NULL, 'calls', 31, NULL, 'exact'),
            ('e10', 's_u2', 's_handler', NULL, 'calls', 51, NULL, 'exact');",
    )
    .expect("seed rows");
    // A named symbol never expands: its own callers only, no seed note.
    let exact = impact_analysis(&conn, "handle", 3, false, 500, None).unwrap();
    assert_eq!(exact.total, 1);
    assert!(exact.substring_seeds.is_empty());
    assert!(!exact.truncated);
    // A name no definition carries exactly falls back to substring seeds and says so.
    let expanded = impact_analysis(&conn, "handl", 3, false, 500, None).unwrap();
    assert_eq!(expanded.total, 2);
    assert_eq!(expanded.substring_seeds, vec!["handle", "handler"]);
    let mut data = super::impact_data(&expanded, Vec::new(), "handl", false);
    assert!(super::render_impact(&data, 500).starts_with(
        "Impact of 'handl': 2 total impacted symbols.\n  \
             (no exact or qualified definition named 'handl'; seeded from 2 substring \
             matches: handle, handler)\n"
    ));
    // A capped traversal names both remedies.
    data.substring_seeds.clear();
    data.truncated = true;
    assert!(
        super::render_impact(&data, 500).contains("pass a limit above 500 or narrow the query")
    );
}

#[test]
fn renderers_keep_the_line_formats() {
    let conn = store();
    let rows = find_definition(&conn, "UseCase", 50).unwrap();
    assert_eq!(
        render_find_definition("UseCase", &rows, 50, ""),
        "src/app.py:1  class app.UseCase  (cairn)"
    );
    // Limit cap line appears only when rows fill the limit.
    assert!(
        render_find_definition("UseCase", &rows, 1, "")
            .ends_with("  ... hit the limit cap; pass a higher limit for more.")
    );
    let callers = callers_data(&conn, "UseCase", false, 200, "").unwrap();
    assert_eq!(
        render_callers(&callers),
        "1 callers of 'UseCase':\n  function caller_fn  src/app.py:11  (cairn)"
    );
    // NULL lines render as None.
    let mut null_line = callers;
    null_line.rows[0].edge_line = None;
    assert!(render_callers(&null_line).contains("src/app.py:None"));
}

#[test]
fn trace_flow_rewalks_a_node_from_its_shortest_route() {
    let conn = Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(SCHEMA).expect("schema");
    conn.execute_batch(
        r#"
        INSERT INTO repos VALUES ('r', 'r', '/ws/r', 'python', NULL, NULL);
        INSERT INTO files VALUES ('f', 'r', 'main.py', 'python', NULL, 10, NULL);
        INSERT INTO symbols VALUES
            ('entry', 'f', 'entry', 'm.entry', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('left', 'f', 'left', 'm.left', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('mid', 'f', 'mid', 'm.mid', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('deep', 'f', 'deep', 'm.deep', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('tail', 'f', 'tail', 'm.tail', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('end', 'f', 'end', 'm.end', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('last', 'f', 'last', 'm.last', 'function', 1, 10, NULL, NULL, NULL, NULL),
            ('other', 'f', 'other', 'm.other', 'function', 1, 10, NULL, NULL, NULL, NULL);
        INSERT INTO edges VALUES
            ('e0', 'entry', 'left', 'left', 'call', 5, 0, 'exact'),
            ('e1', 'entry', 'mid', 'mid', 'call', 6, 0, 'exact'),
            ('e2', 'left', 'mid', 'mid', 'call', 5, 0, 'exact'),
            ('e3', 'mid', 'deep', 'deep', 'call', 5, 0, 'exact'),
            ('e4', 'mid', 'other', 'other', 'call', 6, 0, 'exact'),
            ('e5', 'deep', 'tail', 'tail', 'call', 5, 0, 'exact'),
            ('e6', 'deep', 'mid', 'mid', 'call', 6, 0, 'exact'),
            ('e7', 'tail', 'end', 'end', 'call', 5, 0, 'exact'),
            ('e8', 'end', 'last', 'last', 'call', 5, 0, 'exact');
        "#,
    )
    .expect("fixture rows");
    let flow = crate::graph::trace_flow(&conn, "entry", 5);
    let nodes: Vec<(String, i64, String)> = ["mid", "deep", "tail", "end", "last", "other"]
        .iter()
        .filter_map(|name| flow.chain.iter().find(|n| n.symbol == *name))
        .map(|n| {
            (
                n.symbol.clone(),
                n.depth,
                n.parent.clone().unwrap_or_default(),
            )
        })
        .collect();
    let expected = [
        ("mid", 1, "entry"),
        ("deep", 2, "mid"),
        ("tail", 3, "deep"),
        ("end", 4, "tail"),
        ("last", 5, "end"),
        ("other", 2, "mid"),
    ]
    .map(|(s, d, p)| (s.to_string(), d, p.to_string()));
    assert_eq!(nodes, expected);
    assert_eq!(flow.cycles, vec![("mid".to_string(), 3)]);
    let branch_owners: Vec<&str> = flow.branches.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(branch_owners, vec!["deep", "mid", "entry"]);
}

/// The store plus an empty fresh closure table the fast path serves.
fn closure_store() -> Connection {
    let conn = store();
    conn.execute_batch(
        "CREATE TABLE closure_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO closure_state VALUES ('stale', '0'), ('depth', '4');
         CREATE TABLE transitive_edges (
             source_id TEXT NOT NULL,
             target_name TEXT NOT NULL,
             target_id TEXT,
             distance INTEGER NOT NULL,
             PRIMARY KEY (source_id, target_id, distance)
         );",
    )
    .expect("closure fixture");
    conn
}

#[test]
fn closure_path_dedups_a_caller_shared_by_two_seeds() {
    let conn = closure_store();
    conn.execute_batch(
        "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) VALUES
             ('s_caller', 'over', 's_over_a', 1),
             ('s_caller', 'over', 's_over_b', 1);
         INSERT INTO symbols VALUES
             ('s_over_a', 'f1', 'over', 'over', 'function', 30, 31, NULL, NULL, NULL, NULL),
             ('s_over_b', 'f1', 'over', 'over', 'function', 32, 33, NULL, NULL, NULL, NULL);",
    )
    .expect("closure rows");
    // Two definitions named `over`; `caller_fn` is a direct caller of both.
    conn.execute_batch(
        "INSERT INTO edges VALUES
            ('e_over_a', 's_caller', 's_over_a', NULL, 'calls', 14, NULL, 'exact'),
            ('e_over_b', 's_caller', 's_over_b', NULL, 'calls', 15, NULL, 'exact');",
    )
    .expect("caller edges");
    let result = impact_analysis(&conn, "over", 2, false, 500, None).unwrap();
    let listed: Vec<&str> = result.impacted.iter().map(|e| e.symbol.as_str()).collect();
    assert_eq!(
        listed.iter().filter(|s| **s == "caller_fn").count(),
        1,
        "a caller of both seeds must be listed once: {listed:?}"
    );
    assert_eq!(
        result.total,
        result.impacted.len(),
        "total must count distinct impacted symbols"
    );
}

#[test]
fn closure_path_flags_a_merged_result_the_limit_cuts() {
    let conn = closure_store();
    conn.execute_batch(
        "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) VALUES
             ('s_caller', 'split', 's_split_a', 1),
             ('s_test',   'split', 's_split_a', 1),
             ('s_worker', 'split', 's_split_b', 1),
             ('s_view',   'split', 's_split_b', 1);
         INSERT INTO symbols VALUES
             ('s_split_a', 'f1', 'split', 'split', 'function', 30, 31, NULL, NULL, NULL, NULL),
             ('s_split_b', 'f5', 'split', 'split', 'function', 30, 31, NULL, NULL, NULL, NULL);",
    )
    .expect("closure rows");
    // Two definitions named `split` with two callers each; every seed stays under the
    // limit while their merged result does not.
    let merged = impact_analysis(&conn, "split", 2, false, 3, None).unwrap();
    assert_eq!(merged.total, 3);
    assert!(
        merged.truncated,
        "a merged list cut by the limit must be flagged: {:?}",
        merged
            .impacted
            .iter()
            .map(|e| e.symbol.as_str())
            .collect::<Vec<_>>()
    );
    let complete = impact_analysis(&conn, "split", 2, false, 4, None).unwrap();
    assert_eq!(complete.total, 4);
    assert!(!complete.truncated);
}

/// A service calls an order repository through its interface; `syncOrders` also calls the SQL
/// implementation directly, and two pairs of functions share a name.
fn shop_store() -> Connection {
    let conn = cairn_store::schema::open_initialized(std::path::Path::new(":memory:"))
        .expect("open store");
    cairn_store::schema::create_type_links(&conn).expect("type links");
    conn.execute_batch(
        "INSERT INTO repos (id, name, path) VALUES ('shop', 'shop', '.');
         INSERT INTO files (id, repo_id, path, language) VALUES
             ('service', 'shop', 'src/service.ts', 'typescript'),
             ('orders', 'shop', 'src/orders.controller.ts', 'typescript'),
             ('legacy', 'shop', 'src/legacy.ts', 'typescript'),
             ('repo', 'shop', 'src/repo.ts', 'typescript'),
             ('spec', 'shop', 'src/service.spec.ts', 'typescript');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
             ('createOrder', 'service', 'createOrder', 'service.OrderService.createOrder', 'method', 3),
             ('syncOrders', 'service', 'syncOrders', 'service.OrderService.syncOrders', 'method', 8),
             ('create', 'orders', 'create', 'orders.OrdersController.create', 'method', 6),
             ('createOrder2', 'legacy', 'createOrder', 'legacy.createOrder', 'function', 1),
             ('unrelated', 'legacy', 'unrelated', 'legacy.unrelated', 'function', 5),
             ('syncOrders2', 'legacy', 'syncOrders', 'legacy.syncOrders', 'function', 10),
             ('nightly', 'legacy', 'nightly', 'legacy.nightly', 'function', 15),
             ('checksCreate', 'spec', 'checksCreate', 'spec.checksCreate', 'function', 9),
             ('OrderRepo', 'repo', 'OrderRepo', 'repo.OrderRepo', 'interface', 1),
             ('Sql', 'repo', 'SqlOrderRepo', 'repo.SqlOrderRepo', 'class', 2),
             ('Sql.save', 'repo', 'save', 'repo.SqlOrderRepo.save', 'method', 3),
             ('Memory', 'repo', 'MemoryOrderRepo', 'repo.MemoryOrderRepo', 'class', 5),
             ('Memory.save', 'repo', 'save', 'repo.MemoryOrderRepo.save', 'method', 6),
             ('writeRow', 'repo', 'writeRow', 'repo.writeRow', 'function', 9),
             ('Fake', 'spec', 'FakeOrderRepo', 'spec.FakeOrderRepo', 'class', 1),
             ('Fake.save', 'spec', 'save', 'spec.FakeOrderRepo.save', 'method', 2);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, line, resolution) VALUES
             ('c1', 'Sql', 'Sql.save', NULL, 'contains', 3, 'exact'),
             ('c2', 'Memory', 'Memory.save', NULL, 'contains', 6, 'exact'),
             ('c3', 'Fake', 'Fake.save', NULL, 'contains', 2, 'exact'),
             ('e1', 'create', 'createOrder', NULL, 'calls', 7, 'exact'),
             ('e2', 'checksCreate', 'createOrder', NULL, 'calls', 11, 'exact'),
             ('e3', 'unrelated', 'createOrder2', NULL, 'calls', 6, 'exact'),
             ('e4', 'syncOrders', 'Sql.save', NULL, 'calls', 9, 'exact'),
             ('e5', 'nightly', 'syncOrders2', NULL, 'calls', 16, 'exact'),
             ('e6', 'nightly', 'createOrder', NULL, 'calls', 17, 'exact'),
             ('e7', 'Sql.save', 'writeRow', NULL, 'calls', 3, 'exact'),
             ('e8', 'createOrder', NULL, 'save', 'calls', 4, 'unresolved');
         INSERT INTO inferred_links VALUES
             ('createOrder', 4, 10, 'save', 'Sql.save', 'OrderRepo', 'Sql'),
             ('createOrder', 4, 10, 'save', 'Memory.save', 'OrderRepo', 'Memory'),
             ('syncOrders', 10, 10, 'save', 'Sql.save', 'OrderRepo', 'Sql');",
    )
    .expect("shop rows");
    conn
}

fn impact_text(conn: &Connection, name: &str, depth: i64, limit: i64) -> String {
    impact_analysis_text(conn, name, depth, false, limit, "", &[]).expect("impact text")
}

/// The section as the CLI asks for it: on top of an answer of the same precision.
fn section(
    conn: &Connection,
    name: &str,
    depth: i64,
    precision: Precision,
    include_tests: bool,
) -> String {
    let result = impact_analysis(conn, name, depth, precision, 500, None).expect("impact");
    let inferred = impact_inferred(conn, name, depth, precision, 500, &result, include_tests)
        .expect("inferred impact");
    impact_section(&inferred)
}

#[test]
fn impact_lists_what_only_an_inferred_link_reaches_by_identity() {
    let conn = shop_store();
    // `syncOrders` and, through its namesake, `nightly` stand in the precise part; the caller of
    // the other `createOrder` is absent.
    assert_eq!(
        impact_text(&conn, "repo.SqlOrderRepo.save", 3, 500),
        "Impact of 'repo.SqlOrderRepo.save': 2 total impacted symbols.\n\
         \x20 Depth 0: 1 callers\n\
         \x20 Depth 1: 1 callers\n\
         \n\
         Inferred (3), reached through an interface or abstract class:\n\
         \x20 depth 0  createOrder  src/service.ts:4  (shop)\n\
         \x20     via OrderRepo, implemented by SqlOrderRepo\n\
         \x20 depth 1  create  src/orders.controller.ts:7  (shop)\n\
         \x20     calls createOrder\n\
         \x20 depth 1  checksCreate  src/service.spec.ts:11  (shop)\n\
         \x20     calls createOrder"
    );
}

#[test]
fn inferred_impact_counts_precise_hops_toward_the_depth_and_hides_tests() {
    let conn = shop_store();
    // `SqlOrderRepo.save` calls `writeRow`, so the inferred caller is one level deeper here.
    let service_only = "Inferred (1), reached through an interface or abstract class:\n\
         \x20 depth 1  createOrder  src/service.ts:4  (shop)\n\
         \x20     via OrderRepo, implemented by SqlOrderRepo";
    assert_eq!(
        section(&conn, "writeRow", 1, Precision::Precise, false),
        service_only
    );
    let with_controller = "Inferred (2), reached through an interface or abstract class:\n\
         \x20 Tests excluded: 1 (--include-tests lists them)\n\
         \x20 depth 1  createOrder  src/service.ts:4  (shop)\n\
         \x20     via OrderRepo, implemented by SqlOrderRepo\n\
         \x20 depth 2  create  src/orders.controller.ts:7  (shop)\n\
         \x20     calls createOrder";
    assert_eq!(
        section(&conn, "writeRow", 2, Precision::Precise, false),
        with_controller
    );
}

#[test]
fn strict_impact_moves_name_only_callers_an_inferred_link_reaches_to_the_section() {
    let conn = shop_store();
    let save = "repo.SqlOrderRepo.save";
    let precise = section(&conn, save, 3, Precision::Precise, true);
    // Every link is trusted here, so the strict part still lists `syncOrders` and `nightly`.
    assert_eq!(section(&conn, save, 3, Precision::Strict, true), precise);

    conn.execute_batch("UPDATE edges SET resolution_basis = 'same_repo' WHERE id = 'e4'")
        .expect("name-only edge");
    assert_eq!(
        impact_analysis_text(&conn, save, 3, Precision::Strict, 500, "", &[]).expect("strict"),
        "Impact of 'repo.SqlOrderRepo.save': 0 total impacted symbols.\n\
         (0 precise within-repo callers.)\n\
         \n\
         Inferred (5), reached through an interface or abstract class:\n\
         \x20 depth 0  createOrder  src/service.ts:4  (shop)\n\
         \x20     via OrderRepo, implemented by SqlOrderRepo\n\
         \x20 depth 0  syncOrders  src/service.ts:10  (shop)\n\
         \x20     via OrderRepo, implemented by SqlOrderRepo\n\
         \x20 depth 1  nightly  src/legacy.ts:17  (shop)\n\
         \x20     calls createOrder\n\
         \x20 depth 1  create  src/orders.controller.ts:7  (shop)\n\
         \x20     calls createOrder\n\
         \x20 depth 1  checksCreate  src/service.spec.ts:11  (shop)\n\
         \x20     calls createOrder"
    );
    assert_eq!(section(&conn, save, 3, Precision::Precise, true), precise);
}

#[test]
fn fuzzy_impact_leaves_the_inferred_section_unchanged() {
    let conn = shop_store();
    for name in ["repo.SqlOrderRepo.save", "save"] {
        let precise = section(&conn, name, 3, Precision::Precise, true);
        assert!(precise.starts_with("Inferred (3), "), "{precise}");
        assert_eq!(section(&conn, name, 3, Precision::Fuzzy, true), precise);
    }
}

#[test]
fn inferred_impact_puts_test_implementations_last_and_leaves_out_the_seed() {
    let conn = shop_store();
    conn.execute_batch(
        "INSERT INTO symbols (id, file_id, name, kind, line_start)
             VALUES ('seedDb', 'legacy', 'seedDb', 'function', 20);
         INSERT INTO inferred_links VALUES
             ('seedDb', 21, 4, 'save', 'Fake.save', 'OrderRepo', 'Fake');
         INSERT INTO edges (id, source_id, target_id, kind, line, resolution)
             VALUES ('e9', 'Memory.save', 'createOrder', 'calls', 6, 'exact');",
    )
    .expect("test implementation and recursion");
    let all = section(&conn, "save", 3, Precision::Precise, true);
    assert!(
        all.ends_with(
            "\n  depth 0  seedDb  src/legacy.ts:21  (shop)  [test]\n\
             \x20     via OrderRepo, implemented by FakeOrderRepo"
        ),
        "{all}"
    );
    let recursive = section(
        &conn,
        "repo.MemoryOrderRepo.save",
        3,
        Precision::Precise,
        true,
    );
    assert!(recursive.contains("  depth 1  create  "), "{recursive}");
    assert!(!recursive.contains("  save  "), "{recursive}");
}

#[test]
fn inferred_impact_past_the_cap_is_shown_as_a_minimum() {
    let conn = shop_store();
    conn.execute_batch(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 30)
         INSERT INTO symbols (id, file_id, name, kind, line_start)
             SELECT 'many' || i, 'legacy', 'many' || i, 'function', 100 + i FROM seq;
         INSERT INTO inferred_links
             SELECT id, line_start, 4, 'write', 'writeRow', 'OrderRepo', 'Sql'
             FROM symbols WHERE id LIKE 'many%';",
    )
    .expect("many callers");
    let capped = impact_text(&conn, "writeRow", 1, 25);
    assert!(
        capped.contains("\n\nInferred (at least 25), reached through"),
        "{capped}"
    );
    assert_eq!(capped.matches("\n  depth ").count(), 20);
    assert!(capped.ends_with("\n  ... and at least 5 more"), "{capped}");

    // Thirty direct callers and `createOrder` fill this limit exactly.
    let complete = impact_text(&conn, "writeRow", 1, 31);
    assert!(complete.contains("\n\nInferred (31), "), "{complete}");
    assert!(
        complete.ends_with("\n  ... and 11 more (31 in total)"),
        "{complete}"
    );
}

#[test]
fn a_precise_walk_past_the_cap_gives_a_minimum_without_precisely_reached_symbols() {
    let conn = shop_store();
    // `zlast` calls `writeRow` past the cap; `zouter` and `zwide` lead to it.
    conn.execute_batch(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 30)
         INSERT INTO symbols (id, file_id, name, kind, line_start)
             SELECT 'many' || i, 'legacy', 'many' || i, 'function', 100 + i FROM seq;
         INSERT INTO symbols (id, file_id, name, kind, line_start) VALUES
             ('zlast', 'legacy', 'zlast', 'function', 900),
             ('zouter', 'legacy', 'zouter', 'function', 910),
             ('zwide', 'legacy', 'zwide', 'function', 920),
             ('zmiddle', 'legacy', 'zmiddle', 'function', 930);
         INSERT INTO edges (id, source_id, target_id, kind, line, resolution)
             SELECT 'm-' || id, id, 'writeRow', 'calls', line_start, 'exact'
             FROM symbols WHERE id LIKE 'many%' OR id = 'zlast';
         INSERT INTO edges (id, source_id, target_id, kind, line, resolution) VALUES
             ('z1', 'zouter', 'zlast', 'calls', 911, 'exact'),
             ('z2', 'zwide', 'zmiddle', 'calls', 921, 'exact'),
             ('z3', 'zmiddle', 'zlast', 'calls', 931, 'exact');
         INSERT INTO inferred_links
             SELECT id, line_start + 1, 4, 'write', 'writeRow', 'OrderRepo', 'Sql'
             FROM symbols WHERE id IN ('zlast', 'zouter', 'zwide');",
    )
    .expect("a hub");
    let inferred = |limit| {
        let text = impact_text(&conn, "writeRow", 3, limit);
        let start = text.find("Inferred (").expect("section");
        text[start..].to_string()
    };
    let rows = |nightly| {
        format!(
            "reached through an interface or abstract class:\n\
             \x20 depth 1  createOrder  src/service.ts:4  (shop)\n\
             \x20     via OrderRepo, implemented by SqlOrderRepo\n\
             {nightly}\
             \x20 depth 2  create  src/orders.controller.ts:7  (shop)\n\
             \x20     calls createOrder\n\
             \x20 depth 2  checksCreate  src/service.spec.ts:11  (shop)\n\
             \x20     calls createOrder"
        )
    };
    // The precise part has room for the namesake's caller `nightly` only below the limit.
    let nightly = "\x20 depth 2  nightly  src/legacy.ts:17  (shop)\n\x20     calls createOrder\n";
    assert_eq!(
        inferred(25),
        format!("Inferred (at least 4), {}", rows(nightly))
    );
    assert_eq!(inferred(1000), format!("Inferred (3), {}", rows("")));

    // More callees than the check follows.
    conn.execute_batch(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 20001)
         INSERT INTO symbols (id, file_id, name, kind)
             SELECT 'wide' || i, 'legacy', 'wide' || i, 'function' FROM seq;
         INSERT INTO edges (id, source_id, target_id, kind, line, resolution)
             SELECT 'w-' || id, 'zwide', id, 'calls', 922, 'exact'
             FROM symbols WHERE id LIKE 'wide%';",
    )
    .expect("wide callees");
    let unchecked = inferred(25);
    assert!(unchecked.contains("  createOrder  "), "{unchecked}");
    assert!(!unchecked.contains("  zwide  "), "{unchecked}");
}

#[test]
fn only_inferred_rows_replace_the_fuzzy_guesses() {
    let conn = shop_store();
    let impact = impact_text(&conn, "repo.MemoryOrderRepo.save", 1, 500);
    assert!(
        impact.starts_with(
            "Impact of 'repo.MemoryOrderRepo.save': 0 total impacted symbols.\n\
             (0 precise within-repo callers.)\n\n\
             Inferred (4), reached through an interface or abstract class:\n\
             \x20 depth 0  createOrder  src/service.ts:4  (shop)\n\
             \x20     via OrderRepo, implemented by MemoryOrderRepo\n"
        ),
        "{impact}"
    );

    conn.execute_batch(
        "INSERT INTO symbols (id, file_id, name, kind, line_start)
             VALUES ('archive', 'repo', 'archive', 'property', 12);
         INSERT INTO edges (id, source_id, target_name, kind, line, resolution)
             VALUES ('e9', 'createOrder', 'archive', 'calls', 5, 'unresolved');
         INSERT INTO inferred_links VALUES
             ('createOrder', 5, 10, 'archive', 'archive', 'OrderRepo', 'Sql');",
    )
    .expect("a target without a container");
    let inferred = "Inferred (1), calls through an interface or abstract class:\n\
         \x20 src/service.ts:5  method createOrder  (shop)  -> archive\n\
         \x20     via OrderRepo, implemented by SqlOrderRepo";
    let only_inferred = format!("No precise callers for 'archive'.\n\n{inferred}");
    let with_fuzzy = format!(
        "1 callers of 'archive':\n  method createOrder  src/service.ts:5  (shop)\n\n{inferred}"
    );
    let callers = |precision| callers_text(&conn, "archive", precision, 200, "").expect("callers");
    assert_eq!(callers(Precision::Precise), only_inferred);
    assert_eq!(callers(Precision::Strict), only_inferred);
    assert_eq!(callers(Precision::Fuzzy), with_fuzzy);
    assert_eq!(
        callers_text_compact(&conn, "archive", false, 200, "").expect("compact"),
        only_inferred
    );
    assert_eq!(
        callers_text_compact(&conn, "repo.MemoryOrderRepo.save", false, 200, "").expect("compact"),
        "1 callers of 'repo.MemoryOrderRepo.save':\n\
         [shop] src/repo.ts:\n\
         \x20 class MemoryOrderRepo :6\n\n\
         Inferred (1), calls through an interface or abstract class:\n\
         \x20 src/service.ts:4  method createOrder  (shop)  -> MemoryOrderRepo.save\n\
         \x20     via OrderRepo, implemented by MemoryOrderRepo"
    );
}
