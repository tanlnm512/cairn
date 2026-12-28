// F1
//! Incremental reindex, scan eligibility, drift detection, and code-vector contracts.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cairn_build::builder::build_graph;
use cairn_build::embeddings::{embed_knowledge, embed_memory, reap_orphaned_memory_embeddings};
use cairn_build::incremental::{
    detect_changed, detect_changed_result, incremental_update, probe_changed, reindex_paths,
    repair_changed,
};
use cairn_query::tools_km::{Bundle, Concept};
use cairn_store::schema::open_initialized;

mod common;
use common::{EmbedEnv, temp_root};

// --- harness --------------------------------------------------------------------

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, contents).expect("write fixture");
}

const A_PY: &str = "def alpha():\n    return 1\n\n\ndef alpha_two():\n    return alpha()\n";
const A_PY_EDITED: &str = "def alpha():\n    return 11\n\n\ndef alpha_two():\n    return alpha()\n";
const B_PY: &str = "def beta():\n    return 2\n";
const HASH_STAMP: &str = "hash-256-v1";

/// A single-repo workspace holding `a.py` and `b.py`, built into `store.kg`.
fn built_workspace(tag: &str) -> (PathBuf, PathBuf) {
    let dir = temp_root(tag);
    fs::create_dir_all(dir.join(".git")).expect("git marker");
    write(&dir.join("a.py"), A_PY);
    write(&dir.join("b.py"), B_PY);
    let db = dir.join("store.kg");
    build_graph(
        dir.to_str().expect("ws"),
        db.to_str().expect("db"),
        None,
        Some(1),
    )
    .expect("build");
    (dir, db)
}

fn ws(dir: &Path) -> String {
    dir.to_str().expect("ws").to_string()
}

fn path_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn scalar(db: &Path, sql: &str) -> i64 {
    let conn = open_initialized(db).expect("open store");
    let value = conn.query_row(sql, [], |r| r.get(0)).expect("scalar");
    conn.close().expect("close");
    value
}

fn rows(db: &Path, sql: &str) -> Vec<String> {
    let conn = open_initialized(db).expect("open store");
    let out = conn
        .prepare(sql)
        .expect("prepare")
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query")
        .map(|r| r.expect("row"))
        .collect();
    conn.close().expect("close");
    out
}

/// Symbols of `a.py`: `alpha`, `alpha_two`, and the module row.
const SYMBOLS_IN_A: usize = 3;

/// One vector per symbol in each code table, under `model`.
fn seed_code_vectors(db: &Path, model: &str) {
    let conn = open_initialized(db).expect("open store");
    conn.execute_batch(&format!(
        "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk)
             SELECT id, '{model}', 1, X'3F800000', 'x' FROM symbols;
         INSERT INTO embeddings_mv (symbol_id, model, vector_kind, dim, vec, chunk)
             SELECT id, '{model}', 'name', 1, X'3F800000', 'x' FROM symbols;"
    ))
    .expect("seed vectors");
    conn.close().expect("close");
}

/// Rows of both code vector tables that belong to the symbols of `file`.
fn code_vectors_of(db: &Path, file: &str) -> i64 {
    scalar(
        db,
        &format!(
            "SELECT COUNT(*) FROM (SELECT symbol_id FROM embeddings UNION ALL \
             SELECT symbol_id FROM embeddings_mv) v JOIN symbols s ON s.id = v.symbol_id \
             JOIN files f ON f.id = s.file_id WHERE f.path = '{file}'"
        ),
    )
}

const DEBT_EVENTS: &str = "SELECT COUNT(*) FROM events WHERE name = 'embed_debt'";

/// A loopback OpenAI-compatible embeddings server: `GET /models` lists
/// `bge-m3` and every `/embeddings` body is mapped by `answer` to a reply;
/// `requests` counts every request it took.
struct FakeServer {
    base: String,
    requests: Arc<AtomicUsize>,
}

fn spawn_embed_server(
    answer: impl Fn(&serde_json::Value) -> (u16, serde_json::Value) + Send + 'static,
) -> FakeServer {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let base = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().expect("addr").port()
    );
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            counted.fetch_add(1, Ordering::SeqCst);
            let (method, body) = read_request(&stream);
            let (status, payload) = if method == "GET" {
                (200, serde_json::json!({ "data": [{ "id": "bge-m3" }] }))
            } else {
                answer(&serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null))
            };
            let payload = payload.to_string();
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n \
                 Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
        }
    });
    FakeServer { base, requests }
}

