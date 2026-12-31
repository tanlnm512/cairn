//! Speed of each merged command next to the Baseline command it replaces.
#![cfg(unix)]

mod common;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

use cairn_query::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX};
use common::{BASELINE, DocFixture, baseline_binary, binary_command, git};

const SOURCE_FILES: usize = 400;
/// Functions of the first source file.
const LARGE_FILE_SYMBOLS: usize = 200;
const ENTRIES: usize = 800;
const PAGES: usize = 100;
const FLOW_ENTRIES: [&str; 3] = ["step_020", "step_200", "step_390"];
const CHANGED_FILES: usize = 20;
const MEASURED_RUNS: usize = 5;

/// The release binary of the current tree, whatever profile runs this test.
fn release_binary() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--quiet", "--locked", "--release"])
        .args(["--package", "cairn-cli"])
        .current_dir(root)
        .status()
        .expect("cargo");
    assert!(status.success(), "the release build failed");
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("target folder")
        .join("release/cairn")
}

/// One version with its own workspace, home, store and knowledge folder.
struct Side {
    name: &'static str,
    binary: PathBuf,
    home: PathBuf,
    workspace: PathBuf,
    db: PathBuf,
    knowledge: PathBuf,
}

impl Side {
    fn new(root: &Path, name: &'static str, binary: PathBuf) -> Side {
        let folder = root.join(name);
        let side = Side {
            name,
            binary,
            home: folder.join("home"),
            workspace: folder.join("shop"),
            db: folder.join("index.kg"),
            knowledge: folder.join("knowledge"),
        };
        std::fs::create_dir_all(&side.home).expect("home");
        std::fs::create_dir_all(&side.workspace).expect("workspace");
        side
    }

    fn command(&self, args: &[&str]) -> Command {
        let env = [
            ("CAIRN_KNOWLEDGE", self.knowledge.as_os_str()),
            ("CAIRN_DB", self.db.as_os_str()),
            // Keeps any installed cairn and agent client of this machine out of reach.
            ("PATH", OsStr::new("/usr/bin:/bin")),
        ];
        binary_command(&self.binary, &self.home, Some(&self.workspace), &env, args)
    }

    fn succeed(&self, args: &[&str]) -> Output {
        let out = self.command(args).output().expect("run cairn");
        assert!(out.status.success(), "{} {args:?}: {out:?}", self.name);
        out
    }

    fn workspace_arg(&self) -> &str {
        self.workspace.to_str().expect("utf8 workspace")
    }

    fn write_source(&self, number: usize, revision: usize) {
        let path = self.workspace.join("repo").join(source_file(number));
        std::fs::write(path, source_text(number, revision)).expect("source");
    }
}

fn source_file(number: usize) -> String {
    format!("pkg/mod_{number:03}.py")
}

/// The first module holds the large file; each later one calls the one before.
fn source_text(number: usize, revision: usize) -> String {
    // Each revision has a size of its own: sync passes over a same-size rewrite made at once.
    let added = "1".repeat(revision + 1);
    let Some(before) = number.checked_sub(1) else {
        return (0..LARGE_FILE_SYMBOLS)
            .map(|case| {
                let added = if case == 0 { added.as_str() } else { "1" };
                format!("def case_{case:03}(order):\n    return order + {added}\n\n\n")
            })
            .collect();
    };
    let callee = match before {
        0 => "case_000".to_string(),
        _ => format!("step_{before:03}"),
    };
    format!(
        "from pkg.mod_{before:03} import {callee}\n\n\n\
         def step_{number:03}(order):\n    return {callee}(order)\n\n\n\
         def helper_{number:03}(value):\n    return value + {added}\n"
    )
}

fn write_repository(side: &Side) {
    let repo = side.workspace.join("repo");
    std::fs::create_dir_all(repo.join("pkg")).expect("package");
    for number in 0..SOURCE_FILES {
        side.write_source(number, 0);
    }
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "orders"]);
}

