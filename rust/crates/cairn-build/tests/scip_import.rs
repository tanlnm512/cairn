//! SCIP import contract: prost decodes the committed fixture, the
//! overlay writes exactly the position-joined edges, and generation
//! classification matches the registry semantics.

use std::fs;
use std::path::{Path, PathBuf};

use cairn_build::scip::importer::import_scip_file;
use cairn_build::scip::proto;
use cairn_store::schema::open_initialized;
use prost::Message as _;
use rusqlite::Connection;

const FIXTURE_DIR: &str = "tests/fixtures/scip";

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(FIXTURE_DIR)
        .join(name)
}

fn temp_ws(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-scip-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(dir.join("pkg")).expect("temp dir");
    fs::create_dir_all(dir.join(".git")).expect("git marker");
    fs::write(
        dir.join("pkg").join("util.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .expect("util");
    fs::write(
        dir.join("pkg").join("app.py"),
        "def main():\n    return add(1, 2)\n",
    )
    .expect("app");
    dir
}

fn open_store(ws: &Path) -> Connection {
    let db = ws.join("store.kg");
    open_initialized(&db).expect("open store")
}

/// Seed files/symbols matching `cargo xtask scip-fixture`'s scenario:
/// spans are 1-based; Klass(8..12) contains method(9..9) for the innermost join.
fn seed_graph(conn: &Connection, repo_id: &str) {
    conn.execute_batch(&format!(
        "INSERT INTO repos (id, name, path) VALUES ('{repo_id}', '{repo_id}', '.');
         INSERT INTO files (id, repo_id, path, language) VALUES
             ('f-util', '{repo_id}', 'pkg/util.py', 'python'),
             ('f-app',  '{repo_id}', 'pkg/app.py',  'python');
         INSERT INTO symbols (id, file_id, name, kind, line_start, line_end, column_start, column_end) VALUES
             ('s-add',    'f-util', 'add',    'function', 2, 3,  0, 100),
             ('s-helper', 'f-util', 'helper', 'function', 6, 7,  0, 100),
             ('s-main',   'f-app',  'main',   'function', 4, 5,  0, 100),
             ('s-klass',  'f-app',  'Klass',  'class',    8, 12, 0, 100),
             ('s-method', 'f-app',  'method', 'method',   9, 9,  4, 10);"
    ))
    .expect("seed graph");
}

fn discovered_repo_id(ws: &Path) -> String {
    cairn_build::scanner::discover_repo_records(ws.to_str().expect("ws"))
        .expect("discover")
        .into_iter()
        .next()
        .expect("one repo")
        .repo_id
}

/// (source, target, name, kind, line, column, resolution) of one scip edge row.
type EdgeRow = (String, Option<String>, String, String, i64, i64, String);

/// Every scip edge, in (line, column) order.
fn scip_edges(conn: &Connection) -> Vec<EdgeRow> {
    let mut stmt = conn
        .prepare(
            "SELECT source_id, target_id, target_name, kind, line, column, resolution
             FROM edges WHERE source = 'scip' ORDER BY line, column",
        )
        .expect("prepare");
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
            ))
        })
        .expect("query");
    rows.map(Result::unwrap).collect()
}

fn skip_rows(conn: &Connection) -> Vec<(String, String, String)> {
    let mut stmt = conn
        .prepare("SELECT repo_id, path, reason FROM skipped_files ORDER BY path, reason")
        .expect("prepare");
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("query");
    rows.map(Result::unwrap).collect()
}

fn single_line(line: i32, start: i32, end: i32) -> Option<proto::occurrence::TypedRange> {
    Some(proto::occurrence::TypedRange::SingleLineRange(
        proto::SingleLineRange {
            line,
            start_character: start,
            end_character: end,
        },
    ))
}

fn occ(
    symbol: &str,
    range: Option<proto::occurrence::TypedRange>,
    roles: i32,
) -> proto::Occurrence {
    proto::Occurrence {
        symbol: symbol.to_string(),
        symbol_roles: roles,
        typed_range: range,
        ..proto::Occurrence::default()
    }
}

#[test]
fn fixture_decodes_with_prost() {
    let bytes = fs::read(fixture_path("sample.scip")).expect("fixture bytes");
    let index = proto::Index::decode(bytes.as_slice()).expect("decode");
    let paths: Vec<&str> = index
        .documents
        .iter()
        .map(|d| d.relative_path.as_str())
        .collect();
    assert_eq!(paths, vec!["pkg/util.py", "pkg/app.py", "gen/extra.py"]);
}

