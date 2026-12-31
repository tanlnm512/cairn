//! `memory capture` when no agent can extract, or the agent gives nothing.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::{DocFixture, Run, run_cairn};
use serde_json::Value;

const MARKER: &str = "PERIWINKLE";
const SKIPPED: &str = "Skipped memory extraction: no agent is available. \
                       Set CAIRN_LLM_BACKEND to droid, opencode or claude.\n";
#[cfg(unix)]
const NOTHING: &str = "No memories captured from this session.\n";

#[derive(Clone, Copy, Debug)]
enum Via {
    Argument,
    Stdin,
    Hook,
}

/// One case of the contract: what is configured, and what a run answers.
struct Row {
    backend: Option<&'static str>,
    /// Body of a stand-in `claude`; without one, no agent is on the path.
    agent: Option<&'static str>,
    exit: i32,
    stdout: &'static str,
    stderr: &'static str,
    /// All the session-end hook prints: it relays the output of a run that succeeds, else its errors.
    hook: &'static str,
}

const WITHOUT_AGENT: &[Row] = &[
    Row {
        backend: None,
        agent: None,
        exit: 0,
        stdout: SKIPPED,
        stderr: "",
        hook: SKIPPED,
    },
    Row {
        backend: Some("aider"),
        agent: None,
        exit: 0,
        stdout: SKIPPED,
        stderr: "",
        hook: SKIPPED,
    },
    Row {
        backend: Some("claude"),
        agent: None,
        exit: 0,
        stdout: "",
        stderr: "warning: backend 'claude' not on PATH; extraction skipped.\n",
        hook: "(no memories captured)\n",
    },
];

#[cfg(unix)]
const WITH_AGENT: &[Row] = &[
    Row {
        backend: Some("claude"),
        agent: Some("printf 'login required\\n' >&2\nexit 3"),
        exit: 1,
        stdout: "",
        stderr: "error: backend 'claude' failed: exited with status 3: login required; \
                 extraction skipped.\n",
        hook: "error: cairn exited 1: LLM backend 'claude' failed: exited with status 3: \
               login required; memory extraction skipped.\n",
    },
    Row {
        backend: Some("claude"),
        agent: Some("exit 0"),
        exit: 0,
        stdout: NOTHING,
        stderr: "",
        hook: NOTHING,
    },
    Row {
        backend: Some("claude"),
        agent: Some(r#"printf '%s\n' '{"type":"decision","title":"No body"}'"#),
        exit: 0,
        stdout: NOTHING,
        stderr: "warning: skipped 1 bad candidate from session fixture.\n",
        hook: NOTHING,
    },
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals")
}

/// The Baseline's store, an empty knowledge folder and, if given, a stand-in agent.
fn project(agent: Option<&str>) -> DocFixture {
    let fx = DocFixture::new("capture-skip");
    std::fs::copy(fixtures().join("baseline.kg"), &fx.db).expect("store");
    std::fs::create_dir_all(fx.ws.join("bin")).expect("bin folder");
    std::fs::create_dir_all(&fx.knowledge).expect("knowledge folder");
    #[cfg(unix)]
    if let Some(body) = agent {
        use std::os::unix::fs::PermissionsExt;
        let path = fx.write_ws("bin/claude", format!("#!/bin/sh\n{body}\n").as_bytes());
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    #[cfg(not(unix))]
    assert!(agent.is_none(), "stand-in agents are shell scripts");
    fx
}

/// Write the transcript as a client's session file; returns the session-end payload naming it.
fn session_payload(fx: &DocFixture, transcript: &str) -> String {
    let turns: Vec<Value> = serde_json::from_str(transcript).expect("transcript");
    let lines: String = turns
        .iter()
        .map(|turn| {
            let message = serde_json::json!({ "content": turn["content"] });
            let line = serde_json::json!({ "type": turn["role"], "message": message });
            format!("{line}\n")
        })
        .collect();
    let session = fx.write_ws("session.jsonl", lines.as_bytes());
    serde_json::json!({ "transcript_path": session, "session_id": "fixture" }).to_string()
}

/// Run one capture of `transcript`, by hand or through the session-end hook.
fn capture(fx: &DocFixture, backend: Option<&str>, via: Via, transcript: &str) -> Run {
    let mut env = vec![
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
        ("PATH", fx.ws.join("bin").display().to_string()),
    ];
    if let Some(backend) = backend {
        env.push(("CAIRN_LLM_BACKEND", backend.to_string()));
    }
    let mut args = vec!["memory", "capture", "--session-id", "fixture"];
    let stdin = match via {
        Via::Argument => {
            args.extend(["--session-transcript", transcript]);
            None
        }
        Via::Stdin => {
            args.push("--session-transcript-stdin");
            Some(transcript.to_string())
        }
        Via::Hook => {
            args = vec!["hooks", "run", "session_end"];
            env.push(("COLUMNS", "20".to_string()));
            env.push(("CLICOLOR_FORCE", "1".to_string()));
            Some(session_payload(fx, transcript))
        }
    };
    run_cairn(&fx.home, Some(&fx.ws), &env, &args, stdin.as_deref())
}

/// Every file under `dir` by its path, with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for item in std::fs::read_dir(dir).expect("folder") {
        let path = item.expect("folder item").path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            let bytes = std::fs::read(&path).expect("file");
            found.insert(path, bytes);
        }
    }
    found
}

