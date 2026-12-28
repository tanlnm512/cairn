//! MCP `search`: its catalog entry, strict parameters, empty reply, the
//! path-memory tools it accepts, the 19-tool surface, and its telemetry
//! (FR-012, FR-013, FR-014, NFR-004).

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use cairn_daemon::server::{self, DaemonConfig, ServeHandle};
use common::{McpClient, TempStore, seeded_store, seeded_store_with};
use serde_json::{Value, json};

const STORE: &str = "nav-store.kg";

const QUERIES: [&str; 4] = [
    "OKFBundle",
    "get_db",
    "chunk_for_symbol",
    "test_dashboard_app",
];

const NO_MATCH: &str = "zzqxv wombat";

async fn serve(temp: &TempStore, allow_writes: bool) -> (SocketAddr, ServeHandle) {
    let mut config = DaemonConfig::for_store(temp.0.join(STORE));
    config.api_key = None;
    config.allow_writes = allow_writes;
    server::serve_config(config, "127.0.0.1:0".parse().expect("bind addr"))
        .await
        .expect("serve")
}

fn client_at(addr: SocketAddr) -> McpClient {
    let mut client = McpClient::connect(addr).expect("connect");
    client.initialize();
    client
}

/// `(isError, text)` of one tool call.
fn call(client: &mut McpClient, tool: &str, args: Value) -> (bool, String) {
    let message = client.call_tool(tool, args);
    assert!(message.get("error").is_none(), "{tool}: {message}");
    let result = &message["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool}: no text in {message}"))
        .to_string();
    (result["isError"] == true, text)
}

fn answer(client: &mut McpClient, args: Value) -> String {
    let (is_error, text) = call(client, "search", args.clone());
    assert!(!is_error, "search {args} errored: {text}");
    text
}

/// Give one memory the vector of `text` under the pinned backend's model.
fn embed_memory(temp: &TempStore, memory: &str, text: &str) {
    let env = cairn_query::tools_search::semantic_env();
    let (vec, dim) = cairn_query::tools_search::embed_query(&env, text).expect("hash vector");
    let conn = rusqlite::Connection::open(temp.0.join(STORE)).expect("open store");
    conn.execute(
        "INSERT INTO memory_embeddings (doc_id, chunk_index, model, dim, vec, chunk) \
         VALUES (?1, 0, ?2, ?3, ?4, ?5)",
        rusqlite::params![memory, env.model, dim as i64, vec, text],
    )
    .expect("insert vector");
}

fn bundle_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("bundle dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(&path).expect("read"));
            }
        }
    }
    files
}

