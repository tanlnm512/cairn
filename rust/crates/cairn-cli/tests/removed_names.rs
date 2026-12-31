//! What a removed name answers, on the command line and over MCP.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant, SystemTime};

use common::{DocFixture, Run, cairn_command, run_cairn};
use serde_json::{Value, json};

struct Server {
    process: Child,
    client: mcp::McpClient,
    instructions: String,
}

impl Server {
    fn start(fx: &DocFixture, mode: &str) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let args = ["serve", "run", mode, "--db", &fx.db, "--port", &port];
        let mut command = cairn_command(&fx.home, Some(&fx.ws), &env(fx), &args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let process = command.spawn().expect("start the server");
        let client = mcp::McpClient::connect(address).expect("client");
        let mut server = Server {
            process,
            client,
            instructions: String::new(),
        };
        let started = Instant::now();
        while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
            let exited = server.process.try_wait().expect("server state");
            assert!(exited.is_none(), "the server exited: {exited:?}");
            assert!(started.elapsed() < Duration::from_secs(30), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        server.instructions = instructions(address);
        server.client.initialize();
        server
    }

    /// `(isError, text)` of one tool call.
    fn call(&mut self, tool: &str, arguments: &Value) -> (bool, String) {
        let reply = self.client.call_tool(tool, arguments.clone());
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("{tool}: {reply}"));
        (result["isError"] == true, text.to_string())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn instructions(address: SocketAddr) -> String {
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {"name": "removed-names", "version": "0"},
    }});
    let headers = [
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    let response = mcp::http_request(
        address,
        "POST",
        "/mcp",
        &headers,
        Some(&request.to_string()),
    )
    .expect("initialize");
    mcp::parse_messages(&response.body)
        .iter()
        .find_map(|message| message["result"]["instructions"].as_str())
        .expect("instructions")
        .to_string()
}

fn env(fx: &DocFixture) -> [(&'static str, &str); 1] {
    [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())]
}

fn project() -> DocFixture {
    let fx = DocFixture::new("removed-mcp");
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    fx.write_ws(
        "repo/shop/orders.py",
        b"def release_stock(order):\n    return order\n\n\n\
          def cancel_order(order):\n    return release_stock(order)\n",
    );
    std::fs::create_dir_all(fx.knowledge_path()).expect("knowledge folder");
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    let args = ["index", "--workspace", workspace, "--db", &fx.db];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env(&fx), &args, None);
    assert!(run.ok(), "{}", run.report());
    fx
}

/// Every file of the knowledge folder but the lock and the log.
fn knowledge_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let path = item.expect("folder item").path();
            if path.is_dir() {
                folders.push(path);
            } else if !path.ends_with(".okf.lock") && !path.ends_with("log.md") {
                files.insert(path.clone(), std::fs::read(path).expect("file"));
            }
        }
    }
    files
}

const GET_COMPASS: &str = "get_compass was removed; use explore, or search with scope docs.";
const NAME_MATCHES: &str =
    "'fuzzy' was removed; name matches already show when nothing precise is found.";
const NOTHING: &str = "'fuzzy' was removed; nothing replaces it.";
const ALL_STORES: &str = "'all_stores' was removed; search each workspace with its own server.";