impl FakeServer {
    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

fn read_request(mut stream: &std::net::TcpStream) -> (String, Vec<u8>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 65536];
    let header_end = loop {
        let n = stream.read(&mut buf).expect("read");
        if n == 0 {
            break None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(at);
        }
    };
    let Some(header_end) = header_end else {
        return (String::new(), Vec::new());
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let method = head
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    let length: usize = head
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse().expect("length"))
        })
        .unwrap_or(0);
    let mut body = raw[header_end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut buf).expect("read body");
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    (method, body)
}

/// The request's input texts, in order.
fn inputs_of(body: &serde_json::Value) -> Vec<String> {
    body["input"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// One distinct 4-float vector per input, in request order.
fn vectors(count: usize) -> (u16, serde_json::Value) {
    let data: Vec<serde_json::Value> = (0..count)
        .map(|i| serde_json::json!({ "index": i, "embedding": [0.1, 0.25, 0.5, 1.0] }))
        .collect();
    (200, serde_json::json!({ "data": data }))
}

/// A knowledge or memory document for the bundle at `dir/.knowledge`.
fn concept(type_: &str, cid: &str, title: &str, body: &str) -> Concept {
    Concept {
        type_: type_.into(),
        title: Some(title.into()),
        concept_id: cid.into(),
        body: body.into(),
        ..Default::default()
    }
}

/// A bundle with a store beside it; both live under `dir`.
struct Concepts<'a>(&'a Bundle);

impl cairn_build::embeddings::ConceptSource for Concepts<'_> {
    fn list(&self, prefix: &str) -> Vec<String> {
        self.0.list_concepts(Some(prefix))
    }

    fn read(&self, concept_id: &str) -> Option<cairn_build::embeddings::ConceptText> {
        let concept = self.0.read_concept(concept_id).ok()?;
        Some(cairn_build::embeddings::ConceptText {
            title: concept.title,
            description: concept.description,
            body: concept.body,
        })
    }

    fn exists(&self, concept_id: &str) -> Option<bool> {
        Some(self.0.concept_file(concept_id).ok()?.exists())
    }
}

fn bundle_with_store(dir: &Path, area: &str) -> (Bundle, rusqlite::Connection) {
    let root = dir.join(".knowledge");
    fs::create_dir_all(root.join(area)).expect("bundle");
    let conn = open_initialized(&dir.join("store.kg")).expect("open store");
    (Bundle::new(&root), conn)
}

// --- code vectors across reindex entry points --------------------------------------

/// `update` and the read path's repair drop the vectors of the files they replace, contact no
/// embedding server and record no debt.
#[test]
fn reindexing_drops_code_vectors_without_contacting_a_server() {
    let (dir, db) = built_workspace("no-code-embed");
    let server = spawn_embed_server(|body| vectors(inputs_of(body).len()));
    let _env = EmbedEnv::server(&server.base);
    seed_code_vectors(
        &db,
        &cairn_build::embeddings::current_model().expect("model"),
    );
    let requests_before = server.requests();
    let kept = code_vectors_of(&db, "b.py");
    assert!(code_vectors_of(&db, "a.py") > 0 && kept > 0, "fixture");

    write(&dir.join("a.py"), A_PY_EDITED);
    let summary =
        incremental_update(&ws(&dir), db.to_str().expect("db"), None, None).expect("update");
    assert_eq!(summary.files_reindexed, 1, "{:?}", summary.errors);
    assert!(summary.fatal.is_empty(), "{:?}", summary.fatal);
    assert_eq!(
        (code_vectors_of(&db, "a.py"), code_vectors_of(&db, "b.py")),
        (0, kept)
    );

    write(&dir.join("b.py"), "def beta():\n    return 22\n");
    let mut conn = open_initialized(&db).expect("open store");
    let drifted = detect_changed(&conn, &ws(&dir));
    assert_eq!(drifted.len(), 1, "{drifted:?}");
    repair_changed(&mut conn, &ws(&dir), &drifted, true).expect("repair");
    conn.close().expect("close");
    assert_eq!(code_vectors_of(&db, "b.py"), 0);

    assert_eq!(server.requests(), requests_before);
    assert_eq!(scalar(&db, DEBT_EVENTS), 0);
    let _ = fs::remove_dir_all(&dir);
}

