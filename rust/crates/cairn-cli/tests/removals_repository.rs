//! The removed and the old names the repository may no longer offer.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{Fixture, cairn_command, run_cairn};
use regex::Regex;
use serde_json::json;

fn root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize()
        .unwrap_or_else(|err| panic!("{}: {err}", root.display()))
}

fn git(args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(root())
        .output()
        .unwrap_or_else(|err| panic!("git {args:?}: {err}"));
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8 from git")
}

/// Every form in which a reader would type a removed name, with planted examples of it.
const REMOVED_FORMS: [(&str, &[&str]); 17] = [
    (r"\bcairn compass\b", &["Run cairn compass now."]),
    (
        r"\bcompass (generate|list|validate|gaps|flow-gaps|flow)\b",
        &[
            "compass generate shop",
            "compass list",
            "compass validate",
            "compass gaps",
            "compass flow-gaps",
            "`compass flow`",
        ],
    ),
    (
        r"\bwiki (generate|status|retry|export|enrich)\b",
        &[
            "cairn wiki generate",
            "wiki status",
            "wiki retry",
            "wiki export",
            "wiki enrich",
        ],
    ),
    // `[cairn task: ...]` heads a prompt to an agent and is no command.
    (
        r"(^|[^\[])\bcairn task\b",
        &["cairn task list", "Use `cairn task`."],
    ),
    (
        r"\bcairn dataflow\b|\bdataflow (build|lookup)\b",
        &["cairn dataflow", "dataflow build", "dataflow lookup x"],
    ),
    (r"\bcairn pack\b", &["cairn pack --task x"]),
    (
        r"\bcairn review\b|\breview --(base|pre-submit|capture|gate)\b",
        &[
            "cairn review",
            "review --base main",
            "review --pre-submit",
            "review --capture-event",
            "review --gate",
        ],
    ),
    (
        r"--(fuzzy|all-stores|guard|polish)\b",
        &[
            "callers --fuzzy x",
            "search --all-stores q",
            "impact --guard",
            "skill generate --polish",
        ],
    ),
    (r"\bmetrics\b.*--tasks\b", &["cairn metrics --tasks"]),
    (
        r"\bimpact\b.*--threshold\b",
        &["cairn impact x --threshold 5"],
    ),
    (r"\bget_compass\b", &["call get_compass first"]),
    (
        r#"\bfuzzy=|"fuzzy"\s*:"#,
        &["pass fuzzy=true", r#""fuzzy": true"#],
    ),
    (r"\ball_stores\b", &["search with all_stores"]),
    (
        r"\bCAIRN_DATAFLOW_MAX_SYMBOLS\b",
        &["set CAIRN_DATAFLOW_MAX_SYMBOLS=1"],
    ),
    (
        r"\ball-stores\.svg\b|\bcontext-pack\b",
        &["diagrams/all-stores.svg", "context-pack.svg"],
    ),
    (r"\bwiki-lifecycle\b", &["diagrams/wiki-lifecycle.svg"]),
    (r"\bcritic-loop\b", &["diagrams/critic-loop.svg"]),
];

/// What stays and reads much like a removed name.
const KEPT_WORDS: [&str; 5] = [
    "showing fuzzy name-match candidates",
    "0 precise callers; fuzzy candidates follow",
    "cairn search --threshold 0.5 refund",
    "[cairn task: memory-extract]",
    "the review queue of cairn knowledge review",
];

struct RemovedNames(Vec<Regex>);

impl RemovedNames {
    fn new() -> RemovedNames {
        let forms = REMOVED_FORMS
            .iter()
            .map(|(form, _)| Regex::new(form).expect(form));
        RemovedNames(forms.collect())
    }

    /// Each line of `text` that names a removed name and is not the line that says it was removed.
    fn presented(&self, place: &str, text: &str) -> Vec<String> {
        text.lines()
            .enumerate()
            .filter(|(_, line)| !line.contains("was removed; "))
            .filter(|(_, line)| self.0.iter().any(|form| form.is_match(line)))
            .map(|(number, line)| format!("{place}:{}: {}", number + 1, line.trim()))
            .collect()
    }
}

/// The documents, sources, agent files and dashboard assets a reader or an agent is shown.
fn shown_files() -> Vec<(String, String)> {
    let listed = git(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
        "docs",
        "README.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "extensions/vscode",
        "rust/crates/cairn-build/src",
        "rust/crates/cairn-cli/src",
        "rust/crates/cairn-cli/templates",
        "rust/crates/cairn-cli/dashboard-assets",
        "rust/crates/cairn-daemon/src",
        "rust/crates/cairn-parse/src",
        "rust/crates/cairn-query/src",
        "rust/crates/cairn-store/src",
    ]);
    // Decision records, the removal lines themselves, and files of older releases or of tests.
    let exempt = [
        "docs/adr/",
        "extensions/vscode/test/",
        "rust/crates/cairn-cli/src/removed.rs",
        "rust/crates/cairn-cli/src/agent_install/testdata/",
        "rust/crates/cairn-daemon/src/removed.rs",
    ];
    listed
        .split('\0')
        .filter(|path| !path.is_empty())
        .filter(|path| !exempt.iter().any(|prefix| path.starts_with(prefix)))
        .filter_map(|path| {
            let text = std::fs::read_to_string(root().join(path)).ok()?;
            Some((path.to_string(), text))
        })
        .collect()
}

