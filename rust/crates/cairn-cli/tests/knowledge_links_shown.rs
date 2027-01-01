//! Where the links of entries show: impact, explore and the neighbour list.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use regex::Regex;
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, Run, cairn_command};
use serde_json::{Value, json};

const SOURCES: &[(&str, &str)] = &[
    (
        "shop/orders.py",
        "def cancel_order(order):\n    return order\n\n\ndef close_day(order):\n    return cancel_order(order)\n",
    ),
    ("shop/gateway.py", "def ping_gateway():\n    return 1\n"),
    (
        "shop/card.py",
        "def refund(order):\n    return order\n\n\ndef settle(order):\n    return refund(order)\n",
    ),
    ("shop/cash.py", "def refund(order):\n    return order\n"),
    ("shop/stock.py", "def reserve_stock(sku):\n    return sku\n"),
    (
        "shop/parcel.py",
        "def weigh_parcel(parcel):\n    return parcel\n\n\ndef label_parcel(parcel):\n    return parcel\n",
    ),
    (
        "shop/admin/tools.py",
        "def purge_cache():\n    return None\n",
    ),
];

fn project(tag: &str) -> DocFixture {
    let fx = DocFixture::new(tag);
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    for (path, text) in SOURCES {
        fx.write_ws(&format!("repo/{path}"), text.as_bytes());
    }
    fx
}

fn entry(fx: &DocFixture, id: &str, day: &str, fields: &str, body: &str) {
    let title = id.rsplit('/').next().expect("name");
    let kind = match id.split('/').collect::<Vec<_>>()[..] {
        ["wiki", ..] => "type: Document\n".to_string(),
        ["memory", tier, _] => format!(
            "type: Tribal-decision\nmemory_type: decision\nmemory_tier: {tier}\nmemory_status: {tier}\nmemory_score: 0.7\n"
        ),
        _ => "type: Knowledge-spec\n".to_string(),
    };
    let text =
        format!("---\n{kind}title: {title}\ntimestamp: {day}T00:00:00Z\n{fields}---\n\n{body}\n");
    std::fs::create_dir_all(fx.knowledge_path().join(id).parent().expect("folder"))
        .expect("entry folder");
    std::fs::write(fx.page_file(id), text).expect("entry");
}

fn cairn(fx: &DocFixture, args: &[&str]) -> Run {
    fx.run(&[("CAIRN_KNOWLEDGE", &fx.knowledge)], args)
}

fn on_store(fx: &DocFixture, args: &[&str]) -> Run {
    cairn(fx, &[args, &["--db", &fx.db]].concat())
}

fn stdout(fx: &DocFixture, args: &[&str]) -> String {
    let run = on_store(fx, args);
    assert!(run.ok(), "{args:?}: {}", run.report());
    run.stdout
}

fn parsed(fx: &DocFixture, args: &[&str]) -> Value {
    serde_json::from_str(&stdout(fx, args)).expect("json")
}

fn index(fx: &DocFixture) {
    stdout(fx, &["index", "--workspace", fx.ws.to_str().expect("utf8")]);
}

fn texts<'a>(rows: &'a Value, key: &str) -> Vec<&'a str> {
    rows.as_array()
        .expect("rows")
        .iter()
        .map(|row| row[key].as_str().unwrap_or_default())
        .collect()
}

