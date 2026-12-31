//! Semantic search over documents, knowledge and memories, and the search surfaces that stay.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{FakeServer, Fixture, Run, borrowed, cairn_command, no_backend_env, run_cairn, unit};
use regex::Regex;
use rusqlite::types::ValueRef;
use serde_json::{Value, json};

type Env<'a> = [(&'a str, &'a str)];

const HASH_NOTE: &str = "the hash embedder's vectors reflect token overlap only; \
                         configure an embedding backend for meaning search (see cairn doctor).";

const PAGE_NOTE: &str = "generated pages have no vectors and were not searched in semantic mode.";

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search")
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).expect("recorded answer");
    serde_json::from_str(&text).expect("recorded answer is JSON")
}

fn recorded_cases(file: &str) -> Vec<Value> {
    let cases = read_json(&recorded().join("answers").join(file));
    cases.as_array().expect("recorded cases").clone()
}

/// A recorded case without the note about a layer that is no longer searched.
fn without_page_note(mut case: Value) -> Value {
    if let Some(notes) = case
        .pointer_mut("/json/notes")
        .and_then(Value::as_array_mut)
    {
        notes.retain(|note| note != PAGE_NOTE);
    }
    case
}

/// A recorded text search in the CLI's own form: a line per hit, the note on stderr.
fn as_hit_lines(mut case: Value) -> Value {
    let Some((heading, blocks)) = case["stdout"]
        .as_str()
        .and_then(|out| out.strip_prefix("=== search: "))
        .and_then(|out| out.split_once(" ===\n"))
    else {
        return case;
    };
    let (query, counted) = heading.split_once(" (scope ").expect("heading");
    let count = counted.rsplit(", ").next().expect("count");
    let count = count.trim_end_matches(" hit(s))");
    let noun = if count == "1" { "hit" } else { "hits" };
    let mut stdout = format!("{count} {noun} for {query}\n");
    let mut stderr = String::new();
    let mut open: Option<(&str, &str)> = None;
    for line in blocks.lines() {
        if let Some(id) = line.strip_prefix("   id ") {
            let id = id.split(" · ").next().expect("id");
            let (layer, shown) = open.take().expect("hit line");
            let (title, place) = shown.split_once("  ").expect("title and place");
            let place = match id.split_once(':').expect("prefixed id") {
                ("mem", id) => format!("{id}  {place}"),
                _ => place.strip_prefix("page ").unwrap_or(place).to_string(),
            };
            stdout.push_str(&format!("{layer}  {title}  {place}\n"));
        } else if let Some(note) = line.strip_prefix("Note: ") {
            assert_eq!(note, HASH_NOTE);
            stderr.push_str(&format!("hint: {note}\n"));
        } else if let Some((_, hit)) = line.split_once(". [") {
            open = hit.split_once("] ");
        }
    }
    case["stdout"] = json!(stdout);
    case["stderr"] = json!(stderr);
    case
}

