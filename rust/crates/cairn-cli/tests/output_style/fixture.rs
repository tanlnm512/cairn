//! A temporary HOME, an indexed workspace of two repositories with its knowledge, and an empty folder.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::common::{DocFixture, Run, binary_command};

/// Settings of the caller that would change the layout or the colour.
const LOOK_SETTINGS: [&str; 4] = ["COLUMNS", "NO_COLOR", "CLICOLOR", "CLICOLOR_FORCE"];

/// `api` depends on `money`, serves `POST /orders` and saves through an interface.
const SOURCES: [(&str, &str); 4] = [
    (
        "cairn.json",
        r#"{"repo_namespaces":{"@shop/money":"money"}}"#,
    ),
    (
        "api/src/orders.service.ts",
        "import { Money } from '@shop/money';
export interface OrderRepo { save(order: Money): void; }

export class SqlOrderRepo implements OrderRepo {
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
];

const GUIDE: &str = "# Order guide\n\nAn order is saved once, through the order repository.\n";

/// The program under test: `CAIRN_OUTPUT_BIN`, else the one of this build.
pub fn program() -> PathBuf {
    match std::env::var_os("CAIRN_OUTPUT_BIN") {
        Some(named) => std::path::absolute(named).expect("CAIRN_OUTPUT_BIN"),
        None => PathBuf::from(env!("CARGO_BIN_EXE_cairn")),
    }
}

pub struct Workspace {
    pub home: PathBuf,
    pub ws: PathBuf,
    /// A folder without any source file.
    pub empty: PathBuf,
    /// The knowledge folder of the workspace's store.
    pub knowledge: PathBuf,
    root: DocFixture,
}

impl Workspace {
    /// The folders alone: no source file and no store.
    pub fn bare(tag: &str) -> Workspace {
        let root = DocFixture::new(tag);
        let workspace = Workspace {
            home: root.home.join("home"),
            ws: root.ws.clone(),
            empty: root.home.join("empty"),
            knowledge: PathBuf::new(),
            root,
        };
        for folder in [&workspace.home, &workspace.empty, &workspace.ws] {
            std::fs::create_dir_all(folder).expect("folder");
        }
        workspace
    }

    pub fn new(tag: &str) -> Workspace {
        let mut workspace = Workspace::bare(tag);
        for repo in ["api", "money"] {
            std::fs::create_dir_all(workspace.ws.join(repo).join(".git")).expect("repo marker");
        }
        for (path, source) in SOURCES {
            workspace.write(path, source);
        }
        workspace.write("docs/order-guide.md", GUIDE);
        workspace.fill();
        workspace.knowledge = workspace.knowledge_folder();
        workspace
    }

    fn fill(&self) {
        let ws = self.ws.to_str().expect("utf8 workspace");
        self.cairn(&["index", "--workspace", ws]);
        self.cairn(&[
            "knowledge",
            "add",
            "--type",
            "business-rule",
            "--title",
            "Orders are saved once",
            "--body",
            "An order save happens one time per request. See SqlOrderRepo.save.",
            "--affects",
            "api",
            "--tags",
            "orders",
        ]);
        self.cairn(&[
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
        self.cairn(&["knowledge", "import", "docs"]);
        self.cairn(&[
            "memory",
            "record",
            "pattern",
            "Guard empty orders",
            "--body",
            "Reject an order without a total before save.",
            "--resource",
            "api/src/orders.service.ts",
        ]);
        self.cairn(&[
            "memory",
            "record",
            "decision",
            "Money is stored in cents",
            "--body",
            "Never use floating point for an order total.",
        ]);
        self.cairn(&[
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
    }

    pub fn knowledge_folder(&self) -> PathBuf {
        let config = self.cairn(&["config", "--json"]);
        let config: serde_json::Value = serde_json::from_str(&config).expect("config JSON");
        PathBuf::from(config["knowledge"].as_str().expect("knowledge folder"))
    }

    /// Record `count` files the parser could not read in the index.
    pub fn add_parse_errors(&self, count: usize) {
        let db = self.cairn(&["config", "--db"]);
        let index = rusqlite::Connection::open(db.trim()).expect("index");
        for n in 0..count {
            index
                .execute(
                    "INSERT INTO parse_errors (id, file_path, repo_id, error_message, timestamp) \
                     VALUES (?1, ?2, 'api', 'unreadable', 1.0)",
                    [format!("e{n}"), format!("broken{n}.ts")],
                )
                .expect("parse error");
        }
    }

    /// Write a file below the workspace, its folders created.
    pub fn write(&self, path: &str, text: &str) {
        let path = self.ws.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, text).expect("write");
    }

    /// The program in `dir` with this HOME, with no width or colour setting but those of `env`.
    pub fn command(&self, dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Command {
        let none: &[(&str, &str)] = &[];
        let mut command = binary_command(&program(), &self.home, Some(dir), none, args);
        command.env("USERPROFILE", &self.home);
        for setting in LOOK_SETTINGS {
            command.env_remove(setting);
        }
        command.envs(env.iter().copied()).stdin(Stdio::null());
        command
    }

    pub fn run_in(&self, dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Run {
        let output = self.command(dir, env, args).output().expect("spawn cairn");
        Run {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Run from the workspace.
    pub fn run_with(&self, env: &[(&str, &str)], args: &[&str]) -> Run {
        self.run_in(&self.ws, env, args)
    }

    pub fn run(&self, args: &[&str]) -> Run {
        self.run_with(&[], args)
    }

    /// The standard output of a run that must succeed.
    pub fn cairn(&self, args: &[&str]) -> String {
        let run = self.run(args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    }
}

/// A server of this HOME on a port of its own, so that no check asks the default port.
#[cfg(unix)]
pub struct Daemon(std::process::Child);

#[cfg(unix)]
impl Daemon {
    pub fn start(workspace: &Workspace) -> Daemon {
        use std::net::{TcpListener, TcpStream};
        use std::process::Stdio;

        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("free port")
            .port();
        let text = port.to_string();
        let child = workspace
            .command(&workspace.ws, &[], &["serve", "run", "--port", &text])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn server");
        let daemon = Daemon(child);
        let answers = (0..600).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            TcpStream::connect(("127.0.0.1", port)).is_ok()
        });
        assert!(answers, "no server on port {port}");
        let pid = daemon.0.id().to_string();
        std::fs::write(workspace.home.join("mcp-daemon.pid"), pid).expect("pidfile");
        let config = workspace.cairn(&["config", "--mcp-config"]);
        assert!(config.contains(&format!(":{text}/mcp")), "{config}");
        daemon
    }
}

#[cfg(unix)]
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
