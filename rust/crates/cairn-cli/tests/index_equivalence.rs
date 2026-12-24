//! `sync`, `update`, the refresh before a query and `build` leave the graph a fresh `index` gives.

mod common;
// The comparison is the one `cargo xtask kg-normalize` and `kg-diff` run.
#[path = "../../xtask/src/kg_diff.rs"]
mod kg_diff;
#[path = "../../xtask/src/kg_normalize.rs"]
mod kg_normalize;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, SystemTime};

use cairn_build::scip::proto;
use cairn_store::vec0;
use common::{Fixture, Run, run_cairn};
use prost::Message as _;
use rusqlite::Connection;

const GRAPH_TABLES: &str = "files,symbols,imports,edges,type_facts,routes,inferred_links";
const LINK_TABLES: &str = "edges,type_facts,routes,inferred_links";

/// One edit of a source file; paths are relative to the folder that holds the repositories.
#[derive(Clone, Copy)]
enum Change {
    Edit(&'static str, &'static str, &'static str),
    Add(&'static str, &'static str),
    Rename(&'static str, &'static str),
    Remove(&'static str),
}
use Change::{Add, Edit, Remove, Rename};

struct Project {
    fixture: Fixture,
    workspace: PathBuf,
    db: PathBuf,
    ticks: Cell<u64>,
}

impl Project {
    /// A workspace with the repository `repo`, which holds no source file yet.
    fn new(tag: &str) -> Self {
        let fixture = Fixture::new(tag);
        std::fs::remove_file(fixture.repo.join("mod.py")).expect("remove the default source");
        Self {
            workspace: fixture.ws.clone(),
            db: PathBuf::from(&fixture.db),
            fixture,
            ticks: Cell::new(0),
        }
    }

    fn with_files(tag: &str, files: &[(&str, &str)]) -> Self {
        let project = Self::new(tag);
        for (path, source) in files {
            project.write(path, source);
        }
        project
    }

    fn shop(tag: &str) -> Self {
        let project = Self::new(tag);
        copy_dir(&fixtures().join("nestjs-shop"), &project.fixture.repo);
        project
    }

    /// The shop as the committed git repository of its own workspace, indexed in the default store.
    fn shop_with_home_store(tag: &str) -> Self {
        let mut project = Self::shop(tag);
        let repo = project.fixture.repo.clone();
        std::fs::remove_dir(repo.join(".git")).expect("remove the marker");
        for args in [
            &["init", "-q", "."][..],
            &["add", "."],
            &["commit", "-q", "-m", "shop"],
        ] {
            git(&repo, args);
        }
        project.cairn(&["index"]);
        project.db = std::fs::read_dir(&project.fixture.home)
            .expect("home")
            .map(|entry| entry.expect("entry").path().join(".kg"))
            .find(|store| store.is_file())
            .expect("a store");
        project.workspace = repo;
        project
    }

    /// Write a file with a new modification time, so that an edit of equal size is seen too.
    fn write(&self, path: &str, source: &str) {
        let path = self.fixture.ws.join(path);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        std::fs::write(&path, source).expect("source");
        self.ticks.set(self.ticks.get() + 1);
        std::fs::File::options()
            .write(true)
            .open(path)
            .expect("open source")
            .set_modified(SystemTime::now() + Duration::from_secs(2 * self.ticks.get()))
            .expect("modification time");
    }

    fn apply(&self, change: Change) {
        match change {
            Edit(path, from, to) => {
                let source = std::fs::read_to_string(self.fixture.ws.join(path)).expect("source");
                assert!(source.contains(from), "{path} has no {from:?}");
                self.write(path, &source.replacen(from, to, 1));
            }
            Add(path, source) => self.write(path, source),
            Rename(from, to) => {
                std::fs::rename(self.fixture.ws.join(from), self.fixture.ws.join(to))
                    .expect("rename")
            }
            Remove(path) => std::fs::remove_file(self.fixture.ws.join(path)).expect("remove"),
        }
    }

    /// Every source file with its text.
    fn sources(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.fixture.ws.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("folder") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else if path
                    .extension()
                    .is_some_and(|ext| ["ts", "js", "py"].iter().any(|source| ext == *source))
                {
                    let name = path.strip_prefix(&self.fixture.ws).expect("inside");
                    found.insert(
                        name.to_str().expect("utf8").to_string(),
                        std::fs::read_to_string(&path).expect("source"),
                    );
                }
            }
        }
        found
    }

    fn restore(&self, original: &BTreeMap<String, String>) {
        let current = self.sources();
        for path in current.keys().filter(|path| !original.contains_key(*path)) {
            std::fs::remove_file(self.fixture.ws.join(path)).expect("remove");
        }
        for (path, source) in original {
            if current.get(path) != Some(source) {
                self.write(path, source);
            }
        }
    }