/// The recorded knowledge embed output with its panel as the status rows.
fn without_panel(mut case: Value) -> Value {
    let recorded = text(&case, "stdout").trim_start_matches("⠿ ");
    let (progress, _) = recorded.split_once("╭─ ").expect("panel");
    let report = "✓ Embedded 10 docs in <SECONDS>\n  embedded   10\n  skipped    0\n";
    case["stdout"] = json!(format!("{progress}{report}"));
    case
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("folder to copy") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn utf8(path: &Path) -> String {
    path.to_str().expect("utf8 path").to_string()
}

struct Project {
    fx: Fixture,
    db: String,
    knowledge: PathBuf,
}

impl Project {
    fn new(tag: &str) -> Project {
        let fx = Fixture::new(tag);
        std::fs::remove_file(fx.repo.join("mod.py")).expect("remove the default source");
        copy_tree(&recorded().join("project"), &fx.repo);
        copy_tree(&recorded().join("docs"), &fx.ws.join("docs"));
        std::fs::create_dir_all(fx.ws.join("home")).expect("home");
        Project {
            db: utf8(&fx.ws.join("index.kg")),
            knowledge: fx.ws.join(".knowledge"),
            fx,
        }
    }

    fn baseline(tag: &str) -> Project {
        let project = Project::new(tag);
        std::fs::copy(recorded().join("baseline.kg"), &project.db).expect("copy index");
        copy_tree(&recorded().join("bundle"), &project.knowledge);
        project
    }

    fn with_texts(tag: &str) -> Project {
        let project = Project::new(tag);
        for folder in ["knowledge", "memory"] {
            let from = recorded().join("bundle").join(folder);
            copy_tree(&from, &project.knowledge.join(folder));
        }
        project.index(&[]);
        project
    }

    fn embedded(tag: &str, env: &Env) -> Project {
        let project = Project::with_texts(tag);
        project.import(env);
        for command in ["knowledge", "memory"] {
            project.ok(env, &[command, "embed", "--db", &project.db]);
        }
        project
    }

    fn import(&self, env: &Env) {
        let docs = utf8(&self.fx.ws.join("docs"));
        self.ok(env, &["knowledge", "import", &docs, "--db", &self.db]);
    }

    fn index(&self, env: &Env) {
        let workspace = utf8(&self.fx.ws);
        self.ok(env, &["index", "--workspace", &workspace, "--db", &self.db]);
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let home = utf8(&self.fx.ws.join("home"));
        vec![
            ("HOME", home.clone()),
            ("CAIRN_HOME", home),
            ("CAIRN_KNOWLEDGE", utf8(&self.knowledge)),
            ("COLUMNS", "300".into()),
            ("LC_ALL", "en_US.UTF-8".into()),
            ("TZ", "UTC".into()),
        ]
    }

    fn command(&self, env: &Env, args: &[&str]) -> Command {
        let base = self.environment();
        let env = [&borrowed(&base)[..], env].concat();
        cairn_command(&self.fx.home, Some(&self.fx.ws), &env, args)
    }

    fn run(&self, env: &Env, args: &[&str]) -> Run {
        let base = self.environment();
        let env = [&borrowed(&base)[..], env].concat();
        run_cairn(&self.fx.home, Some(&self.fx.ws), &env, args, None)
    }

    fn ok(&self, env: &Env, args: &[&str]) -> Run {
        let run = self.run(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn search(&self, env: &Env, options: &[&str], query: &str) -> Run {
        let args = [&["search", "--db", &self.db], options, &["--", query]].concat();
        self.run(env, &args)
    }

    /// The JSON document of a search, which is printed also when nothing was found.
    fn answer(&self, env: &Env, options: &[&str], query: &str) -> Value {
        let run = self.search(env, &[options, &["--json"]].concat(), query);
        serde_json::from_str(&run.stdout)
            .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", run.report()))
    }

    /// Volatile parts replaced as the recording script replaces them.
    fn mask(&self, text: &str) -> String {
        let native = utf8(&self.fx.ws);
        let mut text = text.to_string();
        // Windows prints the folder natively, with a verbatim prefix, with `/`, or escaped in JSON.
        for spelled in [format!(r"\\?\{native}"), native.clone()] {
            text = text.replace(&spelled.replace('\\', r"\\"), "<DIR>");
            text = text.replace(&spelled, "<DIR>");
        }
        text = text.replace(&native.replace('\\', "/"), "<DIR>");
        let below = Regex::new(r#"<DIR>[^\s"']*"#).expect("pattern");
        text = below
            .replace_all(&text, |path: &regex::Captures| {
                path[0].replace(r"\\", "/").replace('\\', "/")
            })
            .into_owned();
        for (pattern, with) in [
            (r"<DIR>/home/[0-9a-f]{16}", "<DIR>/home/<STORE>"),
            (r"(archive-before-delete)-[0-9a-f]{6}", "${1}-<ID>"),
            (r"\d{4}-\d{2}-\d{2}T[0-9:.]+(Z|\+00:00)?", "<TIME>"),
            (
                r"(?m)(^| )\d+(\.\d+)?s([^0-9A-Za-z]|$)",
                "${1}<SECONDS>${3}",
            ),
        ] {
            let pattern = Regex::new(pattern).expect("pattern");
            text = pattern.replace_all(&text, with).into_owned();
        }
        text
    }

    fn case(&self, env: &Env, args: &[String]) -> Value {
        let given: Vec<&str> = args.iter().map(String::as_str).collect();
        let run = self.run(env, &given);
        let stdout = self.mask(&run.stdout);
        let (key, output) = match serde_json::from_str::<Value>(&stdout) {
            Ok(document) => ("json", document),
            Err(_) => ("stdout", Value::String(stdout)),
        };
        let args: Vec<String> = args.iter().map(|arg| self.mask(arg)).collect();
        let mut case = json!({"args": args, "exit": run.code, "stderr": self.mask(&run.stderr)});
        case[key] = output;
        case
    }

    fn case_args(&self, case: &Value) -> Vec<String> {
        let args = case["args"].as_array().expect("args");
        args.iter()
            .map(|arg| {
                arg.as_str()
                    .expect("arg")
                    .replace("<DIR>", &utf8(&self.fx.ws))
            })
            .collect()
    }

    fn rows(&self, columns: &str, table: &str) -> Vec<Value> {
        let conn = rusqlite::Connection::open(&self.db).expect("open index");
        let sql = format!("SELECT {columns} FROM {table} ORDER BY 1, 2, 3");
        let mut stmt = conn.prepare(&sql).expect("prepare");
        let names: Vec<String> = stmt.column_names().map(str::to_string).collect();
        let rows = stmt.query_map([], |row| {
            let mut object = serde_json::Map::new();
            for (at, name) in names.iter().enumerate() {
                let value = match row.get_ref(at)? {
                    ValueRef::Integer(number) => json!(number),
                    _ => json!(row.get::<_, String>(at)?),
                };
                object.insert(name.clone(), value);
            }
            Ok(Value::Object(object))
        });
        rows.expect("query").map(|row| row.expect("row")).collect()
    }

    fn vectors(&self) -> Value {
        let chunks = "doc_id, chunk_index, model, dim, chunk, hex(vec) AS vec";
        let passages = "doc_id, passage_index, model, dim, split_ver, hex(vec) AS vec";
        let vectors = json!({
            "document_embeddings": self.rows(passages, "document_embeddings"),
            "knowledge_embeddings": self.rows(chunks, "knowledge_embeddings"),
            "memory_embeddings": self.rows(chunks, "memory_embeddings"),
        });
        serde_json::from_str(&self.mask(&vectors.to_string())).expect("masked vectors")
    }
}

fn hits(doc: &Value) -> &[Value] {
    doc["hits"].as_array().expect("hits list")
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("no {key} in {value}"))
}

/// Documents and knowledge report their `source`, the other hits their layer alone.
fn kind_of(hit: &Value) -> &str {
    hit["source"].as_str().unwrap_or_else(|| text(hit, "layer"))
}

struct Daemon {
    child: Child,
    client: mcp::McpClient,
}

impl Daemon {
    fn start(project: &Project, env: &Env, flags: &[&str]) -> Daemon {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let addr: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = addr.port().to_string();
        let args = ["serve", "run", "--db", &project.db, "--port", &port];
        let mut command = project.command(env, &[&args[..], flags].concat());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let child = command.spawn().expect("start the daemon");
        let mut daemon = Daemon {
            child,
            client: mcp::McpClient::connect(addr).expect("client"),
        };
        // Not `/healthz`, which contacts the embedding server itself.
        for _ in 0..600 {
            if mcp::http_request(addr, "GET", "/", &[], None).is_ok() {
                break;
            }
            let exited = daemon.child.try_wait().expect("daemon state");
            assert!(exited.is_none(), "the daemon exited: {exited:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        daemon.client.initialize();
        daemon
    }

    fn call(&mut self, tool: &str, args: Value) -> (bool, String) {
        let reply = self.client.call_tool(tool, args);
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("no text in {reply}"));
        (result["isError"] == true, text.to_string())
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?}");
}

/// The stand-in server's env, with one model name whatever port it listens on.
fn server_env(server: &FakeServer) -> Vec<(&'static str, String)> {
    let mut env = server.env();
    env.push(("CAIRN_EMBED_MODEL_STAMP", "stand-in".to_string()));
    env
}

#[test]
fn docs_and_memory_answers_match_recorded_baseline() {
    let project = Project::baseline("semantic-answers");
    let cases: Vec<Value> = recorded_cases("knowledge.json")
        .into_iter()
        .map(without_page_note)
        .map(as_hit_lines)
        .collect();
    assert_eq!(cases.len(), 60, "recorded searches");

    for case in &cases {
        let now = project.case(&[], &project.case_args(case));
        assert_eq!(&now, case, "{}", case["args"]);
    }

    let case = &cases[0];
    let args = project.case_args(case);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut unset = project.command(&[], &args);
    let out = unset
        .env_remove("CAIRN_EMBED_BACKEND")
        .output()
        .expect("run cairn");
    let answer: Value = serde_json::from_slice(&out.stdout).expect("JSON answer");
    // Unset, the configured name is `local`, which hashes in this build.
    let mut expected = case["json"].clone();
    expected["backend"] = json!("local");
    assert_eq!(answer, expected);
}

fn word_vector(text: &str) -> Vec<f64> {
    let mut vector = vec![0.0; 32];
    vector[0] = 0.1;
    for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if !word.is_empty() {
            let slot = word.bytes().map(usize::from).sum::<usize>() % 31;
            vector[slot + 1] += 1.0;
        }
    }
    unit(&vector)
}

#[test]
fn indexing_keeps_knowledge_side_vectors() {
    let server = FakeServer::with_responder(word_vector);
    let up = server_env(&server);
    let project = Project::embedded("semantic-keep", &borrowed(&up));
    // The range form of `sync` takes the changed files from git.
    git(&project.fx.repo, &["init", "-q"]);
    git(&project.fx.repo, &["add", "-A"]);
    git(&project.fx.repo, &["commit", "-qm", "recorded"]);
    let down = [
        &no_backend_env()[..],
        &[("CAIRN_EMBED_MODEL_STAMP", "stand-in")],
    ]
    .concat();
    let stored = project.vectors();
    for (table, count) in [
        ("document_embeddings", 7),
        ("knowledge_embeddings", 10),
        ("memory_embeddings", 11),
    ] {
        assert_eq!(
            stored[table].as_array().map(Vec::len),
            Some(count),
            "{table}"
        );
    }
    let search = || {
        ["docs", "memory"].map(|scope| {
            let options = ["--scope", scope, "--mode", "semantic"];
            let answer = project.answer(&borrowed(&up), &options, "removing drafts nobody edits");
            assert!(!hits(&answer).is_empty(), "{answer}");
            answer
        })
    };
    let before = search();

    let workspace = utf8(&project.fx.ws);
    let source = project.fx.repo.join("shop/store.py");
    let commands: [(&str, &[&str]); 3] = [
        ("range", &["sync", "--no-decay", "--diff-ref", "HEAD"]),
        ("sync", &["sync", "--no-decay"]),
        ("index", &["index"]),
    ];
    for (command, args) in commands {
        let symbol = format!("added_before_{command}");
        let mut code = std::fs::read_to_string(&source).expect("source");
        code.push_str(&format!("\n\ndef {symbol}():\n    return 1\n"));
        std::fs::write(&source, code).expect("edit");

        let store: &[&str] = &["--workspace", &workspace, "--db", &project.db];
        project.ok(&down, &[args, store].concat());

        let found = project.answer(&down, &["--scope", "code"], &symbol);
        assert_eq!(
            text(&hits(&found)[0], "name"),
            symbol,
            "{command} indexed the edit"
        );
        assert_eq!(project.vectors(), stored, "after {command}");
    }
    assert_eq!(search(), before);
}

#[test]
fn separate_embedding_commands_match_recorded_baseline() {
    let project = Project::with_texts("semantic-separate");
    let cases = recorded_cases("embed.json");
    let vectors = read_json(&recorded().join("answers/vectors.json"));
    let [_, knowledge, memory, record, evolve, search] = &cases[..] else {
        panic!("six recorded commands, got {}", cases.len());
    };
    let replay = |case: &Value, args: Vec<String>| {
        assert_eq!(&project.case(&[], &args), case, "{}", case["args"]);
    };

    // The recorded import ran under a name that is now refused.
    project.import(&[]);
    let knowledge = without_panel(knowledge.clone());
    let mut memory = memory.clone();
    memory["stdout"] = json!(text(&memory, "stdout").replace("concept(s)", "concepts"));
    for case in [&knowledge, &memory] {
        replay(case, project.case_args(case));
    }
    assert_eq!(project.vectors(), vectors["after_import_and_embed"]);

    project.ok(&[], &["checkpoint", "--db", &project.db]);
    replay(record, project.case_args(record));
    let drafts = std::fs::read_dir(project.knowledge.join("memory/drafts")).expect("drafts");
    let draft = drafts
        .filter_map(|entry| entry.expect("entry").file_name().into_string().ok())
        .find_map(|name| {
            let id = name.strip_prefix("archive-before-delete-")?;
            id.strip_suffix(".md").map(str::to_string)
        })
        .expect("the recorded draft");
    let args = project.case_args(evolve);
    let args: Vec<String> = args.iter().map(|a| a.replace("<ID>", &draft)).collect();
    let mut evolved = project.case(&[], &args);
    // The line wraps before a path as long as the temporary folder is.
    let line = text(&evolved, "stdout").trim_end().replace('\n', " ");
    evolved["stdout"] = json!(format!("{line}\n"));
    assert_eq!(&evolved, evolve);
    replay(&as_hit_lines(search.clone()), project.case_args(search));
    assert_eq!(project.vectors(), vectors["after_saving_a_memory"]);
}

#[test]
fn semantic_mode_over_code_only_is_refused() {
    let project = Project::new("semantic-refused");
    project.index(&[]);
    let refusal = "--mode semantic does not work with --scope code: code has no semantic search; \
                   use --mode hybrid or --mode keyword";
    let agent_refusal = "mode=semantic does not work with scope=code: code has no semantic search; \
                         use mode=hybrid or mode=keyword";

    for read_only in [false, true] {
        let env: &Env = if read_only {
            &[("CAIRN_READ_ONLY", "1")]
        } else {
            &[]
        };
        let flags: &[&str] = if read_only { &["--read-only"] } else { &[] };
        let mut daemon = Daemon::start(&project, env, flags);
        let combinations: [(&[&str], Value); 3] = [
            (&[], json!({})),
            (&["--kind", "function"], json!({"kind": "function"})),
            (&["--include-callers"], json!({"include_callers": true})),
        ];
        for (options, mut arguments) in combinations {
            let options = [&["--scope", "code", "--mode", "semantic"], options].concat();
            for json_flag in [&[][..], &["--json"]] {
                let options = [&options[..], json_flag].concat();
                let run = project.search(env, &options, "delete article");
                assert_eq!(run.code, Some(2), "{options:?}: {}", run.report());
                assert_eq!(run.stderr, format!("error: {refusal}\n"), "{options:?}");
                assert_eq!(run.stdout, "", "{options:?}");
            }

            arguments["query"] = json!("delete article");
            arguments["scope"] = json!("code");
            arguments["mode"] = json!("semantic");
            let (error, answer) = daemon.call("search", arguments.clone());
            assert!(error, "{arguments}: {answer}");
            assert!(answer.ends_with(agent_refusal), "{arguments}: {answer}");
            assert!(!answer.contains("=== search"), "{arguments}: {answer}");
        }
    }
}

#[test]
fn semantic_mode_over_every_layer_skips_code_with_a_note() {
    // Every text is equally close, except to the one query that is close to none.
    let server = FakeServer::with_responder(|text| {
        if text.contains("xylophone") {
            vec![0.0, 1.0]
        } else {
            vec![1.0, 0.0]
        }
    });
    let up = server_env(&server);
    let env = borrowed(&up);
    let project = Project::embedded("semantic-every-layer", &env);
    let query = "delete_article";
    let conn = rusqlite::Connection::open(&project.db).expect("index");
    let bundle = cairn_query::tools_km::Bundle::new(utf8(&project.knowledge));
    let path = "`delete_article` then `delete_article_cache`";
    cairn_query::tools_flow::record_answer_text(&conn, &bundle, "search", query, path)
        .expect("path recorded");
    drop(conn);
    let accepted = project.answer(&env, &[], query);
    assert!(
        !accepted["cached"].is_null(),
        "the path answers: {accepted}"
    );

    let note = "code has no semantic search and was not searched; use --mode hybrid to include it.";
    let answer = project.answer(&env, &["--mode", "semantic"], query);
    assert_eq!(answer["notes"][0], note, "{answer}");
    assert_eq!(answer["cached"], Value::Null);
    let kinds: BTreeSet<&str> = hits(&answer).iter().map(kind_of).collect();
    assert_eq!(kinds, BTreeSet::from(["knowledge", "memory", "passage"]));

    let run = project.search(&env, &["--mode", "semantic"], query);
    assert_eq!(run.code, Some(0), "{}", run.report());
    assert!(!run.stdout.contains("\ncode "), "{}", run.stdout);
    assert!(!run.stdout.contains("Cached:"), "{}", run.stdout);
    let warning = "warning: code was not searched (no semantic search); \
                   use --mode hybrid to include it.";
    assert_eq!(run.stderr.lines().next(), Some(warning), "{}", run.report());

    let mut daemon = Daemon::start(&project, &env, &[]);
    let (error, reply) = daemon.call("search", json!({"query": query, "mode": "semantic"}));
    assert!(!error, "{reply}");
    assert!(!reply.contains("[code]"), "{reply}");
    let agent_note = note.replace("--mode hybrid", "mode=hybrid");
    let first_note = reply.lines().find(|line| line.starts_with("Note: "));
    assert_eq!(first_note, Some(format!("Note: {agent_note}").as_str()));

    for scope in ["docs", "memory"] {
        let options = ["--scope", scope, "--mode", "semantic"];
        let answer = project.answer(&env, &options, query);
        assert!(!hits(&answer).is_empty(), "{answer}");
        assert!(
            !answer["notes"].to_string().contains("code has no"),
            "{answer}"
        );
    }

    // Memories pass at any similarity, so this project holds none.
    let nothing = Project::new("semantic-nothing-close");
    nothing.index(&[]);
    nothing.import(&env);
    let run = nothing.search(&env, &["--mode", "semantic"], "xylophone");
    assert_eq!(run.code, Some(1), "{}", run.report());
    let empty = format!("No results for 'xylophone'.\n{warning}\n");
    assert_eq!(run.stderr, empty, "{}", run.report());
    assert_eq!(run.stdout, "");
    let answer = nothing.answer(&env, &["--mode", "semantic"], "xylophone");
    assert_eq!(answer["notes"][0], note, "{answer}");
    assert!(hits(&answer).is_empty(), "{answer}");

    let without = Project::with_texts("semantic-no-vectors");
    let run = without.search(&[], &["--mode", "semantic"], query);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert_eq!(
        run.stderr,
        "error: semantic mode needs query vectors: backend hash: no vectors for model \
         hash-256-v1; use --mode hybrid or keyword, or run cairn doctor\n"
    );
    assert_eq!(run.stdout, "");
}

#[test]
fn code_search_names_no_backend_and_no_vector_note() {
    let project = Project::embedded("semantic-code-silent", &[]);
    let down = no_backend_env();

    for query in ["delete article", "delete_article"] {
        let answer = project.answer(&[], &["--scope", "code"], query);
        assert!(!hits(&answer).is_empty(), "{answer}");
        assert_eq!(answer["backend"], Value::Null, "{answer}");
        assert_eq!(answer["notes"], json!([]), "{answer}");
        assert_eq!(project.answer(&down, &["--scope", "code"], query), answer);

        let run = project.search(&[], &["--scope", "code"], query);
        assert_eq!(run.code, Some(0), "{}", run.report());
        assert_eq!(run.stderr, "", "{}", run.report());
        let other = project.search(&down, &["--scope", "code"], query);
        assert_eq!((other.stdout, other.stderr), (run.stdout, run.stderr));
    }
}

fn recorder() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("address"));
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            counted.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (base, requests)
}

#[test]
fn code_only_workspace_contacts_no_server() {
    let (base, requests) = recorder();
    let env = [
        ("CAIRN_EMBED_BACKEND", "server"),
        ("CAIRN_EMBED_BASE_URL", base.as_str()),
    ];
    let project = Project::new("semantic-code-only");
    std::fs::create_dir_all(&project.knowledge).expect("empty bundle");
    project.index(&env);

    let answer = project.answer(&env, &[], "delete article");
    assert!(
        hits(&answer)
            .iter()
            .any(|hit| hit["name"] == "delete_article"),
        "{answer}"
    );
    assert_eq!(answer["notes"], json!([]), "{answer}");
    let run = project.search(&env, &[], "delete article");
    assert!(run.ok() && run.stderr.is_empty(), "{}", run.report());

    let mut daemon = Daemon::start(&project, &env, &[]);
    let (error, explored) = daemon.call("explore", json!({"query": "delete article"}));
    assert!(!error && explored.contains("delete_article"), "{explored}");

    assert_eq!(requests.load(Ordering::SeqCst), 0);
}

/// The query is close in meaning to texts about removal, and shares no word with some of them.
fn removal_vector(text: &str) -> Vec<f64> {
    if text.contains("expunging") {
        return vec![1.0, 0.0];
    }
    let lower = text.to_lowercase();
    let about_removal = lower.matches("remov").count() + lower.matches("delet").count();
    unit(&[about_removal as f64, 1.0])
}

/// The documents, knowledge and memories of the Baseline answer, in its order.
const BASELINE_ORDER: &[&str] = &[
    "doc:wiki/documents/operations#0",
    "know:knowledge/draft-retention",
    "mem:memory/tribal/nightly-copy-first",
    "doc:wiki/documents/publishing#2",
    "know:knowledge/article-deletion",
    "mem:memory/tribal/purge-the-cached-page-on-delete",
    "know:knowledge/no-soft-delete",
    "mem:memory/tribal/name-cleanup-jobs-by-what-they-remove",
    "doc:wiki/documents/operations#1",
    "know:knowledge/comment-moderation",
    "mem:memory/tribal/orphan-comments",
    "mem:memory/tribal/silent-removal",
];

#[test]
fn default_search_ranks_knowledge_by_words_and_meaning() {
    let query = "expunging manuscripts nightly";
    let server = FakeServer::with_responder(removal_vector);
    let up = server_env(&server);
    let env = borrowed(&up);
    let project = Project::embedded("semantic-default", &env);
    let note_of = |project: &Project, env: &Env| {
        let answer = project.answer(env, &[], query);
        let kinds: BTreeSet<&str> = hits(&answer).iter().map(kind_of).collect();
        for kind in ["knowledge", "memory", "passage"] {
            assert!(kinds.contains(kind), "{kind}: {answer}");
        }
        answer["notes"].clone()
    };

    let answer = project.answer(&env, &[], query);
    let by_meaning = "doc:wiki/documents/publishing#2";
    let found = hits(&answer).iter().find(|hit| hit["id"] == by_meaning);
    let found = found.unwrap_or_else(|| panic!("{by_meaning} in {answer}"));
    assert_eq!(found["via"], json!(["vector"]), "{found}");
    let order: Vec<&str> = hits(&answer)
        .iter()
        .filter(|hit| hit["layer"] != "code")
        .map(|hit| text(hit, "id"))
        .collect();
    assert_eq!(order, BASELINE_ORDER);
    assert_eq!(note_of(&project, &env), json!([]));

    let missing = Project::with_texts("semantic-default-missing");
    missing.import(&no_backend_env());
    assert_eq!(
        note_of(&missing, &env),
        json!([
            "vector ranking unavailable (backend server: no vectors for model stand-in); \
             results are keyword only."
        ])
    );

    let down = [
        &no_backend_env()[..],
        &[("CAIRN_EMBED_MODEL_STAMP", "stand-in")],
    ]
    .concat();
    let notes = note_of(&project, &down);
    let note = notes[0].as_str().expect("a note");
    assert!(
        note.starts_with("vector ranking unavailable (backend server: ")
            && note.ends_with("); results are keyword only."),
        "{note}"
    );
    assert_eq!(notes.as_array().map(Vec::len), Some(1), "{notes}");

    let default = Project::embedded("semantic-default-hash", &[]);
    assert_eq!(note_of(&default, &[]), json!([HASH_NOTE]));
}

fn option_shapes(help: &str) -> Vec<String> {
    let option = Regex::new(r"^\s+(?:-\w, )?(--[a-z-]+(?: <[A-Z_]+>)?)").expect("pattern");
    let bracket = Regex::new(r"\[(?:default|possible values): [^\]]*\]").expect("pattern");
    help.lines()
        .filter_map(|line| {
            let name = option.captures(line)?[1].to_string();
            let notes = bracket.find_iter(line).map(|found| found.as_str());
            Some(
                std::iter::once(name.as_str())
                    .chain(notes)
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        })
        .collect()
}

fn parameter_shapes(tool: &Value) -> Vec<String> {
    let properties = tool["inputSchema"]["properties"]
        .as_object()
        .expect("properties");
    let mut shapes: Vec<String> = properties
        .iter()
        .map(|(name, schema)| {
            let mut schema = schema.clone();
            schema
                .as_object_mut()
                .expect("schema")
                .remove("description");
            format!("{name} {schema}")
        })
        .collect();
    shapes.push(format!("required {}", tool["inputSchema"]["required"]));
    shapes
}

fn key_shapes<'a>(
    answers: impl IntoIterator<Item = &'a Value>,
) -> BTreeMap<String, BTreeSet<Vec<String>>> {
    let keys = |value: &Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };
    let mut shapes: BTreeMap<String, BTreeSet<Vec<String>>> = BTreeMap::new();
    for answer in answers {
        shapes
            .entry("answer".into())
            .or_default()
            .insert(keys(answer));
        for hit in hits(answer) {
            let kind = kind_of(hit).to_string();
            shapes.entry(kind).or_default().insert(keys(hit));
        }
    }
    shapes
}

