//! The layout all commands share: no frames, one text piped or coloured, wrapped at the width.

use std::path::{Path, PathBuf};

use cairn_build::scip::proto;
use prost::Message as _;
use regex::Regex;

use crate::common::{Run, git};
#[cfg(unix)]
use crate::fixture::Daemon;
use crate::fixture::Workspace;

const COLOURED: [&[(&str, &str)]; 2] = [&[], &[("CLICOLOR_FORCE", "1")]];

fn utf8(path: &Path) -> &str {
    path.to_str().expect("utf8 path")
}

/// `text` with the folders, the store name, durations, ages and ports of this run named.
fn masked(workspace: &Workspace, text: &str) -> String {
    let mut text = text
        .replace(utf8(&workspace.ws), "<WS>")
        .replace(utf8(&workspace.home), "<HOME>")
        .replace(utf8(workspace.empty.parent().expect("root")), "<ROOT>");
    if cfg!(windows) {
        text = text.replace('\\', "/");
    }
    for (pattern, name) in [
        (r"\b[0-9a-f]{16}\b", "<ID>"),
        (r"\b\d+\.\ds\b", "<t>"),
        (r"\b\d+[smhd] old\b", "<age> old"),
        (r"127\.0\.0\.1:\d+", "127.0.0.1:<port>"),
    ] {
        let pattern = Regex::new(pattern).expect("pattern");
        text = pattern.replace_all(&text, name).into_owned();
    }
    text
}

/// The fixture workspace with real git repositories, a skipped file and vectors.
fn prepared(tag: &str) -> Workspace {
    let workspace = Workspace::new(tag);
    workspace.write("money/bundle.min.js", "x");
    for repo in ["api", "money"] {
        let dir = workspace.ws.join(repo);
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "one"]);
    }
    let ws = utf8(&workspace.ws);
    logged(&workspace, &["index", "--workspace", ws]);
    logged(&workspace, &["embed"]);
    workspace
}

/// A run that records its telemetry.
fn logged(workspace: &Workspace, args: &[&str]) -> Run {
    workspace.run_with(&[("CAIRN_TELEMETRY", "on")], args)
}

#[track_caller]
fn expect(workspace: &Workspace, dir: &Path, code: i32, args: &[&str]) -> Run {
    let run = workspace.run_in(dir, &[("CAIRN_TELEMETRY", "on")], args);
    assert_eq!(run.code, Some(code), "{args:?}: {}", run.report());
    run
}

/// A SCIP index of one document whose occurrences meet no symbol.
fn scip_file(workspace: &Workspace, relative_path: &str) -> PathBuf {
    let document = proto::Document {
        relative_path: relative_path.to_string(),
        occurrences: vec![proto::Occurrence {
            symbol: "scip-x ghost a 1.0.0/f( f).".to_string(),
            typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(
                proto::SingleLineRange {
                    line: 50,
                    start_character: 0,
                    end_character: 4,
                },
            )),
            ..proto::Occurrence::default()
        }],
        ..proto::Document::default()
    };
    let index = proto::Index {
        documents: vec![document],
        ..proto::Index::default()
    };
    let path = workspace.empty.parent().expect("root").join("ghost.scip");
    std::fs::write(&path, index.encode_to_vec()).expect("SCIP index");
    path
}