// --- incremental graft hygiene ------------------------------------------------------

/// The scan's eligibility rules apply to incremental candidates: an excluded
/// file never enters the graph and a tracked one leaves it.
#[test]
fn reindex_leaves_scanner_excluded_files_out_of_the_graph() {
    let (dir, db) = built_workspace("excluded");
    let mut conn = open_initialized(&db).expect("open store");
    let excluded = dir.join("ex").join("x.py");
    let skipped_dir = dir.join("build").join("z.py");
    write(&excluded, "def ex():\n    return 1\n");
    write(&skipped_dir, "def z():\n    return 3\n");
    let files_of = |path: &str| {
        scalar(
            &db,
            &format!("SELECT COUNT(*) FROM files WHERE path = '{path}'"),
        )
    };

    // Tracked before the rule existed, so the rule must now evict it.
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&excluded)]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!(files_of("ex/x.py"), 1, "fixture: the file is in the graph");

    write(&dir.join("cairn.json"), r#"{"exclude": ["ex/"]}"#);
    let result = reindex_paths(
        &mut conn,
        &ws(&dir),
        &[path_of(&excluded), path_of(&skipped_dir)],
    );
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!(
        files_of("ex/x.py"),
        0,
        "a config-excluded file leaves the graph"
    );
    assert_eq!(
        files_of("build/z.py"),
        0,
        "a file under a default skip dir is not indexed"
    );
    assert_eq!(
        scalar(&db, "SELECT COUNT(*) FROM symbols WHERE name = 'ex'"),
        0
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// A refused file the graph never held is skipped, not deleted; a tracked one
/// is deleted only because a row was removed.
#[test]
fn a_refused_untracked_file_is_skipped_not_deleted() {
    let (dir, db) = built_workspace("skipped-excluded");
    let excluded = dir.join("ex").join("x.py");
    write(&excluded, "def x():\n    return 1\n");
    let path = path_of(&excluded);
    let mut conn = open_initialized(&db).expect("open store");

    write(&dir.join("cairn.json"), r#"{"exclude": ["ex/"]}"#);
    let result = reindex_paths(&mut conn, &ws(&dir), &[path.clone(), path.clone()]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!(
        (result.reindexed, result.deleted),
        (0, 0),
        "nothing was in the graph to delete: {result:?}"
    );
    assert_eq!(
        result.skipped_excluded,
        std::slice::from_ref(&path),
        "a path is named once"
    );

    // Admitted by the rules the file is indexed; refused again it is evicted.
    write(&dir.join("cairn.json"), "{}");
    let result = reindex_paths(&mut conn, &ws(&dir), std::slice::from_ref(&path));
    assert_eq!(result.reindexed, 1, "{result:?}");
    assert!(result.skipped_excluded.is_empty());
    write(&dir.join("cairn.json"), r#"{"exclude": ["ex/"]}"#);
    let result = reindex_paths(&mut conn, &ws(&dir), std::slice::from_ref(&path));
    assert_eq!(result.deleted, 1, "{result:?}");
    assert!(
        result.skipped_excluded.is_empty(),
        "an evicted file is a deletion, not a skip: {result:?}"
    );
    assert_eq!(
        scalar(&db, "SELECT COUNT(*) FROM files WHERE path = 'ex/x.py'"),
        0
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// An unchanged file is not re-grafted: same symbol ids, and its rows stay.
#[test]
fn reindex_of_an_unchanged_file_keeps_ids_and_vectors() {
    let (dir, db) = built_workspace("unchanged");
    seed_code_vectors(&db, HASH_STAMP);
    let ids_sql = "SELECT s.id FROM symbols s JOIN files f ON s.file_id = f.id \
                   WHERE f.path = 'a.py' ORDER BY s.id";
    let ids_before = rows(&db, ids_sql);
    assert_eq!(ids_before.len(), SYMBOLS_IN_A);
    let vecs_before = code_vectors_of(&db, "a.py");

    let mut conn = open_initialized(&db).expect("open store");
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&dir.join("a.py"))]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!((result.reindexed, result.deleted), (0, 0));
    conn.close().expect("close");
    assert_eq!(rows(&db, ids_sql), ids_before, "symbol ids are stable");
    assert_eq!(code_vectors_of(&db, "a.py"), vecs_before);
    let _ = fs::remove_dir_all(&dir);
}

/// A store-level fault lands in `fatal`, never among the per-file errors, and
/// the read path fails on it.
#[test]
fn a_store_level_fault_is_fatal_not_a_per_file_error() {
    let (dir, db) = built_workspace("fatal");
    write(&dir.join("a.py"), A_PY_EDITED);
    let mut conn = open_initialized(&db).expect("open store");
    // The delete leg writes the embeddings table; without it the store is broken.
    conn.execute_batch("DROP TABLE embeddings")
        .expect("break the store");

    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&dir.join("a.py"))]);
    assert!(!result.fatal.is_empty(), "{result:?}");
    assert!(
        result.errors.is_empty(),
        "a store fault is not a per-file failure: {result:?}"
    );

    let drifted = detect_changed(&conn, &ws(&dir));
    assert_eq!(drifted.len(), 1, "{drifted:?}");
    let err = repair_changed(&mut conn, &ws(&dir), &drifted, true).expect_err("broken store");
    assert!(err.starts_with("graph refresh failed:"), "{err}");
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// An unreadable file is a per-file failure: reported under `errors`, never
/// `fatal`, and the read keeps serving the rest of the graph.
#[test]
#[cfg(unix)]
fn an_unreadable_file_is_a_per_file_error() {
    let dir = temp_root("unreadable");
    fs::create_dir_all(dir.join(".git")).expect("git marker");
    write(&dir.join("a.py"), A_PY);
    let secret = dir.join("secret.py");
    write(&secret, "def hidden():\n    return 1\n");
    let db = dir.join("store.kg");
    build_graph(&ws(&dir), db.to_str().expect("db"), None, Some(1)).expect("build");
    // Stat drift is what brings the file into the repair.
    fs::OpenOptions::new()
        .read(true)
        .open(&secret)
        .expect("open")
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10))
        .expect("touch mtime");
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("chmod");
    }

    let mut conn = open_initialized(&db).expect("open store");
    let drifted = detect_changed(&conn, &ws(&dir));
    assert_eq!(drifted.len(), 1, "{drifted:?}");
    let repaired = repair_changed(&mut conn, &ws(&dir), &drifted, true)
        .expect("a bad file is not a failed read");
    assert_eq!(repaired, 0);
    // The file stays drift for the caller's banner; its rows roll back intact.
    assert_eq!(detect_changed(&conn, &ws(&dir)).len(), 1);
    assert_eq!(
        scalar(&db, "SELECT COUNT(*) FROM symbols WHERE name = 'hidden'"),
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM parse_errors WHERE file_path = 'secret.py'"
        ),
        1,
        "the failure is filed against the file"
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// Parse errors are filed per repository; reindexing one repo's `lib.py`
/// leaves the other repo's rows alone.
#[test]
fn parse_errors_of_another_repo_survive_a_reindex() {
    let dir = temp_root("parse-errors");
    for repo in ["alpha", "beta"] {
        fs::create_dir_all(dir.join(repo).join(".git")).expect("git marker");
        write(&dir.join(repo).join("lib.py"), "def lib():\n    return 1\n");
    }
    let db = dir.join("store.kg");
    build_graph(&ws(&dir), db.to_str().expect("db"), None, Some(1)).expect("build");
    let mut conn = open_initialized(&db).expect("open store");
    conn.execute(
        "INSERT INTO parse_errors (id, file_path, repo_id, error_message, timestamp) \
         VALUES ('pe-beta', 'lib.py', 'beta', 'boom', 't')",
        [],
    )
    .expect("seed parse error");

    let result = reindex_paths(
        &mut conn,
        &ws(&dir),
        &[path_of(&dir.join("alpha").join("lib.py"))],
    );
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    let kept: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM parse_errors WHERE repo_id = 'beta' AND file_path = 'lib.py'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    conn.close().expect("close");
    assert_eq!(kept, 1, "the other repo's parse errors survive");
    let _ = fs::remove_dir_all(&dir);
}

/// A configured SCIP overlay is re-applied over a re-grafted file.
#[test]
fn scip_overlay_is_reapplied_after_a_reindex() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/scip-indexing/covered");
    let dir = temp_root("scip-reapply");
    for entry in fs::read_dir(&fixture).expect("fixture") {
        let entry = entry.expect("entry");
        fs::copy(entry.path(), dir.join(entry.file_name())).expect("copy");
    }
    fs::create_dir_all(dir.join(".git")).expect("git marker");
    let db = dir.join("store.kg");
    build_graph(&ws(&dir), db.to_str().expect("db"), None, Some(1)).expect("build");
    let scip_edges = "SELECT COUNT(*) FROM edges e JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         WHERE f.path = 'in_index.py' AND e.source = 'scip' AND e.resolution = 'exact'";
    let built = scalar(&db, scip_edges);
    assert!(built > 0, "fixture: the build applies the overlay");

    let edited = dir.join("in_index.py");
    let mut text = fs::read_to_string(&edited).expect("read");
    text.push_str("\n# tweak\n");
    fs::write(&edited, text).expect("edit");
    let mut conn = open_initialized(&db).expect("open store");
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&edited)]);
    conn.close().expect("close");
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!(result.reindexed, 1);
    assert_eq!(
        scalar(&db, scip_edges),
        built,
        "the re-grafted file carries the overlay's edges again"
    );
    let _ = fs::remove_dir_all(&dir);
}