fn linked(fx: &DocFixture, symbol: &str) -> Vec<String> {
    let run = on_store(fx, &["impact", symbol, "--json"]);
    let answer: Value = serde_json::from_str(&run.stdout).expect("json");
    let Some(knowledge) = answer.get("knowledge") else {
        return Vec::new();
    };
    assert_eq!(
        knowledge["total"],
        knowledge["rows"].as_array().expect("rows").len()
    );
    let mut ids: Vec<String> = texts(&knowledge["rows"], "id")
        .into_iter()
        .map(str::to_string)
        .collect();
    ids.sort();
    ids
}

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
            &[("CAIRN_KNOWLEDGE", &fx.knowledge)],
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

    fn call(&mut self, tool: &str, arguments: Value) -> (String, Value) {
        let reply = self.client.call_tool(tool, arguments);
        let text = reply["result"]["content"][0]["text"].as_str();
        let text = text
            .unwrap_or_else(|| panic!("{tool}: {reply}"))
            .to_string();
        (text, reply["result"]["isError"].clone())
    }

    fn explore(&mut self, query: &str) -> String {
        self.call("explore", json!({"query": query})).0
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn impact_lists_linked_entries_in_order_and_cuts_at_five() {
    let fx = project("shown-order");
    let names = "Ask `cancel_order` first.";
    entry(&fx, "knowledge/spec/refund-window", "2026-01-05", "", names);
    entry(&fx, "memory/tribal/stock-first", "2026-01-04", "", names);
    entry(&fx, "knowledge/spec/b-rule", "2026-01-03", "", names);
    entry(&fx, "knowledge/spec/a-rule", "2026-01-03", "", names);
    let both = "See `cancel_order` in `shop/orders.py`.";
    entry(&fx, "wiki/documents/cancel-rules", "2026-01-02", "", both);
    let file = "The file `shop/orders.py`.";
    entry(&fx, "knowledge/spec/file-old", "2026-02-01", "", file);
    let resource = "resource: shop/orders.py\n";
    entry(
        &fx,
        "memory/tribal/file-new",
        "2026-02-02",
        resource,
        "Note.",
    );
    index(&fx);

    let text = stdout(&fx, &["impact", "cancel_order"]);
    let (above, part) = text.split_once("\nKnowledge (").expect("part");
    assert!(above.contains("close_day"), "{text}");
    assert_eq!(
        part,
        "7):\n\
         \x20 refund-window  [spec]\n\
         \x20     knowledge/spec/refund-window  names cancel_order (code name)\n\
         \x20 stock-first  [memory, decision]\n\
         \x20     memory/tribal/stock-first  names cancel_order (code name)\n\
         \x20 a-rule  [spec]\n\
         \x20     knowledge/spec/a-rule  names cancel_order (code name)\n\
         \x20 b-rule  [spec]\n\
         \x20     knowledge/spec/b-rule  names cancel_order (code name)\n\
         \x20 cancel-rules  [document]\n\
         \x20     wiki/documents/cancel-rules  names cancel_order (code name)\n\
         \x20 ... and 2 more (7 in total); --json lists all\n"
    );

    let row = |id: &str, kind: &str, target: &str, target_kind: &str, origin: &str| {
        let title = id.rsplit('/').next();
        json!({"id": id, "title": title, "type": kind, "target": target,
               "target_kind": target_kind, "origin": origin})
    };
    let symbol = |id: &str, kind: &str| row(id, kind, "cancel_order", "symbol", "code name");
    let answer = parsed(&fx, &["impact", "cancel_order", "--json"]);
    let mut keys: Vec<&String> = answer.as_object().expect("object").keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["cycles", "impacted", "knowledge", "total", "truncated"]
    );
    assert_eq!(
        answer["knowledge"],
        json!({"total": 7, "rows": [
            symbol("knowledge/spec/refund-window", "spec"),
            symbol("memory/tribal/stock-first", "memory, decision"),
            symbol("knowledge/spec/a-rule", "spec"),
            symbol("knowledge/spec/b-rule", "spec"),
            symbol("wiki/documents/cancel-rules", "document"),
            row("memory/tribal/file-new", "memory, decision", "repo/shop/orders.py", "file", "resource"),
            row("knowledge/spec/file-old", "spec", "repo/shop/orders.py", "file", "path"),
        ]})
    );

    stdout(
        &fx,
        &["knowledge", "remove", "knowledge/spec/refund-window"],
    );
    stdout(&fx, &["memory", "forget", "memory/tribal/stock-first"]);
    let text = stdout(&fx, &["impact", "cancel_order"]);
    let (_, part) = text.split_once("\nKnowledge (").expect("part");
    let ids: Vec<&str> = part
        .lines()
        .filter_map(|line| line.strip_prefix("      "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(
        ids,
        [
            "knowledge/spec/a-rule",
            "knowledge/spec/b-rule",
            "wiki/documents/cancel-rules",
            "memory/tribal/file-new",
            "knowledge/spec/file-old",
        ]
    );
    assert!(
        part.ends_with("about repo/shop/orders.py (path)\n"),
        "{part}"
    );
}

#[test]
fn impact_shows_entries_without_callers_and_for_all_definitions() {
    let fx = project("shown-definitions");
    entry(
        &fx,
        "knowledge/spec/ping",
        "2026-01-01",
        "",
        "`ping_gateway`",
    );
    entry(&fx, "knowledge/spec/settle", "2026-01-01", "", "`settle()`");
    let flows = [
        ("Card refunds", "shop/card.py"),
        ("Cash refunds", "shop/cash.py"),
    ];
    for (title, file) in flows {
        let step = format!("Refund::Pay back::refund::{file}");
        let args = [
            "knowledge",
            "workflow",
            "add",
            "--title",
            title,
            "--step",
            &step,
        ];
        let run = cairn(&fx, &args);
        assert!(run.ok(), "{}", run.report());
    }
    index(&fx);

    let alone = on_store(&fx, &["impact", "ping_gateway"]);
    assert_eq!(alone.code, Some(1), "{}", alone.report());
    assert_eq!(alone.stderr, "No impacted symbols for 'ping_gateway'.\n");
    assert_eq!(
        alone.stdout,
        "Knowledge (1):\n  ping  [spec]\n      knowledge/spec/ping  names ping_gateway (code name)\n"
    );

    assert!(linked(&fx, "settle").contains(&"knowledge/spec/settle".to_string()));
    let text = stdout(&fx, &["impact", "refund"]);
    assert!(text.contains("settle"), "settle calls refund: {text}");
    assert_eq!(
        linked(&fx, "refund"),
        [
            "knowledge/workflow/card-refunds",
            "knowledge/workflow/cash-refunds",
        ]
    );
}

#[test]
fn only_current_entries_show_at_the_code() {
    let fx = project("shown-current");
    let in_graph = [
        ("knowledge/spec/current", ""),
        ("memory/raw/raw", ""),
        ("memory/archived/archived", ""),
        ("memory/tribal/replaced", "memory_is_latest: false\n"),
        (
            "memory/tribal/expired",
            "valid_until: 2020-01-01T00:00:00Z\n",
        ),
    ];
    let unreviewed = ["memory/pending/pending", "memory/drafts/draft"];
    let names = "`reserve_stock`";
    for (id, fields) in in_graph {
        entry(&fx, id, "2026-01-01", fields, names);
    }
    for id in unreviewed {
        entry(&fx, id, "2026-01-01", "", names);
    }
    index(&fx);
    let mut server = Server::start(&fx);

    assert_eq!(linked(&fx, "reserve_stock"), ["knowledge/spec/current"]);
    let text = on_store(&fx, &["impact", "reserve_stock"]).stdout;
    assert!(text.contains("Knowledge (1):\n"), "{text}");
    let answer = server.explore("reserve_stock");
    assert!(
        answer.contains("=== Knowledge (1) ===\n  current  [spec]\n"),
        "{answer}"
    );

    stdout(&fx, &["knowledge", "remove", "knowledge/spec/current"]);
    assert_eq!(linked(&fx, "reserve_stock"), [""; 0]);
    let run = on_store(&fx, &["impact", "reserve_stock"]);
    assert!(!run.combined().contains("Knowledge"), "{}", run.report());
    let answer = server.explore("reserve_stock");
    assert!(!answer.contains("=== Knowledge"), "{answer}");

    for (id, _) in &in_graph[1..] {
        let rows = parsed(&fx, &["knowledge", "related", id, "--json"]);
        assert_eq!(texts(&rows, "ref"), ["reserve_stock"], "{id}");
    }
    for id in unreviewed {
        let run = on_store(&fx, &["knowledge", "related", id]);
        assert_eq!(run.code, Some(1), "{}", run.report());
    }
}

#[test]
fn explore_shows_no_entry_twice() {
    const QUERY: &str = "how do weigh_parcel and label_parcel work";
    let fx = project("shown-explore");
    let weigh = "Use `weigh_parcel`.";
    let label = "Use `label_parcel`.";
    entry(&fx, "knowledge/spec/scales", "2026-01-03", "", weigh);
    entry(&fx, "knowledge/spec/grams", "2026-01-01", "", weigh);
    let preferred = "memory_stance: preferred\n";
    let body = "Parcel: `weigh_parcel` comes first.\n\nHow to apply: weigh before the label.";
    entry(
        &fx,
        "memory/tribal/weigh-first",
        "2026-01-02",
        preferred,
        body,
    );
    entry(&fx, "knowledge/spec/stickers", "2026-03-03", "", label);
    let body = "Parcel: `label_parcel` prints once.\n\nHow to apply: print one label per parcel.";
    entry(
        &fx,
        "memory/tribal/label-once",
        "2026-03-02",
        preferred,
        body,
    );
    entry(&fx, "wiki/documents/printer", "2026-03-01", "", label);
    let others = ["flat", "dry", "sealed", "upright"];
    for word in others {
        let body = format!("Keep each parcel label {word} at the weigh desk.");
        entry(
            &fx,
            &format!("memory/tribal/{word}"),
            "2026-01-01",
            "",
            &body,
        );
    }
    index(&fx);
    let mut server = Server::start(&fx);
    let knowledge = "=== Knowledge (6) ===\n\
        \x20 scales  [spec]\n\
        \x20     knowledge/spec/scales  names weigh_parcel (code name)\n\
        \x20 weigh-first, stance=preferred  [memory, decision]\n\
        \x20     memory/tribal/weigh-first  names weigh_parcel (code name)\n\
        \x20     How to apply: weigh before the label.\n\
        \x20 grams  [spec]\n\
        \x20     knowledge/spec/grams  names weigh_parcel (code name)\n\
        \x20 stickers  [spec]\n\
        \x20     knowledge/spec/stickers  names label_parcel (code name)\n\
        \x20 label-once, stance=preferred  [memory, decision]\n\
        \x20     memory/tribal/label-once  names label_parcel (code name)\n\
        \x20     How to apply: print one label per parcel.\n\
        \x20 ... and 1 more (6 in total)\n\
        === Tribal memory (3) ===\n";
    let check = |answer: &str| {
        let part = &answer[answer.find("=== Knowledge").expect("part")..];
        let tribal = part
            .strip_prefix(knowledge)
            .unwrap_or_else(|| panic!("{answer}"));
        let listed = others
            .iter()
            .filter(|word| tribal.contains(&format!("  {word}")))
            .count();
        assert_eq!(listed, 3, "{tribal}");
        for linked in [
            "scales",
            "grams",
            "weigh-first",
            "stickers",
            "label-once",
            "path-",
        ] {
            assert!(!tribal.contains(linked), "{linked}: {tribal}");
        }
    };

    check(&server.explore(QUERY));

    let arguments = json!({"type": "path", "title": QUERY, "body": "weigh_parcel, label_parcel"});
    let (reply, failed) = server.call("record_memory", arguments);
    assert_ne!(failed, true, "{reply}");
    let answer = server.explore(QUERY);
    assert!(answer.contains("accepted explore path"), "{answer}");
    check(&answer);
    let held = linked(&fx, "weigh_parcel");
    assert!(
        held.iter().any(|id| id.starts_with("memory/tribal/path-")),
        "{held:?}"
    );
}

#[test]
fn a_memory_shown_under_knowledge_counts_as_recalled() {
    let fx = project("shown-recall");
    let resource = "resource: shop/parcel.py\n";
    let body = "Round up to the next full gram.";
    entry(&fx, "memory/tribal/round-up", "2020-01-01", resource, body);
    let body = "The drawer stays locked overnight.";
    entry(&fx, "memory/tribal/drawer", "2020-01-01", "", body);
    index(&fx);

    let answer = Server::start(&fx).explore("weigh_parcel");
    assert!(
        answer.contains("memory/tribal/round-up  about repo/shop/parcel.py"),
        "{answer}"
    );
    assert!(answer.contains("=== Tribal memory (0) ==="), "{answer}");
    let decayed = stdout(&fx, &["memory", "decay"]);

    assert!(fx.page_file("memory/tribal/round-up").is_file());
    assert!(decayed.contains("archived tribal: 1"), "{decayed}");
    assert!(!fx.page_file("memory/tribal/drawer").exists());
}

fn copy_tree(from: &Path, to: &Path, dir: &str) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("fixture folder") {
        let item = item.expect("fixture item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target, dir);
            continue;
        }
        let bytes = std::fs::read(item.path()).expect("fixture file");
        let bytes = match String::from_utf8(bytes) {
            Ok(text) => text.replace("<DIR>", dir).into_bytes(),
            Err(binary) => binary.into_bytes(),
        };
        std::fs::write(target, bytes).expect("copy");
    }
}

fn recorded_project(tag: &str, fixture: &Path) -> DocFixture {
    let mut fx = DocFixture::new(tag);
    let dir = fx.ws.to_str().expect("utf8").to_string();
    fx.db = format!("{dir}/index.kg");
    fx.knowledge = format!("{dir}/.knowledge");
    copy_tree(&fixture.join("project"), &fx.ws.join("repo"), &dir);
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    copy_tree(&fixture.join("bundle"), &fx.knowledge_path(), &dir);
    std::fs::copy(fixture.join("baseline.kg"), &fx.db).expect("store");
    fx
}

fn recorded(fixture: &Path, name: &str) -> Value {
    let text = std::fs::read_to_string(fixture.join("answers").join(name)).expect("answers");
    serde_json::from_str(&text).expect("recorded json")
}

fn code_links(fx: &DocFixture) -> i64 {
    rusqlite::Connection::open(&fx.db)
        .expect("store")
        .query_row("SELECT COUNT(*) FROM knowledge_code_links", [], |row| {
            row.get(0)
        })
        .expect("links built")
}

#[test]
fn answers_without_linked_entries_match_recorded_baseline() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-graph");

    let fx = recorded_project("shown-impact", &fixture);
    let dir = fx.ws.to_str().expect("utf8");
    let cases = recorded(&fixture, "impact.json");
    let padding = Regex::new(r"(\S) {2,}").expect("pattern");
    let colon = Regex::new(r"(?m)^((?:Depth|Inferred) .*):$").expect("pattern");
    let layout = |text: &str| {
        padding
            .replace_all(&colon.replace_all(text, "$1"), "$1  ")
            .into_owned()
    };
    for case in cases.as_array().expect("cases") {
        let args: Vec<String> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|arg| arg.as_str().expect("arg").replace("<DIR>", dir))
            .collect();
        let run = cairn(&fx, &args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(run.code.map(i64::from), case["exit"].as_i64(), "{args:?}");
        assert_eq!(run.stderr.replace(dir, "<DIR>"), case["stderr"], "{args:?}");
        match case.get("json") {
            Some(expected) => {
                let answer: Value = serde_json::from_str(&run.stdout).expect("json");
                assert_eq!(&answer, expected, "{args:?}");
            }
            None => assert_eq!(
                layout(&run.stdout.replace(dir, "<DIR>")),
                layout(case["stdout"].as_str().expect("stdout")),
                "{args:?}"
            ),
        }
    }
    assert!(code_links(&fx) > 0);

    let fx = recorded_project("shown-mcp", &fixture);
    let dir = fx.ws.to_str().expect("utf8");
    let mut server = Server::start(&fx);
    let answers = recorded(&fixture, "mcp.json");
    for case in answers["calls"].as_array().expect("calls") {
        let tool = case["tool"].as_str().expect("tool");
        let (text, failed) = server.call(tool, case["arguments"].clone());
        // The one answer that named the removed `fuzzy` parameter.
        let recorded = case["result"].as_str().expect("result").replace(
            "retry fuzzy=True before concluding unused.",
            "run callers to see name matches before concluding unused.",
        );
        assert_eq!(text.replace(dir, "<DIR>"), recorded, "{case}");
        assert_eq!(failed, case["isError"], "{case}");
    }
    assert!(code_links(&fx) > 0);
}