/// The queries, system, knowledge and memory commands with their exit codes, in the order run.
fn sweep() -> Vec<(i32, Vec<&'static str>)> {
    let one = "knowledge/business-rule/orders-are-saved-once";
    let other = "knowledge/spec/order-api";
    let mut commands: Vec<(i32, Vec<&str>)> = vec![
        (0, vec!["def", "save"]),
        (1, vec!["def", "nothing_here"]),
        (0, vec!["callers", "add"]),
        (1, vec!["callers", "nothing_here"]),
        (0, vec!["callees", "create"]),
        (0, vec!["search", "order"]),
        (
            0,
            vec!["search", "order", "--include-callers", "--scope", "code"],
        ),
        (0, vec!["grep", "save"]),
        (0, vec!["path", "--from", "create", "--to", "create"]),
        (0, vec!["impact", "Money"]),
        (0, vec!["impact", "--diff"]),
        (0, vec!["deps", "api"]),
        (1, vec!["deps", "nope"]),
        (0, vec!["map"]),
        (0, vec!["tree", "api"]),
        (1, vec!["context", "money/index.ts"]),
        (0, vec!["story", "Create an order"]),
        (0, vec!["rationale"]),
        (0, vec!["knowledge", "list"]),
        (0, vec!["knowledge", "show", one]),
        (1, vec!["knowledge", "show", "nope"]),
        (0, vec!["knowledge", "related", one]),
        (0, vec!["knowledge", "islands"]),
        (0, vec!["knowledge", "chain", other]),
        (0, vec!["knowledge", "impact", "order"]),
        (0, vec!["knowledge", "suggest"]),
        (0, vec!["knowledge", "review"]),
        (0, vec!["knowledge", "rebuild"]),
        (0, vec!["knowledge", "embed"]),
        (1, vec!["knowledge", "status", other, "published"]),
        (0, vec!["knowledge", "import", "--dry-run", "docs"]),
        (2, vec!["knowledge", "import", "--staged"]),
        (
            0,
            vec![
                "knowledge",
                "workflow",
                "add",
                "--title",
                "Save flow",
                "--step",
                "save::writes",
            ],
        ),
        (1, vec!["knowledge", "workflow", "sync", "--all"]),
        (0, vec!["memory", "list"]),
        (0, vec!["memory", "stats"]),
        (0, vec!["memory", "timeline", "save"]),
        (0, vec!["memory", "review"]),
        (0, vec!["memory", "digest"]),
        (0, vec!["memory", "reflect"]),
        (0, vec!["memory", "decay"]),
        (0, vec!["memory", "consolidate"]),
        (0, vec!["memory", "batch-critic"]),
        (0, vec!["memory", "embed"]),
        (0, vec!["memory", "purge", "--dry-run"]),
        (0, vec!["memory", "capture"]),
        (0, vec!["term", "list"]),
        (1, vec!["term", "remove", "nope"]),
        (
            0,
            vec!["skill", "generate", "orders.service.OrderService.create"],
        ),
        (1, vec!["skill", "generate", "nothing_here"]),
        (0, vec!["validate"]),
        (0, vec!["validate-paths"]),
        (0, vec!["verify", other]),
        (0, vec!["config"]),
        (0, vec!["config", "--list"]),
        (0, vec!["status"]),
        (0, vec!["status", "--details"]),
        (0, vec!["metrics"]),
        (0, vec!["metrics", "--builds"]),
        (0, vec!["metrics", "--quality"]),
        (0, vec!["metrics", "--contention"]),
        (0, vec!["metrics", "--tokens"]),
        (0, vec!["metrics", "--unused"]),
        (0, vec!["hooks", "install"]),
        (0, vec!["hooks", "uninstall"]),
        (0, vec!["serve", "status", "--port", "1"]),
        (
            0,
            vec![
                "install-agents",
                "--dry-run",
                "--client",
                "claude",
                "--scope",
                "workspace",
                "--yes",
            ],
        ),
        (
            0,
            vec![
                "uninstall-agents",
                "--client",
                "claude",
                "--scope",
                "workspace",
            ],
        ),
        (0, vec!["uninstall", "--dry-run"]),
        (0, vec!["version"]),
        (2, vec!["task"]),
    ];
    // These ask the daemon, which only a Unix test can stand in for.
    if cfg!(unix) {
        commands.extend([
            (0, vec!["doctor"]),
            (0, vec!["doctor", "--fix"]),
            (0, vec!["report"]),
        ]);
    }
    commands
}

/// The commands of a first use, on a workspace of their own.
fn first_use(workspace: &Workspace) -> Vec<Run> {
    let fresh = workspace.empty.parent().expect("root").join("fresh");
    std::fs::create_dir_all(fresh.join(".git")).expect("repo marker");
    std::fs::write(fresh.join("one.py"), "def one():\n    return 1\n").expect("source");
    let scip = scip_file(workspace, "one.py");
    let folder = utf8(&fresh).to_string();
    [
        vec!["init"],
        vec!["init"],
        vec!["census"],
        vec!["index", "--workspace", &folder],
        vec!["index", "--workspace", &folder, "--with-closure"],
        vec!["sync"],
        vec!["embed"],
        vec!["checkpoint"],
        vec!["import-scip", utf8(&scip)],
    ]
    .iter()
    .map(|args| expect(workspace, &fresh, 0, args))
    .collect()
}

#[track_caller]
fn assert_no_drawing(run: &Run) {
    for line in run.stdout.lines().chain(run.stderr.lines()) {
        let notice = line.starts_with("=== UNTRUSTED DATA") || line == "=== END UNTRUSTED DATA ===";
        let drawn = line.chars().any(|c| {
            matches!(c, '\u{2500}'..='\u{257f}' | '\u{25c6}' | '\u{25c7}' | '\u{25cf}' | '\u{2800}'..='\u{28ff}' | '➜')
        });
        let ruled = line.trim_start().starts_with("===") && !notice;
        assert!(!drawn && !ruled, "{line:?} in {}", run.report());
    }
}

#[test]
fn no_command_draws_frames() {
    let workspace = prepared("style-frames");
    #[cfg(unix)]
    let _daemon = Daemon::start(&workspace);
    for run in first_use(&workspace) {
        assert_no_drawing(&run);
    }
    workspace.write(
        "api/src/orders.controller.ts",
        "export const changed = 1;\n",
    );
    workspace.add_parse_errors(1);
    for (code, args) in sweep() {
        assert_no_drawing(&expect(&workspace, &workspace.ws, code, &args));
    }
    let empty = &workspace.empty;
    assert_no_drawing(&expect(
        &workspace,
        empty,
        1,
        &["index", "--workspace", utf8(empty)],
    ));

    let drawing = "│ src\n└── ═══ kept as stored";
    let added = workspace.cairn(&["knowledge", "add", "--title", "Tree", "--body", drawing]);
    let id = added.trim().strip_prefix("Stored: ").expect("stored entry");
    let shown = workspace.cairn(&["knowledge", "show", id]);
    assert!(shown.contains(drawing), "{shown}");
}

