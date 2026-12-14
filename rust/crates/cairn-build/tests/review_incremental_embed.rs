// F1
//! Incremental reindex, scan eligibility, drift detection, and embed-debt contracts.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cairn_build::builder::build_graph;
use cairn_build::embeddings::{
    embed_all, embed_debt, embed_knowledge, embed_memory, reap_orphaned_memory_embeddings,
    reembed_updated_symbols,
};
use cairn_build::incremental::{
    detect_changed, detect_changed_result, incremental_update, probe_changed, recorded_embed_debt,
    reindex_paths, reindex_with_embeddings, repair_changed,
};
use cairn_query::tools_km::{Bundle, Concept};
use cairn_store::schema::open_initialized;
use cairn_store::swap::StorePin;

mod common;
use common::{EmbedEnv, temp_root};

// --- harness --------------------------------------------------------------------

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, contents).expect("write fixture");
}

const A_PY: &str = "def alpha():\n    return 1\n\n\ndef alpha_two():\n    return alpha()\n";
const A_PY_EDITED: &str = "def alpha():\n    return 11\n\n\ndef alpha_two():\n    return alpha()\n";
/// A different size too, so it surfaces as drift within the mtime window.
const A_PY_EDITED_AGAIN: &str =
    "def alpha():\n    return 12345\n\n\ndef alpha_two():\n    return alpha()\n";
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

/// Hash-embed the whole workspace under the pinned hash backend.
fn embed_with_hash(dir: &Path, db: &Path) {
    let _env = EmbedEnv::hash();
    let (conn, pin) = StorePin::open(db).expect("open pinned store");
    embed_all(&conn, &ws(dir), 64, None, true, false, &pin).expect("embed");
}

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

/// A loopback URL nobody listens on.
fn dead_url() -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let base = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().expect("addr").port()
    );
    drop(listener);
    base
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

// --- embed debt across reindex entry points ----------------------------------------

