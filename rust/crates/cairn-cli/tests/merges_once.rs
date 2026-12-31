//! One-time checks of the command merges against earlier builds.

mod common;
#[cfg(unix)]
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

#[cfg(unix)]
mod radius {
    use crate::common::{Fixture, binary_command, git};
    use std::path::{Path, PathBuf};
    use std::process::Output;

    fn run(binary: &Path, fx: &Fixture, args: &[&str]) -> Output {
        let no_env: &[(&str, &str)] = &[];
        binary_command(binary, &fx.home, Some(&fx.ws), no_env, args)
            .output()
            .expect("run cairn")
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

    fn edit(fx: &Fixture, old: &str, new: &str) {
        let path = fx.repo.join("mod.py");
        let source = std::fs::read_to_string(&path).expect("source");
        assert!(source.contains(old), "{source}");
        std::fs::write(&path, source.replace(old, new)).expect("change");
    }

    /// An indexed project kept aside, so that both builds start from the same files at one path.
    pub struct Project {
        fx: Fixture,
        kept: PathBuf,
    }

    impl Project {
        pub fn new(baseline: &Path, tag: &str, changed: bool) -> Project {
            let fx = Fixture::new(tag);
            fx.commit_call_chain();
            if changed {
                git(&fx.repo, &["switch", "-q", "-c", "change"]);
                edit(&fx, "return 1", "return 2");
                git(&fx.repo, &["commit", "-q", "-a", "-m", "change base"]);
            }
            let workspace = fx.ws.to_str().expect("utf8 ws");
            let index = ["index", "--workspace", workspace, "--db", &fx.db];
            let built = run(baseline, &fx, &index);
            assert!(built.status.success(), "{built:?}");
            if changed {
                edit(&fx, "return base()", "return base() + 1");
            }
            let kept = fx.home.join("kept");
            copy_tree(&fx.ws, &kept);
            Project { fx, kept }
        }

        /// What one build answers on a fresh copy, with the file it wrote.
        pub fn answer(&self, binary: &Path, command: &[&str], options: &[&str]) -> Answer {
            std::fs::remove_dir_all(&self.fx.ws).expect("remove the last copy");
            copy_tree(&self.kept, &self.fx.ws);
            let args = [command, &["--db", &self.fx.db], options].concat();
            let out = run(binary, &self.fx, &args);
            Answer {
                code: out.status.code(),
                stdout: String::from_utf8(out.stdout).expect("utf8 stdout"),
                stderr: String::from_utf8(out.stderr).expect("utf8 stderr"),
                written: std::fs::read(self.fx.ws.join("radius.out")).ok(),
            }
        }
    }

    #[derive(Debug, PartialEq)]
    pub struct Answer {
        code: Option<i32>,
        pub stdout: String,
        pub stderr: String,
        written: Option<Vec<u8>>,
    }
}

#[cfg(unix)]
#[test]
#[ignore = "one-time check of the command merges"]
fn impact_diff_equals_blast_byte_for_byte() {
    use common::{BASELINE, baseline_binary};
    use radius::Project;
    use std::path::Path;

    let baseline = baseline_binary(BASELINE);
    let current = Path::new(env!("CARGO_BIN_EXE_cairn"));
    let changed = Project::new(&baseline, "blast-changed", true);
    let unchanged = Project::new(&baseline, "blast-unchanged", false);
    let cases: [&[&str]; 14] = [
        &[],
        &["--format", "text"],
        &["--format", "markdown"],
        &["--format", "mermaid"],
        &["--format", "json"],
        &["--base", "main"],
        &["--base", "main", "--format", "json"],
        &["--base", "no-such-ref"],
        &["--output", "radius.out"],
        &["--format", "json", "--output", "radius.out"],
        &["--refresh"],
        &["--refresh", "--format", "json"],
        &["--no-refresh"],
        &["--no-refresh", "--format", "markdown"],
    ];
    for project in [&changed, &unchanged] {
        for options in cases {
            let mut before = project.answer(&baseline, &["blast"], options);
            before.stderr = before.stderr.replace("cairn update", "cairn sync");
            let after = project.answer(current, &["impact", "--diff"], options);
            assert_eq!(after, before, "{options:?}");
        }
    }
    let radius = changed.answer(current, &["impact", "--diff"], &["--base", "main"]);
    assert!(radius.stdout.contains("mid"), "{radius:?}");
}

/// The old forms and what the change log says to type instead.
const OLD_FORMS: [(&str, &str); 9] = [
    ("`cairn build`", "`cairn index`"),
    ("`cairn build --staging`", "`cairn index`"),
    ("`cairn stats`", "`cairn status --details`"),
    ("`cairn blast`", "`cairn impact --diff`"),
    ("`cairn wiki import PATH`", "`cairn knowledge import PATH`"),
    ("`cairn wiki show ID`", "`cairn knowledge show ID`"),
    ("`cairn wiki remove ID`", "`cairn knowledge remove ID`"),
    ("`cairn wiki`", "`cairn knowledge`"),
    (
        "`cairn knowledge ingest`",
        "`cairn knowledge import --staged`",
    ),
];

#[test]
#[ignore = "one-time check of the command merges"]
fn changelog_tells_users_what_to_do() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).expect("change log");
    let entry = changelog
        .split("\n## [")
        .find(|entry| entry.contains("`cairn stats`") && entry.contains("`cairn status --details`"))
        .expect("an entry announces the merged commands");

    let rows: Vec<Vec<&str>> = entry
        .lines()
        .filter_map(|line| line.trim().strip_prefix('|'))
        .map(|row| row.split('|').map(str::trim).collect())
        .collect();
    for (old, new) in OLD_FORMS {
        let listed = rows
            .iter()
            .any(|cells| cells.len() > 1 && cells[0].starts_with(old) && cells[1].starts_with(new));
        assert!(listed, "no table row from {old} to {new}");
    }

    let text = entry.split_whitespace().collect::<Vec<_>>().join(" ");
    for note in [
        "`cairn update` still works",
        "will be removed",
        "`cairn hooks install` rewrites",
        "`cairn install-agents --refresh` updates",
        "`cairn sync` now archives stale memories",
    ] {
        assert!(text.contains(note), "the entry does not say {note:?}");
    }
}

