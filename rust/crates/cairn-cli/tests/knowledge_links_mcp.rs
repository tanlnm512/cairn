//! What an agent on the MCP server writes, reads and cannot decide about links.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeSet;
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, Run, cairn_command, run_cairn};
use rusqlite::Connection;
use serde_json::{Value, json};

struct Server {
    process: Child,
    client: mcp::McpClient,
}

impl Server {
    fn start(fx: &DocFixture) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let mut command = cairn_command(
            &fx.home,
            Some(&fx.ws),
            &env(fx),
            &[
                "serve",
                "run",
                "--allow-writes",
                "--db",
                &fx.db,
                "--port",
                &port,
            ],
        );
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let process = command.spawn().expect("start the server");
        let client = mcp::McpClient::connect(address).expect("client");
        let mut server = Server { process, client };
        let started = Instant::now();
        while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
            let exited = server.process.try_wait().expect("server state");
            assert!(exited.is_none(), "the server exited: {exited:?}");
            assert!(started.elapsed() < Duration::from_secs(30), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        server.client.initialize();
        server
    }

    fn call(&mut self, tool: &str, arguments: Value) -> String {
        let reply = self.client.call_tool(tool, arguments);
        assert_ne!(reply["result"]["isError"], true, "{tool}: {reply}");
        let text = reply["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{tool}: {reply}"))
            .to_string()
    }

    fn impact(&mut self, symbol: &str) -> String {
        self.call("impact_analysis", json!({"name": symbol}))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn env(fx: &DocFixture) -> [(&'static str, &str); 2] {
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    [
        ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
        ("CAIRN_WORKSPACE", workspace),
    ]
}

fn run(fx: &DocFixture, args: &[&str]) -> Run {
    run_cairn(&fx.home, Some(&fx.ws), &env(fx), args, None)
}

fn stdout(fx: &DocFixture, args: &[&str]) -> String {
    let run = run(fx, args);
    assert!(run.ok(), "{args:?}: {}", run.report());
    run.stdout
}

/// An indexed repository of the Python files given as `(path, text)`.
fn project(tag: &str, sources: &[(&str, &str)]) -> DocFixture {
    let fx = DocFixture::new(tag);
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    for (path, text) in sources {
        fx.write_ws(&format!("repo/{path}"), text.as_bytes());
    }
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    stdout(&fx, &["index", "--workspace", workspace, "--db", &fx.db]);
    fx
}

fn copy_tree(from: &Path, to: &Path, dir: &str) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("source folder") {
        let item = item.expect("folder item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target, dir);
            continue;
        }
        let bytes = std::fs::read(item.path()).expect("source file");
        let bytes = match String::from_utf8(bytes) {
            Ok(text) => text.replace("<DIR>", dir).into_bytes(),
            Err(binary) => binary.into_bytes(),
        };
        std::fs::write(target, bytes).expect("copy");
    }
}

/// The ids of the knowledge documents and memories in the folder.
fn entry_ids(fx: &DocFixture) -> BTreeSet<String> {
    let root = fx.knowledge_path();
    let mut folders = vec![root.join("knowledge"), root.join("memory")];
    let mut ids = BTreeSet::new();
    while let Some(folder) = folders.pop() {
        let Ok(items) = std::fs::read_dir(folder) else {
            continue;
        };
        for item in items {
            let path = item.expect("folder item").path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|ext| ext == "md") {
                let id = path.strip_prefix(&root).expect("below the folder");
                let id = id.with_extension("");
                ids.insert(id.to_str().expect("utf8 id").replace('\\', "/"));
            }
        }
    }
    ids
}

/// The one entry that the call added under `folder`.
fn written(
    fx: &DocFixture,
    server: &mut Server,
    folder: &str,
    tool: &str,
    arguments: Value,
) -> String {
    let before = entry_ids(fx);
    let reply = server.call(tool, arguments);
    let new: Vec<String> = entry_ids(fx)
        .difference(&before)
        .filter(|id| id.starts_with(folder))
        .cloned()
        .collect();
    assert_eq!(new.len(), 1, "{tool} wrote {new:?}: {reply}");
    new.into_iter().next().expect("one new entry")
}

fn stored_links(db: &str) -> BTreeSet<String> {
    let conn = Connection::open(db).expect("open store");
    let mut links = BTreeSet::new();
    for sql in [
        "SELECT doc_id || ' > ' || related_id || ' | ' || relation || ', ' || kind || ', ' \
         || IFNULL(provenance, '') FROM knowledge_edges",
        "SELECT doc_id || ' > ' || CASE name WHEN '' THEN path ELSE name END || ' | ' \
         || target_kind || ', ' || path || ', ' || IFNULL(line, '') || ', ' || origin \
         FROM knowledge_code_links",
    ] {
        let mut statement = conn.prepare(sql).expect("prepare");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query");
        links.extend(rows.map(|row| row.expect("row")));
    }
    links
}