/// The command names of the root help.
fn root_commands(help: &str) -> Vec<&str> {
    help.lines()
        .skip_while(|line| *line != "Graph store")
        .take_while(|line| !line.starts_with("Run "))
        .filter_map(|line| line.strip_prefix("  "))
        .filter(|row| !row.starts_with(' '))
        .filter_map(|row| row.split_whitespace().next())
        .collect()
}

/// The names under `Commands:` in a group's help.
fn group_commands(help: &str) -> Vec<&str> {
    help.lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("  "))
        .filter(|row| !row.starts_with(' '))
        .filter_map(|row| row.split_whitespace().next())
        .filter(|name| *name != "help")
        .collect()
}

/// Every help text of the program, by the command that prints it.
fn help_texts(home: &Path) -> Vec<(String, String)> {
    let help = |command: &[String]| {
        let mut args: Vec<&str> = command.iter().map(String::as_str).collect();
        args.push("--help");
        let env: [(&str, &str); 1] = [("COLUMNS", "300")];
        let run = run_cairn(home, Some(home), &env, &args, None);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    };
    let root = help(&[]);
    let mut pending: Vec<Vec<String>> = root_commands(&root)
        .into_iter()
        .map(|name| vec![name.to_string()])
        .collect();
    assert!(pending.len() > 30, "root help lists {pending:?}");
    let mut texts = vec![("cairn --help".to_string(), root)];
    while let Some(command) = pending.pop() {
        let text = help(&command);
        for name in group_commands(&text) {
            pending.push([command.as_slice(), &[name.to_string()]].concat());
        }
        texts.push((format!("cairn {} --help", command.join(" ")), text));
    }
    texts
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The MCP server instructions, and the tool list with its schemas.
fn mcp_texts(fx: &Fixture) -> Vec<(String, String)> {
    let free = TcpListener::bind("127.0.0.1:0").expect("free port");
    let address: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let port = address.port().to_string();
    let args = [
        "serve",
        "run",
        "--allow-writes",
        "--db",
        &fx.db,
        "--port",
        &port,
    ];
    let env: [(&str, &str); 0] = [];
    let mut command = cairn_command(&fx.home, Some(&fx.ws), &env, &args);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut server = Server(command.spawn().expect("start the server"));
    let started = Instant::now();
    while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
        let exited = server.0.try_wait().expect("server state");
        assert!(exited.is_none(), "the server exited: {exited:?}");
        assert!(started.elapsed() < Duration::from_secs(30), "no server");
        std::thread::sleep(Duration::from_millis(50));
    }

    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {"name": "removed-words", "version": "0"},
    }});
    let headers = [
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    let body = request.to_string();
    let response =
        mcp::http_request(address, "POST", "/mcp", &headers, Some(&body)).expect("initialize");
    let instructions = mcp::parse_messages(&response.body)
        .iter()
        .find_map(|message| message["result"]["instructions"].as_str())
        .expect("instructions")
        .to_string();

    let mut client = mcp::McpClient::connect(address).expect("client");
    client.initialize();
    let tools = client.list_tools_raw();
    assert!(tools.len() > 10, "{} tools listed", tools.len());
    let listed = serde_json::to_string_pretty(&tools).expect("tool list");
    vec![
        ("MCP instructions".to_string(), instructions),
        ("MCP tools/list".to_string(), listed),
    ]
}