#[cfg(unix)]
#[test]
#[ignore = "one-time check of the command merges"]
fn saved_results_change_only_where_listed() {
    use common::BASELINE;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    const CASES: &str = "rust/golden/cli/cases.json";
    let renamed = [
        ("sync", "sync --no-decay"),
        (
            "sync --workspace <WORKSPACE>",
            "sync --workspace <WORKSPACE> --no-decay",
        ),
        ("blast", "impact --diff"),
        ("blast --format markdown", "impact --diff --format markdown"),
        ("blast --format mermaid", "impact --diff --format mermaid"),
        ("blast --format json", "impact --diff --format json"),
        (
            "blast --base origin/main",
            "impact --diff --base origin/main",
        ),
        (
            "knowledge ingest --dir <STORE_HOME>/fed",
            "knowledge import --staged --dir <STORE_HOME>/fed",
        ),
        (
            "knowledge ingest --dir <STORE_HOME>/fed --ingest",
            "knowledge import --staged --dir <STORE_HOME>/fed --ingest",
        ),
    ];
    let gone = ["blast --help", "wiki --help"];
    let changed = [
        "--help",
        "impact --help",
        "status --help",
        "sync --help",
        "knowledge --help",
        "status",
        "status --knowledge <STORE_HOME>/empty-knowledge",
        "report --db <STORE_HOME>/missing.kg",
        "blast --fuzzy",
        "review --pre-submit --help",
    ];
    let new = [
        "status --details",
        "impact",
        "build",
        "stats",
        "blast",
        "wiki",
        "wiki import",
        "wiki show",
        "wiki remove",
        "knowledge ingest",
    ];

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("UTF-8 from git")
    };
    let cases = |text: &str| -> BTreeMap<String, Value> {
        let payload: Value = serde_json::from_str(text).expect("saved cases");
        let list = payload["cases"].as_array().expect("case list");
        let by_label: BTreeMap<String, Value> = list
            .iter()
            .map(|case| {
                let label = case["label"].as_str().expect("label").to_string();
                (label, case.clone())
            })
            .collect();
        assert_eq!(by_label.len(), list.len(), "two cases share a label");
        by_label
    };

    let mut before = cases(&git(&["show", &format!("{BASELINE}:{CASES}")]));
    let after = cases(&std::fs::read_to_string(root.join(CASES)).expect("saved cases"));
    // All old labels leave before any new one arrives: a new case reuses the label "blast".
    let moved: Vec<(&str, Value)> = renamed
        .into_iter()
        .map(|(old, label)| {
            let mut case = before
                .remove(old)
                .unwrap_or_else(|| panic!("no case {old}"));
            case["label"] = label.into();
            (label, case)
        })
        .collect();
    before.extend(
        moved
            .into_iter()
            .map(|(label, case)| (label.to_string(), case)),
    );

    let labels = |names: &[&str]| -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    };
    let missing: BTreeSet<String> = before
        .keys()
        .filter(|label| !after.contains_key(*label))
        .cloned()
        .collect();
    let added: BTreeSet<String> = after
        .keys()
        .filter(|label| !before.contains_key(*label))
        .cloned()
        .collect();
    let differing: BTreeSet<String> = before
        .iter()
        .filter(|(label, case)| after.get(*label).is_some_and(|now| now != *case))
        .map(|(label, _)| label.clone())
        .collect();
    assert_eq!(missing, labels(&gone), "gone");
    assert_eq!(added, labels(&new), "new");
    assert_eq!(differing, labels(&changed), "changed");

    let saved = [
        "rust/golden",
        "rust/crates/cairn-cli/tests/fixtures/knowledge-graph/answers",
        "rust/crates/cairn-cli/tests/fixtures/removals/answers",
        "tests/fixtures/nestjs-baseline/commands",
    ];
    let tracked = [
        &["diff", "--no-renames", "--name-status", BASELINE, "--"][..],
        &saved,
    ]
    .concat();
    let untracked = [
        &["ls-files", "--others", "--exclude-standard", "--"][..],
        &saved,
    ]
    .concat();
    let files = git(&tracked) + &git(&untracked);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        [
            "M\trust/golden/bench/search/README.md",
            "M\trust/golden/cli/cases.json",
        ],
    );
}