#[test]
fn overlay_writes_exact_call_and_reference_edges() {
    let ws = temp_ws("overlay");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    // A tree-sitter edge on util.py must survive: that document plans no rows.
    conn.execute(
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, column) \
         VALUES ('ts-util', 's-add', 's-helper', 'helper', 'calls', 3, 0)",
        [],
    )
    .expect("seed ts edge");

    let record = import_scip_file(
        &conn,
        fixture_path("sample.scip").to_str().unwrap(),
        ws.to_str().unwrap(),
    )
    .expect("import");
    assert_eq!(record.documents, 3);
    assert_eq!(record.matched_documents, 2);
    assert_eq!(record.skipped_documents, 1);
    assert_eq!(record.edges, 7);
    assert_eq!(record.calls, 6);
    assert_eq!(record.references, 1);
    assert_eq!(record.exact, 5);
    assert_eq!(record.external, 2);
    assert_eq!(record.unresolved, 0);

    // (source, target, name, kind, line, column, resolution), ordered by line/column.
    // The ghost carries no SymbolInformation, so its method descriptor makes it a call.
    let edges = scip_edges(&conn);
    let expected: Vec<EdgeRow> = vec![
        (
            "s-main".into(),
            Some("s-add".into()),
            "f".into(),
            "calls".into(),
            5,
            8,
            "exact".into(),
        ),
        (
            "s-main".into(),
            Some("s-add".into()),
            "f".into(),
            "calls".into(),
            5,
            11,
            "exact".into(),
        ),
        (
            "s-main".into(),
            None,
            "f".into(),
            "calls".into(),
            5,
            17,
            "external".into(),
        ),
        (
            "s-main".into(),
            Some("s-main".into()),
            "py:4:9-4:14".into(),
            "references".into(),
            5,
            24,
            "exact".into(),
        ),
        (
            "s-method".into(),
            Some("s-method".into()),
            "self".into(),
            "calls".into(),
            9,
            0,
            "exact".into(),
        ),
        (
            "s-klass".into(),
            Some("s-helper".into()),
            "f".into(),
            "calls".into(),
            11,
            4,
            "exact".into(),
        ),
        (
            "s-klass".into(),
            None,
            "f".into(),
            "calls".into(),
            12,
            0,
            "external".into(),
        ),
    ];
    assert_eq!(edges, expected, "\ngot: {edges:?}");
    // No skip rows for a clean import; util.py's tree-sitter edge survives.
    assert!(skip_rows(&conn).is_empty(), "{:?}", skip_rows(&conn));
    let ts_survivors: i64 = conn
        .query_row(
            "SELECT count(*) FROM edges WHERE source IS NOT 'scip'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(ts_survivors, 1);
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn join_anomaly_keeps_tree_sitter_edges() {
    let ws = temp_ws("anomaly");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    conn.execute(
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, column) \
         VALUES ('ts-app', 's-main', 's-helper', 'helper', 'calls', 5, 0)",
        [],
    )
    .expect("seed ts edge");

    // One joinable reference against three unjoinable ones: yield 0.25 < 0.5.
    let mut doc = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    doc.occurrences
        .push(occ("local app.py:4:1-4:2", single_line(4, 0, 4), 0));
    doc.occurrences
        .push(occ("scip-x ghost a 1.0.0/a( f).", single_line(20, 0, 4), 0));
    doc.occurrences
        .push(occ("scip-x ghost a 1.0.0/b( f).", single_line(21, 0, 4), 0));
    doc.occurrences
        .push(occ("scip-x ghost a 1.0.0/c( f).", single_line(22, 0, 4), 0));
    let bytes = proto::Index {
        documents: vec![doc],
        ..proto::Index::default()
    }
    .encode_to_vec();
    let index_path = ws.join("anomaly.scip");
    fs::write(&index_path, bytes).expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    assert_eq!(record.edges, 0);
    assert_eq!(record.join_anomalies, 1);
    // The anomalous row names the matched file's repo; ts edges stay put.
    assert_eq!(
        skip_rows(&conn),
        vec![(
            repo_id.clone(),
            "pkg/app.py".to_string(),
            "scip_join_anomaly".to_string()
        )]
    );
    let ts_survivors: i64 = conn
        .query_row("SELECT count(*) FROM edges", [], |row| row.get(0))
        .expect("count");
    assert_eq!(ts_survivors, 1);
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn join_anomaly_yield_counts_kept_occurrences_in_the_denominator() {
    let ws = temp_ws("anomaly-denominator");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);

    // Two occurrences inside `main` are kept; three sit past every declared symbol.
    let mut doc = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    doc.occurrences
        .push(occ("local app.py:4:1-4:2", single_line(4, 0, 4), 0));
    doc.occurrences
        .push(occ("local app.py:4:1-4:2", single_line(4, 10, 14), 0));
    for line in 20..23 {
        doc.occurrences.push(occ(
            "scip-x ghost a 1.0.0/ghost().",
            single_line(line, 0, 4),
            0,
        ));
    }
    let index_path = ws.join("yield.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![doc],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    assert_eq!(
        (record.joined_occurrences, record.unjoined_occurrences),
        (2, 3),
        "the fixture must split into kept and unjoined occurrences"
    );
    // Yield 2/5 = 0.4 sits below the threshold; kept over unjoined alone reads 0.67.
    assert_eq!(record.join_anomalies, 1);
    assert_eq!(record.edges, 0);
    assert_eq!(
        skip_rows(&conn),
        vec![(
            repo_id,
            "pkg/app.py".to_string(),
            "scip_join_anomaly".to_string()
        )]
    );
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn authority_delete_replaces_tree_sitter_edges_with_disagreement_counts() {
    let ws = temp_ws("authority");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    // Incumbents on app.py: one target-disagreement candidate, one
    // unresolved-resolution candidate for the upgrade counter.
    conn.execute_batch(
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, column, resolution) VALUES
             ('ts-1', 's-main', 's-helper', 'helper', 'calls', 5, 0, NULL),
             ('ts-2', 's-main', NULL, 'x', 'references', 5, 1, 'unresolved');",
    )
    .expect("seed ts edges");

    let mut doc = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    doc.symbols.push(proto::SymbolInformation {
        symbol: "scip-fixture a 1.0.0/a( f).".to_string(),
        kind: 17,
        ..proto::SymbolInformation::default()
    });
    // Definition of the call target inside app.py: joins to s_main.
    doc.occurrences.push(occ(
        "scip-fixture a 1.0.0/a( f).",
        single_line(4, 10, 16),
        1,
    ));
    // Exact call at (calls, line 5): disagrees with ts-1's s_helper target.
    doc.occurrences.push(occ(
        "scip-fixture a 1.0.0/a( f).",
        single_line(4, 20, 24),
        0,
    ));
    // Class-kind reference (references, exact) at (references, line 5): upgrades ts-2.
    doc.symbols.push(proto::SymbolInformation {
        symbol: "scip-fixture a 1.0.0/Klass.".to_string(),
        kind: 7,
        ..proto::SymbolInformation::default()
    });
    doc.occurrences
        .push(occ("scip-fixture a 1.0.0/Klass.", single_line(7, 0, 5), 1));
    doc.occurrences.push(occ(
        "scip-fixture a 1.0.0/Klass.",
        single_line(4, 30, 35),
        0,
    ));
    let index_path = ws.join("authority.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![doc],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    assert_eq!(record.edges, 2);
    assert_eq!(record.disagreements, 1);
    assert_eq!(record.upgrades, 1);
    // Per-file authority: both incumbents deleted, exactly the scip rows remain.
    let edges = scip_edges(&conn);
    assert_eq!(edges.len(), 2, "{edges:?}");
    let other_rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM edges WHERE source IS NOT 'scip'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(other_rows, 0);
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn corrupt_index_records_skip_and_fails_before_writes() {
    let ws = temp_ws("corrupt");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    let index_path = ws.join("broken.scip");
    fs::write(&index_path, b"\xff\xff\xff").expect("corrupt bytes");

    let err = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect_err("corrupt index must fail");
    assert!(err.contains("corrupt SCIP index"), "{err}");
    // Index-scoped attribution: repo_id stays empty for parse errors.
    assert_eq!(
        skip_rows(&conn),
        vec![(
            "".to_string(),
            index_path.to_string_lossy().to_string(),
            "scip_parse_error".to_string()
        )]
    );

    // A successful re-import neither writes partial overlay state for the
    // failed path nor clears its parse-error row.
    fs::copy(fixture_path("sample.scip"), &index_path).expect("replace with valid index");
    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("valid re-import");
    assert_eq!(record.edges, 7);
    assert_eq!(
        skip_rows(&conn),
        vec![(
            "".to_string(),
            index_path.to_string_lossy().to_string(),
            "scip_parse_error".to_string()
        )]
    );
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn oversized_index_records_skip_without_reading() {
    let ws = temp_ws("too-large");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    let index_path = ws.join("huge.scip");
    // Sparse: set_len reserves the length without writing the bytes.
    std::fs::File::create(&index_path)
        .expect("create")
        .set_len(256 * 1024 * 1024 + 1)
        .expect("sparse length");

    let err = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect_err("oversized index must fail");
    assert!(err.contains("exceeds the 256 MiB read cap"), "{err}");
    assert_eq!(
        skip_rows(&conn),
        vec![(
            "".to_string(),
            index_path.to_string_lossy().to_string(),
            "scip_index_too_large".to_string()
        )]
    );
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn ambiguous_path_match_skips_every_document() {
    // Two sibling repos both holding pkg/util.py and pkg/app.py: the scanner
    // discovers both, so every fixture document path matches two files rows.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let ws = std::env::temp_dir().join(format!(
        "cairn-scip-ambiguous2-{}-{nanos}",
        std::process::id()
    ));
    for repo in ["repo-a", "repo-b"] {
        fs::create_dir_all(ws.join(repo).join("pkg")).expect("repo pkg dir");
        fs::create_dir_all(ws.join(repo).join(".git")).expect("git marker");
    }
    let conn = open_store(&ws);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path) VALUES ('repo-a', 'repo-a', 'repo-a'),
                                          ('repo-b', 'repo-b', 'repo-b');
         INSERT INTO files (id, repo_id, path, language) VALUES
             ('f-util', 'repo-a', 'pkg/util.py', 'python'),
             ('f-app',  'repo-a', 'pkg/app.py',  'python'),
             ('b-util', 'repo-b', 'pkg/util.py', 'python'),
             ('b-app',  'repo-b', 'pkg/app.py',  'python');",
    )
    .expect("seed both repos");
    assert_eq!(
        cairn_build::scanner::discover_repo_records(ws.to_str().unwrap())
            .expect("discover")
            .len(),
        2,
        "both repos must be discovered for the ambiguity"
    );

    let record = import_scip_file(
        &conn,
        fixture_path("sample.scip").to_str().unwrap(),
        ws.to_str().unwrap(),
    )
    .expect("import");
    assert_eq!(record.matched_documents, 0);
    assert_eq!(record.skipped_documents, 3);
    assert_eq!(record.edges, 0);
    assert!(scip_edges(&conn).is_empty());
    let _ = fs::remove_dir_all(&ws);
}

