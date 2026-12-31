// F1
//! `cairn index`: the steps it shows, the links it counts, and what a refused or stopped run leaves.

mod common;

use std::path::PathBuf;

use cairn_build::scip::proto;
use common::{Fixture, Run, run_cairn};
use prost::Message as _;
use rusqlite::Connection;

const SQL_REPO: &str = "import { OrderRepo } from './order.repo';\n\
    export class SqlRepo implements OrderRepo { save() {} }\n";
const ORDERS_SERVICE: &str = "import { OrderRepo } from './order.repo';\n\
    export class OrdersService {\n\
    \x20 constructor(private readonly repo: OrderRepo) {}\n\
    \x20 create() { this.repo.save(); }\n\
    }\n";

/// Two routes and four calls: one exact, one ambiguous, and two on an interface that has two
/// implementations.
const SHOP: [(&str, &str); 8] = [
    (
        "src/order.repo.ts",
        "export interface OrderRepo { save(): void; }\n",
    ),
    ("src/sql.repo.ts", SQL_REPO),
    (
        "src/file.repo.ts",
        "import { OrderRepo } from './order.repo';\n\
         export class FileRepo implements OrderRepo { save() {} }\n",
    ),
    ("src/orders.service.ts", ORDERS_SERVICE),
    (
        "src/archive.service.ts",
        "import { OrderRepo } from './order.repo';\n\
         export class ArchiveService {\n\
         \x20 constructor(private readonly repo: OrderRepo) {}\n\
         \x20 archive() { this.repo.save(); render(); }\n\
         }\n",
    ),
    (
        "src/orders.controller.ts",
        "import { Controller, Get, Post } from '@nestjs/common';\n\
         import { OrdersService } from './orders.service';\n\
         @Controller('orders')\n\
         export class OrdersController {\n\
         \x20 constructor(private readonly orders: OrdersService) {}\n\
         \x20 @Post()\n\
         \x20 create() { return this.orders.create(); }\n\
         \x20 @Get(':id')\n\
         \x20 find() { return 'one'; }\n\
         }\n",
    ),
    ("src/csv.ts", "export function render() {}\n"),
    ("src/json.ts", "export function render() {}\n"),
];

fn shop(tag: &str) -> Fixture {
    let project = repository(tag);
    for (path, source) in SHOP {
        write_source(&project, path, source);
    }
    project
}

/// A repository without source files.
fn repository(tag: &str) -> Fixture {
    let project = Fixture::new(tag);
    std::fs::remove_file(project.repo.join("mod.py")).expect("remove the default source");
    project
}

fn write_source(project: &Fixture, path: &str, source: &str) {
    let path = project.repo.join(path);
    std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
    std::fs::write(path, source).expect("source");
}

/// Run `cairn` in the repository, on its own store.
fn cairn(project: &Fixture, env: &[(&str, &str)], args: &[&str]) -> Run {
    let env = [&[("COLUMNS", "1000")], env].concat();
    run_cairn(&project.home, Some(&project.repo), &env, args, None)
}

fn index(project: &Fixture) -> Run {
    let run = cairn(project, &[], &["index"]);
    assert!(run.ok(), "{}", run.report());
    run
}

