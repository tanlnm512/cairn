// F2
//! Caller-hop, seed-lookup and callee caps on synthetic stores wider than every cap.

use cairn_query::graph::{CALLEES_LIMIT, CALLERS_LIMIT};
use cairn_query::tools_nav::{self, SEED_CAP};
use rusqlite::Connection;

fn store() -> Connection {
    let conn =
        cairn_store::schema::open_initialized(std::path::Path::new(":memory:")).expect("store");
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'src/app.py', 'python');",
    )
    .expect("store rows");
    conn
}

fn symbols(conn: &Connection, names: &[&str]) {
    for name in names {
        conn.execute_batch(&format!(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind)
               VALUES ('s-{name}', 'f1', '{name}', '{name}', 'function');"
        ))
        .expect("symbol row");
    }
}

/// `count` symbols named `{prefix}{index}`, each at a `{kind}` edge of `s-{anchor}`
/// (pointing at the anchor when `inbound`, away from it otherwise) on line
/// `first_line + index`.
fn fan(
    conn: &Connection,
    prefix: &str,
    count: usize,
    anchor: &str,
    kind: &str,
    first_line: usize,
    inbound: bool,
) {
    let (source, target, target_name) = if inbound {
        (
            format!("'s-{prefix}' || printf('%04d', i)"),
            "'s-".to_string() + anchor + "'",
            format!("'{anchor}'"),
        )
    } else {
        (
            "'s-".to_string() + anchor + "'",
            format!("'s-{prefix}' || printf('%04d', i)"),
            format!("'{prefix}' || printf('%04d', i)"),
        )
    };
    conn.execute_batch(&format!(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {count})
         INSERT INTO symbols (id, file_id, name, qualified_name, kind)
           SELECT 's-{prefix}' || printf('%04d', i), 'f1', '{prefix}' || printf('%04d', i),
                  '{prefix}' || printf('%04d', i), 'function' FROM seq;
         WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {count})
         INSERT INTO edges (id, source_id, target_id, target_name, kind, line, resolution)
           SELECT 'e-{prefix}' || printf('%04d', i), {source}, {target}, {target_name},
                  '{kind}', {first_line} + i, 'exact' FROM seq;"
    ))
    .expect("edge rows");
}

/// `count` definitions all named `name`, one per file.
fn same_name_definitions(conn: &Connection, name: &str, count: usize) {
    conn.execute_batch(&format!(
        "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {count})
         INSERT INTO files (id, repo_id, path, language)
           SELECT 'f-{name}' || printf('%04d', i), 'r', '{name}/' || printf('%04d', i) || '.py',
                  'python' FROM seq;
         WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {count})
         INSERT INTO symbols (id, file_id, name, qualified_name, kind)
           SELECT 's-{name}' || printf('%04d', i), 'f-{name}' || printf('%04d', i), '{name}',
                  '{name}', 'function' FROM seq;"
    ))
    .expect("definition rows");
}

#[test]
fn impact_reads_every_structural_caller_of_a_wide_hop() {
    let conn = store();
    symbols(&conn, &["helper", "busy"]);
    fan(&conn, "c", 250, "helper", "calls", 1, true);
    // Non-structural edges sort ahead of the calls and fill the hop first.
    fan(&conn, "k", 150, "busy", "contains", 1, true);
    fan(&conn, "u", 100, "busy", "calls", 1000, true);

    for (name, expected) in [("helper", 250), ("busy", 100)] {
        let nav = tools_nav::impact_analysis(&conn, name, 10, false, 500, false, None)
            .expect("nav impact");
        assert_eq!(
            (nav.total, nav.truncated),
            (expected, false),
            "nav impact of {name}"
        );
        let graph =
            cairn_query::graph::impact_analysis(&conn, name, 10, false, 500).expect("graph impact");
        assert_eq!(
            (graph.total, graph.truncated),
            (expected, false),
            "graph impact of {name}"
        );
        let seeded = cairn_query::graph::impact_analysis_seeded(
            &conn,
            name,
            &format!("s-{name}"),
            10,
            500,
            false,
        )
        .expect("seeded impact");
        assert_eq!(
            (seeded.total, seeded.truncated),
            (expected, false),
            "seeded impact of {name}"
        );
    }
}