// --- build outcomes -------------------------------------------------------------

/// `build --repo` names the repository when the filter matches nothing.
#[test]
fn build_repo_that_matches_no_repository_is_an_error() {
    let dir = temp_root("unknown-repo");
    for repo in ["alpha", "beta"] {
        fs::create_dir_all(dir.join(repo).join(".git")).expect("git marker");
        write(&dir.join(repo).join("m.py"), "def m():\n    return 1\n");
    }
    let db = dir.join("store.kg");
    let err = build_graph(
        &ws(&dir),
        db.to_str().expect("db"),
        Some("no-such-repo"),
        Some(1),
    )
    .expect_err("unknown repo");
    assert!(err.contains("no-such-repo"), "{err}");

    // A single-repo workspace still resolves any filter to its root repository.
    let (single, single_db) = built_workspace("unknown-repo-single");
    build_graph(
        &ws(&single),
        single_db.to_str().expect("db"),
        Some("anything"),
        Some(1),
    )
    .expect("single-repo filter");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&single);
}

/// A full build with nothing to index builds nothing over a storeless
/// workspace and never replaces a store that already holds a graph.
#[test]
fn an_empty_full_build_never_replaces_a_populated_store() {
    let dir = temp_root("empty-build");
    fs::create_dir_all(dir.join(".git")).expect("git marker");
    let db = dir.join("store.kg");
    let db_path = db.to_str().expect("db").to_string();

    let (summary, _) = build_graph(&ws(&dir), &db_path, None, Some(1)).expect("nothing to build");
    assert_eq!((summary.files, summary.skipped), (0, 0));
    assert!(!db.exists(), "nothing is built");

    let seed = |db: &Path| {
        open_initialized(db)
            .expect("open store")
            .execute_batch(
                "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
                 INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'x.py', 'python');
                 INSERT INTO symbols (id, file_id, name, kind) VALUES ('s', 'f', 'x', 'function');",
            )
            .expect("seed a graph");
    };

    // Files the scan rules refuse: nothing to index, one skip row.
    write(&dir.join("skipme.py"), "x = 1\n");
    write(&dir.join(".gitignore"), "skipme.py\n");
    seed(&db);
    let err = build_graph(&ws(&dir), &db_path, None, Some(1)).expect_err("populated store");
    assert!(err.contains("refusing to replace"), "{err}");
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM symbols"), 1);

    // Files no parser claims: nothing to index and no skip row either.
    fs::remove_file(dir.join("skipme.py")).expect("remove source");
    write(&dir.join("notes.txt"), "not source\n");
    let err = build_graph(&ws(&dir), &db_path, None, Some(1)).expect_err("unsupported files only");
    assert!(err.contains("refusing to replace"), "{err}");
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM symbols"), 1);

    // Over a storeless workspace the same all-skipped scan records the skips.
    fs::remove_file(dir.join("notes.txt")).expect("remove notes");
    write(&dir.join("skipme.py"), "x = 1\n");
    let fresh = dir.join("fresh.kg");
    let fresh_path = fresh.to_str().expect("db").to_string();
    let (summary, _) =
        build_graph(&ws(&dir), &fresh_path, None, Some(1)).expect("all skipped, no store");
    assert_eq!((summary.files, summary.skipped), (0, 1));
    assert_eq!(scalar(&fresh, "SELECT COUNT(*) FROM skipped_files"), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// A changed graph flags the dataflow index stale when it holds rows; a
/// filtered rebuild does the same through its clear.
#[test]
fn reindex_and_filtered_rebuild_flag_dataflow_stale() {
    let (dir, db) = built_workspace("stale-markers");
    let mut conn = open_initialized(&db).expect("open store");
    conn.execute(
        "INSERT INTO dataflow (symbol, repo, updated) VALUES ('alpha', 'r', 't')",
        [],
    )
    .expect("seed dataflow");
    let repo: String = conn
        .query_row("SELECT repo_id FROM files LIMIT 1", [], |r| r.get(0))
        .expect("repo");
    write(&dir.join("a.py"), A_PY_EDITED);
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&dir.join("a.py"))]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    let marker = |key: &str| -> Option<String> {
        conn.query_row(
            "SELECT value FROM closure_state WHERE key = ?1",
            [key],
            |r| r.get(0),
        )
        .ok()
    };
    assert_eq!(marker("stale").as_deref(), Some("1"));
    assert_eq!(
        marker("dataflow_stale").as_deref(),
        Some("1"),
        "dataflow holds rows"
    );

    conn.execute("DELETE FROM closure_state", [])
        .expect("reset markers");
    conn.close().expect("close");
    build_graph(&ws(&dir), db.to_str().expect("db"), Some(&repo), Some(1)).expect("filtered build");
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM closure_state WHERE key = 'dataflow_stale' AND value = '1'"
        ),
        1,
        "clear_repo flags the dataflow index too"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A filtered rebuild drops the repository's vectors with the rest of its rows and records no