/// Knowledge documents and memories in equal parts, each naming a function of the large file.
fn write_entries(knowledge: &Path) {
    for folder in ["knowledge/spec", "memory/tribal"] {
        std::fs::create_dir_all(knowledge.join(folder)).expect("entry folder");
    }
    for number in 0..ENTRIES {
        let (folder, header) = if number % 2 == 0 {
            ("knowledge/spec", "type: Spec\ndoc_status: active\n")
        } else {
            (
                "memory/tribal",
                "type: Tribal-decision\nmemory_status: tribal\nmemory_tier: tribal\n\
                 memory_type: decision\nmemory_score: 0.7\n",
            )
        };
        let case = number / 2 % LARGE_FILE_SYMBOLS;
        let step = 1 + number % (SOURCE_FILES - 1);
        let text = format!(
            "---\n{header}title: Entry {number:03}\nokf_version: \"0.2\"\n---\n\n\
             Entry {number:03} uses `case_{case:03}` in `repo/{}` and \
             `step_{step:03}` in `repo/{}`.\n",
            source_file(0),
            source_file(step)
        );
        let path = knowledge.join(folder).join(format!("entry-{number:03}.md"));
        std::fs::write(path, text).expect("entry");
    }
}

fn write_pages(docs: &Path) {
    for number in 1..=PAGES {
        let text = format!(
            "# Order step {number:03}\n\nHow `step_{number:03}` in `repo/{}` takes an order.\n",
            source_file(number)
        );
        std::fs::write(docs.join(format!("page-{number:03}.md")), text).expect("page");
    }
}

fn assert_workload(side: &Side) {
    let store = rusqlite::Connection::open(&side.db).expect("open the store");
    let count = |sql: &str| -> usize {
        let counted: i64 = store
            .query_row(sql, [], |row| row.get(0))
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
        counted.try_into().expect("a count")
    };
    assert_eq!(count("SELECT COUNT(*) FROM files"), SOURCE_FILES);
    let large = count(
        "SELECT COUNT(*) FROM symbols s JOIN files f ON f.id = s.file_id \
         WHERE f.path = 'pkg/mod_000.py' AND s.name LIKE 'case%'",
    );
    assert_eq!(large, LARGE_FILE_SYMBOLS);
    let linked = count(
        "SELECT COUNT(*) FROM (SELECT name FROM knowledge_code_links \
         WHERE target_kind = 'symbol' AND name LIKE '%case%' \
         GROUP BY name HAVING COUNT(DISTINCT doc_id) >= 2)",
    );
    assert_eq!(
        linked, LARGE_FILE_SYMBOLS,
        "symbols with two linked entries"
    );
    assert_eq!(count("SELECT COUNT(*) FROM transitive_edges"), 0);
    let pages = Bundle::new(&side.knowledge).list_concepts(Some(DOCUMENT_PAGES_PREFIX));
    assert_eq!(pages.len(), PAGES);
    let skills = std::fs::read_dir(side.workspace.join(".agents/skills"))
        .expect("skills")
        .filter_map(Result::ok)
        .filter(|item| {
            item.file_name()
                .to_string_lossy()
                .starts_with("cairn-flow-")
        })
        .count();
    assert_eq!(skills, FLOW_ENTRIES.len(), "confirmed flows");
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

/// What is edited before each run of a pair.
#[derive(Clone, Copy)]
enum Edit {
    Nothing,
    ManyFiles,
    LargeFile,
}

impl Edit {
    fn apply(self, side: &Side, revision: usize) {
        match self {
            Edit::Nothing => {}
            Edit::ManyFiles => {
                for number in (0..SOURCE_FILES).step_by(SOURCE_FILES / CHANGED_FILES) {
                    side.write_source(number, revision);
                }
            }
            Edit::LargeFile => side.write_source(0, revision),
        }
    }
}

#[derive(Clone, Copy)]
struct Call {
    args: &'static [&'static str],
    /// What a run that did its work prints.
    shows: &'static str,
}