/// The masked standard output of a run that answers with `code`.
#[track_caller]
fn shown(workspace: &Workspace, code: i32, args: &[&str]) -> String {
    let run = expect(workspace, &workspace.ws, code, args);
    masked(workspace, &run.stdout)
}

#[track_caller]
fn assert_matches(text: &str, patterns: &[&str]) {
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), patterns.len(), "{text}");
    for (line, pattern) in lines.iter().zip(patterns) {
        let shape = Regex::new(&format!("^{pattern}$")).expect("pattern");
        assert!(
            shape.is_match(line),
            "{line:?} is not {pattern:?} in {text}"
        );
    }
}

/// A table under `indent`: no borders, two spaces between columns, numbers ending under their title.
#[track_caller]
fn assert_table(lines: &[&str], indent: usize, numbers: &[&str]) {
    let header = lines[0];
    let ends: Vec<usize> = numbers
        .iter()
        .map(|title| header.find(title).expect("column") + title.len())
        .collect();
    for line in lines {
        let lead = line.len() - line.trim_start().len();
        assert_eq!(lead, indent, "{lines:#?}");
    }
    for line in &lines[1..] {
        for end in &ends {
            let cells: Vec<char> = line.chars().collect();
            let ends_here = cells.get(end - 1).is_some_and(|c| *c != ' ')
                && cells.get(*end).is_none_or(|c| *c == ' ');
            assert!(ends_here, "column {end} of {line:?} in {lines:#?}");
        }
    }
}

const STATUS: &str = "\
graph        2 repos · 15 symbols · 14 edges
files        3
imports      3
resolution   2 exact / 0 ambiguous / 2 unresolved (100% / 0% of resolved)
documents    1 page
  raw        0 (avg 0.00)
  drafts     2 (avg 0.41)
  tribal     0 (avg 0.00)
  archived   0 (avg 0.00)
  pending    0 (avg 0.00)
";

const DETAILS: &str = "\
graph        2 repos · 15 symbols · 14 edges
files        3
imports      3
resolution   2 exact / 0 ambiguous / 2 unresolved (100% / 0% of resolved)
documents    1 page
  raw        0 (avg 0.00)
  drafts     2 (avg 0.41)
  tribal     0 (avg 0.00)
  archived   0 (avg 0.00)
  pending    0 (avg 0.00)
edges        14 (12 resolved)
skipped      1 (not indexed)

By repo
  repo   count
  api       11
  money      4

By kind
  kind       count
  method         7
  class          4
  module         3
  interface      1

Skipped by reason
  reason          count
  minified_asset      1
! Parse errors: 1
  broken0.ts — unreadable
";

const CENSUS_START: &str = "\
Census of <WS>
  files        3 to index
  typescript   3
";

const DEPS: &str = "\
api depends on
  money   (import: @shop/money) x2

Dependents of api
  (none)
";

const ENTRY: &str = "\
Orders are saved once
knowledge/business-rule/orders-are-saved-once · business-rule · active
Tags: orders

An order save happens one time per request. See SqlOrderRepo.save.
";

const KNOWLEDGE: &str = "\
active  Orders are saved once  knowledge/business-rule/orders-are-saved-once
active  Order API  knowledge/spec/order-api
page  Order guide  wiki/documents/order-guide
";

const RELATED: &str = "\
1 neighbour of 'knowledge/business-rule/orders-are-saved-once'
Entries
  <- references  Order API  knowledge/spec/order-api  (entry id)
";

const CHAIN: &str = "\
Supersede chain for 'knowledge/spec/order-api' (1 doc, oldest -> newest)
  1. knowledge/spec/order-api  Order API
";

const MEMORIES: &str = "\
drafts 0.415, refs-verified=0.5  Guard empty orders
drafts 0.415, refs-verified=0.5  Money is stored in cents
";

const STATS: &str = "\
tier      memories  avg score
raw              0          0
drafts           2      0.415
tribal           0          0
archived         0          0
pending          0          0
";

