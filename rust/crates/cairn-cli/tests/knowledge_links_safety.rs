//! Order, network use, privacy, parallel commands and stopped writes of entry links.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use common::{DocFixture, Run, cairn_command, run_cairn};
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Value, json};

type Env<'a> = &'a [(&'a str, &'a str)];

fn text_of(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

fn env_with<'a>(fx: &'a DocFixture, extra: Env<'a>) -> Vec<(&'a str, &'a str)> {
    let mut env = vec![
        ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
        ("CAIRN_WORKSPACE", text_of(&fx.ws)),
    ];
    env.extend_from_slice(extra);
    env
}

fn cairn_env(fx: &DocFixture, extra: Env, args: &[&str]) -> Run {
    run_cairn(&fx.home, Some(&fx.ws), &env_with(fx, extra), args, None)
}

fn cairn(fx: &DocFixture, args: &[&str]) -> Run {
    cairn_env(fx, &[], args)
}

fn stdout(fx: &DocFixture, args: &[&str]) -> String {
    let run = cairn(fx, args);
    assert!(run.ok(), "{args:?}: {}", run.report());
    run.stdout
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("json ({e}): {text}"))
}

/// An indexed repository of the Python files given as `(path, text)`.
fn project(tag: &str, sources: &[(&str, &str)]) -> DocFixture {
    let fx = DocFixture::new(tag);
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    for (path, text) in sources {
        fx.write_ws(&format!("repo/{path}"), text.as_bytes());
    }
    stdout(&fx, &["index", "--workspace", text_of(&fx.ws)]);
    fx
}

const SETTLE: &[(&str, &str)] = &[("pay.py", "def settle_bill():\n    return 1\n")];

/// Write the entry `id`; every entry carries the same date.
fn entry(fx: &DocFixture, id: &str, fields: &str, body: &str) {
    let kind = match id.strip_prefix("memory/tribal/") {
        Some(_) => {
            "type: Tribal-decision\nmemory_type: decision\nmemory_tier: tribal\nmemory_status: tribal\n"
        }
        None => "type: Knowledge-spec\n",
    };
    let name = id.rsplit('/').next().expect("name");
    let title = match fields.contains("title:") {
        true => String::new(),
        false => format!("title: T {name}\n"),
    };
    let text =
        format!("---\n{kind}{title}timestamp: 2026-01-01T00:00:00Z\n{fields}---\n\n{body}\n");
    fx.write_ws(&format!("knowledge/{id}.md"), text.as_bytes());
}

fn suggest_from(fx: &DocFixture, answer: &str) -> Run {
    let file = fx.write_ws("answer.txt", answer.as_bytes());
    cairn(fx, &["knowledge", "suggest", "--from", text_of(&file)])
}

fn waiting(fx: &DocFixture) -> Vec<Value> {
    let listed = parsed(&stdout(fx, &["knowledge", "review", "--json"]));
    listed.as_array().expect("suggestions").clone()
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} in {row}"))
}

fn id_of(rows: &[Value], from: &str, to: &str) -> String {
    let row = rows.iter().find(|r| r["from"] == from && r["to"] == to);
    field(
        row.unwrap_or_else(|| panic!("{from} {to} in {rows:?}")),
        "id",
    )
    .to_string()
}

/// Every entry file below the knowledge folder by id, with its text and date.
fn entry_files(fx: &DocFixture) -> BTreeMap<String, (String, SystemTime)> {
    let root = fx.knowledge_path();
    let mut folders = vec![root.clone()];
    let mut files = BTreeMap::new();
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                folders.push(path);
            } else if name.ends_with(".md") && name != "log.md" && name != "index.md" {
                let id = path.strip_prefix(&root).expect("below").with_extension("");
                let text = std::fs::read_to_string(&path).expect("entry");
                let date = item.metadata().expect("meta").modified().expect("date");
                files.insert(text_of(&id).replace('\\', "/"), (text, date));
            }
        }
    }
    files
}

fn rows(db: &str, sql: &str) -> Vec<String> {
    let conn = Connection::open(db).expect("open store");
    let mut statement = conn.prepare(sql).expect("prepare");
    let columns = statement.column_count();
    statement
        .query_map([], |row| {
            let values = (0..columns).map(|i| row.get::<_, rusqlite::types::Value>(i));
            Ok(format!("{:?}", values.collect::<Result<Vec<_>, _>>()?))
        })
        .expect("query")
        .map(|row| row.expect("row"))
        .collect()
}

fn stored_links(fx: &DocFixture) -> BTreeSet<String> {
    let mut links: BTreeSet<String> = rows(
        &fx.db,
        "SELECT doc_id, related_id, relation, kind, provenance FROM knowledge_edges",
    )
    .into_iter()
    .collect();
    links.extend(rows(
        &fx.db,
        "SELECT doc_id, name, target_kind, path, line, origin FROM knowledge_code_links",
    ));
    links
}

