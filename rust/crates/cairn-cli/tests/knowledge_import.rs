//! The forms of `knowledge import`, and the knowledge folder every command uses.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, Run, cairn_command, run_cairn};
use regex::{Captures, Regex};
use serde_json::{Value, json};

/// The version that made the recorded answers.
const RECORDED_BY: &str = "cairn/0.28.0";

fn baseline() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-graph")
}

fn answers(name: &str) -> Value {
    let text = std::fs::read_to_string(baseline().join("answers").join(name)).expect("answers");
    serde_json::from_str(&text).expect("recorded json")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("recorded folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    std::fs::write(path, text).expect("write");
}

/// Every file below a folder by its relative path; empty when there is no folder.
fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten() {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(folder).expect("below the folder");
                let bytes = std::fs::read(&path).expect("read");
                found.insert(name.to_string_lossy().replace('\\', "/"), bytes);
            }
        }
    }
    found
}

fn utf8(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

/// The store `index` made under the Cairn home.
fn central_store(home: &Path) -> PathBuf {
    std::fs::read_dir(home)
        .expect("home")
        .map(|entry| entry.expect("entry").path().join(".kg"))
        .find(|db| db.is_file())
        .expect("a registered store")
}

/// The first column of every row.
fn column(db: &Path, sql: &str) -> Vec<String> {
    let conn = rusqlite::Connection::open(db).expect("open store");
    let mut statement = conn.prepare(sql).expect("prepare");
    statement
        .query_map([], |row| row.get(0))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect()
}

/// An indexed copy of the Baseline project, laid out as the answers were recorded.
struct Project {
    fx: DocFixture,
}

impl Project {
    fn new(tag: &str) -> Project {
        let fx = DocFixture::new(tag);
        copy_tree(&baseline().join("project"), &fx.ws.join("repo"));
        std::fs::create_dir(fx.ws.join("repo/.git")).expect("repository marker");
        copy_tree(&baseline().join("docs"), &fx.docs);
        let project = Project { fx };
        let index = project.run(&["index", "--workspace", utf8(&project.fx.ws)]);
        assert!(index.ok(), "{}", index.report());
        project
    }

    fn knowledge(&self) -> PathBuf {
        self.fx.ws.join(".knowledge")
    }

    fn run(&self, args: &[&str]) -> Run {
        let knowledge = self.knowledge();
        let env = [("CAIRN_KNOWLEDGE", utf8(&knowledge)), ("COLUMNS", "300")];
        self.fx.run(&env, args)
    }

    fn ok(&self, args: &[&str]) -> String {
        let run = self.run(args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    }

    fn masked(&self, text: &str) -> String {
        let time = Regex::new(r"\d{4}-\d{2}-\d{2}T[0-9:.]+(Z|\+00:00)?").expect("pattern");
        let below_workspace = Regex::new(r#"<DIR>[^\s'"]*"#).expect("pattern");
        let workspace = utf8(&self.fx.ws);
        // A JSON file holds the separators of a Windows path doubled.
        let text = text
            .replace(&workspace.replace('\\', r"\\"), "<DIR>")
            .replace(workspace, "<DIR>");
        let text = below_workspace.replace_all(&text, |path: &Captures| {
            path[0].replace(r"\\", "/").replace('\\', "/")
        });
        let current = concat!("cairn/", env!("CARGO_PKG_VERSION"));
        time.replace_all(&text, "<TIME>")
            .replace(current, RECORDED_BY)
    }

    fn snapshot(&self, folder: &Path) -> Value {
        files(folder)
            .into_iter()
            .filter(|(path, _)| !path.ends_with(".okf.lock") && !path.ends_with("log.md"))
            .map(|(path, bytes)| {
                let content = self.masked(&String::from_utf8_lossy(&bytes));
                json!({"path": path, "content": content})
            })
            .collect()
    }

    fn passages(&self) -> Value {
        let rows = column(
            &central_store(&self.fx.home),
            "SELECT json_object('doc_id', doc_id, 'passage_index', passage_index, 'model', model, \
             'dim', dim, 'split_ver', split_ver, 'vec', hex(vec)) \
             FROM document_embeddings ORDER BY doc_id, passage_index, model",
        );
        rows.iter()
            .map(|row| serde_json::from_str::<Value>(row).expect("row"))
            .collect()
    }

    /// Runs a recorded case as `command` and returns the run with the recorded output.
    fn replay(&self, case: &Value, command: &[&str], added: &[&str]) -> (Run, String, String) {
        let recorded: Vec<String> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|arg| {
                let arg = arg.as_str().expect("arg");
                arg.replace("<DIR>", utf8(&self.fx.ws))
            })
            .collect();
        let mut args = command.to_vec();
        args.extend(recorded.iter().skip(2).map(String::as_str));
        args.extend_from_slice(added);
        let run = self.run(&args);
        assert_eq!(
            run.code.map(i64::from),
            case["exit"].as_i64(),
            "{args:?}: {}",
            run.report()
        );
        let expected = |key: &str| case[key].as_str().expect("recorded text").to_string();
        (run, expected("stdout"), expected("stderr"))
    }

    fn assert_replay(&self, case: &Value, command: &[&str], added: &[&str]) {
        let (run, stdout, stderr) = self.replay(case, command, added);
        assert_eq!(self.masked(&run.stdout), stdout, "{command:?} {added:?}");
        assert_eq!(self.masked(&run.stderr), stderr, "{command:?} {added:?}");
    }
}

fn state<'a>(answers: &'a Value, after: &str) -> &'a Value {
    answers["states"]
        .as_array()
        .expect("states")
        .iter()
        .find(|state| state["after"] == after)
        .unwrap_or_else(|| panic!("no recorded state {after}"))
}