#[test]
fn impact_flags_a_hop_over_the_caller_cap() {
    let conn = store();
    symbols(&conn, &["wide", "edge"]);
    fan(&conn, "w", CALLERS_LIMIT + 1, "wide", "calls", 1, true);
    fan(&conn, "e", CALLERS_LIMIT, "edge", "calls", 1, true);

    let seeded = |name: &str, depth: i64| {
        cairn_query::graph::impact_analysis_seeded(
            &conn,
            name,
            &format!("s-{name}"),
            depth,
            2 * CALLERS_LIMIT,
            false,
        )
    };
    let capped = seeded("wide", 10).expect("seeded impact");
    assert_eq!((capped.total, capped.truncated), (CALLERS_LIMIT, true));
    let exact = seeded("edge", 10).expect("seeded impact");
    assert_eq!((exact.total, exact.truncated), (CALLERS_LIMIT, false));
    let graph = cairn_query::graph::impact_analysis(&conn, "wide", 10, false, 2 * CALLERS_LIMIT)
        .expect("graph impact");
    assert_eq!((graph.total, graph.truncated), (CALLERS_LIMIT, true));
    // The nav layer clamps its result limit, so a wider hop is cut there as well.
    let nav = tools_nav::impact_analysis(
        &conn,
        "wide",
        10,
        false,
        (CALLERS_LIMIT + 1) as i64,
        false,
        None,
    )
    .expect("nav impact");
    assert_eq!((nav.total, nav.truncated), (CALLERS_LIMIT.min(1000), true));

    // The closure fast path unions the same root callers, under the same cap.
    conn.execute_batch(
        "INSERT INTO closure_state (key, value) VALUES ('stale', '0');
         INSERT INTO transitive_edges (source_id, target_name, target_id, distance)
           VALUES ('s-w0001', 'wide', 's-wide', 1);",
    )
    .expect("closure rows");
    let fast = seeded("wide", 2).expect("closure impact");
    assert_eq!((fast.total, fast.truncated), (CALLERS_LIMIT, true));
}

#[test]
fn impact_flags_a_capped_seed_lookup() {
    let conn = store();
    same_name_definitions(&conn, "dup", SEED_CAP + 1);
    symbols(&conn, &["user"]);
    conn.execute_batch(
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e-dup', 's-user', 's-dup0001', 'dup', 'calls', 'exact');",
    )
    .expect("caller edge");
    let capped =
        tools_nav::impact_analysis(&conn, "dup", 5, false, 500, false, None).expect("impact");
    assert_eq!((capped.total, capped.truncated), (1, true));
    let text =
        tools_nav::impact_analysis_text(&conn, "dup", 5, false, 500, "", &[]).expect("impact text");
    assert!(text.contains("traversal stopped early at a cap"));

    conn.execute_batch(&format!(
        "DELETE FROM symbols WHERE id = 's-dup{:04}'",
        SEED_CAP + 1
    ))
    .expect("drop one definition");
    let complete =
        tools_nav::impact_analysis(&conn, "dup", 5, false, 500, false, None).expect("impact");
    assert_eq!((complete.total, complete.truncated), (1, false));
}

#[test]
fn trace_follows_structural_callees_and_flags_a_full_node() {
    let conn = store();
    symbols(&conn, &["handler", "fat", "fit", "root", "cur"]);
    // References sort ahead of the calls and fill the callee hop first.
    fan(&conn, "r", 40, "handler", "references", 1, false);
    fan(&conn, "n", 30, "handler", "calls", 1000, false);
    fan(&conn, "f", CALLEES_LIMIT + 1, "fat", "calls", 1, false);
    fan(&conn, "g", CALLEES_LIMIT, "fit", "calls", 1, false);
    fan(&conn, "m", 2, "cur", "contains", 1, false);
    conn.execute_batch(
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e-root', 's-root', 's-cur', 'cur', 'calls', 'exact');",
    )
    .expect("root edge");

    let handler = cairn_query::graph::trace_flow(&conn, "handler", 2);
    let callees: Vec<&str> = handler
        .chain
        .iter()
        .filter(|n| n.depth == 1)
        .map(|n| n.symbol.as_str())
        .collect();
    assert_eq!(callees.len(), 30, "{callees:?}");
    assert!(callees.iter().all(|s| s.starts_with("n")));
    assert!(!handler.truncated);

    let fat = cairn_query::graph::trace_flow(&conn, "fat", 2);
    assert_eq!((fat.total, fat.truncated), (CALLEES_LIMIT + 1, true));
    let fit = cairn_query::graph::trace_flow(&conn, "fit", 2);
    assert_eq!((fit.total, fit.truncated), (CALLEES_LIMIT + 1, false));

    // A node whose callees are all non-structural is a leaf.
    let root = cairn_query::graph::trace_flow(&conn, "root", 3);
    assert_eq!(
        (root.total, root.leaves.clone()),
        (2, vec!["cur".to_string()])
    );
}
