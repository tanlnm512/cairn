// F2
//! Core-B review contracts at the CLI boundary: lookup caps and labels, wildcard search,
//! derived-index staleness, update argument handling, and writer open discipline.

mod common;
use common::*;

use std::path::{Path, PathBuf};

const CALLER_CHAIN: &str = "def leaf():\n    return 1\n\ndef branch():\n    leaf()\n";

/// `cairn` in `cwd` (not the fixture workspace) with no extra environment.
fn run_in(home: &Path, cwd: Option<&Path>, args: &[&str]) -> Run {
    let no_env: [(&str, &str); 0] = [];
    run_cairn(home, cwd, &no_env, args, None)
}

/// The store of a workspace built into `CAIRN_HOME` (`cairn build` with no `--db`).
fn central_store(home: &Path, ws: &Path) -> PathBuf {
    home.join(cairn_cli::store_paths::store_key(ws)).join(".kg")
}

/// `cairn` over the fixture workspace with separate streams and telemetry off.
fn run(fx: &Fixture, env: &[(&str, &str)], args: &[&str]) -> Run {
    run_cairn(&fx.home, Some(&fx.ws), env, args, None)
}

/// The `--db` of `fx` as a `&str` for an argument list.
fn db(fx: &Fixture) -> &str {
    &fx.db
}

/// Workspace-relative path of the fixture's source file.
fn write_source(fx: &Fixture, source: &str) {
    std::fs::write(fx.repo.join("mod.py"), source).expect("source");
}

/// `(text)` of a resolved-comment event naming `file` at `line`.
fn write_event(fx: &Fixture, file: &str, line: usize) -> PathBuf {
    let event = fx.home.join("resolved.json");
    std::fs::write(
        &event,
        format!(
            "{{\"resolved\": true, \"file\": \"{file}\", \"line\": {line}, \
             \"body\": \"Use resolve_store for the store paths cairn:pattern\", \
             \"thread_url\": \"https://example.invalid/pull/7\"}}"
        ),
    )
    .expect("event");
    event
}

#[test]
fn def_reports_its_row_cap_and_a_leading_wildcard_search_matches_anywhere() {
    let fx = Fixture::new("coreb-lookups");
    let mut source = String::from("class RequestHandlerFactory:\n    pass\n");
    for _ in 0..60 {
        source.push_str("def dup():\n    return 1\n");
    }
    write_source(&fx, &source);
    fx.build();

    let definitions = run(&fx, &[], &["def", "dup", "--no-refresh", "--db", db(&fx)]);
    assert!(definitions.ok(), "{}", definitions.report());
    assert_eq!(
        definitions.stdout.lines().count(),
        50,
        "{}",
        definitions.stdout
    );
    assert!(
        definitions
            .stderr
            .contains("Results capped at 50; narrow the query for more."),
        "{}",
        definitions.report()
    );

    let search = run(
        &fx,
        &[],
        &[
            "search",
            "*Handler",
            "--mode",
            "keyword",
            "--scope",
            "code",
            "--db",
            db(&fx),
        ],
    );
    assert!(search.ok(), "{}", search.report());
    assert!(
        search.stdout.contains("RequestHandlerFactory"),
        "{}",
        search.stdout
    );
}

#[test]
fn neighbor_text_names_the_edge_kind_and_callees_announces_its_fuzzy_fallback() {
    let fx = Fixture::new("coreb-neighbors");
    write_source(
        &fx,
        "def leaf():\n    return 1\n\ndef branch():\n    leaf()\n\ndef vague():\n    missing_one()\n    missing_two()\n",
    );
    fx.build();

    let callers = run(
        &fx,
        &[],
        &["callers", "leaf", "--no-refresh", "--db", db(&fx)],
    );
    assert!(callers.ok(), "{}", callers.report());
    assert!(
        callers
            .stdout
            .contains("function branch  (repo)  [calls exact]"),
        "{}",
        callers.stdout
    );
    assert!(callers.stderr.is_empty(), "{}", callers.report());

    let callees = run(
        &fx,
        &[],
        &["callees", "vague", "--no-refresh", "--db", db(&fx)],
    );
    assert!(callees.ok(), "{}", callees.report());
    assert!(
        callees
            .stderr
            .contains("0 precise callees; showing fuzzy name-match candidates"),
        "{}",
        callees.report()
    );
    assert!(
        callees.stdout.contains("[calls unresolved]"),
        "{}",
        callees.stdout
    );
}

