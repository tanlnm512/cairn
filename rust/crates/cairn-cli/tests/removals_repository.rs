//! The repository next to its state before the removals, and the names it may no longer offer.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{Fixture, cairn_command, run_cairn};
use regex::Regex;
use serde_json::{Value, json};

const BASELINE: &str = "74209c94af58875e8e65ee475c63b6b7eb4dca69";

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

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|err| panic!("read {path}: {err}"))
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|err| panic!("JSON: {err}"))
}

/// The same file before the removals and now.
fn before_and_after(path: &str) -> (Value, Value) {
    let before = git(&["show", &format!("{BASELINE}:{path}")]);
    (parse(&before), parse(&read(path)))
}

/// Every file the removals delete, the task seeds apart.
const DELETED: [&str; 37] = [
    ".github/workflows/review.yml",
    "docs/diagrams/all-stores.svg",
    "docs/diagrams/context-pack.svg",
    "docs/diagrams/critic-loop.svg",
    "docs/diagrams/wiki-lifecycle.svg",
    "rust/crates/cairn-build/src/dataflow.rs",
    "rust/crates/cairn-cli/dashboard-assets/templates/tasks.html",
    "rust/crates/cairn-cli/dashboard-assets/templates/tasks_results.html",
    "rust/crates/cairn-cli/dashboard-assets/templates/wiki_page.html",
    "rust/crates/cairn-cli/dashboard-assets/templates/wiki_unreadable.html",
    "rust/crates/cairn-cli/src/cmds_core/dataflow_viz.rs",
    "rust/crates/cairn-cli/src/cmds_knowledge/compass.rs",
    "rust/crates/cairn-cli/src/cmds_knowledge/task_queue.rs",
    "rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs",
    "rust/crates/cairn-cli/src/pack.rs",
    "rust/crates/cairn-cli/templates/agent_integration/skill/evals/rule08-precise-then-fuzzy.md",
    "rust/crates/cairn-cli/templates/agent_integration/skill/references/task-queue.md",
    "rust/crates/cairn-cli/tests/search_stores.rs",
    "rust/crates/cairn-query/src/review.rs",
    "rust/crates/cairn-query/src/search/pages.rs",
    "rust/crates/cairn-query/src/search/stores.rs",
    "rust/crates/cairn-query/src/tasks.rs",
    "rust/crates/cairn-query/src/tasks/complete.rs",
    "rust/crates/cairn-query/src/tasks/index_rebuild.rs",
    "rust/crates/cairn-query/src/tasks/queue.rs",
    "rust/crates/cairn-query/src/tasks/record.rs",
    "rust/crates/cairn-query/src/tasks/specs_doclink.rs",
    "rust/crates/cairn-query/src/tasks/tests.rs",
    "rust/crates/cairn-query/src/tools_federation.rs",
    "rust/crates/cairn-query/src/tools_km/compass_flow.rs",
    "rust/crates/cairn-query/src/tools_km/compass_module.rs",
    "rust/crates/cairn-query/src/tools_wiki.rs",
    "rust/crates/cairn-query/tests/federation_walk.rs",
    "rust/crates/cairn-query/tests/wiki_plan.rs",
    "rust/golden/mcp/get_compass.json",
    "rust/golden/mcp/yarl/get_compass.json",
    "rust/golden/mcp/attrs/get_compass.json",
];

const TASK_SEEDS: [&str; 12] = [
    "catalog",
    "claim",
    "complete",
    "done",
    "done.result",
    "drop",
    "failed",
    "failed.result",
    "page",
    "page.result",
    "revise",
    "wdrop",
];

fn task_seed(name: &str) -> String {
    format!("cli/seeds/_tasks/golden-{name}.md")
}

fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_lowercase)
        .collect()
}

fn assert_names_none(label: &str, text: &str, names: &[&str]) {
    let found = words(text);
    let named: Vec<&&str> = names.iter().filter(|name| found.contains(**name)).collect();
    assert!(named.is_empty(), "{label} names {named:?}");
}

fn query_ids(payload: &Value) -> BTreeSet<&str> {
    payload["queries"]
        .as_array()
        .expect("queries")
        .iter()
        .map(|query| query["id"].as_str().expect("id"))
        .collect()
}

