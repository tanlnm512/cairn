// F2
//! Core-B review contracts at the CLI boundary: lookup caps and labels, wildcard search,
//! derived-index staleness, update argument handling, and writer open discipline.

mod common;
use common::*;

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// An embeddings server for one CLI run: `/models` lists the model, `/embeddings`
/// rejects the request; every request gets an answer until the run drops it.
struct RejectingEmbedServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RejectingEmbedServer {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener
            .set_nonblocking(true)
            .expect("non-blocking listener");
        let addr = listener.local_addr().expect("addr");
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let stop = Arc::clone(&stop);
            move || serve_rejecting(listener, stop)
        });
        Self {
            base_url: format!("http://{addr}"),
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for RejectingEmbedServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Answer embeddings requests until `stop` is set; the listener closes on return.
fn serve_rejecting(listener: std::net::TcpListener, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        let (mut stream, _) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            Err(_) => break,
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
        let mut raw = Vec::new();
        if !read_request(&mut stream, &mut raw) {
            continue;
        }
        let head = String::from_utf8_lossy(&raw).to_string();
        let (status, reply) = if head.starts_with("GET /models") {
            ("200 OK", "{\"data\":[{\"id\":\"bge-m3\"}]}")
        } else {
            (
                "404 Not Found",
                "{\"error\":{\"message\":\"model not found\"}}",
            )
        };
        let _ = stream.write_all(
            format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .as_bytes(),
        );
        let _ = stream.flush();
    }
}

/// Read one whole request (headers and its Content-Length body) into `raw`; false when the client hangs up first.
fn read_request(stream: &mut std::net::TcpStream, raw: &mut Vec<u8>) -> bool {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
            let body_len = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if raw.len() >= end + 4 + body_len {
                return true;
            }
        }
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            return false;
        }
        raw.extend_from_slice(&buf[..n]);
    }
}

