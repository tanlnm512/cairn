//! Indexes of older releases keep answering: without routes and inferred links they say what they
//! lack, and with code vectors word search answers like a fresh index.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use common::{Fixture, Run, cairn_command, run_cairn};
use serde_json::{Value, json};

const NOTE: &str = "This index has no routes or inferred links. Run `cairn index` to add them.\n";

const PAY_CALLERS: &str = "\
src/payments.controller.ts:10  method createPayment  (repo)  [calls exact]
src/payments.service.ts:6  class PaymentsService  (repo)  [contains exact]
";
const PAY_IMPACT: &str = "\
Total impacted: 1

Depth 0 (1):
  createPayment                  src/payments.controller.ts  (repo)
";
const PYTHON_CALLERS: &str = "\
scripts/settle.py:2  function settle  (repo)  [calls exact]
scripts/settle.py:5  module settle  (repo)  [contains exact]
";

/// Commands that do not depend on routes or inferred links, with their usual exit code.
const OTHER_COMMANDS: [(&[&str], i32); 16] = [
    (&["stats"], 0),
    (&["def", "pay"], 0),
    (&["callees", "createPayment"], 0),
    (&["path", "--from", "createPayment", "--to", "pay"], 0),
    (&["map"], 0),
    (&["tree", "repo"], 0),
    (&["deps", "repo"], 1),
    (&["search", "payment", "--scope", "code"], 0),
    (&["grep", "charge"], 0),
    (&["viz", "--symbol", "pay"], 0),
    (&["compass", "generate", "src", "--dry-run"], 0),
    (&["rationale"], 0),
    (&["status"], 0),
    (&["metrics"], 0),
    (&["report"], 0),
    (&["doctor"], 0),
];

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/nestjs-baseline/older-index")
}

/// The recorded project with a copy of its older index.
fn older_project() -> Fixture {
    let project = Fixture::new("older-index");
    std::fs::remove_file(project.repo.join("mod.py")).expect("remove the default source");
    for folder in ["scripts", "src"] {
        let target = project.repo.join(folder);
        std::fs::create_dir(&target).expect("folder");
        for entry in std::fs::read_dir(recorded().join("project").join(folder)).expect("sources") {
            let entry = entry.expect("entry");
            std::fs::copy(entry.path(), target.join(entry.file_name())).expect("copy source");
        }
    }
    std::fs::copy(recorded().join("store.kg"), &project.db).expect("copy index");
    project
}

fn cairn(project: &Fixture, env: &[(&str, &str)], args: &[&str]) -> Run {
    let args = [args, &["--db", &project.db]].concat();
    run_cairn(&project.home, Some(&project.repo), env, &args, None)
}

/// Runs a command that has to succeed with exactly `stderr` on the error stream.
fn answer(project: &Fixture, env: &[(&str, &str)], args: &[&str], stderr: &str) -> String {
    let run = cairn(project, env, args);
    assert!(run.ok(), "{args:?}: {}", run.report());
    assert_eq!(run.stderr, stderr, "{args:?}");
    run.stdout
}

/// Asks about the TypeScript code, which gives `note`, and about the Python code, which never does.
fn ask(project: &Fixture, env: &[(&str, &str)], pay_callers: &str, note: &str) {
    let answer = |args: &[&str], note: &str| answer(project, env, args, note);
    assert_eq!(answer(&["callers", "pay"], note), pay_callers);
    assert!(answer(&["impact", "pay"], note).contains("createPayment"));
    assert!(
        answer(&["story", "Create a payment"], note).contains("  pay  src/payments.service.ts:")
    );
    assert_eq!(answer(&["callers", "net_amount"], ""), PYTHON_CALLERS);
}

