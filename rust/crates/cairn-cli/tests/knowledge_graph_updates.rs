//! Every write, move, code change and edit by hand gives the links of a rebuild; a failed update,
//! a read-only or older store and a rewrite of an entry lose none.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use common::{Fixture, Run, cairn_command, run_cairn};
use rusqlite::Connection;
use serde_json::{Value, json};

const ORDERS: &str = "\
def reserve_stock(order):
    return order


def cancel_order(order):
    return reserve_stock(order)


def check_address(order):
    return order
";

struct Project {
    fixture: Fixture,
    knowledge: PathBuf,
    /// A store outside `CAIRN_HOME`, which every command is pointed at.
    store: Option<PathBuf>,
}

impl Project {
    fn new(sources: &[(&str, &str)], entries: &[(&str, String)]) -> Project {
        let project = Project::unindexed(sources, entries);
        project.ok(&["index", "--workspace", project.workspace()]);
        project
    }

    /// The store and knowledge folder that the Baseline version wrote, in a folder of their own.
    fn older() -> Project {
        let fixture = Fixture::new("graph-older");
        let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-graph");
        std::fs::remove_file(fixture.repo.join("mod.py")).expect("unused source");
        let dir = fixture.ws.to_str().expect("utf8 workspace").to_string();
        for (from, to) in [("project", "repo"), ("bundle", ".knowledge")] {
            for (path, bytes) in files(&recorded.join(from)) {
                let bytes = match String::from_utf8(bytes) {
                    Ok(text) => text.replace("<DIR>", &dir).into_bytes(),
                    Err(binary) => binary.into_bytes(),
                };
                write(&fixture.ws.join(to).join(path), &bytes);
            }
        }
        let store = fixture.ws.join("index.kg");
        std::fs::copy(recorded.join("baseline.kg"), &store).expect("store");
        Project {
            knowledge: fixture.ws.join(".knowledge"),
            fixture,
            store: Some(store),
        }
    }

    fn unindexed(sources: &[(&str, &str)], entries: &[(&str, String)]) -> Project {
        let fixture = Fixture::new("graph-updates");
        let knowledge = fixture.home.join("knowledge");
        let project = Project {
            fixture,
            knowledge,
            store: None,
        };
        for (path, text) in sources {
            project.source(path, text);
        }
        for args in [
            &["init", "--quiet"][..],
            &["add", "."],
            &["commit", "--quiet", "--message", "sources"],
        ] {
            let status = Command::new("git")
                .arg("-C")
                .arg(&project.fixture.repo)
                .args(["-c", "user.name=test", "-c", "user.email=test@invalid"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}: {status}");
        }
        std::fs::create_dir_all(&project.knowledge).expect("knowledge folder");
        for (id, text) in entries {
            project.write_entry(id, text);
        }
        project
    }

    fn workspace(&self) -> &str {
        self.fixture.ws.to_str().expect("utf8 workspace")
    }

    fn source(&self, path: &str, text: &str) {
        write(&self.fixture.repo.join(path), text.as_bytes());
    }

    fn entry_path(&self, id: &str) -> PathBuf {
        self.knowledge.join(format!("{id}.md"))
    }

    fn write_entry(&self, id: &str, text: &str) {
        write(&self.entry_path(id), text.as_bytes());
    }

    fn text(&self, id: &str) -> String {
        std::fs::read_to_string(self.entry_path(id)).expect("entry text")
    }

    fn input(&self, path: &str, text: &str) -> String {
        let file = self.fixture.home.join("input").join(path);
        write(&file, text.as_bytes());
        file.to_str().expect("utf8 input").to_string()
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_with(args, None)
    }

    fn run_with(&self, args: &[&str], stdin: Option<&str>) -> Run {
        run_cairn(
            &self.fixture.home,
            Some(&self.fixture.ws),
            &self.env(&[]),
            args,
            stdin,
        )
    }

    fn read_only(&self, args: &[&str]) -> Run {
        let env = self.env(&[READ_ONLY]);
        run_cairn(&self.fixture.home, Some(&self.fixture.ws), &env, args, None)
    }

    fn env<'a>(&'a self, more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a OsStr)> {
        let mut env = vec![
            ("CAIRN_KNOWLEDGE", self.knowledge.as_os_str()),
            ("CAIRN_WORKSPACE", self.fixture.ws.as_os_str()),
        ];
        if let Some(store) = &self.store {
            env.push(("CAIRN_DB", store.as_os_str()));
        }
        env.extend(more.iter().map(|(key, value)| (*key, OsStr::new(*value))));
        env
    }