/// An unavailable backend cannot re-embed; the dropped rows are still owed.
#[test]
fn update_owes_the_embed_debt_when_the_backend_is_unavailable() {
    let (dir, db) = built_workspace("debt-unavailable");
    embed_with_hash(&dir, &db);
    let before = scalar(
        &db,
        "SELECT COUNT(*) FROM embeddings WHERE model = 'hash-256-v1'",
    );
    assert!(before > 0, "fixture must embed");

    write(&dir.join("a.py"), A_PY_EDITED);
    let summary = {
        let _env = EmbedEnv::server(&dead_url());
        incremental_update(&ws(&dir), db.to_str().expect("db"), None, None).expect("update")
    };
    assert!(summary.files_reindexed > 0, "{:?}", summary.errors);
    assert!(
        summary.fatal.is_empty(),
        "an unreachable backend is not a store fault: {:?}",
        summary.fatal
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM embeddings WHERE model = 'hash-256-v1'"
        ),
        before - SYMBOLS_IN_A as i64,
        "the reindexed file's rows are gone"
    );
    assert!(
        summary.symbols_awaiting_embed > 0,
        "an unavailable backend must still report the debt: {summary:?}"
    );
    let conn = open_initialized(&db).expect("open store");
    assert_eq!(
        recorded_embed_debt(&conn),
        summary.symbols_awaiting_embed,
        "the debt event carries the summary count"
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// The read path's repair records the embed debt and never contacts the
/// embedding backend, whatever backend is configured.
#[test]
fn repair_changed_records_debt_without_contacting_the_backend() {
    let (dir, db) = built_workspace("repair-offline");
    embed_with_hash(&dir, &db);
    let server = spawn_embed_server(|body| vectors(inputs_of(body).len()));
    let mut conn = open_initialized(&db).expect("open store");

    // Hash backend: nothing re-embeds in place, the debt is recorded.
    write(&dir.join("a.py"), A_PY_EDITED);
    {
        let _env = EmbedEnv::hash();
        let drifted = detect_changed(&conn, &ws(&dir));
        assert_eq!(drifted.len(), 1, "{drifted:?}");
        repair_changed(&mut conn, &ws(&dir), &drifted, true).expect("repair");
        assert_eq!(
            recorded_embed_debt(&conn),
            SYMBOLS_IN_A,
            "the repair records the debt for the reindexed symbols"
        );
    }

    // Healthy server backend: still only the debt, and not one request.
    write(&dir.join("a.py"), A_PY_EDITED_AGAIN);
    let _env = EmbedEnv::server(&server.base);
    let drifted = detect_changed(&conn, &ws(&dir));
    assert_eq!(drifted.len(), 1, "{drifted:?}");
    repair_changed(&mut conn, &ws(&dir), &drifted, true).expect("repair");
    assert_eq!(
        recorded_embed_debt(&conn),
        SYMBOLS_IN_A,
        "the read path owes the debt under a healthy backend too"
    );
    assert_eq!(
        server.requests(),
        0,
        "the read path must not contact the embedding backend"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM embeddings WHERE model LIKE 'server/%'"
        ),
        0
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// `update` and `sync` reindex through `reindex_with_embeddings`: a healthy
/// backend re-embeds in place instead of leaving a debt.
#[test]
fn reindex_with_embeddings_attempts_the_embed() {
    let (dir, db) = built_workspace("reembed-attempt");
    embed_with_hash(&dir, &db);
    let server = spawn_embed_server(|body| vectors(inputs_of(body).len()));
    let _env = EmbedEnv::server(&server.base);
    write(&dir.join("b.py"), "def beta():\n    return 22\n");
    let mut conn = open_initialized(&db).expect("open store");
    let drifted = detect_changed(&conn, &ws(&dir));
    let result = reindex_with_embeddings(&mut conn, &ws(&dir), &drifted);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!(result.symbols_awaiting_embed, 0);
    assert!(
        server.requests() > 0,
        "the embed attempt reached the backend"
    );
    let served: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM embeddings e JOIN symbols s ON s.id = e.symbol_id \
             JOIN files f ON s.file_id = f.id WHERE f.path = 'b.py' AND e.model LIKE 'server/%'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(served, 2, "a healthy backend re-embeds the reindexed file");
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// An unreadable debt count owes every reindexed symbol rather than none.
#[test]
fn an_unreadable_debt_count_owes_every_symbol() {
    let (dir, db) = built_workspace("debt-unreadable");
    let ids = rows(&db, "SELECT id FROM symbols ORDER BY id");
    assert_eq!(ids.len(), 5);
    let conn = open_initialized(&db).expect("open store");
    conn.execute_batch("DROP TABLE embeddings")
        .expect("break the store");
    let _env = EmbedEnv::hash();
    assert_eq!(
        embed_debt(&conn, &ids, std::slice::from_ref(&HASH_STAMP.to_string())),
        ids.len()
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// A backend nothing recognizes owes the stamps the reindex dropped.
#[test]
fn an_unrecognized_backend_owes_the_dropped_stamps() {
    let (dir, db) = built_workspace("debt-unknown-backend");
    embed_with_hash(&dir, &db);
    let ids = rows(&db, "SELECT id FROM symbols ORDER BY id");
    let mut conn = open_initialized(&db).expect("open store");
    let dropped_stamp = HASH_STAMP.to_string();
    let dropped = std::slice::from_ref(&dropped_stamp);
    let _env = EmbedEnv::unknown_backend();
    assert_eq!(
        embed_debt(&conn, &ids, dropped),
        0,
        "every symbol keeps its dropped-stamp row"
    );
    conn.execute("DELETE FROM embeddings WHERE symbol_id = ?1", [&ids[0]])
        .expect("drop a row");
    assert_eq!(embed_debt(&conn, &ids, dropped), 1);
    assert_eq!(
        embed_debt(&conn, &ids, &[]),
        0,
        "nothing names a stamp and nothing was dropped"
    );

    // The same fallback carries an update that cannot name its backend.
    write(&dir.join("a.py"), A_PY_EDITED);
    let drifted = detect_changed(&conn, &ws(&dir));
    let result = reindex_with_embeddings(&mut conn, &ws(&dir), &drifted);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!(result.symbols_awaiting_embed, SYMBOLS_IN_A);
    conn.close().expect("close");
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

/// An unchanged file is not re-grafted: same symbol ids, embeddings intact.
#[test]
fn reindex_of_an_unchanged_file_keeps_ids_and_embeddings() {
    let (dir, db) = built_workspace("unchanged");
    embed_with_hash(&dir, &db);
    let ids_sql = "SELECT s.id FROM symbols s JOIN files f ON s.file_id = f.id \
                   WHERE f.path = 'a.py' ORDER BY s.id";
    let ids_before = rows(&db, ids_sql);
    assert_eq!(ids_before.len(), SYMBOLS_IN_A);
    let vecs_before = scalar(
        &db,
        "SELECT COUNT(*) FROM embeddings WHERE model = 'hash-256-v1'",
    );

    let mut conn = open_initialized(&db).expect("open store");
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&dir.join("a.py"))]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "{result:?}"
    );
    assert_eq!((result.reindexed, result.deleted), (0, 0));
    assert!(result.dropped_embedding_models.is_empty());
    conn.close().expect("close");
    assert_eq!(rows(&db, ids_sql), ids_before, "symbol ids are stable");
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM embeddings WHERE model = 'hash-256-v1'"
        ),
        vecs_before,
        "an unchanged file keeps its vectors"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A store-level fault lands in `fatal`, never among the per-file errors, and
/// the read path fails on it.
#[test]
fn a_store_level_fault_is_fatal_not_a_per_file_error() {
    let (dir, db) = built_workspace("fatal");
    write(&dir.join("a.py"), A_PY_EDITED);
    let mut conn = open_initialized(&db).expect("open store");
    // The delete leg reads the embeddings table; without it the store is broken.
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

/// A filtered rebuild drops the repository's vectors with the rest of its
/// rows; the dropped rows are recorded as embed debt.
#[test]
fn filtered_build_records_the_embed_debt_of_the_cleared_repo() {
    let (dir, db) = built_workspace("repo-debt");
    embed_with_hash(&dir, &db);
    let vectors = scalar(
        &db,
        "SELECT COUNT(*) FROM embeddings WHERE model = 'hash-256-v1'",
    );
    assert!(vectors > 0, "fixture must embed");
    let repo: String = rows(&db, "SELECT repo_id FROM files LIMIT 1").remove(0);

    build_graph(&ws(&dir), db.to_str().expect("db"), Some(&repo), Some(1)).expect("filtered build");
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM embeddings WHERE model = 'hash-256-v1'"
        ),
        0,
        "the cleared repository's vectors are gone"
    );
    let conn = open_initialized(&db).expect("open store");
    assert_eq!(
        recorded_embed_debt(&conn),
        vectors as usize,
        "the dropped rows are recorded as debt"
    );
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

/// Id lists past SQLite's variable bound stay chunked: the imports pass and
/// the re-embed selection and debt count survive them.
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
    let ids: Vec<String> = (0..OVER_BOUND).map(|i| format!("seed{i}")).collect();

    write(&dir.join("a.py"), A_PY_EDITED);
    let result = reindex_paths(&mut conn, &ws(&dir), &[path_of(&dir.join("a.py"))]);
    assert!(
        result.errors.is_empty() && result.fatal.is_empty(),
        "the imports pass must not exceed the variable bound: {:?}",
        result.fatal
    );

    // Hash leg: the debt counts every symbol past the bound.
    let owed = {
        let _env = EmbedEnv::hash();
        embed_debt(&conn, &ids, std::slice::from_ref(&HASH_STAMP.to_string()))
    };
    assert_eq!(
        owed, OVER_BOUND,
        "the debt count is chunked with the id list"
    );

    // Server leg: the stale selection is chunked too, so every row re-embeds.
    let server = spawn_embed_server(|body| vectors(inputs_of(body).len()));
    let _env = EmbedEnv::server(&server.base);
    assert_eq!(
        reembed_updated_symbols(
            &conn,
            &ws(&dir),
            &ids,
            std::slice::from_ref(&HASH_STAMP.to_string())
        ),
        0
    );
    let served: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM embeddings WHERE model LIKE 'server/%'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(served, OVER_BOUND as i64, "the selection covers every id");
    conn.close().expect("close");
    let _ = fs::remove_dir_all(&dir);
}

// --- embed passes against a rejecting server -------------------------------------------

/// A failed multivector batch is counted and skipped after base rows are
/// committed, so the pass still reports and the caller can rebuild the index.
#[test]
fn a_failed_multivector_batch_does_not_abort_the_embed_pass() {
    let (dir, db) = built_workspace("mv-tolerant");
    // Only the base chunks (they open with the file line) are accepted.
    let server = spawn_embed_server(|body| {
        let inputs = inputs_of(body);
        if !inputs.is_empty() && inputs.iter().all(|t| t.starts_with("File: ")) {
            vectors(inputs.len())
        } else {
            (
                400,
                serde_json::json!({ "error": { "message": "rejected" } }),
            )
        }
    });
    let _env = EmbedEnv::server(&server.base);
    let (conn, pin) = StorePin::open(&db).expect("open pinned store");
    let symbols = scalar(&db, "SELECT COUNT(*) FROM symbols WHERE kind IS NOT NULL");
    let summary = embed_all(&conn, &ws(&dir), 64, None, true, true, &pin).expect("embed pass");
    assert_eq!(
        summary.embedded, symbols as usize,
        "base rows are committed"
    );
    assert!(summary.failed_batches > 0, "{summary:?}");
    assert_eq!(summary.mv_embedded, Some(0));
    drop(conn);
    let _ = fs::remove_dir_all(&dir);
}

/// A symbol a concurrent reindex removed between selection and upsert is
/// skipped; the pass neither fails nor writes an orphan.
#[test]
fn a_symbol_removed_mid_embed_is_skipped_not_fatal() {
    let (dir, db) = built_workspace("vanished");
    let victim: String = rows(
        &db,
        "SELECT s.id FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE f.path = 'b.py' AND s.name = 'beta'",
    )
    .remove(0);
    let victim_db = db.clone();
    // The reindex lands while the embed request is in flight.
    let server = spawn_embed_server(move |body| {
        if let Ok(other) = rusqlite::Connection::open(&victim_db) {
            let _ = other.execute(
                "DELETE FROM edges WHERE target_id = ?1 OR source_id = ?1",
                [&victim],
            );
            let _ = other.execute("DELETE FROM symbols WHERE id = ?1", [&victim]);
        }
        vectors(inputs_of(body).len())
    });
    let _env = EmbedEnv::server(&server.base);
    let (conn, pin) = StorePin::open(&db).expect("open pinned store");
    let summary = embed_all(&conn, &ws(&dir), 64, None, false, false, &pin)
        .expect("the pass survives a symbol that vanished mid-flight");
    drop(conn);
    assert_eq!(summary.failed_batches, 0);
    assert_eq!(summary.embedded, 4, "only the surviving symbols land rows");
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM embeddings"), 4);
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