#[test]
fn one_import_equals_the_old_document_import() {
    let recorded = answers("import-pages.json");
    let cases = &recorded["cases"];
    let assert_left = |project: &Project, after: &str| {
        let left = state(&recorded, after);
        let pages = project.snapshot(&project.knowledge());
        assert_eq!(pages, left["files"], "{after}");
        assert_eq!(project.passages(), left["document_embeddings"], "{after}");
    };
    for command in [["knowledge", "import"], ["wiki", "import"]] {
        let project = Project::new("import-pages");
        for (case, after) in ["dry-run", "first", "again"].into_iter().enumerate() {
            project.assert_replay(&cases[case], &command, &[]);
            assert_left(&project, after);
        }
        std::fs::create_dir(project.fx.ws.join("nothing")).expect("empty folder");
        project.assert_replay(&cases[3], &command, &[]);
        project.assert_replay(&cases[4], &command, &[]);

        let project = Project::new("import-unredacted");
        project.assert_replay(&cases[5], &command, &[]);
        assert_left(&project, "no-redact");
    }
}

fn typed_import_keeps_its_results() {
    let recorded = answers("import-typed.json");
    let cases = &recorded["cases"];
    let command = ["knowledge", "import"];
    let assert_left = |project: &Project, after: &str| {
        let written = project.snapshot(&project.knowledge());
        assert_eq!(written, state(&recorded, after)["files"], "{after}");
    };

    let project = Project::new("import-typed");
    project.assert_replay(&cases[0], &command, &["--type", "spec"]);
    assert_left(&project, "defaults");
    project.assert_replay(&cases[1], &command, &["--tags", ""]);
    assert_left(&project, "again");
    project.assert_replay(&cases[1], &command, &["--affects", ""]);
    assert_left(&project, "again");
    project.assert_replay(&cases[2], &command, &["--type", "spec"]);

    let project = Project::new("import-typed-options");
    project.assert_replay(&cases[3], &command, &[]);
    assert_left(&project, "type-tags-affects");
}

fn staged_import_keeps_its_results() {
    let recorded = answers("ingest.json");
    let counts = Regex::new(r"(index_edges|index_doc_refs): \d+").expect("pattern");
    let mut cases = recorded["cases"].as_array().expect("cases").iter();
    let names = [
        "dir",
        "include-drafts",
        "file",
        "repo",
        "outbox",
        "ingest",
        "ingest-drafts",
        "nothing",
    ];
    for name in names {
        let runs = if name == "ingest" { 2 } else { 1 };
        let group: Vec<&Value> = cases.by_ref().take(runs).collect();
        for command in [
            &["knowledge", "import", "--staged"][..],
            &["knowledge", "ingest"],
        ] {
            let project = Project::new("import-staged");
            let typed = project.fx.docs.join("typed");
            copy_tree(&typed, &project.fx.ws.join("shelf/docs"));
            for (run_number, case) in group.iter().enumerate() {
                let (run, stdout, stderr) = project.replay(case, command, &[]);
                let mask = |text: &str| counts.replace_all(text, "$1: N").into_owned();
                assert_eq!(mask(&project.masked(&run.stdout)), mask(&stdout), "{name}");
                let stderr = if command.len() == 3 {
                    stderr.replace(
                        "knowledge ingest [OPTIONS]",
                        "knowledge import [OPTIONS] [PATH]",
                    )
                } else {
                    stderr
                };
                assert_eq!(project.masked(&run.stderr), stderr, "{name}");

                let after = if run_number == 0 {
                    name
                } else {
                    "ingest-again"
                };
                let written = project.snapshot(&project.knowledge());
                assert_eq!(written, state(&recorded, after)["files"], "{after}");
                if run_number == 0 {
                    let outboxes = state(&recorded, &format!("{name} outbox"));
                    let default = project.fx.ws.join(".cairn/ingest-outbox");
                    let named = project.fx.ws.join("outbox");
                    assert_eq!(
                        project.snapshot(&default),
                        outboxes["default_outbox"],
                        "{name}"
                    );
                    assert_eq!(project.snapshot(&named), outboxes["named_outbox"], "{name}");
                }
            }
        }
    }
    assert!(cases.next().is_none(), "a recorded case was not replayed");
}