#[test]
#[ignore = "one-time check of the removals change"]
fn repository_runs_and_ships_nothing_removed() {
    let seeds = TASK_SEEDS.map(|name| format!("rust/golden/{}", task_seed(name)));
    let present: Vec<&str> = DELETED
        .into_iter()
        .chain(seeds.iter().map(String::as_str))
        .filter(|path| root().join(path).exists())
        .collect();
    assert!(present.is_empty(), "still there: {present:?}");

    let packed: Vec<String> = read(".github/smoke/cli-commands.txt")
        .lines()
        .filter(|line| line.starts_with("cairn pack"))
        .map(str::to_string)
        .collect();
    assert!(packed.is_empty(), "the smoke list runs {packed:?}");

    for path in [
        "rust/crates/xtask/src/flow_bench.rs",
        "rust/golden/bench/README.md",
    ] {
        assert_names_none(path, &read(path), &["pack"]);
    }
    let figures = parse(&read("rust/golden/bench/baseline.json"));
    let approaches: Vec<&String> = figures["approaches"]
        .as_object()
        .expect("approaches")
        .keys()
        .collect();
    assert_eq!(approaches, ["story"]);

    let (before, after) = before_and_after("rust/golden/bench/search/queries.json");
    let (before, after) = (query_ids(&before), query_ids(&after));
    let gone: Vec<&str> = before.difference(&after).copied().collect();
    assert_eq!(gone, ["U05", "U06", "U14", "U15"]);
    let added: Vec<&&str> = after.difference(&before).collect();
    assert!(added.is_empty(), "new search queries: {added:?}");

    let package = read("pyproject.toml");
    let package = package
        .lines()
        .find(|line| line.starts_with("description = "))
        .expect("pyproject description");
    assert_names_none("pyproject.toml", package, &["compass", "wiki"]);
    let extension = parse(&read("extensions/vscode/package.json"));
    let extension = extension["description"]
        .as_str()
        .expect("extension description");
    assert_names_none(
        "extensions/vscode/package.json",
        extension,
        &["compass", "wiki"],
    );

    assert_names_none(
        "rust/crates/xtask/src/skill_evals.rs",
        &read("rust/crates/xtask/src/skill_evals.rs"),
        &["compass", "wiki", "task", "dataflow", "pack", "review"],
    );
}

const CASES: &str = "rust/golden/cli/cases.json";

/// Cases that must differ.
const CHANGED: [&str; 19] = [
    "--help",
    "callers --help",
    "callees --help",
    "search --help",
    "impact --help",
    "blast --help",
    "context --help",
    "memory --help",
    "metrics --help",
    "knowledge --help",
    "wiki --help",
    "status",
    "status --knowledge <STORE_HOME>/empty-knowledge",
    "validate-paths",
    "metrics --tasks",
    "search --scope docs golden capture",
    "search --scope docs --json golden capture",
    r#"memory capture --session-transcript [{"role": "user", "content": "learned to run the golden capture"}]"#,
    "memory capture --session-transcript-stdin",
];

/// Cases that may differ, depending on the store's content.
const MAY_CHANGE: [&str; 4] = [
    "context src/cairn/paths.py",
    "context rust/crates/cairn-build/src/builder.rs",
    "skill generate src/cairn/graph",
    "skill generate rust/crates/cairn-build/src/config.rs",
];