fn assert_links_equal_a_rebuild(fx: &DocFixture, when: &str) {
    stdout(fx, &["sync"]);
    let synced = stored_links(fx);
    stdout(fx, &["knowledge", "rebuild"]);
    assert_eq!(synced, stored_links(fx), "{when}");
}

struct Server {
    process: Child,
    client: mcp::McpClient,
}

impl Server {
    fn start(fx: &DocFixture, extra: Env, log: &Path) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let mut command = cairn_command(
            &fx.home,
            Some(&fx.ws),
            &env_with(fx, extra),
            &["serve", "run", "--db", &fx.db, "--port", &port],
        );
        let out = std::fs::File::create(log).expect("server log");
        command.stderr(Stdio::from(out.try_clone().expect("log")));
        command.stdout(Stdio::from(out));
        let process = command.spawn().expect("start the server");
        let client = mcp::McpClient::connect(address).expect("client");
        let mut server = Server { process, client };
        let started = Instant::now();
        while mcp::http_request(address, "GET", "/up", &[], None).is_err() {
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
        let text = reply["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{tool}: {reply}"))
            .to_string()
    }

    fn explore(&mut self, query: &str) -> String {
        self.call("explore", json!({"query": query}))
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

/// The lines of the part "Knowledge" of an `impact` or `explore` answer.
fn knowledge_part(answer: &str) -> String {
    let start = answer
        .find("Knowledge (")
        .unwrap_or_else(|| panic!("no Knowledge part: {answer}"));
    answer[start..]
        .lines()
        .enumerate()
        .take_while(|(i, line)| *i == 0 || line.starts_with(' '))
        .map(|(_, line)| format!("{line}\n"))
        .collect()
}

/// A project whose entries tie on date, text and closeness, written in the given order.
fn tied_project(tag: &str, reversed: bool) -> DocFixture {
    let fx = project(tag, SETTLE);
    let ordered = |mut names: Vec<usize>| {
        if reversed {
            names.reverse();
        }
        names
    };
    let body = "Ask `settle_bill` before the ledger closes.";
    let same = "title: Rule\n";
    for i in ordered((0..5).collect()) {
        entry(&fx, &format!("knowledge/spec/rule{i}"), same, body);
    }
    for i in ordered((0..2).collect()) {
        entry(&fx, &format!("memory/tribal/habit{i}"), same, body);
    }
    let hub: String = ordered((0..5).collect())
        .iter()
        .map(|i| format!("  - {{concept_id: knowledge/spec/rule{i}, relation: relates-to}}\n"))
        .collect();
    entry(
        &fx,
        "knowledge/spec/hub",
        &format!("relates_to:\n{hub}"),
        "Hub of the rules.",
    );
    stdout(&fx, &["sync"]);
    stdout(&fx, &["embed"]);
    for i in ordered((0..4).collect()) {
        entry(
            &fx,
            &format!("knowledge/spec/late{i}"),
            same,
            "Late notes about the ledger.",
        );
    }
    stdout(&fx, &["sync"]);
    let waiting: Vec<Value> = ordered((0..3).collect())
        .iter()
        .map(|i| {
            json!({
                "id": format!("0000000{i}"), "from": format!("knowledge/spec/late{i}"),
                "to": "knowledge/spec/hub", "relation": "relates-to", "reason": "same rule",
                "suggested_at": "2026-01-02T00:00:00Z",
            })
        })
        .collect();
    let list = json!({"version": 1, "waiting": waiting, "dropped": []});
    fx.write_ws(
        "knowledge/knowledge/link-review.json",
        list.to_string().as_bytes(),
    );
    fx
}

fn answers(fx: &DocFixture, server: &mut Server) -> Vec<(String, String)> {
    let calls: [&[&str]; 10] = [
        &["impact", "settle_bill"],
        &["impact", "settle_bill", "--json"],
        &["knowledge", "related", "knowledge/spec/hub"],
        &["knowledge", "related", "knowledge/spec/hub", "--json"],
        &["knowledge", "related", "knowledge/spec/rule3"],
        &["knowledge", "related", "memory/tribal/habit1"],
        &["knowledge", "suggest"],
        &["knowledge", "suggest", "--json"],
        &["knowledge", "review"],
        &["knowledge", "review", "--json"],
    ];
    // `impact` exits 1 for a symbol without callers.
    let made = Regex::new(r#""created_at": ?[0-9.e+]+"#).expect("pattern");
    let mut found: Vec<(String, String)> = calls
        .iter()
        .map(|args| {
            let out = cairn(fx, args).stdout;
            (args.join(" "), made.replace_all(&out, "").into_owned())
        })
        .collect();
    for query in ["settle_bill", "how does the ledger close"] {
        found.push((format!("explore {query}"), server.explore(query)));
    }
    found
}

#[test]
fn same_files_give_the_same_links_order_and_pairs() {
    let first = tied_project("same-first", false);
    let second = tied_project("same-second", true);
    let serve = |fx: &DocFixture| Server::start(fx, &[], &fx.home.join("server.log"));
    let mut servers = [&first, &second].map(serve);

    let expected = answers(&first, &mut servers[0]);
    let text: String = expected.iter().map(|(_, out)| out.as_str()).collect();
    for part in ["Knowledge (7)", "by meaning", "by words", "00000002"] {
        assert!(text.contains(part), "{part} in {expected:?}");
    }
    assert_eq!(answers(&second, &mut servers[1]), expected);

    // Windows cannot replace a store that a server has mapped, as `index` does.
    let mut servers = servers.map(|server| (!cfg!(windows)).then_some(server));
    for (fx, server) in [&first, &second].into_iter().zip(&mut servers) {
        let state = || {
            let edges = rows(&fx.db, "SELECT * FROM knowledge_edges ORDER BY 1, 2, 3, 4");
            let code = rows(
                &fx.db,
                "SELECT * FROM knowledge_code_links ORDER BY 1, 2, 3, 4",
            );
            let list = std::fs::read(fx.knowledge_path().join("knowledge/link-review.json"));
            (edges, code, entry_files(fx), list.expect("review list"))
        };
        let before = state();
        for _ in 0..2 {
            stdout(fx, &["knowledge", "rebuild"]);
            stdout(fx, &["index", "--workspace", text_of(&fx.ws)]);
            stdout(fx, &["sync"]);
            assert_eq!(state(), before);
        }
        let server = server.get_or_insert_with(|| serve(fx));
        assert_eq!(answers(fx, server), expected);
    }
}

/// A loopback listener that counts the connections made to it and answers none.
fn recorder() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("recorder");
    let address = listener.local_addr().expect("address");
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (address, count)
}

/// Connections are accepted in order, so one of our own marks that all earlier ones are counted.
fn connections(address: SocketAddr, count: &AtomicUsize, own: usize) -> usize {
    let _mark = TcpStream::connect(address).expect("recorder");
    let started = Instant::now();
    while count.load(Ordering::SeqCst) < own {
        assert!(started.elapsed() < Duration::from_secs(5), "recorder");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    count.load(Ordering::SeqCst) - own
}

#[test]
fn link_work_makes_no_network_request() {
    const BACKENDS: [&str; 6] = ["hash", "local", "native", "server", "omlx", "ollama"];
    let fx = project("no-network", SETTLE);
    for i in 0..4 * BACKENDS.len() {
        let id = format!("knowledge/spec/n{i:02}");
        entry(&fx, &id, "", "Ask `settle_bill` about the ledger.");
    }
    stdout(&fx, &["sync"]);
    stdout(&fx, &["embed"]);
    let (address, count) = recorder();
    let url = format!("http://{address}");
    let base = format!("{url}/v1");

    for (n, backend) in BACKENDS.into_iter().enumerate() {
        let mut env = vec![
            ("CAIRN_EMBED_BACKEND", backend),
            ("CAIRN_EMBED_BASE_URL", base.as_str()),
            ("NO_PROXY", ""),
            ("no_proxy", ""),
        ];
        for proxy in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            env.push((proxy, url.as_str()));
        }
        let run = |args: &[&str]| {
            let run = cairn_env(&fx, &env, args);
            assert!(run.ok(), "{backend} {args:?}: {}", run.report());
            run.stdout
        };
        let at = |i: usize| format!("knowledge/spec/n{:02}", 4 * n + i);
        let answer = fx.write_ws(
            "answer.txt",
            format!(
                "{} relates-to {} a\n{} relates-to {} b\n",
                at(0),
                at(1),
                at(2),
                at(3)
            )
            .as_bytes(),
        );
        run(&["index", "--workspace", text_of(&fx.ws)]);
        entry(
            &fx,
            &format!("knowledge/spec/new-{backend}"),
            "",
            "`settle_bill`",
        );
        run(&["sync"]);
        run(&["knowledge", "rebuild"]);
        cairn_env(&fx, &env, &["impact", "settle_bill"]);
        run(&["knowledge", "related", &at(0)]);
        run(&["knowledge", "suggest"]);
        run(&["knowledge", "suggest", "--from", text_of(&answer)]);
        let listed = parsed(&run(&["knowledge", "review", "--json"]));
        let listed = listed.as_array().expect("suggestions");
        run(&[
            "knowledge",
            "review",
            "--accept",
            &id_of(listed, &at(0), &at(1)),
        ]);
        run(&[
            "knowledge",
            "review",
            "--drop",
            &id_of(listed, &at(2), &at(3)),
        ]);
        let mut server = Server::start(&fx, &env, &fx.home.join("server.log"));
        knowledge_part(&server.explore("settle_bill"));
        knowledge_part(&server.impact("settle_bill"));
        drop(server);
        let seen = connections(address, &count, n + 1);
        assert_eq!(seen, 0, "a request with the backend {backend}");
    }

    let file = fx.write("note.md", b"# Note\n\nAbout the ledger.\n");
    let server = [
        ("CAIRN_EMBED_BACKEND", "server"),
        ("CAIRN_EMBED_BASE_URL", base.as_str()),
    ];
    cairn_env(&fx, &server, &["knowledge", "import", text_of(&file)]);
    assert!(connections(address, &count, BACKENDS.len() + 1) > 0);
}

/// Every string of a JSON value, keys excluded.
fn strings(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => into.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, into)),
        Value::Object(map) => map.values().for_each(|item| strings(item, into)),
        _ => {}
    }
}