fn search_rows(temp: &TempStore) -> Vec<(String, String, String)> {
    let conn = rusqlite::Connection::open(temp.0.join(STORE)).expect("open store");
    let mut stmt = conn
        .prepare("SELECT tool_name, status, source FROM tool_metrics ORDER BY id")
        .expect("prepare");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

fn events(temp: &TempStore, name: &str) -> Vec<Value> {
    let conn = rusqlite::Connection::open(temp.0.join(STORE)).expect("open store");
    let mut stmt = conn
        .prepare("SELECT attrs FROM events WHERE name = ?1 ORDER BY id")
        .expect("prepare");
    stmt.query_map([name], |row| row.get::<_, String>(0))
        .expect("query")
        .map(|attrs| serde_json::from_str(&attrs.expect("attrs")).expect("attrs json"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn search_tool_offers_the_cli_parameters_order_and_defaults() {
    let temp = seeded_store("search-catalog");
    let (addr, handle) = serve(&temp, false).await;
    let mut client = client_at(addr);
    let tools = client.list_tools_raw();
    let search = tools
        .iter()
        .find(|tool| tool["name"] == "search")
        .unwrap_or_else(|| panic!("search is listed: {tools:?}"));

    let schema = &search["inputSchema"];
    assert_eq!(schema["required"], json!(["query"]));
    let props = schema["properties"].as_object().expect("properties");
    let names: Vec<&str> = props.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "query",
            "mode",
            "scope",
            "all_stores",
            "limit",
            "threshold",
            "cache",
            "include_callers",
            "kind",
            "tier",
            "as_of",
            "include_superseded",
        ]
    );
    for (param, default) in [
        ("mode", json!("hybrid")),
        ("scope", json!("all")),
        ("all_stores", json!(false)),
        ("limit", json!(20)),
        ("threshold", json!(0.3)),
        ("cache", json!(true)),
    ] {
        assert_eq!(
            props[param]["default"], default,
            "{param}: {}",
            props[param]
        );
    }
    let described = |param: &str| props[param]["description"].as_str().expect("description");
    for (param, allowed) in [
        ("mode", "hybrid"),
        ("mode", "semantic"),
        ("mode", "keyword"),
        ("mode", "keyword (words only)"),
        ("mode", "semantic is refused with scope=code"),
        ("scope", "code, docs"),
        ("scope", "memory, or all"),
        ("limit", "from 1 to 1000"),
        ("threshold", "from 0.0 to 1.0"),
        ("threshold", "no effect for code"),
        ("cache", "in hybrid mode"),
        ("tier", "raw, drafts, tribal, archived or pending"),
        ("as_of", "ISO-8601 date"),
        ("all_stores", "true or false"),
        ("cache", "true or false"),
        ("include_callers", "true or false"),
        ("include_superseded", "true or false"),
        ("kind", "symbol kind"),
    ] {
        assert!(
            described(param).contains(allowed),
            "{param} names {allowed}: {}",
            described(param)
        );
    }

    let description = search["description"].as_str().expect("description");
    let sentences = description.trim_end_matches('.').matches(". ").count();
    assert_eq!(sentences, 0, "one sentence: {description}");
    for phrase in [
        "code, documents and memories in one ranked list",
        "code by words and documents and memories also by meaning",
        "scope narrows the layers",
        "mode picks keyword, semantic or hybrid ranking",
        "wiki_read opens a docs hit by its page id and heading path",
    ] {
        assert!(description.contains(phrase), "{phrase}: {description}");
    }
    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn search_refuses_bad_parameters_instead_of_clamping() {
    let temp = seeded_store("search-refusals");
    let (addr, handle) = serve(&temp, false).await;
    let mut client = client_at(addr);
    for (args, expected) in [
        (
            json!({"query": "OKFBundle", "limit": 0}),
            "limit must be an integer from 1 to 1000, got 0",
        ),
        (
            json!({"query": "OKFBundle", "limit": 1001}),
            "limit must be an integer from 1 to 1000, got 1001",
        ),
        (
            json!({"query": "OKFBundle", "limit": "20"}),
            "limit must be an integer from 1 to 1000, got 20",
        ),
        (
            json!({"query": "OKFBundle", "threshold": 1.5}),
            "threshold must be a finite number from 0.0 to 1.0, got 1.5",
        ),
        (
            json!({"query": "OKFBundle", "threshold": -1}),
            "threshold must be a finite number from 0.0 to 1.0, got -1",
        ),
        (
            json!({"query": "OKFBundle", "mode": "fuzzy"}),
            "mode must be one of hybrid, semantic, keyword, got fuzzy",
        ),
        (
            json!({"query": "OKFBundle", "scope": "code", "mode": "semantic"}),
            "mode=semantic does not work with scope=code: code has no semantic search; use mode=hybrid or mode=keyword",
        ),
        (
            json!({"query": "OKFBundle", "scope": "web"}),
            "scope must be one of code, docs, memory, all, got web",
        ),
        (json!({"query": ""}), "query must not be empty"),
        (json!({"query": "  "}), "query must not be empty"),
        (json!({}), "query is required"),
        (
            json!({"query": "OKFBundle", "all_stores": true}),
            "all_stores searches code only; add scope=code",
        ),
        (
            json!({"query": "OKFBundle", "scope": "code", "tier": "tribal"}),
            "tier applies to scope=memory only",
        ),
        (
            json!({"query": "OKFBundle", "scope": "docs", "include_callers": true}),
            "include_callers applies to scope=code only",
        ),
        (
            json!({"query": "OKFBundle", "scope": "memory", "as_of": "yesterday"}),
            "as_of must be an ISO-8601 date, got yesterday",
        ),
    ] {
        let (is_error, text) = call(&mut client, "search", args.clone());
        assert!(is_error, "{args} must be refused: {text}");
        assert_eq!(text, expected, "{args}");
    }
    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_with_no_hits_suggests_a_wider_scope_or_another_mode() {
    let temp = seeded_store("search-empty");
    let (addr, handle) = serve(&temp, false).await;
    let mut client = client_at(addr);
    let text = answer(&mut client, json!({"query": NO_MATCH, "scope": "code"}));
    assert_eq!(
        text,
        format!(
            "No results for '{NO_MATCH}' (scope code, mode hybrid). Try scope all or mode keyword.\n\
             No symbol name contains '{NO_MATCH}'. If the code calls it something else, ask the \
             user to confirm, then run `cairn term add \"{NO_MATCH}\" --code <code word>`."
        )
    );
    let positive = answer(&mut client, json!({"query": "OKFBundle", "scope": "code"}));
    assert!(
        positive.contains("OKFBundle"),
        "positive control: {positive}"
    );
    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn record_path_accepts_search_and_explore_and_refuses_other_tools() {
    let temp = seeded_store("search-record-path");
    let (addr, handle) = serve(&temp, true).await;
    let mut client = client_at(addr);
    let bundle = temp.0.join(".knowledge");
    let intent = "load the knowledge bundle";

    for (args, what) in [
        (
            json!({"type": "path", "tool": "search", "title": intent, "body": "`OKFBundle`"}),
            "search",
        ),
        (
            json!({"type": "path", "title": "open the store database", "body": "`get_db`"}),
            "explore",
        ),
        (
            json!({"type": "path", "tool": "explore", "title": "chunk one symbol", "body": "`chunk_for_symbol`"}),
            "explore",
        ),
    ] {
        let (is_error, text) = call(&mut client, "record_memory", args.clone());
        assert!(!is_error, "{args}: {text}");
        assert!(
            text.starts_with(&format!("Confirmed {what} path")),
            "{text}"
        );
    }

    let before = bundle_files(&bundle);
    for tool in ["semantic_search", "story"] {
        let (is_error, text) = call(
            &mut client,
            "record_memory",
            json!({"type": "path", "tool": tool, "title": "refused path", "body": "`get_db`"}),
        );
        assert!(is_error, "{tool} must be refused: {text}");
        assert_eq!(
            text,
            format!("tool must be explore or search, got \"{tool}\"")
        );
    }
    assert_eq!(
        bundle_files(&bundle),
        before,
        "a refused path records nothing"
    );

    let cached = answer(&mut client, json!({"query": intent, "scope": "code"}));
    let cached_line = cached.lines().nth(1).unwrap_or_default();
    assert!(
        cached_line.starts_with("Cached: accepted search path")
            && cached_line.ends_with("; cache=false searches afresh"),
        "{cached}"
    );
    assert!(cached.contains("OKFBundle"), "{cached}");
    let afresh = answer(
        &mut client,
        json!({"query": intent, "scope": "code", "cache": false}),
    );
    assert!(!afresh.contains("Cached:"), "{afresh}");
    let (is_error, explored) = call(&mut client, "explore", json!({"query": intent}));
    assert!(
        !is_error && explored.starts_with("Cached: accepted search path"),
        "{explored}"
    );
    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_lists_exactly_nineteen_tools_and_refuses_removed_ones() {
    let temp = seeded_store("search-surface");
    let (addr, handle) = serve(&temp, false).await;
    let mut client = client_at(addr);
    let mut listed = client.list_tools();
    listed.sort();
    let mut expected = [
        "explore",
        "find_definition",
        "get_callers",
        "get_callees",
        "impact_analysis",
        "path",
        "repo_map",
        "file_api",
        "cross_repo_deps",
        "visualize_graph",
        "trace_flow",
        "record_memory",
        "knowledge_add",
        "knowledge_status",
        "trace_workflow",
        "get_compass",
        "generate_flow",
        "wiki_read",
        "search",
    ];
    expected.sort();
    assert_eq!(listed, expected);

    for removed in [
        "search_symbols",
        "semantic_search",
        "federated_search",
        "ask_compass",
        "search_knowledge",
        "wiki_search",
        "knowledge_search",
        "recall_memory",
    ] {
        let (is_error, text) = call(&mut client, removed, json!({"query": "OKFBundle"}));
        assert!(is_error, "{removed} must be refused: {text}");
        assert_eq!(text, format!("Unknown tool: {removed}"));
    }
    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn each_mcp_search_records_one_row_and_its_events() {
    let temp = seeded_store_with("search-telemetry", &[("CAIRN_TELEMETRY", None)]);
    let memory = seed_memory(&temp, "drafts", "quokka shading draft");
    embed_memory(&temp, &memory, "quokka shading draft");
    let (addr, handle) = serve(&temp, false).await;
    let mut client = client_at(addr);

    for args in [
        json!({"query": "quokka shading draft"}),
        json!({"query": "quokka shading draft", "scope": "memory", "mode": "semantic"}),
        json!({"query": "OKFBundle", "scope": "code"}),
        json!({"query": "OKFBundle", "mode": "keyword"}),
    ] {
        let text = answer(&mut client, args.clone());
        assert!(text.starts_with("=== search: "), "{args} has hits: {text}");
    }
    let empty = answer(&mut client, json!({"query": NO_MATCH, "mode": "keyword"}));
    assert!(empty.starts_with("No results for "), "{empty}");
    drop(client);
    handle.stop();

    let row = ("search".to_string(), "ok".to_string(), "mcp".to_string());
    assert_eq!(search_rows(&temp), vec![row; 5]);
    let backends = events(&temp, "semantic_backend");
    assert_eq!(
        backends.len(),
        2,
        "only the two searches that used vectors: {backends:?}"
    );
    assert!(
        backends.iter().all(|attrs| attrs["backend"] == "hash"),
        "{backends:?}"
    );
    assert_eq!(
        events(&temp, "empty_result"),
        vec![json!({"query_kind": "search"})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_searches_each_record_exactly_one_row() {
    let temp = seeded_store_with("search-concurrent", &[("CAIRN_TELEMETRY", None)]);
    let memory = seed_memory(&temp, "drafts", "quokka shading draft");
    embed_memory(&temp, &memory, "quokka shading draft");
    let (addr, handle) = serve(&temp, false).await;
    let searches = |client: usize| -> Vec<Value> {
        (0..10)
            .map(|index| {
                let (mode, scope) = [
                    ("hybrid", "code"),
                    ("keyword", "code"),
                    ("semantic", "memory"),
                ][(client + index) % 3];
                let query = [QUERIES[index % QUERIES.len()], NO_MATCH][usize::from(index == 9)];
                json!({"query": query, "mode": mode, "scope": scope, "limit": 5})
            })
            .collect()
    };
    let mut alone = BTreeMap::new();
    let mut solo = client_at(addr);
    for args in searches(0).into_iter().chain(searches(1)) {
        alone.insert(args.to_string(), answer(&mut solo, args));
    }
    drop(solo);
    let before = search_rows(&temp).len();

    let workers: Vec<_> = (0..2)
        .map(|client| {
            let args = searches(client);
            std::thread::spawn(move || {
                let mut mcp = client_at(addr);
                args.into_iter()
                    .map(|args| (args.to_string(), answer(&mut mcp, args)))
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    for worker in workers {
        for (args, text) in worker.join().expect("client thread") {
            assert_eq!(text, alone[&args], "{args} answers as it does alone");
        }
    }
    handle.stop();

    let rows = search_rows(&temp);
    assert_eq!(rows.len() - before, 20, "one row per search: {rows:?}");
    assert!(
        rows.iter().all(|(tool, status, source)| {
            tool == "search" && status == "ok" && source == "mcp"
        })
    );
}

fn seed_memory(temp: &TempStore, tier: &str, title: &str) -> String {
    let id = format!("memory/{tier}/{}", title.replace(' ', "-"));
    let path = temp.0.join(".knowledge").join(format!("{id}.md"));
    std::fs::create_dir_all(path.parent().expect("tier dir")).expect("tier dir");
    let frontmatter = format!(
        "type: Tribal-decision\ntitle: '{title}'\ndescription: '{title}'\ntags:\n- decision\n\
         okf_version: '0.2'\nmemory_status: {tier}\nmemory_score: 0.7\nmemory_tier: {tier}\n\
         tier: asserted\nmemory_type: decision\nmemory_is_latest: true\nmemory_supersedes: []\n\
         memory_superseded_by: null\n"
    );
    std::fs::write(&path, format!("---\n{frontmatter}---\n\nWhy: {title}.")).expect("memory");
    id
}

fn references(temp: &TempStore, memory: &str) -> Vec<String> {
    let conn = rusqlite::Connection::open(temp.0.join(STORE)).expect("open store");
    let mut stmt = conn
        .prepare("SELECT session_id FROM memory_refs WHERE memory_path = ?1")
        .expect("prepare");
    stmt.query_map([memory], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_memory_search_records_references_to_its_tribal_hits() {
    let temp = seeded_store("search-memory-refs");
    let tribal = seed_memory(&temp, "tribal", "quokka shading decision");
    let draft = seed_memory(&temp, "drafts", "quokka shading draft");
    let (addr, handle) = serve(&temp, true).await;
    let mut client = client_at(addr);
    let text = answer(
        &mut client,
        json!({"query": "quokka shading", "scope": "memory", "mode": "keyword"}),
    );
    for memory in [&tribal, &draft] {
        assert!(
            text.contains(&format!("id mem:{memory} ")),
            "{memory}: {text}"
        );
    }
    drop(client);
    handle.stop();

    let sessions = references(&temp, &tribal);
    assert_eq!(sessions.len(), 1, "one reference: {sessions:?}");
    assert!(sessions[0].starts_with("mcp-"), "{sessions:?}");
    assert!(
        references(&temp, &draft).is_empty(),
        "drafts are not referenced"
    );
}