/// A graph filed under the empty repo id (a relative build), alone or beside
/// a copy under the scanned id, matches every document a scanned one does.
#[test]
fn documents_match_a_graph_filed_under_the_legacy_root_id() {
    for (tag, beside_scanned_copy) in [("legacy-root", false), ("legacy-and-scanned", true)] {
        let ws = temp_ws(tag);
        let repo_id = discovered_repo_id(&ws);
        let conn = open_store(&ws);
        seed_graph(&conn, "");
        if beside_scanned_copy {
            conn.execute_batch(&format!(
                "INSERT INTO repos (id, name, path) VALUES ('{repo_id}', '{repo_id}', '.');
                 INSERT INTO files (id, repo_id, path, language)
                     SELECT 'c' || id, '{repo_id}', path, language FROM files;
                 INSERT INTO symbols (id, file_id, name, kind, line_start, line_end, \
                     column_start, column_end)
                     SELECT 'c' || id, 'c' || file_id, name, kind, line_start, line_end, \
                     column_start, column_end FROM symbols;"
            ))
            .expect("scanned copy");
        }

        let record = import_scip_file(
            &conn,
            fixture_path("sample.scip").to_str().unwrap(),
            ws.to_str().unwrap(),
        )
        .expect("import");

        assert_eq!(record.matched_documents, 2, "beside a scanned copy");
        assert_eq!(record.skipped_documents, 1, "beside a scanned copy");
        assert_eq!(record.edges, 7, "beside a scanned copy");
        // Two filings of one repository are one repository: the scanned copy
        // takes the overlay when the store holds both.
        let on_scanned_copy: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM edges e JOIN symbols s ON e.source_id = s.id \
                 JOIN files f ON s.file_id = f.id \
                 WHERE e.source = 'scip' AND f.repo_id = ?1",
                [&repo_id],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(on_scanned_copy, if beside_scanned_copy { 7 } else { 0 });
        let _ = fs::remove_dir_all(&ws);
    }
}

