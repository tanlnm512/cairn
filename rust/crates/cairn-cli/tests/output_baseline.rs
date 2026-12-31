//! One-time comparisons with the program named by `CAIRN_BASELINE_BIN`; ignored in normal runs.
#![cfg(unix)]

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, Run, binary_command, git};
use prost::Message as _;
use regex::Regex;
use serde_json::{Value, json};

const ENTRY: &str = "knowledge/business-rule/orders-are-saved-once";
const OTHER: &str = "knowledge/spec/order-api";
const SOURCES: [(&str, &str); 8] = [
    (
        "cairn.json",
        r#"{"repo_namespaces":{"@shop/money":"money"}}"#,
    ),
    (
        "api/src/orders.service.ts",
        "import { Money } from '@shop/money';
export interface OrderRepo { save(order: Money): void; }

export class SqlOrderRepo implements OrderRepo {
  // WHY: an order save happens one time.
  save(order: Money): void {}
}

export class OrderService {
  constructor(private readonly repo: OrderRepo) {}
  create(total: Money): void {
    this.repo.save(total.add(total));
  }
}
",
    ),
    (
        "api/src/orders.controller.ts",
        "import { Money } from '@shop/money';
import { OrderService } from './orders.service';

@Controller('orders')
export class OrdersController {
  constructor(private readonly orders: OrderService) {}
  @Post()
  create(total: Money): void {
    this.orders.create(total);
  }
}
",
    ),
    (
        "money/index.ts",
        "export class Money {
  constructor(private readonly cents: number) {}
  add(other: Money): Money { return new Money(this.cents + other.cents); }
}
",
    ),
    ("money/bundle.min.js", "x"),
    (
        "api/jobs.py",
        "def run_jobs(x):\n    x.same()\n    return send_remote()\n",
    ),
    ("api/many.py", ""),
    (
        "docs/order-guide.md",
        "# Order guide\n\nAn order is saved once, through the order repository.\n",
    ),
];

fn utf8(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

fn baseline() -> PathBuf {
    let named = std::env::var_os("CAIRN_BASELINE_BIN").expect("CAIRN_BASELINE_BIN is not set");
    let path = std::path::absolute(named).expect("CAIRN_BASELINE_BIN");
    assert!(path.is_file(), "no Baseline program at {}", path.display());
    path
}

fn current() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cairn"))
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    std::fs::write(path, text).expect("write");
}

fn copy_tree(from: &Path, to: &Path) {
    let status = Command::new("cp")
        .arg("-pR")
        .args([from, to])
        .status()
        .expect("cp");
    assert!(status.success(), "cp {} failed", from.display());
}

/// A HOME, a workspace of two repositories and a PATH without any client program.
struct World {
    fx: DocFixture,
    saved: PathBuf,
}

#[derive(Clone, Copy)]
enum Dir {
    Ws,
    Fresh,
    Empty,
}