#[test]
fn commands_use_the_shared_blocks() {
    let workspace = prepared("style-blocks");
    workspace.add_parse_errors(1);
    let one = "knowledge/business-rule/orders-are-saved-once";

    for (args, expected) in [
        (
            &["status"][..],
            format!("{STATUS}! Parse errors: 1\n  broken0.ts — unreadable\n"),
        ),
        (&["status", "--details"], DETAILS.to_string()),
        (
            &["sync"],
            "✓ No changes detected. Graph is up to date.\n".to_string(),
        ),
        (
            &["sync", "--file", "api/src/orders.service.ts"],
            "! no reindexable change for src/orders.service.ts in repo api\n".to_string(),
        ),
        (
            &["def", "save"],
            "src/orders.service.ts:5  method orders.service.SqlOrderRepo.save\n".to_string(),
        ),
        (
            &["callers", "add"],
            "index.ts:3  class Money  (money)  [contains exact]\n".to_string(),
        ),
        (&["deps", "api"], DEPS.to_string()),
        (&["tree", "api"], "      11  src\n".to_string()),
        (&["knowledge", "list"], KNOWLEDGE.to_string()),
        (&["knowledge", "show", one], ENTRY.to_string()),
        (&["knowledge", "related", one], RELATED.to_string()),
        (
            &["knowledge", "chain", "knowledge/spec/order-api"],
            CHAIN.to_string(),
        ),
        (&["memory", "list"], MEMORIES.to_string()),
        (&["memory", "stats"], STATS.to_string()),
        (
            &["term", "list"],
            "order = Order  (also: purchase)  A request to buy.\n".to_string(),
        ),
        (
            &["term", "add", "buyer", "--code", "Money"],
            "Added term: buyer = Money\n".to_string(),
        ),
        (
            &["memory", "reflect"],
            "Reflected 2 memories: 0 changed, 2 unchanged, 0 contested.\n".to_string(),
        ),
    ] {
        assert_eq!(shown(&workspace, 0, args), expected, "{args:?}");
    }

    let census = shown(&workspace, 0, &["census"]);
    assert!(census.starts_with(CENSUS_START), "{census}");

    let again = expect(&workspace, &workspace.ws, 0, &["init"]);
    assert_matches(
        &masked(&workspace, &again.stdout),
        &[
            "Initializing <WS>",
            "  store       <HOME>/<ID>",
            "  graph       <HOME>/<ID>/.kg",
            "  knowledge   <HOME>/<ID>/.knowledge",
        ],
    );

    let ws = utf8(&workspace.ws);
    assert_matches(
        &shown(&workspace, 0, &["index", "--workspace", ws]),
        &[
            "Indexing <WS>",
            "  Census          .+, <t>",
            "  Parse           .+, <t>",
            "  Resolve names   <t>",
            "  SCIP links      .+, <t>",
            "  Link routes     .+, <t>",
            "  Save index      <t>",
            "✓ Indexed 3 files in <t>",
            "  repos      2",
            "  symbols    15",
            "  edges      14",
            "  imports    3",
            "  skipped    1",
            "  routes     1",
            "  inferred   1 link, not counted as exact",
            "  resolved   .+",
        ],
    );

    assert_matches(
        &shown(&workspace, 0, &["checkpoint"]),
        &["checkpoint   busy=.+", "wal size     .+ -> .+"],
    );
    let scip = scip_file(&workspace, "index.ts");
    let imported = shown(&workspace, 0, &["import-scip", utf8(&scip)]);
    let mut lines = imported.lines();
    let first = lines.next().expect("status line");
    assert!(first.starts_with("scip: "), "{imported}");
    assert!(lines.all(|line| line.starts_with("  ")), "{imported}");

    let registry = shown(&workspace, 0, &["config", "--list"]);
    assert_matches(
        &registry,
        &[
            "Registry <HOME>/workspaces.json",
            "  <ID>  <WS> <- cwd context",
        ],
    );
    assert_matches(
        &shown(&workspace, 0, &["serve", "status", "--port", "1"])
            .lines()
            .take(2)
            .collect::<Vec<_>>()
            .join("\n"),
        &["cairn daemon: not running", "  LaunchAgent loaded   False"],
    );

    // Masking would move the columns of a table.
    let metrics = workspace.cairn(&["metrics"]);
    let table = metrics.split("\n\n").next().expect("table");
    let lines: Vec<&str> = table.lines().collect();
    assert!(lines[0].starts_with("tool "), "{metrics}");
    assert_table(&lines, 0, &["calls", "avg ms", "errors", "err %"]);
    let builds = workspace.cairn(&["metrics", "--builds"]);
    let lines: Vec<&str> = builds.lines().collect();
    assert_eq!(lines[0], "Build runs", "{builds}");
    assert_table(&lines[1..], 2, &["repos", "files", "symbols", "edges"]);

    let embedded = shown(&workspace, 0, &["embed"]);
    let closing = embedded
        .lines()
        .position(|line| line.starts_with("✓ Embedded "))
        .unwrap_or_else(|| panic!("no closing line: {embedded}"));
    for row in embedded.lines().skip(closing + 1) {
        assert!(row.starts_with("  "), "{embedded}");
    }

    let install = [
        "install-agents",
        "--dry-run",
        "--client",
        "claude",
        "--scope",
        "workspace",
        "--yes",
    ];
    let installed = shown(&workspace, 0, &install);
    let clients: Vec<&str> = installed
        .lines()
        .take_while(|line| !line.is_empty())
        .collect();
    assert_eq!(clients[0], "Clients", "{installed}");
    assert_table(&clients[1..], 2, &[]);
    assert!(
        clients[1].starts_with("  client          found  reason"),
        "{installed}"
    );
    assert!(
        installed.contains("\nscope        workspace\nMCP server   http://"),
        "{installed}"
    );

    let fresh = workspace.empty.parent().expect("root").join("fresh");
    std::fs::create_dir_all(fresh.join(".git")).expect("repo marker");
    std::fs::write(fresh.join("one.py"), "def one():\n    return 1\n").expect("source");
    let first = expect(&workspace, &fresh, 0, &["init"]);
    let closing = masked(&workspace, &first.stdout);
    assert!(
        closing.contains("\n✓ Indexed 1 file in <t>\n  nodes   "),
        "{closing}"
    );

    let removal = shown(&workspace, 0, &["uninstall", "--dry-run"]);
    assert!(
        removal.contains("\n✓ Dry run complete, nothing was deleted\n"),
        "{removal}"
    );

    #[cfg(unix)]
    {
        let _daemon = Daemon::start(&workspace);
        let checks = shown(&workspace, 0, &["doctor"]);
        let check = Regex::new(r"^(✓ PASS|! WARN|✗ FAIL) [a-z_]+: |^  hint: ").expect("pattern");
        assert!(checks.lines().all(|line| check.is_match(line)), "{checks}");
    }

    workspace.write("broken.md", "no front matter\n");
    std::fs::copy(
        workspace.ws.join("broken.md"),
        workspace.knowledge.join("knowledge/broken.md"),
    )
    .expect("faulty entry");
    let faulty = shown(&workspace, 1, &["validate"]);
    assert_matches(
        &faulty,
        &["1 conformance error", "  knowledge/broken.md: .+"],
    );
}

