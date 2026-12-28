//! `explore` and `pack` start from the hits of word search, in its order.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use common::{Fixture, cairn_command};
use serde_json::{Value, json};

/// The symbols `explore` starts from at most.
const EXPLORE_SEEDS: usize = 20;
/// The starting points the blast radius section names at most.
const BLAST_SHOWN: usize = 5;
/// The symbols `pack` starts from at most.
const PACK_SEEDS: usize = 10;

struct Project {
    fx: Fixture,
    knowledge: String,
}

impl Project {
    fn new(tag: &str) -> Project {
        let fx = Fixture::new(tag);
        std::fs::remove_file(fx.repo.join("mod.py")).expect("remove the default source");
        let knowledge = fx.ws.join(".knowledge");
        std::fs::create_dir(&knowledge).expect("knowledge folder");
        let knowledge = knowledge.to_str().expect("utf8 knowledge").to_string();
        Project { fx, knowledge }
    }

    /// The recorded project and knowledge, with an index that holds vectors of every kind.
    fn recorded(tag: &str) -> Project {
        let project = Project::new(tag);
        let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search");
        copy_tree(&recorded.join("project"), &project.fx.repo);
        copy_tree(&recorded.join("bundle"), Path::new(&project.knowledge));
        std::fs::copy(recorded.join("baseline.kg"), &project.fx.db).expect("copy index");
        project
    }

    fn env(&self) -> [(&str, &str); 1] {
        [("CAIRN_KNOWLEDGE", &self.knowledge)]
    }

    fn command(&self, args: &[&str]) -> std::process::Command {
        cairn_command(&self.fx.home, Some(&self.fx.ws), &self.env(), args)
    }

    /// The output of a command that has to succeed, run on the project's index.
    fn cairn(&self, args: &[&str]) -> String {
        let args = [args, &["--db", &self.fx.db]].concat();
        let out = self.command(&args).output().expect("run cairn");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {stderr}");
        String::from_utf8(out.stdout).expect("utf8 output")
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.cairn(args);
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
    }

    /// Code hits for `query` without accepted paths, voted on by the memories of `knowledge`.
    fn code_hits(&self, query: &str, limit: usize, knowledge: &str) -> Vec<String> {
        let limit = limit.to_string();
        let answer = self.json(&[
            "search",
            query,
            "--scope",
            "code",
            "--limit",
            &limit,
            "--no-cache",
            "--knowledge",
            knowledge,
            "--json",
        ]);
        strings(&answer["hits"], "qualified_name")
    }