fn neighbours_project(tag: &str) -> DocFixture {
    let fx = project(tag);
    let accepted = |id: &str| {
        format!(
            "relates_to:\n- concept_id: {id}\n  relation: relates-to\n  kind: inferred\n  reason: same rule\n"
        )
    };
    let main = "knowledge/spec/cancel-rules";
    let body = "See [the policy](knowledge/spec/refund-policy.md), knowledge/spec/store-hours \
                and knowledge/spec/old-window. It is about `cancel_order`, `shop/stock.py` and \
                `shop/admin/`, not `refund()` or [returns](../rules/returns.md).";
    let fields = accepted("memory/tribal/stock-goes-back");
    entry(&fx, main, "2026-01-01", &fields, body);
    entry(
        &fx,
        "knowledge/spec/refund-policy",
        "2026-01-01",
        "",
        "Text.",
    );
    entry(&fx, "knowledge/spec/store-hours", "2026-01-01", "", main);
    let superseded = "doc_status: superseded\n";
    entry(
        &fx,
        "knowledge/spec/old-window",
        "2026-01-01",
        superseded,
        "Text.",
    );
    let fields = accepted(main);
    entry(
        &fx,
        "memory/tribal/stock-goes-back",
        "2026-01-01",
        &fields,
        "Text.",
    );
    entry(&fx, "memory/archived/old-rules", "2026-01-01", "", main);
    entry(&fx, "memory/drafts/idea", "2026-01-01", "", main);
    entry(&fx, "knowledge/spec/lonely", "2026-01-01", "", "`refund()`");
    fx
}

