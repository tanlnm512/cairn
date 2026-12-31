//! `search` answers with no generated wiki page or compass guide on any surface.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::path::PathBuf;

use axum::body::Body;
use axum::http::Request;
use cairn_cli::dashboard::{AppState, router};
use cairn_daemon::server::{DaemonConfig, serve_config};
use common::{DocFixture, Run, run_cairn};
use serde_json::{Value, json};
use tower::ServiceExt as _;

const BOTH: &str = "refund ledger";
const GENERATED_ONLY: &str = "quasar telemetry";
const MODES: [&str; 3] = ["hybrid", "semantic", "keyword"];
const SCOPES: [&str; 4] = ["code", "docs", "memory", "all"];
const GENERATED: [&str; 4] = [
    "wiki/pages/",
    "compass/",
    "Overview of refunds",
    "Guide to refunds",
];
const DOCS_HOLD: &str = "docs (imported document passages and knowledge documents)";
const PASSAGE: &str = "doc:wiki/documents/refunds#0";
const KNOWLEDGE: &str = "know:knowledge/decision/refund-ledger";

fn cairn(fx: &DocFixture, args: &[&str]) -> Run {
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];
    run_cairn(&fx.home, Some(&fx.ws), &env, args, None)
}

fn ok(fx: &DocFixture, args: &[&str]) {
    let run = cairn(fx, args);
    assert!(run.ok(), "{args:?}: {}", run.report());
}

/// Code, a memory, an imported and a knowledge document that match `BOTH`,
/// and generated files that match both queries word for word.
fn project() -> DocFixture {
    let fx = DocFixture::new("no-generated-pages");
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    fx.write_ws(
        "repo/shop.py",
        b"def refund_ledger(order):\n    return order\n",
    );
    fx.write("refunds.md", b"# Refund ledger\n\nRefund ledger.\n");
    let note = |rel: &str, text: &str| {
        fx.write_ws(&format!("knowledge/{rel}"), text.as_bytes());
    };
    note(
        "knowledge/decision/refund-ledger.md",
        "---\ntype: Decision\ntitle: Refund ledger\n---\nRefund ledger.\n",
    );
    note(
        "memory/tribal/refund-rule.md",
        "---\ntype: tribal-decision\ntitle: Refund ledger rule\nmemory_tier: tribal\n\
         memory_type: decision\nmemory_stance: preferred\n---\nRefund ledger.\n",
    );
    for (rel, title) in [
        ("wiki/pages/refunds.md", "Overview of refunds"),
        ("compass/refunds.md", "Guide to refunds"),
    ] {
        note(
            rel,
            &format!("---\ntype: Wiki\ntitle: {title}\n---\n{BOTH}. {GENERATED_ONLY}.\n"),
        );
    }
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    ok(&fx, &["index", "--workspace", workspace, "--db", &fx.db]);
    let docs = fx.docs.to_str().expect("utf8 docs");
    ok(&fx, &["knowledge", "import", docs, "--db", &fx.db]);
    ok(&fx, &["knowledge", "embed", "--db", &fx.db]);
    ok(&fx, &["memory", "embed", "--db", &fx.db]);
    fx
}

fn assert_no_generated(what: &str, answer: &str) {
    for name in GENERATED.iter().chain(&["wiki:"]) {
        assert!(!answer.contains(name), "{what} names {name}: {answer}");
    }
}

fn assert_docs(what: &str, mut ids: Vec<&str>) {
    ids.sort_unstable();
    assert_eq!(ids, [PASSAGE, KNOWLEDGE], "{what}");
}

fn command_line(fx: &DocFixture) {
    for query in [BOTH, GENERATED_ONLY] {
        for scope in SCOPES {
            for mode in MODES {
                let what = format!("{query} --scope {scope} --mode {mode}");
                let args = [
                    "search", query, "--scope", scope, "--mode", mode, "--json", "--db", &fx.db,
                ];
                let run = cairn(fx, &args);
                if (scope, mode) == ("code", "semantic") {
                    assert_eq!(run.code, Some(2), "{what}: {}", run.report());
                    continue;
                }
                let answer: Value = serde_json::from_str(&run.stdout)
                    .unwrap_or_else(|e| panic!("{what}: {e}: {}", run.report()));
                let hits = answer["hits"].as_array().expect("hits");
                assert_no_generated(&what, &answer["hits"].to_string());
                if query == GENERATED_ONLY {
                    assert!(hits.is_empty(), "{what}: {hits:?}");
                    assert_eq!(run.code, Some(1), "{what}: {}", run.report());
                    let none = format!("No results for '{query}'.");
                    assert!(run.stderr.starts_with(&none), "{what}: {}", run.report());
                } else if scope == "docs" {
                    let ids = hits.iter().filter_map(|hit| hit["id"].as_str());
                    assert_docs(&what, ids.collect());
                }
            }
        }
    }
    let help = cairn(fx, &["search", "--help"]);
    let words: Vec<&str> = help.stdout.split_whitespace().collect();
    assert!(words.join(" ").contains(DOCS_HOLD), "{}", help.report());
    assert_no_generated("search --help", &help.stdout);
}

