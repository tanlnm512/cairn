//! The links of entries add little time to the commands.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use common::{Fixture, cairn_command};
use rusqlite::Connection;
use serde_json::json;

/// The last version without links of entries.
const BASELINE: &str = "cf57e71f78c502f2b735ab243d15174b4303a2f2";

const ENTRIES: usize = 800;
const PAIR_ENTRIES: usize = 1000;
const PAIRS: usize = 20;
const UNIQUE_NAMES: usize = 16;
const AMBIGUOUS_NAMES: usize = 4;
const PATHS: usize = 2;
const SEED: usize = 1729;
/// Entries that name the measured symbol whatever the generator picks.
const NAMING_THE_SYMBOL: usize = 7;

const MEASURED_RUNS: usize = 5;
const SHORT_CALLS: usize = 20;
const FIRST_BUILD_LIMIT: f64 = 1.0;
const PAIR_LIST_LIMIT: f64 = 2.0;

/// One version with its own workspace, home, store and knowledge folder.
#[derive(Clone)]
struct Side {
    name: &'static str,
    binary: PathBuf,
    home: PathBuf,
    workspace: PathBuf,
    db: PathBuf,
    knowledge: PathBuf,
}

impl Side {
    fn new(root: &Path, name: &'static str, binary: &Path) -> Side {
        let folder = root.join(name);
        let side = Side {
            name,
            binary: binary.to_path_buf(),
            home: folder.join("home"),
            workspace: folder.join("cairn"),
            db: folder.join("index.kg"),
            knowledge: folder.join("knowledge"),
        };
        std::fs::create_dir_all(&side.home).expect("home");
        std::fs::create_dir_all(&side.knowledge).expect("knowledge folder");
        clone_at(&side.workspace, BASELINE);
        side
    }

    fn command(&self, args: &[&str]) -> Command {
        let env = [("CAIRN_KNOWLEDGE", self.knowledge.as_os_str())];
        let pinned = cairn_command(&self.home, Some(&self.workspace), &env, args);
        let mut command = Command::new(&self.binary);
        command.args(pinned.get_args()).arg("--db").arg(&self.db);
        command.current_dir(&self.workspace);
        for (key, value) in pinned.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
    }

