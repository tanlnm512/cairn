//! The Baseline release and this build over one store and knowledge folder.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, cairn_command};
use serde_json::{Value, json};

const BASELINE: &str = "74209c94af58875e8e65ee475c63b6b7eb4dca69";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals")
}

/// The Baseline release binary, built from git once and then kept.
fn baseline_binary() -> PathBuf {
    let kept = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cairn-{BASELINE}{}", std::env::consts::EXE_SUFFIX));
    if !kept.is_file() {
        let status = Command::new("bash")
            .arg(fixture().join("record.sh"))
            .arg("--binary")
            .arg(&kept)
            .status()
            .expect("run record.sh");
        assert!(status.success(), "no Baseline build: {status}");
    }
    kept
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

/// The recorded project and documents as a workspace with a store and knowledge folder.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Workspace {
    fx: DocFixture,
    baseline: PathBuf,
}

impl Workspace {
    fn new() -> Workspace {
        let fx = DocFixture::new("removals-upgrade");
        copy_tree(&fixture().join("project"), &fx.ws.join("repo"));
        std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
        copy_tree(&fixture().join("docs"), &fx.docs);
        // A registered daemon on a closed port, so that no command probes a running one.
        fx.write_ws(
            "../Library/LaunchAgents/dev.cairn.mcp.plist",
            b"<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
              <string>serve</string><string>run</string><string>--port</string><string>1</string>\
              </array></dict></plist>",
        );
        Workspace {
            fx,
            baseline: baseline_binary(),
        }
    }