#[test]
fn def_and_search_report_their_row_caps_and_a_leading_wildcard_matches_anywhere() {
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
        &["search", "*Handler", "--no-refresh", "--db", db(&fx)],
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
fn taint_rejects_an_unknown_pattern_as_a_usage_error() {
    let fx = Fixture::new("coreb-taint");
    write_source(&fx, CALLER_CHAIN);
    fx.build();

    let unknown = run(
        &fx,
        &[],
        &["taint", "--from", "nope", "--to", "sql", "--db", db(&fx)],
    );
    assert_eq!(unknown.code, Some(2), "{}", unknown.report());
    assert!(
        unknown.stderr.contains("unknown source pattern 'nope'"),
        "{}",
        unknown.stderr
    );
}

#[test]
fn path_and_taint_reject_a_limit_below_one_as_a_usage_error() {
    let fx = Fixture::new("coreb-limit");
    write_source(&fx, CALLER_CHAIN);
    fx.build();
    let end = ["--db", db(&fx)];
    let mut rows: Vec<Vec<&str>> = Vec::new();
    for limit in ["--limit=-1", "--limit", "-1"] {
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
    for limit in ["--limit=0", "--limit", "0", "--limit=-1"] {
        rows.push(
            [
                "taint", "--from", "http", "--to", "sql", limit, end[0], end[1],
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
fn ask_reads_the_bundle_next_to_the_db() {
    let fx = Fixture::new("coreb-ask-knowledge");
    write_source(&fx, "def leaf():\n    return 1\n");
    fx.build();
    let title = "Leaf returns one by contract";
    let recorded = run(
        &fx,
        &[],
        &[
            "memory",
            "record",
            "decision",
            title,
            "--body",
            "`leaf` returns 1.",
            "--confidence",
            "0.9",
            "--db",
            db(&fx),
        ],
    );
    assert!(recorded.ok(), "{}", recorded.report());
    let asked = run(
        &fx,
        &[],
        &["ask", "why does leaf return one", "--db", db(&fx)],
    );
    assert!(asked.ok(), "{}", asked.report());
    assert!(
        asked.stdout.contains(title),
        "ask must read memories from the --db sibling bundle: {}",
        asked.report()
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
        vec!["communities", "--db", missing],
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
fn semantic_pins_neighbors_to_the_hit_and_fails_loudly_when_the_query_cannot_be_embedded() {
    let fx = Fixture::new("coreb-semantic");
    std::fs::write(
        fx.repo.join("mod.py"),
        "def leaf():\n    return 1\n\ndef branch():\n    leaf()\n",
    )
    .expect("a.py");
    std::fs::write(
        fx.repo.join("second.py"),
        "def shared():\n    leaf_b()\n\ndef leaf_b():\n    return 2\n",
    )
    .expect("b.py");
    std::fs::write(
        fx.repo.join("third.py"),
        "def shared():\n    leaf_c()\n\ndef leaf_c():\n    return 3\n",
    )
    .expect("c.py");
    fx.build();
    let embedded = run(&fx, &[], &["embed", "--db", db(&fx)]);
    assert!(embedded.ok(), "{}", embedded.report());

    let json = run(
        &fx,
        &[],
        &[
            "semantic",
            "shared",
            "--json",
            "--include-callers",
            "--db",
            db(&fx),
        ],
    );
    assert!(json.ok(), "{}", json.report());
    let parsed: serde_json::Value = serde_json::from_str(json.stdout.trim()).expect("json");
    let callees_of = |file: &str| -> Vec<String> {
        parsed
            .as_array()
            .expect("rows")
            .iter()
            .filter(|hit| hit["file_path"] == file)
            .flat_map(|hit| hit["callees"].as_array().expect("callees"))
            .filter_map(|entry| entry["name"].as_str().map(str::to_string))
            .collect()
    };
    assert!(
        !callees_of("second.py").is_empty(),
        "the fixture must hit both `shared` symbols: {parsed}"
    );
    assert_eq!(callees_of("second.py"), ["leaf_b"], "{parsed}");
    assert_eq!(callees_of("third.py"), ["leaf_c"], "{parsed}");

    let text = run(
        &fx,
        &[],
        &["semantic", "leaf_b", "--include-callers", "--db", db(&fx)],
    );
    assert!(text.ok(), "{}", text.report());
    assert!(
        text.stdout.contains("callers: function shared ("),
        "{}",
        text.stdout
    );

    let server = RejectingEmbedServer::start();
    let failed = run(
        &fx,
        &[
            ("CAIRN_EMBED_BACKEND", "server"),
            ("CAIRN_EMBED_BASE_URL", server.base_url.as_str()),
            ("CAIRN_EMBED_SERVER_MODEL", "bge-m3"),
            ("CAIRN_EMBED_MODEL_STAMP", "hash-256-v1"),
        ],
        &["semantic", "leaf_b", "--db", db(&fx)],
    );
    assert_eq!(failed.code, Some(1), "{}", failed.report());
    assert!(
        failed
            .stderr
            .contains("query embedding failed, vector scan skipped")
            && failed.stderr.contains("model not found"),
        "{}",
        failed.report()
    );
    assert!(failed.stdout.is_empty(), "{}", failed.stdout);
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

#[test]
fn ask_prints_the_empty_notice_and_answers_negatively_when_no_layer_matches() {
    let fx = Fixture::new("coreb-ask-empty");
    fx.build();
    let knowledge = fx.home.join("empty-knowledge");
    std::fs::create_dir_all(&knowledge).expect("knowledge dir");
    let knowledge = knowledge.to_str().expect("utf8 knowledge");

    let asked = run(
        &fx,
        &[],
        &[
            "ask",
            "zzqqxxyy vvwweerrtt",
            "--knowledge",
            knowledge,
            "--db",
            db(&fx),
        ],
    );
    assert_eq!(asked.code, Some(1), "{}", asked.report());
    assert!(
        asked.stdout.contains("(No results from any layer"),
        "{}",
        asked.stdout
    );
}

#[test]
fn federated_search_json_carries_the_per_store_error_map() {
    let fx = Fixture::new("coreb-fed");
    let registered = run_in(
        &fx.home,
        Some(&fx.ws),
        &[
            "init",
            "--no-build",
            "--workspace",
            fx.ws.to_str().expect("utf8 ws"),
        ],
    );
    assert!(registered.ok(), "{}", registered.report());

    let searched = run(&fx, &[], &["federated-search", "one", "--json"]);
    assert_eq!(searched.code, Some(1), "{}", searched.report());
    let parsed: serde_json::Value = serde_json::from_str(searched.stdout.trim()).expect("json");
    assert!(parsed["errors"].is_object(), "no errors map: {parsed}");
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

/// The registry file holding exactly `workspace -> key`.
fn registry_of(home: &Path, workspace: &Path) -> PathBuf {
    let path = home.join("workspaces.json");
    let mut entries = serde_json::Map::new();
    entries.insert(
        workspace.to_string_lossy().into_owned(),
        serde_json::Value::String(cairn_cli::store_paths::store_key(workspace)),
    );
    std::fs::write(&path, serde_json::Value::Object(entries).to_string()).expect("registry");
    path
}

#[test]
fn a_failing_query_records_its_error_message_in_the_metrics_row() {
    use serde_json::Value;
    let fx = Fixture::new("coreb-metric");
    write_source(&fx, CALLER_CHAIN);
    fx.build();
    let ws = fx.ws.to_str().expect("utf8 ws");
    // federated-search has no --db: its metric row goes to the home-default store.
    let central = central_store(&fx.home, &fx.ws);
    let built = run_in(&fx.home, Some(&fx.ws), &["build", "--workspace", ws]);
    assert!(built.ok(), "{}", built.report());
    let central = central.to_str().expect("utf8 central store");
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

    // A registered workspace without a store on disk is dropped by every fan-out.
    let ghost = fx.ws.join("ghost");
    let registry = registry_of(&fx.home, &ghost);
    let searched = run(&fx, &on, &["federated-search", "one"]);
    assert!(
        searched.stdout.contains("Dropped stores (1)"),
        "{}",
        searched.report()
    );
    records(
        &searched,
        1,
        central,
        "federated-search",
        "No store could be searched.",
    );

    let json = run(&fx, &on, &["federated-search", "one", "--json"]);
    let parsed: Value = serde_json::from_str(json.stdout.trim()).expect("json");
    assert_eq!(
        parsed["dropped"],
        Value::Array([ghost.to_string_lossy().into_owned().into()].to_vec()),
        "{parsed}"
    );
    assert_eq!(
        parsed["states"][ghost.to_string_lossy().as_ref()],
        "missing"
    );
    records(
        &json,
        1,
        central,
        "federated-search",
        "No store could be searched.",
    );

    for extra in [vec!["--json"], vec![]] {
        let mut args = vec!["ask", "--all-repos", "--db", db(&fx)];
        args.extend(extra);
        args.extend(["where is one"]);
        let asked = run(&fx, &on, &args);
        records(&asked, 1, db(&fx), "ask", "No store could be searched.");
    }

    std::fs::remove_file(&registry).expect("drop the registry");
    let unregistered = run(&fx, &on, &["federated-search", "one"]);
    records(
        &unregistered,
        1,
        central,
        "federated-search",
        "No stores are registered.",
    );
    let asked = run(
        &fx,
        &on,
        &["ask", "--all-repos", "--db", db(&fx), "where is one"],
    );
    assert!(asked.stdout.is_empty(), "{}", asked.report());
    records(&asked, 1, db(&fx), "ask", "No stores are registered.");

    let offline = run(
        &fx,
        &[("CAIRN_TELEMETRY", "on"), ("CAIRN_EMBED_BACKEND", "server")],
        &["semantic", "one", "--db", db(&fx)],
    );
    assert_eq!(offline.code, Some(1), "{}", offline.report());
    assert!(
        offline.stdout.contains("Embedding server unavailable"),
        "{}",
        offline.report()
    );
    assert_eq!(
        newest_metric(db(&fx), "semantic"),
        (
            "error".to_string(),
            Some("Embedding server unavailable".to_string())
        )
    );

    let blank_ask = run(&fx, &on, &["ask", "", "--db", db(&fx)]);
    records(&blank_ask, 2, db(&fx), "ask", "Question must not be empty.");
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
