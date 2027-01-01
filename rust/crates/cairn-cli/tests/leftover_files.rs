//! Files that only removed features wrote stay as they are and answer nothing.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use common::{DocFixture, cairn_command, with_folder, without_folder};
use regex::Regex;
use serde_json::{Value, json};

const MARKER: &str = "zyzzyva";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals")
}

fn is_leftover(rel: &str) -> bool {
    let guide = rel.starts_with("compass/") && !rel.starts_with("compass/promoted-");
    guide
        || ["_tasks/", "_wiki/", "wiki/pages/", "reports/architecture/"]
            .iter()
            .any(|folder| rel.starts_with(folder))
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("source folder") {
        let item = item.expect("folder item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target);
        } else {
            std::fs::copy(item.path(), target).expect("copy");
        }
    }
}

/// Every file and link below `root` as a `/` path relative to it.
fn files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let item = item.expect("folder item");
            if item.file_type().expect("file type").is_dir() {
                folders.push(item.path());
            } else {
                let path = item.path();
                let rel = path.strip_prefix(root).expect("below the root");
                found.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

type Leftovers = BTreeMap<String, (Vec<u8>, SystemTime)>;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The recorded project, store and knowledge folder laid out as a registered workspace.
struct Install {
    fx: DocFixture,
    home: PathBuf,
    knowledge: PathBuf,
    db: String,
}

impl Install {
    fn new(tag: &str) -> Install {
        let fx = DocFixture::new(tag);
        copy_tree(&fixture().join("project"), &fx.ws.join("repo"));
        std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
        copy_tree(&fixture().join("docs"), &fx.docs);
        let knowledge = fx.ws.join(".knowledge");
        copy_tree(&fixture().join("bundle"), &knowledge);
        let dir = fx.ws.display().to_string();
        for rel in files(&knowledge) {
            let path = knowledge.join(rel);
            let text = std::fs::read_to_string(&path).expect("entry");
            if text.contains("<DIR>") {
                std::fs::write(path, with_folder(&text, &dir)).expect("entry");
            }
        }
        // A registered daemon on a closed port, so that no command probes a running one.
        fx.write_ws(
            "home/Library/LaunchAgents/dev.cairn.mcp.plist",
            b"<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
              <string>serve</string><string>run</string><string>--port</string><string>1</string>\
              </array></dict></plist>",
        );
        let home = fx.ws.join("home");
        let mut install = Install {
            fx,
            home,
            knowledge,
            db: String::new(),
        };
        install.succeed(&["init", "--no-build", "--workspace", &dir]);
        let registry = std::fs::read_to_string(install.home.join("workspaces.json"));
        let registry: Value = serde_json::from_str(&registry.expect("registry")).expect("JSON");
        let store = registry[&dir].as_str().expect("registered store");
        let db = install.home.join(store).join(".kg");
        std::fs::copy(fixture().join("baseline.kg"), &db).expect("store");
        install.db = db.display().to_string();
        // The copies have new modification times.
        install.succeed(&["sync", "--no-decay", "--workspace", &dir]);
        // The sync rendered the skills of the bundle's flows; the cases start without agent files.
        std::fs::remove_dir_all(install.fx.ws.join(".agents")).expect("flow skills");
        install
    }

    fn dir(&self) -> String {
        self.fx.ws.display().to_string()
    }

    fn pinned(&self, mut command: Command) -> Command {
        // Keeps any installed cairn and agent client of this machine out of reach.
        #[cfg(unix)]
        command.env("PATH", "/usr/bin:/bin");
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid");
        command
    }

    fn command(&self, args: &[&str]) -> Command {
        let knowledge = self.knowledge.display().to_string();
        let env = [
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("COLUMNS", "300"),
            ("TZ", "UTC"),
        ];
        self.pinned(cairn_command(&self.home, Some(&self.fx.ws), &env, args))
    }

    fn output(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn cairn");
        let mut input = child.stdin.take().expect("stdin");
        input.write_all(stdin.as_bytes()).expect("feed stdin");
        drop(input);
        child.wait_with_output().expect("wait for cairn")
    }

    fn succeed(&self, args: &[&str]) -> String {
        let out = self.output(args, "");
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("text")
    }

    fn git(&self, args: &[&str]) {
        let mut command = self.pinned(Command::new("git"));
        command.arg("-C").arg(self.fx.ws.join("repo")).args(args);
        let out = command.output().expect("run git");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn commit_project(&self) {
        std::fs::remove_dir_all(self.fx.ws.join("repo/.git")).expect("repository marker");
        self.git(&["init", "-q", "-b", "main"]);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "fixture"]);
    }

    fn leftovers(&self) -> Leftovers {
        files(&self.knowledge)
            .into_iter()
            .filter(|rel| is_leftover(rel))
            .map(|rel| {
                let path = self.knowledge.join(&rel);
                let bytes = std::fs::read(&path).expect("leftover");
                let modified = path.metadata().and_then(|m| m.modified()).expect("time");
                (rel, (bytes, modified))
            })
            .collect()
    }

    fn remove_leftovers(&self) {
        for rel in self.leftovers().into_keys() {
            std::fs::remove_file(self.knowledge.join(rel)).expect("leftover");
        }
    }

    /// Puts the marker word into every leftover and dates it in the past.
    fn mark_leftovers(&self, broken_manifest: bool) {
        let line = format!(
            "\n{MARKER}: `refund_card` in `shop/payments.py` and `shop/gone.py`; \
             see wiki/documents/returns and knowledge/spec/order-view.\n"
        );
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for (rel, (bytes, _)) in self.leftovers() {
            let text = String::from_utf8(bytes).expect("text");
            let marked = if !rel.ends_with(".json") {
                let described = format!("\ndescription: {MARKER} ");
                text.replacen("\ndescription: ", &described, 1) + &line
            } else if broken_manifest {
                format!("{{ {MARKER} not json")
            } else {
                let described = format!("\"description\": \"{MARKER} ");
                text.replace("\"description\": \"", &described)
            };
            let path = self.knowledge.join(rel);
            std::fs::write(&path, marked).expect("leftover");
            let file = std::fs::File::options().write(true).open(path);
            file.expect("leftover").set_modified(old).expect("time");
        }
    }
}

