// F7
//! Federated search store-walk contract over a synthetic registry.

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use cairn_query::tools_federation::{federated_search_data, federated_search_text};
use common::repo_root;
use serde_json::{Map, Value};

/// Temp CAIRN_HOME owning the registry and store dirs; pins the env for its lifetime.
struct FedHome {
    dir: PathBuf,
    _env: common::EnvPin,
}

impl FedHome {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cairn-fedwalk-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp cairn home");
        let home = dir.to_string_lossy().into_owned();
        let env = common::EnvPin::new(&[
            ("CAIRN_HOME", Some(home.as_str())),
            ("CAIRN_EMBED_BACKEND", Some("local")),
        ]);
        Self { dir, _env: env }
    }

    fn register(&self, ws: &str, key: &str) {
        let path = self.dir.join("workspaces.json");
        let mut map = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Map<String, Value>>(&t).ok())
            .unwrap_or_default();
        map.insert(ws.to_string(), Value::String(key.to_string()));
        fs::write(&path, serde_json::to_string(&map).expect("registry json"))
            .expect("write registry");
    }

    fn seed_store(&self, key: &str, kg_src: &Path) {
        let store = self.dir.join(key);
        fs::create_dir_all(&store).expect("store dir");
        fs::copy(kg_src, store.join(".kg")).expect("seed .kg");
    }

    fn seed_dir_only(&self, key: &str) {
        fs::create_dir_all(self.dir.join(key)).expect("store dir without .kg");
    }

    fn seed_corrupt(&self, key: &str) {
        let store = self.dir.join(key);
        fs::create_dir_all(&store).expect("corrupt store dir");
        fs::write(store.join(".kg"), b"not a sqlite database").expect("seed corrupt .kg");
    }
}

impl Drop for FedHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Hit lines carry ` @ <workspace>` attribution.
fn hit_lines(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.contains("  @ ")).collect()
}

#[test]
fn federated_search_walks_and_classifies_every_registered_store() {
    // --- registry: two ok stores, one missing, one unindexed, one bad key ----
    let home = FedHome::new("registry");
    home.register("/wsgen/alpha", "aaaaaaaaaaaaaaaa");
    home.seed_store(
        "aaaaaaaaaaaaaaaa",
        &repo_root().join("rust/golden/flow/flow-store.kg"),
    );
    home.register("/wsgen/beta", "bbbbbbbbbbbbbbbb");
    home.seed_store(
        "bbbbbbbbbbbbbbbb",
        &repo_root().join("rust/golden/nav/nav-store.kg"),
    );
    home.register("/wsgen/gone", "cccccccccccccccc");
    home.register("/wsgen/empty", "dddddddddddddddd");
    home.seed_dir_only("dddddddddddddddd");
    home.register("/wsgen/bad", "zz-not-a-store-key");

    // Only alpha's corpus defines `recurse`: attribution stays single-store.
    let out = federated_search_text("recurse", 50).expect("federated output");
    assert!(
        out.contains("from 2/4 store(s)"),
        "two ok stores of four canonical entries: {out}"
    );
    assert!(
        out.contains("[bm25 ") && out.contains("@ /wsgen/alpha"),
        "lexical hits attributed to alpha: {out}"
    );
    assert!(
        !out.contains("@ /wsgen/beta"),
        "beta searched but attribute-free: {out}"
    );
    assert!(
        out.contains("/wsgen/gone (missing)") && out.contains("/wsgen/empty (unindexed)"),
        "dropped stores named with their state: {out}"
    );
    assert!(
        !out.contains("/wsgen/bad"),
        "non-canonical key never walks: {out}"
    );

    // --- a query both corpora match: hits from both workspaces ---------------
    let out = federated_search_text("service", 50).expect("federated output");
    assert!(
        out.contains("@ /wsgen/alpha") && out.contains("@ /wsgen/beta"),
        "cross-store hits attributed per workspace: {out}"
    );

    // --- limit truncates the fused ranking -----------------------------------
    let out = federated_search_text("service", 1).expect("federated output");
    assert_eq!(hit_lines(&out).len(), 1, "limit=1 keeps one hit: {out}");
    let out = federated_search_text("service", 0).expect("federated output");
    assert_eq!(hit_lines(&out).len(), 1, "limit=0 clamps to one hit: {out}");

    // --- no-match and corrupt-store degradation -------------------------------
    let out = federated_search_text("zzqqxxnothing", 50).expect("federated output");
    assert!(
        out.contains("No matches across the searched stores"),
        "no-hit guidance: {out}"
    );
    home.register("/wsgen/corrupt", "eeeeeeeeeeeeeeee");
    home.seed_corrupt("eeeeeeeeeeeeeeee");
    let out = federated_search_text("service", 50).expect("federated output");
    assert!(
        out.contains("from 2/5 store(s)") && out.contains("/wsgen/corrupt (error)"),
        "corrupt store named, never fatal: {out}"
    );
    drop(home);

    // --- empty registry, empty query ------------------------------------------
    let empty = FedHome::new("no-registry");
    let out = federated_search_text("service", 50).expect("federated output");
    assert!(
        out.contains("No workspace stores are registered"),
        "empty-registry guidance: {out}"
    );
    drop(empty);
    let out = federated_search_text("   ", 50).expect("federated output");
    assert!(
        out.contains("Query must not be empty"),
        "blank-query guidance: {out}"
    );
}