#[test]
fn external_symbol_references_classified_as_external() {
    let ws = temp_ws("external");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);

    let mut doc = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    doc.symbols.push(proto::SymbolInformation {
        symbol: "scip-fixture a 1.0.0/a( f).".to_string(),
        kind: 17,
        ..proto::SymbolInformation::default()
    });
    // Definition of the local call target: joins to s_main.
    doc.occurrences.push(occ(
        "scip-fixture a 1.0.0/a( f).",
        single_line(4, 10, 16),
        1,
    ));
    // Exact call into the local target.
    doc.occurrences.push(occ(
        "scip-fixture a 1.0.0/a( f).",
        single_line(4, 20, 24),
        0,
    ));
    // Reference to a dependency symbol declared in external_symbols: no
    // workspace definition exists by design, so it must classify as
    // 'external', not 'unresolved'.
    doc.occurrences
        .push(occ("pip numpy 1.0.0/numpy( f).", single_line(4, 30, 35), 0));
    let index_path = ws.join("external.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![doc],
            external_symbols: vec![proto::SymbolInformation {
                symbol: "pip numpy 1.0.0/numpy( f).".to_string(),
                kind: 17,
                ..proto::SymbolInformation::default()
            }],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    assert_eq!(record.edges, 2);
    assert_eq!(record.exact, 1);
    assert_eq!(record.external, 1);
    assert_eq!(record.unresolved, 0);
    let external_rows: Vec<String> = conn
        .prepare("SELECT resolution FROM edges WHERE source = 'scip'")
        .expect("stmt")
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query")
        .filter_map(Result::ok)
        .collect();
    assert!(
        external_rows.contains(&"external".to_string()),
        "{external_rows:?}"
    );
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn stale_guard_keeps_tree_sitter_edges_for_files_newer_than_index() {
    let ws = temp_ws("stale");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    // Incumbent tree-sitter edge for app.py that the guarded import must keep.
    conn.execute(
        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, column, resolution) \
         VALUES ('ts-1', 's-main', 's-add', 'add', 'calls', 5, 0, 'exact')",
        [],
    )
    .expect("seed ts edge");
    let index_path = ws.join("stale.scip");
    fs::copy(fixture_path("sample.scip"), &index_path).expect("fixture index");
    // app.py edited after the index was generated.
    let newer = future_mtime(100.0);
    conn.execute("UPDATE files SET mtime = ? WHERE id = 'f-app'", [newer])
        .expect("bump mtime");

    let record = cairn_build::scip::importer::import_scip_file_opts(
        &conn,
        index_path.to_str().unwrap(),
        ws.to_str().unwrap(),
        true,
    )
    .expect("guarded import");
    assert_eq!(record.stale_documents, 1);
    // The stale file keeps its tree-sitter edges: no scip rows for app.py.
    let app_scip: i64 = conn
        .query_row(
            "SELECT count(*) FROM edges e JOIN symbols s ON e.source_id = s.id \
             WHERE s.file_id = 'f-app' AND e.source = 'scip'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(app_scip, 0);
    let ts_kept: i64 = conn
        .query_row("SELECT count(*) FROM edges WHERE id = 'ts-1'", [], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(ts_kept, 1);

    // The unguarded explicit import still covers the file (user intent).
    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("unguarded import");
    assert_eq!(record.stale_documents, 0);
    let _ = fs::remove_dir_all(&ws);
}

/// Unix-seconds mtime `offset` seconds from now (files.mtime is REAL seconds).
fn future_mtime(offset: f64) -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs_f64()
        + offset
}

#[test]
fn stale_document_remains_a_join_target() {
    let ws = temp_ws("stale-join");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    // A scheme-prefixed symbol defined in util.py and referenced from app.py:
    // util.py is stale, but its current spans must still join app.py's call.
    let mut util = proto::Document {
        relative_path: "pkg/util.py".to_string(),
        ..proto::Document::default()
    };
    util.occurrences
        .push(occ("scip-x pkg 1.0.0/util.add().", single_line(1, 0, 3), 1));
    let mut app = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    app.occurrences
        .push(occ("scip-x pkg 1.0.0/util.add().", single_line(4, 0, 3), 0));
    let index_path = ws.join("stale-join.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![util, app],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");
    conn.execute(
        "UPDATE files SET mtime = ? WHERE id = 'f-util'",
        [future_mtime(100.0)],
    )
    .expect("bump mtime");

    let record = cairn_build::scip::importer::import_scip_file_opts(
        &conn,
        index_path.to_str().unwrap(),
        ws.to_str().unwrap(),
        true,
    )
    .expect("guarded import");
    assert_eq!(record.stale_documents, 1);
    assert_eq!(record.exact, 1);
    assert_eq!(record.external, 0);
    // The stale document plans no rows of its own; the fresh document's
    // reference resolves exactly into it.
    let edges = scip_edges(&conn);
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert_eq!(edges[0].0, "s-main");
    assert_eq!(edges[0].1.as_deref(), Some("s-add"));
    assert_eq!(edges[0].6, "exact");
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn a_symbol_several_documents_define_binds_within_the_referencing_document() {
    let ws = temp_ws("duplicate-symbol");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    let shared = "scip-x pkg 1.0.0/helper().";
    let mut util = proto::Document {
        relative_path: "pkg/util.py".to_string(),
        ..proto::Document::default()
    };
    util.occurrences.push(occ(shared, single_line(5, 0, 6), 1));
    let mut app = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    app.occurrences.push(occ(shared, single_line(8, 4, 10), 1));
    app.occurrences.push(occ(shared, single_line(3, 0, 6), 0));
    let index_path = ws.join("duplicate-symbol.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![util, app],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    cairn_build::scip::importer::import_scip_file_opts(
        &conn,
        index_path.to_str().unwrap(),
        ws.to_str().unwrap(),
        false,
    )
    .expect("import");
    let edges = scip_edges(&conn);
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert_eq!(edges[0].0, "s-main");
    assert_eq!(edges[0].1.as_deref(), Some("s-method"));
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn a_symbol_other_documents_define_binds_first_unless_rust_analyzer_reused_it() {
    let ws = temp_ws("duplicate-symbol-elsewhere");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    let partial = "scip-x pkg 1.0.0/Partial#helper().";
    let reused = "rust-analyzer cargo pkg 1.0.0 helper().";
    let mut util = proto::Document {
        relative_path: "pkg/util.py".to_string(),
        ..proto::Document::default()
    };
    let mut other = proto::Document {
        relative_path: "pkg/other.py".to_string(),
        ..proto::Document::default()
    };
    let mut app = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    for symbol in [partial, reused] {
        util.occurrences.push(occ(symbol, single_line(5, 0, 6), 1));
        other.occurrences.push(occ(symbol, single_line(1, 0, 6), 1));
    }
    app.occurrences.push(occ(partial, single_line(3, 0, 6), 0));
    app.occurrences.push(occ(reused, single_line(3, 10, 16), 0));
    let index_path = ws.join("duplicate-symbol-elsewhere.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![util, other, app],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    cairn_build::scip::importer::import_scip_file_opts(
        &conn,
        index_path.to_str().unwrap(),
        ws.to_str().unwrap(),
        false,
    )
    .expect("import");
    let edges = scip_edges(&conn);
    assert_eq!(edges.len(), 2, "{edges:?}");
    assert_eq!(
        (edges[0].1.as_deref(), edges[0].6.as_str()),
        (Some("s-helper"), "exact")
    );
    assert_eq!(
        (edges[1].1.as_deref(), edges[1].6.as_str()),
        (None, "unresolved")
    );
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn scheme_symbol_with_in_index_definition_is_unresolved_not_external() {
    let ws = temp_ws("scheme-def");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    // app.py references a scheme-prefixed symbol whose only definition site
    // sits in a document matching no workspace file: a workspace symbol that
    // failed to join, not a dependency.
    let symbol = "scip-x pkg 1.0.0/util.add().";
    let mut app = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    app.occurrences.push(occ(symbol, single_line(4, 0, 3), 0));
    let mut ghost = proto::Document {
        relative_path: "pkg/ghost.py".to_string(),
        ..proto::Document::default()
    };
    ghost.occurrences.push(occ(symbol, single_line(1, 0, 3), 1));
    let index_path = ws.join("scheme-def.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![app, ghost],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    assert_eq!(record.skipped_documents, 1);
    assert_eq!(record.unresolved, 1);
    assert_eq!(record.external, 0);
    let edges = scip_edges(&conn);
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert_eq!(edges[0].1, None);
    assert_eq!(edges[0].6, "unresolved");
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn committed_index_overlays_without_the_stale_guard() {
    let ws = temp_ws("committed");
    let repo_id = discovered_repo_id(&ws);
    fs::write(
        ws.join("cairn.json"),
        r#"{"scip": {"indexes": {"python": "index.scip"}}}"#,
    )
    .expect("config");
    fs::copy(fixture_path("sample.scip"), ws.join("index.scip")).expect("committed index");
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    // A checked-out file is newer than the committed index; committed
    // indexes are trusted regardless of checkout-order mtimes.
    conn.execute(
        "UPDATE files SET mtime = ? WHERE id = 'f-app'",
        [future_mtime(100.0)],
    )
    .expect("bump mtime");

    let report = cairn_build::builder::apply_scip_overlay(
        &conn,
        ws.to_str().unwrap(),
        std::slice::from_ref(&repo_id),
        false,
        &mut |_| {},
    )
    .expect("overlay report");
    assert_eq!(report.edges, 7);
    assert_eq!(report.stale_files, 0);
    assert_eq!(scip_edges(&conn).len(), 7);
    let _ = fs::remove_dir_all(&ws);
}

/// What the overlay left of a store index that was older than one of the indexed files.
#[cfg(unix)]
struct StaleStoreRun {
    report: cairn_build::builder::ScipReport,
    logged: String,
    scip_edges: usize,
    store_index: Option<Vec<u8>>,
    stale_bytes: Vec<u8>,
    fresh_bytes: Vec<u8>,
}

/// The one file the store index covers is older than it, so only another file makes it stale.
#[cfg(unix)]
fn overlay_with_stale_store_index(opt_in: &str) -> StaleStoreRun {
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let ws = temp_ws("store-regen");
    let repo_id = discovered_repo_id(&ws);
    // The index the configured command installs into the store slot.
    let mut fresh = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    fresh.symbols.push(proto::SymbolInformation {
        symbol: "scip-fixture a 1.0.0/a( f).".to_string(),
        kind: 17,
        ..proto::SymbolInformation::default()
    });
    fresh.occurrences.push(occ(
        "scip-fixture a 1.0.0/a( f).",
        single_line(4, 10, 16),
        1,
    ));
    fresh.occurrences.push(occ(
        "scip-fixture a 1.0.0/a( f).",
        single_line(4, 20, 24),
        0,
    ));
    let stale_bytes = proto::Index {
        documents: vec![proto::Document {
            language: "python".to_string(),
            ..fresh.clone()
        }],
        ..proto::Index::default()
    }
    .encode_to_vec();
    let fresh_path = ws.join("fresh.scip");
    let fresh_bytes = proto::Index {
        documents: vec![fresh],
        ..proto::Index::default()
    }
    .encode_to_vec();
    fs::write(&fresh_path, &fresh_bytes).expect("write fresh index");

    // Register the workspace in an isolated cairn home.
    let home = ws.join("cairn-home");
    let canonical = fs::canonicalize(&ws).expect("canonical ws");
    fs::create_dir_all(&home).expect("home dir");
    fs::write(
        home.join("workspaces.json"),
        format!(r#"{{"{}": "0123456789abcdef"}}"#, canonical.display()),
    )
    .expect("registry");
    let config = serde_json::json!({
        "scip": {
            "generated": {"python": true},
            "commands": {"python": ["cp", fresh_path.to_string_lossy(), "$out"]},
        }
    });
    fs::write(ws.join("cairn.json"), config.to_string()).expect("config");
    let saved_home = std::env::var_os("CAIRN_HOME");
    let saved_commands = std::env::var_os("CAIRN_SCIP_COMMANDS");
    // SAFETY: ENV_LOCK serializes env-mutating tests; restored before returning.
    unsafe {
        std::env::set_var("CAIRN_HOME", &home);
        std::env::set_var("CAIRN_SCIP_COMMANDS", opt_in);
    }

    let store_index = home
        .join("0123456789abcdef")
        .join("scip")
        .join("python.scip");
    fs::create_dir_all(store_index.parent().expect("parent")).expect("store scip dir");
    fs::write(&store_index, &stale_bytes).expect("seed store index");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(200);
    std::fs::File::options()
        .write(true)
        .open(&store_index)
        .expect("open store index")
        .set_times(std::fs::FileTimes::new().set_modified(old))
        .expect("backdate mtime");

    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);
    let file_mtime = future_mtime(-100.0);
    conn.execute("UPDATE files SET mtime = ?", [file_mtime])
        .expect("set file mtimes");
    conn.execute(
        "UPDATE files SET mtime = ? WHERE id = 'f-app'",
        [future_mtime(-300.0)],
    )
    .expect("backdate the covered file");

    let mut lines: Vec<String> = Vec::new();
    let report = cairn_build::builder::apply_scip_overlay(
        &conn,
        ws.to_str().unwrap(),
        std::slice::from_ref(&repo_id),
        true,
        &mut |line| lines.push(line.to_string()),
    )
    .expect("overlay report");

    let run = StaleStoreRun {
        report,
        logged: lines.join("\n"),
        scip_edges: scip_edges(&conn).len(),
        store_index: fs::read(&store_index).ok(),
        stale_bytes,
        fresh_bytes,
    };

    // SAFETY: still holding ENV_LOCK.
    unsafe {
        match saved_home {
            Some(v) => std::env::set_var("CAIRN_HOME", v),
            None => std::env::remove_var("CAIRN_HOME"),
        }
        match saved_commands {
            Some(v) => std::env::set_var("CAIRN_SCIP_COMMANDS", v),
            None => std::env::remove_var("CAIRN_SCIP_COMMANDS"),
        }
    }
    let _ = fs::remove_dir_all(&ws);
    run
}

#[test]
#[cfg(unix)]
fn stale_store_index_is_regenerated_by_the_overlay() {
    let run = overlay_with_stale_store_index("1");

    assert_eq!(
        run.store_index.expect("regenerated store index"),
        run.fresh_bytes,
        "the stale store index must be rebuilt from the configured command"
    );
    assert_eq!(run.report.edges, 1);
    assert_eq!(run.report.stale_files, 0);
    assert_eq!(run.scip_edges, 1);
}

#[test]
#[cfg(unix)]
fn stale_store_index_is_kept_and_used_without_the_opt_in() {
    let run = overlay_with_stale_store_index("");

    assert!(
        run.store_index.as_ref() == Some(&run.stale_bytes),
        "the store index must stay as it was: {}",
        run.logged
    );
    assert_eq!(run.report.edges, 1, "{}", run.logged);
    assert_eq!(run.scip_edges, 1);
    assert!(
        run.logged.contains("CAIRN_SCIP_COMMANDS=1"),
        "{}",
        run.logged
    );
}

#[test]
fn module_level_occurrences_attach_to_module_symbol_without_anomaly() {
    let ws = temp_ws("module-fallback");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    conn.execute_batch(&format!(
        "INSERT INTO repos (id, name, path) VALUES ('{repo_id}', '{repo_id}', '.');
         INSERT INTO files (id, repo_id, path, language, line_count) VALUES
             ('f-util', '{repo_id}', 'pkg/util.py', 'python', 4),
             ('f-app',  '{repo_id}', 'pkg/app.py',  'python', 10);
         INSERT INTO symbols (id, file_id, name, kind, line_start, line_end, column_start, column_end) VALUES
             ('s-util-mod', 'f-util', 'util', 'module',   1, 1, 0, 0),
             ('s-add',      'f-util', 'add',  'function', 2, 3, 0, 100),
             ('s-app-mod',  'f-app',  'app',  'module',   1, 1, 0, 0),
             ('s-main',     'f-app',  'main', 'function', 4, 6, 0, 100);"
    ))
    .expect("seed graph");

    let add_sym = "scip-python pypi util 1.0.0/pkg/util.py/add().";
    // Defined at util.py's module level, outside every declared function.
    let limit_sym = "scip-python pypi util 1.0.0/pkg/util.py/limit.";
    let mut util = proto::Document {
        relative_path: "pkg/util.py".to_string(),
        ..proto::Document::default()
    };
    util.symbols.push(proto::SymbolInformation {
        symbol: add_sym.to_string(),
        kind: 17,
        ..proto::SymbolInformation::default()
    });
    util.occurrences.push(occ(add_sym, single_line(1, 4, 7), 1));
    util.occurrences
        .push(occ(limit_sym, single_line(3, 0, 5), 1));

    // Three module-level references, one in-function call and one in-function
    // reference to the module-level definition.
    let mut app = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    app.occurrences.push(occ(add_sym, single_line(1, 0, 3), 0));
    app.occurrences.push(occ(add_sym, single_line(2, 0, 3), 0));
    app.occurrences.push(occ(add_sym, single_line(4, 4, 7), 0));
    app.occurrences
        .push(occ(limit_sym, single_line(4, 10, 15), 0));
    app.occurrences.push(occ(add_sym, single_line(7, 0, 3), 0));

    let index_path = ws.join("module.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![util, app],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    assert_eq!(record.join_anomalies, 0);
    assert_eq!(record.edges, 5);
    assert_eq!(record.exact, 5);
    // (source, target, kind, 1-based line), ordered by line then column.
    let edges = scip_edges(&conn);
    let outline: Vec<(&str, &str, &str, i64)> = edges
        .iter()
        .map(|e| {
            (
                e.0.as_str(),
                e.1.as_deref().unwrap_or(""),
                e.3.as_str(),
                e.4,
            )
        })
        .collect();
    assert_eq!(
        outline,
        vec![
            ("s-app-mod", "s-add", "calls", 2),
            ("s-app-mod", "s-add", "calls", 3),
            ("s-main", "s-add", "calls", 5),
            ("s-main", "s-util-mod", "references", 5),
            ("s-app-mod", "s-add", "calls", 8),
        ]
    );
    assert!(skip_rows(&conn).is_empty(), "{:?}", skip_rows(&conn));

    // Occurrences past line_count still fail to join and trigger the anomaly guard.
    let mut shifted = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    shifted
        .occurrences
        .push(occ(add_sym, single_line(4, 4, 7), 0));
    shifted
        .occurrences
        .push(occ(add_sym, single_line(20, 0, 3), 0));
    shifted
        .occurrences
        .push(occ(add_sym, single_line(21, 0, 3), 0));
    shifted
        .occurrences
        .push(occ(add_sym, single_line(22, 0, 3), 0));
    let shifted_path = ws.join("shifted.scip");
    fs::write(
        &shifted_path,
        proto::Index {
            documents: vec![shifted],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write shifted index");

    let shifted_record =
        import_scip_file(&conn, shifted_path.to_str().unwrap(), ws.to_str().unwrap())
            .expect("import shifted");
    assert_eq!(shifted_record.join_anomalies, 1);
    assert_eq!(shifted_record.edges, 0);
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn callable_symbol_kinds_and_descriptors_classify_as_calls() {
    use proto::symbol_information::Kind;

    let ws = temp_ws("callable-kinds");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);

    let callable_kinds: &[Kind] = &[
        Kind::Constructor,
        Kind::Function,
        Kind::Macro,
        Kind::Method,
        Kind::Operator,
        Kind::AbstractMethod,
        Kind::MethodSpecification,
        Kind::ProtocolMethod,
        Kind::PureVirtualMethod,
        Kind::TraitMethod,
        Kind::TypeClassMethod,
        Kind::MethodAlias,
        Kind::SingletonMethod,
        Kind::StaticMethod,
        Kind::Delegate,
        Kind::Extension,
        Kind::Getter,
        Kind::Setter,
        Kind::Subscript,
    ];

    let mut doc = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    let mut external_symbols = Vec::new();
    let mut col = 0i32;

    for kind in callable_kinds {
        let sym = format!("scip-test pkg 1.0.0/sym_{}.", *kind as i32);
        external_symbols.push(proto::SymbolInformation {
            symbol: sym.clone(),
            kind: *kind as i32,
            ..proto::SymbolInformation::default()
        });
        doc.occurrences
            .push(occ(&sym, single_line(4, col, col + 1), 0));
        col += 1;
    }

    // Unlisted callable symbols classified from descriptor or occurrence syntax kind.
    doc.occurrences.push(occ(
        "scip-java maven x 1.0.0 com/example/Foo#bar(+1).",
        single_line(4, col, col + 1),
        0,
    ));
    col += 1;
    doc.occurrences.push(occ(
        "rust-analyzer cargo core 1.0.0 macros/assert!",
        single_line(4, col, col + 1),
        0,
    ));
    col += 1;
    let mut fn_syntax = occ(
        "scip-test pkg 1.0.0/syntax_fn.",
        single_line(4, col, col + 1),
        0,
    );
    fn_syntax.syntax_kind = proto::SyntaxKind::IdentifierFunction as i32;
    doc.occurrences.push(fn_syntax);
    col += 1;

    // An unspecified kind falls through to the descriptor shape.
    for (name, descriptor) in [("unspecified_fn", "()"), ("unspecified_term", "")] {
        let sym = format!("scip-test pkg 1.0.0/{name}{descriptor}.");
        external_symbols.push(proto::SymbolInformation {
            symbol: sym.clone(),
            kind: Kind::UnspecifiedKind as i32,
            ..proto::SymbolInformation::default()
        });
        doc.occurrences
            .push(occ(&sym, single_line(4, col, col + 1), 0));
        col += 1;
    }

    // Non-callable kinds must remain references.
    for kind in [Kind::Class, Kind::Field] {
        let sym = format!("scip-test pkg 1.0.0/noncall_{}.", kind as i32);
        external_symbols.push(proto::SymbolInformation {
            symbol: sym.clone(),
            kind: kind as i32,
            ..proto::SymbolInformation::default()
        });
        doc.occurrences
            .push(occ(&sym, single_line(4, col, col + 1), 0));
        col += 1;
    }

    let index_path = ws.join("kinds.scip");
    fs::write(
        &index_path,
        proto::Index {
            documents: vec![doc],
            external_symbols,
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write index");

    let record = import_scip_file(&conn, index_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("import");
    // Callable kinds, the java method, the rust macro, the function syntax kind
    // and the unspecified-kind method descriptor.
    let expected_calls = callable_kinds.len() + 4;
    assert_eq!(record.calls, expected_calls);
    assert_eq!(record.references, 3);
    let edges = scip_edges(&conn);
    assert_eq!(edges.len(), expected_calls + 3);
    for edge in &edges[..expected_calls] {
        assert_eq!(edge.3, "calls", "expected calls for {edge:?}");
    }
    for edge in &edges[expected_calls..] {
        assert_eq!(edge.3, "references", "expected references for {edge:?}");
    }
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn successful_reimport_clears_prior_join_anomaly_skip_row() {
    let ws = temp_ws("clear-anomaly");
    let repo_id = discovered_repo_id(&ws);
    let conn = open_store(&ws);
    seed_graph(&conn, &repo_id);

    // First import: anomalous yield (1/4) records a join-anomaly skip row.
    let mut bad_doc = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    bad_doc
        .occurrences
        .push(occ("local app.py:4:1-4:2", single_line(4, 0, 4), 0));
    bad_doc
        .occurrences
        .push(occ("scip-x ghost a 1.0.0/a().", single_line(20, 0, 4), 0));
    bad_doc
        .occurrences
        .push(occ("scip-x ghost a 1.0.0/b().", single_line(21, 0, 4), 0));
    bad_doc
        .occurrences
        .push(occ("scip-x ghost a 1.0.0/c().", single_line(22, 0, 4), 0));
    let bad_path = ws.join("bad.scip");
    fs::write(
        &bad_path,
        proto::Index {
            documents: vec![bad_doc],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write bad index");

    let first = import_scip_file(&conn, bad_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("first import");
    assert_eq!(first.join_anomalies, 1);
    assert_eq!(
        skip_rows(&conn),
        vec![(
            repo_id.clone(),
            "pkg/app.py".to_string(),
            "scip_join_anomaly".to_string()
        )]
    );

    // Second import: valid overlay for pkg/app.py clears the stale anomaly skip row.
    let second = import_scip_file(
        &conn,
        fixture_path("sample.scip").to_str().unwrap(),
        ws.to_str().unwrap(),
    )
    .expect("second import");
    assert_eq!(second.join_anomalies, 0);
    assert_eq!(second.edges, 7);
    let anomaly_row = (
        repo_id.clone(),
        "pkg/app.py".to_string(),
        "scip_join_anomaly".to_string(),
    );
    assert!(
        skip_rows(&conn).is_empty(),
        "stale join-anomaly row survived: {:?}",
        skip_rows(&conn)
    );

    // A document left with nothing but definitions is a clean (empty) verdict
    // for the file: it retires the anomaly row and keeps the earlier overlay.
    import_scip_file(&conn, bad_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("re-import bad index");
    assert_eq!(skip_rows(&conn), vec![anomaly_row.clone()]);
    let mut definitions_only = proto::Document {
        relative_path: "pkg/app.py".to_string(),
        ..proto::Document::default()
    };
    definitions_only.occurrences.push(occ(
        "scip-python pypi app 1.0.0/pkg/app.py/main( f).",
        single_line(3, 4, 8),
        1,
    ));
    let quiet_path = ws.join("quiet.scip");
    fs::write(
        &quiet_path,
        proto::Index {
            documents: vec![definitions_only],
            ..proto::Index::default()
        }
        .encode_to_vec(),
    )
    .expect("write quiet index");
    let quiet = import_scip_file(&conn, quiet_path.to_str().unwrap(), ws.to_str().unwrap())
        .expect("quiet import");
    assert_eq!(quiet.join_anomalies, 0);
    assert_eq!(quiet.edges, 0);
    assert!(skip_rows(&conn).is_empty(), "{:?}", skip_rows(&conn));
    assert_eq!(scip_edges(&conn).len(), 7);
    let _ = fs::remove_dir_all(&ws);
}