/// The text without what differs between two installations: folders, times and durations.
struct Mask {
    dir: String,
    rules: Vec<(Regex, &'static str)>,
}

impl Mask {
    fn new(install: &Install) -> Mask {
        let rules = [
            (r"\b[0-9a-f]{16}\b", "<STORE>"),
            (
                r"\d{4}-\d{2}-\d{2}([T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?( ?UTC|Z|\+00:00)?)?",
                "<TIME>",
            ),
            (r"\b\d{2}:\d{2}(:\d{2})?\b", "<TIME>"),
            (r"\b1[6-9]\d{8}(\.\d+)?\b", "<TIME>"),
            (
                r#"("[a-z_]*(_ms|_bytes|age_s|duration)"): ?[0-9.]+"#,
                "$1:<N>",
            ),
            (r"\b\d+(\.\d+)? ?(B|KB|MB|GB|KiB|MiB)\b", "<SIZE>"),
            (
                r"\b\d+(\.\d+)? ?(ms|µs|s|sec|seconds?|minutes?)\b",
                "<SPAN>",
            ),
            (r"-[0-9a-f]{6}\b", "-<ID>"),
            (r"127\.0\.0\.1:\d+", "127.0.0.1:<PORT>"),
        ];
        Mask {
            dir: install.dir(),
            rules: rules
                .into_iter()
                .map(|(pattern, with)| (Regex::new(pattern).expect("pattern"), with))
                .collect(),
        }
    }

