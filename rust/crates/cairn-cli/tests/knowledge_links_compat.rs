//! The way back to 0.28.0, and the recorded options, JSON keys and exit codes.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{Fixture, Run, borrowed, cairn_command, run_cairn};
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;

const RELEASE_0_28_0: &str = "426c61108cb445779646e0a32182eff5d6d85a14";

fn succeed(command: &mut Command) {
    let status = command.status().expect("start command");
    assert!(status.success(), "{command:?}: {status}");
}

fn release_binary(source: &Path) -> PathBuf {
    const PROFILE: &str = "baseline";
    let temp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let kept = temp.join(format!(
        "cairn-{RELEASE_0_28_0}{}",
        std::env::consts::EXE_SUFFIX
    ));
    if kept.is_file() {
        return kept;
    }
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let git = || {
        let mut git = Command::new("git");
        git.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        git
    };
    succeed(
        git()
            .args(["clone", "--quiet", "--no-checkout"])
            .args([repository.as_path(), source]),
    );
    succeed(
        git()
            .arg("-C")
            .arg(source)
            .args(["checkout", "--quiet", "--detach", RELEASE_0_28_0]),
    );
    let target_dir = temp.parent().expect("target directory");
    // A profile of its own, because "release" would replace the binary of this build.
    succeed(
        Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--locked", "--package", "cairn-cli"])
            .args(["--config", &format!("profile.{PROFILE}.inherits='release'")])
            .args(["--profile", PROFILE])
            .arg("--target-dir")
            .arg(target_dir)
            .current_dir(source),
    );
    let output = target_dir.join(PROFILE);
    let built = output.join(format!("cairn{}", std::env::consts::EXE_SUFFIX));
    std::fs::rename(built, &kept).expect("keep the released binary");
    std::fs::remove_dir_all(output).expect("remove the build output");
    kept
}