impl World {
    fn bare(tag: &str) -> World {
        let fx = DocFixture::new(tag);
        let saved = fx.home.with_extension("saved");
        let world = World { fx, saved };
        for dir in ["home", "empty", "bin", "out"] {
            std::fs::create_dir_all(world.root().join(dir)).expect("folder");
        }
        let curl = world.root().join("bin/curl");
        let release = concat!(r#"{"tag_name":"v"#, env!("CARGO_PKG_VERSION"), r#""}"#);
        write(&curl, &format!("#!/bin/sh\nprintf '%s' '{release}'\n"));
        std::fs::set_permissions(curl, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        write(
            &world.root().join("fresh/one.py"),
            "def one():\n    return 1\n",
        );
        std::fs::create_dir_all(world.root().join("fresh/.git")).expect("repo marker");
        world
    }

    /// The indexed workspace with knowledge, memories, terms, telemetry and faults, prepared by the Baseline.
    fn prepared(tag: &str) -> World {
        let world = World::bare(tag);
        let base = baseline();
        let ws = world.fx.ws.clone();
        for (path, source) in SOURCES {
            write(&ws.join(path), source);
        }
        // More definitions of one name than the caps of `def`, `callers` and `impact`.
        let caller = "class C:\n    def same(self):\n        pass\n\n    def go(self):\n        self.same()\n\n\n";
        let many: String = (0..201)
            .map(|n| format!("class C{n}:\n    def same(self):\n        pass\n\n"))
            .collect();
        write(&ws.join("api/many.py"), &format!("{caller}{many}"));
        for repo in ["api", "money"] {
            let dir = ws.join(repo);
            git(&dir, &["init", "-q", "-b", "main"]);
            git(&dir, &["add", "."]);
            git(&dir, &["commit", "-q", "-m", "one"]);
        }
        let ok = |args: &[&str]| {
            let run = world.run(&base, Dir::Ws, &[("CAIRN_TELEMETRY", "on")], args);
            assert!(
                run.code.is_some_and(|c| c < 2),
                "{args:?}: {}",
                run.report()
            );
            run.stdout
        };
        ok(&["index", "--workspace", utf8(&ws)]);
        ok(&["embed"]);
        ok(&[
            "knowledge",
            "add",
            "--type",
            "business-rule",
            "--title",
            "Orders are saved once",
            "--body",
            "An order save happens one time per request. See `SqlOrderRepo.save` in `src/orders.service.ts`.",
            "--affects",
            "api",
            "--tags",
            "orders",
            "--affects-modules",
            "src/orders.service.ts",
        ]);
        ok(&[
            "knowledge",
            "add",
            "--type",
            "spec",
            "--title",
            "Order API",
            "--body",
            "The order API saves a new order, see knowledge/business-rule/orders-are-saved-once.",
            "--affects",
            "api",
        ]);
        ok(&["knowledge", "import", "docs"]);
        ok(&[
            "knowledge",
            "workflow",
            "add",
            "--title",
            "Save flow",
            "--step",
            "save::writes",
        ]);
        for (kind, title, body) in [
            (
                "pattern",
                "Guard empty orders",
                "Reject an order without a total before save.",
            ),
            (
                "decision",
                "Money is stored in cents",
                "Never use floating point for an order total.",
            ),
            (
                "pattern",
                "Old rule",
                "Call `Gone.missing` before an order save.",
            ),
        ] {
            let resource = "src/orders.service.ts";
            ok(&[
                "memory",
                "record",
                kind,
                title,
                "--body",
                body,
                "--resource",
                resource,
            ]);
        }
        ok(&[
            "term",
            "add",
            "order",
            "--code",
            "Order",
            "--alias",
            "purchase",
            "--meaning",
            "A request to buy.",
        ]);
        ok(&["index", "--workspace", utf8(&ws)]);
        for args in [
            &["search", "order"][..],
            &["search", "zzqqnothing"],
            &["def", "save"],
            &["def", "same"],
            &["callers", "add"],
            &["callees", "create"],
            &["grep", "save"],
            &["impact", "Money"],
            &["path", "--from", "add", "--to", "Money"],
            &["story", "Create an order"],
            &["context", "money/index.ts"],
        ] {
            ok(args);
        }
        let db = ok(&["config", "--db"]);
        let index = rusqlite::Connection::open(db.trim()).expect("index");
        index
            .execute(
                "INSERT INTO parse_errors (id, file_path, repo_id, error_message, timestamp) \
                 VALUES ('e1', 'broken.ts', 'api', 'unreadable', 1.0)",
                [],
            )
            .expect("parse error");
        drop(index);
        write(
            &ws.join("api/src/orders.controller.ts"),
            &format!("{}export const changed = 1;\n", SOURCES[2].1),
        );
        world.scip_file();
        copy_tree(world.root(), &world.saved);
        world
    }

    fn root(&self) -> &Path {
        &self.fx.home
    }

    fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    /// The folders and stores as they were prepared, at the same path.
    fn restore(&self) {
        std::fs::remove_dir_all(self.root()).expect("remove the world");
        copy_tree(&self.saved, self.root());
    }

    fn folder(&self, dir: Dir) -> PathBuf {
        match dir {
            Dir::Ws => self.fx.ws.clone(),
            Dir::Fresh => self.root().join("fresh"),
            Dir::Empty => self.root().join("empty"),
        }
    }

    fn command(&self, program: &Path, dir: Dir, env: &[(&str, &str)], args: &[&str]) -> Command {
        let none: &[(&str, &str)] = &[];
        let folder = self.folder(dir);
        let mut command = binary_command(program, &self.home(), Some(&folder), none, args);
        let path = format!(
            "{}:/usr/bin:/bin:/usr/sbin:/sbin",
            self.root().join("bin").display()
        );
        command.env("PATH", path).env("USERPROFILE", self.home());
        for setting in [
            "COLUMNS",
            "NO_COLOR",
            "CLICOLOR",
            "CLICOLOR_FORCE",
            "CARGO_HOME",
        ] {
            command.env_remove(setting);
        }
        command.envs(env.iter().copied()).stdin(Stdio::null());
        command
    }

    fn run(&self, program: &Path, dir: Dir, env: &[(&str, &str)], args: &[&str]) -> Run {
        let output = self
            .command(program, dir, env, args)
            .output()
            .expect("spawn cairn");
        Run {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// A SCIP index of one document whose occurrence meets no symbol.
    fn scip_file(&self) {
        use cairn_build::scip::proto;
        let range = proto::SingleLineRange {
            line: 50,
            start_character: 0,
            end_character: 4,
        };
        let document = proto::Document {
            relative_path: "one.py".to_string(),
            occurrences: vec![proto::Occurrence {
                symbol: "scip-x ghost a 1.0.0/f( f).".to_string(),
                typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(range)),
                ..proto::Occurrence::default()
            }],
            ..proto::Document::default()
        };
        let index = proto::Index {
            documents: vec![document],
            ..proto::Index::default()
        };
        std::fs::write(self.root().join("ghost.scip"), index.encode_to_vec()).expect("SCIP index");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.saved);
    }
}

/// An MCP server of `program` on a free port, recorded as the daemon of this HOME.
struct Server {
    process: Child,
    address: SocketAddr,
}

fn free_address() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("free port")
}

impl Server {
    fn start(world: &World, program: &Path, address: SocketAddr) -> Server {
        let port = address.port().to_string();
        let args = ["serve", "run", "--allow-writes", "--port", &port];
        let process = world
            .command(program, Dir::Ws, &[], &args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the server");
        let server = Server { process, address };
        let answers = (0..600).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            TcpStream::connect(address).is_ok()
        });
        assert!(answers, "no server on {address}");
        let pidfile = world.home().join("mcp-daemon.pid");
        std::fs::write(pidfile, server.process.id().to_string()).expect("pidfile");
        // Checks that look for the daemon must find this one, never the default port.
        let config = world.run(program, Dir::Ws, &[], &["config", "--mcp-config"]);
        assert!(
            config.stdout.contains(&format!(":{port}/mcp")),
            "{}",
            config.report()
        );
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// `text` with what differs between two runs of one program named.
fn masked(text: &str) -> String {
    let mut text = text
        .replace(utf8(&baseline()), "<CAIRN>")
        .replace(utf8(&current()), "<CAIRN>")
        .replace(env!("CARGO_PKG_VERSION"), "<version>");
    for (pattern, name) in [
        (
            r"\d{4}-\d\d-\d\d([T ]\d\d:\d\d(:\d\d(\.\d+)?)?(Z|[+-]\d\d:?\d\d)?)?",
            "<date>",
        ),
        (r"\b\d\d:\d\d:\d\d\b", "<clock>"),
        (r"\b1[6-9]\d{8}(\.\d+)?\b", "<epoch>"),
        (r"\b\d+[smhd] old\b", "<age> old"),
        (r"\b\d+(\.\d+)?(ms|s)\b", "<t>"),
        (r"(127\.0\.0\.1|localhost):\d+", "<address>"),
        (r"\bpid \d+", "pid <pid>"),
        (
            r#"(memory/[a-z]+/[^\s"'\\)\]]+?)-[0-9a-f]{6}\b"#,
            "$1-<hash>",
        ),
    ] {
        let pattern = Regex::new(pattern).expect("pattern");
        text = pattern.replace_all(&text, name).into_owned();
    }
    text
}

/// One run of a sequence: its exit code, folder and arguments.
type Step = (i32, Dir, &'static [&'static str]);

/// Every command that prints text except `search`, in the order run.
const TEXT_COMMANDS: &[Step] = &[
    (0, Dir::Ws, &["status"]),
    (0, Dir::Ws, &["status", "--details"]),
    (0, Dir::Ws, &["def", "save"]),
    (1, Dir::Ws, &["def", "nothing_here"]),
    (0, Dir::Ws, &["def", "same"]),
    (0, Dir::Ws, &["callers", "add"]),
    (0, Dir::Ws, &["callers", "same"]),
    (0, Dir::Ws, &["callers", "send_remote"]),
    (1, Dir::Ws, &["callers", "nothing_here"]),
    (0, Dir::Ws, &["callees", "create"]),
    (0, Dir::Ws, &["grep", "save"]),
    (0, Dir::Ws, &["grep", "zzqqnothing"]),
    (0, Dir::Ws, &["path", "--from", "add", "--to", "Money"]),
    (0, Dir::Ws, &["impact", "Money"]),
    (0, Dir::Ws, &["impact", "save"]),
    (0, Dir::Ws, &["impact", "same"]),
    (0, Dir::Ws, &["impact", "--diff"]),
    (0, Dir::Ws, &["deps", "api"]),
    (1, Dir::Ws, &["deps", "nope"]),
    (0, Dir::Ws, &["map"]),
    (0, Dir::Ws, &["tree", "api"]),
    (1, Dir::Ws, &["context", "money/index.ts"]),
    (0, Dir::Ws, &["context", "api/src/orders.service.ts"]),
    (0, Dir::Ws, &["story", "Create an order"]),
    (0, Dir::Ws, &["rationale"]),
    (0, Dir::Ws, &["viz", "--symbol", "save"]),
    (0, Dir::Ws, &["knowledge", "list"]),
    (0, Dir::Ws, &["knowledge", "show", ENTRY]),
    (
        0,
        Dir::Ws,
        &["knowledge", "show", "wiki/documents/order-guide"],
    ),
    (1, Dir::Ws, &["knowledge", "show", "nope"]),
    (0, Dir::Ws, &["knowledge", "related", ENTRY]),
    (0, Dir::Ws, &["knowledge", "islands"]),
    (0, Dir::Ws, &["knowledge", "chain", OTHER]),
    (0, Dir::Ws, &["knowledge", "impact", "order"]),
    (0, Dir::Ws, &["knowledge", "suggest"]),
    (0, Dir::Ws, &["knowledge", "review"]),
    (0, Dir::Ws, &["knowledge", "rebuild"]),
    (0, Dir::Ws, &["knowledge", "embed"]),
    (1, Dir::Ws, &["knowledge", "status", OTHER, "published"]),
    (1, Dir::Ws, &["knowledge", "status", OTHER, "deprecated"]),
    (0, Dir::Ws, &["knowledge", "import", "--dry-run", "docs"]),
    (0, Dir::Ws, &["knowledge", "import", "docs"]),
    (2, Dir::Ws, &["knowledge", "import", "--staged"]),
    (0, Dir::Ws, &["knowledge", "workflow", "trace", "Save flow"]),
    (
        0,
        Dir::Ws,
        &["knowledge", "workflow", "sync", "--all", "--dry-run"],
    ),
    (1, Dir::Ws, &["knowledge", "workflow", "sync", "--all"]),
    (
        0,
        Dir::Ws,
        &["knowledge", "export", "--out", "../out/export"],
    ),
    (0, Dir::Ws, &["knowledge", "remove", OTHER]),
    (0, Dir::Ws, &["memory", "list"]),
    (0, Dir::Ws, &["memory", "stats"]),
    (0, Dir::Ws, &["memory", "timeline", "save"]),
    (0, Dir::Ws, &["memory", "review"]),
    (0, Dir::Ws, &["memory", "digest"]),
    (0, Dir::Ws, &["memory", "reflect"]),
    (0, Dir::Ws, &["memory", "decay"]),
    (0, Dir::Ws, &["memory", "consolidate"]),
    (0, Dir::Ws, &["memory", "batch-critic"]),
    (0, Dir::Ws, &["memory", "embed"]),
    (0, Dir::Ws, &["memory", "purge", "--dry-run"]),
    (0, Dir::Ws, &["memory", "capture"]),
    (
        0,
        Dir::Ws,
        &[
            "memory",
            "record",
            "pattern",
            "Round once",
            "--body",
            "Round a total once.",
        ],
    ),
    (0, Dir::Ws, &["term", "list"]),
    (0, Dir::Ws, &["term", "add", "buyer", "--code", "Money"]),
    (0, Dir::Ws, &["term", "remove", "buyer"]),
    (1, Dir::Ws, &["term", "remove", "nope"]),
    (
        0,
        Dir::Ws,
        &["skill", "generate", "orders.service.OrderService.create"],
    ),
    (1, Dir::Ws, &["skill", "generate", "nothing_here"]),
    (0, Dir::Ws, &["validate"]),
    (1, Dir::Ws, &["validate-paths"]),
    (0, Dir::Ws, &["verify", ENTRY]),
    (0, Dir::Ws, &["config"]),
    (0, Dir::Ws, &["config", "--list"]),
    (0, Dir::Ws, &["metrics"]),
    (0, Dir::Ws, &["metrics", "--builds"]),
    (0, Dir::Ws, &["metrics", "--quality"]),
    (0, Dir::Ws, &["metrics", "--contention"]),
    (0, Dir::Ws, &["metrics", "--tokens"]),
    (0, Dir::Ws, &["metrics", "--unused"]),
    (0, Dir::Ws, &["doctor"]),
    (0, Dir::Ws, &["doctor", "--fix"]),
    (0, Dir::Ws, &["report"]),
    (0, Dir::Ws, &["version"]),
    (0, Dir::Ws, &["upgrade"]),
    (0, Dir::Ws, &["upgrade", "--check"]),
    (0, Dir::Ws, &["hooks", "install"]),
    (0, Dir::Ws, &["hooks", "uninstall"]),
    (0, Dir::Ws, &["serve", "status", "--port", "1"]),
    (
        0,
        Dir::Ws,
        &[
            "install-agents",
            "--dry-run",
            "--client",
            "claude",
            "--scope",
            "workspace",
            "--yes",
        ],
    ),
    (
        0,
        Dir::Ws,
        &[
            "install-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
            "--yes",
        ],
    ),
    (
        0,
        Dir::Ws,
        &[
            "uninstall-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
        ],
    ),
    (0, Dir::Ws, &["uninstall", "--dry-run"]),
    (2, Dir::Ws, &["task"]),
    (0, Dir::Ws, &["census"]),
    (0, Dir::Ws, &["sync"]),
    (0, Dir::Ws, &["checkpoint"]),
    (0, Dir::Ws, &["index"]),
    (0, Dir::Ws, &["embed"]),
    (0, Dir::Ws, &["init"]),
    (0, Dir::Fresh, &["init"]),
    (0, Dir::Fresh, &["index", "--with-closure"]),
    (0, Dir::Fresh, &["import-scip", "../ghost.scip"]),
    (1, Dir::Empty, &["index"]),
    (1, Dir::Empty, &["def", "save"]),
];

/// Run the steps with `program` on a fresh copy of the world, its server running.
fn sequence(world: &World, program: &Path, env: &[(&str, &str)], steps: &[Step]) -> Vec<Run> {
    world.restore();
    let _server = Server::start(world, program, free_address());
    steps
        .iter()
        .map(|(code, dir, args)| {
            let run = world.run(program, *dir, env, args);
            assert_eq!(
                run.code,
                Some(*code),
                "{} {args:?}: {}",
                program.display(),
                run.report()
            );
            run
        })
        .collect()
}

/// Characters of both streams, without what differs between two runs.
fn length(run: &Run) -> usize {
    masked(&run.combined()).chars().count()
}

/// The common commands, then failing and warning forms.
const MEASURED: &[Step] = &[
    // Refused only while this HOME holds no API key; `install-agents` stores one.
    (
        1,
        Dir::Ws,
        &["serve", "run", "--host", "0.0.0.0", "--port", "1"],
    ),
    (0, Dir::Ws, &["sync"]),
    (0, Dir::Ws, &["sync"]),
    (0, Dir::Ws, &["index"]),
    (0, Dir::Ws, &["status"]),
    (0, Dir::Ws, &["status", "--details"]),
    (0, Dir::Ws, &["census"]),
    (0, Dir::Ws, &["init"]),
    (0, Dir::Ws, &["config"]),
    (0, Dir::Ws, &["config", "--list"]),
    (0, Dir::Ws, &["doctor"]),
    (0, Dir::Ws, &["metrics"]),
    (0, Dir::Ws, &["metrics", "--builds"]),
    (0, Dir::Ws, &["search", "order"]),
    (0, Dir::Ws, &["def", "save"]),
    (0, Dir::Ws, &["callers", "add"]),
    (0, Dir::Ws, &["callees", "create"]),
    (0, Dir::Ws, &["impact", "Money"]),
    (0, Dir::Ws, &["impact", "save"]),
    (0, Dir::Ws, &["impact", "--diff"]),
    (0, Dir::Ws, &["path", "--from", "add", "--to", "Money"]),
    (0, Dir::Ws, &["map"]),
    (0, Dir::Ws, &["tree", "api"]),
    (0, Dir::Ws, &["deps", "api"]),
    (0, Dir::Ws, &["grep", "save"]),
    (0, Dir::Ws, &["story", "Create an order"]),
    (0, Dir::Ws, &["context", "api/src/orders.service.ts"]),
    (0, Dir::Ws, &["knowledge", "list"]),
    (0, Dir::Ws, &["knowledge", "show", ENTRY]),
    (0, Dir::Ws, &["knowledge", "related", ENTRY]),
    (0, Dir::Ws, &["memory", "list"]),
    (0, Dir::Ws, &["term", "list"]),
    (
        0,
        Dir::Ws,
        &[
            "install-agents",
            "--dry-run",
            "--client",
            "claude",
            "--scope",
            "workspace",
            "--yes",
        ],
    ),
    (
        0,
        Dir::Ws,
        &[
            "install-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
            "--yes",
        ],
    ),
    (
        0,
        Dir::Ws,
        &[
            "uninstall-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
        ],
    ),
    (0, Dir::Ws, &["uninstall", "--dry-run"]),
    (0, Dir::Ws, &["upgrade"]),
    (0, Dir::Ws, &["embed"]),
    (1, Dir::Ws, &["search", "zzqqnothing"]),
    (0, Dir::Fresh, &["init"]),
    (1, Dir::Ws, &["knowledge", "show", "nope"]),
    (1, Dir::Ws, &["deps", "nope"]),
    (2, Dir::Ws, &["task"]),
    (0, Dir::Ws, &["def", "same"]),
    (0, Dir::Ws, &["callers", "same"]),
    (0, Dir::Ws, &["callers", "send_remote"]),
    (0, Dir::Ws, &["impact", "same"]),
    (1, Dir::Empty, &["index"]),
    (1, Dir::Empty, &["def", "save"]),
];

/// What the Baseline and the new program say in each form of the messages table.
const MESSAGES: &[(&[&str], &str, &str)] = &[
    (&["sync"], "1 reindexed", "1 reindexed"),
    (
        &["init"],
        "Graph already present",
        "warning: graph already present",
    ),
    (
        &["init"],
        "`cairn config` to verify",
        "hint: `cairn config` to verify",
    ),
    (
        &["knowledge", "show", "nope"],
        "Error: Unknown",
        "error: Unknown",
    ),
    (
        &["deps", "nope"],
        "unknown repo 'nope'",
        "error: unknown repo 'nope'",
    ),
    (&["task"], "Error: 'cairn task'", "error: 'cairn task'"),
    (
        &["def", "same"],
        "Results capped at 50",
        "warning: capped at 50",
    ),
    (
        &["callers", "same"],
        "Results capped at the limit",
        "warning: results capped",
    ),
    (
        &["callers", "send_remote"],
        "0 precise callers",
        "warning: 0 precise callers",
    ),
    (
        &["impact", "same"],
        "Truncated: hit the",
        "warning: hit the",
    ),
    (
        &["index"],
        "Error: no source files",
        "error: no source files",
    ),
    (&["def", "save"], "Error: no graph DB", "error: no graph DB"),
    (
        &["serve", "run", "--host", "0.0.0.0", "--port", "1"],
        "without an API key",
        "without an API key",
    ),
];

#[test]
#[ignore = "one-time comparison with the Baseline program"]
fn piped_output_is_not_longer_than_the_baseline() {
    let base = baseline();
    let world = World::prepared("length");
    let old = sequence(&world, &base, &[("COLUMNS", "100")], MEASURED);
    let new = sequence(&world, &current(), &[], MEASURED);

    for (command, then, now) in MESSAGES {
        for (runs, said) in [(&old, then), (&new, now)] {
            let found = MEASURED
                .iter()
                .zip(runs.iter())
                .any(|((_, _, args), run)| args == command && run.combined().contains(said));
            assert!(found, "{command:?} did not say {said:?}");
        }
    }

    let mut longer = Vec::new();
    for ((_, _, args), (old, new)) in MEASURED.iter().zip(old.iter().zip(&new)) {
        let (before, after) = (length(old), length(new));
        println!("{before:>6} {after:>6}  {}", args.join(" "));
        assert!(before > 0 && after > 0, "{args:?} printed nothing");
        if after > before {
            longer.push(format!(
                "{args:?}: {before} -> {after}\n{}\n{}",
                masked(&old.combined()),
                masked(&new.combined())
            ));
        }
    }
    assert!(longer.is_empty(), "{}", longer.join("\n"));
}

/// Text the new program words differently: what the Baseline prints, then what stands for it now.
const REWORDED: &[(&str, &str)] = &[
    ("Error: ", "error: "),
    // index
    ("Indexing workspace", "Indexing"),
    ("◆ Workspace — ", ""),
    ("◆ Parsing code — done", "Parsing code done"),
    ("◆ Parsing code — ", "Parse "),
    ("◆ Resolving names — ", "Resolve names "),
    ("◆ Linking routes and implementations — ", "Link routes "),
    ("◆ Transitive closure — ", "Closure "),
    ("◆ Saving index — ", "Save index "),
    ("edges resolved:", "resolved"),
    ("files          1", "file 1"),
    ("└ Done", ""),
    ("└ Failed", ""),
    // init
    ("┌ Initializing cairn", "Initializing"),
    ("◆ Initialized in — ", ""),
    ("◆ Store — ", "store "),
    ("│    .kg ", "graph "),
    ("│    .knowledge ", "knowledge "),
    (
        "! Graph already present. Use `cairn index` to rebuild.",
        "warning: graph already present; use `cairn index` to rebuild.",
    ),
    ("◆ Indexed 1 files", "Indexed 1 file"),
    ("● 2 nodes, 1 edges in <t>", "nodes 2 edges 1"),
    // messages
    (
        "0 precise callers; showing fuzzy name-match candidates (verify each against the code).",
        "0 precise callers; showing name matches, verify each.",
    ),
    (
        "Results capped at 50; narrow the query for more.",
        "capped at 50; narrow the query.",
    ),
    (
        "Results capped at the limit; narrow the query for more.",
        "results capped; narrow the query.",
    ),
    ("Truncated: hit the ", "hit the "),
    ("narrow the query for full coverage.", "narrow the query."),
    // one item
    ("1 pages", "1 page"),
    ("1 hops", "1 hop"),
    (".: 1 files", ".: 1 file"),
    ("1 repo(s) depend", "1 repo depends"),
    ("1 island(s)", "1 island"),
    ("1 doc(s), oldest", "1 doc, oldest"),
    ("1 edge(s)", "1 edge"),
    ("1 document(s)", "1 document"),
    ("1 workflow(s)", "1 workflow"),
    ("1 stale concept(s).", "1 stale concept"),
    ("1 parse error(s)", "1 parse error"),
    ("1 join anomalies", "1 join anomaly"),
    ("matched 1/1 documents", "matched 1/1 doc"),
    // `(s)` forms
    ("2 repo(s)", "2 repos"),
    ("3 neighbour(s)", "3 neighbours"),
    ("5 doc(s)", "5 docs"),
    ("3 ref(s)", "3 refs"),
    ("0 passage(s)", "0 passages"),
    ("2 memory(ies)", "2 memories"),
    ("3 memory(ies)", "3 memories"),
    ("3 memory concept(s)", "3 memory concepts"),
    ("0 lock-contention event(s)", "0 lock-contention events"),
    ("tool(s) within", "tools within"),
    ("0 reference(s)", "0 references"),
    // a table header or a heading carries the label now
    ("memories (avg score ", ""),
    ("  doc: ", "  "),
    ("Client detection:", "Clients"),
    ("cairn: [ ] not installed", "not installed"),
    ("[ ] ", ""),
    // other lines
    ("Scope: workspace", "scope workspace"),
    ("Done. Registrations", "hint: registrations"),
    (
        "Done. Git hooks: run `cairn hooks uninstall` separately if needed.",
        "hint: run `cairn hooks uninstall` separately to remove git hooks.",
    ),
    (
        "Cairn Uninstaller\n(dry-run: nothing will be deleted)",
        "Cairn Uninstaller (dry run: nothing will be deleted)",
    ),
    ("would: strip wiring for claude", "claude"),
    (
        "Dry-run complete — nothing was deleted",
        "Dry run complete, nothing was deleted",
    ),
    ("Remaining (never removed):", "Never removed"),
    ("To reinstall:", "hint: reinstall with"),
    ("stray cairn serve pids", "stray serve pids"),
];

/// The Baseline at a width of 100 splits a long path in two; put the halves together.
fn unwrapped(text: &str) -> String {
    let split = Regex::new(r"(?m)^([^\n]{100})\n([^\s│]+)$").expect("pattern");
    split.replace_all(text, "${1}${2}").into_owned()
}

/// The words of `text` and how often each stands there.
fn words(text: &str) -> BTreeMap<String, usize> {
    let mut words = BTreeMap::new();
    let separators = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | ')' | '[' | ']' | '{' | '}' | ':' | ',' | ';' | '"' | '|'
            )
            || matches!(c, '\u{2500}'..='\u{28ff}')
    };
    for word in text.split(separators) {
        let word = word.trim_matches(['.', '\'', '`']);
        if word.chars().any(char::is_alphanumeric) {
            *words.entry(word.to_string()).or_insert(0) += 1;
        }
    }
    words
}