fn mixed_forms_are_refused() {
    let project = Project::new("import-mixed");
    let cases: [(&[&str], [&str; 2]); 6] = [
        (
            &["docs/typed", "--dry-run", "--type", "spec"],
            ["--dry-run", "--type"],
        ),
        (
            &["docs/typed", "--no-redact", "--tags", "a"],
            ["--no-redact", "--tags"],
        ),
        (
            &["--staged", "--dir", "docs/typed", "--dry-run"],
            ["--staged", "--dry-run"],
        ),
        (
            &["--staged", "--dir", "docs/typed", "--affects", "r"],
            ["--staged", "--affects"],
        ),
        (&["--ingest", "--type", "spec"], ["--ingest", "--type"]),
        (&["docs/typed", "--staged"], ["PATH", "--staged"]),
    ];
    for (options, named) in cases {
        let run = project.run(&[&["knowledge", "import"], options].concat());
        assert_eq!(run.code, Some(2), "{options:?}: {}", run.report());
        for name in named {
            assert!(run.stderr.contains(name), "{options:?}: {}", run.stderr);
        }
    }
    assert!(files(&project.knowledge()).is_empty());
    assert!(!project.fx.ws.join(".cairn").exists());
}

#[test]
fn typed_and_staged_import_keep_their_results() {
    typed_import_keeps_its_results();
    staged_import_keeps_its_results();
    mixed_forms_are_refused();
}

/// The frontmatter and the body of a stored document.
fn stored(project: &Project, id: &str) -> (String, String) {
    let path = project.knowledge().join(format!("{id}.md"));
    let text = std::fs::read_to_string(path).expect("stored document");
    let (front, body) = text[4..].split_once("\n---\n").expect("frontmatter");
    (front.to_string(), body.trim().to_string())
}

#[test]
fn a_plain_folder_import_makes_no_second_copy() {
    let project = Project::new("import-known");
    let notes = project.fx.ws.join("notes");
    put(&notes.join("returns.md"), "Parcels come back in a week.\n");
    put(
        &notes.join("sub/returns.md"),
        "Lockers are emptied daily.\n",
    );
    let old = project.ok(&[
        "knowledge",
        "import",
        "notes",
        "--type",
        "spec",
        "--tags",
        "parcels",
    ]);
    let ids: Vec<&str> = old.lines().skip(1).map(str::trim).collect();
    assert_eq!(ids.len(), 2, "{old}");
    project.ok(&["knowledge", "status", ids[0], "superseded"]);
    let before: Vec<_> = ids.iter().map(|id| stored(&project, id)).collect();
    assert!(
        before[0].0.contains("doc_status: superseded"),
        "{}",
        before[0].0
    );

    put(
        &notes.join("sub/returns.md"),
        "Lockers are emptied twice a day.\n",
    );
    put(&notes.join("third.md"), "A new note.\n");
    let report = project.ok(&["knowledge", "import", "notes"]);
    let line = |file: &str| {
        report
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some(file))
            .unwrap_or_else(|| panic!("no line for {file}: {report}"))
    };
    for (file, id, outcome) in [
        ("returns.md", ids[0], "unchanged"),
        ("sub/returns.md", ids[1], "updated"),
        ("third.md", "wiki/documents/third", "created"),
    ] {
        assert!(line(file).starts_with(outcome), "{report}");
        assert!(line(file).contains(id), "{report}");
    }
    assert_eq!(stored(&project, ids[0]), before[0]);
    let changed = stored(&project, ids[1]);
    let kept = |front: &str| {
        let written_at = |line: &&str| line.trim_start().starts_with("at:");
        front
            .lines()
            .filter(|line| !written_at(line))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(kept(&changed.0), kept(&before[1].0));
    assert_eq!(changed.1, "Lockers are emptied twice a day.");

    let mut expected: Vec<String> = ids.iter().map(|id| format!("{id}.md")).collect();
    expected.push("wiki/documents/third.md".to_string());
    expected.sort();
    let documents: Vec<String> = files(&project.knowledge())
        .into_keys()
        .filter(|path| !path.ends_with(".okf.lock") && !path.ends_with("log.md"))
        .collect();
    assert_eq!(documents, expected);

    std::fs::remove_file(notes.join("third.md")).expect("drop the page file");
    put(
        &notes.join("sub/returns.md"),
        "Lockers are emptied at noon.\n<private>door code</private>\n",
    );
    for (args, updated, redacted) in [
        (&["--dry-run"][..], "would update", "Would redact"),
        (&["--no-redact"][..], "updated", "Redacted"),
    ] {
        let mut command = vec!["knowledge", "import", "notes"];
        command.extend_from_slice(args);
        let report = project.ok(&command);
        let line = format!(
            "{updated}  sub/returns.md  document {}, 1 redacted\n",
            ids[1]
        );
        assert!(report.contains(&line), "{report}");
        let total = format!(
            "{redacted} 1 private block(s) and credential-shaped string(s) in 1 knowledge \
             document(s).\n"
        );
        assert!(report.contains(&total), "{report}");
        assert!(!report.contains("--no-redact"), "{report}");
        assert!(!report.contains("passage"), "{report}");
    }

    let single = project.run(&["knowledge", "import", "notes/returns.md", "--type", "spec"]);
    assert_eq!(single.code, Some(1), "{}", single.report());
    assert!(single.stderr.contains("folder"), "{}", single.report());

    let typed = answers("import-typed.json");
    project.assert_replay(
        &typed["cases"][0],
        &["knowledge", "import"],
        &["--type", "spec"],
    );
}