    fn ok(&self, args: &[&str]) -> Run {
        let run = self.run(args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn db(&self) -> PathBuf {
        if let Some(store) = &self.store {
            return store.clone();
        }
        std::fs::read_dir(&self.fixture.home)
            .expect("home")
            .map(|found| found.expect("home entry").path().join(".kg"))
            .find(|db| db.is_file())
            .expect("the workspace's store")
    }

    fn ids(&self) -> BTreeSet<String> {
        files(&self.knowledge)
            .into_iter()
            .filter_map(|(path, _)| path.strip_suffix(".md").map(str::to_string))
            .filter(|id| id.contains('/'))
            .collect()
    }

    fn links(&self) -> BTreeSet<String> {
        stored_links(&self.db())
    }

    fn linked(&self, from: &str, to: &str) -> bool {
        let start = format!("{from} > {to} |");
        self.links().iter().any(|link| link.starts_with(&start))
    }

    #[track_caller]
    fn assert_linked(&self, from: &str, to: &str) {
        assert!(
            self.linked(from, to),
            "no link {from} > {to}: {:#?}",
            self.links()
        );
    }

    #[track_caller]
    fn assert_unnamed(&self, name: &str) {
        let naming: Vec<String> = self
            .links()
            .into_iter()
            .filter(|link| {
                let ends = link.split(" |").next().unwrap_or_default();
                ends.split(" > ").any(|end| end == name)
            })
            .collect();
        assert!(naming.is_empty(), "links of {name} remain: {naming:#?}");
    }

    #[track_caller]
    fn assert_rebuilt(&self, after: &str) {
        let copy = self.fixture.home.join("copy");
        let _ = std::fs::remove_dir_all(&copy);
        let knowledge = copy.join("knowledge");
        for (path, bytes) in files(&self.knowledge) {
            write(&knowledge.join(path), &bytes);
        }
        let db = copy.join("index.kg");
        let db_arg = db.to_str().expect("utf8 db");
        Connection::open(self.db())
            .expect("open store")
            .execute("VACUUM INTO ?1", [db_arg])
            .expect("copy the store");
        Connection::open(&db)
            .expect("open copy")
            .execute_batch("DELETE FROM knowledge_edges; DELETE FROM knowledge_code_links;")
            .expect("forget the links of the copy");
        let folder = knowledge.to_str().expect("utf8 knowledge");
        self.ok(&[
            "knowledge",
            "rebuild",
            "--db",
            db_arg,
            "--knowledge",
            folder,
        ]);
        assert_eq!(
            self.links(),
            stored_links(&db),
            "after {after}, left: stored, right: rebuilt"
        );
    }

    #[track_caller]
    fn adds(&self, args: &[&str], folder: &str) -> String {
        let before = self.ids();
        self.ok(args);
        let new: Vec<String> = self
            .ids()
            .difference(&before)
            .filter(|id| id.starts_with(folder))
            .cloned()
            .collect();
        assert_eq!(new.len(), 1, "{args:?} wrote {new:?} under {folder}");
        self.assert_rebuilt(&args.join(" "));
        new.into_iter().next().expect("one new entry")
    }

    fn impact_ids(&self, symbol: &str) -> Vec<String> {
        let run = self.run(&["impact", symbol, "--json"]);
        let answer: Value = serde_json::from_str(&run.stdout)
            .unwrap_or_else(|e| panic!("impact JSON ({e}): {}", run.report()));
        answer["knowledge"]["rows"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|row| row["id"].as_str().expect("row id").to_string())
            .collect()
    }

    fn neighbour_lines(&self, entry: &str, neighbour: &str) -> Vec<String> {
        let run = self.ok(&["knowledge", "related", entry]);
        run.stdout
            .lines()
            .filter(|line| {
                line.split_whitespace()
                    .any(|word| word.trim_end_matches(':') == neighbour)
            })
            .map(str::to_string)
            .collect()
    }

    #[track_caller]
    fn neighbour_line(&self, entry: &str, neighbour: &str) -> String {
        let lines = self.neighbour_lines(entry, neighbour);
        lines
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("{neighbour} not under {entry}"))
    }

    /// Suggest the links of `answer` and accept every one of them.
    #[track_caller]
    fn accept(&self, answer: &str) {
        let taken = self.run_with(&["knowledge", "suggest", "--from", "-"], Some(answer));
        assert!(taken.ok(), "{}", taken.report());
        let waiting = self.ok(&["knowledge", "review", "--json"]);
        let waiting: Value = serde_json::from_str(&waiting.stdout).expect("review JSON");
        let ids: Vec<&str> = waiting
            .as_array()
            .expect("suggestions")
            .iter()
            .map(|row| row["id"].as_str().expect("suggestion id"))
            .collect();
        assert_eq!(ids.len(), answer.lines().count(), "{}", taken.report());
        self.ok(&["knowledge", "review", "--accept", &ids.join(",")]);
    }

    fn symbols_named(&self, name: &str) -> i64 {
        Connection::open(self.db())
            .expect("open store")
            .query_row(
                "SELECT COUNT(*) FROM symbols WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .expect("count symbols")
    }

    /// The bytes of the store and of what is not yet moved into it.
    fn store_bytes(&self) -> (Vec<u8>, Vec<u8>) {
        let db = self.db();
        let mut wal = db.clone().into_os_string();
        wal.push("-wal");
        let bytes = std::fs::read(db).expect("store");
        (bytes, std::fs::read(wal).unwrap_or_default())
    }
}

/// A running `cairn serve` for one project.
struct Server {
    process: Child,
    client: mcp::McpClient,
}

impl Server {
    fn start(project: &Project, more: &[(&str, &str)]) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let db = project.db();
        let db = db.to_str().expect("utf8 db");
        let mut command = cairn_command(
            &project.fixture.home,
            Some(&project.fixture.ws),
            &project.env(more),
            &[
                "serve",
                "run",
                "--allow-writes",
                "--db",
                db,
                "--port",
                &port,
            ],
        );
        let log = std::fs::File::create(Server::log_path(project)).expect("server log");
        command.stdout(Stdio::null()).stderr(log);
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

    fn log_path(project: &Project) -> PathBuf {
        project.fixture.home.join("serve.log")
    }

    fn call(&mut self, tool: &str, arguments: Value) -> String {
        let reply = self.client.call_tool(tool, arguments);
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

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("parent folder");
    std::fs::write(path, bytes).expect("write file");
}

fn files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).expect("folder") {
            let path = item.expect("folder item").path();
            let name = path.strip_prefix(root).expect("below root");
            let name = name.to_str().expect("utf8 name").replace('\\', "/");
            if path.is_dir() {
                folders.push(path);
            } else if name != "log.md" && !name.ends_with(".lock") {
                found.push((name, std::fs::read(&path).expect("file")));
            }
        }
    }
    found.sort();
    found
}

fn stored_links(db: &Path) -> BTreeSet<String> {
    let conn = Connection::open(db).expect("open store");
    let mut links = BTreeSet::new();
    for sql in [
        "SELECT doc_id || ' > ' || related_id || ' | ' || relation || ', ' || kind || ', ' \
         || IFNULL(provenance, '') FROM knowledge_edges",
        "SELECT doc_id || ' > ' || CASE name WHEN '' THEN path ELSE name END || ' | ' \
         || target_kind || ', ' || path || ', ' || IFNULL(line, '') || ', ' || origin \
         FROM knowledge_code_links",
    ] {
        let mut statement = conn.prepare(sql).expect("prepare");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query");
        links.extend(rows.map(|row| row.expect("row")));
    }
    links
}

fn document(title: &str, body: &str) -> String {
    format!("---\ntype: Knowledge-spec\ntitle: {title}\n---\n\n{body}\n")
}

fn memory(tier: &str, title: &str, date: &str, body: &str) -> String {
    let kind = match tier {
        "pending" => "Pending",
        "drafts" => "Draft",
        "raw" => "Raw",
        "archived" => "Archived",
        _ => "Tribal",
    };
    format!(
        "---\ntype: {kind}-decision\ntitle: {title}\ngenerated:\n  by: cairn/0.28.0\n  \
         at: '{date}T00:00:00Z'\nokf_version: '0.2'\nmemory_status: {tier}\nmemory_score: 0.5\n\
         memory_signals:\n  agent_confidence: 0.7\n  freshness: 1\nmemory_tier: {tier}\n\
         memory_type: decision\nmemory_is_latest: true\nmemory_supersedes: []\n\
         memory_superseded_by: null\nvalid_from: '{date}T00:00:00Z'\n---\n\n{body}\n"
    )
}

