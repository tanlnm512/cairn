// F1
//! `init` keeps the options and exit codes of the recorded release, and prints its own layout.

#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Fixture, run_cairn};
use regex::Regex;
use serde_json::Value;

const PROJECT_FILES: [&str; 3] = ["tools/count.py", "src/greeting.ts", "src/text.ts"];

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/nestjs-baseline/commands")
}

/// The recorded project as a git repository with one commit per folder.
fn copy_project(repo: &Path) {
    std::fs::create_dir_all(repo).expect("repo");
    git(repo, &["init", "-q", "-b", "main", "."]);
    for folder in ["tools", "src"] {
        std::fs::create_dir(repo.join(folder)).expect("folder");
        for file in PROJECT_FILES.iter().filter(|file| file.starts_with(folder)) {
            std::fs::copy(recorded().join("project").join(file), repo.join(file)).expect("copy");
        }
        git(repo, &["add", folder]);
        git(repo, &["commit", "-q", "-m", folder]);
    }
}

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

const STORE_ROWS: &str = " store <DIR>/home/<STORE>\n \
    graph <DIR>/home/<STORE>/.kg\n \
    knowledge <DIR>/home/<STORE>/.knowledge\n";
const BUILD_ROWS: &str = " Scanning files # found\n Parsing code done\n Resolving refs done\n \
    Persisting graph done\n✓ Indexed # files in #s\n nodes #\n edges #\n";
const HINT: &str = "hint: `cairn config` to verify; `cairn serve` for the MCP server.\n";
const PRESENT: &str = "warning: graph already present; use `cairn index` to rebuild.\n";

/// What a case that succeeds prints on each stream, masked like [`layout`].
fn shown_by(label: &str) -> (String, String) {
    let heading = "Initializing <DIR>/repo\n";
    let stdout = format!("{heading}{STORE_ROWS}");
    match label {
        "init without a build" => (stdout, HINT.to_string()),
        "init" => (format!("{stdout}{BUILD_ROWS}"), HINT.to_string()),
        "init again" => (stdout, format!("{PRESENT}{HINT}")),
        "init with hooks" => (
            format!("{stdout}Installed git hooks in # repo: repo\n"),
            format!("{PRESENT}{HINT}"),
        ),
        other => panic!("no layout for {other}"),
    }
}

/// The text with paths, times and counts masked, and without the padding that depends on them.
fn layout(text: &str, root: &Path) -> String {
    let text = text.replace(&root.display().to_string(), "<DIR>");
    [
        (r"<DIR>/home/[0-9a-f]{16}", "<DIR>/home/<STORE>"),
        (r"[0-9][0-9,.]*", "#"),
        (r" +", " "),
    ]
    .iter()
    .fold(text, |text, (pattern, mask)| {
        let pattern = Regex::new(pattern).expect("pattern");
        pattern.replace_all(&text, *mask).into_owned()
    })
}

#[test]
fn init_keeps_options_exit_codes_and_layout() {
    let recording = std::fs::read_to_string(recorded().join("cases.json")).expect("recording");
    let recording: Value = serde_json::from_str(&recording).expect("recording");
    let scratch = Fixture::new("index-compat");
    let root = &scratch.home;
    let (home, repo) = (root.join("home"), root.join("repo"));
    std::fs::create_dir(&home).expect("home");
    std::fs::create_dir_all(root.join("empty/.git")).expect("empty repository");
    copy_project(&repo);
    let env: Vec<(&str, &str)> = recording["env"]
        .as_object()
        .expect("env")
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str().expect("value")))
        .collect();

    let cases: Vec<&Value> = recording["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter(|case| case["args"][0] == "init")
        .collect();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let label = &case["label"];
        let text = |key: &str| case[key].as_str().expect("text");
        let args: Vec<&str> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|arg| arg.as_str().expect("argument"))
            .collect();

        let run = run_cairn(&home, Some(&repo), &env, &args, None);

        assert_eq!(
            run.code.map(i64::from),
            case["exit"].as_i64(),
            "{label}: {}",
            run.report()
        );
        let (stdout, stderr) = if run.ok() {
            shown_by(label.as_str().expect("label"))
        } else {
            let [stdout, stderr] = ["stdout", "stderr"]
                .map(|stream| layout(&text(stream).replace("Error: ", "error: "), root));
            (stdout, stderr)
        };
        assert_eq!(layout(&run.stdout, root), stdout, "{label}: stdout");
        assert_eq!(layout(&run.stderr, root), stderr, "{label}: stderr");
    }
}