fn without_codes(text: &str) -> String {
    let codes = Regex::new(r"\x1b\[[0-9;]*m").expect("pattern");
    codes.replace_all(text, "").into_owned()
}

#[test]
fn piped_output_is_the_terminal_layout_without_colour() {
    let workspace = prepared("style-colour");
    let ws = utf8(&workspace.ws).to_string();
    // The first run of each leaves the state that the later runs find.
    let commands: [(&[&str], bool); 16] = [
        (&["init"], true),
        (&["census"], true),
        (&["index", "--workspace", &ws], true),
        (&["sync"], true),
        (&["embed"], true),
        (&["search", "order"], true),
        (&["def", "save"], false),
        (&["deps", "api"], true),
        (&["story", "Create an order"], true),
        (&["status", "--details"], true),
        (&["memory", "stats"], true),
        (&["term", "list"], false),
        (&["knowledge", "chain", "knowledge/spec/order-api"], true),
        (&["knowledge", "show", "nope"], true),
        (&["--help"], true),
        (&["index", "--help"], true),
    ];
    for (args, _) in commands {
        workspace.run(args);
    }
    for width in ["60", "100"] {
        for (args, coloured) in commands {
            let plain = workspace.run_with(&[("COLUMNS", width)], args);
            let report = format!("{args:?} at {width}: {}", plain.report());
            assert!(!plain.combined().contains('\x1b'), "{report}");
            for (at, env) in COLOURED.into_iter().enumerate() {
                let env = [&[("COLUMNS", width)], env].concat();
                let forced = if at == 0 {
                    workspace.run_with(&env, &[&["--color", "always"], args].concat())
                } else {
                    workspace.run_with(&env, args)
                };
                assert_eq!(forced.code, plain.code, "{report}");
                assert_eq!(forced.combined().contains('\x1b'), coloured, "{report}");
                for (stripped, expected) in [
                    (&forced.stdout, &plain.stdout),
                    (&forced.stderr, &plain.stderr),
                ] {
                    assert_eq!(
                        masked(&workspace, &without_codes(stripped)),
                        masked(&workspace, expected),
                        "{report}"
                    );
                }
            }
        }
    }
}

/// The words of both streams, which wrapping may move but never cut.
fn words(workspace: &Workspace, run: &Run) -> [Vec<String>; 2] {
    [&run.stdout, &run.stderr].map(|text| {
        masked(workspace, text)
            .split_whitespace()
            .map(str::to_string)
            .collect()
    })
}

const STATUS_AT_60: &str = "\
graph        2 repos · 15 symbols · 14 edges
files        3
imports      3
resolution   2 exact / 0 ambiguous / 2 unresolved (100% / 0%
             of resolved)
documents    1 page
";