#[test]
fn secrets_and_control_characters_are_removed() {
    let fx = project("secrets", SETTLE);
    let secrets: Vec<String> = ["a1", "b2", "c3", "d4", "e5"]
        .iter()
        .map(|pair| format!("ghp_{}", pair.repeat(18)))
        .collect();
    let [title, body, resource, name, reason] = [0, 1, 2, 3, 4].map(|i| secrets[i].as_str());
    entry(
        &fx,
        "knowledge/spec/leaky",
        &format!(
            "title: \"Keys {title} \\e[31mred\\a\"\nresource: \"notes/{resource}\\e.md\"\n\
             relates_to:\n  - {{concept_id: \"knowledge/spec/gone-{name}\\e[2J\", relation: relates-to}}\n"
        ),
        &format!(
            "Ask `settle_bill` with {body} \u{1b}]0;owned\u{7} now.\nSee [old](gone-{name}.md)."
        ),
    );
    entry(&fx, "knowledge/spec/plain", "", "Ask `settle_bill` first.");
    let file = fx.write(
        "open.md",
        format!("# Open {title} \u{1b}[1m\n\nAsk `settle_bill` with {body} \u{1b}[5m\u{8}.\n")
            .as_bytes(),
    );
    stdout(&fx, &["knowledge", "import", text_of(&file), "--no-redact"]);
    stdout(&fx, &["sync"]);
    let stored = std::fs::read_to_string(fx.page_file("wiki/documents/open")).expect("page");
    assert!(
        stored.contains(body),
        "imported without redaction: {stored}"
    );

    let mut outputs: Vec<(String, String)> = Vec::new();
    let note = |outputs: &mut Vec<(String, String)>, args: &[&str]| {
        let run = cairn(&fx, args);
        let label = args.join(" ");
        if args.contains(&"--json") {
            let mut found = Vec::new();
            let answer = parsed(&run.stdout);
            // `impact` carries parts that are not about links.
            strings(answer.get("knowledge").unwrap_or(&answer), &mut found);
            outputs.push((label, found.join("\n")));
        } else if args[0] == "impact" {
            outputs.push((label, knowledge_part(&run.stdout)));
        } else {
            outputs.push((label, run.combined()));
        }
    };
    let ask = |outputs: &mut Vec<(String, String)>| {
        for id in [
            "knowledge/spec/leaky",
            "knowledge/spec/plain",
            "wiki/documents/open",
        ] {
            note(outputs, &["knowledge", "related", id]);
            note(outputs, &["knowledge", "related", id, "--json"]);
        }
        for command in [
            &["knowledge", "suggest"][..],
            &["knowledge", "review"],
            &["impact", "settle_bill"],
        ] {
            note(outputs, command);
            note(outputs, &[command, &["--json"]].concat());
        }
        note(outputs, &["knowledge", "rebuild"]);
    };
    ask(&mut outputs);
    let answer = format!(
        "knowledge/spec/plain relates-to knowledge/spec/leaky key {reason} \u{2028}next\r\u{1b}[2J\u{7}end\n"
    );
    let taken = suggest_from(&fx, &answer);
    assert!(taken.ok(), "{}", taken.report());
    outputs.push(("suggest --from".to_string(), taken.combined()));
    ask(&mut outputs);
    let list = fx.knowledge_path().join("knowledge/link-review.json");
    let mut stored = Vec::new();
    strings(
        &parsed(&std::fs::read_to_string(list).expect("list")),
        &mut stored,
    );
    outputs.push(("stored suggestion".to_string(), stored.join("\n")));
    let listed = waiting(&fx);
    let id = id_of(&listed, "knowledge/spec/plain", "knowledge/spec/leaky");
    note(&mut outputs, &["knowledge", "review", "--accept", &id]);
    ask(&mut outputs);
    let accepted = std::fs::read_to_string(fx.page_file("knowledge/spec/plain")).expect("plain");
    assert!(accepted.contains("reason:"), "{accepted}");
    outputs.push(("accepted reason".to_string(), accepted));
    let mut server = Server::start(&fx, &[], &fx.home.join("server.log"));
    outputs.push((
        "explore".to_string(),
        knowledge_part(&server.explore("settle_bill")),
    ));
    outputs.push((
        "impact_analysis".to_string(),
        knowledge_part(&server.impact("settle_bill")),
    ));

    let control = |c: char| (c.is_control() && c != '\n') || c == '\u{2028}';
    for (label, output) in &outputs {
        for secret in &secrets {
            assert!(
                !output.contains(secret.as_str()),
                "{label} holds a secret: {output:?}"
            );
        }
        assert!(
            !output.contains(control),
            "{label} holds a control character: {output:?}"
        );
    }
    let marked = |label: &str, text: &str| {
        let found = outputs
            .iter()
            .any(|(at, out)| at == label && out.contains(&format!("{text}[REDACTED_SECRET]")));
        assert!(found, "no mark after {text:?} in {label}: {outputs:?}");
    };
    marked("knowledge related knowledge/spec/leaky", "gone-");
    marked("knowledge suggest", "Keys ");
    marked("knowledge suggest", "with ");
    marked("impact settle_bill", "Keys ");
    marked("impact settle_bill", "Open ");
    marked("explore", "Keys ");
    marked("knowledge review", "key ");
    marked("stored suggestion", "key ");
    marked("accepted reason", "key ");
}