#[test]
fn neighbours_show_direction_origin_and_reason() {
    let fx = neighbours_project("shown-neighbours");
    index(&fx);

    assert_eq!(
        stdout(
            &fx,
            &["knowledge", "related", "knowledge/spec/cancel-rules"]
        ),
        "8 neighbours of 'knowledge/spec/cancel-rules'\n\
         Entries\n\
         \x20 -> references  old-window  knowledge/spec/old-window  (entry id)  [replaced]\n\
         \x20 -> references  refund-policy  knowledge/spec/refund-policy  (markdown link)\n\
         \x20 <-> references  store-hours  knowledge/spec/store-hours  (entry id)\n\
         \x20 <-> relates-to  stock-goes-back  memory/tribal/stock-goes-back  (accepted: same rule)\n\
         \x20 <- references  old-rules  memory/archived/old-rules  (entry id)  [archived]\n\
         Code\n\
         \x20 -> references  symbol cancel_order  repo/shop/orders.py:1  (code name)\n\
         \x20 -> references  file repo/shop/stock.py  (path)\n\
         \x20 -> references  folder repo/shop/admin  (path)\n\
         Not linked\n\
         \x20 ../rules/returns.md: no such entry\n\
         \x20 refund: fits 2 symbols\n"
    );
    assert_eq!(
        stdout(&fx, &["knowledge", "related", "knowledge/spec/lonely"]),
        "No links for 'knowledge/spec/lonely'.\nNot linked\n  refund: fits 2 symbols\n"
    );
}

