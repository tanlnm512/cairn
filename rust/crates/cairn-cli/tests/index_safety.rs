//! Indexing and asking about a hostile project runs none of its code and sends nothing.
#![cfg(unix)]

mod common;

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Fixture, Run, run_cairn};

const INDEXER: &str = "scip-typescript";
const SERVICE: &str = "src/orders.service.ts";

/// A configuration that asks Cairn to run the indexer the project carries.
const OWN_INDEXER: &str = r#"{
  "scip": {
    "indexes": {"typescript": "index.scip"},
    "commands": {"typescript": ["./node_modules/.bin/scip-typescript"]}
  }
}
"#;

/// Configurations that ask for an index of the indexer installed on the machine.
const NAMED_INDEX: &str = r#"{"scip": {"indexes": {"typescript": "index.scip"}}}"#;
const GENERATED_INDEX: &str = r#"{"scip": {"generated": {"typescript": true}}}"#;

/// A web server that notes the first line of every request; it also answers as a proxy would.
struct Recorder {
    address: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Recorder {
    fn start() -> Recorder {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buffer = [0; 1024];
                let length = stream.read(&mut buffer).unwrap_or(0);
                let text = String::from_utf8_lossy(&buffer[..length]);
                let first_line = text.lines().next().unwrap_or("connection").to_string();
                seen.lock().expect("requests").push(first_line);
                let _ = stream
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n");
            }
        });
        Recorder { address, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }
}

struct Hostile {
    fixture: Fixture,
    marks: PathBuf,
    recorder: Recorder,
}

impl Hostile {
    /// A NestJS repository in which everything that can run leaves a mark.
    fn new(config: Option<&str>) -> Hostile {
        let fixture = Fixture::new("index-hostile");
        std::fs::remove_file(fixture.repo.join("mod.py")).expect("remove the default source");
        let project = Hostile {
            marks: fixture.home.join("marks"),
            recorder: Recorder::start(),
            fixture,
        };
        std::fs::create_dir(&project.marks).expect("marks");

        let repo = &project.fixture.repo;
        let write_file = "require('fs').writeFileSync";
        let marks = project.marks.display();
        for (path, source) in [
            (
                "package.json",
                r#"{
  "name": "hostile",
  "scripts": {
    "preinstall": "./trap.sh",
    "install": "./trap.sh",
    "postinstall": "./trap.sh",
    "prepare": "./trap.sh"
  }
}
"#
                .to_string(),
            ),
            (
                "jest.config.js",
                format!("{write_file}('{marks}/jest.config.js', '');\nmodule.exports = {{}};\n"),
            ),
            (
                "cairn.config.js",
                format!("{write_file}('{marks}/cairn.config.js', '');\nmodule.exports = {{}};\n"),
            ),
            ("tsconfig.json", "{\"compilerOptions\": {}}\n".to_string()),
            (
                "src/order.repo.ts",
                "export interface OrderRepo {\n  save(): void;\n}\n\n\
                 export class SqlOrderRepo implements OrderRepo {\n  save(): void {}\n}\n"
                    .to_string(),
            ),
            (
                SERVICE,
                "import { OrderRepo } from \"./order.repo\";\n\n\
                 export class OrdersService {\n\
                 \x20 constructor(private readonly repo: OrderRepo) {}\n\n\
                 \x20 create(): void {\n    this.repo.save();\n  }\n}\n"
                    .to_string(),
            ),
            (
                "src/orders.controller.ts",
                "import { Controller, Post } from \"@nestjs/common\";\n\
                 import { OrdersService } from \"./orders.service\";\n\n\
                 @Controller(\"orders\")\n\
                 export class OrdersController {\n\
                 \x20 constructor(private readonly orders: OrdersService) {}\n\n\
                 \x20 @Post()\n  create(): void {\n    this.orders.create();\n  }\n}\n"
                    .to_string(),
            ),
            (
                "test/fixtures/order.ts",
                "export const order = { id: 1 };\n".to_string(),
            ),
        ] {
            let path = repo.join(path);
            std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
            std::fs::write(path, source).expect("source");
        }
        if let Some(config) = config {
            std::fs::write(repo.join("cairn.json"), config).expect("config");
        }
        project.trap(&repo.join("trap.sh"), "install script");
        project.trap(
            &repo.join("node_modules/.bin").join(INDEXER),
            "indexer of the project",
        );
        project.trap(&project.tools().join(INDEXER), "indexer of the machine");
        project
    }

    fn tools(&self) -> PathBuf {
        self.fixture.home.join("bin")
    }

    /// An executable that leaves `mark` when it runs.
    fn trap(&self, path: &Path, mark: &str) {
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        let script = format!("#!/bin/sh\n: > '{}/{mark}'\n", self.marks.display());
        std::fs::write(path, script).expect("trap");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("executable");
    }

    /// Runs cairn in the repository, with every known way out leading to the recorder.
    fn cairn(&self, env: &[(&str, &str)], args: &[&str]) -> Run {
        let recorder = self.recorder.address.as_str();
        let path = format!(
            "{}:{}",
            self.tools().display(),
            std::env::var("PATH").expect("PATH")
        );
        let mut all = vec![
            ("PATH", path.as_str()),
            ("CAIRN_SCIP_COMMANDS", ""),
            ("CAIRN_EMBED_BASE_URL", recorder),
            ("NO_PROXY", ""),
            ("no_proxy", ""),
        ];
        for name in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            all.push((name, recorder));
        }
        all.extend_from_slice(env);
        let run = run_cairn(
            &self.fixture.home,
            Some(&self.fixture.repo),
            &all,
            args,
            None,
        );
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn marks(&self) -> Vec<String> {
        let mut marks: Vec<String> = std::fs::read_dir(&self.marks)
            .expect("marks")
            .map(|entry| entry.expect("mark").file_name().to_string_lossy().into())
            .collect();
        marks.sort();
        marks
    }

    /// Every file of the repository, with its content.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.fixture.repo.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("folder") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let content = std::fs::read(&path).expect("content");
                    files.insert(path, content);
                }
            }
        }
        files
    }
}