#[test]
#[ignore = "one-time comparison with the Baseline program"]
fn no_value_is_lost_outside_search() {
    let base = baseline();
    let world = World::prepared("values");
    let old = sequence(&world, &base, &[("COLUMNS", "100")], TEXT_COMMANDS);
    let new = sequence(&world, &current(), &[], TEXT_COMMANDS);

    let mut lost = Vec::new();
    let mut used = BTreeSet::new();
    for ((_, _, args), (old, new)) in TEXT_COMMANDS.iter().zip(old.iter().zip(&new)) {
        let mut before = masked(&unwrapped(&old.combined()));
        // The report keeps its words, so nothing in it may stand for something else.
        for (then, now) in REWORDED.iter().filter(|_| args != &["report"]) {
            if before.contains(then) {
                used.insert(then);
                before = before.replace(then, now);
            }
        }
        let after = masked(&new.combined());
        let found = words(&after);
        let missing: Vec<String> = words(&before)
            .into_iter()
            .filter(|(word, count)| found.get(word).copied().unwrap_or(0) < *count)
            .map(|(word, count)| format!("{word} {count}>{}", found.get(&word).unwrap_or(&0)))
            .collect();
        if !missing.is_empty() {
            lost.push(format!(
                "=== {args:?} MISSING {missing:?}\n--- old\n{before}--- new\n{after}"
            ));
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
    let unused: Vec<_> = REWORDED
        .iter()
        .filter(|(then, _)| !used.contains(then))
        .collect();
    assert!(unused.is_empty(), "allowances no output needs: {unused:?}");
}

/// One run without an expected code: folder, settings and arguments.
type Form = (
    Dir,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);

/// Successful, empty, not found, usage error, removed and failing forms beyond [`TEXT_COMMANDS`].
const FORMS: &[Form] = &[
    (Dir::Ws, &[], &[]),
    (Dir::Ws, &[], &["--version"]),
    (Dir::Ws, &[], &["help", "def"]),
    (Dir::Ws, &[], &["nosuchcommand"]),
    (Dir::Ws, &[], &["--color", "bogus", "status"]),
    (Dir::Ws, &[], &["def"]),
    (Dir::Ws, &[], &["def", "save", "--no-such-option"]),
    (Dir::Ws, &[], &["search", "order", "--scope", "bogus"]),
    (Dir::Ws, &[], &["search", "order"]),
    (Dir::Ws, &[], &["search", "zzqqnothing"]),
    (Dir::Ws, &[], &["story", "zzqqnothing"]),
    (Dir::Ws, &[], &["tree", "nope"]),
    (Dir::Ws, &[], &["context", "nope.ts"]),
    (Dir::Ws, &[], &["knowledge", "related", "nope"]),
    (Dir::Ws, &[], &["compass"]),
    (Dir::Ws, &[], &["wiki"]),
    (Dir::Ws, &[], &["dataflow"]),
    (Dir::Ws, &[], &["pack"]),
    (Dir::Ws, &[], &["review"]),
    (Dir::Ws, &[], &["update"]),
    (
        Dir::Ws,
        &[("CAIRN_READ_ONLY", "1")],
        &["term", "add", "x", "--code", "y"],
    ),
    (Dir::Empty, &[], &["index"]),
    (Dir::Empty, &[], &["def", "save", "--json"]),
    (Dir::Empty, &[], &["search", "order", "--json"]),
    (Dir::Ws, &[], &["def", "save", "--json"]),
    (Dir::Ws, &[], &["def", "nothing_here", "--json"]),
    (Dir::Ws, &[], &["callers", "add", "--json"]),
    (Dir::Ws, &[], &["callers", "nothing_here", "--json"]),
    (Dir::Ws, &[], &["callees", "create", "--json"]),
    (Dir::Ws, &[], &["callees", "nothing_here", "--json"]),
    (Dir::Ws, &[], &["search", "order", "--json"]),
    (Dir::Ws, &[], &["search", "zzqqnothing", "--json"]),
    (Dir::Ws, &[], &["grep", "save", "--json"]),
    (Dir::Ws, &[], &["grep", "zzqqnothing", "--json"]),
    (Dir::Ws, &[], &["impact", "Money", "--json"]),
    (Dir::Ws, &[], &["impact", "nothing_here", "--json"]),
    (Dir::Ws, &[], &["impact", "--diff", "--json"]),
    (Dir::Ws, &[], &["deps", "api", "--json"]),
    (Dir::Ws, &[], &["deps", "nope", "--json"]),
    (Dir::Ws, &[], &["map", "--json"]),
    (Dir::Ws, &[], &["story", "Create an order", "--json"]),
    (Dir::Ws, &[], &["story", "zzqqnothing", "--json"]),
    (Dir::Ws, &[], &["rationale", "--json"]),
    (Dir::Ws, &[], &["knowledge", "list", "--json"]),
    (Dir::Ws, &[], &["knowledge", "islands", "--json"]),
    (Dir::Ws, &[], &["knowledge", "related", ENTRY, "--json"]),
    (Dir::Ws, &[], &["knowledge", "related", "nope", "--json"]),
    (Dir::Ws, &[], &["knowledge", "chain", OTHER, "--json"]),
    (Dir::Ws, &[], &["knowledge", "review", "--json"]),
    (Dir::Ws, &[], &["knowledge", "suggest", "--json"]),
    (
        Dir::Ws,
        &[],
        &["knowledge", "workflow", "trace", "Save flow", "--json"],
    ),
    (
        Dir::Ws,
        &[],
        &["knowledge", "workflow", "trace", "nope", "--json"],
    ),
    (Dir::Ws, &[], &["term", "list", "--json"]),
    (Dir::Ws, &[], &["config", "--json"]),
    (Dir::Ws, &[], &["doctor", "--json"]),
    (Dir::Ws, &[], &["metrics", "--json"]),
    (Dir::Ws, &[], &["report", "--json"]),
];

/// The exit code and, for a `--json` form, which streams hold a JSON answer.
type Outcome = (Option<i32>, [bool; 2]);

fn outcome(run: &Run, args: &[&str]) -> Outcome {
    let json =
        |text: &str| args.contains(&"--json") && serde_json::from_str::<Value>(text.trim()).is_ok();
    (run.code, [json(&run.stdout), json(&run.stderr)])
}

fn outcomes(world: &World, program: &Path) -> Vec<(String, Outcome)> {
    world.restore();
    let _server = Server::start(world, program, free_address());
    let forms = FORMS.iter().copied();
    let text = TEXT_COMMANDS
        .iter()
        .map(|(_, dir, args)| (*dir, &[][..], *args));
    let search = (Dir::Ws, &[][..], &["search", "order"][..]);
    forms
        .chain(text)
        .chain([search])
        .map(|(dir, env, args)| {
            let run = world.run(program, dir, env, args);
            (format!("{args:?} {env:?}"), outcome(&run, args))
        })
        .collect()
}

/// Every command of `program` with the words of its help, subcommands included.
fn help_of(world: &World, program: &Path, command: &[&str], found: &mut BTreeMap<String, String>) {
    let args = [command, &["--help"]].concat();
    let run = world.run(program, Dir::Ws, &[], &args);
    assert_eq!(run.code, Some(0), "{args:?}: {}", run.report());
    let words: Vec<&str> = run.stdout.split_whitespace().collect();
    found.insert(command.join(" "), words.join(" "));
    let listed = Regex::new("^  ([a-z][a-z0-9-]*)(  |$)").expect("pattern");
    let mut names = Vec::new();
    let mut commands = true;
    for line in run.stdout.lines() {
        if !line.starts_with(' ') && !line.is_empty() {
            commands = !matches!(line, "Options:" | "Arguments:");
        }
        if let Some(name) = listed.captures(line).filter(|_| commands) {
            names.push(name[1].to_string());
        }
    }
    for name in names.iter().filter(|name| *name != "help") {
        help_of(world, program, &[command, &[name.as_str()]].concat(), found);
    }
}

#[test]
#[ignore = "one-time comparison with the Baseline program"]
fn exit_codes_options_and_json_stream_equal_the_baseline() {
    let base = baseline();
    let world = World::prepared("codes");
    let [mut old_help, mut new_help] = [BTreeMap::new(), BTreeMap::new()];
    help_of(&world, &base, &[], &mut old_help);
    help_of(&world, &current(), &[], &mut new_help);
    println!("{} commands with help", old_help.len());
    assert!(old_help.len() > 60, "{:?}", old_help.keys());
    assert_eq!(
        old_help.keys().collect::<Vec<_>>(),
        new_help.keys().collect::<Vec<_>>()
    );
    for (command, help) in &old_help {
        // The Baseline's wrapping parted a value from its comma.
        let help = help
            .replace("docs , memory", "docs, memory")
            .replace("impact , repo", "impact, repo");
        assert_eq!(help, new_help[command], "cairn {command} --help");
    }

    for (command, help) in &old_help {
        let offered = help.contains(" --json ");
        let tried = FORMS.iter().any(|(_, _, args)| {
            args.join(" ").starts_with(command.as_str()) && args.contains(&"--json")
        });
        assert!(tried || !offered, "no --json form of {command}");
    }

    let old = outcomes(&world, &base);
    let new = outcomes(&world, &current());
    let changed: Vec<String> = old
        .iter()
        .zip(&new)
        .filter(|(old, new)| old != new)
        .map(|(old, new)| format!("{old:?} is now {new:?}"))
        .collect();
    println!("{} forms compared", old.len());
    let answers = old
        .iter()
        .filter(|(_, (_, json))| json.contains(&true))
        .count();
    assert!(answers > 25, "only {answers} JSON answers");
    let codes: BTreeSet<_> = old.iter().map(|(_, (code, _))| *code).collect();
    assert_eq!(codes, BTreeSet::from([Some(0), Some(1), Some(2)]));
    assert!(changed.is_empty(), "{}", changed.join("\n"));
}

/// Each tool of the MCP server with arguments that make it answer.
fn tool_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("explore", json!({"query": "how is an order saved"})),
        ("find_definition", json!({"name": "save"})),
        ("get_callers", json!({"name": "add"})),
        ("get_callees", json!({"name": "create"})),
        ("impact_analysis", json!({"name": "save"})),
        (
            "path",
            json!({"from_pattern": "add", "to_pattern": "Money"}),
        ),
        ("repo_map", json!({})),
        (
            "file_api",
            json!({"path": "src/orders.service.ts", "repo": "api"}),
        ),
        ("cross_repo_deps", json!({"repo": "api"})),
        (
            "visualize_graph",
            json!({"scope": "symbol", "symbol": "save"}),
        ),
        ("trace_flow", json!({"story": "Create an order"})),
        ("search", json!({"query": "order"})),
        ("wiki_read", json!({"page": "wiki/documents/order-guide"})),
        ("trace_workflow", json!({"ref": "Save flow"})),
        (
            "record_memory",
            json!({"type": "pattern", "title": "Round totals", "body": "Round a total once."}),
        ),
        (
            "knowledge_add",
            json!({"title": "Refunds", "body": "A refund reverses an order.", "doc_type": "spec"}),
        ),
        (
            "knowledge_status",
            json!({"doc_id": "knowledge/spec/refunds", "new_status": "archived"}),
        ),
        (
            "generate_flow",
            json!({"entry": "orders.service.OrderService.create", "as_workflow": true}),
        ),
    ]
}