/// Each new case with the line it answers.
const NEW: [(&str, &str); 20] = [
    (
        "compass",
        "'cairn compass' was removed; nothing replaces it.",
    ),
    (
        "compass flow",
        "'cairn compass flow' was removed; use the MCP tool generate_flow or 'cairn knowledge workflow add'.",
    ),
    (
        "wiki generate --help",
        "'cairn wiki generate' was removed; nothing replaces it.",
    ),
    (
        "wiki status --help",
        "'cairn wiki status' was removed; nothing replaces it.",
    ),
    (
        "wiki retry --help",
        "'cairn wiki retry' was removed; nothing replaces it.",
    ),
    (
        "wiki export",
        "'cairn wiki export' was removed; nothing replaces it.",
    ),
    (
        "wiki enrich",
        "'cairn wiki enrich' was removed; nothing replaces it.",
    ),
    ("task", "'cairn task' was removed; nothing replaces it."),
    (
        "dataflow",
        "'cairn dataflow' was removed; use 'cairn impact SYMBOL' or 'cairn callers SYMBOL'.",
    ),
    (
        "pack",
        "'cairn pack' was removed; use 'cairn search', or the MCP tool explore.",
    ),
    (
        "review --pre-submit --help",
        "'cairn review' was removed; use 'cairn blast --base REF', and 'cairn memory record' for what a review taught.",
    ),
    (
        "callers --fuzzy",
        "'--fuzzy' was removed; name matches already show when nothing precise is found.",
    ),
    (
        "callees --fuzzy",
        "'--fuzzy' was removed; name matches already show when nothing precise is found.",
    ),
    (
        "impact --fuzzy",
        "'--fuzzy' was removed; nothing replaces it.",
    ),
    (
        "path --fuzzy",
        "'--fuzzy' was removed; nothing replaces it.",
    ),
    (
        "blast --fuzzy",
        "'--fuzzy' was removed; nothing replaces it.",
    ),
    (
        "search --all-stores",
        "'--all-stores' was removed; run 'cairn search' in each workspace.",
    ),
    (
        "impact --guard",
        "'--guard' was removed; use a qualified name or '--strict'.",
    ),
    (
        "impact --threshold",
        "'--threshold' was removed; use a qualified name or '--strict'.",
    ),
    (
        "skill generate --polish",
        "'--polish' was removed; nothing replaces it.",
    ),
];

/// The command family of a case that ran something removed.
fn removed_family(label: &str) -> Option<&str> {
    let mut words = label.split(' ');
    let first = words.next()?;
    let second = words.next().unwrap_or_default();
    let removed = match first {
        "compass" | "task" | "review" | "pack" | "dataflow" => true,
        "wiki" => ["generate", "status", "retry", "enrich", "export"].contains(&second),
        "search" => second == "--all-stores",
        _ => false,
    };
    removed.then_some(first)
}

fn cases(payload: &Value) -> BTreeMap<&str, &Value> {
    let list = payload["cases"].as_array().expect("cases");
    let by_label: BTreeMap<&str, &Value> = list
        .iter()
        .map(|case| (case["label"].as_str().expect("label"), case))
        .collect();
    assert_eq!(by_label.len(), list.len(), "a label is recorded twice");
    by_label
}

fn check_command_cases() {
    let (before, after) = before_and_after(CASES);
    for key in [
        "/schema",
        "/normalization",
        "/capture/reference",
        "/capture/env_pins",
    ] {
        assert_eq!(before.pointer(key), after.pointer(key), "{CASES} {key}");
    }
    let (before, after) = (cases(&before), cases(&after));

    let mut gone = BTreeMap::new();
    for label in before.keys().filter(|label| !after.contains_key(*label)) {
        let family = removed_family(label).unwrap_or_else(|| panic!("{label:?} is gone"));
        *gone.entry(family).or_insert(0) += 1;
    }
    let listed = BTreeMap::from([
        ("compass", 18),
        ("task", 13),
        ("review", 12),
        ("wiki", 9),
        ("dataflow", 5),
        ("pack", 2),
        ("search", 2),
    ]);
    assert_eq!(gone, listed);

    let added: BTreeSet<&str> = after
        .keys()
        .copied()
        .filter(|label| !before.contains_key(label))
        .collect();
    assert_eq!(added, NEW.iter().map(|(label, _)| *label).collect());
    let pinned = NEW.iter().copied().chain([(
        "metrics --tasks",
        "'--tasks' was removed; nothing replaces it.",
    )]);
    for (label, line) in pinned {
        let case = after[label];
        assert_eq!(case["exit"], 2, "{label}");
        assert_eq!(case["stdout"], "", "{label}");
        assert_eq!(case["stderr"], format!("Error: {line}\n"), "{label}");
    }

    let changed: BTreeSet<&str> = before
        .iter()
        .filter(|(label, case)| after.get(*label).is_some_and(|now| now != *case))
        .map(|(label, _)| *label)
        .collect();
    let unchanged: Vec<&str> = CHANGED
        .into_iter()
        .filter(|label| !changed.contains(label))
        .collect();
    assert!(unchanged.is_empty(), "did not change: {unchanged:?}");
    let unlisted: Vec<&&str> = changed
        .iter()
        .filter(|label| !CHANGED.contains(label) && !MAY_CHANGE.contains(label))
        .collect();
    assert!(
        unlisted.is_empty(),
        "changed without being listed: {unlisted:?}"
    );
}

