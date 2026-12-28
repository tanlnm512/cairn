//! `cargo xtask search-bench` over the frozen conduit-mini fixture (FR-016).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use walkdir::WalkDir;

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden/bench/search")
}

fn bench(args: &[&str], env: &[(&str, &Path)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("CAIRN_") {
            cmd.env_remove(key);
        }
    }
    cmd.arg("search-bench")
        .args(args)
        .env("CAIRN_TELEMETRY", "off");
    for (key, value) in env {
        cmd.env(key, value);
    }
    cmd.output().expect("run xtask search-bench")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `[queries, recall@10 off, recall@10 on, top-3 off, top-3 on]` of a class row.
fn class_row(report: &str, class: &str) -> Vec<f64> {
    let line = report
        .lines()
        .find(|line| line.split_whitespace().next() == Some(class))
        .unwrap_or_else(|| panic!("no {class} row in:\n{report}"));
    line.split_whitespace()
        .skip(1)
        .map(|cell| cell.parse().expect("numeric cell"))
        .collect()
}

/// `[first 3, queries, first 10, queries]` of the code-scope line.
fn code_scope_figures(report: &str) -> [usize; 4] {
    let line = report
        .lines()
        .find_map(|line| line.strip_prefix("code scope: "))
        .unwrap_or_else(|| panic!("no code scope line in:\n{report}"));
    let numbers: Vec<usize> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|cell| cell.parse().ok())
        .collect();
    let [3, first_3, of_3, 10, first_10, of_10] = numbers[..] else {
        panic!("unexpected code scope line {line:?}");
    };
    [first_3, of_3, first_10, of_10]
}

#[test]
fn code_scope_figures_are_reported_and_gated() {
    let output = bench(&["--no-latency"], &[]);
    let report = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{report}");
    let [first_3, of_3, first_10, of_10] = code_scope_figures(&report);
    assert_eq!((of_3, of_10), (14, 14), "{report}");
    assert!(first_3 >= 9, "{report}");
    assert_eq!(first_10, 14, "{report}");

    let text = fs::read_to_string(corpus().join("queries.json")).expect("queries.json");
    let mut set: Value = serde_json::from_str(&text).expect("parse queries.json");
    for query in set["queries"].as_array_mut().expect("queries") {
        let unreachable = if query["query"] == "slugify" {
            "code:src/app.ts#createApp"
        } else {
            "code:src/lib/slug.ts#slugify"
        };
        for label in query["relevant"].as_array_mut().expect("labels") {
            if label.as_str().expect("label").starts_with("code:") {
                *label = Value::from(unreachable);
            }
        }
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("queries.json");
    fs::write(&path, set.to_string()).expect("write queries");
    let output = bench(
        &["--no-latency", "--queries", path.to_str().expect("utf-8")],
        &[],
    );
    let report = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{report}");
    for failed in [
        "FAIL code scope first 3: 0 of 14, at least 9 required",
        "FAIL code scope first 10: 0 of 14, at least 14 required",
    ] {
        assert!(
            report.lines().any(|line| line == failed),
            "{failed}\n{report}"
        );
    }
}

/// This repository's files at the commit the repository queries are labelled on, freshly indexed.
struct BaselineRepo {
    _dir: tempfile::TempDir,
    workspace: PathBuf,
    home: PathBuf,
}

impl BaselineRepo {
    const COMMIT: &str = "426c6110";

    fn index() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = dir.path().join("cairn");
        let home = dir.path().join("home");
        fs::create_dir_all(&workspace).expect("workspace");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let archive = dir.path().join("repo.tar");
        run(Command::new("git")
            .args(["archive", "--format=tar", "-o"])
            .arg(&archive)
            .arg(Self::COMMIT)
            .current_dir(&root));
        run(Command::new("tar")
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&workspace));
        run(Command::new("git")
            .args(["init", "-q"])
            .current_dir(&workspace));

        let mut build = Command::new(env!("CARGO"));
        build.args(["build", "-p", "cairn-cli"]).current_dir(&root);
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        run(&mut build);
        let cairn = Path::new(env!("CARGO_BIN_EXE_xtask"))
            .with_file_name(format!("cairn{}", std::env::consts::EXE_SUFFIX));
        let mut index = Command::new(cairn);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("CAIRN_") {
                index.env_remove(key);
            }
        }
        run(index
            .args(["index", "--workspace"])
            .arg(&workspace)
            .current_dir(&workspace)
            .env("HOME", dir.path())
            .env("CAIRN_HOME", &home)
            .env("CAIRN_EMBED_BACKEND", "hash")
            .env("CAIRN_TELEMETRY", "off"));
        Self {
            _dir: dir,
            workspace,
            home,
        }
    }

    fn report(&self, args: &[&str]) -> String {
        let mut all = vec!["--repo", self.workspace.to_str().expect("utf-8")];
        all.extend(args);
        let output = bench(
            &all,
            &[
                ("CAIRN_HOME", &self.home),
                ("CAIRN_EMBED_BACKEND", Path::new("hash")),
            ],
        );
        let report = stdout(&output);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{report}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        report
    }
}