#[cfg(unix)]
#[test]
fn a_plain_import_leaves_alone_a_document_a_linked_file_may_own() {
    use std::os::unix::fs::symlink;

    let project = Project::new("import-linked");
    let folder = |name: &str| project.fx.ws.join(name);
    let typed = |name: &str| {
        put(&folder(name).join("returns.md"), "Parcels come back.\n");
        put(&folder(name).join("other.md"), "Another note.\n");
        project.ok(&["knowledge", "import", name, "--type", "spec"]);
        put(&folder(name).join("returns.md"), "Parcels stay away.\n");
    };
    // A file behind `0link` sorts before `returns.md` and, in a folder of the same name, takes its slug.
    let link = |name: &str, behind: &str| {
        let outside = folder(&format!("{name}-outside"));
        put(&outside.join(behind), "Not part of the folder.\n");
        std::fs::create_dir_all(folder(name)).expect("folder");
        symlink(&outside, folder(name).join("0link")).expect("folder link");
        outside
    };
    let documents = || files(&project.knowledge().join("knowledge"));
    let left_out = |report: &str, file: &str| {
        let line = report
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some(file))
            .unwrap_or_else(|| panic!("no line for {file}: {report}"));
        assert!(line.starts_with("skipped  "), "{report}");
        assert!(line.contains("nothing was changed"), "{report}");
        assert!(!line.contains("--type spec"), "{report}");
    };

    link("same", "same/returns.md");
    typed("same");
    let outside = link("looped", "looped/returns.md");
    symlink(&outside, outside.join("again")).expect("self link");
    typed("looped");
    for name in ["same", "looped"] {
        let before = documents();
        let report = project.ok(&["knowledge", "import", name]);
        left_out(&report, "returns.md");
        assert_eq!(documents(), before, "{report}");
        let page = project.knowledge().join("wiki/documents/returns.md");
        assert!(!page.exists(), "{report}");
    }

    // What the skip line advises: a real copy of the linked file in place of the link.
    std::fs::remove_file(folder("same").join("0link")).expect("drop the link");
    put(
        &folder("same").join("0link/same/returns.md"),
        "Not part of the folder.\n",
    );
    let linked = stored(&project, "knowledge/spec/returns-same");
    project.ok(&["knowledge", "import", "same"]);
    assert_eq!(stored(&project, "knowledge/spec/returns-same"), linked);
    let own = stored(&project, "knowledge/spec/returns-same-2");
    assert_eq!(own.1, "Parcels stay away.");

    link("apart", "returns.md");
    typed("apart");
    let pipe = folder("apart").join("pipe.md");
    let made = std::process::Command::new("mkfifo").arg(pipe).status();
    assert!(made.expect("mkfifo").success());
    let linked = stored(&project, "knowledge/spec/returns-0link");
    project.ok(&["knowledge", "import", "apart"]);
    assert_eq!(stored(&project, "knowledge/spec/returns-0link"), linked);
    let own = stored(&project, "knowledge/spec/returns-apart");
    assert_eq!(own.1, "Parcels stay away.");
    let report = project.ok(&["knowledge", "import", "apart", "--dry-run"]);
    assert!(report.contains("would skip  pipe.md"), "{report}");

    // Two links back to their own folder multiply past any walk that follows them.
    typed("endless");
    let outside = link("endless", "endless/returns.md");
    for back in ["a", "b"] {
        symlink(&outside, outside.join(back)).expect("self link");
    }
    put(&folder("endless").join("third.md"), "A new note.\n");
    let before = documents();
    let report = project.ok(&["knowledge", "import", "endless"]);
    left_out(&report, "returns.md");
    left_out(&report, "other.md");
    assert!(report.contains("created  third.md"), "{report}");
    assert_eq!(documents(), before, "{report}");
}

