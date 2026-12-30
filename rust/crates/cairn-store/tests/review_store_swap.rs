// F1
//! Store contracts at the crate boundary: what a full build's staged swap
//! keeps, and which files the store openers refuse.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use cairn_store::schema::{open_existing, open_initialized};
use cairn_store::swap::{install_staged, staging_path};

type Opener = fn(&Path) -> Result<Connection, rusqlite::Error>;

/// A fresh directory named after `tag` under the temp dir.
fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "cairn-review-store-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn staged_swap_keeps_user_authored_state_and_leaves_an_older_dataflow_table_behind() {
    let dir = temp_dir("state");
    let db = dir.join("store.kg");
    let staged = staging_path(&db);
    {
        let live = open_initialized(&db).expect("live store");
        live.execute_batch(
            "INSERT INTO memory_validity VALUES ('concept-1', '2020-01-01', NULL, NULL);
             INSERT INTO memory_refs (id, memory_path, session_id, referenced_at)
                 VALUES ('ref-1', 'memory/tribal/a', 'session-1', '2020-01-01');
             INSERT INTO knowledge_edges VALUES ('doc-1', 'doc-2', 'related', 'wiki', NULL, 1.0);
             CREATE TABLE dataflow (symbol TEXT, repo TEXT);
             INSERT INTO dataflow VALUES ('foo', 'repo');
             INSERT INTO build_runs (kind, started_at) VALUES ('build', 1.0);",
        )
        .expect("state rows");
    }
    open_initialized(&staged).expect("staged store");

    install_staged(&staged, &db).expect("install the staged store");

    assert!(!staged.exists(), "the staged file took the live name");
    let live = open_existing(&db).expect("swapped store");
    for table in [
        "memory_validity",
        "memory_refs",
        "knowledge_edges",
        "build_runs",
    ] {
        let kept: i64 = live
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .expect("row count");
        assert_eq!(kept, 1, "{table} must survive the full build");
    }
    let dataflow: i64 = live
        .query_row(
            "SELECT (SELECT COUNT(*) FROM sqlite_master WHERE name = 'dataflow')
                  + (SELECT COUNT(*) FROM closure_state WHERE key = 'dataflow_stale')",
            [],
            |r| r.get(0),
        )
        .expect("dataflow leftovers");
    assert_eq!(dataflow, 0, "neither the table nor its stale marker");
    drop(live);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn staged_swap_drops_code_vectors_and_keeps_the_knowledge_side_vectors() {
    let dir = temp_dir("vectors");
    let db = dir.join("store.kg");
    let staged = staging_path(&db);
    let same_code = "INSERT INTO repos (id, name, path) VALUES ('repo', 'repo', '.');
        INSERT INTO files (id, repo_id, path, language, hash)
            VALUES ('f', 'repo', 'a.js', 'javascript', 'h');
        INSERT INTO symbols (id, file_id, name, kind, line_start)
            VALUES ('s', 'f', 'n', 'function', 1);";
    {
        let live = open_initialized(&db).expect("live store");
        live.execute_batch(same_code).expect("live code");
        live.execute_batch(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk)
                 VALUES ('s', 'm', 2, x'0000803f0000003f', 'n');
             INSERT INTO embeddings_mv (symbol_id, model, vector_kind, dim, vec, chunk)
                 VALUES ('s', 'm', 'name', 2, x'0000803f0000003f', 'n');
             INSERT INTO knowledge_embeddings (doc_id, chunk_index, model, dim, vec, chunk)
                 VALUES ('doc-1', 0, 'm', 2, x'0000803f0000003f', 'text');
             INSERT INTO document_embeddings (doc_id, passage_index, model, dim, vec, split_ver)
                 VALUES ('wiki/documents/doc-1', 0, 'm', 2, x'0000803f0000003f', 1);
             INSERT INTO memory_embeddings (doc_id, chunk_index, model, dim, vec, chunk)
                 VALUES ('memory/tribal/a', 0, 'm', 2, x'0000803f0000003f', 'text');",
        )
        .expect("vectors");
    }
    open_initialized(&staged)
        .expect("staged store")
        .execute_batch(same_code)
        .expect("staged code");

    install_staged(&staged, &db).expect("install the staged store");

    let live = open_existing(&db).expect("swapped store");
    for (table, expected) in [
        ("embeddings", 0),
        ("embeddings_mv", 0),
        ("knowledge_embeddings", 1),
        ("document_embeddings", 1),
        ("memory_embeddings", 1),
    ] {
        let held: i64 = live
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .expect("row count");
        assert_eq!(held, expected, "{table} rows after the full build");
    }
    drop(live);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_is_no_store_is_refused_and_left_untouched() {
    let dir = temp_dir("foreign");
    let foreign = dir.join("foreign.sqlite");
    {
        let conn = Connection::open(&foreign).expect("foreign database");
        conn.execute_batch(
            "CREATE TABLE stuff (id INTEGER PRIMARY KEY, note TEXT);
             INSERT INTO stuff (note) VALUES ('kept');",
        )
        .expect("foreign schema");
    }
    let text = dir.join("notes.txt");
    std::fs::write(&text, b"not a database at all").expect("text file");
    let openers: [Opener; 2] = [open_initialized, open_existing];

    for path in [&foreign, &text] {
        let before = std::fs::read(path).expect("bytes before");
        for open in openers {
            let err = open(path).expect_err("a file that is no store must be refused");
            if path == &foreign {
                assert!(err.to_string().contains("not a cairn store"), "{err}");
            }
            assert_eq!(
                std::fs::read(path).expect("bytes after"),
                before,
                "{} must not be written",
                path.display()
            );
            for sidecar in ["-wal", "-shm"] {
                let sidecar = PathBuf::from(format!("{}{sidecar}", path.display()));
                assert!(
                    !sidecar.exists(),
                    "{} must not be left behind",
                    sidecar.display()
                );
            }
        }
    }
    let conn = Connection::open(&foreign).expect("foreign database again");
    let tables: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .expect("tables");
        stmt.query_map([], |r| r.get::<_, String>(0))
            .expect("rows")
            .map(|name| name.expect("name"))
            .collect()
    };
    assert_eq!(tables, ["stuff"]);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}
