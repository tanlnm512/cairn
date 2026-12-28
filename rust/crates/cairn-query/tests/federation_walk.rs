// F7
//! `--all-stores` registry-walk contract over a synthetic registry.

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use cairn_query::search::{self, RawRequest, SearchError, SearchResponse};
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
}

impl Drop for FedHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn search_all_stores(
    query: &str,
    mode: &str,
    limit: Option<i64>,
) -> Result<SearchResponse, SearchError> {
    let request = RawRequest {
        query: query.to_string(),
        mode: Some(mode.to_string()),
        scope: Some("code".to_string()),
        all_stores: true,
        limit,
        ..RawRequest::default()
    }
    .validate()
    .expect("valid all-stores search");
    search::run_all_stores(&request)
}

fn hit_workspaces(response: &SearchResponse) -> &[String] {
    &response.stores.as_ref().expect("stores report").workspaces
}

fn unsearched(response: &SearchResponse) -> Vec<&str> {
    let report = response.stores.as_ref().expect("stores report");
    report.errors.keys().map(String::as_str).collect()
}

#[test]
fn all_stores_walks_every_canonical_registry_entry() {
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
    // An empty sqlite file opens but has no cairn tables.
    home.register("/wsgen/legacy", "eeeeeeeeeeeeeeee");
    fs::create_dir_all(home.dir.join("eeeeeeeeeeeeeeee")).expect("legacy dir");
    drop(rusqlite::Connection::open(home.dir.join("eeeeeeeeeeeeeeee/.kg")).expect("empty sqlite"));

    // Only alpha's corpus defines `recurse`; the non-canonical key never walks.
    let recurse = search_all_stores("recurse", "keyword", None).expect("answer");
    let named: Vec<&str> = recurse
        .hits
        .iter()
        .zip(hit_workspaces(&recurse))
        .filter(|(hit, _)| hit.title.ends_with(" recurse"))
        .map(|(_, workspace)| workspace.as_str())
        .collect();
    assert_eq!(named, ["/wsgen/alpha"], "{recurse:?}");
    assert_eq!(
        unsearched(&recurse),
        ["/wsgen/empty", "/wsgen/gone", "/wsgen/legacy"]
    );

    let service = search_all_stores("service", "keyword", None).expect("answer");
    for workspace in ["/wsgen/alpha", "/wsgen/beta"] {
        assert!(
            hit_workspaces(&service).iter().any(|ws| ws == workspace),
            "cross-store hits name {workspace}: {service:?}"
        );
    }
    let one = search_all_stores("service", "keyword", Some(1)).expect("answer");
    assert_eq!(one.hits.len(), 1, "{one:?}");
    drop(home);

    let empty = FedHome::new("no-registry");
    assert_eq!(
        search_all_stores("service", "keyword", None).map(|r| r.hits.len()),
        Err(SearchError::Failed("No stores are registered.".to_string()))
    );
    drop(empty);
}

#[test]
fn all_stores_searches_by_words_and_never_contacts_the_server() {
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
        search_all_stores("needle", "hybrid", Some(10))
    };

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server.join();
    let probe_count = probes.load(Ordering::SeqCst);
    let _ = fs::remove_dir_all(&dir);

    let res = res.expect("all-stores answer");
    assert_eq!(res.hits.len(), 2, "{res:?}");
    assert!(unsearched(&res).is_empty(), "{res:?}");
    assert_eq!(res.backend, None);
    assert_eq!(probe_count, 0, "code search must not contact the server");
}