#[test]
fn removed_mcp_names_answer_an_error_that_names_the_replacement() {
    let fx = project();
    let symbol = json!({"name": "release_stock"});
    let ends = json!({"from_pattern": "cancel_order", "to_pattern": "release_stock"});
    let calls = [
        ("get_callers", &symbol, "fuzzy", NAME_MATCHES),
        ("get_callees", &symbol, "fuzzy", NAME_MATCHES),
        ("impact_analysis", &symbol, "fuzzy", NOTHING),
        ("path", &ends, "fuzzy", NOTHING),
        (
            "search",
            &json!({"query": "release_stock"}),
            "all_stores",
            ALL_STORES,
        ),
    ];

    for mode in ["--allow-writes", "--read-only"] {
        let mut server = Server::start(&fx, mode);

        let listed = Value::Array(server.client.list_tools_raw()).to_string();
        for surface in [&listed, &server.instructions] {
            for gone in ["get_compass", "compass", "fuzzy", "all_stores"] {
                assert!(!surface.contains(gone), "{mode} names {gone}: {surface}");
            }
        }

        let before = knowledge_files(&fx.knowledge_path());
        for arguments in [json!({}), json!({"module": "shop"})] {
            let answer = server.call("get_compass", &arguments);
            assert_eq!(answer, (true, GET_COMPASS.to_string()), "{mode}");
        }
        for (tool, arguments, parameter, text) in &calls {
            let with = |key: &str, value: Value| {
                let mut arguments = (*arguments).clone();
                arguments[key] = value;
                arguments
            };
            let refused = server.call(tool, &with(parameter, json!(true)));
            assert_eq!(refused, (true, (*text).to_string()), "{mode} {tool}");

            let plain = server.call(tool, arguments);
            assert!(!plain.0, "{mode} {tool}: {}", plain.1);
            for ignored in [
                with(parameter, json!(false)),
                with(parameter, Value::Null),
                with("nonsense", json!(true)),
            ] {
                assert_eq!(server.call(tool, &ignored), plain, "{mode} {ignored}");
            }
        }
        assert_eq!(knowledge_files(&fx.knowledge_path()), before, "{mode}");
    }
}

/// Every file and folder below `root`, with the bytes and the change time of each file.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<(Vec<u8>, SystemTime)>> {
    let mut entries = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let path = item.expect("folder item").path();
            if path.is_dir() {
                entries.insert(path.clone(), None);
                folders.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("file");
                let modified = std::fs::metadata(&path).and_then(|data| data.modified());
                entries.insert(path, Some((bytes, modified.expect("change time"))));
            }
        }
    }
    entries
}