/// debt.
#[test]
fn filtered_build_drops_the_cleared_repos_vectors_and_records_no_debt() {
    let (dir, db) = built_workspace("repo-vectors");
    seed_code_vectors(&db, HASH_STAMP);
    let repo: String = rows(&db, "SELECT repo_id FROM files LIMIT 1").remove(0);

    build_graph(&ws(&dir), db.to_str().expect("db"), Some(&repo), Some(1)).expect("filtered build");
    assert_eq!(
        scalar(
            &db,
            "SELECT (SELECT COUNT(*) FROM embeddings) + (SELECT COUNT(*) FROM embeddings_mv)"
        ),
        0
    );
    assert_eq!(scalar(&db, DEBT_EVENTS), 0);
    let _ = fs::remove_dir_all(&dir);
}

/// Id lists past SQLite's variable bound stay chunked in the imports pass.
#[test]
fn id_lists_past_the_variable_bound_stay_chunked() {
    const OVER_BOUND: usize = 32_800;
    let (dir, db) = built_workspace("chunk");
    let mut conn = open_initialized(&db).expect("open store");
    let repo: String = conn
        .query_row("SELECT repo_id FROM files LIMIT 1", [], |r| r.get(0))
        .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language) VALUES ('f-seed', ?1, 'seed.py', 'python')",
        [&repo],
    )
    .expect("seed file");
    let tx = conn.transaction().expect("tx");
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO symbols (id, file_id, name, kind) VALUES (?1, 'f-seed', ?2, 'module')",
            )
            .expect("prepare");
        for i in 0..OVER_BOUND {
            insert
                .execute(rusqlite::params![format!("seed{i}"), format!("mod{i}")])
                .expect("seed symbol");
        }
    }
    tx.commit().expect("commit");

    write(&dir.join("a.py"), A_PY_EDITED);
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&dir.join("a.py"))]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "the imports pass must not exceed the variable bound: {:?}",
        result.fatal
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