#[test]
fn nothing_presents_a_removed_name_as_working() {
    let names = RemovedNames::new();
    for (form, (_, examples)) in names.0.iter().zip(REMOVED_FORMS) {
        for example in examples {
            assert!(form.is_match(example), "{form} misses {example:?}");
        }
    }
    for kept in KEPT_WORDS {
        let found = names.presented("kept", kept);
        assert!(found.is_empty(), "{found:?}");
    }

    let files = shown_files();
    assert!(files.len() > 200, "only {} files read", files.len());
    let fx = Fixture::new("removed-words");
    fx.build();
    let shown = files
        .into_iter()
        .chain(help_texts(&fx.home))
        .chain(mcp_texts(&fx));
    let hits: Vec<String> = shown
        .flat_map(|(place, text)| names.presented(&place, &text))
        .collect();
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}

const COMMAND_PATHS: [&str; 3] = ["rust/crates/", "scripts/", ".github/"];

struct OldForm {
    pattern: String,
    /// Where the form reads as a command; empty for everywhere.
    under: &'static [&'static str],
    planted: &'static [&'static str],
}

// Patterns and examples are written so that no search for old names finds them here.
fn old_forms() -> [OldForm; 5] {
    let names = "build|update|stats|blast|wiki";
    let next_line = r"[ \t]*\\?\r?\n[ \t]*(//[/!]?|#|>|\*)?[ \t]*";
    let form = |pattern: String, planted| OldForm {
        pattern,
        under: &[],
        planted,
    };
    [
        form(
            format!(r#"cairn(\.exe)?['")}}]* +({names})\b"#),
            &[
                concat!("Run cairn ", "build first."),
                concat!("cairn.exe ", "stats"),
                concat!("{cairn} ", "update --repo x"),
                concat!("\"$CAIRN\"/cairn ", "blast"),
                concat!("cairn ", "wiki import notes/"),
            ],
        ),
        form(
            r"knowledge +ingest\b".to_string(),
            &[concat!("cairn knowledge ", "ingest --dir d")],
        ),
        form(
            format!(r"`({names})\b"),
            &[concat!("`", "stats` prints the rows")],
        ),
        form(
            format!(r"cairn(\.exe)?{next_line}({names})\b|knowledge{next_line}ingest\b"),
            &[
                concat!("run cairn\n", "blast"),
                concat!("run cairn \\\n    ", "build"),
                concat!("/// with knowledge\n/// ", "ingest"),
            ],
        ),
        OldForm {
            pattern: format!(r#""({names}|ingest)"|CAIRN\}}?"? +({names})\b"#),
            under: &COMMAND_PATHS,
            planted: &[
                concat!(".arg(\"", "stats\")"),
                concat!("\"$RS_CAIRN\" ", "build"),
                concat!("\"${CAIRN}\" ", "update"),
            ],
        },
    ]
}

/// The places where an old name may stand.
const OLD_NAME_PLACES: [&str; 27] = [
    // History and plans.
    "CHANGELOG.md",
    "docs/adr/",
    "plans/",
    // Removal lines, the hidden `update`, and the tests and saved cases that pin them.
    "rust/crates/cairn-cli/src/removed.rs",
    "rust/crates/cairn-cli/tests/agent_files_refresh.rs",
    "rust/crates/cairn-cli/tests/init_hooks.rs",
    "rust/crates/cairn-cli/tests/merges_once.rs",
    "rust/crates/cairn-cli/tests/removals_repository.rs",
    "rust/crates/cairn-cli/tests/removed_names.rs",
    "rust/crates/cairn-cli/tests/search_removal.rs",
    "rust/crates/cairn-cli/tests/update_file.rs",
    "rust/crates/cairn-cli/tests/wiki_documents_compat.rs",
    "rust/crates/xtask/src/cli_golden.rs",
    // Tests that run an earlier build or replay what one printed.
    "rust/crates/cairn-cli/tests/index_compat.rs",
    "rust/crates/cairn-cli/tests/index_performance.rs",
    "rust/crates/cairn-cli/tests/knowledge_import.rs",
    "rust/crates/cairn-cli/tests/knowledge_links_compat.rs",
    "rust/crates/cairn-cli/tests/merge_speed.rs",
    "rust/crates/cairn-cli/tests/status_details.rs",
    // Saved results, stored data, fixtures and files of older releases.
    "rust/golden/cli/cases.json",
    "rust/golden/mcp/",
    "rust/golden/flow/",
    "rust/golden/stores/",
    "rust/golden/dump/",
    "tests/fixtures/",
    "rust/crates/cairn-cli/tests/fixtures/",
    "rust/crates/cairn-cli/src/agent_install/testdata/",
];

/// Lines where such a word is no Cairn command: the file and a part of the line.
const NOT_COMMANDS: [(&str, &str); 42] = [
    ("docs/architecture-diagrams.md", "`graph`, `blast`)"),
    ("docs/architecture-diagrams.md", "`list` `stats` `digest`"),
    ("docs/cli-reference.md", "`list` / `digest` / `stats`"),
    ("docs/flows/business-flows.md", "is its hidden alias"),
    (
        "rust/crates/cairn-query/src/entry_links/update.rs",
        "[`update`]",
    ),
    (
        "rust/crates/cairn-build/tests/review_incremental_embed.rs",
        "`update` and the read path's repair",
    ),
    ("rust/crates/cairn-build/src/gitignore.rs", r#"&["build/"]"#),
    ("rust/crates/cairn-build/src/scanner.rs", r#""build","#),
    (
        "rust/crates/cairn-build/tests/review_incremental_embed.rs",
        r#"join("build")"#,
    ),
    (
        "rust/crates/cairn-cli/dashboard-assets/static/vis-network.min.js",
        "",
    ),
    (
        "rust/crates/cairn-cli/dashboard-assets/templates/_icons.html",
        r#"name == "wiki""#,
    ),
    (
        "rust/crates/cairn-cli/src/agent_install/git_hooks.rs",
        r#""build","#,
    ),
    (
        "rust/crates/cairn-cli/src/cmds_core/build_update.rs",
        r#""build","#,
    ),
    (
        "rust/crates/cairn-cli/src/cmds_core/tests.rs",
        r#"row.0, "build""#,
    ),
    (
        "rust/crates/cairn-cli/src/cmds_knowledge/args.rs",
        r#"long = "ingest""#,
    ),
    (
        "rust/crates/cairn-cli/src/cmds_lifecycle/tests.rs",
        r#"vec!["build".to_string()"#,
    ),
    (
        "rust/crates/cairn-cli/src/cmds_lifecycle/uninstall.rs",
        r#"| "wiki""#,
    ),
    (
        "rust/crates/cairn-cli/src/dashboard/env.rs",
        r#""update" =>"#,
    ),
    ("rust/crates/cairn-cli/src/dashboard/shell.rs", r#""wiki""#),
    (
        "rust/crates/cairn-cli/tests/context_links.rs",
        r#"["wiki","#,
    ),
    (
        "rust/crates/cairn-cli/tests/knowledge_links_shown.rs",
        r#"["wiki","#,
    ),
    (
        "rust/crates/cairn-cli/tests/knowledge_suggest.rs",
        r#""memory", "wiki"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/leftover_files.rs",
        r#"&["memory", "stats"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/output_baseline.rs",
        r#"["memory", "stats"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/output_baseline.rs",
        r#"&["wiki"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/output_baseline.rs",
        r#"&["update"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/output_style/layout.rs",
        r#"["memory", "stats"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/output_style/states.rs",
        r#"["memory", "stats"]"#,
    ),
    (
        "rust/crates/cairn-cli/tests/review_core_reads.rs",
        r#"kind == "build""#,
    ),
    (
        "rust/crates/cairn-cli/tests/review_core_reads.rs",
        r#""exclude": "build""#,
    ),
    (
        "rust/crates/cairn-cli/tests/wiki_documents_import.rs",
        r#"join("wiki")"#,
    ),
    (
        "rust/crates/cairn-daemon/tests/wiki_documents_mcp.rs",
        r#"join("wiki")"#,
    ),
    ("rust/crates/cairn-embed/src/tests.rs", r#""build""#),
    (
        "rust/crates/cairn-query/src/ingest/config.rs",
        r#"obj.get("ingest")"#,
    ),
    (
        "rust/crates/cairn-query/src/tools_flow/story_entry.rs",
        r#"titled("update")"#,
    ),
    (
        "rust/crates/cairn-query/src/tools_flow/story_text.rs",
        r#""update""#,
    ),
    (
        "rust/crates/xtask/src/bump.rs",
        r#"["update", "--workspace""#,
    ),
    (
        "rust/crates/xtask/src/comment_style.rs",
        r#"conflicts_with = "update""#,
    ),
    (
        "rust/crates/xtask/src/deps_baseline.rs",
        r#"json!("build")"#,
    ),
    ("rust/crates/xtask/src/flow_coverage.rs", r#"name: "build""#),
    (
        "rust/crates/xtask/src/module_map.rs",
        r#""parse", "build","#,
    ),
    ("rust/crates/xtask/src/parity.rs", r#""build","#),
];

struct OldNames {
    forms: Vec<(Regex, &'static [&'static str])>,
    look_alikes: Regex,
}

impl OldNames {
    fn new() -> OldNames {
        let forms = old_forms()
            .iter()
            .map(|form| (Regex::new(&form.pattern).expect("form"), form.under))
            .collect();
        // The graph gate command, the `wiki/` folder, module ids, file names and `expect` texts.
        let look_alikes =
            r#"build-graph|wiki/|`(build|blast)\.[a-z*]+|\.expect\("[a-z]+"\)|"build", "-"#;
        OldNames {
            forms,
            look_alikes: Regex::new(look_alikes).expect("look-alikes"),
        }
    }

    fn presented(&self, place: &str, text: &str) -> Vec<String> {
        if OLD_NAME_PLACES.iter().any(|at| place.starts_with(at)) {
            return Vec::new();
        }
        let lines: Vec<&str> = text.lines().collect();
        let read = self.look_alikes.replace_all(text, "");
        let mut hits = Vec::new();
        for (form, under) in &self.forms {
            if !under.is_empty() && !under.iter().any(|at| place.starts_with(at)) {
                continue;
            }
            for found in form.find_iter(&read) {
                let number = read[..found.start()].matches('\n').count();
                let line = lines[number];
                let excused = line.contains("was removed; ")
                    || NOT_COMMANDS
                        .iter()
                        .any(|(at, part)| place == *at && line.contains(part));
                if !excused {
                    hits.push(format!("{place}:{}: {}", number + 1, line.trim()));
                }
            }
        }
        hits
    }
}

fn repository_files() -> Vec<(String, String)> {
    let listed = git(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]);
    listed
        .split('\0')
        .filter(|path| !path.is_empty())
        .filter_map(|path| {
            let text = std::fs::read_to_string(root().join(path)).ok()?;
            Some((path.to_string(), text))
        })
        .collect()
}

#[test]
fn nothing_presents_an_old_name_as_working() {
    let names = OldNames::new();
    for (row, form) in old_forms().iter().enumerate() {
        let pattern = &names.forms[row].0;
        for example in form.planted {
            assert!(pattern.is_match(example), "{pattern} misses {example:?}");
            let found = names.presented("scripts/planted.sh", example);
            assert!(!found.is_empty(), "{example:?} passes the search");
        }
    }

    let files = repository_files();
    assert!(files.len() > 500, "only {} files read", files.len());
    let fx = Fixture::new("old-names");
    fx.build();
    let shown = files
        .into_iter()
        .chain(help_texts(&fx.home))
        .chain(mcp_texts(&fx));
    let hits: Vec<String> = shown
        .flat_map(|(place, text)| names.presented(&place, &text))
        .collect();
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}
