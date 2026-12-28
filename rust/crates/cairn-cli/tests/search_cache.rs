//! The route cache inside `cairn search`: an accepted path answers a code
//! search, is pinned first over every layer, and is skipped where FR-007 says
//! so; legacy `semantic_search` paths keep answering (FR-007, FR-013).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cairn_daemon::tools::{ToolCtx, dispatch};
use cairn_query::tools_km::Bundle;
use common::{Run, run_cairn};
use serde_json::{Value, json};

type Env = [(&'static str, String)];

const HASH: &Env = &[];

/// A temp home with a workspace: Python sources under `ws/repo`, documents
/// under `ws/docs`, the store at `ws/store.kg` and its default knowledge
/// bundle at `ws/.knowledge`.
struct Ws {
    home: PathBuf,
    root: PathBuf,
    db: String,
    knowledge: String,
}

impl Ws {
    fn new(tag: &str) -> Ws {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let home = cairn_store::paths::resolve_path(&std::env::temp_dir())
            .join(format!("cairn-{tag}-{}-{nanos}", std::process::id()));
        let root = home.join("ws");
        std::fs::create_dir_all(root.join("repo/.git")).expect("repo marker");
        let text = |path: PathBuf| path.to_str().expect("utf8 path").to_string();
        Ws {
            db: text(root.join("store.kg")),
            knowledge: text(root.join(".knowledge")),
            home,
            root,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }

    fn cairn(&self, env: &Env, args: &[&str]) -> Run {
        run_cairn(&self.home, Some(&self.root), env, args, None)
    }

    fn ok(&self, env: &Env, args: &[&str]) -> Run {
        let run = self.cairn(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    /// Build the store, then run `cairn embed`.
    fn index(&self) {
        let root = self.root.to_str().expect("utf8 root");
        self.ok(HASH, &["build", "--workspace", root, "--db", &self.db]);
        self.ok(HASH, &["embed", "--db", &self.db]);
    }

    fn search(&self, args: &[&str]) -> Run {
        let mut all = vec!["search"];
        all.extend_from_slice(args);
        all.extend(["--db", &self.db]);
        self.cairn(HASH, &all)
    }

    fn accept(&self, intent: &str, answer: &str) -> PathBuf {
        accept(&self.db, &self.knowledge, intent, answer)
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Record an accepted path through the route cache's own recorder; returns
/// the path memory's file.
fn accept(db: &str, knowledge: &str, intent: &str, answer: &str) -> PathBuf {
    let conn = rusqlite::Connection::open(db).expect("store");
    let bundle = Bundle::new(knowledge);
    let recorded =
        cairn_query::tools_flow::record_answer_text(&conn, &bundle, "search", intent, answer)
            .expect("path recorded");
    let memory = recorded
        .split_once("-> ")
        .and_then(|(_, rest)| rest.split_once(' '))
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| panic!("no memory id in {recorded}"));
    Path::new(knowledge).join(format!("{memory}.md"))
}

fn json_of(run: &Run) -> Value {
    assert_eq!(run.code, Some(0), "{}", run.report());
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", run.report()))
}

fn hits(doc: &Value) -> &Vec<Value> {
    doc["hits"].as_array().expect("hits list")
}

fn names(doc: &Value) -> Vec<String> {
    hits(doc)
        .iter()
        .filter_map(|hit| hit["name"].as_str().map(str::to_string))
        .collect()
}

fn functions(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("def {name}():\n    return 1\n\n\n"))
        .collect()
}

/// The memory id a path file is recorded under (bundle-relative, no extension).
fn memory_id(ws: &Ws, file: &Path) -> String {
    file.strip_prefix(&ws.knowledge)
        .expect("inside the bundle")
        .with_extension("")
        .to_str()
        .expect("utf8 id")
        .to_string()
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Call the MCP `search` tool in-process on the workspace's store and bundle,
/// with the harness env pinned in this process for the call.
fn mcp_search(ws: &Ws, args: Value) -> Result<String, String> {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = ws.home.to_str().expect("utf8 home").to_string();
    let pinned: [(&str, Option<String>); 6] = [
        ("HOME", Some(home.clone())),
        ("CAIRN_HOME", Some(home)),
        ("CAIRN_TELEMETRY", Some("off".into())),
        ("CAIRN_EMBED_BACKEND", Some("hash".into())),
        ("CAIRN_EMBED_BASE_URL", None),
        ("CAIRN_RERANK", Some("0".into())),
    ];
    let saved: Vec<(&str, Option<std::ffi::OsString>)> = pinned
        .iter()
        .map(|(key, _)| (*key, std::env::var_os(key)))
        .collect();
    let apply = |vars: &[(&str, Option<std::ffi::OsString>)]| {
        for (key, value) in vars {
            // SAFETY: every env change in this test binary holds ENV_LOCK.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    };
    let wanted: Vec<(&str, Option<std::ffi::OsString>)> = pinned
        .iter()
        .map(|(key, value)| (*key, value.as_ref().map(Into::into)))
        .collect();
    apply(&wanted);
    let ctx = ToolCtx::new(Path::new(&ws.db), &ws.root, Path::new(&ws.knowledge), false);
    let result = dispatch(&ctx, "search", &args).map_err(|failure| failure.0);
    apply(&saved);
    result
}

/// `checkout_flow_start` alone matches the intent `checkout flow` by keyword.
const CHECKOUT: &[&str] = &["checkout_flow_start", "checkout_finish", "ledger_post"];
const CHECKOUT_PATH: &str = "`checkout_flow_start` then `checkout_finish`";

#[test]
fn over_code_an_accepted_path_is_the_answer() {
    let ws = Ws::new("cache-code");
    ws.write("repo/mod.py", &functions(CHECKOUT));
    ws.index();
    let path = ws.accept("checkout flow", CHECKOUT_PATH);
    let memory = memory_id(&ws, &path);

    let text = ws.search(&["checkout flow", "--scope", "code"]);
    assert_eq!(text.code, Some(0), "{}", text.report());
    let cached = text.stdout.lines().nth(1).unwrap_or_default();
    assert!(
        cached.starts_with("Cached: ")
            && cached.contains(&memory)
            && cached.ends_with("; --no-cache searches afresh"),
        "{}",
        text.stdout
    );

    let first = json_of(&ws.search(&["checkout flow", "--scope", "code", "--json"]));
    assert_eq!(
        names(&first),
        ["checkout_flow_start", "checkout_finish"],
        "{first}"
    );
    for hit in hits(&first) {
        assert_eq!(hit["via"], json!(["cache"]), "{hit}");
    }
    let keys: Vec<&str> = first["cached"]
        .as_object()
        .expect("cached object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        ["tool", "intent", "match", "confirmed", "reused", "since"]
    );
    let second = json_of(&ws.search(&["checkout flow", "--scope", "code", "--json"]));
    assert_eq!(
        second["cached"]["reused"].as_u64(),
        first["cached"]["reused"].as_u64().map(|reused| reused + 1),
        "{first}\n{second}"
    );
}

#[test]
fn over_every_layer_cached_symbols_are_pinned_first() {
    let ws = Ws::new("cache-all");
    ws.write("repo/mod.py", &functions(CHECKOUT));
    ws.index();
    ws.write(
        "docs/checkout.md",
        "# Checkout\n\n## Flow\n\nThe checkout flow takes payment.\n",
    );
    let docs = ws.root.join("docs");
    ws.ok(
        HASH,
        &[
            "wiki",
            "import",
            docs.to_str().expect("utf8 docs"),
            "--db",
            &ws.db,
            "--knowledge",
            &ws.knowledge,
        ],
    );
    ws.write(
        ".knowledge/memory/tribal/checkout.md",
        "---\ntype: tribal-decision\ntitle: Checkout rule\nmemory_tier: tribal\nmemory_type: decision\n---\nThe checkout flow never retries payment.\n",
    );
    ws.accept("checkout flow", CHECKOUT_PATH);

    let text = ws.search(&["checkout flow"]);
    assert_eq!(text.code, Some(0), "{}", text.report());
    assert!(
        text.stdout
            .lines()
            .nth(1)
            .is_some_and(|line| line.starts_with("Cached: ")),
        "{}",
        text.stdout
    );
    let doc = json_of(&ws.search(&["checkout flow", "--json"]));
    let list = hits(&doc);
    assert_eq!(
        names(&doc)[..2],
        ["checkout_flow_start", "checkout_finish"],
        "{doc}"
    );
    for hit in &list[..2] {
        assert_eq!(hit["via"], json!(["cache"]), "{hit}");
    }
    let rest: Vec<&str> = list[2..]
        .iter()
        .map(|hit| hit["layer"].as_str().expect("layer"))
        .collect();
    assert!(rest.contains(&"docs") && rest.contains(&"memory"), "{doc}");
    for name in ["checkout_flow_start", "checkout_finish"] {
        let shown = names(&doc).iter().filter(|found| *found == name).count();
        assert_eq!(shown, 1, "{name} repeated: {doc}");
    }
}

#[test]
fn no_cache_and_cache_false_search_afresh() {
    let ws = Ws::new("cache-afresh");
    ws.write("repo/mod.py", &functions(CHECKOUT));
    ws.index();
    let path = ws.accept("checkout flow", CHECKOUT_PATH);
    let recorded = std::fs::read(&path).expect("path memory");

    let text = ws.search(&["checkout flow", "--scope", "code", "--no-cache"]);
    assert_eq!(text.code, Some(0), "{}", text.report());
    assert!(!text.stdout.contains("Cached: "), "{}", text.stdout);
    assert!(!text.stdout.contains("via cache"), "{}", text.stdout);
    let doc = json_of(&ws.search(&["checkout flow", "--scope", "code", "--no-cache", "--json"]));
    assert_eq!(doc["cached"], Value::Null);
    assert_eq!(std::fs::read(&path).expect("path memory"), recorded);

    let afresh = mcp_search(
        &ws,
        json!({"query": "checkout flow", "scope": "code", "cache": false}),
    )
    .expect("MCP search answers");
    assert!(!afresh.contains("Cached: "), "{afresh}");
    assert!(!afresh.contains("via cache"), "{afresh}");
    assert_eq!(std::fs::read(&path).expect("path memory"), recorded);

    let cached = mcp_search(&ws, json!({"query": "checkout flow", "scope": "code"}))
        .expect("MCP search answers");
    assert!(
        cached
            .lines()
            .any(|line| line.starts_with("Cached: ")
                && line.ends_with("; cache=false searches afresh")),
        "{cached}"
    );
}

#[test]
fn keyword_docs_memory_and_all_stores_never_consult_the_cache() {
    let ws = Ws::new("cache-skip");
    ws.write("repo/mod.py", &functions(CHECKOUT));
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.ok(HASH, &["build", "--workspace", &root]);
    ws.ok(HASH, &["embed"]);
    let config: Value =
        serde_json::from_str(&ws.ok(HASH, &["config", "--json"]).stdout).expect("config json");
    let path = accept(
        config["db"].as_str().expect("db"),
        config["knowledge"].as_str().expect("knowledge"),
        "checkout flow",
        CHECKOUT_PATH,
    );
    let recorded = std::fs::read(&path).expect("path memory");

    for args in [
        vec!["checkout flow", "--mode", "keyword"],
        vec!["checkout flow", "--scope", "docs"],
        vec!["checkout flow", "--scope", "memory"],
        vec!["checkout flow", "--all-stores", "--scope", "code"],
    ] {
        let mut all = vec!["search"];
        all.extend_from_slice(&args);
        let run = ws.cairn(HASH, &all);
        assert!(!run.stdout.contains("Cached: "), "{args:?}: {}", run.stdout);
        assert!(
            !run.stdout.contains("via cache"),
            "{args:?}: {}",
            run.stdout
        );
        assert_eq!(
            std::fs::read(&path).expect("path memory"),
            recorded,
            "{args:?} counted a reuse"
        );
    }
}

#[test]
fn a_stale_or_weakly_matching_path_is_not_used() {
    let ws = Ws::new("cache-stale");
    ws.write(
        "repo/mod.py",
        &functions(&[
            "checkout_flow_start",
            "checkout_finish",
            "refund_ledger_entry",
        ]),
    );
    ws.index();
    ws.accept("checkout flow", CHECKOUT_PATH);
    ws.accept("refund ledger entries", "`refund_ledger_entry`");

    let exact = ws.search(&["refund ledger entries", "--scope", "code"]);
    assert!(
        exact
            .stdout
            .lines()
            .nth(1)
            .is_some_and(|line| line.starts_with("Cached: ")),
        "the second path must answer its own intent: {}",
        exact.stdout
    );

    ws.write(
        "repo/mod.py",
        &functions(&["checkout_flow_start", "refund_ledger_entry"]),
    );
    let source = ws.root.join("repo/mod.py");
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.ok(
        HASH,
        &[
            "update",
            "--file",
            source.to_str().expect("utf8 source"),
            "--workspace",
            &root,
            "--db",
            &ws.db,
        ],
    );

    for query in ["checkout flow", "refund"] {
        let run = ws.search(&[query, "--scope", "code"]);
        assert_eq!(run.code, Some(0), "{query}: {}", run.report());
        assert!(!run.stdout.contains("Cached: "), "{query}: {}", run.stdout);
        assert!(!run.stdout.contains("via cache"), "{query}: {}", run.stdout);
    }
}

#[test]
fn a_path_accepted_under_the_old_tool_name_still_answers() {
    let ws = Ws::new("cache-legacy");
    ws.write("repo/mod.py", &functions(CHECKOUT));
    ws.index();
    let path = ws.accept("checkout flow", CHECKOUT_PATH);
    let legacy = std::fs::read_to_string(&path)
        .expect("path memory")
        .replace("path_tool: search", "path_tool: semantic_search");
    assert!(legacy.contains("path_tool: semantic_search"), "{legacy}");
    std::fs::write(&path, &legacy).expect("legacy path memory");
    let memory = memory_id(&ws, &path);

    let text = ws.search(&["checkout flow", "--scope", "code"]);
    assert_eq!(text.code, Some(0), "{}", text.report());
    let cached = text.stdout.lines().nth(1).unwrap_or_default();
    assert!(
        cached.starts_with("Cached: ") && cached.contains(&memory),
        "{}",
        text.stdout
    );
    let doc = json_of(&ws.search(&["checkout flow", "--scope", "code", "--json"]));
    assert_eq!(
        names(&doc),
        ["checkout_flow_start", "checkout_finish"],
        "{doc}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("path memory"), legacy);

    let over_mcp = mcp_search(&ws, json!({"query": "checkout flow", "scope": "code"}))
        .expect("MCP search answers");
    let cached = over_mcp.lines().nth(1).unwrap_or_default();
    assert!(
        cached.starts_with("Cached: ") && cached.contains(&memory),
        "{over_mcp}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("path memory"), legacy);
}