#[test]
fn path_counts_hops_as_edges_and_refresh_flags_conflict() {
    let fx = Fixture::new("coreb-path");
    write_source(&fx, CALLER_CHAIN);
    fx.build();

    let path = run(
        &fx,
        &[],
        &[
            "path",
            "--from",
            "branch",
            "--to",
            "leaf",
            "--no-refresh",
            "--db",
            db(&fx),
        ],
    );
    assert!(path.ok(), "{}", path.report());
    assert!(
        path.stdout.contains("path 1 (branch -> leaf, 1 hops):"),
        "{}",
        path.stdout
    );

    let conflict = run(
        &fx,
        &[],
        &["def", "one", "--refresh", "--no-refresh", "--db", db(&fx)],
    );
    assert_eq!(conflict.code, Some(2), "{}", conflict.report());
}

#[test]
fn path_rejects_a_limit_below_one_as_a_usage_error() {
    let fx = Fixture::new("coreb-limit");
    write_source(&fx, CALLER_CHAIN);
    fx.build();
    let end = ["--db", db(&fx)];
    let mut rows: Vec<Vec<&str>> = Vec::new();
    for limit in ["--limit=-1", "--limit", "-1", "--limit=0", "--limit", "0"] {
        rows.push(
            [
                "path",
                "--from",
                "branch",
                "--to",
                "leaf",
                "--no-refresh",
                limit,
                end[0],
                end[1],
            ]
            .to_vec(),
        );
    }
    for args in rows {
        let run = run(&fx, &[], &args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.report());
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.report());
    }
}

#[test]
fn update_decays_the_memories_of_the_bundle_next_to_the_db() {
    let fx = Fixture::new("coreb-update-knowledge");
    fx.build();
    let recorded = run(
        &fx,
        &[],
        &[
            "memory",
            "record",
            "pattern",
            "Stale note",
            "--body",
            "Body.",
            "--confidence",
            "0.1",
            "--db",
            db(&fx),
        ],
    );
    assert!(recorded.ok(), "{}", recorded.report());
    let path = recorded
        .stdout
        .split_once(" -> ")
        .expect("recorded path")
        .1
        .split_once(" (score=")
        .expect("score tail")
        .0;
    let memory = fx.ws.join(".knowledge").join(format!("{path}.md"));
    let text = std::fs::read_to_string(&memory).expect("memory file");
    let current = text
        .lines()
        .find(|line| line.starts_with("  at: "))
        .expect("generated timestamp");
    let month_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
        - 30 * 86_400;
    let stale = cairn_query::tools_km::format_iso_utc(month_ago);
    std::fs::write(
        &memory,
        text.replacen(current, &format!("  at: '{stale}'"), 1),
    )
    .expect("backdate");

    let updated = run(
        &fx,
        &[],
        &[
            "update",
            "--workspace",
            fx.ws.to_str().expect("utf8 ws"),
            "--db",
            db(&fx),
        ],
    );
    assert!(
        updated
            .stdout
            .contains("Memory decay: archived 1 stale raw memories"),
        "{}",
        updated.report()
    );
    assert!(
        !memory.exists(),
        "the stale raw memory must move to the archived tier"
    );
}