#[test]
fn the_import_report_tells_what_was_linked() {
    let project = Project::new("import-links");
    let linked = project.fx.ws.join("linked");
    put(
        &linked.join("rules.md"),
        "# Cancel rules\n\nSee [returns](returns.md). Call `cancel_order()`.\n",
    );
    put(
        &linked.join("returns.md"),
        "# Returns\n\nSee [rules](rules.md). Uses `send_receipt`, `save()` and [gone](gone.md).\n",
    );
    let report = project.ok(&["knowledge", "import", "linked"]);
    assert_eq!(
        report.lines().last(),
        Some(
            "Links: 2 to entries, 2 to code; 2 name(s) made no link, \
             see `cairn knowledge related ENTRY`."
        ),
        "{report}"
    );

    let (mut entries, mut code, mut missed) = (0, 0, 0);
    for id in ["wiki/documents/rules", "wiki/documents/returns"] {
        let json = project.ok(&["knowledge", "related", id, "--json"]);
        let rows: Vec<Value> = serde_json::from_str(&json).expect("rows");
        for row in rows.iter().filter(|row| row["direction"] != "incoming") {
            if row["target_kind"] == "entry" {
                entries += 1;
            } else {
                code += 1;
            }
        }
        let text = project.ok(&["knowledge", "related", id]);
        if let Some((_, unlinked)) = text.split_once("\nNot linked\n") {
            missed += unlinked.lines().count();
        }
    }
    assert_eq!((entries, code, missed), (2, 2, 2));

    let plain = project.fx.ws.join("quiet");
    put(
        &plain.join("hours.md"),
        "# Opening hours\n\nOpen on weekdays.\n",
    );
    let report = project.ok(&["knowledge", "import", "quiet"]);
    assert!(report.contains("1 created"), "{report}");
    assert!(!report.contains("Links:"), "{report}");
}

/// One knowledge folder per step of the rule, strongest first; each marks its own entries.
const MARKS: [&str; 4] = ["zzopt", "zzenv", "zzbeside", "zzusual"];
const BY_OPTION: usize = 0;
const BY_ENV: usize = 1;
const BY_USUAL: usize = 3;