/// The files of `fx` other than the store, which SQLite may rewrite on opening.
fn files_beside_the_store(fx: &DocFixture) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = files(&fx.home);
    found.retain(|path, _| !path.to_string_lossy().starts_with(&fx.db));
    found
}

fn assert_skipped(row: &Row) {
    let transcript = format!(r#"[{{"role":"user","content":"Remember {MARKER}."}}]"#);
    for via in [Via::Argument, Via::Stdin, Via::Hook] {
        let fx = project(row.agent);
        // The hook's input file is not something the run writes.
        session_payload(&fx, &transcript);
        let before = files_beside_the_store(&fx);
        let run = capture(&fx, row.backend, via, &transcript);
        let report = format!("{:?} {via:?}: {}", row.backend, run.report());
        let (exit, stdout, stderr) = match via {
            Via::Hook => (0, "", row.hook),
            _ => (row.exit, row.stdout, row.stderr),
        };
        assert_eq!(run.code, Some(exit), "{report}");
        assert_eq!(run.stdout, stdout, "{report}");
        assert_eq!(run.stderr, stderr, "{report}");
        assert_eq!(files_beside_the_store(&fx), before, "{report}");
        for (path, bytes) in files(&fx.home) {
            let stored = path.to_string_lossy().starts_with(&fx.db)
                && bytes.windows(MARKER.len()).any(|w| w == MARKER.as_bytes());
            assert!(!stored, "{report}: the transcript is in {}", path.display());
        }
    }
}

/// A draft without what differs from run to run, as the recording masks it.
#[cfg(unix)]
fn masked(text: &str) -> String {
    let masked: Vec<&str> = text
        .lines()
        .map(|line| {
            ["  at: ", "- date: ", "valid_from: ", "  by: cairn/"]
                .into_iter()
                .find(|key| line.starts_with(key))
                .unwrap_or(line)
        })
        .collect();
    masked.join("\n")
}

/// The drafts and the transcript-less hook run answer as the Baseline did.
#[cfg(unix)]
fn assert_recorded() {
    let path = fixtures().join("answers/capture.json");
    let text = std::fs::read_to_string(path).expect("recorded answers");
    let recorded: Vec<Value> = serde_json::from_str(&text).expect("JSON answers");
    let drafting = concat!(
        "printf '%s\\n' '{\"type\":\"decision\",\"title\":\"Capture recorded here\",",
        "\"body\":\"Refunds go to the first card.\",\"confidence\":0.8}'"
    );
    let transcript = r#"[{"role":"user","content":"Which card gets the refund?"}]"#;
    let setups = [
        ("drafts, transcript as an argument", Via::Argument),
        ("drafts, transcript on standard input", Via::Stdin),
        ("session-end hook, drafts", Via::Hook),
        ("session-end hook, no transcript", Via::Hook),
    ];
    for (setup, via) in setups {
        let expected = recorded.iter().find(|entry| entry["setup"] == setup);
        let expected = expected.unwrap_or_else(|| panic!("{setup} is not recorded"));
        let empty = setup == "session-end hook, no transcript";
        let fx = project(Some(drafting));
        let run = capture(
            &fx,
            Some("claude"),
            via,
            if empty { "[]" } else { transcript },
        );
        let case = &expected["cases"][0];
        assert_eq!(run.code.map(i64::from), case["exit"].as_i64(), "{setup}");
        // One draft is counted in the singular, but hook text keeps its plural.
        let [stdout, stderr] = ["stdout", "stderr"].map(|stream| {
            let recorded = case[stream].as_str().expect("recorded stream");
            match via {
                Via::Hook => recorded.to_string(),
                Via::Argument | Via::Stdin => recorded.replace(
                    "1 draft memories from session fixture; review them",
                    "1 draft memory from session fixture; review it",
                ),
            }
        });
        assert_eq!(run.stdout, stdout, "{setup}: {}", run.report());
        assert_eq!(run.stderr, stderr, "{setup}: {}", run.report());

        let written = expected["files"]["written"].as_array().expect("written");
        let mut drafts = files(&fx.knowledge_path());
        // The folder's own lock and log come with any write.
        drafts.retain(|path, _| !path.ends_with(".okf.lock") && !path.ends_with("log.md"));
        assert_eq!(drafts.len(), written.len(), "{setup}: {:?}", drafts.keys());
        for (draft, recorded) in drafts.values().zip(written) {
            let draft = String::from_utf8_lossy(draft);
            let content = recorded["content"].as_str().expect("content");
            assert_eq!(masked(&draft), masked(content), "{setup}");
        }
    }
}

#[test]
fn capture_without_a_useful_agent_says_so_and_queues_nothing() {
    for row in WITHOUT_AGENT {
        assert_skipped(row);
    }
    #[cfg(unix)]
    {
        for row in WITH_AGENT {
            assert_skipped(row);
        }
        assert_recorded();
    }
}