// --- knowledge and memory documents -----------------------------------------------------

/// A replaced document keeps its id; the stored vector follows the new text.
#[test]
fn embed_knowledge_reembeds_a_replaced_document() {
    let dir = temp_root("knowledge-replace");
    let (bundle, conn) = bundle_with_store(&dir, "knowledge/spec");
    let chunk_of = |doc: &str| -> String {
        conn.query_row(
            "SELECT chunk FROM knowledge_embeddings WHERE doc_id = ?1 AND chunk_index = 0",
            [doc],
            |r| r.get(0),
        )
        .expect("row")
    };
    let _env = EmbedEnv::hash();
    let doc = "knowledge/spec/rule";
    bundle
        .write_concept(&mut concept("Spec", doc, "Rule", "topic alpha"))
        .expect("write");
    let first = embed_knowledge(&conn, &Concepts(&bundle), 64, |_, _| {}).expect("embed");
    assert_eq!((first.embedded, first.total), (1, 1));
    assert!(chunk_of(doc).contains("topic alpha"));

    // Same id, new content: the stored vector follows the document.
    bundle
        .write_concept(&mut concept("Spec", doc, "Rule", "topic beta"))
        .expect("rewrite");
    let second = embed_knowledge(&conn, &Concepts(&bundle), 64, |_, _| {}).expect("embed again");
    assert_eq!(
        second.embedded, 1,
        "a replaced document is re-embedded: {second:?}"
    );
    assert!(chunk_of(doc).contains("topic beta"));

    let third = embed_knowledge(&conn, &Concepts(&bundle), 64, |_, _| {}).expect("embed once more");
    assert_eq!(third.embedded, 0, "an unchanged document is skipped");
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// One rejected document is skipped and reported; the rest of the run embeds.
#[test]
fn a_rejected_knowledge_document_is_skipped_and_reported() {
    let dir = temp_root("knowledge-reject");
    let (bundle, conn) = bundle_with_store(&dir, "knowledge/spec");
    for (cid, body) in [
        ("a", "topic one"),
        ("b", "OVERSIZED document"),
        ("c", "topic three"),
        ("d", "topic four"),
    ] {
        bundle
            .write_concept(&mut concept(
                "Spec",
                &format!("knowledge/spec/{cid}"),
                &cid.to_uppercase(),
                body,
            ))
            .expect("write");
    }
    let server = spawn_embed_server(|body| {
        if inputs_of(body).iter().any(|t| t.contains("OVERSIZED")) {
            (
                400,
                serde_json::json!({ "error": { "message": "input too long" } }),
            )
        } else {
            vectors(inputs_of(body).len())
        }
    });
    let _env = EmbedEnv::server(&server.base);
    let summary =
        embed_knowledge(&conn, &Concepts(&bundle), 2, |_, _| {}).expect("embed run continues");
    assert_eq!(
        (summary.embedded, summary.skipped, summary.total),
        (3, 1, 4)
    );
    conn.close().expect("close");
    assert_eq!(
        rows(
            &dir.join("store.kg"),
            "SELECT doc_id FROM knowledge_embeddings ORDER BY doc_id"
        ),
        ["a", "c", "d"]
            .iter()
            .map(|c| format!("knowledge/spec/{c}"))
            .collect::<Vec<_>>()
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Memory concepts missing under the model are backfilled, one row per
/// chunk; concepts that are gone are reaped, and nothing embeds twice.
#[test]
fn embed_memory_backfills_and_reaps_orphans() {
    let dir = temp_root("memory-embed");
    let (bundle, conn) = bundle_with_store(&dir, "memory/tribal");
    let mut live = concept(
        "Tribal-decision",
        "memory/tribal/live",
        "live memory",
        "Body with a Why: line\nWhy: reason\n",
    );
    bundle.write_concept(&mut live).expect("write");
    conn.execute(
        "INSERT INTO memory_embeddings \
         (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
         VALUES ('memory/tribal/gone', 0, 'hash-256-v1', 1, X'3F800000', 'x', 't')",
        [],
    )
    .expect("orphan");

    let reaped = reap_orphaned_memory_embeddings(&conn, &Concepts(&bundle)).expect("reap");
    assert_eq!(reaped, 1, "the gone concept's row is reaped");
    let reaped_again = reap_orphaned_memory_embeddings(&conn, &Concepts(&bundle)).expect("reap");
    assert_eq!(reaped_again, 0);

    let _env = EmbedEnv::hash();
    let summary = embed_memory(&conn, &Concepts(&bundle), 64).expect("embed");
    assert_eq!(summary.total, 1);
    assert_eq!(summary.embedded, 1);
    assert_eq!(summary.skipped, 0);
    let model = summary.model;
    let (chunks, c0): (i64, String) = conn
        .query_row(
            "SELECT COUNT(*), MAX(chunk) FROM memory_embeddings \
             WHERE doc_id = 'memory/tribal/live' AND model = ?1",
            [&model],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("rows");
    assert_eq!(chunks, 2, "one row per Why-split chunk");
    assert_eq!(c0, "live memory Body with a Why: line");

    let again = embed_memory(&conn, &Concepts(&bundle), 64).expect("embed again");
    assert_eq!(again.total, 0, "already-embedded concepts are skipped");
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

// --- drift detection ---------------------------------------------------------------

/// A malformed `cairn.json` is a detection error, not "no drift".
#[test]
fn malformed_config_is_a_detection_error() {
    let (dir, db) = built_workspace("malformed-config");
    write(&dir.join("cairn.json"), "{");
    let conn = open_initialized(&db).expect("open store");
    let err = detect_changed_result(&conn, &ws(&dir)).expect_err("malformed config");
    assert!(err.contains("cairn.json"), "{err}");
    // The legacy wrapper keeps its shape: no drift on a failed discovery.
    assert!(detect_changed(&conn, &ws(&dir)).is_empty());
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// Files of a nested repository that left the workspace surface as drift and
/// leave the graph with the repair.
#[test]
fn files_of_a_removed_nested_repo_surface_as_drift_and_leave() {
    let dir = temp_root("removed-nested");
    fs::create_dir_all(dir.join(".git")).expect("git marker");
    write(&dir.join("cairn.json"), r#"{"include_nested_repos": true}"#);
    write(&dir.join("a.py"), A_PY);
    let nested = dir.join("nested").join("lib");
    fs::create_dir_all(nested.join(".git")).expect("git marker");
    write(&nested.join("n.py"), "def nested_fn():\n    return 3\n");
    let db = dir.join("store.kg");
    build_graph(&ws(&dir), db.to_str().expect("db"), None, Some(1)).expect("build");
    let nested_files = "SELECT COUNT(*) FROM files WHERE repo_id LIKE '%/nested/lib'";
    assert_eq!(
        scalar(&db, nested_files),
        1,
        "fixture: the nested repo is filed"
    );

    fs::remove_dir_all(&nested).expect("remove nested repo");
    let mut conn = open_initialized(&db).expect("open store");
    let drifted = detect_changed_result(&conn, &ws(&dir)).expect("detect");
    assert_eq!(drifted.len(), 1, "{drifted:?}");
    assert!(drifted[0].ends_with("n.py"), "{}", drifted[0]);

    repair_changed(&mut conn, &ws(&dir), &drifted, true).expect("repair");
    conn.close().expect("close");
    assert_eq!(
        scalar(&db, nested_files),
        0,
        "the removed repo leaves the graph"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Only a repairing caller converges a content-unchanged file's stat row.
#[test]
fn probe_changed_never_writes_the_stat_row() {
    let (dir, db) = built_workspace("stat-refresh");
    let conn = open_initialized(&db).expect("open store");
    conn.execute("UPDATE files SET mtime = 0.0", [])
        .expect("age mtimes");
    let stored = || -> f64 {
        conn.query_row("SELECT mtime FROM files WHERE path = 'a.py'", [], |r| {
            r.get(0)
        })
        .expect("stored mtime")
    };

    assert!(probe_changed(&conn, &ws(&dir)).expect("probe").is_empty());
    assert_eq!(stored(), 0.0, "a probing caller leaves the stat row alone");

    assert!(
        detect_changed_result(&conn, &ws(&dir))
            .expect("detect")
            .is_empty()
    );
    assert!(stored() > 0.0, "a repairing caller converges the stat row");
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}