/// Run from the workspace with the fixture's store and knowledge folder, and `extra` set.
fn cli(fx: &DocFixture, extra: &[(&str, &str)], args: &[&str]) -> Run {
    let mut vars = vec![
        ("CAIRN_DB", fx.db.as_str()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
        ("COLUMNS", "300"),
    ];
    vars.extend_from_slice(extra);
    fx.run(&vars, args)
}

fn stdout_of(fx: &DocFixture, args: &[&str]) -> String {
    let run = cli(fx, &[], args);
    assert!(run.ok(), "{args:?}: {}", run.report());
    run.stdout
}

fn assert_refused(fx: &DocFixture, extra: &[(&str, &str)], args: &[&str], line: &str) {
    let run = cli(fx, extra, args);
    let report = format!("{args:?}: {}", run.report());
    assert_eq!(run.code, Some(2), "{report}");
    assert_eq!(run.stdout, "", "{report}");
    let stderr = run.stderr.replace("\x1b[1;31m", "").replace("\x1b[0m", "");
    assert_eq!(stderr, format!("error: {line}\n"), "{report}");
}

/// The command names of each section of the root help, in the order shown.
fn help_sections(help: &str) -> Vec<(&str, Vec<&str>)> {
    let mut sections: Vec<(&str, Vec<&str>)> = Vec::new();
    let listed = help.lines().skip_while(|line| *line != "Graph store");
    for line in listed.take_while(|line| !line.starts_with("Run ")) {
        if let Some(row) = line.strip_prefix("  ") {
            if !row.starts_with(' ') {
                let names = &mut sections.last_mut().expect("a section").1;
                names.extend(row.split_whitespace().next());
            }
        } else if !line.is_empty() {
            sections.push((line, Vec::new()));
        }
    }
    sections
}

/// The names under `Commands:` in a group's help, without clap's own `help`.
fn group_commands(help: &str) -> Vec<&str> {
    help.lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .collect()
}

#[test]
fn help_offers_only_the_new_names() {
    let fx = DocFixture::new("removed-help");
    let kept = [
        (
            "Graph store",
            "init index census sync import-scip checkpoint embed",
        ),
        (
            "Query the graph",
            "def callers callees search grep path impact deps map tree",
        ),
        ("Understand & review", "context story rationale viz"),
        (
            "Knowledge & memory",
            "knowledge memory skill term validate validate-paths verify",
        ),
        (
            "System",
            "config doctor status metrics report connect dashboard serve hooks install-agents \
             uninstall-agents uninstall upgrade version",
        ),
    ];
    let kept: Vec<(&str, Vec<&str>)> = kept
        .iter()
        .map(|(title, names)| (*title, names.split_whitespace().collect()))
        .collect();
    assert_eq!(help_sections(&stdout_of(&fx, &["--help"])), kept);

    let offered: [(&str, &[&str]); 4] = [
        ("index", &["--repo", "--with-closure"]),
        ("sync", &["--repo", "--diff-ref", "--file"]),
        ("status", &["--details"]),
        ("impact", &["--diff"]),
    ];
    for (command, options) in offered {
        let help = stdout_of(&fx, &[command, "--help"]);
        for option in options {
            assert!(help.contains(option), "{command} lacks {option}: {help}");
        }
    }

    let knowledge = stdout_of(&fx, &["knowledge", "--help"]);
    let commands = group_commands(&knowledge);
    for name in ["import", "show", "list", "remove"] {
        assert!(commands.contains(&name), "no {name}: {knowledge}");
    }
    assert!(!commands.contains(&"ingest"), "{knowledge}");
}

const NOTHING_FOR_FUZZY: &str = "'--fuzzy' was removed; nothing replaces it.";
const COMPASS: &str = "'cairn compass' was removed; nothing replaces it.";
const COMPASS_FLOW: &str = "'cairn compass flow' was removed; use the MCP tool generate_flow or \
                            'cairn knowledge workflow add'.";
const TASK: &str = "'cairn task' was removed; nothing replaces it.";
const DATAFLOW: &str =
    "'cairn dataflow' was removed; use 'cairn impact SYMBOL' or 'cairn callers SYMBOL'.";
const PACK: &str = "'cairn pack' was removed; use 'cairn search', or the MCP tool explore.";
const REVIEW: &str = "'cairn review' was removed; use 'cairn impact --diff --base REF', and \
                      'cairn memory record' for what a review taught.";
const BUILD: &str = "'cairn build' was removed; use 'cairn index'.";
const STATS: &str = "'cairn stats' was removed; use 'cairn status --details'.";
const BLAST: &str = "'cairn blast' was removed; use 'cairn impact --diff'.";
const WIKI: &str = "'cairn wiki' was removed; use 'cairn knowledge'.";
const WIKI_IMPORT: &str = "'cairn wiki import' was removed; use 'cairn knowledge import PATH'.";
const WIKI_SHOW: &str = "'cairn wiki show' was removed; use 'cairn knowledge show ID'.";
const WIKI_REMOVE: &str = "'cairn wiki remove' was removed; use 'cairn knowledge remove ID'.";
const INGEST: &str = "'cairn knowledge ingest' was removed; use 'cairn knowledge import --staged'.";

const REMOVED_COMMANDS: &[(&str, &str)] = &[
    ("build", BUILD),
    ("stats", STATS),
    ("blast", BLAST),
    ("wiki", WIKI),
    ("wiki nosuch", WIKI),
    ("wiki import", WIKI_IMPORT),
    ("wiki show", WIKI_SHOW),
    ("wiki remove", WIKI_REMOVE),
    ("knowledge ingest", INGEST),
    ("compass", COMPASS),
    ("compass generate", COMPASS),
    ("compass list", COMPASS),
    ("compass validate", COMPASS),
    ("compass gaps", COMPASS),
    ("compass flow-gaps", COMPASS),
    ("compass flow", COMPASS_FLOW),
    (
        "wiki generate",
        "'cairn wiki generate' was removed; nothing replaces it.",
    ),
    (
        "wiki status",
        "'cairn wiki status' was removed; nothing replaces it.",
    ),
    (
        "wiki retry",
        "'cairn wiki retry' was removed; nothing replaces it.",
    ),
    (
        "wiki export",
        "'cairn wiki export' was removed; nothing replaces it.",
    ),
    (
        "wiki enrich",
        "'cairn wiki enrich' was removed; nothing replaces it.",
    ),
    ("task", TASK),
    ("task list", TASK),
    ("task show", TASK),
    ("task claim", TASK),
    ("task complete", TASK),
    ("task drop", TASK),
    ("dataflow", DATAFLOW),
    ("dataflow build", DATAFLOW),
    ("dataflow lookup", DATAFLOW),
    ("pack", PACK),
    ("review", REVIEW),
];

/// Old names with the arguments and options they took.
const OLD_FORMS: &[(&str, &str)] = &[
    (
        "build --repo repo --with-closure --workspace . --db store.kg",
        BUILD,
    ),
    ("build --staging", BUILD),
    ("stats --db store.kg", STATS),
    (
        "blast --base HEAD --format json --output out.json --refresh --db store.kg",
        BLAST,
    ),
    ("blast --no-refresh --format=mermaid", BLAST),
    ("blast --fuzzy", BLAST),
    ("blast --base HEAD --fuzzy", BLAST),
    ("wiki import docs --dry-run --no-redact", WIKI_IMPORT),
    ("wiki show wiki/documents/plan", WIKI_SHOW),
    ("wiki remove wiki/documents/plan", WIKI_REMOVE),
    (
        "knowledge ingest --file notes.md --dir docs --repo . --ingest --include-drafts --outbox out",
        INGEST,
    ),
];

fn assert_every_form_is_refused(fx: &DocFixture) {
    let event = fx.write_ws(
        "event.json",
        br#"{"resolved": true, "file": "repo/shop/orders.py", "line": 1,
            "body": "Release the stock first.", "thread_url": "https://example.com/1"}"#,
    );
    let event = event.to_str().expect("utf8 event");
    let before = snapshot(&fx.home);
    for (command, line) in REMOVED_COMMANDS {
        let words: Vec<&str> = command.split(' ').collect();
        let around = |head: &[&'static str], tail: &[&str]| -> Vec<String> {
            let all = head.iter().chain(&words).chain(tail);
            all.map(|word| word.to_string()).collect()
        };
        let mut forms = vec![
            around(&[], &[]),
            around(&[], &["shop", event]),
            around(&[], &["--capture-event", event]),
            around(&[], &["--repo", "shop", "--nosuch"]),
            around(&["--color", "never", "--json"], &[]),
            around(&["--color=always"], &["--db", &fx.db]),
            around(&[], &["--help"]),
            around(&["-h"], &[]),
            around(&["help"], &[]),
        ];
        if let [group, subcommand] = words[..] {
            forms.push([group, "help", subcommand].map(String::from).to_vec());
        }
        for form in &forms {
            let args: Vec<&str> = form.iter().map(String::as_str).collect();
            assert_refused(fx, &[], &args, line);
            assert_refused(fx, &[("CAIRN_READ_ONLY", "1")], &args, line);
        }
    }
    for (form, line) in OLD_FORMS {
        let args: Vec<&str> = form.split(' ').collect();
        assert_refused(fx, &[], &args, line);
        assert_refused(fx, &[("CAIRN_READ_ONLY", "1")], &args, line);
    }
    assert_eq!(snapshot(&fx.home), before);
}

