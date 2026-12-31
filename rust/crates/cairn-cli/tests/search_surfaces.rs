//! `cairn search` against MCP `search`: the same answer on both surfaces,
//! hostile queries, network isolation, unavailable layers, the CLI metrics
//! row and the reported empty-result rate (FR-012, NFR-001, NFR-002, NFR-004).
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cairn_daemon::server::{DaemonConfig, serve_config};
use cairn_daemon::tools::{ToolCtx, dispatch};
use cairn_query::tools_km::Bundle;
use common::{FakeServer, Run, run_cairn};
use serde_json::{Value, json};

type Env = [(&'static str, String)];

const HASH: &Env = &[];

const MODES: [&str; 3] = ["hybrid", "semantic", "keyword"];
const SCOPES: [&str; 4] = ["code", "docs", "memory", "all"];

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

    fn note(&self, rel: &str, text: &str) {
        self.write(&format!(".knowledge/{rel}"), text);
    }

    fn cairn(&self, env: &Env, args: &[&str]) -> Run {
        run_cairn(&self.home, Some(&self.root), env, args, None)
    }

    fn ok(&self, env: &Env, args: &[&str]) {
        let run = self.cairn(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
    }

    fn build(&self) {
        let root = self.root.to_str().expect("utf8 root");
        self.ok(HASH, &["index", "--workspace", root, "--db", &self.db]);
    }

    /// Build, run `cairn embed`, import `ws/docs` and embed memories through `env`.
    fn index(&self, env: &Env) {
        self.build();
        self.ok(env, &["embed", "--db", &self.db]);
        let docs = self.root.join("docs");
        let docs = docs.to_str().expect("utf8 docs");
        self.ok(
            env,
            &[
                "knowledge",
                "import",
                docs,
                "--db",
                &self.db,
                "--knowledge",
                &self.knowledge,
            ],
        );
        self.ok(env, &["memory", "embed", "--db", &self.db]);
    }

    fn search(&self, env: &Env, args: &[&str]) -> Run {
        let mut all = vec!["search"];
        all.extend_from_slice(args);
        all.extend(["--db", &self.db]);
        self.cairn(env, &all)
    }

    /// Record an accepted search path through the route cache's recorder.
    fn accept(&self, intent: &str, answer: &str) {
        let conn = rusqlite::Connection::open(&self.db).expect("store");
        cairn_query::tools_flow::record_answer_text(
            &conn,
            &Bundle::new(&self.knowledge),
            "search",
            intent,
            answer,
        )
        .expect("path recorded");
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn memory(title: &str, body: &str) -> String {
    format!(
        "---\ntype: tribal-decision\ntitle: {title}\nmemory_tier: tribal\nmemory_type: decision\n\
         memory_stance: preferred\n---\n{body}\n"
    )
}

/// Ledger code with call edges, an imported guide, a knowledge document, a
/// wiki page, a compass guide and two tribal memories, each naming `ledger`;
/// `extra` is appended to every document and memory body.
fn seed(ws: &Ws, extra: &str) {
    ws.write(
        "repo/ledger.py",
        "def post_ledger():\n    return balance_ledger()\n\n\n\
         def balance_ledger():\n    return 1\n\n\n\
         def close_ledger():\n    return post_ledger()\n\n\n\
         class LedgerBook:\n    pass\n",
    );
    ws.write(
        "docs/guide.md",
        &format!("# Guide\n\n## Posting\n\nEvery ledger entry balances. {extra}\n"),
    );
    ws.note(
        "knowledge/decision/policy.md",
        &format!(
            "---\ntype: Decision\ntitle: Ledger policy\n---\nClose the ledger monthly. {extra}\n"
        ),
    );
    ws.note(
        "wiki/pages/overview.md",
        &format!("---\ntype: Wiki\ntitle: Ledger overview\n---\nThe ledger module. {extra}\n"),
    );
    ws.note(
        "compass/ledger.md",
        &format!("---\ntype: Compass\ntitle: Ledger compass\n---\nStart at the ledger. {extra}\n"),
    );
    ws.note(
        "memory/tribal/rule.md",
        &memory(
            "Ledger rule",
            &format!("Post through `post_ledger`. {extra}"),
        ),
    );
    ws.note(
        "memory/tribal/close.md",
        &memory(
            "Ledger close",
            &format!("Close the ledger with `close_ledger`. {extra}"),
        ),
    );
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Run `body` with the CLI harness env plus `env` pinned in this process.
fn with_pinned_env<T>(ws: &Ws, env: &Env, body: impl FnOnce() -> T) -> T {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = ws.home.to_str().expect("utf8 home").to_string();
    let mut pinned: Vec<(&str, Option<String>)> = vec![
        ("HOME", Some(home.clone())),
        ("CAIRN_HOME", Some(home)),
        ("CAIRN_TELEMETRY", Some("off".into())),
        ("CAIRN_EMBED_BACKEND", Some("hash".into())),
        ("CAIRN_EMBED_BASE_URL", None),
        ("CAIRN_RERANK", Some("0".into())),
        ("CAIRN_LLM_BACKEND", None),
    ];
    for (key, value) in env {
        pinned.retain(|(pinned_key, _)| pinned_key != key);
        pinned.push((key, Some(value.clone())));
    }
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
    let result = body();
    apply(&saved);
    result
}

/// Call MCP `search` in-process on the workspace's store and bundle, with
/// the CLI harness env plus `env` pinned in this process for the call.
fn mcp(ws: &Ws, env: &Env, read_only: bool, args: Value) -> Result<String, String> {
    with_pinned_env(ws, env, || {
        let ctx = ToolCtx::new(
            Path::new(&ws.db),
            &ws.root,
            Path::new(&ws.knowledge),
            read_only,
        );
        dispatch(&ctx, "search", &args).map_err(|failure| failure.0)
    })
}

/// MCP arguments of a CLI flag list (the query excluded).
fn mcp_args(query: &str, flags: &[&str]) -> Value {
    let mut args = json!({ "query": query });
    let mut rest = flags.iter();
    while let Some(flag) = rest.next() {
        let name = flag.trim_start_matches("--").replace('-', "_");
        let value = match name.as_str() {
            "no_cache" => ("cache".to_string(), json!(false)),
            "include_callers" | "include_superseded" => (name, json!(true)),
            "limit" => (
                name,
                json!(rest.next().expect("value").parse::<i64>().expect("int")),
            ),
            "threshold" => (
                name,
                json!(rest.next().expect("value").parse::<f64>().expect("num")),
            ),
            _ => (name, json!(rest.next().expect("value"))),
        };
        args[value.0] = value.1;
    }
    args
}

/// The CLI text with each flag spelled as its MCP parameter.
fn mcp_spelling(text: &str) -> String {
    let mut text = text.trim_end_matches('\n').to_string();
    for (flag, param) in [
        ("--no-cache", "cache=false"),
        ("--include-callers", "include_callers"),
        ("--include-superseded", "include_superseded"),
        ("--as-of", "as_of"),
        ("--tier", "tier"),
        ("--kind", "kind"),
        ("--scope ", "scope="),
        ("--mode ", "mode="),
    ] {
        text = text.replace(flag, param);
    }
    text
}

fn read_only() -> Vec<(&'static str, String)> {
    vec![("CAIRN_READ_ONLY", "1".to_string())]
}

#[test]
fn mcp_and_cli_list_the_same_hits_ids_order_and_notes() {
    let ws = Ws::new("surfaces-same");
    seed(&ws, "");
    ws.index(HASH);
    ws.accept(
        "settle the ledger posting",
        "`post_ledger` then `balance_ledger`",
    );
    // Read-only on both sides, so a cache hit leaves the reuse count shown alike.
    let cli_env = read_only();

    let mut cases: Vec<(&str, Vec<&str>)> = Vec::new();
    for mode in MODES {
        for scope in SCOPES {
            cases.push(("ledger", vec!["--mode", mode, "--scope", scope]));
        }
    }
    for flags in [
        vec!["--limit", "3"],
        vec!["--threshold", "0.5"],
        vec!["--scope", "code", "--include-callers"],
        vec!["--scope", "code", "--kind", "class"],
        vec!["--scope", "memory", "--tier", "tribal"],
        vec!["--scope", "memory", "--include-superseded"],
        vec!["--scope", "memory", "--as-of", "2099-01-01"],
    ] {
        cases.push(("ledger", flags));
    }
    for flags in [
        vec!["--scope", "code"],
        vec!["--scope", "all"],
        vec!["--scope", "code", "--no-cache"],
    ] {
        cases.push(("settle the ledger posting", flags));
    }

    let mut answered = 0;
    let mut cached = 0;
    let mut refused = 0;
    for (query, flags) in &cases {
        let mut cli_args = vec![*query];
        cli_args.extend(flags.iter().copied());
        let cli = ws.search(&cli_env, &cli_args);
        if cli.code == Some(2) {
            assert_eq!(flags[..], ["--mode", "semantic", "--scope", "code"]);
            let message = cli.stderr.strip_prefix("error: ").expect("usage error");
            assert_eq!(
                mcp(&ws, HASH, true, mcp_args(query, flags)),
                Err(mcp_spelling(message))
            );
            refused += 1;
            continue;
        }
        let over_mcp = mcp(&ws, HASH, true, mcp_args(query, flags))
            .unwrap_or_else(|e| panic!("{flags:?} errored over MCP: {e}"));
        match cli.code {
            Some(0) => {
                cli_args.push("--json");
                let data = ws.search(&cli_env, &cli_args);
                let data: Value = serde_json::from_str(&data.stdout).expect("json");
                assert_same_answer(&data, &cli.stdout, &over_mcp);
                assert!(!over_mcp.contains("id wiki:"), "{flags:?}: {over_mcp}");
                answered += 1;
                cached += usize::from(over_mcp.contains("\nCached: "));
            }
            Some(1) => {
                assert_eq!(cli.stderr.trim_end(), format!("No results for '{query}'."));
                assert!(
                    over_mcp.starts_with(&format!("No results for '{query}' (scope ")),
                    "{flags:?}: {over_mcp}"
                );
            }
            _ => panic!("{flags:?}: {}", cli.report()),
        }
    }
    assert_eq!(refused, 1, "semantic over code is refused on both surfaces");
    assert!(answered >= cases.len() - 3, "most cases answer: {answered}");
    assert_eq!(cached, 2, "the accepted path answers scope code and all");
}

/// The heading of a CLI answer: its hit count, then the query.
fn headed(stdout: &str) -> bool {
    stdout
        .split_once(' ')
        .is_some_and(|(count, rest)| count.parse::<usize>().is_ok() && rest.starts_with("hit"))
}

/// One search, as CLI data, CLI text and MCP text: the same hits, order and notes.
#[track_caller]
fn assert_same_answer(data: &Value, text: &str, over_mcp: &str) {
    let strings = |list: &Value, key: Option<&str>| -> Vec<String> {
        list.as_array()
            .expect("list")
            .iter()
            .map(|item| key.map_or(item, |key| &item[key]))
            .map(|item| item.as_str().expect("text").to_string())
            .collect()
    };
    let listed: Vec<&str> = over_mcp
        .lines()
        .filter_map(|line| line.strip_prefix("   id ")?.split(" · ").next())
        .collect();
    assert_eq!(strings(&data["hits"], Some("id")), listed, "{over_mcp}");
    let noted: Vec<&str> = over_mcp
        .lines()
        .filter_map(|line| line.strip_prefix("Note: "))
        .collect();
    let notes: Vec<String> = strings(&data["notes"], None)
        .iter()
        .map(|note| mcp_spelling(note))
        .collect();
    assert_eq!(notes, noted, "{over_mcp}");
    assert_eq!(
        !data["cached"].is_null(),
        over_mcp.contains("\nCached: "),
        "{over_mcp}"
    );
    assert!(text.starts_with(&format!("{} hit", listed.len())), "{text}");
}

/// Every row of every indexed-data table, so any change to the store shows.
fn store_rows(db: &str) -> BTreeMap<String, Vec<String>> {
    // Telemetry and memory-reference rows are usage analytics, not indexed data.
    const ANALYTICS: [&str; 3] = ["tool_metrics", "events", "memory_refs"];
    let conn = rusqlite::Connection::open(db).expect("store");
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' \
             AND sql NOT LIKE 'CREATE VIRTUAL TABLE%' ORDER BY name",
        )
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("tables")
        .collect::<Result<_, _>>()
        .expect("names");
    tables
        .into_iter()
        .filter(|table| !ANALYTICS.contains(&table.as_str()))
        .map(|table| {
            let mut stmt = conn
                .prepare(&format!("SELECT * FROM \"{table}\""))
                .expect("select");
            let width = stmt.column_count();
            let mut rows: Vec<String> = stmt
                .query_map([], |row| {
                    Ok((0..width)
                        .map(|i| format!("{:?}", row.get_ref(i).map(|v| format!("{v:?}"))))
                        .collect::<Vec<_>>()
                        .join("|"))
                })
                .expect("rows")
                .collect::<Result<_, _>>()
                .expect("row");
            rows.sort();
            (table, rows)
        })
        .collect()
}

fn files_under(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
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

/// Windows caps a whole command line at 32,767 characters; MCP still gets the full query.
const CLI_QUERY_MAX: usize = if cfg!(windows) { 30_000 } else { usize::MAX };

#[test]
fn a_hostile_query_is_searched_as_plain_text() {
    let ws = Ws::new("surfaces-hostile");
    seed(&ws, "");
    ws.index(HASH);
    let rows_before = store_rows(&ws.db);
    let bundle_before = files_under(Path::new(&ws.knowledge));

    let long: String = "ledger ".repeat(14_286).chars().take(100_000).collect();
    let queries = [
        r#""ledger" OR 1=1; DROP"#.to_string(),
        "NEAR(".to_string(),
        "\"".to_string(),
        "\u{7}ledger\u{1b}[31m\u{8}\t*".to_string(),
        long,
    ];
    for query in &queries {
        for mode in MODES {
            let shown = || query.chars().take(40).collect::<String>();
            let cli_query: String = query.chars().take(CLI_QUERY_MAX).collect();
            let cli = ws.search(HASH, &[cli_query.as_str(), "--mode", mode]);
            match cli.code {
                Some(0) => assert!(headed(&cli.stdout), "{}", shown()),
                Some(1) => assert!(
                    cli.stderr.starts_with("No results for '"),
                    "{mode} {:?}: {}",
                    shown(),
                    cli.stderr.chars().take(300).collect::<String>()
                ),
                code => panic!("{mode} {:?}: exit {code:?} {}", shown(), cli.stderr),
            }
            let over_mcp = mcp(&ws, HASH, false, json!({"query": query, "mode": mode}))
                .unwrap_or_else(|e| panic!("{mode} {:?} errored over MCP: {e}", shown()));
            assert!(
                over_mcp.starts_with("=== search: ") || over_mcp.starts_with("No results for '"),
                "{mode} {:?}: {}",
                shown(),
                over_mcp.chars().take(300).collect::<String>()
            );
        }
    }
    assert_eq!(store_rows(&ws.db), rows_before, "the store is unchanged");
    assert_eq!(
        files_under(Path::new(&ws.knowledge)),
        bundle_before,
        "the bundle is unchanged"
    );
}

/// A loopback listener that counts every connection made to it.
struct Recorder {
    address: String,
    hits: Arc<AtomicUsize>,
}

impl Recorder {
    fn spawn() -> Recorder {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let address = format!("127.0.0.1:{}", listener.local_addr().expect("addr").port());
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                seen.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        Recorder { address, hits }
    }

    fn requests(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

/// A language-model agent stand-in on `PATH`: running it leaves a marker.
struct Agent {
    dir: PathBuf,
    marker: PathBuf,
}

impl Agent {
    #[cfg(unix)]
    fn install(ws: &Ws) -> Agent {
        use std::os::unix::fs::PermissionsExt;
        let dir = ws.home.join("agent-bin");
        std::fs::create_dir_all(&dir).expect("agent dir");
        let marker = ws.home.join("agent-called");
        let script = dir.join("claude");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .expect("agent script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        Agent { dir, marker }
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        vec![
            ("CAIRN_LLM_BACKEND", "claude".to_string()),
            ("PATH", format!("{}:{path}", self.dir.display())),
        ]
    }

    fn called(&self) -> bool {
        self.marker.exists()
    }
}

/// Search `query` in every mode and scope on both surfaces under `env`.
fn search_everywhere(ws: &Ws, env: &Env, query: &str) {
    for mode in MODES {
        for scope in SCOPES {
            let cli = ws.search(env, &[query, "--mode", mode, "--scope", scope]);
            let over_mcp = mcp(
                ws,
                env,
                false,
                json!({"query": query, "mode": mode, "scope": scope}),
            );
            if mode == "semantic" && scope == "code" {
                assert_eq!(cli.code, Some(2), "{}", cli.report());
                assert!(over_mcp.is_err(), "{over_mcp:?}");
                continue;
            }
            let answered = cli.code == Some(0)
                || (cli.code == Some(1) && cli.stderr.starts_with("No results for "));
            assert!(answered, "{mode} {scope}: {}", cli.report());
            over_mcp.unwrap_or_else(|e| panic!("{mode} {scope} errored over MCP: {e}"));
        }
    }
}

#[cfg(unix)]
#[test]
fn search_talks_to_the_embedding_server_alone() {
    let server = FakeServer::spawn();
    let ws = Ws::new("surfaces-server");
    let other = Recorder::spawn();
    seed(
        &ws,
        &format!("See http://{}/ledger for more.", other.address),
    );
    let agent = Agent::install(&ws);
    let mut env = server.env();
    env.extend(agent.env());
    ws.index(&server.env());

    let indexed = server.recorded().len();
    search_everywhere(&ws, &env, "ledger");
    let asked = server.recorded()[indexed..].to_vec();
    assert!(!asked.is_empty(), "vector modes embed the query");
    assert!(
        asked.iter().all(|text| text == "ledger"),
        "only the query text is sent: {asked:?}"
    );
    assert_eq!(other.requests(), 0, "no other service is called");
    assert!(!agent.called(), "the language-model agent is never run");
}

#[cfg(unix)]
#[test]
fn hash_embedder_search_makes_no_network_call_even_when_content_names_an_address() {
    let ws = Ws::new("surfaces-offline");
    let other = Recorder::spawn();
    let link = format!("http://{}/ledger", other.address);
    seed(&ws, &format!("See {link} for more."));
    let agent = Agent::install(&ws);
    ws.index(HASH);
    let env: Vec<(&'static str, String)> = agent.env();

    search_everywhere(&ws, &env, &format!("ledger {link}"));
    assert_eq!(other.requests(), 0, "no address named in content is called");
    assert!(!agent.called(), "the language-model agent is never run");
}

#[cfg(unix)]
#[test]
fn an_unavailable_layer_is_named_while_the_others_answer() {
    use std::os::unix::fs::PermissionsExt;

    let bundleless = Ws::new("surfaces-no-bundle");
    seed(&bundleless, "");
    bundleless.build();
    bundleless.ok(HASH, &["embed", "--db", &bundleless.db]);
    std::fs::remove_dir_all(&bundleless.knowledge).expect("drop the bundle");
    let missing = format!("no knowledge bundle at {}", bundleless.knowledge);
    assert_notes(
        &bundleless,
        &[
            format!("docs layer unavailable: {missing}."),
            format!("memory layer unavailable: {missing}."),
        ],
    );

    let broken = Ws::new("surfaces-broken-docs");
    seed(&broken, "");
    broken.index(HASH);
    let pages = Path::new(&broken.knowledge).join("wiki/documents");
    std::fs::set_permissions(&pages, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let denied = std::fs::read_dir(&pages).err().map(|e| e.to_string());
    let outcome = std::panic::catch_unwind(|| {
        let denied = denied.expect("the documents folder is unreadable");
        assert_notes(
            &broken,
            &[format!(
                "docs layer partly unavailable (document passages): {denied}."
            )],
        );
    });
    std::fs::set_permissions(&pages, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

/// A search over every layer answers with code hits and exactly `notes`
/// (besides the hash note), in text and JSON and over MCP.
fn assert_notes(ws: &Ws, notes: &[String]) {
    const HASH_NOTE: &str = "the hash embedder's vectors reflect token overlap only; \
                             configure an embedding backend for meaning search (see cairn doctor).";
    let text = ws.search(HASH, &["ledger"]);
    assert_eq!(text.code, Some(0), "{}", text.report());
    assert!(
        text.stdout
            .lines()
            .any(|line| line.starts_with("code ") && line.contains("  function post_ledger  ")),
        "{}",
        text.stdout
    );
    let note_lines: Vec<&str> = text
        .stderr
        .lines()
        .filter_map(|line| line.strip_prefix("warning: "))
        .collect();
    assert_eq!(note_lines, notes, "{}", text.stderr);

    let json_run = ws.search(HASH, &["ledger", "--json"]);
    assert_eq!(json_run.code, Some(0), "{}", json_run.report());
    let doc: Value = serde_json::from_str(&json_run.stdout).expect("json");
    let json_notes: Vec<&str> = doc["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .filter_map(Value::as_str)
        .filter(|note| *note != HASH_NOTE)
        .collect();
    assert_eq!(json_notes, notes);

    let over_mcp = mcp(ws, HASH, false, json!({"query": "ledger"})).expect("MCP answers");
    assert_same_answer(&doc, &text.stdout, &over_mcp);
}

#[test]
fn each_cli_search_records_one_metrics_row() {
    let ws = Ws::new("surfaces-metrics");
    seed(&ws, "");
    ws.build();
    let telemetry = [("CAIRN_TELEMETRY", "on".to_string())];
    let rows = || -> Vec<(String, String, String)> {
        let conn = rusqlite::Connection::open(&ws.db).expect("store");
        let mut stmt = conn
            .prepare("SELECT tool_name, status, source FROM tool_metrics ORDER BY rowid")
            .expect("prepare");
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    };
    let row = ("search".to_string(), "ok".to_string(), "cli".to_string());
    let before = rows().len();

    let found = ws.search(&telemetry, &["ledger", "--mode", "keyword"]);
    assert_eq!(found.code, Some(0), "{}", found.report());
    assert_eq!(&rows()[before..], std::slice::from_ref(&row));

    let none = ws.search(&telemetry, &["zzqxv", "--mode", "keyword"]);
    assert_eq!(none.code, Some(1), "{}", none.report());
    assert_eq!(rows()[before..], [row.clone(), row]);
}

/// One JSON-RPC message posted to a keyless daemon's MCP endpoint: the
/// session id the response names, and its body.
fn post_mcp(addr: SocketAddr, session: Option<&str>, message: &Value) -> (Option<String>, String) {
    let body = message.to_string();
    let session_header = session
        .map(|id| format!("mcp-session-id: {id}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nConnection: close\r\n\
         {session_header}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.write_all(request.as_bytes()).expect("send");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("receive");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response");
    let head = String::from_utf8_lossy(&response[..split]).to_lowercase();
    let mut body = response[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        body = dechunk(&body);
    }
    let session = head.lines().find_map(|line| {
        let value = line.strip_prefix("mcp-session-id:")?;
        Some(value.trim().to_string())
    });
    (session, String::from_utf8(body).expect("utf8 body"))
}

fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    while let Some(eol) = rest.windows(2).position(|window| window == b"\r\n") {
        let size = std::str::from_utf8(&rest[..eol]).expect("chunk size");
        let size = usize::from_str_radix(size.trim(), 16).expect("hex chunk size");
        if size == 0 {
            break;
        }
        let chunk = &rest[eol + 2..];
        body.extend_from_slice(&chunk[..size]);
        rest = &chunk[size + 2..];
    }
    body
}

/// Make each search through a served daemon, one MCP session, and return the answers.
fn searches_over_mcp(ws: &Ws, searches: &[Value]) -> Vec<String> {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut config = DaemonConfig::for_store(PathBuf::from(&ws.db));
    config.workspace = ws.root.clone();
    config.knowledge_path = PathBuf::from(&ws.knowledge);
    config.api_key = None;
    let (addr, handle) = runtime
        .block_on(serve_config(
            config,
            "127.0.0.1:0".parse().expect("bind addr"),
        ))
        .expect("serve");
    let (session, _) = post_mcp(
        addr,
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "search-surfaces", "version": "0"}
        }}),
    );
    let session = session.expect("initialize names a session");
    post_mcp(
        addr,
        Some(&session),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    let answers = searches
        .iter()
        .enumerate()
        .map(|(index, args)| {
            let call = json!({"jsonrpc": "2.0", "id": index + 2, "method": "tools/call",
                "params": {"name": "search", "arguments": args}});
            let (_, body) = post_mcp(addr, Some(&session), &call);
            let reply = body
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
                .find(|message| message["id"] == call["id"])
                .unwrap_or_else(|| panic!("{args}: no reply in {body:?}"));
            assert_ne!(reply["result"]["isError"], true, "{args}: {reply}");
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{args}: no text in {reply}"))
                .to_string()
        })
        .collect();
    handle.stop();
    answers
}

#[test]
fn metrics_report_the_empty_result_rate_from_search() {
    let ws = Ws::new("surfaces-quality");
    seed(&ws, "");
    ws.build();
    let searches = [
        json!({"query": "ledger"}),
        json!({"query": "post_ledger", "scope": "code"}),
        json!({"query": "LedgerBook", "mode": "keyword"}),
        json!({"query": "zzqxv", "mode": "keyword"}),
    ];
    let telemetry = [("CAIRN_TELEMETRY", "on".to_string())];
    let answers = with_pinned_env(&ws, &telemetry, || searches_over_mcp(&ws, &searches));
    for (args, answer) in searches.iter().zip(&answers).take(3) {
        assert!(
            answer.starts_with("=== search: "),
            "{args} has hits: {answer}"
        );
    }
    assert!(answers[3].starts_with("No results for "), "{}", answers[3]);

    let report = ws.cairn(HASH, &["metrics", "--db", &ws.db]);
    assert!(report.ok(), "{}", report.report());
    let rate = report
        .stdout
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("empty results (search)"))
        .map(str::trim);
    assert_eq!(rate, Some("1 / 4 (25.0%)"), "{}", report.stdout);
}