fn run(command: &mut Command) {
    let status = command.status().expect("spawn command");
    assert!(status.success(), "{command:?} failed: {status}");
}

#[test]
#[ignore = "builds cairn and indexes the repository; run in release"]
fn repository_queries_meet_the_code_scope_floor() {
    let report = BaselineRepo::index().report(&["--no-latency"]);
    println!("{report}");
    assert!(!report.contains("unresolved:"), "{report}");
    let [first_3, of_3, first_10, of_10] = code_scope_figures(&report);
    assert_eq!((of_3, of_10), (22, 22), "{report}");
    assert!(first_3 >= 9, "{report}");
    assert!(first_10 >= 12, "{report}");
}

fn assert_within_latency_bound(report: &str, set: &str, queries: usize) {
    let prefix = format!("latency {set}: ");
    let line = report
        .lines()
        .find(|line| line.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no {prefix:?} line in:\n{report}"));
    println!("{line}");
    let figures: Vec<f64> = line[prefix.len()..]
        .replace("p95", "")
        .split([' ', ','])
        .filter_map(|cell| cell.parse().ok())
        .collect();
    let [run, rounds @ .., median, spread, errors, answered, bound] = &figures[..] else {
        panic!("unexpected latency line {line:?}");
    };
    assert_eq!(*run as usize, queries, "{line}");
    assert_eq!(rounds.len(), 5, "{line}");
    assert_eq!(*errors, 0.0, "{line}");
    assert!(answered * 2.0 >= *run, "{line}");
    assert_eq!(*bound, 50.0, "{line}");
    assert!(median <= bound, "{line}");
    assert!(*spread <= bound - median, "{line}");
}

#[test]
#[ignore = "builds cairn and indexes the repository; run in release"]
fn code_search_stays_within_the_latency_bound() {
    if cfg!(debug_assertions) {
        panic!("run with --release");
    }
    let fixture = bench(&[], &[]);
    let report = stdout(&fixture);
    assert_eq!(fixture.status.code(), Some(0), "{report}");
    assert_within_latency_bound(&report, "code queries, default search", 14);
    let report = BaselineRepo::index().report(&[]);
    assert_within_latency_bound(&report, "code queries, code scope", 22);
}

#[test]
fn report_gives_both_metrics_on_and_off_per_query_class() {
    let output = bench(&["--no-latency"], &[]);
    let report = stdout(&output);
    let header = report.lines().next().expect("header");
    for stated in [
        "embedder hash",
        "mode hybrid",
        "scope all (every layer)",
        "route cache off",
    ] {
        assert!(
            header.contains(stated),
            "{stated:?} missing from {header:?}"
        );
    }
    assert!(
        report.contains("recall@10 off recall@10 on top-3 off top-3 on"),
        "{report}"
    );
    let text = fs::read_to_string(corpus().join("queries.json")).expect("queries.json");
    let labelled: Value = serde_json::from_str(&text).expect("parse queries.json");
    for class in ["touched", "untouched"] {
        let expected = labelled["queries"]
            .as_array()
            .expect("queries")
            .iter()
            .filter(|query| query["class"] == class)
            .count();
        let row = class_row(&report, class);
        assert_eq!(row.len(), 5, "{class}: {row:?}");
        assert_eq!(row[0] as usize, expected, "{class} query count");
        assert!(row[0] >= 10.0, "{class} has fewer than 10 queries");
        assert!(row[1..].iter().all(|rate| (0.0..=1.0).contains(rate)));
    }
}

#[test]
fn quality_gate_passes_on_the_committed_fixture() {
    let output = bench(&["--no-latency"], &[]);
    let report = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report.lines().any(|line| line == "gate: pass"), "{report}");
    let untouched = class_row(&report, "untouched");
    assert!(untouched[2] >= untouched[1], "untouched recall@10 fell");
    let touched = class_row(&report, "touched");
    assert!(
        touched[4] > touched[3],
        "touched top-3 hit rate did not rise"
    );
}