/// The links that `knowledge rebuild` makes from a copy of the same files and index.
fn rebuilt_links(fx: &DocFixture) -> BTreeSet<String> {
    let knowledge = fx.home.join("copy/knowledge");
    copy_tree(&fx.knowledge_path(), &knowledge, "<DIR>");
    let db = fx.home.join("copy/store.kg");
    let db = db.to_str().expect("utf8 db");
    Connection::open(&fx.db)
        .expect("open store")
        .execute("VACUUM INTO ?1", [db])
        .expect("copy the store");
    Connection::open(db)
        .expect("open copy")
        .execute_batch("DELETE FROM knowledge_edges; DELETE FROM knowledge_code_links;")
        .expect("forget the links of the copy");
    let folder = knowledge.to_str().expect("utf8 knowledge");
    stdout(
        fx,
        &["knowledge", "rebuild", "--db", db, "--knowledge", folder],
    );
    stored_links(db)
}

#[test]
fn entries_written_by_an_agent_are_linked_at_once() {
    let fx = project(
        "mcp-written",
        &[
            (
                "shop/orders.py",
                "def release_stock(order):\n    return order\n\n\n\
                 def cancel_order(order):\n    return release_stock(order)\n",
            ),
            (
                "shop/address.py",
                "def check_address(order):\n    return order\n",
            ),
            (
                "shop/labels.py",
                "def print_label(order):\n    return order\n",
            ),
        ],
    );
    let mut server = Server::start(&fx);
    let shown = |server: &mut Server, symbol: &str, id: &str| {
        let answer = server.impact(symbol);
        let line = format!("      {id}  ");
        assert!(answer.contains(&line), "{id} not at {symbol}: {answer}");
    };

    let body = "`cancel_order` releases the stock.\n\nWhy: stock is scarce.\n\
                How to apply: cancel before the refund.";
    let decision = written(
        &fx,
        &mut server,
        "memory/",
        "record_memory",
        json!({"type": "decision", "title": "Stock first", "body": body}),
    );
    shown(&mut server, "cancel_order", &decision);
    let flow = written(
        &fx,
        &mut server,
        "memory/",
        "record_memory",
        json!({"type": "flow", "title": "Cancel an order", "body": "Cancel an order"}),
    );
    shown(&mut server, "cancel_order", &flow);
    let answer = written(
        &fx,
        &mut server,
        "memory/",
        "record_memory",
        json!({"type": "path", "title": "how is an address checked", "body": "check_address"}),
    );
    shown(&mut server, "check_address", &answer);
    let document = written(
        &fx,
        &mut server,
        "knowledge/",
        "knowledge_add",
        json!({"title": "Label rule", "doc_type": "spec",
               "body": format!("`print_label` runs once, see {decision}.")}),
    );
    shown(&mut server, "print_label", &document);
    let workflow = written(
        &fx,
        &mut server,
        "knowledge/workflow/",
        "generate_flow",
        json!({"entry": "cancel_order", "as_workflow": true}),
    );
    shown(&mut server, "cancel_order", &workflow);

    server.call(
        "knowledge_status",
        json!({"doc_id": document, "new_status": "archived"}),
    );
    let after = server.impact("print_label");
    assert!(!after.contains(&document), "archived: {after}");

    let stored = stored_links(&fx.db);
    for start in [
        format!("{decision} > cancel_order |"),
        format!("{flow} > cancel_order |"),
        format!("{answer} > check_address |"),
        format!("{document} > print_label |"),
        format!("{document} > {decision} |"),
        format!("{workflow} > cancel_order |"),
    ] {
        assert!(
            stored.iter().any(|link| link.starts_with(&start)),
            "no link {start} in {stored:#?}"
        );
    }
    assert_eq!(stored, rebuilt_links(&fx), "left: stored, right: rebuilt");
}

#[test]
fn impact_tool_shows_the_same_entries_as_the_command() {
    let fx = project(
        "mcp-impact",
        &[(
            "shop/orders.py",
            "def cancel_order(order):\n    return order\n\n\n\
             def close_day(order):\n    return cancel_order(order)\n",
        )],
    );
    for day in 1..=7 {
        let text = format!(
            "---\ntype: Knowledge-spec\ntitle: rule-{day}\ntimestamp: 2026-01-0{day}T00:00:00Z\n\
             ---\n\nAsk `cancel_order` first.\n"
        );
        fx.write_ws(
            &format!("knowledge/knowledge/spec/rule-{day}.md"),
            text.as_bytes(),
        );
    }
    stdout(&fx, &["knowledge", "rebuild", "--db", &fx.db]);
    let mut server = Server::start(&fx);

    let command = stdout(&fx, &["impact", "cancel_order", "--db", &fx.db]);
    let agent = server.impact("cancel_order");
    let part = |answer: &str| {
        let (_, part) = answer.split_once("\nKnowledge (").expect("part");
        part.trim_end().to_string()
    };
    let listed: String = [7, 6, 5, 4, 3]
        .iter()
        .map(|day| {
            format!(
                "  rule-{day}  [spec]\n      knowledge/spec/rule-{day}  \
                 names cancel_order (code name)\n"
            )
        })
        .collect();
    let expected = format!("7):\n{listed}  ... and 2 more (7 in total)");
    assert_eq!(part(&agent), expected);
    assert_eq!(part(&command), format!("{expected}; --json lists all"));
}