/// What queries print about the shop, without a refresh of the index before them.
fn answers(project: &Fixture) -> String {
    [
        &["callers", "create"][..],
        &["callers", "save", "--json"],
        &["impact", "save"],
        &["status", "--details"],
    ]
    .map(|args| {
        let run = cairn(project, &[("CAIRN_NO_REFRESH", "1")], args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    })
    .concat()
}

/// The store of the only indexed workspace.
fn store(project: &Fixture) -> PathBuf {
    std::fs::read_dir(&project.home)
        .expect("home")
        .map(|entry| entry.expect("entry").path().join(".kg"))
        .find(|store| store.is_file())
        .expect("a store")
}

fn registry(project: &Fixture) -> Option<String> {
    std::fs::read_to_string(project.home.join("workspaces.json")).ok()
}

/// Every settled step with its result, in the order shown.
fn steps(run: &Run) -> Vec<(&str, &str)> {
    run.stdout
        .lines()
        .filter_map(|line| line.strip_prefix("│  ◆ ")?.split_once(" — "))
        .collect()
}

/// The steps with their results; fails when one does not end with its time.
fn timed_results(run: &Run) -> Vec<(&str, &str)> {
    let time = regex::Regex::new(r"^(?:(.+), )?\d+\.\ds$").expect("pattern");
    steps(run)
        .into_iter()
        .map(|(label, shown)| {
            let found = time
                .captures(shown)
                .unwrap_or_else(|| panic!("{label} shows no time: {}", run.report()));
            (label, found.get(1).map_or("", |result| result.as_str()))
        })
        .collect()
}

/// The value of one summary row.
fn summary(run: &Run, label: &str) -> String {
    run.stdout
        .lines()
        .filter_map(|line| line.strip_prefix("│ ")?.strip_suffix('│'))
        .find_map(|row| row.strip_prefix(&format!("{label:14} ")))
        .unwrap_or_else(|| panic!("no {label} row: {}", run.report()))
        .trim()
        .to_string()
}

fn assert_resolved(run: &Run, expected: &str) {
    let line = format!("│ edges resolved: {expected} ");
    assert!(run.stdout.contains(&line), "{expected}: {}", run.report());
}

fn assert_one_error(run: &Run, text: &str) {
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(run.stderr.starts_with("Error: "), "{}", run.report());
    assert_eq!(run.stderr.lines().count(), 1, "{}", run.report());
    assert!(run.stderr.contains(text), "{text}: {}", run.report());
    assert!(run.stdout.contains("└ Failed"), "{}", run.report());
}

fn count(project: &Fixture, sql: &str) -> i64 {
    Connection::open(store(project))
        .expect("open store")
        .query_row(sql, [], |row| row.get(0))
        .expect("count")
}

#[test]
#[cfg(unix)]
fn index_shows_steps_counts_and_registers() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = shop("index-steps");
    write_source(&project, "src/gone.ts", "export const gone = 1;\n");
    // Git runs between the scan and the parse, so this one takes a listed file away.
    let bin = project.home.join("bin");
    std::fs::create_dir(&bin).expect("bin");
    let git = bin.join("git");
    let gone = project.repo.join("src/gone.ts");
    std::fs::write(
        &git,
        format!("#!/bin/sh\n/bin/rm -f '{}'\nexit 1\n", gone.display()),
    )
    .expect("git");
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(registry(&project), None);

    let run = cairn(
        &project,
        &[("PATH", bin.to_str().expect("utf8"))],
        &["index"],
    );

    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        timed_results(&run),
        [
            ("Census", "9 files (9 typescript)"),
            ("Parsing code", "8 files, 1 not parsed"),
            ("Resolving names", ""),
            ("SCIP links", "none configured"),
            (
                "Linking routes and implementations",
                "2 routes, 4 inferred links"
            ),
            ("Saving index", ""),
        ]
    );
    assert_eq!(summary(&run, "files"), "8");
    assert_eq!(summary(&run, "not parsed"), "1");
    assert_eq!(summary(&run, "routes"), "2");
    assert_eq!(summary(&run, "inferred"), "4 links, not counted as exact");
    assert_resolved(&run, "1 exact (25%)  ·  1 ambiguous  ·  2 unresolved");
    let registered = registry(&project).expect("registry");
    assert!(
        registered.contains(project.repo.to_str().expect("utf8")),
        "{registered}"
    );
}

#[test]
fn refused_index_registers_nothing_and_keeps_old_index() {
    let empty = repository("index-empty");
    let run = cairn(&empty, &[], &["index"]);
    assert_one_error(&run, &empty.repo.display().to_string());
    assert_eq!(registry(&empty), None);

    let invalid = shop("index-invalid");
    let config = invalid.repo.join("cairn.json");
    let named = config.display().to_string();
    std::fs::write(&config, "{\"exclude\": [").expect("config");
    let run = cairn(&invalid, &[], &["index"]);
    assert_one_error(&run, &named);
    assert_eq!(registry(&invalid), None);

    std::fs::remove_file(&config).expect("remove config");
    index(&invalid);
    let (registered, before) = (registry(&invalid), answers(&invalid));
    std::fs::write(&config, "{\"exclude\": [").expect("config");
    let run = cairn(&invalid, &[], &["index"]);
    assert_one_error(&run, &named);
    assert_eq!(registry(&invalid), registered);
    assert_eq!(answers(&invalid), before);

    let wrong_option = cairn(&invalid, &[], &["index", "--unknown"]);
    assert_eq!(wrong_option.code, Some(2), "{}", wrong_option.report());
}