#[test]
fn older_index_answers_with_one_note_until_reindexed() {
    let project = older_project();
    for env in [&[("CAIRN_READ_ONLY", "1")][..], &[]] {
        ask(&project, env, PAY_CALLERS, NOTE);
        assert_eq!(answer(&project, env, &["impact", "pay"], NOTE), PAY_IMPACT);
        for (args, code) in OTHER_COMMANDS {
            let run = cairn(&project, env, args);
            assert_eq!(run.code, Some(code), "{env:?} {args:?}: {}", run.report());
            assert_eq!(run.stderr, "", "{env:?} {args:?}");
        }
    }

    let controller = project.repo.join("src/payments.controller.ts");
    let source = std::fs::read_to_string(&controller).expect("source");
    let body = source
        .trim_end()
        .strip_suffix('}')
        .expect("end of the class");
    let edited = format!(
        "{body}\n  async retry(): Promise<string> {{\n    return this.payments.pay(1);\n  }}\n}}\n"
    );
    std::fs::write(&controller, edited).expect("edit");
    let synced = answer(&project, &[], &["sync"], NOTE);
    assert!(synced.contains("Synced: 1 reindexed"), "{synced}");
    assert!(answer(&project, &[], &["sync"], NOTE).contains("No changes detected"));
    let (first, rest) = PAY_CALLERS.split_once('\n').expect("two rows");
    let with_retry = format!(
        "{first}\nsrc/payments.controller.ts:14  method retry  (repo)  [calls exact]\n{rest}"
    );
    ask(&project, &[], &with_retry, NOTE);

    answer(&project, &[], &["index"], "");
    ask(&project, &[], &with_retry, "");
    answer(&project, &[], &["sync"], "");
    let through_interface = ["callers", "card.gateway.CardGateway.charge"];
    assert!(answer(&project, &[], &through_interface, "").contains("Inferred (1), "));
    let by_route = ["story", "Pay", "--entry", "POST /payments"];
    assert!(
        answer(&project, &[], &by_route, "").contains("Entry: POST /payments -> createPayment")
    );
}