type Env = Vec<(&'static str, PathBuf)>;

/// Where a command shows which folder it used.
enum Seen {
    Printed(&'static str),
    Written,
    Links,
    Vectors(&'static str),
    Served,
}

struct Rule {
    fx: DocFixture,
    folders: [PathBuf; 4],
    named: PathBuf,
    usual: PathBuf,
    wrong: Vec<String>,
}

/// A command line; `{m}` stands for the mark of the folder the rule gives.
struct Step {
    option: bool,
    line: &'static str,
    seen: Seen,
}

fn reads(option: bool, line: &'static str, shows: &'static str) -> Step {
    let seen = Seen::Printed(shows);
    Step { option, line, seen }
}

fn writes(option: bool, line: &'static str) -> Step {
    let seen = Seen::Written;
    Step { option, line, seen }
}

impl Rule {
    fn new() -> Rule {
        let fx = DocFixture::new("import-rule");
        let orders = "def cancel_order(order):\n    return order\n\n\n\
                      def close_day(order):\n    return cancel_order(order)\n\n\n\
                      def reopen_day(order):\n    return cancel_order(order)\n";
        fx.write_ws("repo/orders.py", orders.as_bytes());
        for level in 0..MARKS.len() {
            // A folder counts as a module from five symbols on.
            let job: String = (0..5)
                .map(|job| format!("def job_{level}_{job}():\n    return {job}\n\n\n"))
                .collect();
            fx.write_ws(&format!("repo/pkg/mods/mod{level}/job.py"), job.as_bytes());
        }
        std::fs::create_dir(fx.ws.join("repo/.git")).expect("repository marker");
        fx.write_ws("src/one.md", b"# Delivery\n\nParcel delivery notes.\n");
        fx.write_ws("pages/two.md", b"# Returns\n\nParcel return notes.\n");
        let named = fx.home.join("named/store.kg");
        let mut index = vec!["index", "--workspace", utf8(&fx.ws)];
        for db in [None, Some(utf8(&named))] {
            index.extend(db.map(|db| ["--db", db]).into_iter().flatten());
            let run = fx.run(&[], &index);
            assert!(run.ok(), "{}", run.report());
        }
        let usual = central_store(&fx.home);
        let folders = [
            fx.home.join("option"),
            fx.home.join("env"),
            fx.home.join("named/.knowledge"),
            usual.with_file_name(".knowledge"),
        ];
        Rule {
            fx,
            folders,
            named,
            usual,
            wrong: Vec::new(),
        }
    }

    fn fill(&self, level: usize) {
        for (number, (folder, mark)) in self.folders.iter().zip(MARKS).enumerate() {
            let _ = std::fs::remove_dir_all(folder);
            let entry = |id: &str, fields: &str, body: &str| {
                let text = format!("---\n{fields}---\n\n{body}\n");
                put(&folder.join(format!("{id}.md")), &text);
            };
            let body = format!(
                "{mark} parcel rule for `cancel_order`, `missing/{mark}.py` and [gone]({mark}-gone.md)."
            );
            for name in ["spec", "other"] {
                let fields =
                    format!("type: Knowledge-spec\ntitle: {mark} {name}\ndoc_status: active\n");
                entry(&format!("knowledge/spec/{mark}-{name}"), &fields, &body);
            }
            let memory = |tier: &str, name: &str, year: u32, title: &str| {
                let fields = format!(
                    "type: Tribal-decision\ntitle: {mark} {title}\ntimestamp: {year}-01-01T00:00:00Z\n\
                     memory_type: decision\nmemory_tier: {tier}\nmemory_status: {tier}\n\
                     memory_score: 0.7\n"
                );
                let body = format!("{mark} parcel {name} note on `cancel_order`.");
                entry(
                    &format!("memory/{tier}/{mark}-{name}-aaaaaa"),
                    &fields,
                    &body,
                );
            };
            for name in ["note", "evolve", "promote", "demote", "forget"] {
                memory("tribal", name, 2030, name);
            }
            // Each folder holds its own number of tribal memories, for the commands that count.
            for extra in 0..=number {
                let name = format!("counted{extra}");
                memory("tribal", &name, 2030, &name);
            }
            memory("pending", "pending", 2030, "pending");
            memory("drafts", "draft", 2030, "draft");
            memory("raw", "stale", 2000, "stale");
            memory("raw", "twin1", 2030, "twin");
            memory("raw", "twin2", 2030, "twin");
            entry(
                &format!("memory/archived/{mark}-expired-aaaaaa"),
                &format!(
                    "type: Tribal-decision\ntitle: {mark} expired\nmemory_type: decision\n\
                     memory_tier: archived\nmemory_status: archived\npromotion_history:\n\
                     - action: archived\n  date: '2000-01-01T00:00:00Z'\n"
                ),
                "An old parcel note.",
            );
            entry(
                &format!("wiki/documents/{mark}-page"),
                &format!("type: Document\ntitle: {mark} page\ndoc_passages: 1\n"),
                &body,
            );
            entry(
                &format!("terms/{mark}-word"),
                &format!("type: Business Term\ntitle: {mark}-word\nterm_code: cancel_order\n"),
                "In the code: cancel_order",
            );
            entry(
                &format!("knowledge/workflow/{mark}-steps"),
                &format!(
                    "type: Knowledge-workflow\ntitle: {mark} steps\ndoc_status: active\n\
                     resource: close_day\nsteps:\n- name: Cancel\n  description: Cancel\n  \
                     symbol: cancel_order\n  file: repo/orders.py\n"
                ),
                "# Steps",
            );
            for other in (0..MARKS.len()).filter(|other| *other != number) {
                entry(
                    &format!("compass/{mark}-covers{other}"),
                    &format!("type: Compass\ntitle: {mark}\nresource: pkg/mods/mod{other}\n"),
                    "Covered.",
                );
            }
        }
        let answer = format!(
            "knowledge/spec/{0}-spec relates-to knowledge/spec/{0}-other the same rule\n",
            MARKS[level]
        );
        self.fx.write_ws("answer.txt", answer.as_bytes());
        let event = json!({"resolved": true, "file": "orders.py", "line": 1,
            "body": "Parcel orders are cancelled once.", "thread_url": "https://example.invalid/t"});
        self.fx.write_ws("event.json", event.to_string().as_bytes());
    }

    /// Arguments and environment at a step of the rule: every stronger source is left out.
    fn command(&self, level: usize, option: bool, args: &[&str]) -> (Vec<String>, Env) {
        let mut args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        if level < BY_USUAL {
            args.extend(["--db".to_string(), utf8(&self.named).to_string()]);
        }
        if level == BY_OPTION && option {
            let folder = utf8(&self.folders[BY_OPTION]).to_string();
            args.extend(["--knowledge".to_string(), folder]);
        }
        let env = (level <= BY_ENV)
            .then(|| ("CAIRN_KNOWLEDGE", self.folders[BY_ENV].clone()))
            .into_iter()
            .collect();
        (args, env)
    }

    fn run(&self, level: usize, option: bool, args: &[&str]) -> Run {
        let (args, env) = self.command(level, option, args);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, utf8(v))).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run_cairn(&self.fx.home, Some(&self.fx.ws), &env, &args, None)
    }

    fn store(&self, level: usize) -> &Path {
        if level < BY_USUAL {
            &self.named
        } else {
            &self.usual
        }
    }

    fn written(&self) -> [BTreeMap<String, Vec<u8>>; 4] {
        self.folders.each_ref().map(|folder| files(folder))
    }

    fn step(&mut self, level: usize, step: &Step, args: &[&str]) {
        let store = self.store(level).to_path_buf();
        match &step.seen {
            // Links of another folder are in the store until the command replaces them.
            Seen::Links => {
                let other = utf8(&self.folders[(level + 1) % MARKS.len()]);
                let prime = self.run(
                    level,
                    false,
                    &["knowledge", "rebuild", "--knowledge", other],
                );
                assert!(prime.ok(), "{}", prime.report());
            }
            Seen::Vectors(table) => {
                let conn = rusqlite::Connection::open(&store).expect("open store");
                conn.execute(&format!("DELETE FROM {table}"), [])
                    .expect("forget the vectors");
            }
            _ => {}
        }
        let before = self.written();
        let (text, printed) = match step.seen {
            Seen::Served => (self.served(level, args), String::new()),
            _ => {
                let run = self.run(level, step.option, args);
                (run.combined(), run.stdout)
            }
        };
        let after = self.written();
        let content = |files: &BTreeMap<String, Vec<u8>>| {
            let mut files = files.clone();
            files.retain(|path, _| !path.ends_with(".okf.lock") && !path.ends_with("log.md"));
            files
        };
        let mark = MARKS[level];
        let used = match &step.seen {
            Seen::Printed(shows) => {
                // The five named tribal memories and the counted ones.
                let tribal = (6 + level).to_string();
                let shows = shows.replace("{m}", mark).replace("{n}", &tribal);
                printed.contains(&shows.replace("{i}", &level.to_string()))
            }
            Seen::Served => text.contains(mark),
            Seen::Written => content(&before[level]) != content(&after[level]),
            Seen::Links => {
                let linked = column(&store, "SELECT doc_id FROM knowledge_code_links");
                !linked.is_empty() && linked.iter().all(|id| id.contains(mark))
            }
            Seen::Vectors(table) => {
                let embedded = column(&store, &format!("SELECT doc_id FROM {table}"));
                !embedded.is_empty() && embedded.iter().all(|id| id.contains(mark))
            }
        };
        let others: Vec<&str> = (0..MARKS.len())
            .filter(|other| *other != level && (before[*other] != after[*other]))
            .chain((0..MARKS.len()).filter(|other| *other != level && text.contains(MARKS[*other])))
            .map(|other| MARKS[other])
            .collect();
        if !used || !others.is_empty() {
            self.wrong.push(format!(
                "{mark}: {args:?}: own folder used: {used}, others: {others:?}\n{text:.600}"
            ));
        }
    }
}

/// Every command that takes a store option and reads or writes knowledge, in an order in which
/// each still finds what it works on.
fn steps() -> Vec<Step> {
    let option = |line| writes(true, line);
    let plain = |line| writes(false, line);
    let links = |option, line| Step {
        option,
        line,
        seen: Seen::Links,
    };
    let vectors = |option, line, table| Step {
        option,
        line,
        seen: Seen::Vectors(table),
    };
    let served = |line| Step {
        option: false,
        line,
        seen: Seen::Served,
    };
    vec![
        reads(true, "status", "tribal          {n} "),
        reads(false, "doctor", "({n} total"),
        reads(true, "search parcel --scope memory --mode keyword", "{m}"),
        reads(true, "search parcel --scope docs --mode keyword", "{m}"),
        reads(true, "pack --task parcel --budget 4000", "{m}"),
        reads(true, "knowledge rebuild", "{m}-gone.md"),
        reads(false, "impact cancel_order", "{m}"),
        reads(
            true,
            "knowledge related knowledge/spec/{m}-spec",
            "{m}-spec",
        ),
        reads(false, "knowledge chain knowledge/spec/{m}-spec", "{m}-spec"),
        reads(false, "knowledge islands --json", "{m}"),
        reads(false, "knowledge impact parcel", "{m}"),
        reads(true, "knowledge suggest", "{m}"),
        reads(true, "memory list", "{m}"),
        reads(true, "memory digest", "{m}"),
        reads(true, "memory review", "{m}-pending"),
        reads(true, "memory purge --dry-run", "{m}-expired"),
        reads(true, "wiki show wiki/documents/{m}-page", "{m} page"),
        reads(true, "compass validate", "compass/{m}"),
        reads(true, "compass gaps", "mods/mod{i}"),
        reads(true, "term list", "{m}-word"),
        reads(true, "validate-paths", "{m}"),
        reads(true, "verify knowledge/spec/{m}-spec", "{m}-spec"),
        // Before the commands that index, which expire old memories themselves.
        option("memory reflect"),
        option("memory decay"),
        served("dashboard"),
        served("serve run"),
        links(false, "index --workspace ."),
        links(false, "build --workspace ."),
        links(false, "sync --workspace ."),
        links(true, "update --workspace ."),
        vectors(true, "embed", "memory_embeddings"),
        vectors(false, "knowledge embed", "knowledge_embeddings"),
        vectors(true, "memory embed", "memory_embeddings"),
        option("knowledge suggest --from answer.txt"),
        reads(true, "knowledge review", "{m}-spec"),
        option("memory record decision recorded --body parcel"),
        option("memory evolve memory/tribal/{m}-evolve-aaaaaa --body newer"),
        option("memory promote memory/tribal/{m}-promote-aaaaaa"),
        option("memory demote memory/tribal/{m}-demote-aaaaaa"),
        option("memory forget memory/tribal/{m}-forget-aaaaaa"),
        option("memory review --keep memory/pending/{m}-pending-aaaaaa"),
        option("memory consolidate"),
        option("memory purge"),
        option("memory batch-critic"),
        option("memory capture --session-id s --session-transcript decided:cancel-twice"),
        plain("review --capture-event event.json"),
        option("story --entry cancel_order --confirm parcel-{m}"),
        reads(true, "story --recheck --all", "{m}"),
        option("compass flow close_day"),
        option("compass flow-gaps --min-edges 1 --generate"),
        option("compass generate pkg/mods/mod0"),
        option("wiki generate"),
        option("wiki import src"),
        option("wiki remove wiki/documents/{m}-page"),
        option("knowledge import pages"),
        option("knowledge import src --type spec"),
        option("knowledge import --staged --file src/one.md --ingest"),
        option("knowledge workflow sync --all"),
        plain("knowledge remove knowledge/spec/{m}-other"),
        option("skill generate cancel_order --polish --output skill"),
        option("task complete {task} --as tester --result done"),
        option("term add added-word --code close_day --meaning closing"),
        option("term remove {m}-word"),
    ]
}

/// The queued polish task of a folder, claimed so that it can be completed.
fn claimed_task(rule: &Rule, level: usize) -> String {
    let folder = &rule.folders[level];
    let task = files(&folder.join("_tasks"))
        .into_iter()
        .find(|(_, bytes)| String::from_utf8_lossy(bytes).contains("skill-polish"))
        .map(|(name, _)| name.trim_end_matches(".md").to_string())
        .expect("a queued task");
    let claim = [
        "task",
        "claim",
        &task,
        "--as",
        "tester",
        "--knowledge",
        utf8(folder),
    ];
    let run = rule.fx.run(&[], &claim);
    assert!(run.ok(), "{}", run.report());
    task
}

#[test]
fn every_command_uses_the_same_knowledge_folder() {
    let mut rule = Rule::new();
    for (level, mark) in MARKS.into_iter().enumerate() {
        rule.fill(level);
        // A command without `--knowledge` starts the rule at the environment setting.
        for step in steps()
            .into_iter()
            .filter(|step| level != BY_OPTION || step.option)
        {
            let mut line = step
                .line
                .replace("{m}", mark)
                .replace("{i}", &level.to_string());
            if line.contains("{task}") {
                line = line.replace("{task}", &claimed_task(&rule, level));
            }
            rule.step(level, &step, &line.split(' ').collect::<Vec<_>>());
        }
    }
    assert!(rule.wrong.is_empty(), "{}", rule.wrong.join("\n\n"));
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Rule {
    /// What a server answers about its knowledge: the dashboard page or a tool call.
    fn served(&self, level: usize, args: &[&str]) -> String {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let (mut args, env) = self.command(level, false, args);
        args.extend(["--port".to_string(), address.port().to_string()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = cairn_command(&self.fx.home, Some(&self.fx.ws), &env, &args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let mut server = Server(command.spawn().expect("start the server"));
        let started = Instant::now();
        let get = |path| mcp::http_request(address, "GET", path, &[], None);
        while get("/healthz").is_err() {
            let exited = server.0.try_wait().expect("server state");
            assert!(exited.is_none(), "{args:?} exited: {exited:?}");
            assert!(started.elapsed() < Duration::from_secs(60), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        if args[0] == "dashboard" {
            return get("/knowledge").expect("page").body;
        }
        let mut client = mcp::McpClient::connect(address).expect("client");
        client.initialize();
        let reply = client.call_tool("search", json!({"query": "parcel", "scope": "docs"}));
        reply["result"]["content"][0]["text"].to_string()
    }
}