#[test]
fn logs_and_metrics_hold_no_entry_text() {
    const MARKER: &str = "qzmark";
    let twice = "def qzmark_twice():\n    return 1\n";
    let fx = project(
        "quiet-logs",
        &[SETTLE[0], ("one.py", twice), ("two.py", twice)],
    );
    let loud: Env = &[
        ("CAIRN_TELEMETRY", "on"),
        ("RUST_LOG", "trace"),
        ("CAIRN_LOG", "trace"),
    ];
    let ids = ["knowledge/spec/a", "knowledge/spec/b", "knowledge/spec/c"];
    for id in ids {
        entry(
            &fx,
            id,
            "title: qzmarktitle\nrelates_to:\n  - {concept_id: knowledge/spec/qzmarkgone}\n",
            "qzmarkbody: ask `settle_bill` and `qzmark_twice`.",
        );
    }
    let logs = fx.home.join("logs");
    std::fs::create_dir_all(&logs).expect("logs");
    let mut printed = 0;
    let mut run = |args: &[&str], succeeds: bool| {
        let run = cairn_env(&fx, loud, args);
        assert_eq!(run.ok(), succeeds, "{args:?}: {}", run.report());
        printed += usize::from(run.combined().contains(MARKER));
        run.stdout
    };
    let doc = fx.write(
        "doc.md",
        b"# qzmarktitle doc\n\nqzmarkbody `settle_bill` `qzmark_twice`\n",
    );
    let answer = fx.write_ws(
        "answer.txt",
        format!(
            "{a} relates-to {b} qzmarkreason one\n{c} relates-to {b} qzmarkreason two\n",
            a = ids[0],
            b = ids[1],
            c = ids[2]
        )
        .as_bytes(),
    );
    let bad = fx.write_ws(
        "bad.txt",
        format!(
            "{} likes {} qzmarkreason\nqzmarkgone relates-to {} x\n",
            ids[0], ids[1], ids[0]
        )
        .as_bytes(),
    );
    let broken = fx.write_ws("broken.kg", b"not a store");

    run(&["index", "--workspace", text_of(&fx.ws)], true);
    run(&["sync"], true);
    run(&["knowledge", "rebuild"], true);
    run(&["knowledge", "rebuild", "--db", text_of(&broken)], false);
    run(&["knowledge", "import", text_of(&doc)], true);
    run(
        &["knowledge", "import", text_of(&fx.docs.join("absent.md"))],
        false,
    );
    run(&["knowledge", "related", ids[0]], true);
    run(&["knowledge", "related", "knowledge/spec/absent"], false);
    run(&["knowledge", "suggest"], true);
    run(&["knowledge", "suggest", "--limit", "0"], false);
    run(&["knowledge", "suggest", "--from", text_of(&answer)], true);
    run(&["knowledge", "suggest", "--from", text_of(&bad)], false);
    let listed = parsed(&run(&["knowledge", "review", "--json"], true));
    let listed = listed.as_array().expect("suggestions");
    let (accept, reject) = (id_of(listed, ids[0], ids[1]), id_of(listed, ids[2], ids[1]));
    let target = fx.page_file(ids[0]);
    let permissions = std::fs::metadata(&target).expect("meta").permissions();
    let mut locked = permissions.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&target, locked).expect("lock");
    run(&["knowledge", "review", "--accept", &accept], false);
    std::fs::set_permissions(&target, permissions).expect("unlock");
    run(&["knowledge", "review", "--accept", &accept], true);
    run(&["knowledge", "review", "--drop", &reject], true);
    run(&["knowledge", "review", "--drop", "ffffffff"], false);
    run(&["impact", "settle_bill", "--json"], false);
    run(&["impact", "absent_symbol"], false);
    assert!(printed > 0, "no command met a marker");
    let mut server = Server::start(&fx, loud, &logs.join("server.log"));
    assert!(server.explore("settle_bill").contains(MARKER));
    assert!(server.impact("settle_bill").contains(MARKER));
    server.impact("absent_symbol");
    drop(server);

    let metrics: Vec<String> = ["tool_metrics", "events", "build_runs"]
        .iter()
        .flat_map(|table| rows(&fx.db, &format!("SELECT * FROM {table}")))
        .collect();
    assert!(
        metrics.iter().any(|row| row.contains("impact_analysis")),
        "{metrics:?}"
    );
    for row in &metrics {
        assert!(!row.to_lowercase().contains(MARKER), "metrics: {row}");
    }
    let mut folders = vec![fx.home.clone()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let path = item.expect("item").path();
            if path == fx.ws {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).expect("file");
            let text = String::from_utf8_lossy(&bytes).to_lowercase();
            assert!(!text.contains(MARKER), "{}: {text}", path.display());
        }
    }
    let log = std::fs::read_to_string(fx.knowledge_path().join("log.md")).expect("knowledge log");
    let line = Regex::new(r"^- \S+ \| \w+ \| [a-z0-9/_-]+$").expect("pattern");
    for written in log.lines().filter(|l| l.starts_with("- ")) {
        assert!(
            line.is_match(written) && !written.contains(MARKER),
            "{written}"
        );
    }
    assert!(log.contains(ids[0]), "{log}");
}