#[test]
fn viz_rejects_a_misplaced_embed_and_an_out_of_range_depth() {
    let fx = Fixture::new("coreb-viz");
    fx.build();

    let embed = run(
        &fx,
        &[],
        &[
            "viz",
            "--symbol",
            "one",
            "--format",
            "dot",
            "--embed",
            "--db",
            db(&fx),
        ],
    );
    assert_eq!(embed.code, Some(2), "{}", embed.report());
    assert!(
        embed.stderr.contains("--embed wraps a Mermaid diagram"),
        "{}",
        embed.stderr
    );
    let depth = run(
        &fx,
        &[],
        &[
            "viz",
            "--scope",
            "impact",
            "--symbol",
            "one",
            "--depth",
            "0",
            "--db",
            db(&fx),
        ],
    );
    assert_eq!(depth.code, Some(2), "{}", depth.report());
}

#[test]
fn derived_and_capture_writers_refuse_a_missing_store() {
    let fx = Fixture::new("coreb-writers");
    let missing = fx.ws.join("absent.kg");
    let missing = missing.to_str().expect("utf8 path");
    let event = write_event(&fx, "mod.py", 1);
    let event = event.to_str().expect("utf8 event");

    for args in [
        vec!["dataflow", "build", "--db", missing],
        vec!["review", "--capture-event", event, "--db", missing],
    ] {
        let refused = run(&fx, &[], &args);
        assert_eq!(refused.code, Some(1), "{}", refused.report());
        assert!(
            refused.stderr.contains("no graph DB at"),
            "{}",
            refused.report()
        );
    }
    assert!(!Path::new(missing).exists(), "a writer created the store");
}

#[test]
fn dataflow_lookup_names_a_stale_index_once_the_graph_changes() {
    let fx = Fixture::new("coreb-dataflow-stale");
    write_source(
        &fx,
        "def public_fn():\n    return helper_fn()\n\ndef helper_fn():\n    return 1\n",
    );
    fx.build();
    let built = run(&fx, &[], &["dataflow", "build", "--db", db(&fx)]);
    assert!(built.ok(), "{}", built.report());

    // The row lists `helper_fn`'s callers; it is fresh right after the build.
    let fresh = run(
        &fx,
        &[],
        &["dataflow", "lookup", "helper_fn", "--db", db(&fx)],
    );
    assert!(fresh.ok(), "{}", fresh.report());
    assert!(fresh.stdout.contains("public_fn"), "{}", fresh.stdout);
    assert!(!fresh.stdout.contains("stale"), "{}", fresh.stdout);

    write_source(
        &fx,
        "def public_fn():\n    return helper_fn()\n\ndef helper_fn():\n    return 1\n\ndef late_fn():\n    return helper_fn()\n",
    );
    let (updated, out) = fx.update_file(&fx.repo.join("mod.py"));
    assert!(updated, "{out}");

    let stale = run(
        &fx,
        &[],
        &["dataflow", "lookup", "helper_fn", "--db", db(&fx)],
    );
    assert!(stale.ok(), "{}", stale.report());
    assert!(
        stale
            .stdout
            .contains("the graph changed since this row was built"),
        "{}",
        stale.stdout
    );
    let json = run(
        &fx,
        &[],
        &["dataflow", "lookup", "helper_fn", "--json", "--db", db(&fx)],
    );
    let parsed: serde_json::Value = serde_json::from_str(json.stdout.trim()).expect("json");
    assert_eq!(parsed["stale"], serde_json::Value::Bool(true), "{parsed}");

    // A symbol the index never saw: the miss names the stale index, not visibility.
    let miss = run(
        &fx,
        &[],
        &["dataflow", "lookup", "late_fn", "--db", db(&fx)],
    );
    assert_eq!(miss.code, Some(1), "{}", miss.report());
    assert!(
        miss.stderr
            .contains("the index is stale (the graph changed since the last build)"),
        "{}",
        miss.stderr
    );
}