/// A panel title is padded to the panel width, so its fill gets back what the time took.
fn mask_times(output: &str) -> String {
    let time = regex::Regex::new(r"(?<time>\d+\.\ds)(?:(?<fill> [─\n]+)╮)?").expect("pattern");
    time.replace_all(output, |found: &regex::Captures| match found.name("fill") {
        Some(fill) => {
            let taken = "─".repeat(found["time"].len() - "0.0s".len());
            format!("0.0s{}{taken}╮", fill.as_str())
        }
        None => "0.0s".to_string(),
    })
    .into_owned()
}

#[test]
fn durations_of_ten_seconds_or_more_are_masked_whole() {
    let output = |time: &str, fill: usize| {
        let line = "─".repeat(40);
        let rest = "─".repeat(fill - 40);
        let step = format!("│  ◆ Saving index — {time}\n");
        let wide = format!("╭─ Indexed in {time} {line}{rest}╮\n");
        let narrow = format!("╭─ Indexed in {time} \n{line}\n{rest}╮\n");
        step + &wide + &narrow
    };

    for (time, fill) in [("1.2s", 60), ("12.3s", 59), ("100.0s", 58)] {
        assert_eq!(
            mask_times(&output(time, fill)),
            output("0.0s", 60),
            "{time}"
        );
    }
}

#[test]
fn colour_does_not_move_the_index_output() {
    const LINK_STEP: &str =
        "│  ◆ Linking routes and implementations — 2 routes, 4 inferred links, 0.0s";
    let codes = regex::Regex::new(r"\x1b\[[0-9;]*m").expect("pattern");
    let project = shop("index-colour");

    for columns in ["80", "40"] {
        let [plain, coloured] = ["never", "always"].map(|mode| {
            let env = [("COLUMNS", columns)];
            let run = cairn(&project, &env, &["--color", mode, "index"]);
            assert!(run.ok(), "{}", run.report());
            mask_times(&run.stdout)
        });

        assert!(coloured.contains("\x1b[1;32m└ Done\x1b[0m"), "{coloured}");
        let shown = codes.replace_all(&coloured, "");
        assert_eq!(shown, plain, "at {columns} columns");
        if columns == "80" {
            assert!(shown.lines().any(|line| line == LINK_STEP), "{shown}");
            let framed = shown.lines().filter(|line| line.ends_with(['╮', '│', '╯']));
            let widths: Vec<usize> = framed
                .filter(|line| *line != "│")
                .map(|line| line.chars().count())
                .collect();
            assert_eq!(widths, [80; 11], "{shown}");
        }
    }
}