/// The release users have installed.
#[cfg(unix)]
const PUBLISHED: &str = "74209c94af58875e8e65ee475c63b6b7eb4dca69";

#[cfg(unix)]
mod upgrade {
    use crate::common::binary_command;
    use crate::mcp;
    use regex::Regex;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};
    use std::net::{SocketAddr, TcpListener};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::time::{Duration, Instant};

    pub struct Project {
        pub home: PathBuf,
        pub ws: PathBuf,
    }

    impl Project {
        pub fn new(root: &Path, name: &str) -> Project {
            let project = Project {
                home: root.join(name).join("home"),
                ws: root.join(name).join("shop"),
            };
            for folder in [
                "home/.claude",
                "shop/.claude",
                "shop/.cursor",
                "shop/api/.git",
                "shop/docs",
            ] {
                std::fs::create_dir_all(root.join(name).join(folder)).expect("folder");
            }
            project.write(
                "api/pay.py",
                "def settle_refund(order):\n    return order\n\n\n\
                 def close_order(order):\n    return settle_refund(order)\n",
            );
            project.write(
                "docs/orders.md",
                "# Order intake\n\nA zebrafish order is settled by `settle_refund` in `api/pay.py`.\n",
            );
            project
        }

        pub fn write(&self, rel: &str, text: &str) {
            let path = self.ws.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            std::fs::write(path, text).expect("write");
        }

        pub fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.ws.join(rel)).expect("read")
        }

        fn command(&self, binary: &Path, args: &[&str]) -> Command {
            // Keeps any installed cairn and agent client of this machine out of reach.
            let env = [("PATH", "/usr/bin:/bin")];
            binary_command(binary, &self.home, Some(&self.ws), &env, args)
        }

        pub fn run(&self, binary: &Path, args: &[&str]) -> Output {
            self.command(binary, args)
                .stdin(Stdio::null())
                .output()
                .expect("run cairn")
        }

        pub fn succeed(&self, binary: &Path, args: &[&str]) -> String {
            let out = self.run(binary, args);
            let text = [out.stdout, out.stderr].concat();
            let text = String::from_utf8(text).expect("utf8 output");
            assert!(out.status.success(), "{args:?}: {}\n{text}", out.status);
            let lower = text.to_lowercase();
            for asked in ["migrat", "re-index", "run 'cairn index'"] {
                assert!(
                    !lower.contains(asked),
                    "{args:?} asks for {asked:?}:\n{text}"
                );
            }
            text
        }

        pub fn store(&self) -> PathBuf {
            std::fs::read_dir(&self.home)
                .expect("home")
                .map(|item| item.expect("home item").path())
                .find(|path| path.join(".kg").is_file())
                .expect("a central store")
        }

        fn db(&self) -> PathBuf {
            self.store().join(".kg")
        }

        pub fn schema(&self) -> BTreeMap<String, Vec<String>> {
            let conn = rusqlite::Connection::open(self.db()).expect("open store");
            let mut statement = conn
                .prepare(
                    "SELECT m.name, p.name || ' ' || p.type FROM sqlite_master m \
                     JOIN pragma_table_info(m.name) p WHERE m.type = 'table' \
                     ORDER BY m.name, p.cid",
                )
                .expect("schema query");
            let columns = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .expect("schema");
            let mut tables = BTreeMap::<String, Vec<String>>::new();
            for column in columns {
                let (table, column): (String, String) = column.expect("column");
                tables.entry(table).or_default().push(column);
            }
            tables
        }

        pub fn tools(&self, binary: &Path) -> BTreeMap<String, Value> {
            let free = TcpListener::bind("127.0.0.1:0").expect("free port");
            let address: SocketAddr = free.local_addr().expect("address");
            drop(free);
            let db = self.db();
            let port = address.port().to_string();
            let args = [
                "serve",
                "run",
                "--allow-writes",
                "--db",
                db.to_str().expect("utf8 db"),
                "--port",
                &port,
            ];
            // A home without the API key `init` wrote, so the client needs none.
            let home = self.home.with_file_name("serve-home");
            std::fs::create_dir_all(&home).expect("serve home");
            let no_env: &[(&str, &str)] = &[];
            let mut command = binary_command(binary, &home, Some(&self.ws), no_env, &args);
            command.stdout(Stdio::null()).stderr(Stdio::null());
            let mut server = Server(command.spawn().expect("start the server"));
            let started = Instant::now();
            while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
                let exited = server.0.try_wait().expect("server state");
                assert!(exited.is_none(), "the server exited: {exited:?}");
                assert!(started.elapsed() < Duration::from_secs(30), "no server");
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut client = mcp::McpClient::connect(address).expect("client");
            client.initialize();
            client
                .list_tools_raw()
                .into_iter()
                .map(|mut tool| {
                    drop_descriptions(&mut tool);
                    let name = tool["name"].as_str().expect("tool name").to_string();
                    (name, tool["inputSchema"].take())
                })
                .collect()
        }
    }

    struct Server(Child);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Removes description texts; a parameter of that name, an object, stays.
    fn drop_descriptions(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.retain(|key, below| key != "description" || !below.is_string());
                map.values_mut().for_each(drop_descriptions);
            }
            Value::Array(items) => items.iter_mut().for_each(drop_descriptions),
            _ => {}
        }
    }

    pub fn files_below(folder: &Path) -> BTreeSet<PathBuf> {
        let mut found = BTreeSet::new();
        let mut pending = vec![folder.to_path_buf()];
        while let Some(next) = pending.pop() {
            for item in std::fs::read_dir(next).expect("folder") {
                let path = item.expect("item").path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    let rel = path.strip_prefix(folder).expect("below the folder");
                    found.insert(rel.to_path_buf());
                }
            }
        }
        found
    }

    fn command_lines(text: &str) -> Vec<String> {
        let command = Regex::new(r#"\bcairn +([a-z][^`"|;&#<>()\[\]\\]*)"#).expect("pattern");
        let span = Regex::new(r#"`([^`]+)`|"command": *"([^"]+)""#).expect("pattern");
        let mut fenced = false;
        let mut lines = Vec::new();
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            let code: Vec<&str> = if fenced {
                vec![line]
            } else {
                span.captures_iter(line)
                    .filter_map(|found| found.get(1).or_else(|| found.get(2)))
                    .map(|found| found.as_str())
                    .collect()
            };
            for part in code {
                lines.extend(
                    command
                        .captures_iter(part)
                        .map(|found| found[1].trim().to_string()),
                );
            }
        }
        lines
    }

    pub fn check_named_commands(
        project: &Project,
        binary: &Path,
        files: &[(String, String)],
    ) -> BTreeSet<String> {
        let word = Regex::new("^[a-z][a-z-]*$").expect("pattern");
        let flag = Regex::new("--[a-z][a-z-]*").expect("pattern");
        let removed = |out: &Output| {
            let stderr = String::from_utf8_lossy(&out.stderr);
            out.status.code() == Some(2)
                && stderr.starts_with("Error: ")
                && stderr.contains("was removed; ")
        };
        let mut named = BTreeSet::new();
        let mut broken = Vec::new();
        for (file, text) in files {
            for line in command_lines(text) {
                let mut words = line.split_whitespace().take_while(|one| word.is_match(one));
                let Some(first) = words.next() else {
                    continue;
                };
                let mut path = vec![first];
                let mut help = project.run(binary, &[first, "--help"]);
                let group = String::from_utf8_lossy(&help.stdout).contains("\nCommands:\n");
                if let Some(second) = words.next().filter(|_| group) {
                    path.push(second);
                    help = project.run(binary, &[first, second, "--help"]);
                }
                let name = path.join(" ");
                if removed(&help) {
                    named.insert(name);
                    continue;
                }
                if !help.status.success() {
                    broken.push(format!("{file}: cairn {line}: {help:?}"));
                    continue;
                }
                let help = String::from_utf8_lossy(&help.stdout).into_owned();
                for option in flag.find_iter(&line).map(|found| found.as_str()) {
                    let listed = flag.find_iter(&help).any(|one| one.as_str() == option);
                    let args = [path.as_slice(), &[option]].concat();
                    if !listed && !removed(&project.run(binary, &args)) {
                        broken.push(format!("{file}: cairn {line}: no option {option}"));
                    }
                }
                // Hooks run unattended, so these run for real.
                if name == "hooks run" {
                    let args: Vec<&str> = line.split_whitespace().collect();
                    let out = project.run(binary, &args);
                    if !out.status.success() {
                        broken.push(format!("{file}: cairn {line}: {out:?}"));
                    }
                }
                named.insert(name);
            }
        }
        assert!(broken.is_empty(), "{}", broken.join("\n"));
        named
    }
}