#[test]
fn neighbour_json_keeps_its_shape_and_gains_code() {
    let fx = neighbours_project("shown-json");
    let main = "knowledge/spec/cancel-rules";
    let newer = format!("relates_to:\n- concept_id: {main}\n  relation: supersedes\n");
    entry(
        &fx,
        "memory/tribal/newer-rules",
        "2026-01-01",
        &newer,
        "Text.",
    );
    index(&fx);

    let rows = parsed(&fx, &["knowledge", "related", main, "--json"]);
    let entry_keys = [
        "created_at",
        "direction",
        "doc_id",
        "kind",
        "provenance",
        "reason",
        "relation",
        "target_kind",
        "title",
    ];
    let mut entries = Vec::new();
    let mut code = Vec::new();
    for row in rows.as_array().expect("one array") {
        let mut keys: Vec<&str> = row
            .as_object()
            .expect("row")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        if row["target_kind"] == "entry" {
            assert_eq!(keys, entry_keys, "{row}");
            entries.push((row["doc_id"].as_str().expect("id"), row["reason"].as_str()));
        } else {
            let mut expected = [entry_keys.as_slice(), &["line", "path", "ref"]].concat();
            expected.sort();
            assert_eq!(keys, expected, "{row}");
            assert_eq!(row["doc_id"], Value::Null, "{row}");
            code.push(json!([
                row["target_kind"],
                row["ref"],
                row["path"],
                row["line"]
            ]));
        }
    }
    assert_eq!(
        entries,
        [
            ("knowledge/spec/old-window", None),
            ("knowledge/spec/refund-policy", None),
            ("knowledge/spec/store-hours", None),
            ("memory/tribal/stock-goes-back", Some("same rule")),
            ("memory/archived/old-rules", None),
            ("memory/tribal/newer-rules", None),
        ]
    );
    assert_eq!(
        code,
        [
            json!(["symbol", "cancel_order", "repo/shop/orders.py", 1]),
            json!(["file", "repo/shop/stock.py", "repo/shop/stock.py", null]),
            json!(["folder", "repo/shop/admin", "repo/shop/admin", null]),
        ]
    );

    let unknown = on_store(
        &fx,
        &["knowledge", "related", "knowledge/spec/gone", "--json"],
    );
    assert_eq!(unknown.code, Some(1), "{}", unknown.report());
    let draft = on_store(
        &fx,
        &["knowledge", "related", "memory/drafts/idea", "--json"],
    );
    assert_eq!(draft.code, Some(1), "{}", draft.report());
    assert!(
        draft.stderr.contains("not in the graph until it is kept"),
        "{}",
        draft.report()
    );

    let chain = parsed(&fx, &["knowledge", "chain", main, "--json"]);
    assert_eq!(texts(&chain, "concept_id"), [main]);
    let islands = parsed(&fx, &["knowledge", "islands", "--json"]);
    let members: Vec<&str> = islands
        .as_array()
        .expect("islands")
        .iter()
        .flat_map(|island| island["members"].as_array().expect("members"))
        .map(|member| member.as_str().expect("id"))
        .collect();
    assert!(members.contains(&"knowledge/spec/lonely"), "{members:?}");
    assert!(
        members.iter().all(|id| id.starts_with("knowledge/")),
        "{members:?}"
    );
}