/// What the server of `program` answers to every tool, the tool list first.
fn mcp_answers(server: &Server) -> Vec<(String, String)> {
    let mut client = mcp::McpClient::connect(server.address).expect("client");
    client.initialize();
    let tools = client.list_tools_raw();
    let calls = tool_calls();
    let offered: BTreeSet<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    let called: BTreeSet<&str> = calls.iter().map(|(name, _)| *name).collect();
    assert_eq!(called, offered, "a tool without a call");
    let mut answers = vec![("tools/list".to_string(), Value::Array(tools).to_string())];
    for (tool, arguments) in calls {
        let reply = client.call_tool(tool, arguments);
        assert_ne!(reply["result"]["isError"], true, "{tool}: {reply}");
        assert!(reply["result"].is_object(), "{tool}: {reply}");
        answers.push((format!("MCP {tool}"), reply["result"].to_string()));
    }
    answers
}

/// What an agent hook sends to the agent, on both streams.
fn hook(world: &World, program: &Path, entrypoint: &str, payload: &Value) -> String {
    let env = [("CAIRN_LLM_BACKEND", "claude")];
    let mut child = world
        .command(program, Dir::Ws, &env, &["hooks", "run", entrypoint])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.to_string().as_bytes())
        .expect("payload");
    let output = child.wait_with_output().expect("the hook");
    assert!(output.status.success(), "{entrypoint}");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Commands whose standard output is meant for another program.