    fn apply(&self, text: &str) -> String {
        // The templates escape `/`.
        let plain = without_folder(&text.replace("&#x2f;", "/"), &self.dir);
        self.rules.iter().fold(plain, |text, (pattern, with)| {
            pattern.replace_all(&text, *with).into_owned()
        })
    }
}

/// What one installation answered, step by step, checked for leftover text.
struct Transcript {
    mask: Mask,
    ids: Vec<String>,
    steps: Vec<(String, String)>,
}

impl Transcript {
    fn add(&mut self, step: String, answer: &str) {
        let lower = answer.to_lowercase();
        let gone = [
            MARKER,
            "compass/shop",
            "wiki/pages/",
            "reports/architecture",
            "_tasks/",
            "_wiki/",
        ];
        for word in gone.into_iter().chain(self.ids.iter().map(String::as_str)) {
            assert!(!lower.contains(word), "{step}: {word} in {answer}");
        }
        let step = self.mask.apply(&step);
        self.steps.push((step, self.mask.apply(answer)));
    }

    fn run_with(&mut self, install: &Install, args: &[&str], stdin: &str, exit: i32) {
        let out = install.output(args, stdin);
        let answer = format!(
            "{}\n--- stderr\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(exit), "{args:?}: {answer}");
        self.add(args.join(" "), &answer);
    }

    fn run(&mut self, install: &Install, args: &[&str]) {
        self.run_with(install, args, "", 0);
    }
}

fn graph_commands(install: &Install, seen: &mut Transcript) {
    let dir = install.dir();
    let docs = format!("{dir}/docs/typed");
    // A SCIP index of one document without occurrences.
    let index = b"\x12\x12\x0a\x10shop/payments.py";
    let scip = install.fx.write_ws("one.scip", index).display().to_string();
    for args in [
        &["index", "--workspace", &dir][..],
        &["sync", "--no-decay", "--workspace", &dir],
        &["sync", "--file", "repo/shop/payments.py"],
        &["census", "--workspace", &dir],
        &["import-scip", &scip],
        &["checkpoint"],
        &["embed"],
        &["def", "refund_card"],
        &["callers", "refund_card"],
        &["callees", "cancel_order", "--json"],
        &["search", "refund the card"],
        &[
            "search",
            "--scope",
            "all",
            "--json",
            "repo architecture overview",
        ],
        &[
            "search",
            "--scope",
            "docs",
            "--json",
            "navigation guide for shop",
        ],
        &["search", "--scope", "memory", "--json", "refund the card"],
        &["search", "--scope", "code", "--json", "refund the card"],
        &["grep", "refund_card"],
        &["path", "--from", "cancel_order", "--to", "restock"],
        &["impact", "refund_card"],
        &["impact", "refund_card", "--json"],
        &["map"],
        &["tree", "repo"],
        &["status", "--details"],
        &["rationale"],
        &["viz", "--symbol", "cancel_order"],
        &["context", "shop/payments.py"],
        &["context", "shop/orders.py"],
        &["story", "As a user I want to cancel an order"],
        &["impact", "--diff"],
        &["config"],
        &["version"],
        &["skill", "generate", "shop"],
        &["term", "add", "Reimbursement", "--code", "refund_card"],
        &["term", "list"],
        &["term", "remove", "Reimbursement"],
        &[
            "knowledge",
            "import",
            "--staged",
            "--dir",
            &docs,
            "--ingest",
        ],
    ] {
        seen.run(install, args);
    }
    // A repository with no dependency either way exits 1.
    seen.run_with(install, &["deps", "repo"], "", 1);
}

fn knowledge_commands(install: &Install, seen: &mut Transcript) {
    let docs = format!("{}/docs/typed", install.dir());
    let linked = format!("{}/docs/linked", install.dir());
    for args in [
        &["knowledge", "list"][..],
        &["knowledge", "islands"],
        &["knowledge", "islands", "--json"],
        &["knowledge", "related", "knowledge/spec/refund-policy"],
        &["knowledge", "chain", "knowledge/spec/cancel-window"],
        &["knowledge", "suggest"],
        &["knowledge", "suggest", "--json"],
        &["knowledge", "review"],
        &["knowledge", "impact", "refund"],
        &[
            "knowledge",
            "add",
            "--title",
            "Parcel note",
            "--body",
            "A parcel waits a week.",
        ],
        &[
            "knowledge",
            "status",
            "knowledge/spec/store-hours",
            "archived",
        ],
        &["knowledge", "import", &docs],
        &["knowledge", "rebuild"],
        &["knowledge", "embed"],
        &[
            "knowledge",
            "workflow",
            "add",
            "--title",
            "Refunds",
            "--step",
            "Refund::Pay back",
        ],
        &["knowledge", "workflow", "trace", "Cancel an order"],
        &["knowledge", "workflow", "sync", "--all"],
        // A waiting doc-link task names this document.
        &["knowledge", "remove", "knowledge/spec/order-view"],
        &["knowledge", "import", &linked],
        &["knowledge", "show", "wiki/documents/returns"],
        &["knowledge", "remove", "wiki/documents/returns"],
        &["knowledge", "import", &linked],
        &["memory", "list"],
        &["memory", "stats"],
        &["memory", "timeline", "refund_card"],
        &["memory", "digest"],
        &["memory", "review"],
        &[
            "memory",
            "record",
            "decision",
            "Refunds take a day",
            "--body",
            "They do.",
        ],
        &["memory", "reflect"],
        &[
            "memory",
            "review",
            "--keep",
            "memory/pending/no-refund-before-the-release-2c7f31",
        ],
        &[
            "memory",
            "demote",
            "memory/tribal/refunds-go-to-the-first-card-a01b77",
        ],
        &[
            "memory",
            "promote",
            "memory/tribal/order-numbers-are-never-reused-5d2e90",
        ],
        &[
            "memory",
            "forget",
            "memory/tribal/holiday-refunds-are-slow-9b4c21",
        ],
        &["memory", "batch-critic"],
        &["memory", "consolidate"],
        &["memory", "decay"],
        &["memory", "purge", "--dry-run"],
        &["memory", "embed"],
        &[
            "memory",
            "capture",
            "--session-transcript",
            "[]",
            "--session-id",
            "fixture",
        ],
    ] {
        seen.run(install, args);
    }
    let draft = files(&install.knowledge.join("memory/drafts"))
        .first()
        .map(|file| format!("memory/drafts/{}", file.trim_end_matches(".md")))
        .expect("a draft");
    seen.run(
        install,
        &["memory", "evolve", &draft, "--body", "Two days."],
    );
    // Stale entries of other kinds exist, so the answer lists them and exits 1.
    seen.run_with(install, &["validate-paths", "--mark"], "", 1);
    for args in [&["status"][..], &["doctor"], &["metrics"], &["report"]] {
        seen.run(install, args);
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn installed_hooks(install: &Install, seen: &mut Transcript) {
    install.commit_project();
    let dir = install.dir();
    let client = [
        "install-agents",
        "--client",
        "claude",
        "--scope",
        "workspace",
        "--git-hooks",
        "--yes",
    ];
    seen.run(install, &client);
    seen.run(install, &["install-agents", "--refresh"]);

    let transcript = install.fx.write_ws(
        "transcript.jsonl",
        br#"{"type":"user","message":{"role":"user","content":"Which card gets the refund?"}}"#,
    );
    let payments = format!("{dir}/repo/shop/payments.py");
    for (hook, payload) in [
        ("session_start", json!({})),
        (
            "pre_search",
            json!({"tool_name": "Grep", "tool_input": {"pattern": "refund_card"}}),
        ),
        ("post_edit", json!({"tool_input": {"file_path": payments}})),
        (
            "session_end",
            json!({"transcript_path": transcript, "session_id": "fixture"}),
        ),
    ] {
        seen.run_with(install, &["hooks", "run", hook], &payload.to_string(), 0);
    }
    let memories = install.knowledge.join("memory");
    let before = files(&memories).len();
    let failure = json!({"tool_name": "Bash", "tool_input": {"command": "pytest"},
        "error": "refund_card raised"});
    let hook = ["hooks", "run", "post_tool_failure"];
    // The capture is a detached process. A first failure is only counted, the second is recorded.
    seen.run_with(install, &hook, &failure.to_string(), 0);
    let store = rusqlite::Connection::open(&install.db).expect("open store");
    wait_until("no counted failure", || {
        let count = "SELECT COUNT(*) FROM memory_failure_signatures";
        store.query_row(count, [], |row| row.get::<_, i64>(0)) == Ok(1)
    });
    seen.run_with(install, &hook, &failure.to_string(), 0);
    wait_until("no captured failure", || files(&memories).len() > before);

    #[cfg(unix)]
    for (hook, arguments) in [
        ("post-commit", &[][..]),
        ("post-checkout", &["HEAD", "HEAD", "1"]),
    ] {
        let mut command = install.pinned(Command::new("bash"));
        // `wait` keeps the test until the sync the hook starts in the background ends.
        command
            .args(["-c", ". \"$0\" \"$@\"; wait", &format!(".git/hooks/{hook}")])
            .args(arguments)
            .current_dir(install.fx.ws.join("repo"))
            .env("HOME", &install.home)
            .env("CAIRN_EMBED_BACKEND", "hash")
            .env("CAIRN_KNOWLEDGE", &install.knowledge);
        let out = command.output().expect("run the git hook");
        assert!(out.status.success(), "{hook}: {out:?}");
    }
    seen.run(install, &["status"]);
    seen.run(
        install,
        &[
            "uninstall-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
        ],
    );
}

fn mcp_tools(install: &Install, seen: &mut Transcript) {
    let free = TcpListener::bind("127.0.0.1:0").expect("free port");
    let address: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let port = address.port().to_string();
    let args = [
        "serve",
        "run",
        "--allow-writes",
        "--db",
        &install.db,
        "--port",
        &port,
    ];
    let mut command = install.command(&args);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut server = Server(command.spawn().expect("start the server"));
    let started = Instant::now();
    while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
        let exited = server.0.try_wait().expect("server state");
        assert!(exited.is_none(), "the server exited: {exited:?}");
        assert!(started.elapsed() < Duration::from_secs(30), "no server");
        std::thread::sleep(Duration::from_millis(50));
    }
    // `install-agents` made the key the server now asks for.
    let key = std::fs::read_to_string(install.home.join("mcp-api-key")).expect("API key");
    let mut client = mcp::McpClient::keyed(address, key.trim()).expect("client");
    client.initialize();
    let calls = [
        ("find_definition", json!({"name": "refund_card"})),
        ("get_callers", json!({"name": "refund_card"})),
        ("get_callees", json!({"name": "refund_card"})),
        ("impact_analysis", json!({"name": "refund_card"})),
        ("explore", json!({"query": "cancel an order"})),
        (
            "path",
            json!({"from_pattern": "cancel_order", "to_pattern": "restock"}),
        ),
        (
            "trace_flow",
            json!({"story": "As a user I want to cancel an order"}),
        ),
        ("cross_repo_deps", json!({"repo": "repo"})),
        ("repo_map", json!({})),
        ("file_api", json!({"path": "shop/orders.py"})),
        ("visualize_graph", json!({"symbol": "cancel_order"})),
        ("search", json!({"query": "navigation guide for shop"})),
        (
            "search",
            json!({"query": "repo architecture overview", "scope": "docs"}),
        ),
        ("wiki_read", json!({"page": "wiki/documents/returns"})),
        ("trace_workflow", json!({"ref": "cancel-an-order"})),
        (
            "knowledge_add",
            json!({"title": "Lockers", "body": "One parcel.", "doc_type": "spec"}),
        ),
        (
            "knowledge_status",
            json!({"doc_id": "knowledge/spec/cancel-window-v1", "new_status": "archived"}),
        ),
        (
            "record_memory",
            json!({"type": "decision", "title": "Stock first", "body": "Yes."}),
        ),
        ("generate_flow", json!({"entry": "cancel_order"})),
    ];
    let mut listed = client.list_tools();
    listed.sort();
    let mut called: Vec<&str> = calls.iter().map(|(tool, _)| *tool).collect();
    called.sort_unstable();
    called.dedup();
    assert_eq!(listed, called, "every tool is called");
    for (tool, arguments) in calls {
        let reply = client.call_tool(tool, arguments.clone());
        assert_ne!(reply["result"]["isError"], true, "{tool}: {reply}");
        seen.add(format!("{tool} {arguments}"), &reply["result"].to_string());
    }
}

fn dashboard_pages(install: &Install, seen: &mut Transcript) {
    let args = ["dashboard", "--db", &install.db, "--port", "0"];
    let mut command = install.command(&args);
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut server = Server(command.spawn().expect("start the dashboard"));
    let mut stdout = BufReader::new(server.0.stdout.take().expect("stdout"));
    let mut banner = String::new();
    stdout.read_line(&mut banner).expect("banner");
    let address: SocketAddr = banner
        .split_once("http://")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|address| address.trim_end_matches('/').parse().ok())
        .unwrap_or_else(|| panic!("no address in {banner:?}"));
    for path in [
        "/",
        "/workspaces",
        "/projects",
        "/health",
        "/graph",
        "/graph/candidates?name=save",
        "/graph/suggest?q=save",
        "/graph/neighbors?name=refund_card",
        "/graph/inspect?name=refund_card",
        "/palette/results",
        "/palette/results?q=shop",
        "/history",
        "/history.csv",
        "/history.json",
        "/tokens",
        "/tokens.csv",
        "/tokens.json",
        "/chains",
        "/memory",
        "/memory/tribal/stock-goes-back-3f0c1a",
        "/knowledge",
        "/knowledge/graph",
        "/knowledge/graph/inspect?id=knowledge/spec/refund-policy",
        "/knowledge/spec/refund-policy",
        "/wiki",
        "/wiki?q=architecture",
        "/wiki/repo/overview",
        "/tasks",
        "/documents/returns",
        "/embeddings",
        "/database",
        "/settings",
        "/editor/symbol?name=refund_card",
        "/editor/file?path=shop/payments.py",
        "/editor/file?path=web/order-client.ts",
        "/editor/status",
    ] {
        let response = mcp::http_request(address, "GET", path, &[], None).expect("page");
        let status = response.status();
        assert!(status < 500, "{path}: {status} {}", response.body);
        seen.add(
            format!("GET {path}"),
            &format!("{status}\n{}", response.body),
        );
    }
}

/// Every kept command, tool, hook and page over one installation.
fn answers(install: &Install, ids: Vec<String>) -> Vec<(String, String)> {
    let mut seen = Transcript {
        mask: Mask::new(install),
        ids,
        steps: Vec::new(),
    };
    install.commit_project();
    graph_commands(install, &mut seen);
    knowledge_commands(install, &mut seen);
    installed_hooks(install, &mut seen);
    mcp_tools(install, &mut seen);
    dashboard_pages(install, &mut seen);
    seen.steps
}

/// The lines of an answer; a listing by write time is compared without its order.
fn ordered<'a>(step: &str, answer: &'a str) -> Vec<&'a str> {
    let mut lines: Vec<&str> = answer.lines().collect();
    if step == "GET /memory" {
        lines.sort_unstable();
    }
    lines
}