fn check_flow_generation(path: &str) {
    let (mut expected, after) = before_and_after(path);
    for field in [
        "/response/content/0/text",
        "/response/structuredContent/result",
    ] {
        let now = after.pointer(field).and_then(Value::as_str).expect(field);
        assert!(
            now.starts_with("Workflow: knowledge/workflow/"),
            "{path} {field}: {now:?}"
        );
        *expected.pointer_mut(field).expect(field) = Value::from(now);
    }
    assert_eq!(expected, after, "{path} differs outside its text");
}

fn check_truncation_note(path: &str) {
    let (mut expected, after) = before_and_after(path);
    for field in [
        "/response/content/0/text",
        "/response/structuredContent/result",
    ] {
        let text = expected.pointer_mut(field).expect(field);
        let old = text.as_str().expect(field);
        let advice = "pass a smaller `limit`, use fuzzy=False, a more specific pattern";
        assert_eq!(old.matches(advice).count(), 1, "{path} {field}");
        *text = Value::from(old.replace(advice, "pass a smaller `limit`, a more specific pattern"));
    }
    assert_eq!(
        expected, after,
        "{path} differs outside its truncation note"
    );
}

#[test]
#[ignore = "one-time check of the removals change"]
fn saved_results_change_only_where_listed() {
    let mut expected: BTreeSet<String> = [
        "M bench/README.md",
        "M bench/baseline.json",
        "M bench/search/README.md",
        "M bench/search/queries.json",
        "M cli/README.md",
        "M cli/cases.json",
        "M mcp/explore.json",
        "M mcp/yarl/generate_flow.json",
        "M mcp/attrs/generate_flow.json",
        "D mcp/get_compass.json",
        "D mcp/yarl/get_compass.json",
        "D mcp/attrs/get_compass.json",
    ]
    .map(str::to_string)
    .into();
    expected.extend(TASK_SEEDS.map(|seed| format!("D {}", task_seed(seed))));

    let tracked = git(&[
        "diff",
        "--no-renames",
        "--name-status",
        BASELINE,
        "--",
        "rust/golden",
    ]);
    let untracked = git(&[
        "ls-files",
        "--others",
        "--exclude-standard",
        "--",
        "rust/golden",
    ]);
    let differences: BTreeSet<String> = tracked
        .lines()
        .map(str::to_string)
        .chain(untracked.lines().map(|path| format!("A\t{path}")))
        .map(|line| line.replace("\trust/golden/", " "))
        .collect();
    assert_eq!(differences, expected);

    check_command_cases();
    check_flow_generation("rust/golden/mcp/yarl/generate_flow.json");
    check_flow_generation("rust/golden/mcp/attrs/generate_flow.json");
    check_truncation_note("rust/golden/mcp/explore.json");
}

fn cargo_packages() -> BTreeSet<String> {
    read("Cargo.lock")
        .split("[[package]]")
        .filter(|block| block.contains("\nsource = "))
        .filter_map(|block| {
            let name = block
                .lines()
                .find_map(|line| line.strip_prefix("name = "))?;
            Some(name.trim_matches('"').to_string())
        })
        .collect()
}

fn extension_packages() -> BTreeSet<String> {
    parse(&read("extensions/vscode/package-lock.json"))["packages"]
        .as_object()
        .expect("packages")
        .keys()
        .filter(|path| !path.is_empty())
        .map(|path| {
            let name = path.rsplit("node_modules/").next().unwrap_or(path);
            name.to_string()
        })
        .collect()
}