struct Pair {
    name: &'static str,
    edit: Edit,
    baseline: Call,
    /// Run after `baseline`, its time added, where one new command replaces two.
    baseline_also: Option<Call>,
    new: Call,
}

const fn call(args: &'static [&'static str], shows: &'static str) -> Call {
    Call { args, shows }
}

const fn same(name: &'static str, args: &'static [&'static str], shows: &'static str) -> Pair {
    Pair {
        name,
        edit: Edit::Nothing,
        baseline: call(args, shows),
        baseline_also: None,
        new: call(args, shows),
    }
}

/// In this order: the edits stay, so `impact --diff` follows them.
const PAIRS: [Pair; 12] = [
    Pair {
        name: "index",
        edit: Edit::Nothing,
        baseline: call(&["index"], "Parsing code — 400 files"),
        baseline_also: None,
        new: call(&["index"], "✓ Indexed 400 files"),
    },
    Pair {
        name: "sync, no change",
        edit: Edit::Nothing,
        baseline: call(&["update"], "reindexed 0 files"),
        baseline_also: None,
        new: call(&["sync"], "No changes detected"),
    },
    same("status", &["status"], "100 pages"),
    Pair {
        name: "status --details",
        edit: Edit::Nothing,
        baseline: call(&["status"], "100 pages"),
        baseline_also: Some(call(&["stats"], "By kind")),
        new: call(&["status", "--details"], "By kind"),
    },
    same("impact", &["impact", "step_007"], "step_008"),
    same("search", &["search", "step_007"], "step_007"),
    same("callers", &["callers", "step_007"], "step_008"),
    same("context", &["context", "repo/pkg/mod_000.py"], "Entry "),
    same(
        "knowledge list",
        // Pages have no status, so both versions list the same documents.
        &["knowledge", "list", "--status", "active"],
        "knowledge/spec/entry-798",
    ),
    Pair {
        name: "sync, 20 changed files",
        edit: Edit::ManyFiles,
        baseline: call(&["update"], "reindexed 20 files"),
        baseline_also: None,
        new: call(&["sync"], "Synced: 20 reindexed"),
    },
    Pair {
        name: "sync --file",
        edit: Edit::LargeFile,
        baseline: call(
            &["update", "--file", "repo/pkg/mod_000.py"],
            "Reindexed pkg/mod_000.py",
        ),
        baseline_also: None,
        new: call(
            &["sync", "--file", "repo/pkg/mod_000.py"],
            "Reindexed pkg/mod_000.py",
        ),
    },
    Pair {
        name: "impact --diff",
        edit: Edit::Nothing,
        baseline: call(&["blast"], "case_000"),
        baseline_also: None,
        new: call(&["impact", "--diff"], "case_000"),
    },
];

/// The seconds of one run and the line that shows its work, if it exited 0 and printed one.
fn timed(side: &Side, call: Call) -> (f64, Option<String>) {
    let mut args = call.args.to_vec();
    if matches!(args[0], "index" | "sync" | "update") {
        args.extend(["--workspace", side.workspace_arg()]);
    }
    let mut command = side.command(&args);
    let started = Instant::now();
    let output = command.output().expect("run cairn");
    let seconds = started.elapsed().as_secs_f64();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let work = stdout
        .lines()
        .find(|line| line.contains(call.shows))
        .filter(|_| output.status.success())
        .map(|line| line.trim().to_string());
    if work.is_none() {
        eprintln!(
            "{} {args:?}: {}\n{stdout}\n{}",
            side.name,
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    (seconds, work)
}

fn median(seconds: &[f64]) -> f64 {
    let mut sorted = seconds.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn spread(seconds: &[f64]) -> f64 {
    let slowest = seconds.iter().copied().fold(f64::MIN, f64::max);
    let fastest = seconds.iter().copied().fold(f64::MAX, f64::min);
    slowest - fastest
}

#[derive(Default)]
struct Series {
    seconds: Vec<f64>,
    errors: usize,
    work: String,
}

/// One warm-up and five runs with the versions in turns.
fn measure(sides: &[Side; 2], pair: &Pair, row: usize) -> [Series; 2] {
    let mut series: [Series; 2] = Default::default();
    for round in 0..=MEASURED_RUNS {
        let calls = [(pair.baseline, pair.baseline_also), (pair.new, None)];
        for ((side, (call, also)), one) in sides.iter().zip(calls).zip(&mut series) {
            // A revision no earlier run wrote, the same for both versions.
            pair.edit.apply(side, row * (MEASURED_RUNS + 1) + round + 1);
            let (mut taken, mut work) = timed(side, call);
            if let Some(also) = also {
                let (more, more_work) = timed(side, also);
                taken += more;
                work = work
                    .zip(more_work)
                    .map(|(one, two)| format!("{one}; {two}"));
            }
            match work {
                Some(work) => one.work = work,
                None => one.errors += 1,
            }
            if round > 0 {
                one.seconds.push(taken);
            }
        }
    }
    series
}

#[test]
#[ignore = "one-time check of the command merges"]
fn no_command_is_slower_than_the_baseline() {
    let fx = DocFixture::new("merge-speed");
    let (old_binary, new_binary) = (baseline_binary(BASELINE), release_binary());

    let seed = Side::new(&fx.ws, "seed", old_binary.clone());
    write_repository(&seed);
    write_entries(&seed.knowledge);
    write_pages(&fx.docs);
    seed.succeed(&["wiki", "import", fx.docs.to_str().expect("utf8 docs")]);
    seed.succeed(&["index", "--workspace", seed.workspace_arg()]);
    for entry in FLOW_ENTRIES {
        let story = format!("Take an order at {entry}");
        seed.succeed(&["story", &story, "--entry", entry, "--confirm"]);
    }
    seed.succeed(&["checkpoint"]);

    let sides = [
        Side::new(&fx.ws, "baseline", old_binary),
        Side::new(&fx.ws, "new", new_binary),
    ];
    for side in &sides {
        copy_tree(&seed.workspace, &side.workspace);
        copy_tree(&seed.knowledge, &side.knowledge);
        std::fs::copy(&seed.db, &side.db).expect("copy the store");
        side.succeed(&["sync", "--workspace", side.workspace_arg()]);
        assert_workload(side);
    }
    println!(
        "workload: {SOURCE_FILES} source files, {LARGE_FILE_SYMBOLS} symbols in the large one, \
         {ENTRIES} entries, {PAGES} pages, {} confirmed flows, no closure",
        FLOW_ENTRIES.len()
    );

    let mut failed = Vec::new();
    let mut slower = Vec::new();
    for (row, pair) in PAIRS.iter().enumerate() {
        let series = measure(&sides, pair, row);
        let shown = [(pair.baseline, pair.baseline_also), (pair.new, None)];
        for ((side, (call, also)), one) in sides.iter().zip(shown).zip(&series) {
            let also = also.map_or(String::new(), |also| {
                format!(" + `cairn {}`", also.args.join(" "))
            });
            println!(
                "{} | {} `cairn {}`{also}: median {:.3} s, spread {:.3} s, {} errors, runs {:.3?}; {}",
                pair.name,
                side.name,
                call.args.join(" "),
                median(&one.seconds),
                spread(&one.seconds),
                one.errors,
                one.seconds,
                one.work
            );
        }
        let [before, after] = series;
        let base = median(&before.seconds);
        let new = median(&after.seconds);
        let limit = (base * 1.10).max(base + 0.020);
        println!(
            "{}: added {:+.3} s, limit for the new median {limit:.3} s",
            pair.name,
            new - base
        );
        if before.errors + after.errors > 0 {
            failed.push(pair.name);
        }
        if new > limit {
            slower.push(pair.name);
        }
    }
    assert!(failed.is_empty(), "failed runs: {failed:?}");
    assert!(slower.is_empty(), "slower than the Baseline: {slower:?}");
}