/// The files of a workspace and its home, with what differs between runs masked.
#[cfg(unix)]
fn tree(install: &Install) -> Vec<String> {
    let mask = |pattern: &str, with: &str, path: String| {
        let pattern = Regex::new(pattern).expect("pattern");
        pattern.replace(&path, with).into_owned()
    };
    let mut paths: Vec<String> = files(&install.fx.ws)
        .into_iter()
        .filter(|path| !path.starts_with("docs/") && !path.starts_with("repo/.git/objects/"))
        .map(|path| mask(r"^home/[0-9a-f]{16}/", "home/<STORE>/", path))
        .map(|path| mask(r"_tasks/[0-9a-f]{12}", "_tasks/<TASK>", path))
        .map(|path| mask(r"(recorded-here)-[0-9a-f]{6}", "$1-<ID>", path))
        .map(|path| format!("./{path}"))
        .collect();
    paths.sort();
    paths
}

/// Installs the agent files, uninstalls, and compares what went with the recording.
#[cfg(unix)]
fn assert_uninstall_removes_the_recorded_files(install: &Install, setup: &str) {
    // Not a folder the uninstall knows; it would refuse the whole knowledge folder.
    let _ = std::fs::remove_dir_all(install.knowledge.join("terms"));
    install.commit_project();
    install.succeed(&[
        "install-agents",
        "--client",
        "claude",
        "--scope",
        "workspace",
        "--git-hooks",
        "--yes",
    ]);
    let before = tree(install);
    let leftovers = install.leftovers();
    install.succeed(&["uninstall", "--dry-run"]);
    assert_eq!(tree(install), before);
    assert_eq!(install.leftovers(), leftovers);
    install.succeed(&["uninstall", "--yes"]);
    let mut kept = tree(install);
    let removed: Vec<String> = before
        .into_iter()
        .filter(|path| match kept.iter().position(|other| other == path) {
            Some(found) => {
                kept.remove(found);
                false
            }
            None => true,
        })
        .collect();

    let text = std::fs::read_to_string(fixture().join("answers/uninstall.json"));
    let recorded: Value = serde_json::from_str(&text.expect("recording")).expect("JSON");
    let recorded = recorded.as_array().expect("setups");
    let recorded = recorded
        .iter()
        .find(|recorded| recorded["setup"] == setup)
        .expect("recorded setup");
    // Agent files the Baseline installed and this version does not ship.
    let unshipped = ["rule08-precise-then-fuzzy.md", "task-queue.md"];
    let mut expected: Vec<&str> = recorded["removed"]
        .as_array()
        .expect("removed files")
        .iter()
        .map(|path| path.as_str().expect("path"))
        .filter(|path| !unshipped.iter().any(|name| path.ends_with(name)))
        .collect();
    expected.sort_unstable();
    assert_eq!(removed, expected, "{setup}");
}

