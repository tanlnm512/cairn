//! Speed, size and benchmark figures of this build next to the Baseline release.

mod common;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use common::{DocFixture, cairn_command};
#[cfg(unix)]
use serde_json::Value;

const BASELINE: &str = "74209c94af58875e8e65ee475c63b6b7eb4dca69";

const SOURCE_FILES: usize = 400;
const ENTRIES: usize = 800;
/// Functions of the first source file, which every entry names one of.
const CASES: usize = 300;
const MEASURED_RUNS: usize = 5;

fn root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize()
        .unwrap_or_else(|err| panic!("{}: {err}", root.display()))
}

fn target_dir() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("target directory")
}

fn output_of(command: &mut Command) -> Output {
    let out = command.output().expect("start command");
    assert!(
        out.status.success(),
        "{command:?}: {}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// The Baseline release binary, built from git once and then kept.
fn baseline_binary() -> PathBuf {
    let kept = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cairn-{BASELINE}{}", std::env::consts::EXE_SUFFIX));
    if !kept.is_file() {
        let record =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals/record.sh");
        output_of(Command::new("bash").arg(record).arg("--binary").arg(&kept));
    }
    kept
}

fn cargo_build(args: &[&str]) {
    output_of(
        Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--locked"])
            .args(args)
            .current_dir(root()),
    );
}

/// The release binary of the current tree, whatever profile runs this test.
fn release_binary() -> PathBuf {
    cargo_build(&["--release", "--package", "cairn-cli"]);
    target_dir()
        .join("release")
        .join(format!("cairn{}", std::env::consts::EXE_SUFFIX))
}

/// Held by every test here, so that no test's work is inside a time of another.
fn quiet_machine() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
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
        // A registered daemon on a closed port, so that no command probes a running one.
        let agents = side.home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).expect("home");
        std::fs::write(
            agents.join("dev.cairn.mcp.plist"),
            "<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
             <string>serve</string><string>run</string><string>--port</string><string>1</string>\
             </array></dict></plist>",
        )
        .expect("daemon plist");
        side
    }

    fn command(&self, args: &[&str]) -> Command {
        let env = [
            ("CAIRN_KNOWLEDGE", self.knowledge.as_os_str()),
            ("CAIRN_DB", self.db.as_os_str()),
        ];
        let pinned = cairn_command(&self.home, Some(&self.workspace), &env, args);
        let mut command = Command::new(&self.binary);
        command.args(pinned.get_args()).current_dir(&self.workspace);
        for (key, value) in pinned.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        // Keeps any installed cairn and agent client of this machine out of reach.
        #[cfg(unix)]
        command.env("PATH", "/usr/bin:/bin");
        command
    }

    fn succeed(&self, args: &[&str]) {
        output_of(&mut self.command(args));
    }

    fn workspace_arg(&self) -> &str {
        self.workspace.to_str().expect("utf8 workspace")
    }
}

fn source_file(number: usize) -> String {
    format!("pkg/mod_{number:03}.py")
}

/// A chain of modules, each calling the one before.
fn write_sources(workspace: &Path) {
    let repo = workspace.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("repository marker");
    std::fs::create_dir_all(repo.join("pkg")).expect("package");
    for number in 0..SOURCE_FILES {
        let body = match number.checked_sub(1) {
            Some(before) => format!(
                "from pkg.mod_{before:03} import step_{before:03}\n\n\n\
                 def step_{number:03}(order):\n    return step_{before:03}(order)\n"
            ),
            None => {
                let case = |n| format!("\n\ndef case_{n:03}(order):\n    return order\n");
                let cases: String = (0..CASES).map(case).collect();
                format!("def step_{number:03}(order):\n    return order\n{cases}")
            }
        };
        let text = format!("{body}\n\ndef helper_{number:03}(value):\n    return value\n");
        std::fs::write(repo.join(source_file(number)), text).expect("source");
    }
}

