//! Name matches show by themselves and no answer points to a removed option.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::net::{SocketAddr, TcpListener};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, cairn_command, run_cairn};
use serde_json::json;

/// Above every short answer, below the callers of `log_line`.
const RESULT_CAP: &str = "600";

const JOBS: &[u8] = b"class Mailer:
    def dispatch(self, payload):
        return send_remote(payload)


class Printer:
    def dispatch(self, payload):
        return send_remote(payload)


def run_jobs(handler):
    return handler.dispatch(1)


def untouched():
    return 1
";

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
        let env = [
            ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
            ("CAIRN_MAX_RESULT_CHARS", RESULT_CAP),
        ];
        let args = [
            "serve",
            "run",
            "--read-only",
            "--db",
            &fx.db,
            "--port",
            &port,
        ];
        let mut command = cairn_command(&fx.home, Some(&fx.ws), &env, &args);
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

    fn call(&mut self, tool: &str, symbol: &str) -> String {
        let reply = self.client.call_tool(tool, json!({"name": symbol}));
        assert_ne!(reply["result"]["isError"], true, "{tool}: {reply}");
        let text = reply["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{tool}: {reply}"))
            .to_string()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn project() -> DocFixture {
    let fx = DocFixture::new("name-matches");
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    fx.write_ws("repo/app/jobs.py", JOBS);
    let mut log = "def log_line():\n    return 1\n".to_string();
    for number in 0..30 {
        log.push_str(&format!(
            "\n\ndef step_{number}():\n    return log_line()\n"
        ));
    }
    fx.write_ws("repo/app/log.py", log.as_bytes());
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    let args = ["index", "--workspace", workspace, "--db", &fx.db];
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
    assert!(run.ok(), "{}", run.report());
    fx
}

fn assert_points_to_no_option(answer: &str) {
    for hint in ["--fuzzy", "fuzzy="] {
        assert!(!answer.contains(hint), "names {hint}: {answer}");
    }
}

#[test]
fn name_matches_show_and_no_answer_points_to_a_removed_option() {
    let fx = project();

    let cli = |command: &str, symbol: &str| {
        let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];
        let args = [command, symbol, "--db", &fx.db, "--no-refresh"];
        let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
        assert_points_to_no_option(&run.combined());
        (run.code, run.stdout, run.stderr)
    };
    let answered = |stdout: &str, stderr: &str| (Some(0), stdout.to_string(), stderr.to_string());
    let negative = |stderr: &str| (Some(1), String::new(), stderr.to_string());

    assert_eq!(
        cli("callers", "send_remote"),
        answered(
            "app/jobs.py:3  method dispatch  (repo)  [calls unresolved]\n\
             app/jobs.py:8  method dispatch  (repo)  [calls unresolved]\n",
            "0 precise callers; showing fuzzy name-match candidates \
             (verify each against the code).\n",
        )
    );
    assert_eq!(
        cli("callees", "run_jobs"),
        answered(
            "unknown    dispatch                            app/jobs.py:12  (unresolved)  \
             (repo)  [calls ambiguous]\n",
            "0 precise callees; showing fuzzy name-match candidates \
             (verify each against the code).\n",
        )
    );
    assert_eq!(
        cli("callers", "absent_name"),
        negative("No callers found for 'absent_name'.\n")
    );
    assert_eq!(
        cli("callees", "untouched"),
        negative("No callees found for 'untouched'.\n")
    );
    for symbol in ["send_remote", "untouched"] {
        assert_eq!(
            cli("impact", symbol),
            negative(&format!("No impacted symbols for '{symbol}'.\n"))
        );
    }

    let mut server = Server::start(&fx);
    let mut mcp = |tool: &str, symbol: &str| {
        let answer = server.call(tool, symbol);
        assert_points_to_no_option(&answer);
        answer
    };
    assert_eq!(
        mcp("get_callers", "send_remote"),
        "0 precise callers for 'send_remote'; 2 fuzzy candidates (name-match only -- verify \
         each against actual code before treating it as a real caller):\n  \
         method dispatch  app/jobs.py:3  (repo)\n  method dispatch  app/jobs.py:8  (repo)"
    );
    assert_eq!(
        mcp("get_callees", "run_jobs"),
        "0 precise callees for 'run_jobs'; 1 fuzzy candidates (includes unresolved/external \
         calls -- verify each before treating it as a real callee):\n  \
         dispatch (unresolved)  app/jobs.py:12"
    );
    assert_eq!(
        mcp("get_callers", "absent_name"),
        "No callers found for 'absent_name' (checked precise and fuzzy)."
    );
    assert_eq!(
        mcp("get_callees", "untouched"),
        "No callees found for 'untouched' (checked precise and fuzzy)."
    );
    for symbol in ["send_remote", "untouched"] {
        assert_eq!(
            mcp("impact_analysis", symbol),
            format!(
                "Impact of '{symbol}': 0 total impacted symbols.\n\
                 (0 precise within-repo callers — run callers to see name matches before \
                 concluding unused.)"
            )
        );
    }
    let long = mcp("get_callers", "log_line");
    assert!(
        long.contains("[TRUNCATED: 'get_callers' returned "),
        "{long}"
    );
}