#[test]
fn a_schema_mismatched_store_is_named_as_such() {
    let home = FedHome::new("schema-mismatch");
    home.register("/wsgen/legacy", "dddddddddddddddd");
    // An empty sqlite file opens but has no cairn tables: schema_mismatch.
    let store = home.dir.join("dddddddddddddddd");
    fs::create_dir_all(&store).expect("legacy dir");
    let legacy = rusqlite::Connection::open(store.join(".kg")).expect("empty sqlite");
    drop(legacy);
    let out = federated_search_text("resolve_store", 50).expect("federated output");
    assert!(
        out.contains("schema_mismatch"),
        "a table-less store reports schema_mismatch: {out}"
    );
    drop(home);
}

#[test]
fn unavailable_server_still_searches_embeddingless_stores_and_probes_once() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-fed-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("home");

    for (key, sym) in [
        ("1111111111111111", "needle_one"),
        ("2222222222222222", "needle_two"),
    ] {
        let store_dir = dir.join(key);
        fs::create_dir_all(&store_dir).expect("store dir");
        let conn = cairn_store::schema::open_initialized(&store_dir.join(".kg")).expect("db");
        conn.execute(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.')",
            [],
        )
        .expect("repo");
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'a.py', 'python')",
            [],
        )
        .expect("file");
        conn.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES ('s1', 'f', ?1, ?1, 'function', 1, 3)",
            [sym],
        )
        .expect("sym");
    }
    fs::write(
        dir.join("workspaces.json"),
        r#"{"/ws/a":"1111111111111111","/ws/b":"2222222222222222"}"#,
    )
    .expect("registry");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_ref = Arc::clone(&stop);
    let probes = Arc::new(AtomicUsize::new(0));
    let probes_ref = Arc::clone(&probes);
    let server = thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            if stop_ref.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            probes_ref.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n");
        }
    });

    let home = dir.to_string_lossy().into_owned();
    let base = format!("http://{addr}/v1");
    let res = {
        let _env = common::EnvPin::new(&[
            ("CAIRN_HOME", Some(home.as_str())),
            ("CAIRN_EMBED_BACKEND", Some("server")),
            ("CAIRN_EMBED_BASE_URL", Some(base.as_str())),
        ]);
        federated_search_data("needle", 10)
    };

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server.join();
    let probe_count = probes.load(Ordering::SeqCst);
    let _ = fs::remove_dir_all(&dir);

    let res = res.expect("federated result");
    assert_eq!(res.hits.len(), 2, "states={:?}", res.states);
    assert!(res.dropped.is_empty(), "dropped={:?}", res.dropped);
    assert_eq!(probe_count, 1, "backend must be probed once per run");
}
