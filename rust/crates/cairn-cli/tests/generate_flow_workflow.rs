//! `generate_flow` writes a workflow document and nothing else.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, cairn_command, run_cairn};
use serde_json::{Value, json};

const WORKFLOW: &str = "knowledge/workflow/flow-cancel-order.md";
const GUIDE: &str = "compass/flow-cancel_order.md";
const REFUSED: &str =
    "generate_flow only makes workflows now; to read the call chain use trace_flow.";

struct Server {
    process: Child,
    client: mcp::McpClient,
}

impl Server {
    /// A server with writes allowed, plus `flags`.
    fn start(fx: &DocFixture, flags: &[&str]) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let mut args = vec![
            "serve",
            "run",
            "--allow-writes",
            "--db",
            &fx.db,
            "--port",
            &port,
        ];
        args.extend_from_slice(flags);
        let mut command = cairn_command(&fx.home, Some(&fx.ws), &env(fx), &args);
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

    /// `(isError, text)` of one tool call.
    fn call(&mut self, tool: &str, arguments: Value) -> (bool, String) {
        let reply = self.client.call_tool(tool, arguments);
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

fn env(fx: &DocFixture) -> [(&'static str, &str); 1] {
    [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())]
}

fn baseline_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals")
}

/// What the Baseline answered and wrote for `cancel_order`.
fn recorded() -> Value {
    let path = baseline_fixture().join("answers/generate-flow.json");
    let text = std::fs::read_to_string(path).expect("recorded answers");
    serde_json::from_str(&text).expect("recorded JSON")
}

fn recorded_file<'a>(recorded: &'a Value, path: &str) -> &'a str {
    let written = recorded["files"]["written"].as_array().expect("written");
    let file = written.iter().find(|file| file["path"] == path);
    let file = file.unwrap_or_else(|| panic!("{path} is not recorded"));
    file["content"].as_str().expect("content")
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

/// The recorded project, with the Baseline's compass guide left over.
fn project(recorded: &Value) -> DocFixture {
    let fx = DocFixture::new("flow-workflow");
    copy_tree(&baseline_fixture().join("project"), &fx.ws.join("repo"));
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    let guide = recorded_file(recorded, GUIDE);
    fx.write_ws(&format!("knowledge/{GUIDE}"), guide.as_bytes());
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    let args = ["index", "--workspace", workspace, "--db", &fx.db];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env(&fx), &args, None);
    assert!(run.ok(), "{}", run.report());
    fx
}

/// Every file of the knowledge folder but the lock and the log, by relative path.
fn knowledge_files(fx: &DocFixture) -> BTreeMap<String, String> {
    let root = fx.knowledge_path();
    let mut files = BTreeMap::new();
    let mut folders = vec![root.clone()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let path = item.expect("folder item").path();
            if path.is_dir() {
                folders.push(path);
            } else if !path.ends_with(".okf.lock") && !path.ends_with("log.md") {
                let name = path.strip_prefix(&root).expect("below the folder");
                let name = name.to_str().expect("utf8 name").replace('\\', "/");
                files.insert(name, std::fs::read_to_string(path).expect("file"));
            }
        }
    }
    files
}

/// The write time and version masked as the recording masks them.
fn masked(content: &str) -> String {
    let lines = content.split('\n').map(|line| {
        if line.starts_with("  at: ") {
            "  at: '<TIME>'"
        } else {
            line
        }
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    text.replace(env!("CARGO_PKG_VERSION"), "<VERSION>")
}

#[test]
fn generate_flow_writes_a_workflow_and_nothing_else() {
    let recorded = recorded();
    let fx = project(&recorded);
    let before = knowledge_files(&fx);
    let first_line = recorded["calls"][0]["result"].as_str().expect("result");
    let answer = first_line.lines().next().expect("workflow line");

    let mut server = Server::start(&fx, &[]);
    for arguments in [
        json!({"entry": "cancel_order"}),
        json!({"entry": "cancel_order", "as_workflow": true}),
    ] {
        let reply = server.call("generate_flow", arguments.clone());
        assert_eq!(reply, (false, answer.to_string()), "{arguments}");
        let mut after = knowledge_files(&fx);
        let workflow = after.remove(WORKFLOW).expect("workflow document");
        assert_eq!(masked(&workflow), recorded_file(&recorded, WORKFLOW));
        assert_eq!(after, before, "{arguments} touches only the workflow");

        let (_, impact) = server.call("impact_analysis", json!({"name": "cancel_order"}));
        let id = WORKFLOW.trim_end_matches(".md");
        assert!(
            impact.contains(id),
            "{arguments} links the workflow: {impact}"
        );
        std::fs::remove_file(fx.knowledge_path().join(WORKFLOW)).expect("remove");
        let run = run_cairn(
            &fx.home,
            Some(&fx.ws),
            &env(&fx),
            &["knowledge", "rebuild", "--db", &fx.db],
            None,
        );
        assert!(run.ok(), "{}", run.report());
    }

    let bare = json!({"entry": "cancel_order"});
    server.call("generate_flow", bare.clone());
    let again = server.call("generate_flow", bare);
    let replaced = format!("{answer} (replaced an existing workflow with the same title)");
    assert_eq!(again, (false, replaced));
    std::fs::remove_file(fx.knowledge_path().join(WORKFLOW)).expect("remove");

    let refused = json!({"entry": "cancel_order", "as_workflow": false});
    let reply = server.call("generate_flow", refused.clone());
    assert_eq!(reply, (true, REFUSED.to_string()));
    assert_eq!(knowledge_files(&fx), before, "false writes nothing");
    drop(server);

    let mut server = Server::start(&fx, &["--read-only"]);
    let unchanged = recorded["read_only"][0]["result"].as_str().expect("result");
    for arguments in [
        json!({"entry": "cancel_order"}),
        json!({"entry": "cancel_order", "as_workflow": true}),
        refused,
    ] {
        let reply = server.call("generate_flow", arguments.clone());
        assert_eq!(reply, (false, unchanged.to_string()), "{arguments}");
    }
    assert_eq!(knowledge_files(&fx), before, "read-only writes nothing");
}