#[cfg(unix)]
#[test]
#[ignore = "one-time check of the command merges"]
fn published_release_and_this_version_share_one_store() {
    use common::{BASELINE, Fixture, baseline_binary};
    use std::path::Path;
    use upgrade::{Project, check_named_commands, files_below};

    let published = baseline_binary(PUBLISHED);
    let baseline = baseline_binary(BASELINE);
    let current = Path::new(env!("CARGO_BIN_EXE_cairn"));
    let root = Fixture::new("upgrade");
    let project = Project::new(&root.home, "shared");
    let docs = project.ws.join("docs");
    let docs = docs.to_str().expect("utf8 docs");

    project.succeed(&published, &["init"]);
    project.succeed(
        &published,
        &[
            "install-agents",
            "--client",
            "claude",
            "--client",
            "cursor",
            "--scope",
            "workspace",
        ],
    );
    project.succeed(&published, &["wiki", "import", docs]);
    project.succeed(
        &published,
        &[
            "knowledge",
            "add",
            "--title",
            "Refund rule",
            "--body",
            "A platypus refund calls `settle_refund` in `api/pay.py`.",
            "--type",
            "business-rule",
        ],
    );
    project.succeed(
        &published,
        &[
            "memory",
            "record",
            "decision",
            "Keep refunds small",
            "--body",
            "`close_order` only calls `settle_refund`.",
            "--resource",
            "api/pay.py",
        ],
    );
    project.succeed(
        &published,
        &[
            "story",
            "Close an order",
            "--entry",
            "close_order",
            "--confirm",
        ],
    );
    let agent_files: Vec<(String, String)> = files_below(&project.ws)
        .into_iter()
        .filter(|path| !path.starts_with("api") && !path.starts_with("docs"))
        .map(|path| {
            let path = path.to_str().expect("utf8 path").to_string();
            // Hook entries spell the installed program's path, which the upgrade replaces.
            let installed = format!("'{}'", published.display());
            let text = project.read(&path).replace(&installed, "cairn");
            (path, text)
        })
        .collect();
    let knowledge = project.store().join(".knowledge");
    let written = files_below(&knowledge);

    let status = project.succeed(current, &["status"]);
    assert!(status.contains("symbols"), "{status}");
    let void = "\n\ndef void_order(order):\n    return settle_refund(order)\n";
    project.write("api/pay.py", &(project.read("api/pay.py") + void));
    let synced = project.succeed(current, &["sync"]);
    assert!(synced.contains("1 reindexed"), "{synced}");
    let impact = project.succeed(current, &["impact", "settle_refund"]);
    assert!(impact.contains("void_order"), "{impact}");
    let found = |binary: &Path, query: &str, expected: &str| {
        let hits = project.succeed(binary, &["search", query]);
        assert!(hits.contains(expected), "search {query}: {hits}");
    };
    found(current, "settle_refund", "api/pay.py");
    found(current, "zebrafish", "wiki/documents/orders");
    found(current, "platypus", "knowledge/business-rule/refund-rule");
    found(current, "Close an order", "path-close-an-order");
    let listed = project.succeed(current, &["knowledge", "list"]);
    for id in [
        "knowledge/business-rule/refund-rule",
        "wiki/documents/orders",
    ] {
        assert!(listed.contains(id), "{id}: {listed}");
    }

    let named = check_named_commands(&project, current, &agent_files);
    println!("commands of the old agent files: {named:?}");
    for old in [
        "build", "stats", "update", "compass", "wiki", "impact", "hooks",
    ] {
        assert!(
            named.iter().any(|name| name.split(' ').next() == Some(old)),
            "no {old} among {named:?}"
        );
    }

    project.succeed(current, &["index"]);
    project.succeed(current, &["sync"]);
    project.write(
        "docs/shipping.md",
        "# Shipping\n\nA narwhal parcel leaves after `close_order` in `api/pay.py`.\n",
    );
    project.succeed(current, &["knowledge", "import", docs]);
    let renamed: Vec<_> = written
        .difference(&files_below(&knowledge))
        .cloned()
        .collect();
    assert!(renamed.is_empty(), "no longer there: {renamed:?}");
    let upgraded = project.schema();

    project.succeed(&published, &["status"]);
    let refund = "\n\ndef log_refund(order):\n    return settle_refund(order)\n";
    project.write("api/pay.py", &(project.read("api/pay.py") + refund));
    project.succeed(&published, &["sync"]);
    let impact = project.succeed(&published, &["impact", "settle_refund"]);
    assert!(impact.contains("log_refund"), "{impact}");
    for _ in 0..2 {
        found(&published, "settle_refund", "api/pay.py");
        found(&published, "zebrafish", "wiki/documents/orders");
        found(&published, "narwhal", "wiki/documents/shipping");
        found(
            &published,
            "platypus",
            "knowledge/business-rule/refund-rule",
        );
        project.succeed(&published, &["index"]);
    }

    let fresh = Project::new(&root.home, "baseline");
    fresh.succeed(&baseline, &["init"]);
    let fresh_docs = fresh.ws.join("docs");
    let fresh_docs = fresh_docs.to_str().expect("utf8 docs");
    fresh.succeed(&baseline, &["wiki", "import", fresh_docs]);
    assert_eq!(upgraded, fresh.schema(), "the tables of the Baseline");
    assert_eq!(
        project.tools(current),
        project.tools(&baseline),
        "the MCP tools of the Baseline"
    );

    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let pages = "rust/crates/cairn-cli/src/dashboard/mod.rs";
    let before = std::process::Command::new("git")
        .args(["show", &format!("{BASELINE}:{pages}")])
        .current_dir(&repository)
        .output()
        .expect("git");
    assert!(before.status.success(), "{before:?}");
    let route = regex::Regex::new(r#"\.route\("([^"]+)""#).expect("pattern");
    let routes = |text: &str| -> Vec<String> {
        let found = route.captures_iter(text);
        found.map(|found| found[1].to_string()).collect()
    };
    let now = std::fs::read_to_string(repository.join(pages)).expect("dashboard routes");
    let before = routes(&String::from_utf8(before.stdout).expect("UTF-8 from git"));
    assert!(before.len() > 20, "{before:?}");
    assert_eq!(routes(&now), before, "the dashboard addresses");
}