const READ_ONLY: (&str, &str) = ("CAIRN_READ_ONLY", "1");

// A memory dated far ahead never decays.
const AHEAD: &str = "2099-01-01";
const LONG_AGO: &str = "2000-01-01";

#[test]
fn every_adding_command_equals_a_rebuild() {
    // The ids that the commands below will give their entries.
    let coming = [
        "knowledge/spec/refund-rule",
        "wiki/documents/cancel",
        "knowledge/spec/hours-plan",
        "knowledge/spec/workspace-lockers-md-lockers",
        "knowledge/spec/workspace-packing-md-packing",
        "wiki/documents/returns",
        "knowledge/workflow/cancel-an-order",
        "knowledge/workflow/flow-cancel-order",
    ];
    let older = "knowledge/spec/older";
    let raw = |body: &str| memory("raw", "Twin note", AHEAD, body);
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[
            (
                older,
                document("Older", &format!("See {}.", coming.join(", "))),
            ),
            ("memory/raw/twin-a", raw("Ask about `cancel_order`.")),
            ("memory/raw/twin-b", raw("Ask about `check_address`.")),
        ],
    );
    let knows_older = |id: &str, symbol: &str| {
        project.assert_linked(id, symbol);
        project.assert_linked(older, id);
    };

    let id = project.adds(
        &[
            "knowledge",
            "add",
            "--title",
            "Refund rule",
            "--body",
            "Uses `cancel_order`.",
        ],
        "knowledge/",
    );
    assert_eq!(id, coming[0]);
    knows_older(&id, "cancel_order");

    let pages = project.input("pages/cancel.md", "# Cancel\n\nUses `cancel_order`.\n");
    let id = project.adds(&["knowledge", "import", &pages], "wiki/");
    assert_eq!(id, coming[1]);
    knows_older(&id, "cancel_order");

    let plan = project.input(
        "plan/hours.md",
        "# Store hours\n\nOpen with `cancel_order`.\n",
    );
    let plan_folder = Path::new(&plan)
        .parent()
        .and_then(Path::to_str)
        .expect("plan folder");
    let id = project.adds(
        &["knowledge", "import", "--type", "spec", plan_folder],
        "knowledge/",
    );
    assert_eq!(id, coming[2]);
    knows_older(&id, "cancel_order");

    let lockers = project.input(
        "lockers.md",
        "# Lockers\n\nLockers use `reserve_stock` for every parcel that waits.\n",
    );
    let id = project.adds(
        &[
            "knowledge",
            "import",
            "--staged",
            "--file",
            &lockers,
            "--ingest",
        ],
        "knowledge/",
    );
    assert_eq!(id, coming[3]);
    knows_older(&id, "reserve_stock");

    let packing = project.input(
        "packing.md",
        "# Packing\n\nPacking uses `check_address` before a parcel leaves.\n",
    );
    let id = project.adds(
        &["knowledge", "ingest", "--file", &packing, "--ingest"],
        "knowledge/",
    );
    assert_eq!(id, coming[4]);
    knows_older(&id, "check_address");

    let returns = project.input("returns.md", "# Returns\n\nCheck with `check_address`.\n");
    let id = project.adds(&["wiki", "import", &returns], "wiki/");
    assert_eq!(id, coming[5]);
    knows_older(&id, "check_address");

    let id = project.adds(
        &[
            "knowledge",
            "workflow",
            "add",
            "--title",
            "Cancel an order",
            "--step",
            "Cancel::cancel it::cancel_order::orders.py",
            "--resource",
            "cancel_order",
        ],
        "knowledge/",
    );
    assert_eq!(id, coming[6]);
    knows_older(&id, "cancel_order");
    assert!(!project.linked(&id, "reserve_stock"), "one step so far");

    project.ok(&["knowledge", "workflow", "sync", "Cancel an order"]);
    project.assert_linked(&id, "reserve_stock");
    project.assert_rebuilt("knowledge workflow sync");

    let id = project.adds(
        &["compass", "flow", "cancel_order", "--as-workflow"],
        "knowledge/",
    );
    assert_eq!(id, coming[7]);
    knows_older(&id, "reserve_stock");

    let recorded = project.adds(
        &[
            "memory",
            "record",
            "decision",
            "Stock first",
            "--body",
            "Call `reserve_stock` first, as knowledge/spec/refund-rule says.",
        ],
        "memory/tribal/",
    );
    project.assert_linked(&recorded, "reserve_stock");
    project.assert_linked(&recorded, "knowledge/spec/refund-rule");

    let revised = project.adds(
        &[
            "memory",
            "evolve",
            &recorded,
            "--body",
            "Call `check_address` first.",
        ],
        "memory/tribal/",
    );
    project.assert_linked(&revised, "check_address");
    project.assert_linked(&revised, &recorded);
    project.assert_linked(&recorded, &revised);

    let merged = project.adds(&["memory", "consolidate"], "memory/tribal/");
    project.assert_linked(&merged, "cancel_order");
    project.assert_linked(&merged, "check_address");

    let event = project.input(
        "event.json",
        r#"{"resolved":true,"file":"orders.py","line":6,"thread_url":"review-thread",
           "body":"T001: always reserve the stock before the refund is sent, never after."}"#,
    );
    // A task number makes the review's memory a raw one, so an entry and not a draft.
    let reviewed = project.adds(&["review", "--capture-event", &event], "memory/");
    project.assert_linked(&reviewed, "repo/orders.py");

    let confirmed = project.adds(
        &[
            "story",
            "Cancel an order",
            "--entry",
            "cancel_order",
            "--confirm",
        ],
        "memory/tribal/",
    );
    project.assert_linked(&confirmed, "cancel_order");
    project.assert_linked(&confirmed, "reserve_stock");
}