fn utf8(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

struct Shared {
    fixture: Fixture,
    knowledge: PathBuf,
}

impl Shared {
    fn command(&self, release: Option<&Path>, db: &str, args: &[&str]) -> Command {
        let env = [
            ("CAIRN_DB", db.as_ref()),
            ("CAIRN_WORKSPACE", self.fixture.ws.as_os_str()),
            ("CAIRN_KNOWLEDGE", self.knowledge.as_os_str()),
        ];
        let pinned = cairn_command(&self.fixture.home, Some(&self.fixture.ws), &env, args);
        let Some(binary) = release else {
            return pinned;
        };
        let mut command = Command::new(binary);
        command
            .args(pinned.get_args())
            .current_dir(&self.fixture.ws);
        for (key, value) in pinned.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
    }

    fn succeed(&self, release: Option<&Path>, db: &str, args: &[&str]) -> String {
        let output = self.command(release, db, args).output().expect("run cairn");
        assert!(
            output.status.success(),
            "{release:?} {args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn cairn(&self, args: &[&str]) -> String {
        self.succeed(None, &self.fixture.db, args)
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.cairn(args)).expect("json")
    }

    fn proposes(&self, a: &str, b: &str) -> bool {
        let answer = self.json(&["knowledge", "suggest", "--limit", "20", "--json"]);
        let pairs = answer["pairs"].as_array().expect("pairs");
        pairs.iter().any(|pair| {
            let ids = [&pair["a"]["id"], &pair["b"]["id"]];
            ids == [a, b] || ids == [b, a]
        })
    }
}

fn rows(db: &str, sql: &str) -> Vec<String> {
    let conn = Connection::open(db).expect("open store");
    let mut statement = conn.prepare(sql).expect("prepare");
    let found = statement.query_map([], |row| row.get(0)).expect("query");
    found.map(|row| row.expect("row")).collect()
}

fn links(db: &str) -> Vec<String> {
    rows(
        db,
        "SELECT concat_ws('|', doc_id, related_id, relation, kind, provenance) FROM knowledge_edges \
         UNION ALL \
         SELECT concat_ws('|', doc_id, target_kind, path, name, line, origin) FROM knowledge_code_links \
         ORDER BY 1",
    )
}

fn layout(db: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut tables: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for column in rows(
        db,
        "SELECT t.name || ' ' || c.name FROM sqlite_master t JOIN pragma_table_info(t.name) c \
         WHERE t.type = 'table'",
    ) {
        let (table, column) = column.split_once(' ').expect("table and column");
        tables
            .entry(table.into())
            .or_default()
            .insert(column.into());
    }
    tables
}

#[test]
#[ignore = "builds the released 0.28.0 version"]
fn version_0_28_0_can_still_use_the_store() {
    let fixture = Fixture::new("links-way-back");
    let pay = "def refund_card(order):\n    return order\n\n\ndef settle(order):\n    return refund_card(order)\n";
    std::fs::write(fixture.repo.join("pay.py"), pay).expect("source");
    let release = release_binary(&fixture.home.join("source"));
    let release = Some(release.as_path());
    let knowledge = fixture.ws.join("knowledge");
    let project = Shared { fixture, knowledge };
    let folder = project.knowledge.join("knowledge/spec");
    std::fs::create_dir_all(&folder).expect("entry folder");
    // One tag for all, which 0.28.0 turns into links.
    for (name, text) in [
        (
            "refunds",
            "`refund_card()` pays back, see knowledge/spec/payouts.",
        ),
        ("payouts", "Money leaves on the next banking day."),
        ("cards", "A card is charged once."),
        ("chargebacks", "A bank takes the money back."),
        ("ledger", "Every payment is booked."),
    ] {
        let entry = format!(
            "---\ntype: Knowledge-spec\ntitle: {name}\ntags:\n- orders\n---\n\n{text}\nThe shop returns money to the card.\n"
        );
        std::fs::write(folder.join(format!("{name}.md")), entry).expect("entry");
    }
    let [refunds, cards, chargebacks, payouts, ledger] =
        ["refunds", "cards", "chargebacks", "payouts", "ledger"]
            .map(|name| format!("knowledge/spec/{name}"));
    let workspace = utf8(&project.fixture.ws).to_string();
    let db = project.fixture.db.clone();
    let released_db = utf8(&project.fixture.ws.join("released.kg")).to_string();
    project.succeed(release, &released_db, &["build", "--workspace", &workspace]);

    project.cairn(&["build", "--workspace", &workspace]);
    for (a, b) in [
        (&refunds, &cards),
        (&refunds, &chargebacks),
        (&payouts, &ledger),
    ] {
        assert!(project.proposes(a, b), "{a} {b}");
    }
    let answer = project.fixture.ws.join("answer.txt");
    let lines = format!(
        "{refunds} relates-to {cards} same card\n{refunds} relates-to {chargebacks} both reverse\n\
         {payouts} relates-to {ledger} both book\n"
    );
    std::fs::write(&answer, lines).expect("answer");
    project.cairn(&["knowledge", "suggest", "--from", utf8(&answer)]);
    let waiting = || project.json(&["knowledge", "review", "--json"]);
    let listed = waiting();
    let id_of = |to: &str| {
        let rows = listed.as_array().expect("suggestions");
        let row = rows.iter().find(|row| row["to"] == to).expect("waiting");
        row["id"].as_str().expect("id").to_string()
    };
    project.cairn(&["knowledge", "review", "--accept", &id_of(&cards)]);
    project.cairn(&["knowledge", "review", "--drop", &id_of(&chargebacks)]);

    let (before, now) = (layout(&released_db), layout(&db));
    let mut added = 0;
    for (table, columns) in &now {
        added += match before.get(table) {
            Some(had) => columns.difference(had).count(),
            None => 1,
        };
    }
    // The one table this version no longer makes.
    for (table, had) in before.iter().filter(|(table, _)| *table != "dataflow") {
        let kept = now.get(table).is_some_and(|columns| had.is_subset(columns));
        assert!(kept, "{table} lost: {had:?}");
    }
    assert!(added <= 1, "{added} additions: {before:?}\n{now:?}");

    let derived = || {
        rows(
            &db,
            "SELECT doc_id FROM knowledge_edges WHERE kind = 'derived'",
        )
    };
    let old = |args: &[&str]| project.succeed(release, &db, args);
    old(&["impact", "refund_card"]);
    old(&["knowledge", "related", &refunds]);
    old(&["search", "refund"]);
    old(&["validate"]);
    old(&[
        "knowledge",
        "add",
        "--title",
        "Later",
        "--body",
        "`refund_card()` again.",
        "--tags",
        "orders",
    ]);
    old(&["knowledge", "rebuild"]);
    assert!(!derived().is_empty(), "0.28.0 links the shared tag");
    old(&["build", "--workspace", &workspace]);

    project.cairn(&["sync", "--workspace", &workspace]);
    let synced = links(&db);
    assert_eq!(derived(), Vec::<String>::new());
    let accepted = format!("{refunds}|{cards}|relates-to|inferred");
    assert!(
        synced.iter().any(|link| link.starts_with(&accepted)),
        "{synced:#?}"
    );
    project.cairn(&["knowledge", "rebuild"]);
    assert_eq!(links(&db), synced);
    let still = waiting();
    assert_eq!(still.as_array().map(Vec::len), Some(1), "{still}");
    assert_eq!(still[0]["to"], ledger.as_str(), "{still}");
    assert!(!project.proposes(&refunds, &chargebacks));
}

fn fixture_file(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/knowledge-graph")
        .join(path)
}

fn recorded(name: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(fixture_file("answers").join(name)).expect("answers");
    let answers: Value = serde_json::from_str(&text).expect("recorded json");
    let list = answers.get("tools").unwrap_or(&answers);
    list.as_array().expect("recorded list").clone()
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

struct Replay {
    fixture: Fixture,
    env: Vec<(&'static str, String)>,
}

impl Replay {
    fn new() -> Replay {
        let fixture = Fixture::new("links-surfaces");
        let ws = &fixture.ws;
        let dir = utf8(ws);
        copy_tree(&fixture_file("project"), &fixture.repo, dir);
        std::fs::remove_file(fixture.repo.join("mod.py")).expect("remove the default source");
        copy_tree(&fixture_file("docs"), &ws.join("docs"), dir);
        copy_tree(&fixture_file("bundle"), &ws.join(".knowledge"), dir);
        std::fs::copy(fixture_file("baseline.kg"), ws.join("index.kg")).expect("store");
        std::fs::create_dir_all(ws.join("home")).expect("home");
        let home = format!("{dir}/home");
        let env = vec![
            ("HOME", home.clone()),
            ("CAIRN_HOME", home),
            ("CAIRN_KNOWLEDGE", format!("{dir}/.knowledge")),
            ("COLUMNS", "300".into()),
            ("LC_ALL", "en_US.UTF-8".into()),
            ("TZ", "UTC".into()),
        ];
        Replay { fixture, env }
    }

    fn run(&self, args: &[&str]) -> Run {
        let env = borrowed(&self.env);
        run_cairn(&self.fixture.home, Some(&self.fixture.ws), &env, args, None)
    }

    fn recorded_suffix(&self) -> String {
        let memory = self.fixture.ws.join(".knowledge/memory/drafts");
        std::fs::read_dir(memory)
            .expect("drafts")
            .filter_map(|item| item.expect("item").file_name().into_string().ok())
            .find_map(|name| {
                let suffix = name.strip_prefix("recorded-here-")?;
                suffix.strip_suffix(".md").map(str::to_string)
            })
            .expect("the recorded memory")
    }
}

fn described(help: &str) -> (BTreeMap<String, [Option<String>; 4]>, Vec<String>) {
    let option = Regex::new(
        r"^\s+(?:-(\w)(?:, )?)?(?:--([a-z0-9-]+))?(?: (<[^>]+>(?:\.\.\.)?|\[<[^>]+>\]))?",
    )
    .expect("pattern");
    let argument = Regex::new(r"^\s+(\[[^\]]+\](?:\.\.\.)?|<[^>]+>(?:\.\.\.)?)").expect("pattern");
    let default = Regex::new(r"\[default: ([^\]]*)\]").expect("pattern");
    let possible = Regex::new(r"\[possible values: ([^\]]*)\]").expect("pattern");
    let (mut options, mut arguments) = (BTreeMap::new(), Vec::new());
    let mut section = "";
    for line in help.lines() {
        let note = |pattern: &Regex| pattern.captures(line).map(|found| found[1].to_string());
        if line.ends_with(':') && !line.starts_with(' ') {
            section = line;
        } else if section == "Arguments:" {
            arguments.extend(note(&argument));
        } else if section == "Options:" && line.trim_start().starts_with('-') {
            let found = option.captures(line).expect("option line");
            let part = |at| found.get(at).map(|part| part.as_str().to_string());
            let name = part(2).or_else(|| part(1)).expect("option name");
            options.insert(name, [part(1), part(3), note(&default), note(&possible)]);
        }
    }
    (options, arguments)
}

fn key_paths(value: &Value, at: &str, found: &mut BTreeSet<String>) {
    let below: Vec<(&str, &Value)> = match value {
        Value::Object(map) => map.iter().map(|(key, v)| (key.as_str(), v)).collect(),
        Value::Array(items) => items.iter().map(|v| ("[]", v)).collect(),
        _ => Vec::new(),
    };
    for (key, value) in below {
        let path = match at {
            "" => key.to_string(),
            _ => format!("{at}.{key}"),
        };
        key_paths(value, &path, found);
        found.insert(path);
    }
}

struct Server {
    process: Child,
    client: mcp::McpClient,
}

impl Server {
    fn start(replay: &Replay) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let db = format!("{}/index.kg", utf8(&replay.fixture.ws));
        let mut command = cairn_command(
            &replay.fixture.home,
            Some(&replay.fixture.ws),
            &borrowed(&replay.env),
            &["serve", "run", "--db", &db, "--port", &port],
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
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn shape(parameter: &Value) -> Value {
    let mut shape = parameter.clone();
    shape
        .as_object_mut()
        .expect("parameter")
        .remove("description");
    shape
}

/// A recorded command line that the removals took away, answered now by its removal line.
fn removed_command(line: &str) -> bool {
    let mut words = line.split_whitespace();
    match words.next() {
        Some("compass" | "task" | "dataflow" | "pack" | "review") => true,
        Some("wiki") => matches!(
            words.next(),
            Some("generate" | "status" | "retry" | "export" | "enrich")
        ),
        _ => false,
    }
}

fn removed_option(command: &str, long: &str) -> bool {
    matches!(
        (command, long),
        ("callers" | "callees" | "impact" | "path" | "blast", "fuzzy")
            | ("search", "all-stores")
            | ("impact", "guard" | "threshold")
            | ("skill generate", "polish")
            | ("metrics", "tasks")
    )
}

fn removed_parameter(tool: &str, parameter: &str) -> bool {
    matches!(
        (tool, parameter),
        (
            "get_callers" | "get_callees" | "impact_analysis" | "path",
            "fuzzy"
        ) | ("search", "all_stores")
    )
}

#[test]
fn options_json_keys_and_exit_codes_match_recorded_baseline() {
    let replay = Replay::new();
    let mut broken = Vec::new();

    for command in recorded("options.json") {
        let name = command["command"].as_str().expect("command");
        if removed_command(name) {
            continue;
        }
        let args: Vec<&str> = name.split_whitespace().chain(["-h"]).collect();
        let run = replay.run(&args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        let (options, arguments) = described(&run.stdout);
        for option in command["options"].as_array().expect("options") {
            let text = |key: &str| option[key].as_str().map(str::to_string);
            let long = text("long").or_else(|| text("short")).expect("option name");
            if removed_option(name, &long) {
                continue;
            }
            let had = ["short", "value", "default", "possible_values"].map(text);
            if options.get(&long) != Some(&had) {
                broken.push(format!(
                    "{name} --{long}: {had:?} is now {:?}",
                    options.get(&long)
                ));
            }
        }
        let had = command["arguments"].as_array().expect("arguments");
        let required = |argument: &str| argument.starts_with('<');
        let needed = had
            .iter()
            .filter(|a| required(a.as_str().expect("argument")));
        if arguments.len() < had.len()
            || arguments.iter().filter(|a| required(a)).count() > needed.count()
        {
            broken.push(format!("{name}: arguments {had:?} are now {arguments:?}"));
        }
    }

    let dir = utf8(&replay.fixture.ws).to_string();
    let mut suffix = None;
    for case in recorded("shapes.json") {
        let args: Vec<String> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|arg| {
                let mut arg = arg.as_str().expect("arg").replace("<DIR>", &dir);
                if arg.contains("<ID>") {
                    let found = suffix.get_or_insert_with(|| replay.recorded_suffix());
                    arg = arg.replace("<ID>", found);
                }
                arg
            })
            .collect();
        if removed_command(&args.join(" ")) {
            continue;
        }
        let run = replay.run(&args.iter().map(String::as_str).collect::<Vec<_>>());
        if run.code.map(i64::from) != case["exit"].as_i64() {
            broken.push(format!(
                "{args:?}: exit {} expected: {}",
                case["exit"],
                run.report()
            ));
        }
        let Some(had) = case["keys"].as_array() else {
            continue;
        };
        let mut found = BTreeSet::new();
        match serde_json::from_str::<Value>(&run.stdout) {
            Ok(answer) => key_paths(&answer, "", &mut found),
            Err(_) => broken.push(format!("{args:?}: no JSON: {}", run.report())),
        }
        for key in had {
            if !found.contains(key.as_str().expect("key")) {
                broken.push(format!("{args:?}: key {key} is gone from {}", run.stdout));
            }
        }
    }

    let mut server = Server::start(&replay);
    let tools = server.client.list_tools_raw();
    for had in recorded("mcp.json") {
        let name = &had["name"];
        if name == "get_compass" {
            continue;
        }
        let Some(tool) = tools.iter().find(|tool| tool["name"] == *name) else {
            broken.push(format!("tool {name} is gone"));
            continue;
        };
        let (had, now) = (&had["inputSchema"], &tool["inputSchema"]);
        if now["required"] != had["required"] {
            broken.push(format!("tool {name}: required {}", now["required"]));
        }
        for (parameter, was) in had["properties"].as_object().expect("properties") {
            if removed_parameter(name.as_str().expect("tool name"), parameter) {
                continue;
            }
            let is = now["properties"].get(parameter).map(shape);
            let mut was = was.clone();
            // `generate_flow` writes nothing but a workflow now, so it does by default.
            if name == "generate_flow" && parameter == "as_workflow" {
                was["default"] = Value::Bool(true);
            }
            if is != Some(shape(&was)) {
                broken.push(format!("tool {name} {parameter}: {was} is now {is:?}"));
            }
        }
    }

    assert!(broken.is_empty(), "{broken:#?}");
}
