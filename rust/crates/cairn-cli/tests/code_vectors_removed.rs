//! Code gets no vectors: no command makes, reads or keeps one.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Fixture, Run, cairn_command, no_backend_env, run_cairn};
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Value, json};

type Env<'a> = [(&'a str, &'a str)];

/// Passages, knowledge documents and memories of the recorded project.
const TEXTS: [i64; 3] = [7, 10, 11];
const DROPPED: &str = "dropped the code vectors";

/// A workspace with the sources, documents and knowledge of the split-search fixture.
struct Project {
    fx: Fixture,
    knowledge: String,
    docs: String,
    ws: String,
}

impl Project {
    /// The files only, without an index.
    fn new(tag: &str) -> Project {
        let fx = Fixture::new(tag);
        let text = |path: PathBuf| path.to_str().expect("utf8 path").to_string();
        let project = Project {
            knowledge: text(fx.ws.join(".knowledge")),
            docs: text(fx.ws.join("docs")),
            ws: text(fx.ws.clone()),
            fx,
        };
        project.lay_out();
        project
    }

    /// The files and the Baseline index with vectors of code and of the knowledge side.
    fn recorded(tag: &str) -> Project {
        let project = Project::new(tag);
        project.copy_index();
        project
    }

    fn lay_out(&self) {
        std::fs::remove_file(self.fx.repo.join("mod.py")).expect("remove the default source");
        copy_tree(&recorded().join("project"), &self.fx.repo);
        copy_tree(&recorded().join("docs"), Path::new(&self.docs));
        for folder in ["knowledge", "memory"] {
            let target = Path::new(&self.knowledge).join(folder);
            copy_tree(&recorded().join("bundle").join(folder), &target);
        }
    }

    fn copy_index(&self) {
        std::fs::copy(recorded().join("baseline.kg"), &self.fx.db).expect("copy index");
        copy_tree(&recorded().join("bundle"), Path::new(&self.knowledge));
    }