fn agent(fx: &DocFixture, runtime: &tokio::runtime::Runtime) {
    let mut config = DaemonConfig::for_store(PathBuf::from(&fx.db));
    config.workspace = fx.ws.clone();
    config.knowledge_path = fx.knowledge_path();
    config.api_key = None;
    let bind = "127.0.0.1:0".parse().expect("bind address");
    let (address, server) = runtime.block_on(serve_config(config, bind)).expect("serve");
    let mut client = mcp::McpClient::connect(address).expect("client");
    client.initialize();

    let tools = client.list_tools_raw();
    let search = tools.iter().find(|tool| tool["name"] == "search");
    let search = search.expect("the search tool").to_string();
    let scope_help = "docs (imported document passages and knowledge documents)";
    assert!(search.contains(scope_help), "{search}");
    for gone in ["wiki page", "generated", "compass"] {
        assert!(!search.contains(gone), "{gone}: {search}");
    }

    for query in [BOTH, GENERATED_ONLY] {
        for scope in SCOPES {
            for mode in MODES {
                if (scope, mode) == ("code", "semantic") {
                    continue;
                }
                let what = format!("{query} scope={scope} mode={mode}");
                let arguments = json!({"query": query, "scope": scope, "mode": mode});
                let reply = client.call_tool("search", arguments);
                assert_ne!(reply["result"]["isError"], true, "{what}: {reply}");
                let text = reply["result"]["content"][0]["text"].as_str();
                let text = text.unwrap_or_else(|| panic!("{what}: {reply}"));
                assert_no_generated(&what, text);
                if query == GENERATED_ONLY {
                    let none = format!("No results for '{query}' (scope {scope}, mode {mode}).");
                    assert!(text.starts_with(&none), "{what}: {text}");
                } else if scope == "docs" {
                    let ids = text.lines().filter_map(|line| line.strip_prefix("   id "));
                    assert_docs(&what, ids.filter_map(|id| id.split(' ').next()).collect());
                }
            }
        }
    }
    server.stop();
}

/// The Documents search and the command palette, the dashboard's two searches.
fn dashboard(fx: &DocFixture, runtime: &tokio::runtime::Runtime) {
    let app = router(AppState::new(
        Some(fx.db.clone()),
        Some(fx.knowledge.clone()),
    ));
    let get = |uri: String| {
        runtime.block_on(async {
            let request = Request::builder().uri(&uri).header("HX-Request", "true");
            let request = request.body(Body::empty()).expect("request");
            let response = app.clone().oneshot(request).await.expect("response");
            assert!(
                response.status().is_success(),
                "{uri}: {}",
                response.status()
            );
            let body = axum::body::to_bytes(response.into_body(), 1 << 22).await;
            String::from_utf8_lossy(&body.expect("body")).replace("&#x2f;", "/")
        })
    };
    for query in [BOTH, GENERATED_ONLY] {
        let typed = query.replace(' ', "+");
        for page in ["/wiki", "/palette/results"] {
            let answer = get(format!("{page}?q={typed}"));
            assert_no_generated(&format!("{page} {query}"), &answer);
            if page == "/wiki" {
                let found = answer.contains("/documents/refunds");
                assert_eq!(found, query == BOTH, "{query}: {answer}");
            }
        }
    }
}

#[test]
fn search_returns_no_generated_page_or_compass_guide() {
    let fx = project();
    let home = fx.home.to_str().expect("utf8 home");
    let _env = mcp::EnvPin::new(&[
        ("HOME", Some(home)),
        ("CAIRN_HOME", Some(home)),
        ("CAIRN_KNOWLEDGE", Some(fx.knowledge.as_str())),
        ("CAIRN_EMBED_BACKEND", Some("hash")),
    ]);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    command_line(&fx);
    agent(&fx, &runtime);
    dashboard(&fx, &runtime);
}