/// Imported documents and memories in equal parts, each naming a symbol and its file, twice.
fn write_entries(knowledge: &Path) {
    for folder in ["wiki/documents", "memory/tribal"] {
        std::fs::create_dir_all(knowledge.join(folder)).expect("entry folder");
    }
    for number in 0..ENTRIES {
        let (folder, kind, memory) = if number % 2 == 0 {
            ("wiki/documents", "Document", "")
        } else {
            (
                "memory/tribal",
                "Tribal-decision",
                "memory_status: tribal\nmemory_tier: tribal\nmemory_type: decision\nmemory_score: 0.7\n",
            )
        };
        let target = number / 2 % SOURCE_FILES;
        let text = format!(
            "---\ntype: {kind}\ntitle: Entry {number:03}\nokf_version: \"0.2\"\n{memory}---\n\n\
             Entry {number:03} uses `step_{target:03}` in `repo/{}` and \
             `case_{:03}` in `repo/{}`.\n",
            source_file(target),
            number % CASES,
            source_file(0)
        );
        std::fs::write(
            knowledge.join(folder).join(format!("entry-{number:03}.md")),
            text,
        )
        .expect("entry");
    }
}

#[derive(Clone, Copy)]
struct Timing {
    name: &'static str,
    args: &'static [&'static str],
    /// What a run that did its work prints.
    shows: &'static str,
    changes_a_file: bool,
}

const COMMANDS: [Timing; 8] = [
    Timing {
        name: "status",
        args: &["status"],
        shows: "tribal        400 (avg",
        changes_a_file: false,
    },
    Timing {
        name: "index",
        args: &["index"],
        shows: "Parsing code — 400 files",
        changes_a_file: false,
    },
    Timing {
        name: "sync",
        args: &["sync"],
        shows: "1 reindexed",
        changes_a_file: true,
    },
    Timing {
        name: "search",
        args: &["search", "step_007"],
        shows: "step_007",
        changes_a_file: false,
    },
    Timing {
        name: "impact",
        args: &["impact", "step_007"],
        shows: "step_008",
        changes_a_file: false,
    },
    Timing {
        name: "callers",
        args: &["callers", "step_007"],
        shows: "step_008",
        changes_a_file: false,
    },
    Timing {
        name: "context",
        args: &["context", "repo/pkg/mod_007.py"],
        shows: "Entry ",
        changes_a_file: false,
    },
    Timing {
        name: "context of a large file",
        args: &["context", "repo/pkg/mod_000.py"],
        shows: "Entry ",
        changes_a_file: false,
    },
];