const MACHINE_OUTPUT: &[&[&str]] = &[
    &["viz", "--symbol", "save"],
    &["viz", "--scope", "repo", "--repo", "api", "--format", "dot"],
    &["viz", "--scope", "deps", "--format", "json"],
    &["impact", "--diff", "--format", "markdown"],
    &["impact", "--diff", "--format", "mermaid"],
    &["impact", "--diff", "--format", "json"],
    &["memory", "review"],
    &["memory", "digest"],
    &["knowledge", "suggest"],
    &["config", "--mcp-config"],
    &["config", "--db"],
    &["version"],
];

/// Commands that write the files other programs read.
const FILE_WRITERS: &[(Dir, &[&str])] = &[
    (
        Dir::Ws,
        &[
            "skill",
            "generate",
            "orders.service.OrderService.create",
            "--output",
            "../out/skill",
        ],
    ),
    (
        Dir::Ws,
        &["viz", "--symbol", "save", "--output", "../out/viz.mmd"],
    ),
    (
        Dir::Ws,
        &["viz", "--symbol", "save", "--export", "../out/viz.html"],
    ),
    (
        Dir::Ws,
        &[
            "impact",
            "--diff",
            "--format",
            "markdown",
            "--output",
            "../out/impact.md",
        ],
    ),
    (
        Dir::Ws,
        &[
            "impact",
            "--diff",
            "--format",
            "mermaid",
            "--output",
            "../out/impact.mmd",
        ],
    ),
    (
        Dir::Ws,
        &[
            "impact",
            "--diff",
            "--format",
            "json",
            "--output",
            "../out/impact.json",
        ],
    ),
    (Dir::Ws, &["report", "--out", "../out/report.md"]),
    (Dir::Ws, &["knowledge", "export", "--out", "../out/export"]),
    (Dir::Fresh, &["census", "--yes"]),
    (
        Dir::Ws,
        &[
            "install-agents",
            "--client",
            "all",
            "--scope",
            "workspace",
            "--git-hooks",
            "--yes",
        ],
    ),
    (
        Dir::Ws,
        &[
            "install-agents",
            "--client",
            "all",
            "--scope",
            "global",
            "--yes",
        ],
    ),
];