#[test]
fn old_names_answer_one_line_and_touch_nothing() {
    let unreadable = DocFixture::new("removed-unreadable");
    std::fs::write(&unreadable.db, b"not a database").expect("store");
    let no_store = DocFixture::new("removed-no-store");
    for fx in [&unreadable, &no_store] {
        std::fs::create_dir_all(fx.knowledge_path()).expect("knowledge folder");
        assert_every_form_is_refused(fx);
    }
    let hidden = cli(&no_store, &[], &["build-graph"]);
    assert_eq!(
        hidden.stderr,
        "error: --workspace is required\n",
        "{}",
        hidden.report()
    );

    let fx = DocFixture::new("removed-unknown");
    let recorded =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals/answers/unknown.json");
    let recorded = std::fs::read_to_string(recorded).expect("recorded answers");
    let cases: Vec<Value> = serde_json::from_str(&recorded).expect("JSON answers");
    assert!(!cases.is_empty());
    for case in &cases {
        let args = case["args"].as_array().expect("args");
        let args: Vec<&str> = args.iter().map(|arg| arg.as_str().expect("word")).collect();
        // Recorded while these were still commands.
        if ["blast", "wiki"].contains(&args[0]) {
            continue;
        }
        let run = cli(&fx, &[], &args);
        let report = format!("{args:?}: {}", run.report());
        assert_eq!(run.code.map(i64::from), case["exit"].as_i64(), "{report}");
        assert_eq!(run.stdout, case["stdout"], "{report}");
        assert_eq!(run.stderr, case["stderr"], "{report}");
    }
}