    fn env<'a>(&'a self, env: &Env<'a>) -> Vec<(&'a str, &'a str)> {
        let mut all = vec![
            ("CAIRN_KNOWLEDGE", self.knowledge.as_str()),
            ("COLUMNS", "300"),
        ];
        if !self.fx.db.is_empty() {
            all.push(("CAIRN_DB", self.fx.db.as_str()));
        }
        all.extend_from_slice(env);
        all
    }

    fn run(&self, env: &Env, args: &[&str]) -> Run {
        run_cairn(&self.fx.home, Some(&self.fx.ws), &self.env(env), args, None)
    }

    fn ok(&self, env: &Env, args: &[&str]) -> Run {
        let run = self.run(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    /// Makes the repository a git repository with one commit, which `update` compares with.
    fn commit_sources(&self) {
        for args in [
            &["init", "-q"][..],
            &["add", "-A"],
            &["commit", "-qm", "sources"],
        ] {
            let output = Command::new("git")
                .args(args)
                .current_dir(&self.fx.repo)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env("GIT_AUTHOR_NAME", "fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
                .output()
                .expect("run git");
            assert!(output.status.success(), "git {args:?}: {output:?}");
        }
    }

    /// Appends a function to a Python source of the repository.
    fn add_function(&self, file: &str, name: &str) {
        let path = self.fx.repo.join(file);
        let mut source = std::fs::read_to_string(&path).unwrap_or_default();
        source.push_str(&format!("\n\ndef {name}():\n    return 1\n"));
        std::fs::write(path, source).expect("edit");
    }

    fn conn(&self) -> Connection {
        // Loads the module of the vector index tables as well.
        cairn_store::schema::open_existing(Path::new(&self.fx.db)).expect("open index")
    }

    fn count(&self, sql: &str) -> i64 {
        let conn = self.conn();
        conn.query_row(sql, [], |row| row.get(0))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    fn holds_symbol(&self, name: &str) -> bool {
        self.count(&format!(
            "SELECT COUNT(*) FROM symbols WHERE name = '{name}'"
        )) > 0
    }

    /// Tables that hold code vectors, the vector indexes over them included, with their rows.
    fn code_vectors(&self) -> Vec<(String, i64)> {
        let conn = self.conn();
        let sql = "SELECT name FROM sqlite_master WHERE name IN ('embeddings', 'embeddings_mv') \
                   OR name GLOB 'vec*_rowids' ORDER BY name";
        let mut statement = conn.prepare(sql).expect("prepare");
        let tables = statement.query_map([], |row| row.get::<_, String>(0));
        tables
            .expect("tables")
            .map(|table| {
                let table = table.expect("table");
                let rows = self.count(&format!("SELECT COUNT(*) FROM {table}"));
                (table, rows)
            })
            .filter(|(_, rows)| *rows > 0)
            .collect()
    }

    /// How many passages, knowledge documents and memories have a vector.
    fn embedded_texts(&self) -> [i64; 3] {
        [
            "SELECT DISTINCT doc_id, passage_index FROM document_embeddings",
            "SELECT DISTINCT doc_id FROM knowledge_embeddings",
            "SELECT DISTINCT doc_id FROM memory_embeddings",
        ]
        .map(|rows| self.count(&format!("SELECT COUNT(*) FROM ({rows})")))
    }

    /// Every stored vector of the knowledge side.
    fn knowledge_vectors(&self) -> Vec<String> {
        [
            "document_embeddings",
            "knowledge_embeddings",
            "memory_embeddings",
        ]
        .iter()
        .flat_map(|table| self.table_rows(table))
        .collect()
    }

    fn table_rows(&self, table: &str) -> Vec<String> {
        let conn = self.conn();
        let columns: Vec<String> = conn
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("columns")
            .map(|column| format!("quote(\"{}\")", column.expect("column")))
            .collect();
        let row = columns.join(" || '|' || ");
        let sql = format!("SELECT '{table}|' || {row} FROM \"{table}\" ORDER BY 1");
        let mut statement = conn.prepare(&sql).expect("prepare");
        let rows = statement.query_map([], |row| row.get(0)).expect("rows");
        rows.map(|row| row.expect("row")).collect()
    }

    /// The whole content of the index.
    fn content(&self) -> Vec<String> {
        let conn = self.conn();
        let sql = "SELECT name FROM sqlite_master WHERE type = 'table' \
                   AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name";
        let mut statement = conn.prepare(sql).expect("prepare");
        let tables = statement.query_map([], |row| row.get::<_, String>(0));
        tables
            .expect("tables")
            .flat_map(|table| self.table_rows(&table.expect("table")))
            .collect()
    }
}

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("recorded folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// The index `init` made under the Cairn home.
fn central_store(home: &Path) -> String {
    let store = std::fs::read_dir(home)
        .expect("home")
        .map(|entry| entry.expect("entry").path().join(".kg"))
        .find(|db| db.is_file())
        .expect("a registered store");
    store.to_str().expect("utf8 db path").to_string()
}

/// An embedding server on this machine that keeps every request it gets, also as a proxy.
struct Server {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &seen);
            }
        });
        Server { base, requests }
    }

    /// The env that makes this the configured embedding server.
    fn env(&self) -> Vec<(&str, &str)> {
        vec![
            ("CAIRN_EMBED_BACKEND", "server"),
            ("CAIRN_EMBED_BASE_URL", self.base.as_str()),
        ]
    }

    /// Each request line with its body.
    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }
}