#[test]
fn moves_removals_and_status_changes_equal_a_rebuild() {
    let keep = "knowledge/spec/keep";
    let note = |symbol: &str| format!("Uses `{symbol}`, see knowledge/spec/keep.");
    let tiered = |tier: &str, title: &str, date: &str, symbol: &str| {
        memory(tier, title, date, &note(symbol))
    };
    let pending = "memory/pending/kept-later";
    let draft = "memory/drafts/judged";
    let demoted = "memory/tribal/demoted";
    let promoted = "memory/tribal/promoted-next";
    let forgotten = "memory/tribal/forgotten";
    let evolved = "memory/tribal/evolved";
    let old_raw = "memory/raw/old-noise";
    let purged = "memory/archived/purged";
    let gone = "knowledge/spec/gone";
    let apart = "knowledge/spec/apart";
    let archived_doc = "knowledge/spec/to-archive";
    let replaced_doc = "knowledge/spec/to-replace";
    let named = [demoted, promoted, forgotten, gone].join(", ");
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[
            (
                keep,
                document("Keep", &format!("Uses `cancel_order`. See {named}.")),
            ),
            (gone, document("Gone", &note("cancel_order"))),
            (apart, document("Apart", "Waits for a link.")),
            (archived_doc, document("To archive", &note("cancel_order"))),
            (replaced_doc, document("To replace", &note("cancel_order"))),
            (
                pending,
                tiered("pending", "Kept later", AHEAD, "cancel_order"),
            ),
            (draft, tiered("drafts", "Judged", AHEAD, "reserve_stock")),
            (demoted, tiered("tribal", "Demoted", AHEAD, "cancel_order")),
            (
                promoted,
                tiered("tribal", "Promoted next", AHEAD, "cancel_order"),
            ),
            (
                forgotten,
                tiered("tribal", "Forgotten", AHEAD, "cancel_order"),
            ),
            (evolved, tiered("tribal", "Evolved", AHEAD, "cancel_order")),
            (
                old_raw,
                tiered("raw", "Old noise", LONG_AGO, "check_address"),
            ),
            (
                "memory/raw/twin-a",
                tiered("raw", "Twin note", AHEAD, "cancel_order"),
            ),
            (
                "memory/raw/twin-b",
                tiered("raw", "Twin note", AHEAD, "check_address"),
            ),
            (
                purged,
                tiered("archived", "Purged", LONG_AGO, "cancel_order"),
            ),
        ],
    );
    let page_file = project.input("page.md", "# Page\n\nSee knowledge/spec/keep.\n");
    let page = project.adds(&["wiki", "import", &page_file], "wiki/");
    project.assert_linked(&page, keep);
    let answer = format!("{apart} relates-to {demoted} both are about the same call.\n");
    let taken = project.run_with(&["knowledge", "suggest", "--from", "-"], Some(&answer));
    assert!(taken.ok(), "{}", taken.report());

    let kept = project.adds(&["memory", "review", "--keep", pending], "memory/tribal/");
    project.assert_linked(&kept, "cancel_order");

    let judged = project.adds(&["memory", "batch-critic"], "memory/");
    project.assert_linked(&judged, "reserve_stock");
    project.assert_unnamed(draft);

    let archived = project.adds(
        &["memory", "demote", demoted, "--tier", "archived"],
        "memory/archived/",
    );
    project.assert_linked(&archived, "cancel_order");
    project.assert_unnamed(demoted);

    let compass = project.adds(&["memory", "promote", promoted], "compass/");
    project.assert_linked(&compass, "cancel_order");
    project.assert_unnamed(promoted);

    let decayed = project.adds(&["memory", "decay"], "memory/archived/");
    project.assert_linked(&decayed, "check_address");
    project.assert_unnamed(old_raw);

    let merged = project.adds(&["memory", "consolidate"], "memory/tribal/");
    project.assert_linked(&merged, "check_address");

    project.assert_linked(keep, forgotten);
    project.ok(&["memory", "forget", forgotten]);
    project.assert_unnamed(forgotten);
    project.assert_rebuilt("memory forget");

    project.assert_linked(purged, "cancel_order");
    // A purge ages a memory without an archive date by its file time.
    std::fs::File::options()
        .write(true)
        .open(project.entry_path(purged))
        .and_then(|file| file.set_modified(SystemTime::UNIX_EPOCH))
        .expect("age the archived memory");
    project.ok(&["memory", "purge", "--max-days", "30"]);
    assert!(!project.ids().contains(purged), "purge deleted nothing");
    project.assert_unnamed(purged);
    project.assert_rebuilt("memory purge");

    let revision = project.adds(
        &["memory", "evolve", evolved, "--body", &note("cancel_order")],
        "memory/tribal/",
    );
    project.assert_linked(&revision, evolved);

    project.assert_linked(keep, gone);
    project.ok(&["knowledge", "remove", gone]);
    project.assert_unnamed(gone);
    project.assert_rebuilt("knowledge remove");

    project.ok(&["wiki", "remove", &page]);
    project.assert_unnamed(&page);
    project.assert_rebuilt("wiki remove");

    for (id, status) in [(archived_doc, "archived"), (replaced_doc, "superseded")] {
        project.ok(&["knowledge", "status", id, status]);
        project.assert_rebuilt("knowledge status");
    }

    let waiting = project.ok(&["knowledge", "review", "--json"]);
    let waiting: Value = serde_json::from_str(&waiting.stdout).expect("review JSON");
    let suggestion = waiting[0]["id"].as_str().expect("a waiting suggestion");
    project.ok(&["knowledge", "review", "--accept", suggestion]);
    let accepted = format!("{apart} > {archived} | relates-to, inferred, accepted");
    assert!(
        project.links().contains(&accepted),
        "{:#?}",
        project.links()
    );
    project.assert_rebuilt("knowledge review --accept");

    let flow = project.adds(
        &[
            "story",
            "Cancel an order",
            "--entry",
            "cancel_order",
            "--confirm",
        ],
        "memory/tribal/",
    );
    let flow_note = "knowledge/spec/flow-note";
    project.write_entry(flow_note, &document("Flow note", &format!("See {flow}.")));
    project.source("orders.py", &ORDERS.replace("reserve_stock", "hold_stock"));
    project.ok(&["sync"]);
    assert!(project.impact_ids("cancel_order").contains(&flow));
    project.ok(&["story", "Cancel an order"]);
    assert!(
        project.text(&flow).contains("valid_until"),
        "the flow did not expire"
    );
    project.assert_rebuilt("an expired flow");

    let listed = project.impact_ids("cancel_order");
    assert!(listed.iter().any(|id| id == keep), "{listed:?}");
    for (id, mark) in [
        (archived.as_str(), "[archived]"),
        (archived_doc, "[archived]"),
        (evolved, "[replaced]"),
        (replaced_doc, "[replaced]"),
    ] {
        assert!(
            !listed.iter().any(|listed| listed == id),
            "{id} in {listed:?}"
        );
        let line = project.neighbour_line(keep, id);
        assert!(line.ends_with(mark), "{line}");
    }
    assert!(!listed.contains(&flow), "expired {flow} in {listed:?}");
    let line = project.neighbour_line(flow_note, &flow);
    assert!(line.ends_with("[expired]"), "{line}");
}