/// Every text file below the world but the stores, logs and git's own files.
fn files(root: &Path, dir: &Path, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("folder") {
        let path = entry.expect("entry").path();
        let name = path.strip_prefix(root).expect("below the world");
        let name = name.to_string_lossy().into_owned();
        if path.is_dir() {
            let git_internal = path.parent().is_some_and(|p| p.ends_with(".git"));
            if !git_internal || path.ends_with("hooks") {
                files(root, &path, found);
            }
        } else if !name.contains(".git/") || name.contains(".git/hooks/") {
            let skipped = ["home/Library/", "bin/", "program/"]
                .iter()
                .any(|p| name.starts_with(p))
                || [".pid", ".lock", ".probe", ".sample"]
                    .iter()
                    .any(|s| name.ends_with(s));
            if let Some(text) = std::fs::read_to_string(&path).ok().filter(|_| !skipped) {
                found.push((masked(&format!("file {name}")), text));
            }
        }
    }
}

/// Every protected text `program` produces on a fresh copy of the world.
/// Hooks whose command fails relay what it printed.
fn keep_failing_hooks(
    world: &World,
    program: &Path,
    transcript: &Path,
    keep: &mut impl FnMut(String, String),
) {
    let ended = json!({"session_id": "s2", "transcript_path": utf8(transcript)});
    let agent = world.root().join("bin/claude");
    let answering = std::fs::read(&agent).expect("agent");
    write(&agent, "#!/bin/sh\necho 'login required' >&2\nexit 3\n");
    let refused = hook(world, program, "session_end", &ended);
    assert!(refused.contains("cairn exited 1"), "{refused}");
    keep("hook session_end, agent fails".to_string(), refused);
    std::fs::write(&agent, answering).expect("agent");

    let blocked = world.folder(Dir::Ws).join("api/src/blocked.ts");
    std::fs::create_dir_all(&blocked).expect("a folder where a source file belongs");
    let edited = json!({"tool_input": {"file_path": utf8(&blocked)}});
    // The Baseline breaks this line at the width of the terminal, inside the path too.
    let failed = hook(world, program, "post_edit", &edited);
    let (outcome, failure) = failed.split_once('✗').expect("a marked failure");
    let failure = failure.replace('\n', "");
    keep(
        "hook post_edit, a folder".to_string(),
        format!("{outcome}✗{failure}"),
    );
    std::fs::remove_dir(&blocked).expect("remove the folder");

    let db = world.run(program, Dir::Ws, &[], &["config", "--db"]).stdout;
    let db = PathBuf::from(db.trim());
    let kept = std::fs::read(&db).expect("store");
    std::fs::write(&db, "not a store").expect("break the store");
    let service = world.folder(Dir::Ws).join("api/src/orders.service.ts");
    let edited = json!({"tool_input": {"file_path": utf8(&service)}});
    for (entrypoint, payload) in [
        ("session_start", json!({})),
        ("post_edit", edited),
        ("session_end", ended),
    ] {
        let sent = hook(world, program, entrypoint, &payload);
        assert!(sent.contains("error: "), "{entrypoint}: {sent}");
        keep(format!("hook {entrypoint}, broken store"), sent);
    }
    std::fs::write(&db, kept).expect("restore the store");
}