    fn env(&self) -> [(&'static str, &str); 1] {
        [("CAIRN_KNOWLEDGE", self.fx.knowledge.as_str())]
    }

    fn this_version(&self, args: &[&str]) -> Command {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut command = cairn_command(&self.fx.home, Some(&self.fx.ws), &self.env(), args);
        // Keeps any installed cairn and agent client of this machine out of reach.
        #[cfg(unix)]
        command.env("PATH", "/usr/bin:/bin");
        command
    }

    /// The same command line and environment, given to the Baseline.
    fn baseline_version(&self, args: &[&str]) -> Command {
        let pinned = self.this_version(args);
        let mut command = Command::new(&self.baseline);
        command.args(pinned.get_args()).current_dir(&self.fx.ws);
        for (key, value) in pinned.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
    }

    /// Run a command that must succeed and ask for no migration; returns its stdout.
    fn succeed(&self, mut command: Command) -> String {
        let out = command.output().expect("run cairn");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{command:?}: {out:?}");
        let said = format!("{stdout}{stderr}").to_lowercase();
        assert!(!said.contains("migrat"), "{command:?}: {said}");
        stdout
    }

    /// A command of this version over the store.
    fn new_run(&self, args: &[&str]) -> String {
        self.succeed(self.this_version(&[args, &["--db", &self.fx.db]].concat()))
    }

    /// A command of the Baseline over the store.
    fn old_run(&self, args: &[&str]) -> String {
        self.succeed(self.baseline_version(&[args, &["--db", &self.fx.db]].concat()))
    }

    fn add_function(&self, name: &str) {
        let payments = self.fx.ws.join("repo/shop/payments.py");
        let mut source = std::fs::read_to_string(&payments).expect("source");
        source.push_str(&format!(
            "\n\ndef {name}(payment):\n    return refund_card(payment)\n"
        ));
        std::fs::write(&payments, source).expect("changed source");
    }

    /// The id of the one recorded memory.
    fn memory_id(&self) -> String {
        let tiers = std::fs::read_dir(self.fx.knowledge_path().join("memory")).expect("memory");
        let ids: Vec<String> = tiers
            .flat_map(|tier| {
                let tier = tier.expect("tier").path();
                let name = tier.file_name().expect("tier name").to_string_lossy();
                let files = std::fs::read_dir(&tier).expect("tier folder");
                files
                    .map(|file| file.expect("memory file").path())
                    .filter(|path| path.extension().is_some_and(|e| e == "md"))
                    .map(|path| {
                        let stem = path.file_stem().expect("memory name").to_string_lossy();
                        format!("memory/{name}/{stem}")
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(ids.len(), 1, "{ids:?}");
        ids[0].clone()
    }

    /// A server of this version, stopped when dropped.
    fn serve(&self, options: &[&str]) -> (Server, SocketAddr) {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let args = [&["serve", "run", "--port", &port], options].concat();
        let mut command = self.this_version(&args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let mut server = Server(command.spawn().expect("start the server"));
        let started = Instant::now();
        while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
            let exited = server.0.try_wait().expect("server state");
            assert!(exited.is_none(), "the server exited: {exited:?}");
            assert!(started.elapsed() < Duration::from_secs(30), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        (server, address)
    }

    /// `generate_flow` of `entry` through a server of this version.
    fn generate_flow(&self, entry: &str) {
        let (_server, address) = self.serve(&["--allow-writes", "--db", &self.fx.db]);
        let mut client = mcp::McpClient::connect(address).expect("client");
        client.initialize();
        let reply: Value = client.call_tool("generate_flow", json!({"entry": entry}));
        assert_ne!(reply["result"]["isError"], true, "{reply}");
    }
}

/// Every file below `root` with its bytes, by `/` path relative to it.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let item = item.expect("folder item");
            let path = item.path();
            let kind = item.file_type().expect("file type");
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                let rel = path.strip_prefix(root).expect("below the root");
                let rel = rel.to_string_lossy().replace('\\', "/");
                found.insert(rel, std::fs::read(&path).expect("file"));
            }
        }
    }
    found
}

fn contains_all(answer: &str, expected: &[&str]) {
    for text in expected {
        assert!(answer.contains(text), "{text} is missing: {answer}");
    }
}

#[test]
#[ignore = "builds the Baseline release; needs full git history"]
fn old_and_new_version_use_each_others_store() {
    let ws = Workspace::new();
    let version = ws.succeed(ws.baseline_version(&["--version"]));
    assert_eq!(version.trim(), "cairn 0.29.0");
    let root = ws.fx.ws.display().to_string();
    let linked = ws.fx.docs.join("linked").display().to_string();

    ws.old_run(&["index", "--workspace", &root]);
    ws.old_run(&["wiki", "import", &linked]);
    ws.succeed(ws.baseline_version(&[
        "knowledge",
        "add",
        "--title",
        "Parcel note",
        "--body",
        "A parcel waits a week.",
    ]));
    ws.old_run(&[
        "memory",
        "record",
        "decision",
        "Compat note",
        "--body",
        "Card refunds are paid by `refund_card`.",
        "--resource",
        "shop/payments.py",
        "--confidence",
        "0.95",
    ]);
    ws.old_run(&["dataflow", "build"]);

    ws.new_run(&["status"]);
    contains_all(&ws.new_run(&["impact", "refund_card"]), &["cancel_order"]);
    ws.new_run(&["sync", "--workspace", &root]);
    contains_all(
        &ws.new_run(&["search", "refund_card"]),
        &["shop/payments.py"],
    );
    contains_all(
        &ws.new_run(&["search", "returns follow cancel rules", "--scope", "docs"]),
        &["wiki/documents/returns"],
    );

    ws.new_run(&["index", "--workspace", &root]);
    ws.add_function("void_payment");
    ws.new_run(&["sync", "--workspace", &root]);
    ws.new_run(&["memory", "promote", &ws.memory_id()]);
    ws.generate_flow("cancel_order");

    ws.old_run(&["status"]);
    let impact = ws.old_run(&["impact", "refund_card"]);
    contains_all(&impact, &["cancel_order", "void_payment"]);
    contains_all(
        &ws.old_run(&["search", "refund_card"]),
        &["shop/payments.py"],
    );
    let documents = ws.old_run(&["search", "returns follow cancel rules", "--scope", "docs"]);
    contains_all(&documents, &["wiki/documents/returns"]);
    let knowledge = ws.old_run(&["search", "cancel_order flow", "--scope", "docs"]);
    contains_all(&knowledge, &["knowledge/workflow/flow-cancel-order"]);
    let promoted = ws.old_run(&["search", "Compat note", "--scope", "docs"]);
    contains_all(&promoted, &["knowledge/decision/compat-note"]);
    ws.old_run(&["sync", "--workspace", &root]);
    ws.old_run(&["index", "--workspace", &root]);
    contains_all(&ws.old_run(&["impact", "refund_card"]), &["void_payment"]);
}

/// Ids of the tasks `cairn task list` shows.
fn task_ids(listing: &str) -> Vec<&str> {
    listing
        .split_whitespace()
        .filter(|word| word.len() == 12 && word.chars().all(|c| c.is_ascii_hexdigit()))
        .collect()
}

#[test]
#[ignore = "builds the Baseline release; needs full git history"]
fn upgrade_of_a_baseline_installation_rewrites_and_deletes_nothing() {
    let ws = Workspace::new();
    let knowledge = ws.fx.knowledge_path();
    let root = ws.fx.ws.display().to_string();
    let linked = ws.fx.docs.join("linked").display().to_string();
    let old = |args: &[&str]| ws.succeed(ws.baseline_version(args));

    assert_eq!(old(&["--version"]).trim(), "cairn 0.29.0");
    old(&["init", "--no-build", "--workspace", &root]);
    old(&["index", "--workspace", &root]);
    old(&["wiki", "import", &linked]);
    let note = "A parcel waits a week.";
    old(&["knowledge", "add", "--title", "Parcel note", "--body", note]);
    for title in ["Refunds use the card", "Stock goes back first"] {
        let body = "Card refunds are paid by `refund_card`.";
        let resource = ["--resource", "shop/payments.py", "--confidence", "0.95"];
        let record = ["memory", "record", "decision", title, "--body", body];
        old(&[&record[..], &resource].concat());
    }
    let memories = files(&knowledge.join("memory"));
    let promoted = memories
        .keys()
        .find(|file| file.contains("refunds-use-the-card"))
        .expect("the recorded memory");
    let promoted = format!("memory/{}", promoted.trim_end_matches(".md"));
    old(&["memory", "promote", &promoted]);
    old(&[
        "knowledge",
        "workflow",
        "add",
        "--title",
        "Refunds",
        "--step",
        "Refund::Pay back",
    ]);
    let story = "As a user I want to cancel an order";
    old(&[
        "story",
        story,
        "--entry",
        "cancel_order",
        "--confirm",
        "--no-cache",
    ]);
    old(&["compass", "generate", "shop"]);
    old(&["wiki", "generate", "--llm"]);
    let pending = old(&["task", "list", "--status", "pending"]);
    let task = *task_ids(&pending).first().expect("a queued task");
    old(&["task", "claim", task, "--as", "fixture"]);
    let article = "# Page\n\nRefunds are paid by `refund_card` in `shop/payments.py`.\n\n\
                   ## Sources\n\n- [shop/payments.py](shop/payments.py)\n";
    let article = ws.fx.write_ws("article.md", article.as_bytes());
    let article = article.display().to_string();
    old(&[
        "task",
        "complete",
        task,
        "--as",
        "fixture",
        "--result-file",
        &article,
    ]);
    let client = ["--client", "claude", "--scope", "workspace", "--yes"];
    old(&[&["install-agents"][..], &client].concat());

    // Edited by hand after the Baseline's last command, so only this version could copy the word.
    let marker = "zyzzyva";
    let written = files(&knowledge);
    let mut edited = Vec::new();
    for folder in [
        "compass/shop",
        "wiki/pages/",
        "_tasks/",
        "memory/",
        "knowledge/",
    ] {
        let file = written
            .keys()
            .find(|file| file.starts_with(folder) && file.ends_with(".md"))
            .unwrap_or_else(|| panic!("nothing under {folder}: {:?}", written.keys()));
        let mut entry = std::fs::File::options()
            .append(true)
            .open(knowledge.join(file))
            .expect("entry");
        writeln!(entry, "\nHand edit {marker}: see `shop/payments.py`.").expect("hand edit");
        edited.push(file.clone());
    }
    assert!(
        written
            .keys()
            .any(|file| file.starts_with("compass/promoted-"))
    );
    assert!(written.contains_key("_wiki/manifest.json"));
    let before = files(&knowledge);

    let new = |args: &[&str]| ws.succeed(ws.this_version(args));
    // An agent file only the Baseline ships shows that the refresh reached its install.
    let dropped = ws
        .fx
        .ws
        .join(".agents/skills/cairn/references/task-queue.md");
    assert!(dropped.is_file());
    new(&["install-agents", "--refresh"]);
    assert!(!dropped.exists());
    new(&["status"]);
    new(&["doctor"]);
    contains_all(&new(&["search", "refund_card"]), &["shop/payments.py"]);
    contains_all(&new(&["context", "shop/payments.py"]), &["refund"]);
    contains_all(&new(&["impact", "refund_card"]), &["cancel_order"]);
    new(&["index", "--workspace", &root]);
    new(&["sync", "--workspace", &root]);

    let (server, address) = ws.serve(&[]);
    mcp::http_request(address, "GET", "/healthz", &[], None).expect("server health");
    drop(server);
    let mut command = ws.this_version(&["dashboard", "--port", "0"]);
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut dashboard = Server(command.spawn().expect("start the dashboard"));
    let mut banner = String::new();
    BufReader::new(dashboard.0.stdout.take().expect("stdout"))
        .read_line(&mut banner)
        .expect("banner");
    assert!(banner.contains("http://"), "{banner}");
    drop(dashboard);

    let transcript = ws.fx.write_ws(
        "transcript.jsonl",
        br#"{"type":"user","message":{"role":"user","content":"Which card gets the refund?"}}"#,
    );
    let payload = json!({"transcript_path": transcript, "session_id": "upgrade"}).to_string();
    for (hook, payload) in [("session_start", "{}"), ("session_end", payload.as_str())] {
        let mut command = ws.this_version(&["hooks", "run", hook]);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("run the hook");
        let mut input = child.stdin.take().expect("stdin");
        input.write_all(payload.as_bytes()).expect("payload");
        drop(input);
        let out = child.wait_with_output().expect("hook");
        assert!(out.status.success(), "{hook}: {out:?}");
        let said = String::from_utf8_lossy(&out.stderr).to_lowercase();
        assert!(!said.contains("migrat"), "{hook}: {said}");
    }

    let after = files(&knowledge);
    for (file, bytes) in &before {
        assert_eq!(after.get(file), Some(bytes), "{file}");
    }
    for (file, bytes) in files(&ws.fx.home) {
        let original = file
            .strip_prefix("ws/knowledge/")
            .is_some_and(|file| edited.iter().any(|edit| edit == file));
        let copies = bytes.windows(marker.len()).any(|w| w == marker.as_bytes());
        assert!(!copies || original, "{file} holds text of an edited file");
    }
}
