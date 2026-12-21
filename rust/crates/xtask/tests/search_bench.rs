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
    // findUserByUsername ranks 10th with re-ranking off and 11th once the voter lifts
    // findUserById; requireAuth ranks 2nd off and 3rd on.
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
        "FAIL touched top-3 hit rate: on 1.0000 is not above off 1.0000",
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