fn protected_text(world: &World, program: &Path, address: SocketAddr) -> BTreeMap<String, String> {
    world.restore();
    let root = world.root().to_path_buf();
    // Both builds run from one path, which agent files, hook scripts and their hashes hold.
    let installed = root.join("program/cairn");
    std::fs::create_dir_all(root.join("program")).expect("folder");
    std::fs::copy(program, &installed).expect("copy the program");
    let program = installed.as_path();
    // A stand-in agent: it keeps what it is asked and answers one memory.
    let claude = root.join("bin/claude");
    let candidate = r#"{"type":"pattern","title":"Hooked","body":"Save an order once."}"#;
    let asked = root.join("out/agent-asked.txt");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\nprintf '%s\\n' '{candidate}'\n",
        asked.display()
    );
    write(&claude, &script);
    std::fs::set_permissions(claude, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    write(
        &world.folder(Dir::Fresh).join("test/fixtures/a.py"),
        "x = 1\n",
    );
    write(
        &world.folder(Dir::Ws).join("raw/notes.md"),
        "# Raw notes\n\nKept as written.\n",
    );
    let server = Server::start(world, program, address);
    let mut texts = BTreeMap::new();
    let mut keep = |label: String, text: String| {
        let unique = texts.insert(label.clone(), masked(&text)).is_none();
        assert!(unique, "two texts named {label}");
    };
    let stdout =
        |dir: Dir, env: &[(&str, &str)], args: &[&str]| world.run(program, dir, env, args).stdout;

    for (dir, env, args) in FORMS.iter().filter(|(_, _, args)| args.contains(&"--json")) {
        keep(
            format!("{args:?} in {}", *dir as u8),
            stdout(*dir, env, args),
        );
    }
    for args in MACHINE_OUTPUT {
        let text = stdout(Dir::Ws, &[], args);
        assert!(!text.is_empty(), "{args:?}");
        keep(format!("{args:?}"), text);
    }
    let story = stdout(Dir::Ws, &[], &["story", "Create an order"]);
    let diagram = &story[story.find("Diagram:").expect("a diagram")..];
    keep("story diagram".to_string(), diagram.to_string());

    let import = ["knowledge", "import", "raw", "--no-redact"];
    stdout(Dir::Ws, &[], &import);
    let page = stdout(Dir::Ws, &[], &["knowledge", "show", "wiki/documents/notes"]);
    let notice = page
        .lines()
        .find(|line| line.starts_with("Imported as written"));
    keep(
        "as-written line".to_string(),
        notice
            .unwrap_or_else(|| panic!("no notice in {page}"))
            .to_string(),
    );

    let transcript = root.join("out/transcript.jsonl");
    let turn =
        json!({"type": "user", "message": {"role": "user", "content": "Save an order once."}});
    write(&transcript, &format!("{turn}\n"));
    let service = world.folder(Dir::Ws).join("api/src/orders.service.ts");
    for (entrypoint, payload) in [
        ("session_start", json!({})),
        (
            "pre_search",
            json!({"tool_name": "Grep", "tool_input": {"pattern": "save"}}),
        ),
        (
            "post_edit",
            json!({"tool_input": {"file_path": utf8(&service)}}),
        ),
        (
            "session_end",
            json!({"session_id": "s1", "transcript_path": utf8(&transcript)}),
        ),
    ] {
        keep(
            format!("hook {entrypoint}"),
            hook(world, program, entrypoint, &payload),
        );
    }
    keep_failing_hooks(world, program, &transcript, &mut keep);
    // A failure is kept from its second occurrence on, each recorded by a process of its own.
    let failure =
        json!({"tool_name": "Bash", "tool_input": {"command": "make"}, "error": "exit 2"});
    for occurrence in 1..=2 {
        let sent = hook(world, program, "post_tool_failure", &failure);
        keep(format!("hook post_tool_failure {occurrence}"), sent);
        std::thread::sleep(Duration::from_secs(2));
    }
    let recorded = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        stdout(Dir::Ws, &[], &["memory", "list"]).contains("Tool failure: Bash")
    });
    assert!(recorded, "the tool failure was not recorded");

    for (label, text) in mcp_answers(&server) {
        keep(label, text);
    }
    for (dir, args) in FILE_WRITERS {
        let run = world.run(program, *dir, &[], args);
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.report());
    }
    drop(server);
    let mut found = Vec::new();
    files(&root, &root, &mut found);
    for (name, text) in found {
        keep(name, text);
    }
    texts
}