/// The recorded project and knowledge, with an index that holds code vectors.
fn vector_project() -> (Fixture, String) {
    let project = Fixture::new("older-vectors");
    std::fs::remove_file(project.repo.join("mod.py")).expect("remove the default source");
    let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search");
    let knowledge = project.ws.join(".knowledge");
    copy_tree(&recorded.join("project"), &project.repo);
    copy_tree(&recorded.join("bundle"), &knowledge);
    std::fs::copy(recorded.join("baseline.kg"), &project.db).expect("copy index");
    let knowledge = knowledge.to_str().expect("utf8 knowledge").to_string();
    (project, knowledge)
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("recorded folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn rows(db: &str, table: &str) -> i64 {
    let conn = rusqlite::Connection::open(db).expect("open index");
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("count")
}

/// What an agent's `explore` of each query returns from a daemon of its own over the index.
fn explore(
    project: &Fixture,
    env: &[(&str, &str)],
    flags: &[&str],
    queries: &[&str],
) -> Vec<String> {
    let free = TcpListener::bind("127.0.0.1:0").expect("free port");
    let addr: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let port = addr.port().to_string();
    let args = ["serve", "run", "--db", &project.db, "--port", &port];
    // `explore` reads sources relative to its workspace, the repository here.
    let mut command = cairn_command(
        &project.home,
        Some(&project.repo),
        env,
        &[&args[..], flags].concat(),
    );
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut daemon = Daemon(command.spawn().expect("start the daemon"));
    for _ in 0..600 {
        if mcp::http_request(addr, "GET", "/healthz", &[], None).is_ok() {
            break;
        }
        let exited = daemon.0.try_wait().expect("daemon state");
        assert!(exited.is_none(), "the daemon exited: {exited:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut client = mcp::McpClient::connect(addr).expect("client");
    client.initialize();
    queries
        .iter()
        .map(|query| {
            let reply = client.call_tool("explore", json!({ "query": query }));
            assert_ne!(reply["result"]["isError"], true, "{reply}");
            let text = reply["result"]["content"][0]["text"].as_str();
            text.unwrap_or_else(|| panic!("{reply}")).to_string()
        })
        .collect()
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Code searches by one and by several words, packs and explorations, none of which asks for a
/// rebuild.
#[derive(Debug, Clone, PartialEq)]
struct WordAnswers {
    searches: Vec<(String, Vec<String>)>,
    packs: [Value; 3],
    explorations: Vec<String>,
}

impl WordAnswers {
    fn of(project: &Fixture, knowledge: &str, read_only: bool) -> WordAnswers {
        let mut env = vec![("CAIRN_KNOWLEDGE", knowledge)];
        let mut daemon_flags: &[&str] = &[];
        if read_only {
            env.push(("CAIRN_READ_ONLY", "1"));
            daemon_flags = &["--read-only"];
        }
        let json_of = |args: &[&str]| -> Value {
            let out = answer(project, &env, args, "");
            serde_json::from_str(&out).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
        };
        let mut searches = Vec::new();
        for query in [
            "article",
            "delete_article",
            "delete article",
            "parse http request",
        ] {
            for mode in ["keyword", "hybrid"] {
                let doc = json_of(&[
                    "search", query, "--scope", "code", "--mode", mode, "--limit", "100", "--json",
                ]);
                let hits: Vec<String> = doc["hits"]
                    .as_array()
                    .expect("hits")
                    .iter()
                    .map(|hit| format!("{} at {}", hit["title"], hit["location"]))
                    .collect();
                assert!(!hits.is_empty(), "{query} {mode}");
                searches.push((format!("{query} ({mode})"), hits));
            }
        }
        // The last two tasks match no code as a phrase, so only words or vectors can seed them.
        let tasks = ["delete article", "parse http request", "удалить черновик"];
        let packs = tasks.map(|task| {
            let pack = json_of(&[
                "pack",
                "--task",
                task,
                "--budget",
                "4000",
                "--knowledge",
                knowledge,
                "--json",
            ]);
            assert_ne!(pack["symbols"], json!([]), "{pack}");
            pack
        });
        let explorations = explore(project, &env, daemon_flags, &tasks);
        for reply in &explorations {
            assert!(reply.contains(" symbol(s) matched."), "{reply}");
            assert!(!reply.contains("Run `cairn"), "{reply}");
        }
        WordAnswers {
            searches,
            packs,
            explorations,
        }
    }
}

fn without_memory_parts(reply: &str) -> String {
    let mut in_memory_part = false;
    let kept = reply.lines().filter(|line| {
        if !line.starts_with("  ") {
            in_memory_part =
                line.starts_with("=== Knowledge (") || line.starts_with("=== Tribal memory (");
        }
        !in_memory_part
    });
    kept.collect::<Vec<_>>().join("\n")
}

#[test]
fn older_index_gives_the_same_word_search_as_a_fresh_one() {
    let (mut project, knowledge) = vector_project();
    let older = project.db.clone();
    let in_workspace = |name: &str| {
        let path = project.ws.join(name);
        path.to_str().expect("utf8 db path").to_string()
    };
    let (fresh, synced) = (in_workspace("fresh.kg"), in_workspace("synced.kg"));
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    let workspace = project.ws.to_str().expect("utf8 workspace").to_string();

    // A full index of the same files, with the same knowledge-side vectors.
    project.db = fresh.clone();
    for args in [
        &["index", "--workspace", &workspace][..],
        &["knowledge", "embed"],
        &["memory", "embed"],
    ] {
        let run = cairn(&project, &env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
    }
    assert!(rows(&older, "embeddings") > 0);
    assert_eq!(rows(&fresh, "embeddings"), 0);
    assert_eq!(
        rows(&fresh, "memory_embeddings"),
        rows(&older, "memory_embeddings")
    );
    let full = WordAnswers::of(&project, &knowledge, false);

    project.db = older.clone();
    let recorded = std::fs::read(&older).expect("older index");
    // A read-only run builds no links, so only its memory parts may differ.
    let unlinked = |mut answers: WordAnswers| {
        for reply in &mut answers.explorations {
            *reply = without_memory_parts(reply);
        }
        answers
    };
    assert_eq!(
        unlinked(WordAnswers::of(&project, &knowledge, true)),
        unlinked(full.clone())
    );
    assert!(
        std::fs::read(&older).expect("older index") == recorded,
        "a read-only command changed the index"
    );
    assert_eq!(WordAnswers::of(&project, &knowledge, false), full);

    let edited = project.repo.join("shop/cleanup.py");
    let source = std::fs::read_to_string(&edited).expect("source");
    let added = "\n\ndef delete_article_twice(service, article_id):\n    service.delete_article(article_id)\n";
    std::fs::write(&edited, source + added).expect("edit");
    project.db = fresh;
    answer(&project, &env, &["checkpoint"], "");
    std::fs::copy(&project.db, &synced).expect("copy the fresh index");
    let after = [older, synced].map(|db| {
        project.db = db;
        answer(&project, &env, &["sync"], "");
        WordAnswers::of(&project, &knowledge, false)
    });
    assert_eq!(after[0], after[1]);
    let mut hits = after[0].searches.iter().flat_map(|(_, hits)| hits);
    assert!(
        hits.any(|hit| hit.contains("delete_article_twice")),
        "{:?}",
        after[0].searches
    );
}