#[test]
fn import_scip_rejects_an_empty_index_and_names_an_unreadable_one() {
    let fx = Fixture::new("coreb-scip");
    fx.build();
    let ws = fx.ws.to_str().expect("utf8 ws");
    let empty = fx.ws.join("empty.scip");
    std::fs::write(&empty, b"").expect("empty index");
    let empty = empty.to_str().expect("utf8 path");

    let rejected = run(
        &fx,
        &[],
        &["import-scip", empty, "--workspace", ws, "--db", db(&fx)],
    );
    assert_eq!(rejected.code, Some(1), "{}", rejected.report());
    assert!(
        rejected.stderr.contains("holds no documents"),
        "{}",
        rejected.stderr
    );

    let absent = fx.ws.join("absent.scip");
    let absent = absent.to_str().expect("utf8 path");
    let unreadable = run(
        &fx,
        &[],
        &["import-scip", absent, "--workspace", ws, "--db", db(&fx)],
    );
    assert_eq!(unreadable.code, Some(1), "{}", unreadable.report());
    assert!(
        unreadable.stderr.contains("cannot read SCIP index")
            && unreadable.stderr.contains("absent.scip"),
        "{}",
        unreadable.stderr
    );

    let conn = rusqlite::Connection::open(&fx.db).expect("open store");
    let skip_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM skipped_files WHERE reason = 'scip_parse_error'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(skip_rows, 0, "an unreadable path is not a bad index");
}

#[test]
fn update_file_rejects_the_range_flags_and_reports_a_removal() {
    let fx = Fixture::new("coreb-update-args");
    fx.build();
    let ws = fx.ws.to_str().expect("utf8 ws");
    let source = fx.repo.join("mod.py");
    let source = source.to_str().expect("utf8 path");

    let conflict = run(
        &fx,
        &[],
        &[
            "update",
            "--file",
            source,
            "--diff-ref",
            "a..b",
            "--workspace",
            ws,
            "--db",
            db(&fx),
        ],
    );
    assert_eq!(conflict.code, Some(2), "{}", conflict.report());

    std::fs::remove_file(source).expect("delete the indexed file");
    let (removed, out) = fx.update_file(Path::new(source));
    assert!(removed, "{out}");
    assert!(out.contains("Removed mod.py from repo"), "{out}");
    assert!(!out.contains("Reindexed"), "{out}");
}

#[test]
fn update_refuses_a_workspace_without_repositories_and_an_unresolvable_range() {
    let fx = Fixture::new("coreb-update-norepo");
    let bare = fx.home.join("bare");
    std::fs::create_dir_all(&bare).expect("bare dir");

    let no_repo = run_in(&fx.home, Some(&bare), &["update", "--db", db(&fx)]);
    assert_eq!(no_repo.code, Some(1), "{}", no_repo.report());
    assert!(
        no_repo.stderr.contains("no repositories discovered under"),
        "{}",
        no_repo.stderr
    );
    assert!(
        !Path::new(db(&fx)).exists(),
        "a refused update created the store"
    );

    fx.build();
    let bad_range = run(
        &fx,
        &[],
        &[
            "update",
            "--diff-ref",
            "nope..nada",
            "--workspace",
            fx.ws.to_str().expect("utf8 ws"),
            "--db",
            db(&fx),
        ],
    );
    assert_eq!(bad_range.code, Some(1), "{}", bad_range.report());
    assert!(
        bad_range
            .stderr
            .contains("--diff-ref 'nope..nada' resolves in no repository"),
        "{}",
        bad_range.stderr
    );
}