#[test]
fn links_follow_the_code_after_every_way_of_indexing() {
    const BEFORE: &str = "\
def refund_card(order):
    return order


def print_label(order):
    return order


def send_receipt(order):
    return order


def save(order):
    return order
";
    const AFTER: &str = "\
def repay_card(order):
    return order


def send_receipt(order):
    return order
";
    const STOCK: &str = "def release_stock(order):\n    return order\n";
    let old = "knowledge/spec/old-names";
    let new = "knowledge/spec/new-name";
    let saving = "knowledge/spec/saving";
    let moved = "knowledge/spec/moved";
    let events: [(&str, &[&[&str]]); 8] = [
        ("index", &[&["index"]]),
        ("build", &[&["build"]]),
        ("build --repo", &[&["build", "--repo", "repo"]]),
        ("init", &[&["init"]]),
        ("update", &[&["update"]]),
        (
            "update --file",
            &[
                &["update", "--file", "repo/orders.py"],
                &["update", "--file", "repo/mail.py"],
                &["update", "--file", "repo/stock.py"],
                &["update", "--file", "repo/depot.py"],
            ],
        ),
        ("sync", &[&["sync"]]),
        ("automatic refresh", &[&["impact", "repay_card"]]),
    ];
    for (event, commands) in events {
        let project = Project::new(
            &[
                ("orders.py", BEFORE),
                ("store.py", "def save(order):\n    return order\n"),
                ("stock.py", STOCK),
            ],
            &[
                (
                    old,
                    document(
                        "Old names",
                        "`refund_card`, `print_label`, `send_receipt`, `repo/stock.py`",
                    ),
                ),
                (new, document("New name", "`repay_card`")),
                (saving, document("Saving", "`save()`")),
                (
                    moved,
                    document("Moved", "`release_stock` in `repo/depot.py`"),
                ),
            ],
        );
        for target in [
            "refund_card",
            "print_label",
            "send_receipt",
            "repo/stock.py",
        ] {
            project.assert_linked(old, target);
        }
        assert!(!project.linked(saving, "save"), "{event}: two save yet");

        project.source("orders.py", AFTER);
        project.source("mail.py", "def send_receipt(order):\n    return order\n");
        let repo = &project.fixture.repo;
        std::fs::rename(repo.join("stock.py"), repo.join("depot.py")).expect("move");
        if event == "automatic refresh" {
            let mut stamp = project.db().into_os_string();
            stamp.push(".probe");
            let _ = std::fs::remove_file(stamp);
        }
        if event == "init" {
            // `init` indexes only a workspace whose store holds no graph.
            std::fs::remove_file(project.db()).expect("remove the store");
        }
        for command in commands {
            project.run(command);
        }

        for target in [
            "refund_card",
            "print_label",
            "send_receipt",
            "repo/stock.py",
        ] {
            assert!(
                !project.linked(old, target),
                "{event}: {target} stays: {:#?}",
                project.links()
            );
        }
        let naming_new: Vec<String> = project
            .links()
            .into_iter()
            .filter(|link| link.contains(" > repay_card |"))
            .collect();
        assert_eq!(naming_new.len(), 1, "{event}: {naming_new:?}");
        project.assert_linked(new, "repay_card");
        project.assert_linked(saving, "save");
        project.assert_linked(moved, "release_stock");
        project.assert_linked(moved, "repo/depot.py");
        let line = project.neighbour_line(old, "send_receipt");
        assert!(line.contains("fits 2 symbols"), "{event}: {line}");
        project.assert_rebuilt(event);
    }
}

#[test]
fn files_changed_by_hand_are_picked_up() {
    let edited = "knowledge/spec/edited";
    let deleted = "knowledge/spec/deleted";
    let added = "knowledge/spec/added";
    let reader = "knowledge/spec/reader";
    for event in ["index", "build", "update", "sync"] {
        let project = Project::new(
            &[("orders.py", ORDERS)],
            &[
                (edited, document("Edited", "`cancel_order`")),
                (deleted, document("Deleted", "`cancel_order`")),
                (reader, document("Reader", &format!("{deleted}, {added}"))),
            ],
        );
        project.assert_linked(reader, deleted);

        project.write_entry(added, &document("Added", "`check_address`"));
        project.write_entry(edited, &document("Edited", "`reserve_stock`"));
        std::fs::remove_file(project.entry_path(deleted)).expect("delete");
        let run = project.ok(&[event]);

        project.assert_linked(added, "check_address");
        project.assert_linked(reader, added);
        project.assert_linked(edited, "reserve_stock");
        assert!(!project.linked(edited, "cancel_order"), "{event}: old text");
        project.assert_unnamed(deleted);
        // Indexing has its own counts of code links, so only words about entries count.
        let said = run.combined().to_lowercase();
        assert!(
            !["entries", "entry", "knowledge", "warning"]
                .iter()
                .any(|word| said.contains(word)),
            "{event}: {}",
            run.report()
        );
        project.assert_rebuilt(event);
    }
}

#[test]
fn a_moved_entry_keeps_its_links() {
    let moving = "memory/tribal/moving";
    let own = "knowledge/spec/own";
    let holder = "knowledge/spec/holder";
    let naming = "knowledge/spec/naming";
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[
            (moving, memory("tribal", "Moving", AHEAD, "`cancel_order`")),
            (own, document("Own", "Money goes back.")),
            (holder, document("Holder", "Stock goes back.")),
            (naming, document("Naming", &format!("See {moving}."))),
        ],
    );
    project.accept(&format!(
        "{moving} relates-to {own} both return something.\n\
         {holder} references {moving} the stock follows this decision.\n"
    ));
    let held = project.text(holder);
    let named = project.text(naming);
    assert!(held.contains(moving), "{held}");

    let moved = project.adds(
        &["memory", "demote", moving, "--tier", "archived"],
        "memory/archived/",
    );

    for link in [
        format!("{moved} > {own} | relates-to, inferred, accepted"),
        format!("{holder} > {moved} | references, inferred, accepted"),
    ] {
        assert!(
            project.links().contains(&link),
            "{link}: {:#?}",
            project.links()
        );
    }
    for (entry, reason) in [
        (own, "both return something."),
        (holder, "the stock follows this decision."),
    ] {
        let line = project.neighbour_line(&moved, entry);
        assert!(line.contains(&format!("accepted: {reason}")), "{line}");
    }
    assert_eq!(project.text(holder), held.replace(moving, &moved));
    assert_eq!(project.text(naming), named);
    let line = project.neighbour_line(naming, moving);
    assert!(line.contains("no such entry"), "{line}");
    project.assert_unnamed(moving);
}

fn warned_once(stderr: &str) -> bool {
    let once = |id| {
        let warnings = stderr
            .lines()
            .filter(|line| line.starts_with("Warning: could not read ") && line.contains(id));
        warnings.count() == 1
    };
    once("knowledge/spec/broken")
        && (cfg!(not(unix)) || once("knowledge/spec/redname"))
        && !stderr.contains('\u{1b}')
}