/// The names of the code that `entry` is linked to.
fn code_of(fx: &DocFixture, entry: &str) -> Vec<String> {
    let listed = parsed(&stdout(fx, &["knowledge", "related", entry, "--json"]));
    let rows = listed.as_array().expect("neighbours");
    rows.iter()
        .filter_map(|row| row["ref"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn links_come_from_the_stored_text() {
    let fx = project(
        "stored-text",
        &[(
            "pay.py",
            "def settle_bill():\n    return 1\n\n\ndef refund_order():\n    return 2\n",
        )],
    );
    let edited = fx.write("edited.md", b"# Edited\n\nAsk `settle_bill`.\n");
    let removed = fx.write("removed.md", b"# Removed\n\nAsk `settle_bill`.\n");
    stdout(&fx, &["knowledge", "import", text_of(&fx.docs)]);
    std::fs::write(&edited, "# Edited\n\nAsk `refund_order`.\n").expect("edit");
    std::fs::remove_file(removed).expect("remove");
    stdout(&fx, &["sync"]);
    stdout(&fx, &["knowledge", "rebuild"]);
    assert_eq!(code_of(&fx, "wiki/documents/edited"), ["settle_bill"]);
    assert_eq!(code_of(&fx, "wiki/documents/removed"), ["settle_bill"]);
    stdout(&fx, &["knowledge", "import", text_of(&edited)]);
    assert_eq!(code_of(&fx, "wiki/documents/edited"), ["refund_order"]);
}

/// The body of an entry file, or nothing when its frontmatter is not whole.
fn body_of(text: &str) -> Option<&str> {
    Some(text.strip_prefix("---\n")?.split_once("\n---\n")?.1.trim())
}

/// Run all commands at once and return each with its result.
fn at_once(fx: &DocFixture, commands: Vec<Vec<String>>) -> Vec<(Vec<String>, Run)> {
    std::thread::scope(|scope| {
        let started: Vec<_> = commands
            .into_iter()
            .map(|command| {
                scope.spawn(move || {
                    let args: Vec<&str> = command.iter().map(String::as_str).collect();
                    let run = cairn(fx, &args);
                    (command, run)
                })
            })
            .collect();
        started
            .into_iter()
            .map(|run| run.join().expect("run"))
            .collect()
    })
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_string).collect()
}

#[test]
fn commands_at_the_same_time_lose_nothing() {
    let id = |name: String| format!("knowledge/spec/{name}");
    let pairs: Vec<(String, String)> = (0..20)
        .map(|i| {
            let from = if i < 10 {
                "hub".to_string()
            } else {
                format!("s{i:02}")
            };
            (id(from), id(format!("t{i:02}")))
        })
        .collect();
    let extra: Vec<(String, String)> = (0..4)
        .map(|i| (id(format!("u{i}")), id(format!("v{i}"))))
        .collect();
    let lines = |list: &[(String, String)]| -> String {
        list.iter()
            .map(|(from, to)| format!("{from} relates-to {to} because\n"))
            .collect()
    };
    let body = "Ask `settle_bill`.";
    for round in 0..10 {
        let fx = project(&format!("at-once-{round}"), SETTLE);
        for (from, to) in pairs.iter().chain(&extra) {
            entry(&fx, from, "", body);
            entry(&fx, to, "", body);
        }
        stdout(&fx, &["sync"]);
        let taken = suggest_from(&fx, &lines(&pairs));
        assert!(taken.ok(), "{}", taken.report());
        let listed = waiting(&fx);
        let ids: Vec<String> = pairs.iter().map(|(a, b)| id_of(&listed, a, b)).collect();

        let mut commands: Vec<Vec<String>> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let decision = if i % 2 == 0 { "--accept" } else { "--drop" };
                words(&format!("knowledge review {decision} {id}"))
            })
            .collect();
        for (i, half) in extra.chunks(2).enumerate() {
            let file = fx.write_ws(&format!("answer{i}.txt"), lines(half).as_bytes());
            commands.push(words(&format!(
                "knowledge suggest --from {}",
                text_of(&file)
            )));
        }
        for i in 0..4 {
            commands.push(words(&format!(
                "memory record decision Memo{i} --body settle_bill{i}"
            )));
            commands.push(words(&format!(
                "knowledge add --title Added{i} --body settle_bill"
            )));
        }
        let file = fx.write("brought.md", b"# Brought\n\nAsk `settle_bill`.\n");
        commands.push(words(&format!("knowledge import {}", text_of(&file))));
        commands.extend([words("sync"), words("sync")]);
        let done = at_once(&fx, commands);

        let succeeded: Vec<&[String]> = done
            .iter()
            .filter(|(_, run)| run.ok())
            .map(|(command, _)| command.as_slice())
            .collect();
        let failed: Vec<String> = done
            .iter()
            .filter(|(_, run)| !run.ok())
            .map(|(command, run)| format!("{command:?}: {}", run.report()))
            .collect();
        assert!(failed.len() < 5, "round {round}: {failed:?}");
        let files = entry_files(&fx);
        for (name, (text, _)) in &files {
            assert!(
                body_of(text).is_some(),
                "round {round}: {name} is not whole: {text:?}"
            );
        }
        for (from, to) in pairs.iter().chain(&extra) {
            for name in [from, to] {
                assert_eq!(body_of(&files[name].0), Some(body), "round {round}: {name}");
            }
        }
        let after = waiting(&fx);
        let waits = |from: &str, to: &str| {
            after
                .iter()
                .filter(|r| r["from"] == from && r["to"] == to)
                .count()
        };
        let links = |from: &str, to: &str| {
            files[from]
                .0
                .matches(&format!("concept_id: {to}\n"))
                .count()
        };
        let mut dropped = Vec::new();
        for ((from, to), id) in pairs.iter().zip(&ids) {
            let decided = succeeded.iter().find(|c| c.last() == Some(id));
            let state = (waits(from, to), links(from, to));
            match decided.map(|c| c[2].as_str()) {
                Some("--accept") => assert_eq!(state, (0, 1), "round {round}: accept {from} {to}"),
                Some(_) => {
                    assert_eq!(state, (0, 0), "round {round}: drop {from} {to}");
                    dropped.push((from.clone(), to.clone()));
                }
                None => assert_eq!(state.0 + state.1, 1, "round {round}: {from} {to}"),
            }
        }
        for (i, half) in extra.chunks(2).enumerate() {
            let file = format!("answer{i}.txt");
            if succeeded
                .iter()
                .any(|c| c.last().is_some_and(|a| a.ends_with(&file)))
            {
                for (from, to) in half {
                    assert_eq!(
                        waits(from, to),
                        1,
                        "round {round}: {from} {to} in {after:?}"
                    );
                }
            }
        }
        let distinct: BTreeSet<&str> = after.iter().map(|r| field(r, "id")).collect();
        assert_eq!(distinct.len(), after.len(), "round {round}: {after:?}");
        let holding = |title: &str| {
            let line = format!("title: {title}\n");
            files
                .values()
                .filter(|(text, _)| text.contains(&line))
                .count()
        };
        for command in &succeeded {
            let title = match command.get(..2).unwrap_or_default().join(" ").as_str() {
                "memory record" => command[3].clone(),
                "knowledge add" => command[3].clone(),
                "knowledge import" => "Brought".to_string(),
                _ => continue,
            };
            assert_eq!(
                holding(&title),
                1,
                "round {round}: {title} in {:?}",
                files.keys()
            );
        }
        let again = suggest_from(&fx, &lines(&dropped));
        assert_eq!(
            again.stdout.matches("dropped before").count(),
            dropped.len(),
            "{}",
            again.report()
        );
        assert_links_equal_a_rebuild(&fx, &format!("round {round}"));
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("read folder") {
        let item = item.expect("item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target);
        } else {
            std::fs::copy(item.path(), target).expect("copy");
        }
    }
}

/// Put the knowledge folder and the store back as they were saved.
fn restore(fx: &DocFixture, saved: &Path) {
    let _ = std::fs::remove_dir_all(fx.knowledge_path());
    for name in ["store.kg", "store.kg-wal", "store.kg-shm"] {
        let _ = std::fs::remove_file(fx.ws.join(name));
        if saved.join(name).exists() {
            std::fs::copy(saved.join(name), fx.ws.join(name)).expect("store");
        }
    }
    copy_tree(&saved.join("knowledge"), &fx.knowledge_path());
}

/// Entry texts without the times and the random id ending, which differ between two runs.
fn masked(fx: &DocFixture) -> BTreeMap<String, String> {
    let times = Regex::new(r"\d{4}-\d\d-\d\d(T[0-9:.+Z-]+)?").expect("times");
    let ending = Regex::new(r"(promoted-[a-z-]*mover)-[0-9a-f]{6}").expect("ending");
    let mask = |text: &str| {
        let text = times.replace_all(text, "TIME");
        ending.replace_all(&text, "$1-N").into_owned()
    };
    entry_files(fx)
        .into_iter()
        .map(|(id, (text, _))| (mask(&id), mask(&text)))
        .collect()
}

/// Start the command and kill it when `reached` says so or it ends by itself.
fn run_until(fx: &DocFixture, args: &[&str], reached: &dyn Fn(Duration) -> bool) {
    let mut command = cairn_command(&fx.home, Some(&fx.ws), &env_with(fx, &[]), args);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let started = Instant::now();
    let mut child = command.spawn().expect("spawn");
    while child.try_wait().expect("state").is_none() && !reached(started.elapsed()) {
        std::hint::spin_loop();
    }
    let _ = child.kill();
    child.wait().expect("wait");
}

#[test]
fn a_stopped_write_leaves_whole_files() {
    const MOMENTS: u32 = 24;
    let fx = project("stopped", SETTLE);
    let mover = "memory/tribal/mover";
    entry(&fx, mover, "", "Ask `settle_bill` before moving.");
    let holder = |i: usize| format!("knowledge/spec/h{i:02}");
    let accepted = format!(
        "relates_to:\n  - {{concept_id: {mover}, relation: relates-to, kind: inferred, reason: kept}}\n"
    );
    for i in 0..40 {
        entry(&fx, &holder(i), &accepted, "Holds an accepted link.");
    }
    let [first, second, third] =
        ["first", "second", "third"].map(|n| format!("knowledge/spec/{n}"));
    for id in [&first, &second, &third] {
        entry(&fx, id, "", "Waits for a decision.");
    }
    for i in 0..6 {
        fx.write(
            &format!("doc{i}.md"),
            format!("# Doc {i}\n\nAsk `settle_bill`.\n").as_bytes(),
        );
    }
    stdout(&fx, &["sync"]);
    let taken = suggest_from(
        &fx,
        &format!("{first} relates-to {second} to accept\n{third} relates-to {mover} to follow\n"),
    );
    assert!(taken.ok(), "{}", taken.report());
    let accept = id_of(&waiting(&fx), &first, &second);
    let saved = fx.home.join("saved");
    copy_tree(&fx.ws, &saved);
    let docs = text_of(&fx.docs).to_string();
    let commands: [Vec<&str>; 4] = [
        vec!["knowledge", "review", "--accept", &accept],
        vec!["memory", "promote", mover],
        vec!["knowledge", "import", &docs],
        vec!["knowledge", "rebuild"],
    ];
    let first_file = fx.page_file(&first);
    let first_text = std::fs::read(&first_file).expect("first");
    let mover_file = fx.page_file(mover);
    let page = fx.page_file("wiki/documents/doc0");
    // The first moment at which each command has changed a file.
    let changed: [&dyn Fn() -> bool; 3] = [
        &|| std::fs::read(&first_file).is_ok_and(|text| text != first_text),
        &|| !mover_file.exists(),
        &|| page.exists(),
    ];
    let old = masked(&fx);
    for (n, command) in commands.iter().enumerate() {
        restore(&fx, &saved);
        let started = Instant::now();
        stdout(&fx, command);
        let whole = started.elapsed();
        let new = masked(&fx);
        for moment in 0..=MOMENTS {
            restore(&fx, &saved);
            let when = match (moment, changed.get(n)) {
                (MOMENTS, Some(changed)) => {
                    run_until(&fx, command, &|_| changed());
                    format!("{command:?} killed at its first change")
                }
                _ => {
                    let after = whole * moment / MOMENTS;
                    run_until(&fx, command, &|elapsed| elapsed >= after);
                    format!("{command:?} killed after {after:?}")
                }
            };
            let now = masked(&fx);
            for (id, text) in &now {
                let known = [old.get(id), new.get(id)].contains(&Some(text));
                assert!(known, "{when}: {id} is neither old nor new: {text:?}");
            }
            for id in old.keys().filter(|id| !now.contains_key(*id)) {
                assert!(id == mover, "{when}: {id} is missing");
                assert!(
                    now.keys().any(|id| id.contains("promoted")),
                    "{when}: {id} is gone"
                );
            }
            stdout(&fx, &["sync"]);
            let listed = waiting(&fx);
            let waits = |from: &str| listed.iter().filter(|r| r["from"] == from).count();
            let linked = std::fs::read_to_string(&first_file).expect("first");
            let linked = linked.matches(&format!("concept_id: {second}\n")).count();
            assert_eq!(waits(&first) + linked, 1, "{when}: {listed:?}");
            assert_eq!(
                waits(&third),
                1,
                "{when}: the suggestion is lost: {listed:?}"
            );
            assert_links_equal_a_rebuild(&fx, &when);
        }
    }
}