/// The recorded tools without the removed names, their descriptions reworded where they changed.
fn as_the_removals_leave_them(mut recorded: Vec<Value>) -> Vec<Value> {
    recorded.retain(|tool| tool["name"] != "get_compass");
    for tool in &mut recorded {
        let name = tool["name"].as_str().expect("tool name").to_string();
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("properties");
        match name.as_str() {
            "get_callers" | "get_callees" | "impact_analysis" | "path" => {
                properties.remove("fuzzy");
            }
            "search" => {
                properties.remove("all_stores");
                properties["scope"]["description"] = json!(
                    "Layers searched: code, docs (imported document passages and knowledge \
                     documents), memory, or all."
                );
            }
            "generate_flow" => {
                properties["as_workflow"]["description"] =
                    json!("A workflow is all this tool writes; false is refused.");
                properties["as_workflow"]["default"] = json!(true);
            }
            _ => {}
        }
        if let Some(strict) = properties.get_mut("strict") {
            let text = strict["description"].as_str().expect("description");
            strict["description"] = json!(text.replace("; not with fuzzy", ""));
        }
    }
    recorded
}

#[test]
fn the_server_cannot_accept_or_drop_suggestions() {
    const VIEW: &str = "knowledge/spec/order-view";
    const HOURS: &str = "knowledge/spec/store-hours";
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-graph");
    let mut fx = DocFixture::new("mcp-decide");
    let dir = fx.ws.to_str().expect("utf8").to_string();
    fx.db = format!("{dir}/index.kg");
    fx.knowledge = format!("{dir}/.knowledge");
    copy_tree(&fixture.join("project"), &fx.ws.join("repo"), &dir);
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    copy_tree(&fixture.join("bundle"), &fx.knowledge_path(), &dir);
    std::fs::copy(fixture.join("baseline.kg"), &fx.db).expect("store");

    let line = format!("{VIEW} relates-to {HOURS} both are read at the counter\n");
    let file = fx.write_ws("suggestion.txt", line.as_bytes());
    let file = file.to_str().expect("utf8 file");
    stdout(
        &fx,
        &["knowledge", "suggest", "--from", file, "--db", &fx.db],
    );
    let entries = || [VIEW, HOURS].map(|id| std::fs::read(fx.page_file(id)).expect("entry"));
    let before = entries();

    let mut server = Server::start(&fx);
    let tools = |list: &[Value]| {
        let mut named: Vec<(String, Value)> = list
            .iter()
            .map(|tool| {
                let name = tool["name"].as_str().expect("tool name").to_string();
                (name, tool["inputSchema"].clone())
            })
            .collect();
        named.sort_by(|a, b| a.0.cmp(&b.0));
        named
    };
    let recorded = std::fs::read_to_string(fixture.join("answers/mcp.json")).expect("answers");
    let recorded: Value = serde_json::from_str(&recorded).expect("recorded json");
    let recorded = recorded["tools"].as_array().expect("tools").clone();
    assert_eq!(
        tools(&server.client.list_tools_raw()),
        tools(&as_the_removals_leave_them(recorded))
    );

    let answers = [
        server.impact("OrderView"),
        server.call("explore", json!({"query": "OrderView"})),
    ];
    for answer in answers {
        assert!(answer.contains(VIEW), "{answer}");
        assert!(!answer.contains(HOURS), "{answer}");
    }
    let waiting = stdout(&fx, &["knowledge", "review", "--json", "--db", &fx.db]);
    let waiting: Value = serde_json::from_str(&waiting).expect("review json");
    let waiting = waiting.as_array().expect("suggestions");
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(
        (&waiting[0]["from"], &waiting[0]["to"]),
        (&json!(VIEW), &json!(HOURS))
    );
    assert_eq!(before, entries(), "an entry file changed");
    for (id, other) in [(VIEW, HOURS), (HOURS, VIEW)] {
        let related = stdout(&fx, &["knowledge", "related", id, "--db", &fx.db]);
        assert!(!related.contains(other), "{related}");
    }
}