#[test]
fn text_wraps_under_its_column_and_cuts_nothing() {
    let workspace =
        Workspace::new("style-wrap-below-a-folder-whose-name-alone-is-longer-than-sixty-columns");
    let status_before = workspace.run_with(&[("COLUMNS", "60")], &["status"]);
    assert_eq!(
        status_before.stdout.lines().take(6).collect::<Vec<_>>(),
        STATUS_AT_60.lines().collect::<Vec<_>>()
    );

    let file = "api/src/a_file_with_a_remarkably_long_name_that_passes_sixty_columns.ts";
    let symbol = "aFunctionWithARemarkablyLongNameThatDoesNotFitIntoSixtyColumnsAtAll";
    workspace.write(
        file,
        &format!("export function {symbol}(): void {{}}\nexport function caller(): void {{ {symbol}(); }}\n"),
    );
    let ws = utf8(&workspace.ws).to_string();
    logged(&workspace, &["index", "--workspace", &ws]);
    #[cfg(unix)]
    let _daemon = Daemon::start(&workspace);

    let one_file = ["sync", "--file", file];
    let by_symbol = ["def", "callers", "search"].map(|command| [command, symbol]);
    // Each command, and whether its standard output is rows that are never wrapped.
    let mut commands: Vec<(&[&str], bool)> = vec![
        (&["init"], false),
        (&["status"], false),
        (&["status", "--details"], false),
        (&one_file, false),
        (&["metrics", "--builds"], true),
        (&by_symbol[0], true),
        (&by_symbol[1], true),
        (&by_symbol[2], true),
        (&["deps", "nope"], true),
        (&["knowledge", "show", "nope"], true),
    ];
    if cfg!(unix) {
        commands.push((&["doctor"], false));
    }
    for (args, rows) in commands {
        let free = workspace.run(args);
        for width in [100, 60, 1] {
            let text = width.to_string();
            let run = workspace.run_with(&[("COLUMNS", &text)], args);
            let report = format!("{args:?} at {width}: {}", run.report());
            assert_eq!(run.code, free.code, "{report}");
            assert_eq!(
                words(&workspace, &run),
                words(&workspace, &free),
                "{report}"
            );
            if rows {
                assert_eq!(run.stdout, free.stdout, "{report}");
            }
            assert_wrapped_under_its_column(args[0], &run, width);
        }
    }

    let found = workspace.cairn(&["def", symbol]);
    assert!(
        found.contains(symbol) && found.lines().count() == 1,
        "{found}"
    );
    let at_60 = workspace.run_with(&[("COLUMNS", "60")], &["init"]);
    for row in ["store", "graph", "knowledge"] {
        assert!(
            at_60.stdout.lines().any(|line| {
                line.strip_prefix(&format!("  {row}"))
                    .is_some_and(|rest| rest.trim_start().starts_with(utf8(&workspace.home)))
            }),
            "{row}: {}",
            at_60.report()
        );
    }
    assert!(
        at_60.stderr.lines().any(|line| line.starts_with("  ")),
        "{}",
        at_60.report()
    );
}

#[test]
fn repositories_and_files_whose_names_hold_spaces_stay_whole() {
    let workspace = prepared("style-spaced-names");
    let page = "my shop/src/order page.ts";
    let source = "// WHY: one shelf per shop.\n\
                  export class Shelf { fill(): void { stock(); } }\n\
                  export function stock(): void {}\n\
                  export function restock(): void { stock(); }\n";
    workspace.write(page, source);
    let shop = workspace.ws.join("my shop");
    git(&shop, &["init", "-q"]);
    git(&shop, &["add", "."]);
    git(&shop, &["commit", "-q", "-m", "one"]);
    logged(&workspace, &["index", "--workspace", utf8(&workspace.ws)]);
    workspace.write(page, &format!("{source}export const changed = 1;\n"));

    let mut commands: Vec<Vec<&str>> = sweep().into_iter().map(|(_, args)| args).collect();
    commands.extend([
        vec!["def", "Shelf"],
        vec!["callers", "stock"],
        vec!["callees", "restock"],
        vec!["search", "stock", "--include-callers", "--scope", "code"],
        vec!["grep", "stock"],
        vec!["impact", "stock"],
        vec!["tree", "my shop"],
        vec!["deps", "my shop"],
        vec!["context", page],
        vec!["story", "Restock the shelf"],
        vec!["sync", "--diff-ref", "nope"],
        vec!["sync", "--repo", "my shop", "--diff-ref", "nope"],
        vec!["skill", "generate", page],
        vec!["knowledge", "import", "my shop/src"],
        vec!["census"],
        vec!["sync", "--file", page],
        vec!["sync"],
    ]);
    let count = |run: &Run| {
        ["my shop", "order page.ts"]
            .map(|name| run.stdout.matches(name).count() + run.stderr.matches(name).count())
    };
    let mut named = 0;
    let mut broken = Vec::new();
    for args in &commands {
        let env = [("CAIRN_NO_REFRESH", "1")];
        let free = workspace.run_with(&env, args);
        let narrow = workspace.run_with(&[env[0], ("COLUMNS", "1")], args);
        named += usize::from(count(&free) != [0, 0]);
        if count(&free) != count(&narrow) {
            broken.push(format!("{args:?}: {}\n{}", free.report(), narrow.report()));
        }
    }
    assert!(
        named > 15,
        "{named} commands name the repository or the file"
    );
    assert!(broken.is_empty(), "{}", broken.join("\n\n"));
}