#[test]
fn a_failed_index_closes_in_the_error_colour() {
    let empty = repository("index-failed-colour");
    let run = cairn(&empty, &[], &["--color", "always", "index"]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    let closing = "\x1b[1;31m└ Failed\x1b[0m\n";
    assert!(run.stdout.ends_with(closing), "{}", run.report());
}

#[test]
fn missing_scip_index_is_reported_and_name_links_kept() {
    let project = shop("index-scip-missing");
    configure_scip(&project, "");
    let no_indexer = project.home.join("no-indexer");
    std::fs::create_dir(&no_indexer).expect("folder");

    for (opt_in, result) in [
        (
            "",
            "not used: index file missing and CAIRN_SCIP_COMMANDS not set, name matches kept",
        ),
        ("1", "not used: index file missing, name matches kept"),
    ] {
        let run = cairn(
            &project,
            &[
                ("PATH", no_indexer.to_str().expect("utf8")),
                ("CAIRN_SCIP_COMMANDS", opt_in),
            ],
            &["index"],
        );

        assert!(run.ok(), "{}", run.report());
        let scip = ("SCIP links", result);
        assert!(timed_results(&run).contains(&scip), "{}", run.report());
        assert_resolved(&run, "1 exact (25%)  ·  1 ambiguous  ·  2 unresolved");
        assert_eq!(summary(&run, "inferred"), "4 links, not counted as exact");
    }
}

#[test]
fn a_reason_for_unused_scip_indexes_is_named_once() {
    const OVER_THE_READ_LIMIT: u64 = (256 << 20) + 1;
    let project = shop("index-scip-reasons");
    let config = r#"{"scip": {"indexes": {"python": "large.scip", "typescript": "corrupt.scip"}}}"#;
    std::fs::write(project.repo.join("cairn.json"), config).expect("config");
    std::fs::write(project.repo.join("corrupt.scip"), [0xff; 16]).expect("corrupt index");
    let large = std::fs::File::create(project.repo.join("large.scip")).expect("large index");
    large.set_len(OVER_THE_READ_LIMIT).expect("sparse file");

    let run = index(&project);

    let result = "not used: index file not readable, index file too large, name matches kept";
    assert!(
        timed_results(&run).contains(&("SCIP links", result)),
        "{}",
        run.report()
    );
}

#[test]
#[cfg(unix)]
fn outdated_files_of_a_scip_index_are_counted() {
    let project = shop("index-scip-outdated");
    index(&project);
    write_scip_index(&project);
    let config = serde_json::json!({ "scip": {
        "generated": { "typescript": true },
        "commands": { "typescript": [
            "sh", "-c", "cp index.scip '$out' && touch -t 200201010000 '$out'"
        ] },
    } });
    std::fs::write(project.repo.join("cairn.json"), config.to_string()).expect("config");
    let older = std::process::Command::new("touch")
        .args(["-t", "200101010000", "src/orders.service.ts"])
        .current_dir(&project.repo)
        .status()
        .expect("touch");
    assert!(older.success());

    let run = cairn(&project, &[("CAIRN_SCIP_COMMANDS", "1")], &["index"]);

    assert!(run.ok(), "{}", run.report());
    let scip = ("SCIP links", "1 link, 1 file out of date");
    assert!(timed_results(&run).contains(&scip), "{}", run.report());
}

/// Name `index.scip` for TypeScript, with an optional command that is to write it.
fn configure_scip(project: &Fixture, command: &str) {
    let mut scip = serde_json::json!({ "indexes": { "typescript": "index.scip" } });
    if !command.is_empty() {
        scip["commands"] = serde_json::json!({ "typescript": ["sh", "-c", command] });
    }
    let config = serde_json::json!({ "scip": scip }).to_string();
    std::fs::write(project.repo.join("cairn.json"), config).expect("config");
}

#[test]
#[cfg(unix)]
fn interrupted_index_keeps_previous_answers() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let project = shop("index-interrupted");
    index(&project);
    let edited = ORDERS_SERVICE.replace("create()", "place()");
    write_source(&project, "src/orders.service.ts", &edited);
    let before = answers(&project);

    // The indexer runs after the parse step and holds the build there.
    let reached = project.home.join("scip-step");
    configure_scip(
        &project,
        &format!(": > '{}'; exec sleep 60", reached.display()),
    );
    let env = [("COLUMNS", "1000"), ("CAIRN_SCIP_COMMANDS", "1")];
    let build = common::cairn_command(&project.home, Some(&project.repo), &env, &["index"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("spawn cairn");
    let deadline = Instant::now() + Duration::from_secs(50);
    while !reached.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: the child leads its own process group and has not been waited for.
    unsafe { libc::kill(-(build.id() as libc::pid_t), libc::SIGKILL) };
    let output = build.wait_with_output().expect("wait for cairn");
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{shown}");
    assert!(shown.contains("Parsing code"), "{shown}");
    assert!(!shown.contains("Saving index"), "{shown}");
    assert_eq!(answers(&project), before, "after a stopped run");

    let store = store(&project);
    let folder = store.parent().expect("store folder");
    configure_scip(&project, &format!("chmod 555 '{}'", folder.display()));
    let run = cairn(&project, &[("CAIRN_SCIP_COMMANDS", "1")], &["index"]);
    let writable_anyway = std::fs::write(folder.join("probe"), "").is_ok();
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // A privileged runner is not restricted by the mode bits.
    if !writable_anyway {
        assert_eq!(run.code, Some(1), "{}", run.report());
        assert!(run.stdout.contains("✗ Saving index"), "{}", run.report());
        assert_eq!(answers(&project), before, "after a failed save");
    }

    std::fs::remove_file(project.repo.join("cairn.json")).expect("remove config");
    index(&project);
    assert_ne!(answers(&project), before, "a complete run takes the edit");
}

#[test]
fn index_and_sync_refuse_while_build_lock_held() {
    let project = shop("index-locked");
    index(&project);
    let store = store(&project);
    let edited = ORDERS_SERVICE.replace("create()", "place()");
    write_source(&project, "src/orders.service.ts", &edited);
    let before = answers(&project);

    let lock = cairn_store::swap::build_lock(&store).expect("hold the build lock");
    for command in ["index", "sync"] {
        let run = cairn(&project, &[], &[command]);
        assert_eq!(run.code, Some(1), "{command}: {}", run.report());
        assert!(
            run.stderr.contains("Cannot acquire build lock"),
            "{command}: {}",
            run.report()
        );
        assert_eq!(answers(&project), before, "{command}");
    }
    drop(lock);

    index(&project);
    write_source(&project, "src/orders.service.ts", ORDERS_SERVICE);
    let synced = cairn(&project, &[], &["sync"]);
    assert!(synced.ok(), "{}", synced.report());
}

/// Write `index.scip`, which says that the orders service calls `SqlRepo.save`.
fn write_scip_index(project: &Fixture) {
    const DEFINITION: i32 = 1;
    let index = proto::Index {
        documents: vec![
            save_in("src/sql.repo.ts", SQL_REPO, DEFINITION),
            save_in("src/orders.service.ts", ORDERS_SERVICE, 0),
        ],
        ..proto::Index::default()
    };
    std::fs::write(project.repo.join("index.scip"), index.encode_to_vec()).expect("index");
}

/// A SCIP document with one occurrence of `save`, where the source first has it.
fn save_in(path: &str, source: &str, roles: i32) -> proto::Document {
    let (line, column) = source
        .lines()
        .enumerate()
        .find_map(|(line, text)| Some((line as i32, text.find("save()")? as i32)))
        .expect("a line with save");
    proto::Document {
        relative_path: path.to_string(),
        occurrences: vec![proto::Occurrence {
            symbol: "scip-typescript npm shop 1.0.0 src/`sql.repo.ts`/SqlRepo#save().".to_string(),
            symbol_roles: roles,
            typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(
                proto::SingleLineRange {
                    line,
                    start_character: column,
                    end_character: column + 4,
                },
            )),
            ..proto::Occurrence::default()
        }],
        ..proto::Document::default()
    }
}

#[test]
fn final_counts_equal_stored_links_after_scip() {
    let project = shop("index-scip-counts");
    write_scip_index(&project);
    configure_scip(&project, "");

    let run = index(&project);

    let results = timed_results(&run);
    assert_eq!(results.len(), 6, "{}", run.report());
    assert!(results.contains(&("SCIP links", "1 link")), "{results:?}");
    assert_resolved(&run, "2 exact (50%)  ·  1 ambiguous  ·  1 unresolved");
    assert_eq!(summary(&run, "routes"), "2");
    assert_eq!(summary(&run, "inferred"), "2 links, not counted as exact");

    for (label, table) in [
        ("files", "files"),
        ("symbols", "symbols"),
        ("edges", "edges"),
        ("imports", "imports"),
        ("routes", "routes"),
    ] {
        let stored = count(&project, &format!("SELECT COUNT(*) FROM {table}"));
        assert_eq!(summary(&run, label), stored.to_string(), "{label}");
    }
    assert_eq!(count(&project, "SELECT COUNT(*) FROM inferred_links"), 2);
    for (label, expected) in [("exact", 2), ("ambiguous", 1), ("unresolved", 1)] {
        let sql = format!(
            "SELECT COUNT(*) FROM edges
             WHERE kind IN ('calls', 'references') AND resolution = '{label}'"
        );
        assert_eq!(count(&project, &sql), expected, "{label}");
    }
    assert_eq!(
        count(&project, "SELECT COUNT(*) FROM edges WHERE source = 'scip'"),
        1
    );
}

#[test]
fn import_scip_drops_inferred_links_of_settled_calls() {
    let project = shop("index-import-scip");
    index(&project);
    let from_orders = "SELECT COUNT(*) FROM inferred_links l JOIN symbols s ON s.id = l.source_id
        WHERE s.name = 'create'";
    let all = "SELECT COUNT(*) FROM inferred_links";
    assert_eq!((count(&project, from_orders), count(&project, all)), (2, 4));
    write_scip_index(&project);

    let run = cairn(&project, &[], &["import-scip", "index.scip"]);

    assert!(run.ok(), "{}", run.report());
    assert_eq!((count(&project, from_orders), count(&project, all)), (0, 2));
}

/// Run `cairn` above the repositories, where the workspace holds them all.
fn above(project: &Fixture, args: &[&str]) -> Run {
    run_cairn(
        &project.home,
        Some(&project.ws),
        &[("COLUMNS", "1000")],
        args,
        None,
    )
}

fn passed(run: Run) -> Run {
    assert!(run.ok(), "{}", run.report());
    run
}

/// A second repository beside the shop's: it has the routes and inferred links, and calls
/// `formatOrder` of the first.
fn two_repositories(tag: &str) -> Fixture {
    let project = repository(tag);
    write_source(
        &project,
        "src/format.ts",
        "export function formatOrder() {}\n",
    );
    write_source(
        &project,
        "src/status.controller.ts",
        &status_controller("status"),
    );
    std::fs::create_dir_all(project.ws.join("web/.git")).expect("repo marker");
    for (path, source) in SHOP {
        write_web(&project, path, source);
    }
    write_web(&project, "src/receipt.ts", RECEIPT);
    project
}

const RECEIPT: &str = "import { formatOrder } from '../../repo/src/format';\n\
    export function receipt() { formatOrder(); }\n";

fn status_controller(route: &str) -> String {
    format!(
        "import {{ Controller, Get }} from '@nestjs/common';\n\
         @Controller()\n\
         export class StatusController {{\n\
         \x20 @Get('{route}')\n\
         \x20 status() {{ return 'ok'; }}\n\
         }}\n"
    )
}

fn write_web(project: &Fixture, path: &str, source: &str) {
    write_source(project, &format!("../web/{path}"), source);
}

fn edit_first(project: &Fixture) {
    write_source(
        project,
        "src/format.ts",
        "export function formatOrder() {}\nexport function added() {}\n",
    );
    write_source(
        project,
        "src/status.controller.ts",
        &status_controller("health"),
    );
}

fn texts(project: &Fixture, sql: &str) -> Vec<String> {
    let conn = Connection::open(store(project)).expect("open store");
    let mut statement = conn.prepare(sql).expect("prepare");
    statement
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("rows")
}

fn web_rows(project: &Fixture) -> Vec<String> {
    texts(
        project,
        "SELECT f.id || ' ' || f.path || ' ' || f.hash || ' ' || s.id || ' ' || s.name
         FROM files f JOIN symbols s ON s.file_id = f.id
         WHERE f.repo_id = 'web' ORDER BY f.path, s.id",
    )
}

/// Every route and inferred link, by names that do not depend on row ids.
fn links(project: &Fixture) -> Vec<String> {
    texts(
        project,
        "SELECT f.repo_id || '/' || f.path || ' ' || s.name || ' ' || r.method || ' ' || r.path
         FROM routes r JOIN symbols s ON s.id = r.handler_id JOIN files f ON f.id = s.file_id
         UNION ALL
         SELECT f.repo_id || '/' || f.path || ' ' || s.name || ':' || l.line || ' -> ' ||
                tf.repo_id || '/' || tf.path || ' ' || t.name
         FROM inferred_links l
         JOIN symbols s ON s.id = l.source_id JOIN files f ON f.id = s.file_id
         JOIN symbols t ON t.id = l.target_id JOIN files tf ON tf.id = t.file_id
         ORDER BY 1",
    )
}

fn calls_into_first(project: &Fixture) -> i64 {
    count(
        project,
        "SELECT COUNT(*) FROM edges e
         JOIN symbols caller ON caller.id = e.source_id
         JOIN symbols t ON t.id = e.target_id JOIN files f ON f.id = t.file_id
         WHERE caller.name = 'receipt' AND t.name = 'formatOrder' AND f.repo_id = 'repo'",
    )
}

fn assert_summary_counts_the_store(project: &Fixture, run: &Run) {
    for (label, table) in [
        ("repos", "repos"),
        ("files", "files"),
        ("symbols", "symbols"),
        ("edges", "edges"),
        ("imports", "imports"),
        ("routes", "routes"),
        ("skipped", "skipped_files"),
        ("not parsed", "parse_errors"),
    ] {
        let stored = count(project, &format!("SELECT COUNT(*) FROM {table}"));
        assert_eq!(summary(run, label), stored.to_string(), "{label}");
    }
    let inferred = count(project, "SELECT COUNT(*) FROM inferred_links");
    let shown = format!("{inferred} links, not counted as exact");
    assert_eq!(summary(run, "inferred"), shown);
}

/// Skipped and unparsed files of the second repository, which only a count of the whole store shows.
fn mark_web_files(project: &Fixture) {
    let size = usize::try_from(cairn_build::scanner::MAX_FILE_SIZE).expect("size");
    write_web(project, "src/big.ts", &"/".repeat(size + 1));
}

fn record_parse_error(project: &Fixture) {
    Connection::open(store(project))
        .expect("open store")
        .execute(
            "INSERT INTO parse_errors (id, file_path, repo_id, error_message)
             VALUES ('unreadable', 'src/unreadable.ts', 'web', 'unreadable')",
            [],
        )
        .expect("parse error");
}

#[test]
fn index_repo_rebuilds_only_that_repository() {
    let project = two_repositories("index-repo");
    mark_web_files(&project);
    passed(above(&project, &["index"]));
    record_parse_error(&project);
    assert_eq!(calls_into_first(&project), 1);
    std::fs::remove_file(project.home.join("workspaces.json")).expect("registry");

    let only_first = two_repositories("index-repo-copy");
    mark_web_files(&only_first);
    edit_first(&only_first);
    passed(above(&only_first, &["index"]));

    edit_first(&project);
    write_web(
        &project,
        "src/receipt.ts",
        &format!("{RECEIPT}export function pending() {{}}\n"),
    );
    let before = web_rows(&project);

    let run = passed(above(&project, &["index", "--repo", "repo"]));

    let added = "SELECT COUNT(*) FROM symbols WHERE name = 'added'";
    assert_eq!(count(&project, added), 1, "{}", run.report());
    assert_eq!(web_rows(&project), before);
    assert_eq!(calls_into_first(&project), 1);
    assert_eq!(links(&project), links(&only_first));
    assert!(
        links(&project)
            .iter()
            .any(|link| link.ends_with("GET /health")),
        "{:?}",
        links(&project)
    );
    assert_summary_counts_the_store(&project, &run);
    assert_eq!(registry(&project), None);

    let unknown = above(&project, &["index", "--repo", "nosuch"]);
    let line = format!(
        "repository 'nosuch' was not discovered under {}; known repositories: repo, web",
        project.ws.display()
    );
    assert_one_error(&unknown, &line);
    let spelled_as_path = above(&project, &["index", "--repo", "./repo"]);
    assert_one_error(&spelled_as_path, "repository './repo' was not discovered");
    assert_eq!(web_rows(&project), before);

    let web_files = "SELECT COUNT(*) FROM files WHERE repo_id = 'web'";
    let held = count(&project, web_files);
    std::fs::remove_dir_all(project.ws.join("web/src")).expect("remove sources");
    let emptied = passed(above(&project, &["index", "--repo", "web"]));
    assert_eq!(count(&project, web_files), held);
    assert_summary_counts_the_store(&project, &emptied);
    passed(above(&project, &["sync"]));
    assert_eq!(count(&project, web_files), 0);

    Connection::open(store(&project))
        .expect("open store")
        .execute(
            "INSERT INTO repo_build_state (repo_id, state, started_at)
             VALUES ('web', 'building', '2000-01-01T00:00:00Z')",
            [],
        )
        .expect("mark");
    let doctor = above(&project, &["doctor"]);
    assert!(
        doctor.stdout.contains("cairn index --repo web"),
        "{}",
        doctor.report()
    );
}

#[test]
fn a_single_repository_workspace_takes_another_name_for_a_range_only() {
    let project = shop("index-one-repo");
    project.commit_call_chain();
    index(&project);

    let unknown = cairn(&project, &[], &["index", "--repo", "renamed"]);

    assert_one_error(&unknown, "known repositories: repo");
    assert_eq!(count(&project, "SELECT COUNT(*) FROM parse_errors"), 0);
    passed(cairn(&project, &[], &["index", "--repo", "repo"]));
    for form in [&[][..], &["--file", "src/csv.ts"]] {
        let args = [&["sync", "--repo", "renamed"][..], form].concat();
        let refused = cairn(&project, &[], &args);
        assert_eq!(refused.code, Some(1), "{}", refused.report());
        assert!(
            refused.stderr.contains("known repositories: repo"),
            "{}",
            refused.report()
        );
    }
    // An installed git hook keeps the folder name of its install, also in a linked worktree.
    let range = ["sync", "--repo", "renamed", "--diff-ref", "HEAD"];
    passed(cairn(&project, &[], &range));
}

#[test]
fn index_with_closure_builds_it_before_the_swap() {
    let project = repository("index-closure");
    write_source(
        &project,
        "src/chain.ts",
        "export function top() { middle(); }\n\
         function middle() { leaf(); }\n\
         function leaf() {}\n",
    );
    std::fs::create_dir_all(project.ws.join("web/.git")).expect("repo marker");
    write_web(
        &project,
        "src/pair.ts",
        "export function outer() { inner(); }\nfunction inner() {}\n",
    );
    let ws = project.ws.to_str().expect("utf8 workspace").to_string();
    let index = |options: &[&str]| {
        let at = ["index", "--workspace", &ws, "--db", &project.db];
        passed(above(&project, &[&at[..], options].concat()))
    };
    let closure = |sql: &str| -> i64 {
        Connection::open(&project.db)
            .expect("open store")
            .query_row(sql, [], |row| row.get(0))
            .expect("closure")
    };
    let rows = "SELECT COUNT(*) FROM transitive_edges";
    let from = |name: &str| {
        closure(&format!(
            "SELECT COUNT(*) FROM transitive_edges t JOIN symbols s ON s.id = t.source_id
             WHERE s.name = '{name}'"
        ))
    };
    index(&["--with-closure"]);
    write_source(
        &project,
        "src/added.ts",
        "import { top } from './chain';\nexport function added() { top(); }\n",
    );

    let run = index(&["--with-closure"]);

    let steps = timed_results(&run);
    let labels: Vec<&str> = steps.iter().map(|(label, _)| *label).collect();
    assert_eq!(
        labels[labels.len() - 2..],
        ["Transitive closure", "Saving index"],
        "{}",
        run.report()
    );
    let shown = format!("{} edges", closure(rows));
    assert_eq!(steps[steps.len() - 2].1, shown, "{}", run.report());
    assert!(from("added") > 0, "{}", run.report());

    let plain = index(&[]);
    assert_eq!(closure(rows), 0);
    assert!(
        plain.stderr.contains("cairn index --with-closure"),
        "{}",
        plain.report()
    );

    let one = index(&["--repo", "repo", "--with-closure"]);
    assert!(from("added") > 0 && from("outer") > 0, "{}", one.report());
    let shown = ("Transitive closure", format!("{} edges", closure(rows)));
    let steps = timed_results(&one);
    let last = steps.last().expect("steps");
    assert_eq!((last.0, last.1.to_string()), shown, "{}", one.report());
}