#[test]
fn removed_options_answer_one_line_and_leave_the_help() {
    let fx = project();
    let callers = "'--fuzzy' was removed; name matches already show when nothing precise is found.";
    let guard = "'--guard' was removed; use a qualified name or '--strict'.";
    let threshold = "'--threshold' was removed; use a qualified name or '--strict'.";
    let all_stores = "'--all-stores' was removed; run 'cairn search' in each workspace.";
    let polish = "'--polish' was removed; nothing replaces it.";
    let tasks = "'--tasks' was removed; nothing replaces it.";
    type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a str);
    let symbol: &[&str] = &["release_stock"];
    let cases: &[Case] = &[
        ("callers", symbol, &["--fuzzy"], callers),
        ("callees", symbol, &["--fuzzy"], callers),
        ("impact", symbol, &["--fuzzy"], NOTHING_FOR_FUZZY),
        (
            "path",
            &["cancel_order", "release_stock"],
            &["--fuzzy"],
            NOTHING_FOR_FUZZY,
        ),
        ("search", symbol, &["--all-stores"], all_stores),
        ("impact", symbol, &["--guard"], guard),
        ("impact", symbol, &["--threshold", "5"], threshold),
        ("impact", symbol, &["--threshold=5"], threshold),
        ("skill generate", &["shop"], &["--polish"], polish),
        ("metrics", &["--json"], &["--tasks"], tasks),
    ];

    let before = snapshot(&fx.home);
    for &(command, valid, option, line) in cases {
        let command: Vec<&str> = command.split(' ').collect();
        let db: &[&str] = &["--db", &fx.db];
        for args in [
            [&command[..], option].concat(),
            [&command[..], valid, db, option].concat(),
            [&command[..], option, valid].concat(),
            [&command[..], option, &["--help"]].concat(),
        ] {
            assert_refused(&fx, &[], &args, line);
        }
    }
    assert_refused(&fx, &[], &["review", "--fuzzy"], REVIEW);
    assert_eq!(snapshot(&fx.home), before);

    for &(command, _, option, _) in cases {
        let mut args: Vec<&str> = command.split(' ').collect();
        args.push("--help");
        let help = stdout_of(&fx, &args);
        let name = option[0].split('=').next().expect("option name");
        assert!(!help.contains(name), "{command} lists {name}: {help}");
    }

    // `fuzzy` was never a value of `--mode`: it keeps the parser's answer, not a removal line.
    let run = cli(&fx, &[], &["search", "release_stock", "--mode", "fuzzy"]);
    assert_eq!(run.code, Some(2), "{}", run.report());
    assert_eq!(
        run.stderr,
        "error: invalid value 'fuzzy' for '--mode <MODE>'\n  [possible values: hybrid, semantic, \
         keyword]\n\nFor more information, try '--help'.\n"
    );
}