#[test]
fn validate_export_uninstall_and_waiting_tasks_keep_their_rules() {
    let install = Install::new("leftovers-rules");
    let knowledge = &install.knowledge;
    let guide = std::fs::read_to_string(knowledge.join("compass/shop.md")).expect("guide");
    let missing = "\nSee `shop/gone.py`.\n";
    let gone = guide
        .replace("\nresource: shop\n", "\nresource: shop/gone.py\n")
        .replace("\ntitle: shop\n", "\ntitle: gone\n")
        + missing;
    std::fs::write(knowledge.join("compass/gone.md"), gone).expect("guide");
    std::fs::write(knowledge.join("compass/broken.md"), "no front matter\n").expect("guide");
    for rel in [
        "wiki/pages/repo/overview.md",
        "reports/architecture/repo.md",
    ] {
        let path = knowledge.join(rel);
        let text = std::fs::read_to_string(&path).expect("leftover") + missing;
        std::fs::write(path, text).expect("leftover");
    }
    let before = install.leftovers();

    let text = std::fs::read_to_string(fixture().join("answers/leftovers.json"));
    let recorded: Value = serde_json::from_str(&text.expect("recording")).expect("JSON");
    let recorded = |args: &[&str]| {
        let cases = recorded["cases"].as_array().expect("cases");
        let case = cases.iter().find(|case| case["args"] == json!(args));
        case.expect("recorded case").clone()
    };
    // The recordings hold the findings, which these commands head and count in their own words.
    for (args, expected) in [
        (
            &["validate"][..],
            "1 conformance error\n  compass/broken.md: Missing required field: type\n",
        ),
        (
            &["verify", "compass/shop"],
            "[OK] compass/shop (quality=1.00)\n",
        ),
        (
            &["validate-paths"],
            "found 2 stale concepts\n  \
             [STALE] knowledge/business-rule/stock-first  (verified: 0.75)\n  \
             [STALE] memory/tribal/restock-counts-twice-5a1c0e  (verified: 0.667)\n",
        ),
    ] {
        let case = recorded(args);
        let out = install.output(args, "");
        assert_eq!(out.status.code().map(i64::from), case["exit"].as_i64());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(stdout, expected, "{args:?}");
    }
    let marked = install.output(&["validate-paths", "--mark"], "");
    let marked = String::from_utf8_lossy(&marked.stdout).into_owned();
    assert!(marked.contains("marked 2 stale concepts"), "{marked}");

    let done = ["task", "complete", "32f59c67ffcb", "--result", "none"];
    let out = install.output(&done, "");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "error: 'cairn task' was removed; nothing replaces it.\n"
    );
    assert!(out.stdout.is_empty(), "{out:?}");

    let export = install.fx.ws.join("export");
    let target = export.display().to_string();
    install.succeed(&["knowledge", "export", "--out", &target]);
    for (rel, (bytes, _)) in &before {
        let copy = std::fs::read(export.join(".knowledge").join(rel));
        assert_eq!(copy.ok().as_ref(), Some(bytes), "{rel}");
    }
    assert_eq!(install.leftovers(), before);

    // Few enough entries left that `suggest` has room for every pair.
    for folder in [
        "memory",
        "compass",
        "wiki/documents",
        "wiki/features",
        "knowledge/decision",
        "knowledge/workflow",
    ] {
        for rel in files(&install.knowledge) {
            if rel.starts_with(folder) && !is_leftover(&rel) {
                std::fs::remove_file(install.knowledge.join(rel)).expect("entry");
            }
        }
    }
    // The waiting doc-link task names both, and neither has a link.
    let suggested = install.succeed(&["knowledge", "suggest"]);
    for entry in ["knowledge/spec/order-view", "knowledge/spec/store-hours"] {
        assert!(suggested.contains(entry), "{entry}: {suggested}");
    }
    assert_eq!(install.leftovers(), before);

    #[cfg(unix)]
    {
        let whole = Install::new("leftovers-uninstall");
        assert_uninstall_removes_the_recorded_files(&whole, "the recorded bundle and an install");

        let only = Install::new("leftovers-uninstall-only");
        for rel in files(&only.knowledge) {
            if !is_leftover(&rel) {
                std::fs::remove_file(only.knowledge.join(rel)).expect("entry");
            }
        }
        remove_empty_folders(&only.knowledge);
        assert_uninstall_removes_the_recorded_files(&only, "leftovers and an install");
    }
}

