//! Messages carry their prefix, counts and titles read right, and no state rests on colour.

use std::net::TcpListener;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::common::Run;
#[cfg(unix)]
use crate::fixture::Daemon;
use crate::fixture::Workspace;

type Env<'a> = &'a [(&'a str, &'a str)];

fn utf8(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

#[track_caller]
fn expect(
    workspace: &Workspace,
    dir: &Path,
    env: &[(&str, &str)],
    code: i32,
    args: &[&str],
) -> Run {
    let run = workspace.run_in(dir, env, args);
    assert_eq!(run.code, Some(code), "{args:?}: {}", run.report());
    run
}

/// A run that must end by itself; a server that did start is killed.
#[track_caller]
fn ends(workspace: &Workspace, args: &[&str]) -> Run {
    let mut child = workspace
        .command(&workspace.ws, &[], args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cairn");
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().expect("child state").is_none() {
        if Instant::now() > deadline {
            child.kill().expect("kill cairn");
            panic!("{args:?} kept running");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("wait for cairn");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn free_port() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("free port");
    let port = listener.local_addr().expect("address").port().to_string();
    (listener, port)
}

/// `run` with the hash embedder as the default choice, not as a configured one.
fn unconfigured(workspace: &Workspace, dir: &Path, args: &[&str]) -> Run {
    let output = workspace
        .command(dir, &[], args)
        .env_remove("CAIRN_EMBED_BACKEND")
        .output()
        .expect("spawn cairn");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// A repository folder of its own below the fixture's root, with these files.
fn repository(workspace: &Workspace, name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = workspace.empty.parent().expect("root").join(name);
    std::fs::create_dir_all(dir.join(".git")).expect("repo marker");
    for (path, text) in files {
        std::fs::write(dir.join(path), text).expect("source");
    }
    dir
}

/// Write a file the next run cannot read; false where the mode bits do not stop this runner.
#[cfg(unix)]
fn write_unreadable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::write(path, "def locked():\n    return 1\n").expect("source");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    std::fs::read(path).is_err()
}

#[test]
fn failures_are_marked_error() {
    let workspace = Workspace::new("style-failures");
    let (_held, port) = free_port();
    let ws = workspace.ws.as_path();
    let empty = workspace.empty.as_path();
    let read_only: Env = &[("CAIRN_READ_ONLY", "1")];
    let cases: [(&Path, Env, i32, &[&str], &str); 8] = [
        (ws, &[], 1, &["knowledge", "show", "nope"], "nope"),
        (ws, &[], 1, &["deps", "nope"], "unknown repo 'nope'"),
        (ws, &[], 2, &["task"], "was removed"),
        (empty, &[], 1, &["def", "save"], "cairn"),
        (
            empty,
            &[],
            1,
            &["index", "--workspace", utf8(empty)],
            "no source files",
        ),
        (
            ws,
            read_only,
            1,
            &["term", "add", "x", "--code", "y"],
            "CAIRN_READ_ONLY",
        ),
        (ws, &[], 1, &["serve", "run", "--port", &port], ""),
        (
            ws,
            &[],
            2,
            &["status", "--no-such-option"],
            "--no-such-option",
        ),
    ];
    let failed_step = Regex::new("^✗ [A-Za-z ]+ failed$").expect("pattern");

    for (dir, env, code, args, cause) in cases {
        let run = if args[0] == "serve" {
            ends(&workspace, args)
        } else {
            workspace.run_in(dir, env, args)
        };

        assert_eq!(run.code, Some(code), "{args:?}: {}", run.report());
        assert!(
            run.stderr.starts_with("error: ") && run.stderr.contains(cause),
            "{args:?}: {}",
            run.report()
        );
        for line in run.stdout.lines().chain(run.stderr.lines()) {
            for spelling in ["Error:", "ERROR:", "cairn: error:"] {
                assert!(!line.contains(spelling), "{args:?}: {}", run.report());
            }
            assert!(
                !line.contains('✗') || failed_step.is_match(line),
                "{args:?}: {}",
                run.report()
            );
        }
        if args.contains(&"--no-such-option") {
            assert!(run.stderr.contains("\nUsage: "), "{}", run.report());
        }
    }
}

/// Every message of `run` starts with its prefix.
#[track_caller]
fn assert_marked(run: &Run) {
    for line in run.stdout.lines().chain(run.stderr.lines()) {
        let old = ["Warning:", "Note:", "NOTE:"]
            .iter()
            .any(|spelling| line.trim_start().starts_with(spelling) || line.contains(spelling));
        assert!(!old, "{line:?} in {}", run.report());
    }
    for line in run.stdout.lines() {
        let message = ["error:", "warning:", "hint:"]
            .iter()
            .any(|prefix| line.starts_with(prefix));
        assert!(!message, "{line:?} on stdout in {}", run.report());
    }
    for line in run.stderr.lines() {
        assert!(!line.starts_with("! "), "{line:?} in {}", run.report());
    }
}

/// Exactly these messages, in order, each given by its start and a part of its text.
#[track_caller]
fn assert_messages(run: &Run, messages: &[(&str, &str)]) {
    assert_marked(run);
    let lines: Vec<&str> = run.stderr.lines().collect();
    assert_eq!(lines.len(), messages.len(), "{}", run.report());
    for (line, (prefix, part)) in lines.iter().zip(messages) {
        assert!(
            line.starts_with(prefix) && line.contains(part),
            "{line:?} is not {prefix:?} {part:?} in {}",
            run.report()
        );
    }
}

#[test]
fn warnings_and_hints_are_marked() {
    let workspace = Workspace::bare("style-warnings");
    let same: String = (0..51)
        .map(|n| format!("class C{n}:\n    def same(self):\n        pass\n\n"))
        .collect();
    std::fs::create_dir_all(workspace.ws.join("api/.git")).expect("repo marker");
    workspace.write("api/same.py", &same);
    // Nothing here defines the called name, so only name matches answer.
    workspace.write("api/jobs.py", "def run_jobs():\n    return send_remote()\n");
    let dir = workspace.ws.as_path();
    let run = |code, args: &[&str]| expect(&workspace, dir, &[], code, args);

    // Before anything can have stored an API key in this HOME.
    let (free, port) = free_port();
    drop(free);
    let refused = ends(
        &workspace,
        &["serve", "run", "--host", "0.0.0.0", "--port", &port],
    );
    assert_eq!(refused.code, Some(1), "{}", refused.report());
    assert_messages(&refused, &[("error: ", "without an API key")]);

    run(0, &["init"]);
    assert_messages(
        &run(0, &["init"]),
        &[
            ("warning: ", "graph already present"),
            ("hint: ", "cairn config"),
        ],
    );

    run(
        0,
        &["knowledge", "add", "--title", "Rule", "--body", "One rule."],
    );
    let search = run(0, &["search", "same"]);
    assert_messages(
        &search,
        &[
            ("warning: ", "results are keyword only"),
            ("hint: ", "token overlap"),
        ],
    );

    let embed = unconfigured(&workspace, dir, &["embed"]);
    assert!(embed.ok(), "{}", embed.report());
    assert_marked(&embed);
    let advice: Vec<&str> = embed.stderr.lines().collect();
    assert!(advice[0].starts_with("warning: "), "{}", embed.report());
    assert!(
        advice.len() > 1 && advice[1..].iter().all(|line| line.starts_with("hint: ")),
        "{}",
        embed.report()
    );

    assert_messages(
        &run(0, &["callers", "send_remote"]),
        &[("warning: ", "showing name matches")],
    );
    assert_messages(&run(0, &["def", "same"]), &[("warning: ", "capped at 50")]);
    assert_messages(
        &run(
            0,
            &[
                "uninstall-agents",
                "--client",
                "claude",
                "--scope",
                "workspace",
            ],
        ),
        &[("hint: ", "cairn hooks uninstall")],
    );

    // A client whose own command is missing leaves its registration behind.
    let no_programs = [("PATH", utf8(&workspace.empty))];
    for client in ["claude", "droid"] {
        let args = ["uninstall-agents", "--client", client, "--scope", "global"];
        let removal = expect(&workspace, dir, &no_programs, 0, &args);
        assert_marked(&removal);
        assert!(
            removal
                .stderr
                .lines()
                .any(|line| line.starts_with("warning: could not remove")),
            "{}",
            removal.report()
        );
    }

    for (args, answer) in [
        (
            &["def", "nothing_here"][..],
            "No definition found for 'nothing_here'.",
        ),
        (
            &["callers", "nothing_here"][..],
            "No callers found for 'nothing_here'.",
        ),
    ] {
        let nothing = run(1, args);
        assert_eq!(nothing.stderr.trim_end(), answer, "{}", nothing.report());
        assert_eq!(nothing.stdout, "", "{}", nothing.report());
    }

    #[cfg(unix)]
    assert_a_failed_download_warns(&workspace, dir);

    workspace.add_parse_errors(1);
    let details = run(0, &["status", "--details"]);
    let rows: Vec<&str> = details.stdout.lines().collect();
    let status = rows.iter().position(|line| *line == "! Parse errors: 1");
    let row = status.and_then(|at| rows.get(at + 1));
    assert!(
        row.is_some_and(|row| row.starts_with("  broken0.ts ")),
        "{}",
        details.report()
    );

    #[cfg(unix)]
    if write_unreadable(&dir.join("api/locked.py")) {
        let sync = run(1, &["sync"]);
        assert_marked(&sync);
        let rows: Vec<&str> = sync.stdout.lines().collect();
        let status = rows
            .iter()
            .position(|line| line.starts_with("! Synced with 1 error:"));
        let row = status.and_then(|at| rows.get(at + 1));
        assert!(
            row.is_some_and(|row| row.starts_with("  ") && row.contains("locked.py")),
            "{}",
            sync.report()
        );
    }
}

#[cfg(unix)]
fn assert_a_failed_download_warns(workspace: &Workspace, dir: &Path) {
    use std::os::unix::fs::PermissionsExt as _;

    let programs = repository(workspace, "programs", &[("curl", "#!/bin/sh\nexit 1\n")]);
    let curl = programs.join("curl");
    std::fs::set_permissions(curl, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let upgrade = expect(
        workspace,
        dir,
        &[("PATH", utf8(&programs))],
        1,
        &["upgrade"],
    );

    assert_messages(&upgrade, &[("warning: ", "cannot reach GitHub Releases")]);
}

/// The id of the knowledge entry without a title.
const UNTITLED_ENTRY: &str = "knowledge/business-rule/untitled";
const UNTITLED_MEMORY: &str = "memory/tribal/untitled-000001";

/// Store a memory, then the same one again without a title under [`UNTITLED_MEMORY`].
fn add_untitled_memory(workspace: &Workspace) {
    let recorded = workspace.cairn(&[
        "memory",
        "record",
        "pattern",
        "Draft title",
        "--body",
        "Guard `beta` against an empty order.",
    ]);
    let id = recorded
        .split_whitespace()
        .find(|word| word.starts_with("memory/"))
        .expect("memory id");
    let stored = workspace.knowledge_folder().join(format!("{id}.md"));
    let untitled: String = std::fs::read_to_string(&stored)
        .expect("memory")
        .lines()
        .filter(|line| !line.starts_with("title:") && !line.starts_with("description:"))
        .map(|line| format!("{line}\n"))
        .collect();
    let bare = workspace
        .knowledge_folder()
        .join(format!("{UNTITLED_MEMORY}.md"));
    std::fs::write(bare, untitled).expect("untitled memory");
    std::fs::remove_file(stored).expect("titled memory");
}

fn write_entry(workspace: &Workspace, id: &str, text: &str) {
    let path = workspace.knowledge_folder().join(format!("{id}.md"));
    std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
    std::fs::write(path, text).expect("entry");
}

/// A workspace with `count` repositories, files, pages, memories and linked entries.
fn counted(count: usize) -> Workspace {
    let workspace = Workspace::bare(&format!("style-count-{count}"));
    let names = ["api", "money"];
    for name in &names[..count] {
        std::fs::create_dir_all(workspace.ws.join(name).join(".git")).expect("repo marker");
    }
    // `count` hops lead from `alpha` to the end of the chain.
    let second = if count == 2 { "gamma();" } else { "" };
    workspace.write(
        "api/a.ts",
        &format!(
            "export function alpha() {{ beta(); }}\n\
             export function beta() {{ {second} }}\n\
             export function gamma() {{}}\n"
        ),
    );
    if count == 2 {
        workspace.write("money/b.ts", "export function delta() {}\n");
    }
    for n in 0..count {
        workspace.write(
            &format!("docs/guide{n}.md"),
            &format!("# Guide {n}\n\nText.\n"),
        );
    }
    workspace.cairn(&["index", "--workspace", utf8(&workspace.ws)]);
    workspace.cairn(&["knowledge", "import", "docs"]);
    let mut targets = String::new();
    for n in 0..count {
        let title = format!("Rule {n}");
        let body = "An order calls `beta`.";
        workspace.cairn(&[
            "knowledge",
            "add",
            "--title",
            &title,
            "--body",
            body,
            "--type",
            "spec",
        ]);
        targets.push_str(&format!("See knowledge/spec/rule-{n}.\n"));
    }
    write_entry(
        &workspace,
        UNTITLED_ENTRY,
        &format!(
            "---\ntype: Knowledge-business-rule\ndoc_status: active\naffects_repos:\n- api\n---\n\nOrder rules.\n{targets}"
        ),
    );
    add_untitled_memory(&workspace);
    if count == 2 {
        let body = "Call `beta` once.";
        workspace.cairn(&["memory", "record", "pattern", "Once", "--body", body]);
    }
    workspace.cairn(&["term", "add", "order", "--code", "alpha"]);
    workspace
}

/// What the commands that list or count entries print for a [`counted`] workspace.
struct Printed(Vec<(String, Run)>);

impl Printed {
    fn run(&mut self, workspace: &Workspace, code: i32, args: &[&str]) {
        let run = expect(workspace, &workspace.ws, &[], code, args);
        self.0.push((args.join(" "), run));
    }

    fn of(&self, command: &str) -> &str {
        let found = self.0.iter().find(|(args, _)| args == command);
        &found
            .unwrap_or_else(|| panic!("{command} did not run"))
            .1
            .stdout
    }

    #[track_caller]
    fn shows(&self, command: &str, text: &str) {
        let printed = self.of(command);
        assert!(
            printed.contains(text),
            "{command}: no {text:?} in {printed}"
        );
    }

    /// Every line of `command` that names `id` names it once, and one does.
    #[track_caller]
    fn names_once(&self, command: &str, id: &str) {
        // Windows writes a store path with its own separator.
        let printed = self.of(command).replace('\\', "/");
        let counts: Vec<usize> = printed
            .lines()
            .map(|line| line.matches(id).count())
            .filter(|count| *count > 0)
            .collect();
        assert!(
            !counts.is_empty() && counts.iter().all(|count| *count == 1),
            "{command}: {id} in {printed}"
        );
    }
}

fn printed(count: usize) -> Printed {
    let workspace = counted(count);
    let ws = utf8(&workspace.ws).to_string();
    let end = if count == 2 { "gamma" } else { "beta" };
    let mut out = Printed(Vec::new());
    for args in [
        &["index", "--workspace", &ws][..],
        &["status"],
        &["census"],
        &["path", "--from", "alpha", "--to", end],
        &["map"],
        &["tree", "api"],
        &["impact", "beta"],
        &["grep", "beta"],
        &["search", "beta"],
        &["search", "order"],
        &["knowledge", "list"],
        &["knowledge", "show", UNTITLED_ENTRY],
        &["knowledge", "related", UNTITLED_ENTRY],
        &["knowledge", "related", "knowledge/spec/rule-0"],
        &["knowledge", "impact", "order"],
        &["knowledge", "chain", UNTITLED_ENTRY],
        &["knowledge", "islands"],
        &["knowledge", "rebuild"],
        &["knowledge", "import", "--dry-run", "docs"],
        &["memory", "list"],
        &["memory", "stats"],
        &["memory", "timeline", "beta"],
        &["memory", "embed"],
        &["memory", "reflect"],
        &["memory", "decay"],
        &["memory", "consolidate"],
        &["memory", "batch-critic"],
        &["memory", "purge", "--dry-run"],
        &["embed"],
        &["term", "list"],
        &["hooks", "install"],
        &["hooks", "uninstall"],
        &["uninstall", "--dry-run"],
    ] {
        out.run(&workspace, 0, args);
    }
    workspace.add_parse_errors(count);
    #[cfg(unix)]
    {
        let _daemon = Daemon::start(&workspace);
        out.run(&workspace, 0, &["doctor"]);
    }
    out.run(&workspace, 0, &["status", "--details"]);

    workspace.write(
        "api/a.ts",
        "export function alpha() {}\nexport function beta() {}\n",
    );
    out.run(&workspace, 0, &["sync"]);
    #[cfg(unix)]
    {
        let locked: Vec<bool> = (0..count)
            .map(|n| write_unreadable(&workspace.ws.join(format!("api/locked{n}.py"))))
            .collect();
        if locked.iter().all(|locked| *locked) {
            out.run(&workspace, 1, &["sync"]);
            let noun = if count == 1 { "error" } else { "errors" };
            let (_, sync) = out.0.last().expect("sync run");
            let status = format!("! Synced with {count} {noun}: ");
            assert!(sync.stdout.contains(&status), "{}", sync.report());
        }
    }
    for n in 0..count {
        let broken = format!("knowledge/spec/broken-{n}");
        write_entry(&workspace, &broken, "---\ntitle: Broken\n---\n\nbody\n");
    }
    out.run(&workspace, 1, &["validate"]);
    out
}

#[test]
fn counts_and_missing_titles_read_correctly() {
    let banned = Regex::new(r"\bNone\b|\((s|es|ies)\)").expect("pattern");
    let one_of_many = Regex::new(
        r"\b1 ([a-z]+ )?(repos|files|symbols|edges|pages|hops|errors|links|docs|memories|concepts|entries|passages|documents|hits|neighbours|islands|matches|callers|tools|events|routes|steps|texts|chunks|drafts|terms|refs|references)\b",
    )
    .expect("pattern");

    for count in [1, 2] {
        let out = printed(count);
        for (command, run) in &out.0 {
            for line in run.stdout.lines().chain(run.stderr.lines()) {
                // The progress bar keeps its unit.
                if line.contains('█') || line.contains('░') {
                    continue;
                }
                assert!(!banned.is_match(line), "{command}: {line:?}");
                assert!(!one_of_many.is_match(line), "{command}: {line:?}");
            }
        }

        let noun = |one: &'static str, many: &'static str| {
            format!("{count} {}", if count == 1 { one } else { many })
        };
        let ws_index = out.0[0].0.clone();
        out.shows(&ws_index, &noun("file in", "files in"));
        out.shows("status", &noun("repo ·", "repos ·"));
        out.shows("status", &noun("page", "pages"));
        let end = if count == 2 { "gamma" } else { "beta" };
        out.shows(
            &format!("path --from alpha --to {end}"),
            &noun("hop)", "hops)"),
        );
        let related = format!("knowledge related {UNTITLED_ENTRY}");
        out.shows(&related, &noun("neighbour", "neighbours"));
        out.shows("memory timeline beta", &noun("memory)", "memories)"));
        out.shows("hooks install", &noun("repo:", "repos:"));
        out.shows("status --details", &format!("! Parse errors: {count}\n"));
        #[cfg(unix)]
        out.shows("doctor", &noun("parse error", "parse errors"));
        out.shows(
            "validate",
            &noun("conformance error\n", "conformance errors\n"),
        );

        out.names_once("knowledge list", UNTITLED_ENTRY);
        out.names_once("knowledge impact order", UNTITLED_ENTRY);
        out.names_once("knowledge related knowledge/spec/rule-0", UNTITLED_ENTRY);
        out.names_once(&format!("knowledge chain {UNTITLED_ENTRY}"), UNTITLED_ENTRY);
        out.names_once("memory list", UNTITLED_MEMORY);
        out.names_once("memory timeline beta", UNTITLED_MEMORY);
        out.names_once("search order", UNTITLED_ENTRY);
        out.names_once("search order", UNTITLED_MEMORY);
        let title = format!("pattern  {UNTITLED_MEMORY}  (");
        out.shows("search order", &title);
        let shown = out.of(&format!("knowledge show {UNTITLED_ENTRY}"));
        assert!(
            shown.starts_with(&format!("{UNTITLED_ENTRY}\nbusiness-rule · active\n")),
            "{shown}"
        );
    }
}

/// `cairn.json` that asks for a SCIP index which is not there, so that `index` warns.
const MISSING_SCIP: &str =
    r#"{"repo_namespaces":{"@shop/money":"money"},"scip":{"indexes":{"typescript":"nope.scip"}}}"#;
const CITES_NOTHING: &str = "knowledge/spec/cites-nothing";
const COLOURS: [&str; 4] = ["1;32", "1;33", "1;31", "1;36"];

/// The fixture with something to pass, to warn about and to fail on.
fn mixed_states(tag: &str) -> Workspace {
    let workspace = Workspace::new(tag);
    let gone = "Call `Gone.missing` before save.";
    workspace.cairn(&["memory", "record", "pattern", "Old rule", "--body", gone]);
    write_entry(
        &workspace,
        CITES_NOTHING,
        "---\ntype: Knowledge-spec\ntitle: Cites nothing\n---\n\nSee `api/src/nope.ts`.\n",
    );
    workspace.write("cairn.json", MISSING_SCIP);
    workspace
}

/// Each coloured or bold stretch of `text` with its codes and the line that holds it.
#[track_caller]
fn styled(text: &str) -> Vec<(String, String, String)> {
    let stretch = Regex::new("\x1b\\[([0-9;]+)m([^\x1b]*)\x1b\\[0m").expect("pattern");
    let mut found = Vec::new();
    for line in text.lines() {
        // The option parser writes bold and red as two codes.
        let line = line.replace("\x1b[1m\x1b[31m", "\x1b[1;31m");
        let plain = stretch.replace_all(&line, "$2").into_owned();
        assert!(
            !plain.contains('\x1b'),
            "a code of another kind in {line:?}"
        );
        for codes in stretch.captures_iter(&line) {
            found.push((codes[1].to_string(), codes[2].to_string(), plain.clone()));
        }
    }
    found
}

#[test]
fn colour_is_used_only_where_allowed() {
    let workspace = mixed_states("style-colour");
    let headings = [
        r"(Indexing|Initializing|Census of) .+",
        r"repo_namespaces \(.+\)",
        r"scip (indexes|generated|commands)",
        r"Registry .+",
        r"By (repo|kind)|edge sources|Skipped by reason",
        r"Token usage \(.+\)|Build runs|Lock contention by site|Quality signals|Never called \(\d+\)",
        r#"\d+ hits? for ".*""#,
        r"Depth \d+ \(\d+\)|Inferred \(\d+\).*|Knowledge \(\d+\):?|Memory: .+",
        r"Blast radius|Area: .+|path \d+ \(.+\)",
        r"Repository .+|Workspace hotspots|.+ depends on|Dependents of .+",
        r"\S+:\S+ .+ \(in-degree \d+\)",
        r"(Story|Entry|Steps|Criteria|Diagram|Other candidates).*",
        r"Context for .+|Entries|Code|Not linked",
        r"Knowledge impact: .+|\d+ islands? worth linking|Supersede chain for .+|Timeline for .+",
        r"Orders are saved once",
        r"\d+ conformance errors?|(found|marked) \d+ stale concepts?",
        r"Save flow \(knowledge/workflow/save-flow\)|Sync preview for .+",
        r"cairn daemon: (HEALTHY|UNHEALTHY|not running)|fix actions: \d+",
        r"Cairn Uninstaller .+|Agent integrations|Git hooks|Graph and knowledge data|cairn binary|Never removed",
        r"Clients|Installing for .+|claude|cross-tool \(.+\)",
        r"Usage:",
    ];
    let table_headers = [
        r"repo +count|kind +count|reason +count",
        r"tool +calls +.+|kind +started +.+|site +count +last seen",
        r"client +found +reason +cairn|tier +memories +avg score",
    ];
    let shape = |patterns: &[&str]| {
        Regex::new(&format!("^ *(?:{})$", patterns.join("|"))).expect("pattern")
    };
    let heading = shape(&headings);
    let header = shape(&table_headers);
    let mut seen = std::collections::BTreeSet::new();
    let mut check = |args: &[&str], run: &Run| {
        for (codes, text, line) in styled(&run.stdout).into_iter().chain(styled(&run.stderr)) {
            let allowed = match codes.as_str() {
                "1" if text == "Usage:" => line.starts_with(&text),
                "1" => {
                    let whole = line.trim_start() == text.trim_start();
                    whole && (heading.is_match(&line) || header.is_match(&line))
                }
                "1;32" => ["✓", "PASS", "✓ PASS"].contains(&text.as_str()),
                "1;33" => ["!", "WARN", "! WARN", "warning:"].contains(&text.as_str()),
                "1;31" => ["✗", "FAIL", "✗ FAIL", "error:"].contains(&text.as_str()),
                "1;36" => text == "hint:",
                _ => false,
            };
            let start = line.trim_start();
            let after_sign = start.split_once(' ').map_or("", |(_, rest)| rest);
            let word = ["PASS", "WARN", "FAIL"].contains(&text.as_str());
            let leads =
                codes == "1" || start.starts_with(&text) || (word && after_sign.starts_with(&text));
            assert!(
                allowed && leads,
                "{args:?}: {codes} on {text:?} in {line:?}"
            );
            seen.insert(codes);
        }
    };
    let mut coloured = |dir: &Path, args: &[&str]| {
        let all: Vec<&str> = ["--color", "always"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let run = workspace.run_in(dir, &[("CAIRN_TELEMETRY", "on")], &all);
        check(args, &run);
        run
    };

    let ws = workspace.ws.as_path();
    let fresh = repository(
        &workspace,
        "fresh",
        &[("one.py", "def one():\n    return 1\n")],
    );
    let empty = workspace.empty.as_path();
    coloured(&fresh, &["init"]);
    coloured(&fresh, &["init"]);
    coloured(empty, &["index", "--workspace", utf8(empty)]);
    coloured(ws, &["index", "--workspace", utf8(ws)]);
    workspace.add_parse_errors(1);
    let save = "orders.service.OrderService.create";
    let entry = "knowledge/business-rule/orders-are-saved-once";
    for args in [
        &["status"][..],
        &["status", "--details"],
        &["sync"],
        &["census"],
        &["config"],
        &["config", "--list"],
        &["search", "order"],
        &["search", "order", "--include-callers"],
        &["def", "save"],
        &["def", "nothing_here"],
        &["callers", "add"],
        &["callees", "create"],
        &["impact", "Money"],
        &["impact", "--diff"],
        &["path", "--from", "create", "--to", "create"],
        &["grep", "save"],
        &["map"],
        &["tree", "api"],
        &["deps", "api"],
        &["deps", "nope"],
        &["context", "api/src/orders.service.ts"],
        &["story", "Create an order"],
        &["skill", "generate", save],
        &["knowledge", "list"],
        &["knowledge", "show", entry],
        &["knowledge", "show", "nope"],
        &["knowledge", "related", entry],
        &["knowledge", "impact", "order"],
        &["knowledge", "chain", entry],
        &["knowledge", "islands"],
        &["knowledge", "rebuild"],
        &[
            "knowledge",
            "workflow",
            "add",
            "--title",
            "Save flow",
            "--step",
            "save::writes",
        ],
        &["knowledge", "workflow", "trace", "Save flow"],
        &["knowledge", "workflow", "sync", "--all", "--dry-run"],
        &["memory", "list"],
        &["memory", "stats"],
        &["memory", "timeline", "save"],
        &["term", "list"],
        &["validate"],
        &["validate-paths"],
        &["verify", entry],
        &["verify", CITES_NOTHING],
        &["hooks", "install"],
        &["hooks", "uninstall"],
        &["embed"],
        &["checkpoint"],
        &["metrics"],
        &["metrics", "--builds"],
        &["metrics", "--quality"],
        &["metrics", "--unused"],
        &["serve", "status", "--port", "1"],
        &[
            "install-agents",
            "--dry-run",
            "--client",
            "claude",
            "--scope",
            "workspace",
            "--yes",
        ],
        &[
            "uninstall-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
        ],
        &["uninstall", "--dry-run"],
        &["task"],
        &["status", "--no-such-option"],
    ] {
        coloured(ws, args);
    }

    #[cfg(unix)]
    {
        let _daemon = Daemon::start(&workspace);
        coloured(ws, &["doctor"]);
        coloured(ws, &["doctor", "--fix"]);
        coloured(empty, &["doctor"]);
    }
    for codes in COLOURS.into_iter().chain(["1"]) {
        assert!(seen.contains(codes), "no {codes} in {seen:?}");
    }
}

/// The lines of a run without colour, standard output first.
#[track_caller]
fn plain(workspace: &Workspace, dir: &Path, args: &[&str]) -> Vec<String> {
    let mut answers = Vec::new();
    let never: Vec<&str> = ["--color", "never"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let forced = [("NO_COLOR", "1"), ("CLICOLOR_FORCE", "1")];
    for run in [
        workspace.run_in(dir, &[], &never),
        workspace.run_in(dir, &forced, args),
    ] {
        let text = run.combined();
        assert!(!text.contains('\x1b'), "{args:?}: {}", run.report());
        answers.push(text.lines().map(str::to_string).collect::<Vec<_>>());
    }
    answers.pop().expect("one answer per setting")
}

#[track_caller]
fn assert_line_starts(lines: &[String], start: &str) {
    assert!(
        lines.iter().any(|line| line.starts_with(start)),
        "no line starts with {start:?} in {lines:#?}"
    );
}

#[test]
fn every_state_has_a_sign_or_word() {
    let workspace = mixed_states("style-states");
    let ws = workspace.ws.as_path();
    let empty = workspace.empty.as_path();
    let fresh = repository(
        &workspace,
        "fresh",
        &[("one.py", "def one():\n    return 1\n")],
    );

    let built = plain(&workspace, ws, &["index", "--workspace", utf8(ws)]);
    assert_line_starts(&built, "✓ Indexed ");
    assert_line_starts(&built, "warning: ");
    let failed = plain(&workspace, empty, &["index", "--workspace", utf8(empty)]);
    assert_line_starts(&failed, "✗ Census failed");
    assert_line_starts(&failed, "error: ");

    workspace.cairn(&["sync"]);
    let synced = plain(&workspace, ws, &["sync"]);
    assert_line_starts(&synced, "✓ ");

    // The second `init` of `plain` finds the graph of the first.
    let again = plain(&workspace, &fresh, &["init"]);
    assert_line_starts(&again, "warning: ");
    assert_line_starts(&again, "hint: ");

    let hits = plain(&workspace, ws, &["search", "save", "--scope", "memory"]);
    let stale: Vec<&String> = hits
        .iter()
        .filter(|line| line.ends_with(" [STALE]"))
        .collect();
    let current = hits
        .iter()
        .filter(|line| line.starts_with("memory  ") && !line.contains("[STALE]"))
        .count();
    assert!(stale.len() == 1 && current > 0, "{hits:#?}");

    let entry = "knowledge/business-rule/orders-are-saved-once";
    assert_line_starts(&plain(&workspace, ws, &["verify", entry]), "[OK] ");
    assert_line_starts(
        &plain(&workspace, ws, &["verify", CITES_NOTHING]),
        "[FAIL] ",
    );

    #[cfg(unix)]
    {
        let _daemon = Daemon::start(&workspace);
        let checks = plain(&workspace, ws, &["doctor"]);
        assert_line_starts(&checks, "✓ PASS ");
        assert_line_starts(&checks, "! WARN ");
        assert_line_starts(&plain(&workspace, empty, &["doctor"]), "✗ FAIL ");

        if write_unreadable(&ws.join("api/locked.py")) {
            let errors = plain(&workspace, ws, &["sync"]);
            assert_line_starts(&errors, "! Synced with 1 error: ");
        }
    }
}

#[test]
fn colour_settings_work_as_before() {
    let workspace = Workspace::new("style-settings");
    let ws = utf8(&workspace.ws);
    let force = ("CLICOLOR_FORCE", "1");
    let cases: [(&str, Env, bool); 13] = [
        ("auto", &[], false),
        ("auto", &[("NO_COLOR", "")], false),
        ("auto", &[("NO_COLOR", "1")], false),
        ("auto", &[force], true),
        ("auto", &[("CLICOLOR_FORCE", "0")], false),
        ("auto", &[("CLICOLOR", "0")], false),
        ("auto", &[("NO_COLOR", "1"), force], false),
        ("auto", &[("NO_COLOR", ""), force], true),
        ("auto", &[("CLICOLOR", "0"), force], true),
        ("auto", &[("CLICOLOR", "0"), ("CLICOLOR_FORCE", "0")], false),
        ("always", &[("NO_COLOR", "1"), ("CLICOLOR", "0")], true),
        ("always", &[("CLICOLOR_FORCE", "0")], true),
        ("never", &[force], false),
    ];

    for (mode, env, colour) in cases {
        // `index` prints a heading and a sign; a second `init` prints a warning.
        let index = ["--color", mode, "index", "--workspace", ws];
        let built = expect(&workspace, &workspace.ws, env, 0, &index);
        let again = expect(
            &workspace,
            &workspace.ws,
            env,
            0,
            &["--color", mode, "init"],
        );
        let case = format!(
            "--color {mode} {env:?}: {} {}",
            built.report(),
            again.report()
        );
        if colour {
            assert!(built.stdout.starts_with("\x1b[1mIndexing "), "{case}");
            assert!(
                built.stdout.contains("\x1b[1;32m✓\x1b[0m Indexed "),
                "{case}"
            );
            assert!(
                again.stderr.starts_with("\x1b[1;33mwarning:\x1b[0m "),
                "{case}"
            );
        } else {
            let text = built.combined() + &again.combined();
            assert!(!text.contains('\x1b'), "{case}");
            assert!(built.stdout.starts_with("Indexing "), "{case}");
            assert!(built.stdout.contains("\n✓ Indexed "), "{case}");
            assert!(again.stderr.starts_with("warning: "), "{case}");
        }
    }
}