#[test]
fn search_options_and_json_keys_match_recorded_baseline() {
    let project = Project::embedded("semantic-surfaces", &[]);
    let help = project.ok(&[], &["search", "--help"]).stdout;
    let recorded_help = recorded_cases("help.json");
    let mut options = option_shapes(text(&recorded_help[0], "stdout"));
    options.retain(|option| option != "--all-stores");
    assert_eq!(options.len(), 15, "{options:?}");
    assert_eq!(option_shapes(&help), options);

    let knowledge = utf8(&project.knowledge);
    for option in &options {
        let name = option.split(' ').next().expect("name");
        let given: &[&str] = match name {
            "--color" => &["--color", "never"],
            "--mode" => &["--mode", "keyword"],
            "--scope" => &["--scope", "docs"],
            "--limit" => &["--limit", "5"],
            "--threshold" => &["--threshold", "0.5"],
            "--no-cache" => &["--no-cache"],
            "--include-callers" => &["--scope", "code", "--include-callers"],
            "--kind" => &["--scope", "code", "--kind", "method"],
            "--tier" => &["--scope", "memory", "--tier", "tribal"],
            "--as-of" => &["--scope", "memory", "--as-of", "2999-01-01"],
            "--include-superseded" => &["--scope", "memory", "--include-superseded"],
            "--json" => &["--json"],
            "--db" => &[],
            "--knowledge" => &["--knowledge", &knowledge],
            "--help" => &["--help"],
            _ => panic!("no use of {option}"),
        };
        let run = project.search(&[], given, "delete article");
        assert_eq!(run.code, Some(0), "{given:?}: {}", run.report());
    }

    let mut daemon = Daemon::start(&project, &[], &[]);
    let tools = daemon.client.list_tools_raw();
    let search = tools.iter().find(|tool| tool["name"] == "search");
    let recorded_tool = read_json(&recorded().join("answers/mcp.json"));
    let mut parameters = parameter_shapes(&recorded_tool["search_tool"]);
    parameters.retain(|parameter| !parameter.starts_with("all_stores "));
    assert_eq!(parameter_shapes(search.expect("search tool")), parameters);

    for arguments in [
        json!({"mode": "keyword", "limit": 5, "threshold": 0.5, "cache": false}),
        json!({"scope": "code", "include_callers": true, "kind": "method"}),
        json!({"scope": "memory", "tier": "tribal", "as_of": "2999-01-01",
            "include_superseded": true}),
    ] {
        let mut arguments = arguments;
        arguments["query"] = json!("delete article");
        let (error, reply) = daemon.call("search", arguments.clone());
        assert!(
            !error && reply.starts_with("=== search"),
            "{arguments}: {reply}"
        );
    }

    let before: Vec<Value> = ["code.json", "knowledge.json", "all.json"]
        .iter()
        .flat_map(|file| recorded_cases(file))
        .filter(|case| !case["json"].is_null())
        .map(|case| case["json"].clone())
        .collect();
    let now: Vec<Value> = ["code", "docs", "memory", "all"]
        .iter()
        .map(|scope| project.answer(&[], &["--scope", scope], "delete article"))
        .collect();
    let now = key_shapes(&now);
    let kinds: Vec<&str> = now.keys().map(String::as_str).collect();
    assert_eq!(kinds, ["answer", "code", "knowledge", "memory", "passage"]);
    assert_eq!(now, key_shapes(&before));
}