fn answer(mut stream: TcpStream, seen: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().expect("stream"));
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    let mut length = 0;
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|read| read > 2) {
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().expect("length");
        }
        header.clear();
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let body = String::from_utf8_lossy(&body);
    seen.lock()
        .expect("requests")
        .push(format!("{} {body}", request.trim_end()));
    let inputs = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|parsed| parsed["input"].as_array().map(Vec::len));
    let payload = match inputs {
        Some(count) => {
            let data: Vec<Value> = (0..count)
                .map(|index| json!({ "index": index, "embedding": [0.6, 0.8] }))
                .collect();
            json!({ "data": data })
        }
        None => json!({ "data": [{ "id": "bge-m3" }] }),
    }
    .to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{payload}",
        payload.len()
    );
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What an agent gets for each tool call from a daemon of its own over the index.
fn agent_calls(project: &Project, env: &Env, calls: &[(&str, Value)]) -> Vec<String> {
    let free = TcpListener::bind("127.0.0.1:0").expect("free port");
    let addr: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let port = addr.port().to_string();
    // `explore` reads sources relative to its workspace, the repository here.
    let mut command = cairn_command(
        &project.fx.home,
        Some(&project.fx.repo),
        &project.env(env),
        &["serve", "run", "--db", &project.fx.db, "--port", &port],
    );
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut daemon = Daemon(command.spawn().expect("start the daemon"));
    for _ in 0..600 {
        if mcp::http_request(addr, "GET", "/healthz", &[], None).is_ok() {
            break;
        }
        let exited = daemon.0.try_wait().expect("daemon state");
        assert!(exited.is_none(), "the daemon exited: {exited:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut client = mcp::McpClient::connect(addr).expect("client");
    client.initialize();
    calls
        .iter()
        .map(|(tool, arguments)| {
            let reply = client.call_tool(tool, arguments.clone());
            let text = reply["result"]["content"][0]["text"].as_str();
            let text = text.unwrap_or_else(|| panic!("{tool} {arguments}: {reply}"));
            format!("{} {text}", reply["result"]["isError"])
        })
        .collect()
}

fn explore(project: &Project, env: &Env, query: &str) -> String {
    let calls = [("explore", json!({ "query": query }))];
    let reply = agent_calls(project, env, &calls).remove(0);
    assert!(reply.contains(" symbol(s) matched."), "{reply}");
    reply
}

#[test]
fn no_command_creates_code_vectors() {
    let server = Server::start();
    for env in [vec![], server.env()] {
        let mut project = Project::new("no-code-vectors");
        project.commit_sources();
        // Only the registered store is refreshed before a query, so it is the one to use.
        project.fx.db = String::new();
        project.ok(&env, &["init", "--workspace", &project.ws]);
        project.fx.db = central_store(&project.fx.home);
        let ws = project.ws.as_str();
        let check = |step: &str| assert_eq!(project.code_vectors(), [], "after {step} {env:?}");
        let step = |args: &[&str], code: i32| {
            let run = project.run(&env, args);
            assert_eq!(run.code, Some(code), "{env:?} {args:?}: {}", run.report());
            check(&args.join(" "));
        };

        check("init");
        step(&["init", "--workspace", ws], 0);
        step(&["index", "--workspace", ws], 0);
        step(&["build", "--workspace", ws], 0);
        // Without a backend, so that only `embed` can give the passages vectors.
        project.ok(&no_backend_env(), &["wiki", "import", &project.docs]);
        step(&["embed"], 0);
        assert_eq!(project.embedded_texts(), TEXTS, "{env:?}");

        project.add_function("shop/store.py", "added_for_update");
        step(&["update", "--workspace", ws], 0);
        assert!(project.holds_symbol("added_for_update"));

        project.add_function("shop/store.py", "added_for_update_file");
        let file = project.fx.repo.join("shop/store.py");
        let file = file.to_str().expect("utf8 path");
        step(&["update", "--file", file, "--workspace", ws], 0);
        assert!(project.holds_symbol("added_for_update_file"));

        project.add_function("shop/articles.py", "added_for_sync");
        step(&["sync", "--workspace", ws], 0);
        assert!(project.holds_symbol("added_for_sync"));

        project.add_function("shop/cleanup.py", "added_for_refresh");
        // The stamp of an earlier freshness probe would put off the refresh.
        let _ = std::fs::remove_file(format!("{}.probe", project.fx.db));
        assert!(!project.holds_symbol("added_for_refresh"));
        step(&["def", "added_for_refresh"], 0);
        assert!(project.holds_symbol("added_for_refresh"));

        for scope in ["all", "code", "docs", "memory"] {
            for mode in ["hybrid", "keyword", "semantic"] {
                let code = if (scope, mode) == ("code", "semantic") {
                    2
                } else {
                    0
                };
                let query = "cached article pages";
                step(&["search", query, "--scope", scope, "--mode", mode], code);
            }
        }
        step(&["pack", "--task", "delete article", "--budget", "2000"], 0);
        // `init` wrote a key that the agent's call does not carry.
        std::fs::remove_file(project.fx.home.join("mcp-api-key")).expect("api key");
        explore(&project, &env, "delete article");
        check("explore");
    }
}

#[test]
fn update_and_sync_report_no_embedding_debt() {
    const DEBTS: &str = "SELECT COUNT(*) FROM events WHERE name = 'embed_debt'";
    let server = Server::start();
    for env in [server.env(), no_backend_env()] {
        let project = Project::recorded("no-embed-debt");
        project.commit_sources();
        let recorded_debts = project.count(DEBTS);
        let asked = server.requests();
        for (command, deleted) in [
            ("update", "shop/cleanup.py"),
            ("sync", "web/article-client.ts"),
        ] {
            let added = format!("added_before_{command}");
            project.add_function("shop/store.py", &format!("edited_before_{command}"));
            project.add_function("shop/articles.py", &format!("changed_before_{command}"));
            project.add_function(&format!("shop/{added}.py"), &added);
            std::fs::remove_file(project.fx.repo.join(deleted)).expect("delete");

            let run = project.ok(&env, &[command, "--workspace", &project.ws]);

            let said = run.combined();
            assert!(!said.contains("awaiting embed"), "{env:?} {said}");
            assert!(project.holds_symbol(&added), "{env:?} {said}");
        }
        // Before `report`, whose health checks do ask the server.
        assert_eq!(server.requests(), asked, "{env:?}");
        let report = project.ok(&env, &["report", "--json"]).stdout;
        assert!(!report.contains("embed_debt"), "{env:?} {report}");
        assert_eq!(project.count(DEBTS), recorded_debts, "{env:?}");
    }
}

/// `cairn dashboard` in its own process.
struct Dashboard {
    _daemon: Daemon,
    address: String,
}

impl Dashboard {
    fn spawn(project: &Project) -> Dashboard {
        let mut command = cairn_command(
            &project.fx.home,
            Some(&project.fx.ws),
            &project.env(&[]),
            &["dashboard", "--db", &project.fx.db, "--port", "0"],
        );
        let mut daemon = Daemon(command.stdout(Stdio::piped()).spawn().expect("spawn"));
        let mut banner = String::new();
        BufReader::new(daemon.0.stdout.as_mut().expect("stdout"))
            .read_line(&mut banner)
            .expect("banner");
        let address = banner
            .split_once("http://")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .unwrap_or_else(|| panic!("no address in {banner:?}"))
            .to_string();
        Dashboard {
            _daemon: daemon,
            address,
        }
    }

    /// The body of a successful answer.
    fn request(&self, method: &str, path: &str) -> String {
        let mut stream = TcpStream::connect(&self.address).expect("connect");
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nSec-Fetch-Site: same-origin\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n",
            self.address
        )
        .expect("send");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("response");
        assert!(
            response.starts_with("HTTP/1.1 200"),
            "{method} {path}: {response}"
        );
        let (_, body) = response.split_once("\r\n\r\n").expect("body");
        body.to_string()
    }
}

/// Removes what two runs cannot share: times, durations, sizes and what FR-006 excepts.
struct Mask(Vec<(Regex, &'static str)>);

impl Mask {
    fn new() -> Mask {
        let rules = [
            (
                r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d(:\d\d(\.\d+)?)?(Z|\+00:00)?",
                "<TIME>",
            ),
            (r"\b\d\d:\d\d:\d\d\b", "<TIME>"),
            (r"\b\d+(\.\d+)? ?(ms|s|m|h|d)( ago)?\b", "<SPAN>"),
            (r"\b\d+(\.\d+)? ?([KMG]i?B|bytes)\b", "<SIZE>"),
            (
                r#""([a-z_]*(_s|_ms|_at|_epoch|_bytes|_mb|timestamp|ts|uptime))": ?[\d.]+"#,
                "\"$1\": <N>",
            ),
            (
                r"; \d+ stored code vectors are unused, `cairn index` drops them",
                "",
            ),
        ];
        Mask(
            rules
                .map(|(rule, with)| (Regex::new(rule).expect("rule"), with))
                .into(),
        )
    }

    fn apply(&self, text: &str) -> String {
        self.0.iter().fold(text.to_string(), |text, (rule, with)| {
            rule.replace_all(&text, *with).into_owned()
        })
    }
}

/// Everything a user and an agent can read about the recorded project, in a fixed order.
fn readings(project: &Project) -> Vec<(String, String)> {
    let mask = Mask::new();
    let mut readings = Vec::new();
    let mut read = |label: String, text: String| readings.push((label, mask.apply(&text)));
    let mut cli = |args: &[&str]| {
        let run = project.run(&[], args);
        let text = format!(
            "exit {:?}\n{}\n[stderr]\n{}",
            run.code, run.stdout, run.stderr
        );
        read(args.join(" "), text);
    };
    let queries = [
        "delete article",
        "delete_article",
        "removing drafts nobody edits",
        "cached article pages",
    ];
    let scopes = ["all", "code", "docs", "memory"];
    let modes = ["hybrid", "semantic", "keyword"];
    for query in queries {
        for scope in scopes {
            for mode in modes {
                let args = ["search", query, "--scope", scope, "--mode", mode];
                cli(&[&args[..], &["--limit", "50", "--json"]].concat());
            }
        }
        cli(&["search", query]);
        cli(&["pack", "--task", query, "--budget", "4000", "--json"]);
    }
    for args in [
        &["stats"][..],
        &["status"],
        &["metrics", "--quality", "--json"],
        &["metrics", "--builds", "--json"],
        &["metrics", "--json"],
        &["embed"],
        &["doctor", "--json"],
        &["report", "--json"],
    ] {
        cli(args);
    }

    let mut calls: Vec<(&str, Value)> = Vec::new();
    for query in queries {
        calls.push(("explore", json!({ "query": query })));
        for scope in scopes {
            for mode in modes {
                let arguments = json!({ "query": query, "scope": scope, "mode": mode });
                calls.push(("search", arguments));
            }
        }
    }
    for ((tool, arguments), reply) in calls.iter().zip(agent_calls(project, &[], &calls)) {
        read(format!("{tool} {arguments}"), reply);
    }

    let dashboard = Dashboard::spawn(project);
    for page in [
        "/",
        "/workspaces",
        "/projects",
        "/health",
        "/graph",
        "/history",
        "/history.json",
        "/tokens",
        "/chains",
        "/memory",
        "/tasks",
        "/knowledge",
        "/wiki",
        "/embeddings",
        "/database",
        "/settings",
    ] {
        let mut body = dashboard.request("GET", page);
        if page == "/database" {
            body = without_code_vector_counts(&body);
        }
        read(page.to_string(), body);
    }
    let parity = dashboard.request("POST", "/settings/parity-check");
    read("parity check".to_string(), parity);
    readings
}

/// The database page without the row counts of the tables that hold code vectors.
fn without_code_vector_counts(page: &str) -> String {
    let in_graph = Regex::new(r#"("name": "(embeddings(_mv)?|vec(mv)?_\w+)", "rows": )\d+"#);
    let page = in_graph.expect("rule").replace_all(page, "${1}<N>");
    let code_table = Regex::new(r">\s*(embeddings(_mv)?|vec(mv)?_\w+)\s*<").expect("rule");
    let number = Regex::new(r">\s*[\d,]+\s*<").expect("rule");
    page.split("<tr")
        .map(|row| {
            if code_table.is_match(row) {
                number.replace_all(row, "><N><").into_owned()
            } else {
                row.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("<tr")
}

#[test]
fn stored_code_vectors_change_no_answer() {
    // One folder for both runs, so that paths and everything derived from them agree.
    let project = Project::recorded("code-vectors-ignored");
    assert!(!project.code_vectors().is_empty());
    let with = readings(&project);

    std::fs::remove_dir_all(&project.fx.home).expect("clear");
    std::fs::create_dir_all(project.fx.repo.join(".git")).expect("repo marker");
    std::fs::write(project.fx.repo.join("mod.py"), "").expect("source");
    project.lay_out();
    project.copy_index();
    let conn = project.conn();
    for (table, _) in project.code_vectors() {
        let table = table.trim_end_matches("_rowids");
        conn.execute(&format!("DELETE FROM {table}"), [])
            .unwrap_or_else(|e| panic!("{table}: {e}"));
    }
    drop(conn);
    assert_eq!(project.code_vectors(), []);
    let without = readings(&project);

    assert_eq!(with.len(), without.len());
    for ((label, with), (_, without)) in with.iter().zip(&without) {
        let differ = with.lines().zip(without.lines()).find(|(a, b)| a != b);
        assert!(with == without, "{label}: first difference {differ:.600?}");
    }
}

#[test]
fn full_index_drops_code_vectors_and_says_so_once() {
    for command in ["index", "build", "init"] {
        let project = Project::recorded(&format!("drop-by-{command}"));
        assert!(!project.code_vectors().is_empty());
        let kept = project.knowledge_vectors();
        let args = [command, "--workspace", &project.ws];
        if command == "init" {
            // `init` builds only when the index holds no graph.
            let run = project.ok(&[], &args);
            assert!(!run.combined().contains(DROPPED), "{}", run.report());
            assert!(!project.code_vectors().is_empty());
            project
                .conn()
                .execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM symbols; DELETE FROM files;")
                .expect("remove the graph");
        }

        let first = project.ok(&[], &args);

        assert_eq!(
            first.stderr.matches(DROPPED).count(),
            1,
            "{}",
            first.report()
        );
        assert!(!first.stdout.contains(DROPPED), "{}", first.report());
        assert_eq!(project.code_vectors(), [], "{command}");
        assert_eq!(project.knowledge_vectors(), kept, "{command}");
        let again = project.ok(&[], &args);
        assert!(!again.combined().contains(DROPPED), "{}", again.report());
    }

    let project = Project::recorded("keep-on-incremental");
    project.commit_sources();
    project.add_function("shop/store.py", "added_for_update");
    project.ok(&[], &["update", "--workspace", &project.ws]);
    assert!(project.holds_symbol("added_for_update"));
    project.add_function("shop/articles.py", "added_for_sync");
    project.ok(&[], &["sync", "--workspace", &project.ws]);
    assert!(project.holds_symbol("added_for_sync"));
    project.add_function("shop/cleanup.py", "added_for_build");
    project.ok(
        &[],
        &["build", "--repo", "repo", "--workspace", &project.ws],
    );
    assert!(project.holds_symbol("added_for_build"));
}

#[test]
fn failed_full_index_keeps_the_old_index() {
    let project = Project::recorded("failed-index");
    assert!(!project.code_vectors().is_empty());
    let args = ["index", "--workspace", &project.ws];
    let assert_failed = |reason: &str, before: &[String]| {
        let run = project.run(&[], &args);
        assert_eq!(run.code, Some(1), "{}", run.report());
        assert!(run.combined().contains(reason), "{}", run.report());
        assert!(!run.combined().contains(DROPPED), "{}", run.report());
        assert!(
            project.content() == before,
            "the old index changed: {reason}"
        );
    };

    let sources = ["shop", "web"].map(|folder| project.fx.repo.join(folder));
    let before = project.content();
    for folder in &sources {
        std::fs::remove_dir_all(folder).expect("remove sources");
    }
    assert_failed("no source files found", &before);

    copy_tree(&recorded().join("project"), &project.fx.repo);
    // A reader over unsaved log frames keeps the new index from replacing the old one.
    let (writer, reader) = (project.conn(), project.conn());
    writer
        .execute("UPDATE files SET path = path", [])
        .expect("write");
    reader
        .execute_batch("BEGIN; SELECT COUNT(*) FROM files;")
        .expect("read");
    let before = project.content();
    assert_failed("cannot swap over", &before);
}

#[test]
fn code_never_reaches_the_embedding_server() {
    const CODE: [&str; 3] = ["zqbody", "zqname", "zqdoc"];
    const SOURCE: &str = r#"def zqname_delete_article(article_id):
    """zqdoc: delete an article, see http://zqdoc.example.invalid/delete."""
    return "zqbody http://zqbody.example.invalid/" + article_id
"#;
    for backend in ["hash", "local", "native", "server", "omlx", "ollama"] {
        let project = Project::new(&format!("privacy-{backend}"));
        std::fs::write(project.fx.repo.join("shop/zqname_module.py"), SOURCE).expect("source");
        project.commit_sources();
        let marker = "---\ntype: spec\ntitle: Retention zqknow\n---\nDelete an article zqknow.\n";
        std::fs::write(
            Path::new(&project.knowledge).join("knowledge/marker.md"),
            marker,
        )
        .expect("knowledge");
        let server = Server::start();
        let mut env = vec![
            ("CAIRN_EMBED_BACKEND", backend),
            ("CAIRN_EMBED_BASE_URL", server.base.as_str()),
            ("CAIRN_SCIP_COMMANDS", ""),
            ("NO_PROXY", ""),
            ("no_proxy", ""),
        ];
        for proxy in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            env.push((proxy, server.base.as_str()));
        }

        project.ok(&env, &["index", "--workspace", &project.ws]);
        project.ok(&env, &["build", "--workspace", &project.ws]);
        project.add_function("shop/zqname_module.py", "zqname_updated");
        project.ok(&env, &["update", "--workspace", &project.ws]);
        assert!(project.holds_symbol("zqname_updated"));
        project.add_function("shop/zqname_module.py", "zqname_synced");
        project.ok(&env, &["sync", "--workspace", &project.ws]);
        assert!(project.holds_symbol("zqname_synced"));
        for mode in ["hybrid", "keyword"] {
            let args = [
                "search",
                "delete article",
                "--scope",
                "code",
                "--mode",
                mode,
            ];
            let found = project.ok(&env, &args);
            assert!(found.stdout.contains("zqname"), "{}", found.report());
        }
        assert_eq!(server.requests(), [""; 0], "{backend}");

        // `native` has no embedder in a default build, so these may refuse.
        project.run(&env, &["wiki", "import", &project.docs]);
        project.run(&env, &["embed"]);
        project.run(&env, &["search", "delete article"]);
        project.ok(
            &env,
            &["pack", "--task", "delete article", "--budget", "2000"],
        );
        explore(&project, &env, "delete article");
        project.run(&env, &["doctor"]);

        let requests = server.requests();
        let served = matches!(backend, "server" | "omlx" | "ollama");
        assert_eq!(!requests.is_empty(), served, "{backend}: {requests:?}");
        if served {
            assert!(
                requests.iter().any(|request| request.contains("zqknow")),
                "{requests:?}"
            );
        }
        for request in requests {
            let request = request.to_lowercase();
            for marker in CODE {
                assert!(!request.contains(marker), "{backend}: {request}");
            }
        }
    }
}