#[test]
fn a_failed_condition_exits_one_naming_it() {
    // findUserByUsername ranks 10th with re-ranking off and 12th once the voters lift
    // others; requireAuth ranks 3rd off and 4th on.
    let queries = r#"{
      "fixture": "conduit-mini",
      "queries": [
        {"id": "X1", "class": "untouched", "query": "user repository",
         "relevant": ["code:src/repositories/user.repository.ts#findUserByUsername"]},
        {"id": "X2", "class": "touched", "query": "auth middleware",
         "relevant": ["code:src/middleware/auth.middleware.ts#requireAuth"]}
      ]
    }"#;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("queries.json");
    fs::write(&path, queries).expect("write queries");
    let output = bench(
        &["--no-latency", "--queries", path.to_str().expect("utf-8")],
        &[],
    );
    let report = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert!(report.contains("recall@10 off recall@10 on"), "{report}");
    for failed in [
        "FAIL untouched recall@10: on 0.0000 is below off 1.0000",
        "FAIL touched top-3 hit rate: on 0.0000 is not above off 1.0000",
    ] {
        assert!(
            report.lines().any(|line| line == failed),
            "{failed}\n{report}"
        );
    }
}

fn copy_dir(from: &Path, to: &Path) {
    for entry in WalkDir::new(from) {
        let entry = entry.expect("walk");
        let target = to.join(entry.path().strip_prefix(from).expect("prefix"));
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target).expect("mkdir");
        } else {
            fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

#[test]
fn a_repository_path_run_only_reports_and_exits_zero() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = dir.path().join("conduit-mini");
    fs::create_dir_all(&workspace).expect("workspace");
    let workspace = fs::canonicalize(&workspace).expect("canonical workspace");
    let home = dir.path().join("home");
    let key = "0000000000000000";
    let store = home.join(key);
    fs::create_dir_all(&store).expect("store home");
    fs::copy(corpus().join("fixture/store.kg"), store.join(".kg")).expect("copy store");
    copy_dir(&corpus().join("fixture/bundle"), &store.join(".knowledge"));
    let registry = serde_json::json!({ workspace.to_str().expect("utf-8"): key });
    fs::write(home.join("workspaces.json"), registry.to_string()).expect("registry");

    let output = bench(
        &["--repo", workspace.to_str().expect("utf-8")],
        &[
            ("CAIRN_HOME", &home),
            ("CAIRN_EMBED_BACKEND", Path::new("hash")),
        ],
    );
    let report = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report.contains("unresolved: code:rust/"), "{report}");
    let touched = class_row(&report, "touched");
    let untouched = class_row(&report, "untouched");
    assert_eq!(touched.len(), 5);
    assert_eq!(untouched.len(), 5);
    assert!(
        touched[4] <= touched[3],
        "the gate's touched condition was expected to fail here"
    );
    assert!(
        report
            .lines()
            .any(|line| line.starts_with("gate: not checked"))
    );
    assert!(!report.contains("FAIL"), "{report}");
}
