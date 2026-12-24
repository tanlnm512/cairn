// F1
//! `build`, `update` and `init` keep the options, exit codes and output layout of the recorded release.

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

/// The text with paths, times and counts masked, and without the padding that depends on them.
fn layout(text: &str, root: &Path) -> String {
    let text = text.replace(&root.display().to_string(), "<DIR>");
    [
        (r"<DIR>/home/[0-9a-f]{16}", "<DIR>/home/<STORE>"),
        (r"[0-9][0-9,.]*", "#"),
        (r" +", " "),
        (r"─+", "─"),
    ]
    .iter()
    .fold(text, |text, (pattern, mask)| {
        let pattern = Regex::new(pattern).expect("pattern");
        pattern.replace_all(&text, *mask).into_owned()
    })
}

#[test]
fn build_update_init_keep_options_exit_codes_and_layout() {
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

    let cases = recording["cases"].as_array().expect("cases");
    assert!(!cases.is_empty());
    for case in cases {
        let label = &case["label"];
        let text = |key: &str| case[key].as_str().expect("text");
        if let Some(append) = case.get("append") {
            let path = repo.join(append["path"].as_str().expect("path"));
            let mut source = std::fs::read_to_string(&path).expect("source");
            source.push_str(append["text"].as_str().expect("text"));
            std::fs::write(path, source).expect("append");
        }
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
        for (stream, shown) in [("stdout", &run.stdout), ("stderr", &run.stderr)] {
            assert_eq!(
                layout(shown, root),
                layout(text(stream), root),
                "{label}: {stream}"
            );
        }
    }
}