#[test]
#[ignore = "one-time comparison with the Baseline program"]
fn protected_text_equals_the_baseline() {
    let base = baseline();
    let world = World::prepared("protected");
    // Agent files name the port and record their own hashes, so both servers take the same one.
    let address = free_address();
    let old = protected_text(&world, &base, address);
    let new = protected_text(&world, &current(), address);
    let written = |end: &str| {
        old.keys()
            .any(|label| label.starts_with("file ") && label.ends_with(end))
    };
    for end in [
        "out/skill/SKILL.md",
        "out/viz.mmd",
        "out/viz.html",
        "out/impact.md",
        "out/impact.json",
        "out/report.md",
        "out/agent-asked.txt",
        "fresh/cairn.json",
        "ws/.mcp.json",
        "home/.claude/settings.json",
        "api/.git/hooks/post-commit",
    ] {
        assert!(written(end), "{end} was not written: {:#?}", old.keys());
    }
    assert!(old.keys().any(|label| label.contains("out/export")));
    println!("{} protected texts", old.len());
    assert_eq!(
        old.keys().collect::<Vec<_>>(),
        new.keys().collect::<Vec<_>>()
    );
    let changed: Vec<String> = old
        .iter()
        .filter(|(label, text)| *text != &new[*label])
        .map(|(label, text)| format!("=== {label}\n--- old\n{text}\n--- new\n{}", new[label]))
        .collect();
    assert!(
        changed.is_empty(),
        "{} differ\n{}",
        changed.len(),
        changed.join("\n")
    );
}

const SPEED_RUNS: usize = 10;
const SPEED_FILES: usize = 1200;

/// A world of one repository large enough that a run is longer than its own spread.
fn large(tag: &str, program: &Path) -> World {
    let world = World::bare(tag);
    let repo = world.fx.ws.join("api");
    std::fs::create_dir_all(&repo).expect("repo folder");
    for n in 0..SPEED_FILES {
        let previous = n.saturating_sub(1);
        let methods: String = (0..12)
            .map(|m| {
                format!(
                    "  step{m}(order: number): number {{ return handle{previous}(order + {m}); }}\n"
                )
            })
            .collect();
        write(
            &repo.join(format!("src/part{}/service{n}.ts", n % 20)),
            &format!(
                "import {{ handle{previous} }} from '../part{}/service{previous}';\n\
                 export function handle{n}(order: number): number {{ return handle{previous}(order); }}\n\
                 export class Service{n} {{\n{methods}}}\n",
                previous % 20
            ),
        );
    }
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    let built = world.run(program, Dir::Ws, &[], &["index"]);
    assert_eq!(built.code, Some(0), "{}", built.report());
    world
}

/// The middle of the times and the gap between the fastest and the slowest.
fn median_and_spread(times: &[Duration]) -> (Duration, Duration) {
    let mut sorted = times.to_vec();
    sorted.sort();
    let middle = sorted.len() / 2;
    let median = (sorted[middle - 1] + sorted[middle]) / 2;
    (median, sorted[sorted.len() - 1] - sorted[0])
}

/// The number that stands before `noun` in `text`.
fn counted(text: &str, noun: &str) -> Option<String> {
    let number = Regex::new(&format!(r"([0-9][0-9,]*) {noun}")).expect("pattern");
    number.captures(text).map(|found| found[1].to_string())
}

#[test]
#[ignore = "one-time comparison with the Baseline program"]
fn no_command_is_slower_than_the_baseline() {
    let base = baseline();
    if cfg!(debug_assertions) {
        panic!("measure release builds: cargo test --release");
    }
    let builds = [
        ("baseline", base.clone(), large("speed-a", &base)),
        ("new", current(), large("speed-b", &current())),
    ];
    let symbols = builds.each_ref().map(|(name, program, world)| {
        let status = world.run(program, Dir::Ws, &[], &["status"]);
        counted(&status.stdout, "symbols").unwrap_or_else(|| panic!("{name}: {}", status.report()))
    });
    assert_eq!(
        symbols[0], symbols[1],
        "the two builds indexed different work"
    );

    let commands: [(&str, &[&str]); 4] = [
        ("index", &["index"]),
        ("sync", &["sync"]),
        ("status", &["status"]),
        ("search", &["search", "handle1"]),
    ];
    let mut slower = Vec::new();
    // Every run of either build reports the same graph.
    let mut status_symbols = None;
    for (command, args) in commands {
        let mut times: [Vec<Duration>; 2] = Default::default();
        let mut errors = [0; 2];
        // Run 0 warms the file cache and is not counted.
        for run in 0..=SPEED_RUNS {
            let order = if run % 2 == 0 { [0, 1] } else { [1, 0] };
            for build in order {
                let (_, program, world) = &builds[build];
                // One file that no earlier run has changed.
                if command == "sync" {
                    let changed = format!("api/src/part{run}/service{run}.ts");
                    let text = format!(
                        "export function handle{run}(order: number): number {{ return order; }}\n"
                    );
                    write(&world.fx.ws.join(changed), &text);
                }
                let started = Instant::now();
                let done = world.run(program, Dir::Ws, &[], args);
                let taken = started.elapsed();
                let worked = match command {
                    "index" => {
                        let plain = done.stdout.replace(',', "");
                        words(&plain).contains_key(&SPEED_FILES.to_string())
                    }
                    "sync" => done.stdout.contains("1 reindexed"),
                    "status" => {
                        let shown = counted(&done.stdout, "symbols");
                        shown.is_some()
                            && *status_symbols.get_or_insert_with(|| shown.clone()) == shown
                    }
                    _ => done.stdout.contains("handle1"),
                };
                if run > 0 {
                    times[build].push(taken);
                    errors[build] += usize::from(done.code != Some(0) || !worked);
                }
            }
        }
        let measured = times.each_ref().map(|times| median_and_spread(times));
        let margin = (measured[0].0 / 10).max(Duration::from_millis(20));
        for (build, (name, _, _)) in builds.iter().enumerate() {
            let (median, spread) = measured[build];
            println!(
                "{command:<7} {name:<9} median {median:>10.1?}  spread {spread:>9.1?}  margin {margin:>9.1?}  errors {}  work {SPEED_FILES} files, {} symbols",
                errors[build], symbols[build]
            );
            assert_eq!(errors[build], 0, "{command} by {name}");
            assert!(
                spread <= margin,
                "{command} by {name}: unusable, spread {spread:?} over {margin:?}"
            );
        }
        if measured[1].0 > measured[0].0 + margin {
            slower.push(format!(
                "{command}: {:?} -> {:?}",
                measured[0].0, measured[1].0
            ));
        }
    }
    assert!(slower.is_empty(), "{}", slower.join("\n"));
}
