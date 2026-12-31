//! What `index` prints while it runs and when a step fails.

use std::path::Path;

use regex::Regex;

use crate::fixture::Workspace;

const TIME: &str = r"\d+\.\ds";

/// The lines after the heading of an index of the fixture workspace.
fn report(with_closure: bool) -> Vec<String> {
    let step = |label: &str, result: &str| format!("^  {label:<13}   {result}{TIME}$");
    let row = |label: &str, value: &str| format!("^  {label:<8}   {value}$");
    let count = r"[\d,]+";
    let mut lines = vec![
        step("Census", r"3 files \(3 typescript\), "),
        step("Parse", "3 files, "),
        step("Resolve names", ""),
        step("SCIP links", "none configured, "),
        step("Link routes", r"1 route, \d+ inferred links?, "),
    ];
    if with_closure {
        lines.push(step("Closure", r"[\d,]+ edges?, "));
    }
    lines.extend([
        step("Save index", ""),
        format!("^✓ Indexed 3 files in {TIME}$"),
        row("repos", "2"),
        row("symbols", count),
        row("edges", count),
        row("imports", count),
        row("routes", "1"),
        row("inferred", r"\d+ links?, not counted as exact"),
        row(
            "resolved",
            r"\d+ exact \(\d+%\), \d+ ambiguous, \d+ unresolved",
        ),
    ]);
    lines
}

#[track_caller]
fn assert_lines(lines: &[&str], patterns: &[String]) {
    assert_eq!(lines.len(), patterns.len(), "{lines:#?}");
    for (line, pattern) in lines.iter().zip(patterns) {
        let shape = Regex::new(pattern).expect("pattern");
        assert!(shape.is_match(line), "{line:?} is not {pattern:?}");
    }
}

#[track_caller]
fn assert_heading(line: &str, workspace: &Path) {
    let shown = line.strip_prefix("Indexing ").expect("heading");
    assert_eq!(
        std::fs::canonicalize(shown).expect("shown workspace"),
        std::fs::canonicalize(workspace).expect("workspace"),
    );
}

#[test]
fn index_prints_each_step_as_it_ends() {
    let workspace = Workspace::new("style-index");
    let ws = workspace.ws.to_str().expect("utf8 workspace");

    for with_closure in [false, true] {
        let mut args = vec!["index", "--workspace", ws];
        if with_closure {
            args.push("--with-closure");
        }
        let run = workspace.run(&args);
        assert!(run.ok(), "{}", run.report());
        let lines: Vec<&str> = run.stdout.lines().collect();
        assert_heading(lines[0], &workspace.ws);
        assert_lines(&lines[1..], &report(with_closure));
    }

    #[cfg(unix)]
    assert_rows_are_readable_while_held(&workspace);
}

/// Configure a SCIP indexer, which index runs after it has resolved the names.
#[cfg(unix)]
fn run_in_the_scip_step(workspace: &Workspace, script: &str) {
    let config = serde_json::json!({
        "repo_namespaces": { "@shop/money": "money" },
        "scip": {
            "indexes": { "typescript": "index.scip" },
            "commands": { "typescript": ["sh", "-c", script] },
        },
    });
    workspace.write("cairn.json", &config.to_string());
}

#[cfg(unix)]
fn assert_rows_are_readable_while_held(workspace: &Workspace) {
    use std::io::{BufRead as _, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    let release = workspace.empty.join("release");
    // Bounded, so that a failed run leaves no indexer behind.
    let hold = format!(
        "i=0; while [ ! -f '{}' ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done",
        release.display()
    );
    run_in_the_scip_step(workspace, &hold);
    let ws = workspace.ws.to_str().expect("utf8 workspace");
    let env = [("CAIRN_SCIP_COMMANDS", "1")];
    let mut child = workspace
        .command(&workspace.ws, &env, &["index", "--workspace", ws])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn cairn");
    let (sender, shown) = mpsc::channel();
    let stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let reader = std::thread::spawn(move || {
        for line in stdout.lines() {
            sender.send(line.expect("line")).expect("receiver");
        }
    });

    let held: Vec<String> = (0..4)
        .map_while(|_| shown.recv_timeout(Duration::from_secs(30)).ok())
        .collect();
    let early = shown.recv_timeout(Duration::from_millis(300)).ok();
    let running = child.try_wait().expect("child state").is_none();
    std::fs::write(&release, "").expect("release");
    assert!(child.wait().expect("wait for cairn").success());
    reader.join().expect("reader");
    let later: Vec<String> = shown.try_iter().collect();

    assert!(running, "the run was not held: {held:?}");
    assert_eq!(early, None, "after {held:?}");
    let held: Vec<&str> = held.iter().map(String::as_str).collect();
    assert_eq!(held.len(), 4, "{held:?}");
    assert_heading(held[0], &workspace.ws);
    assert_lines(&held[1..], &report(false)[..3]);
    assert!(later[0].starts_with("  SCIP links      "), "{later:?}");
    assert!(later[2].starts_with("  Save index      "), "{later:?}");
}

#[test]
fn a_failed_index_step_is_named() {
    let workspace = Workspace::new("style-index-failed");
    let empty = workspace.empty.to_str().expect("utf8 folder");

    let codes = Regex::new(r"\x1b\[[0-9;]*m").expect("pattern");
    for (mode, sign) in [("never", "✗"), ("always", "\x1b[1;31m✗\x1b[0m")] {
        let args = ["--color", mode, "index", "--workspace", empty];
        let run = workspace.run_in(&workspace.empty, &[], &args);

        assert_eq!(run.code, Some(1), "{}", run.report());
        let lines: Vec<&str> = run.stdout.lines().collect();
        assert_eq!(lines.len(), 2, "{}", run.report());
        assert!(lines[0].contains("Indexing "), "{}", run.report());
        assert_eq!(lines[1], format!("{sign} Census failed"));
        let cause = codes.replace_all(&run.stderr, "");
        assert!(
            cause.starts_with("error: no source files found under "),
            "{}",
            run.report()
        );
    }

    #[cfg(unix)]
    assert_finished_steps_precede_the_failed_one(&workspace);
}

#[cfg(unix)]
fn assert_finished_steps_precede_the_failed_one(workspace: &Workspace) {
    use std::os::unix::fs::PermissionsExt as _;

    let store = workspace.knowledge.parent().expect("store folder");
    run_in_the_scip_step(workspace, &format!("chmod 555 '{}'", store.display()));
    let ws = workspace.ws.to_str().expect("utf8 workspace");
    let env = [("CAIRN_SCIP_COMMANDS", "1")];

    let run = workspace.run_with(&env, &["index", "--workspace", ws]);

    let writable_anyway = std::fs::write(store.join("probe"), "").is_ok();
    std::fs::set_permissions(store, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // A privileged runner is not restricted by the mode bits.
    if writable_anyway {
        return;
    }
    assert_eq!(run.code, Some(1), "{}", run.report());
    let lines: Vec<&str> = run.stdout.lines().collect();
    let labels: Vec<&str> = lines[1..]
        .iter()
        .map(|line| line.trim_start().split("  ").next().unwrap_or_default())
        .collect();
    assert_eq!(
        labels,
        [
            "Census",
            "Parse",
            "Resolve names",
            "SCIP links",
            "Link routes",
            "✗ Save index failed",
        ],
        "{}",
        run.report()
    );
    assert!(run.stderr.contains("error: "), "{}", run.report());
}