#[cfg(unix)]
fn remove_empty_folders(root: &Path) {
    for item in std::fs::read_dir(root).expect("folder") {
        let path = item.expect("folder item").path();
        if path.is_dir() {
            remove_empty_folders(&path);
            let _ = std::fs::remove_dir(path);
        }
    }
}

#[test]
fn leftovers_are_never_changed_read_or_counted() {
    let without = Install::new("leftovers-without");
    without.remove_leftovers();
    let with = [false, true].map(|broken_manifest| {
        let install = Install::new("leftovers-with");
        install.mark_leftovers(broken_manifest);
        install
    });
    let task_ids: Vec<String> = with[0]
        .leftovers()
        .keys()
        .filter_map(|rel| rel.strip_prefix("_tasks/"))
        .filter_map(|file| file.split('.').next())
        .map(str::to_string)
        .collect();
    assert!(task_ids.len() >= 6, "{task_ids:?}");

    let expected = answers(&without, task_ids.clone());
    assert_eq!(without.leftovers(), Leftovers::new(), "a leftover appeared");
    for install in &with {
        let before = install.leftovers();
        let found = answers(install, task_ids.clone());
        assert_eq!(install.leftovers(), before);
        assert_eq!(found.len(), expected.len());
        for ((step, answer), (_, wanted)) in found.iter().zip(&expected) {
            let (lines, wanted) = (ordered(step, answer), ordered(step, wanted));
            for (line, wanted) in lines.iter().zip(&wanted) {
                assert_eq!(line, wanted, "{step}");
            }
            assert_eq!(lines.len(), wanted.len(), "{step}");
        }
    }
}