#[test]
fn folders_whose_names_hold_spaces_stay_whole() {
    let workspace = Workspace::new("style in a folder with spaces");
    let target = workspace.ws.join("exported bundle");
    let missing = workspace.ws.join("no such index.scip");
    workspace.write("api/src/my file.ts", "export const spaced = 1;\n");
    let synced = ["sync", "--file", "api/src/my file.ts"];
    let synced = workspace.run_with(&[("COLUMNS", "1")], &synced);
    assert!(synced.stdout.contains("my file.ts"), "{}", synced.report());

    let nested = workspace.home.join("my projects");
    std::fs::create_dir_all(&nested).expect("folder");
    let folders =
        [&nested, &workspace.home, &workspace.ws, &target].map(|folder| utf8(folder).to_string());
    let failed = workspace.run_in(&nested, &[("COLUMNS", "1")], &["index"]);
    assert!(failed.stderr.contains(&folders[0]), "{}", failed.report());
    for args in [
        &["init"][..],
        &["config"],
        &["serve", "status", "--port", "1"],
        &["knowledge", "export", "--out", utf8(&target)],
        &["import-scip", utf8(&missing)],
    ] {
        let free = workspace.run(args);
        let narrow = workspace.run_with(&[("COLUMNS", "1")], args);
        assert_eq!(narrow.code, free.code, "{args:?}: {}", narrow.report());
        let count = |run: &Run| {
            folders
                .iter()
                .map(|folder| {
                    run.stdout.matches(folder).count() + run.stderr.matches(folder).count()
                })
                .sum::<usize>()
        };
        assert!(count(&free) > 0, "{args:?}: {}", free.report());
        assert_eq!(
            count(&narrow),
            count(&free),
            "{args:?}: {}",
            narrow.report()
        );
    }
}

/// Later lines of status lines, messages and hints start 2 spaces in; a row's start at its value.
#[track_caller]
fn assert_wrapped_under_its_column(command: &str, run: &Run, width: usize) {
    let signed = Regex::new(r"^([✓!✗]|(error|warning|hint):) ").expect("pattern");
    let lead = |line: &str| line.len() - line.trim_start().len();
    let hung = |text: &str| {
        for line in text.lines() {
            let report = format!("{line:?}: {}", run.report());
            assert!(signed.is_match(line) || lead(line) == 2, "{report}");
            let words = line.split_whitespace().count();
            let alone = words == 1 || (words == 2 && signed.is_match(line));
            assert!(line.chars().count() <= width || alone, "{report}");
        }
    };
    // What `init` and `search` advise is a message; the list of an unknown repository is not.
    hung(&run.stderr);
    match command {
        "doctor" | "sync" => hung(&run.stdout),
        "status" => {
            let label = Regex::new(r"^(  )?[a-z]+( [a-z]+)? {3,}\S|^$").expect("pattern");
            let rows = run.stdout.split("\n\nBy ").next().unwrap_or_default();
            for line in rows.lines().filter(|line| !label.is_match(line)) {
                assert_eq!(lead(line), 13, "{line:?}: {}", run.report());
            }
        }
        _ => {}
    }
}

#[test]
fn no_width_adds_no_line_breaks() {
    let workspace = Workspace::new("style-no-width");
    #[cfg(unix)]
    let _daemon = Daemon::start(&workspace);
    let install = [
        "install-agents",
        "--dry-run",
        "--client",
        "claude",
        "--scope",
        "workspace",
        "--yes",
    ];
    let mut commands: Vec<&[&str]> = vec![&["init"], &["status"], &["search", "order"], &install];
    if cfg!(unix) {
        commands.push(&["doctor"]);
    }
    let mut longest = 0;
    for args in commands {
        let free = workspace.run(args);
        longest = longest.max(
            free.combined()
                .lines()
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(0),
        );
        for columns in ["100000", "0", "abc"] {
            let run = workspace.run_with(&[("COLUMNS", columns)], args);
            for (given, expected) in [(&run.stdout, &free.stdout), (&run.stderr, &free.stderr)] {
                assert_eq!(
                    masked(&workspace, given),
                    masked(&workspace, expected),
                    "{args:?} at {columns}"
                );
            }
        }
        for line in free.combined().lines() {
            if line.starts_with("hint: ") || line.starts_with("warning: ") {
                assert!(
                    line.ends_with('.') || line.ends_with(')'),
                    "{args:?}: {line:?}"
                );
            }
        }
    }
    assert!(longest > 100, "no line shows that nothing is wrapped");
    let installed = workspace.run(&install);
    let warning = installed
        .stderr
        .lines()
        .find(|line| line.starts_with("warning: "))
        .expect("warning");
    assert!(warning.chars().count() > 100, "{warning}");
    assert!(warning.ends_with("the workspace."), "{warning}");

    #[cfg(unix)]
    {
        let checks = workspace.cairn(&["doctor"]);
        let hint = checks
            .lines()
            .find(|line| line.starts_with("  hint: "))
            .expect("hint");
        assert!(
            hint.chars().count() > 100 && hint.ends_with('.'),
            "{checks}"
        );
    }

    for args in [&["--help"][..], &["index", "--help"], &["search", "--help"]] {
        let help = workspace.cairn(args);
        for line in help.lines() {
            let one_word = !line.trim().contains(' ');
            assert!(
                line.chars().count() <= 100 || one_word,
                "{args:?}: {line:?}"
            );
        }
        assert!(help.lines().any(|line| line.chars().count() > 80), "{help}");
    }
}