fn break_entries(project: &Project) {
    let broken = project.entry_path("knowledge/spec/broken");
    write(&broken, b"\xff\xfe\x00 not text");
    // Windows refuses a control character in a file name.
    #[cfg(unix)]
    write(&project.entry_path("knowledge/spec/red\u{1b}name"), b"\xff");
}

#[test]
fn an_unreadable_entry_is_left_out_with_a_warning() {
    let edited = "knowledge/spec/edited";
    let broken = "knowledge/spec/broken";
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[(edited, document("Edited", "Nothing yet."))],
    );
    break_entries(&project);
    let mut unwarned = Vec::new();

    for (command, symbol) in [
        (&["sync"][..], "cancel_order"),
        (&["index"], "reserve_stock"),
        (&["knowledge", "rebuild"], "check_address"),
    ] {
        project.write_entry(edited, &document("Edited", &format!("`{symbol}`")));
        let before = files(&project.knowledge);
        let run = project.ok(command);
        if !warned_once(&run.stderr) {
            unwarned.push(format!("{command:?}: {}", run.report()));
        }
        assert!(
            !run.stdout.contains(broken),
            "{command:?}: {}",
            run.report()
        );
        project.assert_linked(edited, symbol);
        assert!(
            files(&project.knowledge) == before,
            "{command:?} changed a file"
        );
    }

    let packing = project.input("packing.md", "# Packing\n\nPack the order.\n");
    // The command itself fails its document count over a file it cannot parse.
    let run = project.run(&["knowledge", "ingest", "--file", &packing, "--ingest"]);
    assert!(run.stdout.contains("Wrote 1 document"), "{}", run.report());
    if !warned_once(&run.stderr) {
        unwarned.push(format!("ingest: {}", run.report()));
    }

    // A store without link state builds its links before the first answer.
    let older = || {
        let project = Project::older();
        break_entries(&project);
        project
    };
    for args in [
        &["impact", "release_stock"][..],
        &["knowledge", "related", "knowledge/spec/cancel-window"],
        &["knowledge", "suggest"],
    ] {
        let run = older().ok(args);
        if !warned_once(&run.stderr) {
            unwarned.push(format!("first {args:?}: {}", run.report()));
        }
        assert!(!run.stdout.contains(broken), "{args:?}: {}", run.report());
    }
    for (tool, arguments) in [
        ("explore", json!({"query": "release_stock"})),
        ("impact_analysis", json!({"name": "release_stock"})),
    ] {
        let project = older();
        Server::start(&project, &[]).call(tool, arguments);
        let log = std::fs::read_to_string(Server::log_path(&project)).expect("server log");
        if !warned_once(&log) {
            unwarned.push(format!("first {tool}: {log}"));
        }
    }
    #[cfg(unix)]
    {
        let locked = "knowledge/business-rule/sub/locked";
        let project = Project::new(
            &[("orders.py", ORDERS)],
            &[
                (edited, document("Edited", "`cancel_order`")),
                (locked, document("Locked", "`check_address`")),
            ],
        );
        let folder = project.knowledge.join("knowledge/business-rule");
        std::fs::create_dir(folder.join("empty")).expect("folder");
        let link = project.knowledge.join("knowledge/spec/linked");
        std::os::unix::fs::symlink(folder.join("empty"), link).expect("symlink");
        // Mode 644 lets the folder be listed and nothing in it be looked at.
        for (mode, hidden) in [
            (0o000, "knowledge/business-rule/"),
            (0o644, "knowledge/business-rule/sub/"),
        ] {
            let closed = Unlistable::new(&folder, mode);
            // A privileged runner is not restricted by the mode bits.
            if std::fs::metadata(folder.join("sub")).is_err() {
                project.write_entry(edited, &document("Edited", "`reserve_stock`"));
                // The second run has nothing new to see and warns all the same.
                for run in [project.ok(&["sync"]), project.ok(&["sync"])] {
                    for name in [hidden, "knowledge/spec/linked/"] {
                        let warning = format!(
                            "Warning: could not read {name}, the links of its entries are left out: "
                        );
                        let warnings = run.stderr.lines().filter(|l| l.starts_with(&warning));
                        if warnings.count() != 1 {
                            unwarned.push(format!("{mode:o} {name}: {}", run.report()));
                        }
                    }
                }
                project.assert_linked(edited, "reserve_stock");
                project.assert_unnamed(locked);
                drop(closed);
                let run = project.ok(&["sync"]);
                assert!(!run.stderr.contains("Warning"), "{}", run.report());
                project.assert_linked(locked, "check_address");
            }
        }
    }
    assert!(unwarned.is_empty(), "{}", unwarned.join("\n"));
}

/// A folder of a restricted mode until dropped, panic or not.
#[cfg(unix)]
struct Unlistable(PathBuf);

#[cfg(unix)]
impl Unlistable {
    fn new(folder: &Path, mode: u32) -> Unlistable {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).expect("chmod");
        Unlistable(folder.to_path_buf())
    }
}