    fn succeed(&self, args: &[&str]) -> Output {
        let output = self.command(args).output().expect("run cairn");
        assert!(
            output.status.success(),
            "{} {args:?}: {}",
            self.name,
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    /// Wall time, and 1 when the run failed or its output is not as `expected`.
    fn timed(&self, args: &[&str], expected: impl Fn(&str) -> bool) -> (f64, usize) {
        let mut command = self.command(args);
        let started = Instant::now();
        let output = command.output().expect("run cairn");
        let seconds = started.elapsed().as_secs_f64();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let failed = !output.status.success() || !expected(&stdout);
        if failed {
            eprintln!(
                "{} {args:?}: {}\n{stdout}\n{}",
                self.name,
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        (seconds, usize::from(failed))
    }

    fn workspace_arg(&self) -> &str {
        self.workspace.to_str().expect("utf8")
    }

    fn links(&self) -> Links {
        Links {
            code: count(&self.db, "knowledge_code_links"),
            entry: count(&self.db, "knowledge_edges"),
        }
    }

    fn handled(&self) -> String {
        let links = self.links();
        format!(
            "{} files, {} entries, {} links to entries, {} to code",
            count(&self.db, "files"),
            markdown_files(&self.knowledge.join("wiki/documents"))
                + markdown_files(&self.knowledge.join("memory/tribal")),
            links.entry,
            links.code
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Links {
    code: usize,
    entry: usize,
}

/// 0 for a table that this version's store lacks.
fn count(db: &Path, table: &str) -> usize {
    let conn = Connection::open(db).expect("open store");
    if !conn.table_exists(None, table).expect("table lookup") {
        return 0;
    }
    let rows: i64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("count");
    usize::try_from(rows).expect("row count")
}

fn column(db: &Path, sql: &str) -> Vec<String> {
    let conn = Connection::open(db).expect("open store");
    let mut statement = conn.prepare(sql).expect("prepare");
    statement
        .query_map([], |row| row.get(0))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect()
}

fn markdown_files(folder: &Path) -> usize {
    let Ok(found) = std::fs::read_dir(folder) else {
        return 0;
    };
    found
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "md"))
        .count()
}

fn succeed(command: &mut Command) {
    let status = command.status().expect("start command");
    assert!(status.success(), "{command:?}: {status}");
}

/// A clone of this repository with `commit` checked out.
fn clone_at(target: &Path, commit: &str) {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let git = || {
        let mut git = Command::new("git");
        git.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        git
    };
    succeed(
        git()
            .args(["clone", "--quiet", "--no-checkout"])
            .args([&repository, target]),
    );
    succeed(
        git()
            .arg("-C")
            .arg(target)
            .args(["checkout", "--quiet", "--detach", commit]),
    );
}

/// The release binary of `commit`, built from its checkout `source` once and then kept.
fn baseline_binary(source: &Path, commit: &str) -> PathBuf {
    const PROFILE: &str = "baseline";
    let kept = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cairn-{commit}{}", std::env::consts::EXE_SUFFIX));
    if kept.is_file() {
        return kept;
    }
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("target directory");
    // A profile of its own, because "release" would replace the binary under test.
    succeed(
        Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--locked", "--package", "cairn-cli"])
            .args(["--config", &format!("profile.{PROFILE}.inherits='release'")])
            .args(["--profile", PROFILE])
            .arg("--target-dir")
            .arg(target_dir)
            .current_dir(source),
    );
    let output = target_dir.join(PROFILE);
    std::fs::rename(
        output.join(format!("cairn{}", std::env::consts::EXE_SUFFIX)),
        &kept,
    )
    .expect("keep the Baseline binary");
    std::fs::remove_dir_all(output).expect("remove the Baseline build output");
    kept
}

fn sides(root: &Path) -> [Side; 2] {
    let source = root.join("source");
    clone_at(&source, BASELINE);
    let baseline = baseline_binary(&source, BASELINE);
    [
        Side::new(root, "baseline", &baseline),
        Side::new(root, "new", Path::new(env!("CARGO_BIN_EXE_cairn"))),
    ]
}

/// The names the entries are made of, read from an index of the sources.
struct Vocabulary {
    unique: Vec<String>,
    ambiguous: Vec<String>,
    paths: Vec<String>,
}

impl Vocabulary {
    fn read(db: &Path) -> Vocabulary {
        let names = |having: &str| {
            column(
                db,
                &format!(
                    "SELECT s.name FROM symbols s JOIN files f ON f.id = s.file_id \
                     WHERE s.name GLOB '*[A-Z_]*' AND s.name NOT GLOB '*[^A-Za-z0-9_]*' \
                     GROUP BY s.name HAVING {having} ORDER BY s.name"
                ),
            )
        };
        Vocabulary {
            unique: names("count(DISTINCT f.path || ':' || s.line_start) = 1"),
            // Two files, so that no rule about one file's own symbols can pick one.
            ambiguous: names("count(DISTINCT f.path) > 1"),
            paths: column(
                db,
                "SELECT f.path FROM files f WHERE f.path LIKE '%/%' AND NOT EXISTS \
                 (SELECT 1 FROM files g WHERE g.path LIKE '%/' || f.path) ORDER BY f.path",
            ),
        }
    }
}

/// What the written entries must lead to.
struct Expected {
    links: Links,
    /// Entries that name the measured symbol or its file.
    naming_the_symbol: usize,
}

/// Odd numbers are imported documents, even ones memories.
fn entry_id(number: usize) -> String {
    let folder = if number % 2 == 1 {
        "wiki/documents"
    } else {
        "memory/tribal"
    };
    format!("{folder}/entry-{number:04}")
}

/// Each entry follows the one before and names unique, ambiguous and missing symbols and files.
fn write_entries(
    knowledge: &Path,
    entries: usize,
    vocabulary: &Vocabulary,
    symbol: &str,
    symbol_path: &str,
) -> Expected {
    let Vocabulary {
        unique,
        ambiguous,
        paths,
    } = vocabulary;
    let mut expected = Expected {
        links: Links {
            code: 0,
            entry: entries,
        },
        naming_the_symbol: 0,
    };
    for folder in ["wiki/documents", "memory/tribal"] {
        std::fs::create_dir_all(knowledge.join(folder)).expect("entry folder");
    }
    for number in 1..=entries {
        let (kind, memory) = if number % 2 == 1 {
            ("Document", "")
        } else {
            (
                "Tribal-decision",
                "memory_status: tribal\nmemory_tier: tribal\nmemory_type: decision\nmemory_score: 0.7\n",
            )
        };
        let before = entry_id(if number > 1 { number - 1 } else { entries });
        let day = 1 + number % 28;
        let mut text = format!(
            "---\ntype: {kind}\ntitle: Entry {number:04}\ngenerated:\n  by: cairn/0.28.0\n  \
             at: \"2026-03-{day:02}T09:00:00Z\"\nokf_version: \"0.2\"\n{memory}---\n\n\
             Entry {number:04} follows {before}.\n"
        );
        let mut named = BTreeSet::new();
        for index in 0..UNIQUE_NAMES {
            let mut name = &unique[(SEED + number * UNIQUE_NAMES + index) % unique.len()];
            let symbol = symbol.to_string();
            if index == 0 && number <= NAMING_THE_SYMBOL {
                name = &symbol;
            }
            writeln!(text, "It uses `{name}`.").expect("text");
            named.insert(name.clone());
        }
        for index in 0..AMBIGUOUS_NAMES {
            let name = &ambiguous[(SEED + number * AMBIGUOUS_NAMES + index) % ambiguous.len()];
            writeln!(text, "It may mean `{name}`.").expect("text");
        }
        for index in 0..PATHS {
            let path = &paths[(SEED + number * PATHS + index) % paths.len()];
            writeln!(text, "See `{path}`.").expect("text");
            named.insert(path.clone());
        }
        for index in 0..2 {
            writeln!(text, "Never built: `missing_{number:04}_{index}`.").expect("text");
        }
        expected.links.code += named.len();
        if named.contains(symbol) || named.contains(symbol_path) {
            expected.naming_the_symbol += 1;
        }
        std::fs::write(knowledge.join(format!("{}.md", entry_id(number))), text).expect("entry");
    }
    expected
}

struct Series {
    seconds: Vec<f64>,
    errors: usize,
}

impl Series {
    fn median(&self) -> f64 {
        let mut sorted = self.seconds.clone();
        sorted.sort_by(f64::total_cmp);
        sorted[sorted.len() / 2]
    }

    fn spread(&self) -> f64 {
        let slowest = self.seconds.iter().copied().fold(f64::MIN, f64::max);
        let fastest = self.seconds.iter().copied().fold(f64::MAX, f64::min);
        slowest - fastest
    }

    fn print(&self, row: &str, side: &str, handled: &str) {
        println!(
            "{row} | {side}: median {:.3} s, spread {:.3} s, {} errors, runs {:.3?}; {handled}",
            self.median(),
            self.spread(),
            self.errors,
            self.seconds
        );
    }
}

/// The versions take turns, one warm-up and then five runs; `run` returns seconds and errors.
fn take_turns(sides: &[Side; 2], mut run: impl FnMut(&Side, usize) -> (f64, usize)) -> [Series; 2] {
    let mut series = [(); 2].map(|()| Series {
        seconds: Vec::new(),
        errors: 0,
    });
    for round in 0..=MEASURED_RUNS {
        for (side, one) in sides.iter().zip(&mut series) {
            let (seconds, errors) = run(side, round);
            one.errors += errors;
            if round > 0 {
                one.seconds.push(seconds);
            }
        }
    }
    series
}

/// The mean seconds of twenty calls, and how many of them failed.
fn mean_of_calls(mut call: impl FnMut(usize) -> (f64, usize)) -> (f64, usize) {
    let (seconds, errors) = (0..SHORT_CALLS)
        .map(&mut call)
        .fold((0.0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
    (seconds / SHORT_CALLS as f64, errors)
}

fn load() -> String {
    let output = Command::new("uptime").output().expect("uptime");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Prints one row of the added times and notes every broken condition.
fn judge(
    broken: &mut Vec<String>,
    row: &str,
    limit: f64,
    series: &[Series; 2],
    handled: [String; 2],
) {
    for ((side, one), handled) in ["baseline", "new"].into_iter().zip(series).zip(handled) {
        one.print(row, side, &handled);
        if one.errors > 0 {
            broken.push(format!("{row}: {} errors on {side}", one.errors));
        }
        if one.spread() > limit {
            broken.push(format!(
                "{row}: spread of {side} {:.3} s is wider than the {limit} s allowed",
                one.spread()
            ));
        }
    }
    let added = series[1].median() - series[0].median();
    println!(
        "{row}: added {added:+.3} s, limit {limit} s; load: {}",
        load()
    );
    if added > limit {
        broken.push(format!("{row}: added {added:.3} s, over {limit} s"));
    }
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An MCP session with a server of this version over its store.
fn serve(side: &Side) -> (Daemon, mcp::McpClient) {
    let free = TcpListener::bind("127.0.0.1:0").expect("free port");
    let address: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let mut command = side.command(&["serve", "run", "--port", &address.port().to_string()]);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut daemon = Daemon(command.spawn().expect("start the server"));
    let started = Instant::now();
    while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
        let exited = daemon.0.try_wait().expect("server state");
        assert!(
            exited.is_none(),
            "{}: the server exited: {exited:?}",
            side.name
        );
        assert!(started.elapsed() < Duration::from_secs(30), "no server");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut client = mcp::McpClient::connect(address).expect("client");
    client.initialize();
    (daemon, client)
}

fn listed_under(answer: &str, heading: &str) -> Option<usize> {
    let (_, rest) = answer.split_once(heading)?;
    let (number, _) = rest.split_once(')')?;
    number.parse().ok()
}

/// Held by both tests, so that neither's work is inside a time of the other one.
fn quiet_machine() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn require_release() {
    if cfg!(debug_assertions) {
        panic!("run with --release: the limits compare release builds");
    }
}

#[test]
#[ignore = "builds the Baseline version and measures wall time on a quiet machine"]
fn links_add_little_time_to_daily_commands() {
    require_release();
    let _quiet = quiet_machine();
    let fixture = Fixture::new("links-daily");
    let sides = sides(&fixture.home);
    let [baseline, new] = &sides;
    for side in &sides {
        side.succeed(&["index", "--workspace", side.workspace_arg()]);
    }

    let vocabulary = Vocabulary::read(&baseline.db);
    let symbol = vocabulary
        .unique
        .iter()
        .find(|name| {
            baseline
                .command(&["impact", name])
                .output()
                .expect("impact")
                .status
                .success()
        })
        .expect("a symbol with callers")
        .clone();
    let symbol_path = column(
        &baseline.db,
        &format!(
            "SELECT f.path FROM symbols s JOIN files f ON f.id = s.file_id WHERE s.name = '{symbol}'"
        ),
    )
    .remove(0);
    let [_, expected] = sides
        .each_ref()
        .map(|side| write_entries(&side.knowledge, ENTRIES, &vocabulary, &symbol, &symbol_path));
    for side in &sides {
        side.succeed(&["sync", "--workspace", side.workspace_arg()]);
    }
    assert_eq!(
        new.links(),
        expected.links,
        "links of the {ENTRIES} entries"
    );
    assert_eq!(
        baseline.links().code,
        0,
        "the Baseline links entries to code"
    );
    let naming = expected.naming_the_symbol;
    println!(
        "{ENTRIES} entries, {} of them linked to `{symbol}` or its file {symbol_path}; {} links to code, {} to entries",
        naming, expected.links.code, expected.links.entry
    );

    // The new version keeps every link through each run; the Baseline makes none to code.
    let links_missing = |side: &Side| {
        let lacks = side.name == "new" && side.links() != expected.links;
        if lacks {
            eprintln!("{}: {:?} links", side.name, side.links());
        }
        usize::from(lacks)
    };
    let handled = || sides.each_ref().map(Side::handled);
    let mut broken = Vec::new();

    let series = take_turns(&sides, |side, _| {
        let (seconds, errors) =
            side.timed(&["index", "--workspace", side.workspace_arg()], |_| true);
        (seconds, errors + links_missing(side))
    });
    judge(&mut broken, "index", 0.3, &series, handled());

    let series = take_turns(&sides, |side, _| {
        let (seconds, errors) =
            mean_of_calls(|_| side.timed(&["sync", "--workspace", side.workspace_arg()], |_| true));
        (seconds, errors + links_missing(side))
    });
    judge(
        &mut broken,
        "sync, nothing changed",
        0.1,
        &series,
        handled(),
    );

    let series = take_turns(&sides, |side, round| {
        let changed = side.workspace.join("rust/crates/cairn-cli/src/lib.rs");
        let mut text = std::fs::read_to_string(&changed).expect("source");
        writeln!(text, "// measured {round}").expect("text");
        std::fs::write(&changed, text).expect("change a file");
        let (seconds, errors) =
            side.timed(&["sync", "--workspace", side.workspace_arg()], |_| true);
        (seconds, errors + links_missing(side))
    });
    judge(
        &mut broken,
        "sync, one code file changed",
        0.15,
        &series,
        handled(),
    );

    // The Baseline lists no entry.
    let answers_as_expected =
        |side: &Side, answer: &str, heading: &str, listed: fn(usize, usize) -> bool| {
            let entries = listed_under(answer, heading);
            if side.name == "new" {
                entries.is_some_and(|found| listed(found, naming))
            } else {
                entries.is_none()
            }
        };

    let series = take_turns(&sides, |side, _| {
        mean_of_calls(|_| {
            side.timed(&["impact", &symbol], |answer| {
                answers_as_expected(side, answer, "Knowledge (", |found, naming| found == naming)
            })
        })
    });
    judge(&mut broken, "impact", 0.02, &series, handled());

    let mut servers = sides.each_ref().map(serve);
    let series = take_turns(&sides, |side, round| {
        let (_, client) = &mut servers[usize::from(side.name == "new")];
        mean_of_calls(|call| {
            let started = Instant::now();
            let reply = client.call_tool("explore", json!({ "query": symbol }));
            let seconds = started.elapsed().as_secs_f64();
            let answer = reply["result"]["content"][0]["text"].as_str().unwrap_or("");
            // `explore` also lists the entries of further symbols it matched.
            let failed = reply["result"]["isError"] != false
                || !answer.contains("=== explore")
                || !answers_as_expected(side, answer, "=== Knowledge (", |found, naming| {
                    found >= naming
                });
            if failed {
                eprintln!("{} explore {call}: {reply}", side.name);
            } else if round == 0 && call == 0 {
                println!(
                    "{}: explore lists {} linked entries",
                    side.name,
                    listed_under(answer, "=== Knowledge (").unwrap_or(0)
                );
            }
            (seconds, usize::from(failed))
        })
    });
    drop(servers);
    judge(&mut broken, "explore", 0.02, &series, handled());

    let series = take_turns(&sides, |side, round| {
        mean_of_calls(|call| {
            let title = format!("Measured note {round}-{call}");
            let body = format!("Note {round}-{call} is about `{symbol}`.");
            side.timed(
                &["memory", "record", "decision", &title, "--body", &body],
                |answer| answer.contains("memory/tribal/measured-note-"),
            )
        })
    });
    let recorded = (MEASURED_RUNS + 1) * SHORT_CALLS;
    let saved_links = count(&new.db, "knowledge_code_links") - expected.links.code;
    judge(&mut broken, "memory record", 0.1, &series, handled());
    if saved_links != recorded {
        broken.push(format!(
            "memory record: {saved_links} links for {recorded} saved memories"
        ));
    }

    assert!(broken.is_empty(), "{broken:#?}");
}

#[test]
#[ignore = "builds the Baseline version and measures wall time on a quiet machine"]
fn first_graph_build_and_pair_list_stay_fast() {
    require_release();
    let _quiet = quiet_machine();
    let fixture = Fixture::new("links-first-build");
    let sides = sides(&fixture.home);
    let [baseline, new] = &sides;
    baseline.succeed(&["index", "--workspace", baseline.workspace_arg()]);
    baseline.succeed(&["checkpoint"]);
    let vocabulary = Vocabulary::read(&baseline.db);
    let (symbol, symbol_path) = (&vocabulary.unique[0], &vocabulary.paths[0]);
    let entries = fixture.home.join("entries");
    let expected = write_entries(&entries, ENTRIES, &vocabulary, symbol, symbol_path);
    let mut broken = Vec::new();

    // Both versions sync a fresh copy of the one store only the Baseline has written.
    let first_copy = |side: &Side| {
        let folder = fixture.home.join(side.name).join("first");
        let _ = std::fs::remove_dir_all(&folder);
        let copy = Side {
            workspace: baseline.workspace.clone(),
            db: folder.join("index.kg"),
            knowledge: folder.join("knowledge"),
            ..side.clone()
        };
        write_entries(&copy.knowledge, ENTRIES, &vocabulary, symbol, symbol_path);
        std::fs::copy(&baseline.db, &copy.db).expect("copy the store");
        copy
    };
    let mut handled = [String::new(), String::new()];
    let series = take_turns(&sides, |side, _| {
        let copy = first_copy(side);
        let (seconds, errors) =
            copy.timed(&["sync", "--workspace", copy.workspace_arg()], |_| true);
        let (links, wanted) = (copy.links(), expected.links);
        let lacks = if side.name == "new" {
            links != wanted
        } else {
            links.code != 0
        };
        if lacks {
            eprintln!("{}: {links:?} after the first sync", side.name);
        }
        handled[usize::from(side.name == "new")] = copy.handled();
        (seconds, errors + usize::from(lacks))
    });
    let added = series[1].median() - series[0].median();
    for ((side, one), handled) in ["baseline", "new"].into_iter().zip(&series).zip(&handled) {
        one.print("first sync of an older store", side, handled);
        if one.errors > 0 {
            broken.push(format!("first sync: {} errors on {side}", one.errors));
        }
        if one.spread() > FIRST_BUILD_LIMIT - added {
            broken.push(format!(
                "first sync: spread of {side} {:.3} s is wider than the distance to the limit",
                one.spread()
            ));
        }
    }
    println!(
        "first sync of an older store: added {added:+.3} s, limit {FIRST_BUILD_LIMIT} s; load: {}",
        load()
    );
    if added > FIRST_BUILD_LIMIT {
        broken.push(format!("first sync: added {added:.3} s"));
    }

    new.succeed(&["index", "--workspace", new.workspace_arg()]);
    write_entries(
        &new.knowledge,
        PAIR_ENTRIES,
        &vocabulary,
        symbol,
        symbol_path,
    );
    new.succeed(&["memory", "embed"]);
    new.succeed(&["sync", "--workspace", new.workspace_arg()]);
    let with_vectors = column(
        &new.db,
        "SELECT DISTINCT doc_id FROM memory_embeddings ORDER BY doc_id",
    )
    .len();
    assert_eq!(with_vectors, PAIR_ENTRIES / 2, "entries with vectors");
    let head = format!("{PAIRS} pair(s) of entries");
    let by_words = format!("{} entries have no vectors", PAIR_ENTRIES - with_vectors);
    let mut list = Series {
        seconds: Vec::new(),
        errors: 0,
    };
    for round in 0..=MEASURED_RUNS {
        let (seconds, errors) = new.timed(&["knowledge", "suggest"], |answer| {
            answer.starts_with(&head)
                && answer.contains(&by_words)
                && answer.contains("by meaning")
                && answer.contains("by words")
        });
        list.errors += errors;
        if round > 0 {
            list.seconds.push(seconds);
        }
    }
    list.print(
        "pair list",
        "new",
        &format!("{PAIRS} pairs, {}", new.handled()),
    );
    println!("pair list: limit {PAIR_LIST_LIMIT} s; load: {}", load());
    if list.errors > 0 {
        broken.push(format!("pair list: {} errors", list.errors));
    }
    if list.median() > PAIR_LIST_LIMIT {
        broken.push(format!("pair list: {:.3} s", list.median()));
    }
    if list.spread() > PAIR_LIST_LIMIT - list.median() {
        broken.push(format!(
            "pair list: spread {:.3} s is wider than the distance to the limit",
            list.spread()
        ));
    }

    assert!(broken.is_empty(), "{broken:#?}");
}