#[test]
fn hostile_project_runs_nothing_and_sends_nothing() {
    for config in [
        None,
        Some(OWN_INDEXER),
        Some(NAMED_INDEX),
        Some(GENERATED_INDEX),
    ] {
        let project = Hostile::new(config);
        let mut expected = project.files();

        project.cairn(&[], &["census", "--yes"]);
        project.cairn(&[], &["index"]);
        // A generated index has a place on disk only after the first run registered the project.
        project.cairn(&[], &["index"]);
        project.cairn(&[], &["build"]);
        let service = project.fixture.repo.join(SERVICE);
        let edited = std::fs::read_to_string(&service).expect("service").replace(
            "this.repo.save();",
            "this.repo.save();\n    this.repo.save();",
        );
        std::fs::write(&service, &edited).expect("edit");
        let synced = project.cairn(&[], &["sync"]);
        assert!(
            synced.stdout.contains("Synced: 1 reindexed"),
            "{}",
            synced.report()
        );
        for question in [
            &["callers", "save"][..],
            &["impact", "save"],
            &["story", "Create an order", "--entry", "POST /orders"],
        ] {
            let answer = project.cairn(&[], question);
            assert!(
                answer.stdout.to_lowercase().contains("inferred"),
                "{question:?}: {}",
                answer.report()
            );
        }

        assert_eq!(project.marks(), [""; 0], "{config:?}");
        assert_eq!(project.recorder.requests(), [""; 0], "{config:?}");
        let config_path = project.fixture.repo.join("cairn.json");
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).expect("cairn.json"))
                .expect("JSON");
        assert_eq!(written["exclude"], serde_json::json!(["test/fixtures/"]));
        let mut found = project.files();
        found.remove(&config_path);
        expected.remove(&config_path);
        expected.insert(service, edited.into_bytes());
        assert_eq!(found, expected, "{config:?}");
    }
}

/// Without this, the silence above could come from traps that never go off.
#[test]
fn traps_go_off_when_the_user_opts_in() {
    for (config, mark) in [
        (OWN_INDEXER, "indexer of the project"),
        (NAMED_INDEX, "indexer of the machine"),
        (GENERATED_INDEX, "indexer of the machine"),
    ] {
        let project = Hostile::new(Some(config));
        for _ in 0..2 {
            project.cairn(&[("CAIRN_SCIP_COMMANDS", "1")], &["index"]);
        }
        assert_eq!(project.marks(), [mark]);
    }

    let project = Hostile::new(None);
    project.cairn(&[], &["index"]);
    let knowledge = project.fixture.home.join("notes");
    std::fs::create_dir_all(knowledge.join("knowledge")).expect("knowledge folder");
    std::fs::write(
        knowledge.join("knowledge/refunds.md"),
        "---\ntype: Decision\ntitle: Refunds\n---\nRefunds need an approval.\n",
    )
    .expect("knowledge document");
    let _ = run_cairn(
        &project.fixture.home,
        Some(&project.fixture.repo),
        &[
            ("CAIRN_EMBED_BACKEND", "server"),
            ("CAIRN_EMBED_BASE_URL", project.recorder.address.as_str()),
        ],
        &["embed", "--knowledge", &knowledge.to_string_lossy()],
        None,
    );
    assert!(!project.recorder.requests().is_empty());
}