#[cfg(unix)]
impl Drop for Unlistable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn a_failed_graph_update_loses_nothing() {
    let waits = "knowledge/spec/waits";
    let holder = "knowledge/spec/holder";
    let renamed = ["step_update", "step_sync", "step_index", "step_build"];
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[
            (
                waits,
                document("Waits", &format!("`{}`", renamed.join("`, `"))),
            ),
            (
                holder,
                document("Holder", &format!("`cancel_order`, see {waits}.")),
            ),
        ],
    );
    let before = project.links();
    Connection::open(project.db())
        .expect("open store")
        .execute_batch(
            "CREATE TRIGGER refused BEFORE INSERT ON knowledge_code_links
             BEGIN SELECT RAISE(ABORT, 'links refused'); END",
        )
        .expect("refuse links");

    let mut saved = Vec::new();
    for (args, folder) in [
        (
            &[
                "memory",
                "record",
                "decision",
                "Stock first",
                "--body",
                "Call `reserve_stock` first.",
            ][..],
            "memory/tribal/",
        ),
        (
            &[
                "knowledge",
                "add",
                "--title",
                "Refund rule",
                "--body",
                "Uses `cancel_order`.",
            ],
            "knowledge/",
        ),
    ] {
        let known = project.ids();
        let run = project.ok(args);
        assert!(
            run.stderr.contains(
                "Warning: the entry is saved, but its links could not be updated: links refused"
            ) && run.stderr.contains("`cairn sync` repairs them."),
            "{}",
            run.report()
        );
        let id = project.ids().difference(&known).next().cloned();
        saved.push(id.filter(|id| id.starts_with(folder)).expect("stored"));
    }
    let failed = project.run(&["memory", "forget", "memory/tribal/absent"]);
    assert!(!failed.ok(), "{}", failed.report());
    assert!(
        failed
            .stderr
            .contains("Warning: the links of entries could not be updated: links refused")
            && !failed.stderr.contains("the entry is saved"),
        "{}",
        failed.report()
    );

    let code_event = |event: &str, name: &str| {
        project.source(
            &format!("added/{name}_of.py"),
            &format!("def {name}():\n    return 1\n"),
        );
        let run = project.ok(&[event]);
        assert!(
            run.stderr.contains(
                "Warning: the index is updated, but the links of entries could not be updated: "
            ) && run.stderr.contains("The next `cairn sync` tries again."),
            "{event}: {}",
            run.report()
        );
        assert_eq!(project.symbols_named(name), 1, "{event}: code index lost");
    };
    code_event("update", renamed[0]);
    code_event("sync", renamed[1]);
    assert_eq!(project.links(), before);

    // A full build replaces the store and its trigger, so the folder lock refuses these two.
    let lock = cairn_store::swap::lock_file(&project.knowledge.join(".okf.lock"), Duration::ZERO)
        .expect("hold the folder lock");
    code_event("index", renamed[2]);
    code_event("build", renamed[3]);
    drop(lock);

    let run = project.ok(&["sync"]);
    assert!(!run.stderr.contains("Warning"), "{}", run.report());
    for name in renamed {
        project.assert_linked(waits, name);
    }
    project.assert_linked(&saved[0], "reserve_stock");
    project.assert_linked(&saved[1], "cancel_order");
    project.assert_rebuilt("a sync after failed updates");
}

#[test]
fn links_create_no_store_and_respect_read_only() {
    let bare = Project::unindexed(&[("orders.py", ORDERS)], &[]);
    bare.ok(&[
        "knowledge",
        "add",
        "--title",
        "Refund rule",
        "--body",
        "Uses `cancel_order`.",
    ]);
    assert!(bare.ids().contains("knowledge/spec/refund-rule"));
    let stores: Vec<String> = files(&bare.fixture.home)
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.contains(".kg"))
        .collect();
    assert!(stores.is_empty(), "{stores:?}");

    let edited = "knowledge/spec/edited";
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[
            (edited, document("Edited", "`cancel_order`")),
            ("knowledge/spec/other", document("Other", "`cancel_order`")),
        ],
    );
    project.write_entry(edited, &document("Edited", "`check_address`"));
    let before = project.store_bytes();

    let linked_to = |symbol: &str| {
        let run = project.read_only(&["impact", symbol, "--json"]);
        run.stdout.contains(edited)
    };
    assert!(linked_to("cancel_order"));
    assert!(!linked_to("check_address"));
    let run = project.read_only(&["knowledge", "related", edited]);
    assert!(
        run.ok() && run.stdout.contains("cancel_order") && !run.stdout.contains("check_address"),
        "{}",
        run.report()
    );
    let run = project.read_only(&["knowledge", "suggest"]);
    assert!(run.ok(), "{}", run.report());
    assert!(project.store_bytes() == before, "the store changed");
}

#[test]
fn an_older_store_builds_its_graph_by_itself() {
    let window = "knowledge/spec/cancel-window";
    let stock = "knowledge/business-rule/stock-first";
    let impact: &[&str] = &["impact", "release_stock"];
    let related: &[&str] = &["knowledge", "related", window];
    let suggest: &[&str] = &["knowledge", "suggest"];
    let record: &[&str] = &[
        "memory",
        "record",
        "decision",
        "Cancel early",
        "--body",
        "Call `cancel_order` early.",
    ];
    for (first, shows) in [
        (impact, stock),
        (related, "OrderBook.cancel_order"),
        (suggest, ""),
        (record, ""),
        (&["sync"], ""),
    ] {
        let project = Project::older();
        let run = project.ok(first);
        assert!(run.stdout.contains(shows), "{first:?}: {}", run.report());
        assert!(
            !run.combined().contains("cairn sync") && !run.stderr.contains("Warning"),
            "{first:?}: {}",
            run.report()
        );
        project.assert_linked(window, "OrderBook.cancel_order");
    }

    let explore = |project: &Project, more: &[(&str, &str)]| {
        Server::start(project, more).call("explore", json!({"query": "release_stock"}))
    };
    let answer = explore(&Project::older(), &[]);
    assert!(
        answer.contains("=== Knowledge (") && answer.contains(stock),
        "{answer}"
    );

    let project = Project::older();
    let before = project.store_bytes();
    let run = project.read_only(impact);
    assert!(
        run.ok() && !run.stdout.contains("Knowledge ("),
        "{}",
        run.report()
    );
    let answer = explore(&project, &[READ_ONLY]);
    assert!(!answer.contains("=== Knowledge"), "{answer}");
    for args in [related, suggest] {
        let run = project.read_only(args);
        assert_eq!(run.code, Some(1), "{args:?}: {}", run.report());
        assert!(
            run.stderr
                .contains("the links of this store are not built yet")
                && run.stderr.contains("cairn sync"),
            "{args:?}: {}",
            run.report()
        );
    }
    assert!(project.store_bytes() == before, "the store changed");
}

#[test]
fn links_of_an_older_cairn_are_kept_by_kind() {
    let policy = "knowledge/spec/refund-policy";
    let window = "knowledge/spec/cancel-window";
    let stock = "knowledge/business-rule/stock-first";
    let project = Project::older();
    let derived = || -> i64 {
        Connection::open(project.db())
            .expect("open store")
            .query_row(
                "SELECT COUNT(*) FROM knowledge_edges WHERE kind = 'derived'",
                [],
                |row| row.get(0),
            )
            .expect("count")
    };
    assert!(derived() > 0, "the recorded store holds links from tags");
    let texts = || [policy, window, stock].map(|id| project.text(id));
    let written = texts();
    // `stock-first` and `cancel-window` share nothing but a tag.
    let no_tag_link = || {
        assert_eq!(project.neighbour_lines(stock, window), [""; 0]);
        assert_eq!(project.neighbour_lines(window, stock), [""; 0]);
    };

    no_tag_link();
    project.ok(&["sync"]);
    no_tag_link();
    assert_eq!(derived(), 0);

    for (entry, neighbour, arrow, origin) in [
        (policy, window, "<->", "(accepted)"),
        (window, policy, "<->", "(accepted)"),
        (stock, policy, "->", "(declared)"),
        (policy, stock, "<-", "(declared)"),
    ] {
        let lines = project.neighbour_lines(entry, neighbour);
        assert!(
            lines.len() == 1
                && lines[0].trim_start().starts_with(arrow)
                && lines[0].ends_with(origin),
            "{neighbour} under {entry}: {lines:?}"
        );
    }
    assert_eq!(texts(), written);
}