#[test]
fn context_resolves_an_absolute_path_against_the_index_and_reports_an_empty_result() {
    let fx = Fixture::new("coreb-context");
    let knowledge = fx.home.join("empty-knowledge");
    std::fs::create_dir_all(&knowledge).expect("knowledge dir");
    let knowledge = knowledge.to_str().expect("utf8 knowledge");
    let built = run_in(
        &fx.home,
        Some(&fx.ws),
        &["build", "--workspace", fx.ws.to_str().expect("utf8 ws")],
    );
    assert!(built.ok(), "{}", built.report());
    assert!(central_store(&fx.home, &fx.ws).is_file());

    let absolute = fx.repo.join("mod.py");
    let absolute = absolute.to_str().expect("utf8 path");
    let found = run_in(
        &fx.home,
        Some(&fx.ws),
        &[
            "context",
            absolute,
            "--knowledge",
            knowledge,
            "--no-refresh",
        ],
    );
    assert_eq!(found.code, Some(1), "{}", found.report());
    assert!(
        found.stdout.contains("Context for mod.py:"),
        "the argument must resolve to the indexed path: {}",
        found.stdout
    );
    assert!(
        found
            .stdout
            .contains("(no compass, wiki, or memory context found)"),
        "{}",
        found.stdout
    );
}

/// The newest `tool_metrics` row of `tool` in `db`: `(status, error_message)`.
fn newest_metric(db: &str, tool: &str) -> (String, Option<String>) {
    let conn = rusqlite::Connection::open(db).expect("open store");
    conn.query_row(
        "SELECT status, error_message FROM tool_metrics WHERE tool_name = ?1 \
         ORDER BY rowid DESC LIMIT 1",
        [tool],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .expect("metric row")
}

#[test]
fn a_failing_query_records_its_error_message_in_the_metrics_row() {
    let fx = Fixture::new("coreb-metric");
    write_source(&fx, CALLER_CHAIN);
    fx.build();
    let on = [("CAIRN_TELEMETRY", "on")];
    let records = |run: &Run, code: i32, db: &str, tool: &str, message: &str| {
        assert_eq!(run.code, Some(code), "{tool}: {}", run.report());
        assert!(
            run.stderr.contains(message),
            "{tool}: the error line must be printed: {}",
            run.report()
        );
        assert_eq!(
            newest_metric(db, tool),
            ("error".to_string(), Some(message.to_string())),
            "{tool}: the row must name the printed error"
        );
    };

    let blank = run(&fx, &on, &["def", "", "--no-refresh", "--db", db(&fx)]);
    records(&blank, 2, db(&fx), "def", "symbol must be non-empty");

    let gated = run(&fx, &on, &["review", "--gate", "--db", db(&fx)]);
    records(
        &gated,
        2,
        db(&fx),
        "review",
        "Pass exactly one mode: --base <ref>, --pre-submit, or --capture-event <file>.",
    );
}

#[test]
fn capture_event_skips_an_exact_duplicate_and_names_it() {
    let fx = Fixture::new("coreb-capture");
    fx.build();
    let event = write_event(&fx, "mod.py", 1);
    let event = event.to_str().expect("utf8 event");

    let first = run(
        &fx,
        &[],
        &["review", "--capture-event", event, "--db", db(&fx)],
    );
    assert!(first.ok(), "{}", first.report());
    assert!(
        first.stdout.contains("Recorded pattern"),
        "{}",
        first.stdout
    );

    let again = run(
        &fx,
        &[],
        &["review", "--capture-event", event, "--db", db(&fx)],
    );
    assert!(again.ok(), "{}", again.report());
    assert!(
        again.stdout.contains("Duplicate of the existing memory '"),
        "{}",
        again.stdout
    );
}

#[test]
fn capture_event_rejects_the_diff_flags_it_cannot_use() {
    let fx = Fixture::new("coreb-capture-flags");
    fx.build();
    let event = write_event(&fx, "mod.py", 1);
    let event = event.to_str().expect("utf8 event");

    let rejected = run(
        &fx,
        &[],
        &[
            "review",
            "--capture-event",
            event,
            "--format",
            "markdown",
            "--db",
            db(&fx),
        ],
    );
    assert_eq!(rejected.code, Some(2), "{}", rejected.report());
}