    /// Code hits for `query` in the order no memory has voted on.
    fn word_hits(&self, query: &str, limit: usize) -> Vec<String> {
        let none = self.fx.ws.join("no-knowledge");
        std::fs::create_dir_all(&none).expect("empty knowledge folder");
        self.code_hits(query, limit, none.to_str().expect("utf8 folder"))
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("recorded folder") {
        let entry = entry.expect("entry");
        let target: PathBuf = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn strings(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"))
        .iter()
        .map(|item| item[key].as_str().expect("text field").to_string())
        .collect()
}

/// An agent on a daemon of its own over the project's index.
struct Agent {
    daemon: Child,
    client: mcp::McpClient,
}

impl Agent {
    fn connect(project: &Project) -> Agent {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let addr: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = addr.port().to_string();
        // `explore` reads sources relative to its workspace, the repository here.
        let mut daemon = project
            .command(&[
                "serve",
                "run",
                "--allow-writes",
                "--db",
                &project.fx.db,
                "--port",
                &port,
            ])
            .current_dir(&project.fx.repo)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the daemon");
        for _ in 0..600 {
            if mcp::http_request(addr, "GET", "/healthz", &[], None).is_ok() {
                break;
            }
            let exited = daemon.try_wait().expect("daemon state");
            assert!(exited.is_none(), "the daemon exited: {exited:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut client = mcp::McpClient::connect(addr).expect("client");
        client.initialize();
        Agent { daemon, client }
    }

    fn call(&mut self, tool: &str, arguments: Value) -> String {
        let reply = self.client.call_tool(tool, arguments);
        assert_ne!(reply["result"]["isError"], true, "{tool}: {reply}");
        let text = reply["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{tool}: {reply}"))
            .to_string()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// The lines of one `=== title ===` section of an exploration.
fn section<'a>(reply: &'a str, title: &str) -> Vec<&'a str> {
    let heading = format!("=== {title}");
    let mut lines = reply.lines().skip_while(|line| !line.starts_with(&heading));
    assert!(lines.next().is_some(), "no {title} section in {reply}");
    lines.take_while(|line| !line.is_empty()).collect()
}

/// The starting points the blast radius names, in its order.
fn blast_names(reply: &str) -> Vec<&str> {
    section(reply, "Blast radius")
        .into_iter()
        .filter(|line| !line.trim_start().starts_with("top:"))
        .filter_map(|line| line.trim().split_once(": ").map(|(name, _)| name))
        .collect()
}

fn last_segment(qualified_name: &str) -> &str {
    qualified_name.rsplit('.').next().unwrap_or(qualified_name)
}

#[test]
fn explore_starts_from_the_first_word_search_hits() {
    let project = Project::recorded("explore-seeds");
    let conn = rusqlite::Connection::open(&project.fx.db).expect("open index");
    let code_vectors: i64 = conn
        .query_row("SELECT count(*) FROM embeddings", [], |row| row.get(0))
        .expect("code vectors");
    assert!(code_vectors > 0);
    drop(conn);
    let query = "delete article";

    let hits = project.word_hits(query, EXPLORE_SEEDS);
    assert_eq!(hits.len(), EXPLORE_SEEDS, "{hits:?}");
    let voted = project.code_hits(query, EXPLORE_SEEDS, &project.knowledge);
    assert_ne!(voted[0], hits[0], "a memory has to vote on a code hit");

    let mut agent = Agent::connect(&project);
    let reply = agent.call("explore", json!({ "query": query }));
    let matched = format!("\n{EXPLORE_SEEDS} symbol(s) matched.\n");
    assert!(reply.contains(&matched), "{reply}");
    let first: Vec<&str> = hits
        .iter()
        .take(BLAST_SHOWN)
        .map(|hit| last_segment(hit))
        .collect();
    assert_eq!(blast_names(&reply), first, "{reply}");
    for hit in &hits {
        let span = format!(" {}  lines ", last_segment(hit));
        assert!(reply.contains(&span), "no source of {hit} in {reply}");
    }
    let paths = section(&reply, "Call paths");
    assert!(
        paths.iter().any(|line| line.contains("<- called by")),
        "{reply}"
    );

    agent.call(
        "record_memory",
        json!({
            "type": "path",
            "tool": "explore",
            "title": query,
            "body": "`remove_expired_drafts` then `archive_old_articles`",
        }),
    );
    let reply = agent.call("explore", json!({ "query": query }));
    assert!(reply.starts_with("Cached: "), "{reply}");
    assert_eq!(
        blast_names(&reply),
        ["remove_expired_drafts", "archive_old_articles"],
        "{reply}"
    );
}

/// `delete article` matches one function by both words and the module by one; `export report`
/// matches more symbols than `pack` starts from, and calls among them favour a late hit.
fn packing_project() -> Project {
    let project = Project::new("pack-seeds");
    let sources = [
        ("article.py", "def render():\n    return 1\n".to_string()),
        (
            "service.py",
            "def delete_article(article_id):\n    return article_id\n".to_string(),
        ),
        ("reporting.py", reporting_source()),
    ];
    for (name, source) in sources {
        std::fs::write(project.fx.repo.join(name), source).expect("source");
    }
    let workspace = project.fx.ws.to_str().expect("utf8 workspace");
    project.cairn(&["index", "--workspace", workspace]);
    project
}

fn reporting_source() -> String {
    let mut source = String::from("def report_total():\n    return 0\n");
    for name in [
        "export_report",
        "export_report_header",
        "export_report_rows_as_text",
        "export_rows",
        "export_header",
        "report_header",
        "report_rows",
        "report_footer",
        "export_footer",
        "export_summary",
        "report_summary",
        "export_index",
        "report_index",
    ] {
        source.push_str(&format!("\n\ndef {name}():\n    return report_total()\n"));
    }
    source
}

/// The text and JSON forms of one pack.
fn pack(project: &Project, task: &str, budget: usize) -> (String, Value) {
    let budget = budget.to_string();
    let knowledge = &project.knowledge;
    let args = [
        "pack",
        "--task",
        task,
        "--budget",
        &budget,
        "--knowledge",
        knowledge,
    ];
    let text = project.cairn(&args);
    let answer = project.json(&[&args[..], &["--json"]].concat());
    (text, answer)
}

fn seed_names(answer: &Value) -> Vec<String> {
    let symbols = answer["symbols"].as_array().expect("symbols");
    let seeds: Vec<Value> = symbols
        .iter()
        .filter(|symbol| symbol["is_seed"] == true)
        .cloned()
        .collect();
    strings(&Value::Array(seeds), "qualified_name")
}

fn assert_usual_format(task: &str, budget: usize, text: &str, answer: &Value) {
    let header: Vec<&str> = text.lines().take(8).collect();
    assert_eq!(header[0], "# cairn context pack", "{text}");
    assert_eq!(header[2], format!("- task: {task}"), "{text}");
    assert_eq!(header[3], format!("- budget: {budget}"), "{text}");
    assert_eq!(header[4], "- tokenizer: heuristic (chars/4)", "{text}");
    let tokens: usize = header[5]
        .strip_prefix("- tokens: ")
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| panic!("no token count in {text}"));
    assert!(tokens <= budget, "{text}");
    assert!(header[6].starts_with("- kept: symbols="), "{text}");
    assert!(header[7].starts_with("- dropped: symbols="), "{text}");
    assert!(text.contains("\n## 1. "), "{text}");
    let keys: Vec<&String> = answer.as_object().expect("object").keys().collect();
    assert_eq!(keys, ["task", "budget", "symbols", "items", "dropped"]);
}

#[test]
fn pack_starts_from_the_first_ten_word_search_hits() {
    let project = packing_project();
    let (ample, small) = (20_000, 250);
    let many = "export report";
    let hits = project.word_hits(many, 50);
    assert!(hits.len() > PACK_SEEDS, "{hits:?}");

    for budget in [ample, small] {
        let (text, answer) = pack(&project, "delete article", budget);
        assert_usual_format("delete article", budget, &text, &answer);
        let symbols = strings(&answer["symbols"], "qualified_name");
        let position = |name: &str| symbols.iter().position(|symbol| symbol == name);
        let function = position("delete_article").expect("the function");
        let module = position("article").expect("the module");
        assert!(function < module, "{symbols:?}");

        let (text, answer) = pack(&project, many, budget);
        assert_usual_format(many, budget, &text, &answer);
        assert_eq!(seed_names(&answer), hits[..PACK_SEEDS], "{answer}");
        let symbols = strings(&answer["symbols"], "qualified_name");
        assert_eq!(symbols[..PACK_SEEDS], hits[..PACK_SEEDS], "{answer}");
    }
    let (_, answer) = pack(&project, many, small);
    assert!(answer["dropped"]["symbols"].as_u64() > Some(0), "{answer}");
}