#[test]
fn accepted_links_survive_a_new_import() {
    let rule = "knowledge/spec/rule";
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[(rule, document("Rule", "Money goes back."))],
    );
    let page = project.input("pages/cancel.md", "# Cancel\n\nThe first wording.\n");
    let packing = project.input("packing.md", "# Packing\n\nThe first wording of packing.\n");
    let import: &[&str] = &["knowledge", "import", &page];
    let ingest: &[&str] = &["knowledge", "ingest", "--file", &packing, "--ingest"];
    let by_title = |body| ["knowledge", "add", "--title", "Refund rule", "--body", body];
    let workflow: &[&str] = &[
        "knowledge",
        "workflow",
        "add",
        "--title",
        "Cancel an order",
        "--step",
        "Cancel::cancel it::cancel_order::orders.py",
        "--resource",
        "cancel_order",
    ];
    let added = by_title("The first wording.");
    let entries = [
        (import, "wiki/", "relates-to", "A later wording."),
        (&added, "knowledge/", "references", "A later wording."),
        (
            ingest,
            "knowledge/",
            "supersedes",
            "A later wording of packing.",
        ),
        (workflow, "knowledge/", "relates-to", "reserve_stock"),
    ]
    .map(|(args, folder, relation, later)| (project.adds(args, folder), relation, later));
    let reason = |id: &str| format!("the rule of {id}.");
    let answer: String = entries
        .iter()
        .map(|(id, relation, _)| format!("{id} {relation} {rule} {}\n", reason(id)))
        .collect();
    project.accept(&answer);
    for (id, _, later) in &entries {
        assert!(!project.text(id).contains(later), "{id} already new");
    }

    project.input("pages/cancel.md", "# Cancel\n\nA later wording.\n");
    project.input("packing.md", "# Packing\n\nA later wording of packing.\n");
    project.ok(import);
    project.ok(&by_title("A later wording."));
    project.ok(ingest);
    project.ok(&["knowledge", "workflow", "sync", "Cancel an order"]);
    project.ok(&["knowledge", "rebuild"]);

    for (id, relation, later) in &entries {
        let text = project.text(id);
        for part in [*later, "kind: inferred", rule, &reason(id)] {
            assert!(text.contains(part), "{id} lacks {part}: {text}");
        }
        let line = project.neighbour_line(id, rule);
        assert!(
            line.contains(relation) && line.contains(&format!("accepted: {}", reason(id))),
            "{id}: {line}"
        );
    }
}

#[test]
fn revisions_and_merged_memories_take_over_accepted_links() {
    let rule = "knowledge/spec/rule";
    let holder = "knowledge/spec/holder";
    let twins = ["memory/raw/twin-a", "memory/raw/twin-b"];
    let [twin_a, twin_b] = twins;
    let project = Project::new(
        &[("orders.py", ORDERS)],
        &[
            (rule, document("Rule", "Money goes back.")),
            (holder, document("Holder", "Stock goes back.")),
            (
                twin_a,
                memory("raw", "Twin note", AHEAD, "Ask about the card."),
            ),
            (
                twin_b,
                memory("raw", "Twin note", AHEAD, "Ask about the address."),
            ),
        ],
    );
    let record = |title: &str, body: &str| {
        project.adds(
            &["memory", "record", "decision", title, "--body", body],
            "memory/tribal/",
        )
    };
    let revised = record("Stock first", "Call `reserve_stock` before the refund.");
    let replaced = record("Gift wrap", "The buyer picks the paper in `check_address`.");
    let confirm = [
        "story",
        "Cancel an order",
        "--entry",
        "cancel_order",
        "--confirm",
    ];
    let flow = project.adds(&confirm, "memory/tribal/");
    project.accept(&format!(
        "{revised} relates-to {rule} the revised one.\n\
         {holder} references {revised} held by the other.\n\
         {replaced} supersedes {rule} the replaced one.\n\
         {holder} relates-to {replaced} held for the replaced one.\n\
         {flow} relates-to {rule} the flow of it.\n\
         {twin_a} relates-to {twin_b} they say the same.\n\
         {twin_a} relates-to {rule} both are about it.\n\
         {rule} relates-to {twin_b} both are about it.\n"
    ));

    let revision = project.adds(
        &[
            "memory",
            "evolve",
            &revised,
            "--body",
            "Use `reserve_stock` first.",
        ],
        "memory/tribal/",
    );
    let known = project.ids();
    Server::start(&project, &[]).call(
        "record_memory",
        json!({"type": "decision", "title": "Gift wrap, again",
               "body": "The shop picks the paper in `check_address`.", "supersedes": replaced}),
    );
    let new: Vec<String> = project.ids().difference(&known).cloned().collect();
    let [replacement] = <[String; 1]>::try_from(new).expect("one replacement");
    let again = project.adds(&confirm, "memory/tribal/");
    let merged = project.adds(&["memory", "consolidate"], "memory/tribal/");

    let expected = [
        (&revision, rule, "relates-to", "the revised one."),
        (&revision, holder, "references", "held by the other."),
        (&replacement, rule, "supersedes", "the replaced one."),
        (
            &replacement,
            holder,
            "relates-to",
            "held for the replaced one.",
        ),
        (&again, rule, "relates-to", "the flow of it."),
        (&merged, rule, "relates-to", "both are about it."),
    ];
    for rebuilt in [false, true] {
        if rebuilt {
            project.ok(&["knowledge", "rebuild"]);
        }
        for (new, neighbour, relation, reason) in expected {
            let lines = project.neighbour_lines(new, neighbour);
            let accepted = format!("accepted: {reason}");
            assert!(
                lines.len() == 1 && lines[0].contains(relation) && lines[0].contains(&accepted),
                "rebuilt {rebuilt}, {neighbour} under {new}: {lines:?}"
            );
        }
        let own = project
            .links()
            .into_iter()
            .filter(|link| link.starts_with(&format!("{merged} > ")) && link.ends_with("accepted"));
        assert_eq!(
            own.collect::<Vec<_>>(),
            [format!(
                "{merged} > {rule} | relates-to, inferred, accepted"
            )],
            "rebuilt {rebuilt}"
        );
    }
}