/// The seconds of one run, and whether it failed or did not show its work.
fn timed(side: &Side, timing: Timing, round: usize) -> (f64, usize) {
    if timing.changes_a_file {
        let changed = side
            .workspace
            .join("repo")
            .join(source_file(SOURCE_FILES - 1));
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(changed)
            .expect("source");
        writeln!(file, "# measured {round}").expect("change a file");
    }
    let mut args = timing.args.to_vec();
    if matches!(timing.name, "index" | "sync") {
        args.extend(["--workspace", side.workspace_arg()]);
    }
    let mut command = side.command(&args);
    let started = Instant::now();
    let output = command.output().expect("run cairn");
    let seconds = started.elapsed().as_secs_f64();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let failed = !output.status.success() || !stdout.contains(timing.shows);
    if failed {
        eprintln!(
            "{} {args:?}: {}\n{stdout}\n{}",
            side.name,
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    (seconds, usize::from(failed))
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

/// One warm-up and five runs with the versions in turns; true when the new median is within the limit.
fn within_limit(sides: &[Side; 2], timing: Timing) -> bool {
    let mut seconds = [Vec::new(), Vec::new()];
    let mut errors = [0, 0];
    for round in 0..=MEASURED_RUNS {
        for (index, side) in sides.iter().enumerate() {
            let (taken, failed) = timed(side, timing, round);
            errors[index] += failed;
            if round > 0 {
                seconds[index].push(taken);
            }
        }
    }
    for (index, side) in sides.iter().enumerate() {
        println!(
            "{} | {}: median {:.3} s, spread {:.3} s, {} errors, runs {:.3?}; {} files, {ENTRIES} entries",
            timing.name,
            side.name,
            median(&seconds[index]),
            spread(&seconds[index]),
            errors[index],
            seconds[index],
            SOURCE_FILES
        );
    }
    assert_eq!(errors, [0, 0], "{}: failed runs", timing.name);
    let base = median(&seconds[0]);
    let new = median(&seconds[1]);
    let limit = (base * 1.10).max(base + 0.020);
    println!(
        "{}: added {:+.3} s, limit for the new median {limit:.3} s",
        timing.name,
        new - base
    );
    new <= limit
}

#[test]
#[ignore = "builds the Baseline and release binaries and measures wall time"]
fn kept_commands_are_not_slower_than_the_baseline() {
    let _quiet = quiet_machine();
    let fx = DocFixture::new("removals-speed");
    let sides = [
        Side::new(&fx.ws, "baseline", baseline_binary()),
        Side::new(&fx.ws, "new", release_binary()),
    ];

    let seed = Side::new(&fx.ws, "seed", baseline_binary());
    write_sources(&seed.workspace);
    write_entries(&seed.knowledge);
    seed.succeed(&["index", "--workspace", seed.workspace_arg()]);
    seed.succeed(&["checkpoint"]);
    for side in &sides {
        copy_tree(&seed.workspace, &side.workspace);
        copy_tree(&seed.knowledge, &side.knowledge);
        std::fs::copy(&seed.db, &side.db).expect("copy the store");
        side.succeed(&["sync", "--workspace", side.workspace_arg()]);
    }

    let slower: Vec<&str> = COMMANDS
        .into_iter()
        .filter(|&timing| !within_limit(&sides, timing) && !within_limit(&sides, timing))
        .map(|timing| timing.name)
        .collect();
    assert!(slower.is_empty(), "slower than the Baseline: {slower:?}");
}

#[cfg(unix)]
fn json_of(text: &[u8]) -> Value {
    serde_json::from_slice(text)
        .unwrap_or_else(|err| panic!("JSON: {err}: {}", String::from_utf8_lossy(text)))
}

/// The hit id a label of the search benchmark stands for.
#[cfg(unix)]
fn hit_id(db: &Path, label: &str) -> String {
    let Some((file, name)) = label
        .strip_prefix("code:")
        .and_then(|rest| rest.rsplit_once('#'))
    else {
        return label.to_string();
    };
    let store = rusqlite::Connection::open(db).expect("open the store");
    let id: String = store
        .query_row(
            "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE f.path = ?1 AND s.name = ?2",
            [file, name],
            |row| row.get::<_, rusqlite::types::Value>(0),
        )
        .map(|id| match id {
            rusqlite::types::Value::Integer(number) => number.to_string(),
            rusqlite::types::Value::Text(text) => text,
            other => panic!("{label}: symbol id {other:?}"),
        })
        .unwrap_or_else(|err| panic!("{label}: {err}"));
    format!("sym:{id}")
}

/// The 1-based rank of the first expected hit of each remaining query.
#[cfg(unix)]
fn search_ranks(
    root_dir: &Path,
    name: &'static str,
    binary: PathBuf,
) -> Vec<(String, Option<usize>)> {
    let bench = root().join("rust/golden/bench/search");
    let side = Side::new(root_dir, name, binary);
    std::fs::create_dir_all(&side.workspace).expect("workspace");
    std::fs::copy(bench.join("fixture/store.kg"), &side.db).expect("copy the store");
    copy_tree(&bench.join("fixture/bundle"), &side.knowledge);
    let queries = json_of(&std::fs::read(bench.join("queries.json")).expect("queries"));
    queries["queries"]
        .as_array()
        .expect("queries")
        .iter()
        .map(|query| {
            let text = query["query"].as_str().expect("query text");
            let relevant: Vec<String> = query["relevant"]
                .as_array()
                .expect("relevant")
                .iter()
                .map(|label| hit_id(&side.db, label.as_str().expect("label")))
                .collect();
            let answer = output_of(&mut side.command(&["search", "--no-cache", "--json", text]));
            let rank = json_of(&answer.stdout)["hits"]
                .as_array()
                .expect("hits")
                .iter()
                .position(|hit| relevant.iter().any(|id| hit["id"] == id.as_str()))
                .map(|position| position + 1);
            (query["id"].as_str().expect("id").to_string(), rank)
        })
        .collect()
}

/// The story figures of the flow benchmark run with `binary`.
#[cfg(unix)]
fn story_figures(root_dir: &Path, name: &str, binary: &Path) -> Value {
    let report = root_dir.join(format!("flow-{name}.json"));
    let home = root_dir.join(format!("flow-{name}-home"));
    std::fs::create_dir_all(&home).expect("home");
    output_of(
        Command::new(target_dir().join("debug/xtask"))
            .args(["flow-bench", "--cairn-exe"])
            .arg(binary)
            .arg("--json")
            .arg(&report)
            .env("HOME", &home)
            .current_dir(root()),
    );
    let report = json_of(&std::fs::read(report).expect("report"));
    let story = report["approaches"]["story"].clone();
    assert!(story["stories"].is_object(), "no story figures: {report}");
    story
}

#[cfg(unix)]
#[test]
#[ignore = "builds the Baseline and release binaries; needs full git history"]
fn benchmarks_are_no_worse_than_the_baseline() {
    let _quiet = quiet_machine();
    let fx = DocFixture::new("removals-bench");
    let (baseline, new) = (baseline_binary(), release_binary());

    let before = search_ranks(&fx.ws, "baseline", baseline.clone());
    let after = search_ranks(&fx.ws, "new", new.clone());
    assert!(!before.is_empty(), "no queries");
    let shown = |rank: Option<usize>| rank.map_or_else(|| "-".to_string(), |rank| rank.to_string());
    let mut worse = Vec::new();
    for ((id, was), (_, is)) in before.iter().zip(&after) {
        println!(
            "search {id}: rank {} at the Baseline, {} now",
            shown(*was),
            shown(*is)
        );
        if is.unwrap_or(usize::MAX) > was.unwrap_or(usize::MAX) {
            worse.push(id.as_str());
        }
    }
    assert!(worse.is_empty(), "ranked worse: {worse:?}");

    cargo_build(&["--package", "xtask"]);
    let was = story_figures(&fx.ws, "baseline", &baseline);
    let is = story_figures(&fx.ws, "new", &new);
    println!("flow story at the Baseline: {}", was["totals"]);
    println!("flow story now:             {}", is["totals"]);
    assert_eq!(is, was, "story figures of the flow benchmark");
}

/// Lines and bytes of Rust files.
#[derive(Default, Debug)]
struct Code {
    lines: usize,
    bytes: usize,
}

fn git(args: &[&str]) -> String {
    let out = output_of(Command::new("git").arg("-C").arg(root()).args(args));
    String::from_utf8(out.stdout).expect("UTF-8 from git")
}

fn baseline_code() -> Code {
    let number = |text: Option<&str>| -> usize {
        text.and_then(|text| text.trim().parse().ok())
            .expect("a count from git")
    };
    let lines = git(&["grep", "-c", "", BASELINE, "--", "*.rs"]);
    let sizes = git(&["ls-tree", "-r", "-l", BASELINE]);
    Code {
        lines: lines
            .lines()
            .map(|row| number(row.rsplit(':').next()))
            .sum(),
        bytes: sizes
            .lines()
            .filter(|row| row.ends_with(".rs"))
            .map(|row| number(row.split_whitespace().nth(3)))
            .sum(),
    }
}

fn current_code() -> Code {
    let listed = git(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
        "*.rs",
    ]);
    let mut code = Code::default();
    for path in listed.split('\0').filter(|path| !path.is_empty()) {
        let path = root().join(path);
        if path.is_file() {
            let text = std::fs::read(&path).expect("Rust file");
            code.lines += text.iter().filter(|&&byte| byte == b'\n').count();
            code.bytes += text.len();
        }
    }
    code
}

#[test]
#[ignore = "one-time check of the removals change"]
fn release_binary_and_rust_code_are_smaller() {
    let _quiet = quiet_machine();
    let size = |binary: &Path| std::fs::metadata(binary).expect("binary").len();
    let (binary_before, binary_after) = (size(&baseline_binary()), size(&release_binary()));
    let (before, after) = (baseline_code(), current_code());
    println!("release binary bytes: {binary_before} at the Baseline, {binary_after} now");
    println!(
        "Rust lines: {} at the Baseline, {} now",
        before.lines, after.lines
    );
    println!(
        "Rust bytes: {} at the Baseline, {} now",
        before.bytes, after.bytes
    );
    assert!(
        binary_after < binary_before,
        "the binary did not get smaller"
    );
    assert!(
        after.lines < before.lines,
        "the Rust code did not get smaller"
    );
}