#[test]
fn nothing_follows_a_duration() {
    let workspace = Workspace::new("style-duration");
    let ws = utf8(&workspace.ws).to_string();
    let fresh = workspace.empty.parent().expect("root").join("fresh");
    std::fs::create_dir_all(fresh.join(".git")).expect("repo marker");
    std::fs::write(fresh.join("one.py"), "def one():\n    return 1\n").expect("source");
    let duration = Regex::new(r"\b\d+\.\ds\b").expect("pattern");

    for (dir, args, timed) in [
        (&workspace.ws, vec!["index", "--workspace", &ws], 7),
        (
            &workspace.ws,
            vec!["index", "--workspace", &ws, "--with-closure"],
            8,
        ),
        (&fresh, vec!["init"], 1),
        (&workspace.ws, vec!["embed"], 1),
    ] {
        let run = expect(&workspace, dir, 0, &args);
        let lines: Vec<&str> = run
            .stdout
            .lines()
            .filter(|line| duration.is_match(line))
            .collect();
        assert_eq!(lines.len(), timed, "{args:?}: {}", run.report());
        for line in lines {
            let end = duration.find_iter(line).last().expect("duration").end();
            assert_eq!(end, line.len(), "{args:?}: {line:?}");
        }
    }
}

/// Everything meant for another program, in one text per source.
fn machine_text(
    workspace: &Workspace,
    env: &[(&str, &str)],
    options: &[&str],
    out: &str,
) -> Vec<String> {
    let entry = "knowledge/business-rule/orders-are-saved-once";
    let commands: [&[&str]; 30] = [
        &["def", "save", "--json"],
        &["callers", "add", "--json"],
        &["callees", "create", "--json"],
        &["search", "order", "--json"],
        &["grep", "save", "--json"],
        &["impact", "Money", "--json"],
        &["impact", "--diff", "--json"],
        &["impact", "--diff", "--format", "markdown"],
        &["impact", "--diff", "--format", "mermaid"],
        &["deps", "api", "--json"],
        &["map", "--json"],
        &["story", "Create an order", "--json"],
        &["rationale", "--json"],
        &["viz", "--symbol", "save"],
        &["viz", "--scope", "repo", "--repo", "api", "--format", "dot"],
        &["viz", "--scope", "deps", "--format", "json"],
        &["knowledge", "list", "--json"],
        &["knowledge", "islands", "--json"],
        &["knowledge", "related", entry, "--json"],
        &["knowledge", "chain", entry, "--json"],
        &["knowledge", "review", "--json"],
        &["knowledge", "suggest", "--json"],
        &["knowledge", "suggest"],
        &["term", "list", "--json"],
        &["memory", "review"],
        &["memory", "digest"],
        &["config", "--json"],
        &["config", "--mcp-config"],
        &["config", "--db"],
        &["version"],
    ];
    let mut commands = commands.to_vec();
    commands.push(&["metrics", "--json"]);
    if cfg!(unix) {
        commands.push(&["doctor", "--json"]);
        commands.push(&["report"]);
        commands.push(&["report", "--json"]);
    }
    let stamp = Regex::new(r"\d{4}-\d\d-\d\dT[0-9:.]+(\+00:00|Z)").expect("pattern");
    let age = Regex::new(r"\b\d+[smhd] old\b").expect("pattern");
    let mut texts: Vec<String> = commands
        .into_iter()
        .map(|args| {
            let run = workspace.run_with(env, &[options, args].concat());
            assert_eq!(run.code, Some(0), "{args:?}: {}", run.report());
            assert!(!run.stdout.contains('\x1b'), "{args:?}: {}", run.report());
            if args.contains(&"--json") {
                serde_json::from_str::<serde_json::Value>(&run.stdout)
                    .unwrap_or_else(|e| panic!("{args:?}: {e}: {}", run.report()));
            }
            let text = stamp.replace_all(&run.stdout, "<at>").into_owned();
            format!("{args:?}\n{}", age.replace_all(&text, "<age> old"))
        })
        .collect();
    let skill = [
        "skill",
        "generate",
        "orders.service.OrderService.create",
        "--output",
        out,
    ];
    let run = workspace.run_with(env, &[options, &skill].concat());
    assert_eq!(run.code, Some(0), "{}", run.report());
    let file = std::fs::read_to_string(Path::new(out).join("SKILL.md")).expect("skill file");
    assert!(!file.contains('\x1b'), "{file}");
    texts.push(stamp.replace_all(&file, "<at>").into_owned());
    texts
}

#[test]
fn machine_text_ignores_width_and_colour() {
    let workspace = prepared("style-machine");
    workspace.write(
        "api/src/orders.controller.ts",
        "export const changed = 1;\n",
    );
    #[cfg(unix)]
    let _daemon = Daemon::start(&workspace);
    let root = workspace.empty.parent().expect("root");
    let [plain_skill, styled_skill] = ["plain", "styled"].map(|name| root.join(name));
    // The first answers may record what later ones report.
    machine_text(&workspace, &[], &[], utf8(&plain_skill));

    let plain = machine_text(&workspace, &[], &[], utf8(&plain_skill));
    let styled = machine_text(
        &workspace,
        &[("COLUMNS", "20")],
        &["--color", "always"],
        utf8(&styled_skill),
    );

    for (styled, plain) in styled.iter().zip(&plain) {
        assert_eq!(styled, plain);
    }
}