#[test]
#[ignore = "one-time check of the removals change"]
fn no_dependency_is_added() {
    let recorded = parse(&read(
        "rust/crates/cairn-cli/tests/fixtures/removals/answers/packages.json",
    ));
    for (list, now) in [
        ("cargo", cargo_packages()),
        ("extension", extension_packages()),
    ] {
        let before: BTreeSet<String> = recorded[list]
            .as_array()
            .expect(list)
            .iter()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect();
        assert!(
            !before.is_empty() && !now.is_empty(),
            "no {list} packages read"
        );
        let added: Vec<&String> = now.difference(&before).collect();
        assert!(added.is_empty(), "new {list} packages: {added:?}");
    }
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
const KEPT_WORDS: [&str; 6] = [
    "showing fuzzy name-match candidates",
    "0 precise callers; fuzzy candidates follow",
    "cairn search --threshold 0.5 refund",
    "[cairn task: memory-extract]",
    "cairn wiki import notes/",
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

/// Each removed name, a word for where it was, and what the change log says to use.
const CHANGE_LOG_ROWS: [(&str, &str, &str); 23] = [
    ("cairn compass", "flow-gaps", "nothing replaces it"),
    (
        "cairn compass flow",
        "command",
        "generate_flow`, or `cairn knowledge workflow add",
    ),
    ("cairn wiki generate", "command", "nothing replaces it"),
    ("cairn wiki status", "command", "nothing replaces it"),
    ("cairn wiki retry", "command", "nothing replaces it"),
    ("cairn wiki export", "command", "nothing replaces it"),
    ("cairn wiki enrich", "command", "nothing replaces it"),
    ("cairn task", "claim", "nothing replaces it"),
    (
        "cairn dataflow",
        "lookup",
        "cairn impact SYMBOL` or `cairn callers SYMBOL",
    ),
    (
        "cairn pack",
        "command",
        "cairn search`, or the MCP tool `explore",
    ),
    (
        "cairn review",
        "every form",
        "cairn blast --base REF`, and `cairn memory record",
    ),
    (
        "--fuzzy",
        "`callers`, `callees`",
        "name matches already show",
    ),
    (
        "--fuzzy",
        "`impact`, `path`, `blast`",
        "nothing replaces it",
    ),
    (
        "--all-stores",
        "`search`",
        "cairn search` in each workspace",
    ),
    ("--guard", "`impact`", "a qualified name, or `--strict"),
    ("--threshold", "`impact`", "a qualified name, or `--strict"),
    ("--polish", "`skill generate`", "nothing replaces it"),
    ("--tasks", "`metrics`", "nothing replaces it"),
    (
        "get_compass",
        "MCP tool",
        "explore`, or `search` with scope `docs",
    ),
    (
        "fuzzy",
        "`get_callers`, `get_callees`",
        "name matches already show",
    ),
    ("fuzzy", "`impact_analysis`, `path`", "nothing replaces it"),
    (
        "all_stores",
        "`search`",
        "search each workspace with its own server",
    ),
    (
        "CAIRN_DATAFLOW_MAX_SYMBOLS",
        "environment variable",
        "nothing replaces it",
    ),
];

#[test]
#[ignore = "one-time check of the removals change"]
fn changelog_lists_every_removal_and_what_to_do() {
    let log = read("CHANGELOG.md");
    let announcing: Vec<&str> = log
        .split("\n## [")
        .filter(|entry| entry.contains("### Removed"))
        .filter(|entry| entry.contains("`cairn pack`") && entry.contains("`get_compass`"))
        .collect();
    assert_eq!(announcing.len(), 1, "entries that announce the removals");
    let entry = announcing[0];

    let rows: Vec<Vec<&str>> = entry
        .lines()
        .filter_map(|line| line.trim().strip_prefix("| "))
        .filter_map(|line| line.strip_suffix(" |"))
        .map(|line| line.split(" | ").collect())
        .collect();
    let missing: Vec<&(&str, &str, &str)> = CHANGE_LOG_ROWS
        .iter()
        .filter(|(name, place, instead)| {
            let name = format!("`{name}`");
            !rows.iter().any(|row| {
                row.len() == 3
                    && row[0] == name
                    && row[1].contains(place)
                    && row[2].contains(instead)
            })
        })
        .collect();
    assert!(missing.is_empty(), "not listed: {missing:?}");

    let words = entry.split_whitespace().collect::<Vec<_>>().join(" ");
    for said in [
        "**Leftover files stay.**",
        "You may delete them by hand.",
        "**Waiting tasks are not processed.**",
        "`cairn memory promote` stores the memory as a knowledge document",
        "**Refresh installed agent files** with `cairn install-agents --refresh`.",
    ] {
        assert!(words.contains(said), "the entry does not say {said:?}");
    }
}