    /// Move the folder that holds the repositories and the store.
    fn move_folder(&mut self) {
        let moved = self.fixture.home.join("moved/elsewhere");
        std::fs::create_dir_all(moved.parent().expect("folder")).expect("folder");
        std::fs::rename(&self.fixture.ws, &moved).expect("move");
        self.fixture.repo = moved.join("repo");
        self.db = moved.join("store.kg");
        self.workspace = moved.clone();
        self.fixture.ws = moved;
    }

    fn cairn(&self, args: &[&str]) -> Run {
        let env: [(&str, &str); 0] = [];
        let run = run_cairn(
            &self.fixture.home,
            Some(&self.fixture.repo),
            &env,
            args,
            None,
        );
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    /// Run a command that takes a workspace and a store.
    fn run_on(&self, command: &str, db: &Path) -> Run {
        self.cairn(&[
            command,
            "--workspace",
            self.workspace.to_str().expect("utf8"),
            "--db",
            db.to_str().expect("utf8"),
        ])
    }

    /// Sync after each change and after taking it back, and compare each time.
    fn assert_each_sync_equals_fresh_index(&self, changes: &[(&str, Change)]) {
        self.run_on("index", &self.db);
        let original = self.sources();
        for (label, change) in changes {
            self.apply(*change);
            self.assert_sync_equals_fresh_index(label);
            self.restore(&original);
            self.assert_sync_equals_fresh_index(&format!("{label}, taken back"));
        }
    }

    fn assert_sync_equals_fresh_index(&self, label: &str) {
        let before = self.graph(&self.db);
        let synced = self.run_on("sync", &self.db);
        assert!(
            synced.stdout.contains("Synced: "),
            "{label}: {}",
            synced.report()
        );
        self.assert_equals_fresh_index(label);
        assert_ne!(
            std::fs::read_to_string(before).expect("graph before"),
            std::fs::read_to_string(self.graph(&self.db)).expect("graph after"),
            "{label} changes no link"
        );
    }

    fn assert_equals_fresh_index(&self, label: &str) {
        self.assert_tables_equal_fresh_index(GRAPH_TABLES, label);
    }

    fn assert_tables_equal_fresh_index(&self, tables: &str, label: &str) {
        let fresh = self.fixture.home.join("fresh.kg");
        self.run_on("index", &fresh);
        assert_same_tables(tables, &self.graph(&self.db), &self.graph(&fresh), label);
    }

    /// The normalized dump of a store.
    fn graph(&self, db: &Path) -> PathBuf {
        let number = self.ticks.replace(self.ticks.get() + 1);
        let dump = self.fixture.home.join(format!("{number}.dump"));
        let graph = self.fixture.home.join(format!("{number}.graph"));
        let [db, dump, normalized] =
            [db, &dump, &graph].map(|path| path.to_str().expect("utf8").to_string());
        self.cairn(&["canonical-dump", &db, "-o", &dump]);
        assert!(kg_normalize::run(&[dump, normalized]) == ExitCode::SUCCESS);
        graph
    }
}

fn assert_same_graph(found: &Path, fresh: &Path, label: &str) {
    assert_same_tables(GRAPH_TABLES, found, fresh, label);
}

fn assert_same_tables(tables: &str, found: &Path, fresh: &Path, label: &str) {
    let [found, fresh] = [found, fresh].map(|path| path.to_str().expect("utf8").to_string());
    let options = ["--tables", tables, "--max-samples", "20"].map(str::to_string);
    let args = [vec![found, fresh], options.to_vec()].concat();
    assert!(
        kg_diff::run(&args) == ExitCode::SUCCESS,
        "{label}: the graph (A) differs from a fresh index (B), see the report above"
    );
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("read folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

fn count(db: &Path, sql: &str) -> i64 {
    Connection::open(db)
        .expect("open store")
        .query_row(sql, [], |row| row.get(0))
        .expect("count")
}

const ORDER_REPO: &str = "repo/src/orders/order.repo.ts";
const SQL_REPO: &str = "repo/src/orders/sql-order.repo.ts";
const FILE_REPO: &str = "repo/src/orders/file-order.repo.ts";
const ORDERS_SERVICE: &str = "repo/src/orders/orders.service.ts";
const ORDERS_CONTROLLER: &str = "repo/src/orders/orders.controller.ts";
const CLOCK_IN_FRONT: Change = Add(
    "repo/src/shared.ts",
    "export class Clock {\n  now(): number {\n    return 0;\n  }\n}\n",
);

#[test]
fn sync_after_each_edit_equals_fresh_index() {
    let mut project = Project::shop("equal-sync");
    project.assert_each_sync_equals_fresh_index(&[
        (
            "only the interface",
            Edit(
                ORDER_REPO,
                "export interface OrderRepo {",
                "export interface Audited {}\n\nexport interface OrderRepo extends Audited {",
            ),
        ),
        (
            "only the implementation",
            Edit(SQL_REPO, "async save(", "async store("),
        ),
        (
            "only the controller",
            Edit(
                ORDERS_CONTROLLER,
                "this.orders.create(order)",
                "this.orders.findOne(order.id)",
            ),
        ),
        (
            "file renamed",
            Rename(ORDER_REPO, "repo/src/orders/order.store.ts"),
        ),
        (
            "file added",
            Add(
                "repo/src/orders/cached-order.repo.ts",
                "import { SqlOrderRepo } from \"./sql-order.repo\";\n\
                 export class CachedOrderRepo extends SqlOrderRepo {\n\
                 \x20 async save(): Promise<void> {}\n\
                 }\n",
            ),
        ),
        ("implementation deleted", Remove(FILE_REPO)),
        ("service deleted", Remove(ORDERS_SERVICE)),
        ("folder index deleted", Remove("repo/src/shared/index.ts")),
        ("file added in front of a folder index", CLOCK_IN_FRONT),
        (
            "implements clause",
            Edit(
                FILE_REPO,
                "FileOrderRepo implements OrderRepo",
                "FileOrderRepo",
            ),
        ),
        (
            "extends clause",
            Edit(
                "repo/src/pricing/percent-discount.ts",
                "PercentDiscount extends PriceRule",
                "PercentDiscount",
            ),
        ),
        (
            "declared type",
            Edit(ORDERS_CONTROLLER, "orders: OrdersService", "orders"),
        ),
        (
            "import",
            Edit(
                ORDERS_SERVICE,
                "import { ORDER_REPO, OrderRepo } from \"./order.repo\";\n",
                "",
            ),
        ),
        (
            "route decorator",
            Edit(ORDERS_CONTROLLER, "@Get(\":id\")\n", ""),
        ),
    ]);
    assert_eq!(count(&project.db, "SELECT COUNT(*) FROM routes"), 7);

    let inferred_links = "SELECT COUNT(*) FROM inferred_links";
    let before_the_move = count(&project.db, inferred_links);
    project.move_folder();
    project.apply(Edit(
        ORDERS_CONTROLLER,
        "this.orders.create(order)",
        "this.orders.findOne(order.id)",
    ));
    project.run_on("sync", &project.db);
    project.assert_tables_equal_fresh_index(LINK_TABLES, "folder moved");
    assert_eq!(count(&project.db, inferred_links), before_the_move);

    project.apply(CLOCK_IN_FRONT);
    project.run_on("sync", &project.db);
    project.assert_tables_equal_fresh_index(LINK_TABLES, "file added after the move");

    project.workspace = project.fixture.repo.clone();
    project.apply(Edit(SQL_REPO, "async save(", "async store("));
    project.run_on("sync", &project.db);
    project.assert_tables_equal_fresh_index(LINK_TABLES, "synced from the repository");
}

#[test]
fn sync_from_one_of_two_repositories_equals_fresh_index_of_both() {
    let mut project = Project::shop("equal-two");
    let both = project.workspace.clone();
    // Sorts before `repo` and holds the same paths, so a mix-up of the two finds a file.
    copy_dir(&project.fixture.repo, &both.join("app"));
    project.run_on("index", &project.db);
    let edit = |file| {
        Edit(
            file,
            "this.orders.create(order)",
            "this.orders.findOne(order.id)",
        )
    };

    for (label, opened, change) in [
        ("file edited", "repo", edit(ORDERS_CONTROLLER)),
        (
            "file renamed",
            "repo",
            Rename(ORDER_REPO, "repo/src/orders/order.store.ts"),
        ),
        ("file added", "repo", CLOCK_IN_FRONT),
        ("file deleted", "repo", Remove(FILE_REPO)),
        (
            "file of the other repository edited",
            "app",
            edit("app/src/orders/orders.controller.ts"),
        ),
    ] {
        project.apply(change);
        project.workspace = both.join(opened);
        let synced = project.run_on("sync", &project.db);
        assert!(synced.stdout.contains("Synced: "), "{}", synced.report());
        project.workspace = both.clone();
        project.assert_equals_fresh_index(label);
    }

    project.apply(Edit(SQL_REPO, "async save(", "async store("));
    project.assert_sync_equals_fresh_index("synced from the folder of both");
}

#[test]
fn links_between_repositories_are_kept_when_one_is_synced() {
    const REPORT: &str = "app/src/items/report.ts";
    const LATE: &str = "repo/src/late.ts";
    let mut project = Project::shop("equal-between");
    let both = project.workspace.clone();
    copy_dir(&project.fixture.repo, &both.join("app"));
    project.write(
        REPORT,
        "import { Clock } from \"../../../repo/src/shared/clock\";\n\
         import { Late } from \"../../../repo/src/late\";\n\
         export class Report {\n\
         \x20 constructor(private readonly clock: Clock, private readonly late: Late) {}\n\
         \x20 print() {\n\
         \x20   this.late.run();\n\
         \x20   return this.clock.now();\n\
         \x20 }\n\
         }\n",
    );
    project.run_on("index", &project.db);
    let calls_into_repo = "SELECT COUNT(*) FROM edges e
        JOIN symbols s ON s.id = e.source_id JOIN files f ON f.id = s.file_id
        JOIN symbols t ON t.id = e.target_id JOIN files g ON g.id = t.file_id
        WHERE e.kind = 'calls' AND f.repo_id = 'app' AND g.repo_id = 'repo'";
    assert_eq!(count(&project.db, calls_into_repo), 1);

    for (label, change, opened, calls) in [
        (
            "importer edited",
            Edit(REPORT, "return this.clock", "return 1 + this.clock"),
            &["app"][..],
            1,
        ),
        (
            "imported file added",
            Add(LATE, "export class Late {\n  run() {}\n}\n"),
            &["repo", "app"],
            2,
        ),
        (
            "imported file renamed",
            Rename(LATE, "repo/src/later.ts"),
            &["repo", ""],
            1,
        ),
    ] {
        project.apply(change);
        for repository in opened {
            project.workspace = both.join(repository);
            let synced = project.run_on("sync", &project.db);
            assert!(
                synced.stdout.contains("Synced: "),
                "{label}: {}",
                synced.report()
            );
        }
        project.workspace = both.clone();
        project.assert_equals_fresh_index(label);
        assert_eq!(count(&project.db, calls_into_repo), calls, "{label}");
    }
}

#[test]
fn sync_updates_links_of_files_that_did_not_change() {
    let project = Project::with_files(
        "equal-unchanged",
        &[
            (
                "repo/shape.py",
                "class Shape:\n    def describe(self):\n        return 1\n",
            ),
            (
                "repo/note.py",
                "class Note:\n    def describe(self):\n        return 2\n",
            ),
            (
                "repo/square.py",
                "from shape import Shape\n\n\nclass Square(Shape):\n    side = 1\n",
            ),
            (
                "repo/report.py",
                "from square import Square\n\n\ndef summary():\n    square = Square()\n    return square.describe()\n",
            ),
            (
                "repo/aliased.py",
                "from units import convert as to_metres\n\n\ndef height():\n    return to_metres(3)\n",
            ),
            ("repo/cron.py", "import shared.clock\n"),
            (
                "repo/store.js",
                "class Store {\n  save() {}\n}\nmodule.exports = { Store };\n",
            ),
            (
                "repo/main.js",
                "const { Store } = require('./store');\nfunction run() {\n  const store = new Store();\n  store.save();\n}\n",
            ),
            (
                "repo/compiled.ts",
                "import { Clock } from './clock.js';\nexport function now(clock: Clock) { return clock.now(); }\n",
            ),
            (
                "repo/clock.ts",
                "export class Clock { now() { return 1; } }\n",
            ),
            (
                "repo/sides.py",
                "class Left:\n    def open(self):\n        return 1\n\n\nclass Right:\n    def open(self):\n        return 2\n",
            ),
            (
                "repo/panels.py",
                "from sides import Left, Right\n\n\nclass Panel(Left):\n    side = 1\n\n\nclass Panel(Right):\n    side = 1\n",
            ),
            (
                "repo/viewer.py",
                "from panels import Panel\n\n\ndef view():\n    panel = Panel()\n    return panel.open()\n",
            ),
            ("lib/units.txt", ""),
            ("lib/shared/clock.py", "def tick():\n    return 1\n"),
        ],
    );
    std::fs::create_dir(project.fixture.ws.join("lib/.git")).expect("repo marker");
    project.assert_each_sync_equals_fresh_index(&[
        ("parent of a class", Edit("repo/square.py", "(Shape)", "")),
        (
            "two types of one name swapped",
            Edit(
                "repo/panels.py",
                "(Left):\n    side = 1\n\n\nclass Panel(Right)",
                "(Right):\n    side = 1\n\n\nclass Panel(Left)",
            ),
        ),
        (
            "function known by an alias",
            Add("repo/units.py", "def convert(value):\n    return value\n"),
        ),
        (
            "module of another repository",
            Remove("lib/shared/clock.py"),
        ),
        (
            "second module of one name",
            Add("lib/old/shared/clock.py", "def tock():\n    return 1\n"),
        ),
        ("required file", Remove("repo/store.js")),
        (
            "file imported by its compiled name",
            Remove("repo/clock.ts"),
        ),
    ]);
}

#[test]
fn moving_lines_resolves_no_link_of_another_file() {
    let project = Project::with_files(
        "equal-moved-lines",
        &[
            (
                "repo/base.py",
                "class Base:\n    def open(self):\n        return 1\n",
            ),
            (
                "repo/doors.py",
                "from base import Base\n\n\nclass Door(Base):\n    a = 1\n\n\nclass Gate(Base):\n    b = 1\n",
            ),
            (
                "repo/viewer.py",
                "from doors import Door\n\n\ndef view():\n    door = Door()\n    return door.open()\n",
            ),
        ],
    );
    project.run_on("index", &project.db);
    let marked = "SELECT COUNT(*) FROM edges WHERE resolution_basis = 'untouched'";
    let changed = Connection::open(&project.db)
        .expect("open store")
        .execute(
            "UPDATE edges SET resolution_basis = 'untouched'
             WHERE ref_name = 'open' AND resolution_basis = 'receiver'",
            [],
        )
        .expect("mark the call");
    assert_eq!(changed, 1);

    for (label, change, left) in [
        (
            "lines moved",
            Edit("repo/doors.py", "\n\nclass", "\n# moved\n\n\nclass"),
            1,
        ),
        (
            "types of different names swapped",
            Add(
                "repo/doors.py",
                "from base import Base\n\n\nclass Gate(Base):\n    b = 1\n\n\nclass Door(Base):\n    a = 1\n",
            ),
            1,
        ),
        (
            "parent dropped",
            Edit("repo/doors.py", "Door(Base)", "Door"),
            0,
        ),
    ] {
        project.apply(change);
        project.run_on("sync", &project.db);
        assert_eq!(count(&project.db, marked), left, "{label}");
    }
}

const REPO_INTERFACE: &str = "export interface OrderRepo { save(): void; }\n";
const COVERED_REPO: &str = "import { OrderRepo } from './order.repo';\n\
    export class SqlRepo implements OrderRepo {\n\
    \x20 name = 'sql';\n\
    \x20 save() {}\n\
    }\n";
const COVERED_SERVICE: &str = "import { OrderRepo } from './order.repo';\n\
    export class Service {\n\
    \x20 constructor(private readonly repo: OrderRepo) {}\n\
    \x20 create() { this.repo.save(); }\n\
    }\n";
const COVERED_FUNCTION: &str = "const port = 1;\n\nexport function start() {}\n";
const COVERED_MODULE: &str = "import { start } from './boot';\nstart();\n";
/// Name and SCIP descriptor.
const SAVE: (&str, &str) = ("save", "`sql.repo.ts`/SqlRepo#save().");
const START: (&str, &str) = ("start", "`boot.ts`/start().");

#[test]
fn sync_of_scip_covered_files_equals_fresh_index() {
    const DEFINITION: i32 = 1;
    let project = Project::with_files(
        "equal-scip",
        &[
            ("repo/order.repo.ts", REPO_INTERFACE),
            ("repo/sql.repo.ts", COVERED_REPO),
            (
                "repo/file.repo.ts",
                "import { OrderRepo } from './order.repo';\n\
                 export class FileRepo implements OrderRepo { save() {} }\n",
            ),
            ("repo/service.ts", COVERED_SERVICE),
            ("repo/boot.ts", COVERED_FUNCTION),
            ("repo/main.ts", COVERED_MODULE),
        ],
    );
    let index = proto::Index {
        documents: vec![
            document("sql.repo.ts", COVERED_REPO, SAVE, DEFINITION),
            document("service.ts", COVERED_SERVICE, SAVE, 0),
            document("boot.ts", COVERED_FUNCTION, START, DEFINITION),
            document("main.ts", COVERED_MODULE, START, 0),
        ],
        ..proto::Index::default()
    };
    std::fs::write(project.fixture.ws.join("index.scip"), index.encode_to_vec()).expect("index");
    std::fs::write(
        project.fixture.ws.join("cairn.json"),
        r#"{"scip": {"indexes": {"typescript": "index.scip"}}}"#,
    )
    .expect("config");

    project.assert_each_sync_equals_fresh_index(&[
        (
            "covered caller",
            Edit(
                "repo/service.ts",
                "}\n}",
                "}\n  audit() { this.repo.save(); }\n}",
            ),
        ),
        (
            "covered target",
            Edit("repo/sql.repo.ts", "'sql'", "'postgres'"),
        ),
        ("covered target deleted", Remove("repo/sql.repo.ts")),
        (
            "target no longer where the SCIP index has it",
            Edit(
                "repo/sql.repo.ts",
                "{\n  name = 'sql';\n  save() {}\n}\n",
                "{ save() {} }\n",
            ),
        ),
        (
            "target of a call outside any symbol moved away",
            Edit("repo/boot.ts", "const port = 1;\n\n", ""),
        ),
        ("other implementation deleted", Remove("repo/file.repo.ts")),
    ]);
    let from_scip = "SELECT COUNT(*) FROM edges WHERE source = 'scip'";
    assert_eq!(count(&project.db, from_scip), 2);
}

/// A SCIP document with one occurrence of a method or function, where the source first has `name()`.
fn document(path: &str, source: &str, (name, symbol): (&str, &str), roles: i32) -> proto::Document {
    let before = &source[..source.find(&format!("{name}()")).expect("name")];
    let line = before.matches('\n').count() as i32;
    let start = before.len() - before.rfind('\n').map_or(0, |newline| newline + 1);
    proto::Document {
        relative_path: path.to_string(),
        occurrences: vec![proto::Occurrence {
            symbol: format!("scip-typescript npm shop 1.0.0 {symbol}"),
            symbol_roles: roles,
            typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(
                proto::SingleLineRange {
                    line,
                    start_character: start as i32,
                    end_character: (start + name.len()) as i32,
                },
            )),
            ..proto::Occurrence::default()
        }],
        ..proto::Document::default()
    }
}

#[test]
fn update_and_auto_refresh_equal_fresh_index() {
    for command in [&["update"][..], &["callers", "save"]] {
        let project = Project::shop_with_home_store(&format!("equal-{}", command[0]));
        for change in [
            Edit(
                ORDER_REPO,
                "  save(",
                "  count(): Promise<number>;\n  save(",
            ),
            Remove(FILE_REPO),
            Edit(ORDERS_CONTROLLER, "\"bulk\"", "\"batch\""),
        ] {
            project.apply(change);
        }

        project.cairn(command);

        project.assert_equals_fresh_index(command[0]);
        let batch = "SELECT COUNT(*) FROM routes WHERE path = '/orders/batch'";
        assert_eq!(count(&project.db, batch), 1, "{command:?}");
        let saves = "SELECT COUNT(*) FROM inferred_links WHERE member = 'save'";
        assert_eq!(count(&project.db, saves), 2, "{command:?}");
    }
}

/// Makes every write fail that follows the file replacements, as if the sync was killed there.
const STOP_AFTER_THE_FILES: &str = "
    CREATE TRIGGER stop_resolve BEFORE UPDATE ON edges WHEN NEW.target_id IS NOT NULL
        BEGIN SELECT RAISE(ABORT, 'stopped'); END;
    CREATE TRIGGER stop_imports BEFORE INSERT ON edges WHEN NEW.kind = 'imports'
        BEGIN SELECT RAISE(ABORT, 'stopped'); END;
    CREATE TRIGGER stop_links BEFORE INSERT ON inferred_links
        BEGIN SELECT RAISE(ABORT, 'stopped'); END;";
const GO_ON: &str = "
    DROP TRIGGER stop_resolve; DROP TRIGGER stop_imports; DROP TRIGGER stop_links;";

#[test]
fn a_stopped_sync_is_finished_by_the_next_one() {
    for command in [&["sync"][..], &["update"], &["callers", "save"]] {
        let project = Project::shop_with_home_store(&format!("equal-stopped-{}", command[0]));
        for change in [
            Edit(
                ORDER_REPO,
                "  save(",
                "  count(): Promise<number>;\n  save(",
            ),
            Remove(FILE_REPO),
            CLOCK_IN_FRONT,
        ] {
            project.apply(change);
        }
        let run = |env: &[(&str, &str)], args: &[&str]| {
            run_cairn(
                &project.fixture.home,
                Some(&project.fixture.repo),
                env,
                args,
                None,
            )
        };
        let on_store = |sql: &str| {
            Connection::open(&project.db)
                .and_then(|conn| conn.execute_batch(sql))
                .expect("triggers");
        };

        on_store(STOP_AFTER_THE_FILES);
        let stopped = run(&[], &["sync"]);
        assert_eq!(stopped.code, Some(1), "{}", stopped.report());
        on_store(GO_ON);
        let saves = "SELECT COUNT(*) FROM inferred_links WHERE member = 'save'";
        assert_eq!(count(&project.db, saves), 0, "{command:?}");

        let read_only = run(&[("CAIRN_READ_ONLY", "1")], &["callers", "save"]);
        assert!(read_only.ok(), "{}", read_only.report());
        assert!(
            read_only.stderr.contains("Stale graph: "),
            "{}",
            read_only.report()
        );
        assert_eq!(count(&project.db, saves), 0, "{command:?}");

        let finished = project.cairn(command);
        assert!(
            !finished.stderr.contains("Stale graph"),
            "{}",
            finished.report()
        );
        project.assert_equals_fresh_index(command[0]);
        assert_eq!(count(&project.db, saves), 2, "{command:?}");
        let again = project.cairn(&["sync"]);
        assert!(
            again.stdout.contains("No changes detected"),
            "{}",
            again.report()
        );
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_finished_by_the_first_sync_that_can() {
    use std::os::unix::fs::PermissionsExt as _;

    const IMPORTER: &str = "repo/src/items/items.service.ts";
    const UNRELATED: Change = Edit(ORDERS_CONTROLLER, "\"bulk\"", "\"batch\"");
    let cases = [
        ("imported file added", CLOCK_IN_FRONT, IMPORTER, false),
        (
            "imported file removed",
            Remove("repo/src/shared/index.ts"),
            IMPORTER,
            false,
        ),
        (
            "file of a stopped sync",
            Edit(ORDERS_SERVICE, "this.repo.save(", "this.repo.findOne("),
            ORDERS_SERVICE,
            true,
        ),
    ];
    for (case, change, blocked, stops) in cases {
        for is_gone_later in [false, true] {
            let project = Project::shop_with_home_store("equal-unreadable");
            let path = project.fixture.ws.join(blocked);
            let set_mode = |mode: u32| {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(&path, mode).expect("mode");
            };
            let run = |args: &[&str]| {
                let (home, repo) = (&project.fixture.home, Some(&*project.fixture.repo));
                run_cairn::<&str, &str>(home, repo, &[], args, None)
            };
            let on_store = |sql: &str| {
                Connection::open(&project.db)
                    .and_then(|conn| conn.execute_batch(sql))
                    .expect("store");
            };

            project.apply(change);
            if stops {
                on_store(STOP_AFTER_THE_FILES);
                assert_eq!(run(&["sync"]).code, Some(1), "{case}");
                on_store(GO_ON);
            }
            set_mode(0o000);
            if std::fs::File::open(&path).is_ok() {
                return; // A privileged user can read every file.
            }
            let failed = run(&["sync"]);
            assert_eq!(failed.code, Some(1), "{case}: {}", failed.report());
            assert!(
                failed.stdout.contains("1 error(s)"),
                "{case}: {}",
                failed.report()
            );

            let waiting = run(&["sync"]);
            assert!(
                waiting.ok() && waiting.stdout.contains("No changes detected"),
                "{case}: {}",
                waiting.report()
            );
            project.apply(UNRELATED);
            let query = run(&["callers", "save"]);
            assert!(
                query.ok() && query.stderr.is_empty(),
                "{case}: {}",
                query.report()
            );

            if is_gone_later {
                std::fs::remove_file(&path).expect("remove");
            } else {
                set_mode(0o644);
            }
            let finished = run(&["sync"]);
            assert!(finished.ok(), "{case}: {}", finished.report());
            project.assert_equals_fresh_index(case);
            let again = run(&["sync"]);
            assert!(
                again.stdout.contains("No changes detected"),
                "{case}: {}",
                again.report()
            );
        }
    }
}

#[test]
fn a_stopped_sync_waits_for_a_workspace_that_holds_its_files() {
    let mut project = Project::shop("equal-stopped-two");
    let both = project.workspace.clone();
    copy_dir(&project.fixture.repo, &both.join("app"));
    project.run_on("index", &project.db);
    let on_store = |sql: &str| {
        Connection::open(&project.db)
            .and_then(|conn| conn.execute_batch(sql))
            .expect("store");
    };
    let sync_in = |workspace: &Path| {
        let [workspace, db] = [workspace, &project.db].map(|path| path.to_str().expect("utf8"));
        let no_env: [(&str, &str); 0] = [];
        let args = ["sync", "--workspace", workspace, "--db", db];
        run_cairn(&project.fixture.home, Some(&both), &no_env, &args, None)
    };
    project.apply(Edit(
        "app/src/orders/orders.controller.ts",
        "this.orders.create(order)",
        "this.orders.findOne(order.id)",
    ));
    project.apply(Remove("app/src/orders/file-order.repo.ts"));
    on_store(STOP_AFTER_THE_FILES);
    let stopped = sync_in(&both.join("app"));
    assert_eq!(stopped.code, Some(1), "{}", stopped.report());
    on_store(GO_ON);
    let unfinished = "SELECT COUNT(*) FROM closure_state WHERE key LIKE 'unfinished_sync:%'";
    assert_eq!(count(&project.db, unfinished), 2);

    let nothing_to_do = sync_in(&both.join("repo"));
    assert!(
        nothing_to_do.stdout.contains("No changes detected"),
        "{}",
        nothing_to_do.report()
    );
    project.apply(Edit(SQL_REPO, "async save(", "async store("));
    let other = sync_in(&both.join("repo"));
    assert!(
        other.stdout.contains("Synced: 1 reindexed, 0 deleted"),
        "{}",
        other.report()
    );
    assert_eq!(count(&project.db, unfinished), 2);

    let finished = sync_in(&both);
    assert!(finished.ok(), "{}", finished.report());
    assert_eq!(count(&project.db, unfinished), 0);
    project.workspace = both;
    project.assert_equals_fresh_index("finished by the folder of both");
}

#[test]
fn unchanged_files_that_are_parsed_again_keep_their_embeddings() {
    const LABEL: &str =
        "f.path || ' ' || s.kind || ' ' || ifnull(s.qualified_name, s.name) || ' ' || s.line_start";
    let project = Project::shop("equal-embeddings");
    project.run_on("index", &project.db);
    let embedded = {
        let conn = cairn_store::schema::open_existing(&project.db).expect("open store");
        conn.execute_batch(&format!(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk)
                 SELECT s.id, 'probe', 2, x'0000803f00000000', {LABEL}
                 FROM symbols s JOIN files f ON f.id = s.file_id;
             INSERT INTO embeddings_mv (symbol_id, model, vector_kind, dim, vec, chunk)
                 SELECT symbol_id, model, 'name', dim, vec, chunk FROM embeddings;"
        ))
        .expect("embeddings");
        vec0::rebuild_index(&conn, "probe", vec0::VecSource::Embeddings).expect("vector index");
        conn.query_row("SELECT COUNT(*) FROM embeddings", [], |row| {
            row.get::<_, i64>(0)
        })
        .expect("count")
    };
    let service = "SELECT CAST(id AS INTEGER) FROM symbols WHERE name = 'ItemsService'";
    let service_before = count(&project.db, service);
    let misplaced = || {
        let conn = cairn_store::schema::open_existing(&project.db).expect("open store");
        conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM symbols s JOIN files f ON f.id = s.file_id
                 LEFT JOIN embeddings e ON e.symbol_id = s.id
                 LEFT JOIN embeddings_mv m ON m.symbol_id = s.id
                 WHERE f.path != 'src/shared.ts'
                   AND (e.chunk IS NOT {LABEL} OR m.chunk IS NOT {LABEL}
                        OR e.rowid NOT IN (SELECT rowid FROM vec_probe))"
            ),
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("count")
    };
    assert_eq!(misplaced(), 0);

    project.apply(CLOCK_IN_FRONT);
    project.run_on("sync", &project.db);

    assert_ne!(
        count(&project.db, service),
        service_before,
        "the importer was not parsed again"
    );
    assert_eq!(misplaced(), 0);
    let vectors = "SELECT COUNT(*) FROM embeddings";
    assert_eq!(count(&project.db, vectors), embedded);
}

#[test]
fn build_and_index_give_the_same_graph() {
    let project = Project::shop("equal-build");
    copy_dir(
        &fixtures().join("nestjs-baseline/links/project/python"),
        &project.fixture.repo.join("python"),
    );

    project.run_on("build", &project.db);

    project.assert_equals_fresh_index("build");
    for table in ["routes", "inferred_links"] {
        assert!(count(&project.db, &format!("SELECT COUNT(*) FROM {table}")) > 0);
    }
    let python = "SELECT COUNT(*) FROM files WHERE language = 'python'";
    assert_eq!(count(&project.db, python), 2);
}

#[test]
fn repeated_index_and_queries_are_deterministic() {
    let project = Project::shop("equal-repeated");
    let second = project.fixture.home.join("second.kg");
    project.run_on("index", &project.db);
    project.run_on("index", &second);
    assert_same_graph(
        &project.graph(&project.db),
        &project.graph(&second),
        "second index",
    );

    let bulk_story = "As a clerk I want to import orders in bulk.";
    for question in [
        &["callers", "save"][..],
        &["callers", "save", "--json"],
        &["callers", "apply"],
        &["impact", "save", "--include-tests"],
        &["impact", "save", "--json"],
        &["impact", "discount"],
        &["story", bulk_story],
        &["story", bulk_story, "--json"],
    ] {
        let ask = |db: &Path| {
            let store = ["--db", db.to_str().expect("utf8")];
            project.cairn(&[question, &store].concat()).stdout
        };
        let first = ask(&project.db);
        assert!(
            first.to_lowercase().contains("inferred"),
            "{question:?}: {first}"
        );
        for db in [&project.db, &second] {
            for _ in 0..3 {
                assert_eq!(ask(db), first, "{question:?}");
            }
        }
    }
}

#[test]
fn an_older_index_takes_edits_and_stays_older_until_indexed() {
    let mut project = Project::new("equal-older");
    let older = fixtures().join("nestjs-baseline/older-index");
    copy_dir(&older.join("project"), &project.fixture.repo);
    std::fs::copy(older.join("store.kg"), &project.db).expect("older store");
    project.workspace = project.fixture.repo.clone();
    let type_tables = "SELECT COUNT(*) FROM sqlite_master
        WHERE name IN ('type_facts', 'routes', 'inferred_links')";
    let charged_by_settle = "SELECT COUNT(*) FROM edges e
        JOIN symbols s ON s.id = e.source_id JOIN symbols t ON t.id = e.target_id
        WHERE e.kind = 'calls' AND s.name = 'settle' AND t.name = 'charge'";
    project.apply(Edit("repo/src/payments.service.ts", "pay(", "settle("));
    project.apply(Rename(
        "repo/src/card.gateway.ts",
        "repo/src/visa.gateway.ts",
    ));

    project.run_on("sync", &project.db);

    assert_eq!(count(&project.db, type_tables), 0);
    assert_eq!(count(&project.db, charged_by_settle), 1);

    project.run_on("index", &project.db);
    project.assert_equals_fresh_index("indexed again");
    assert_eq!(count(&project.db, type_tables), 3);
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?}");
}
