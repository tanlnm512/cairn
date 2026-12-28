//! What the reports say about embeddings, and which settings reach the knowledge side.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, HashMap};
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{FakeServer, Fixture, Run, borrowed, cairn_command};
use rusqlite::Connection;
use serde_json::{Value, json};

type Env<'a> = [(&'a str, &'a str)];

/// Settings a test names itself; anything else under these names is cleared.
const SETTINGS: [&str; 12] = [
    "CAIRN_FUSION",
    "CAIRN_ANN_BACKEND",
    "CAIRN_CHUNK_VARIANT",
    "CAIRN_RERANK",
    "CAIRN_RERANK_MIN_MARGIN",
    "CAIRN_EMBED_SERVER_MODEL",
    "CAIRN_EMBED_API_KEY",
    "CAIRN_EMBED_TIMEOUT",
    "CAIRN_EMBED_SERVER_BATCH",
    "CAIRN_EMBED_MODEL_STAMP",
    "CAIRN_EMBED_ALLOW_REMOTE_HTTP",
    "CAIRN_SESSION_ID",
];

/// An empty value reads as unset, which selects the built-in embedder.
const DEFAULT_EMBEDDER: (&str, &str) = ("CAIRN_EMBED_BACKEND", "");

/// Code vectors, single and multi, of the recorded index.
const CODE_VECTORS: usize = 83;

struct Project {
    fx: Fixture,
    knowledge: String,
}

impl Project {
    /// An indexed one-file repository without documents, knowledge or memories.
    fn bare(tag: &str) -> Project {
        let project = Project::empty(tag);
        let ws = utf8(&project.fx.ws);
        project.ok(&[], &["build", "--workspace", &ws, "--db", &project.fx.db]);
        project
    }

    /// The recorded project, documents, knowledge and memories, with its older index.
    fn recorded(tag: &str) -> Project {
        let project = Project::empty(tag);
        project.lay_out();
        project
    }

    fn empty(tag: &str) -> Project {
        let fx = Fixture::new(tag);
        let knowledge = utf8(&fx.ws.join(".knowledge"));
        Project { fx, knowledge }
    }

    /// Puts the home folder, and the recorded workspace in it, back to the start.
    fn lay_out(&self) {
        std::fs::remove_dir_all(&self.fx.home).expect("clear the home");
        std::fs::create_dir_all(self.fx.repo.join(".git")).expect("repo marker");
        let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search");
        copy_tree(&recorded.join("project"), &self.fx.repo);
        copy_tree(&recorded.join("docs"), &self.fx.ws.join("docs"));
        copy_tree(&recorded.join("bundle"), Path::new(&self.knowledge));
        std::fs::copy(recorded.join("baseline.kg"), &self.fx.db).expect("copy index");
    }

    fn command(&self, env: &Env, args: &[&str]) -> Command {
        let mut all = vec![
            ("COLUMNS", "1000"),
            ("CAIRN_KNOWLEDGE", self.knowledge.as_str()),
        ];
        all.extend_from_slice(env);
        let mut cmd = cairn_command(&self.fx.home, Some(&self.fx.ws), &all, args);
        for name in SETTINGS {
            if !env.iter().any(|(set, _)| *set == name) {
                cmd.env_remove(name);
            }
        }
        cmd
    }

    fn run(&self, env: &Env, args: &[&str]) -> Run {
        let out = self.command(env, args).output().expect("run cairn");
        Run {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn ok(&self, env: &Env, args: &[&str]) -> Run {
        let run = self.run(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn json(&self, env: &Env, args: &[&str]) -> Value {
        let out = self.ok(env, args).stdout;
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
    }

    fn conn(&self) -> Connection {
        Connection::open(&self.fx.db).expect("open store")
    }

    fn count(&self, sql: &str) -> i64 {
        self.conn().query_row(sql, [], |r| r.get(0)).expect("count")
    }

    /// Stored passage, knowledge and memory vectors under `model`.
    fn vectors_under(&self, model: &str) -> [i64; 3] {
        [
            "document_embeddings",
            "knowledge_embeddings",
            "memory_embeddings",
        ]
        .map(|table| {
            self.count(&format!(
                "SELECT count(*) FROM {table} WHERE model = '{model}'"
            ))
        })
    }

    /// Every stored knowledge and memory text with its vector.
    fn stored_texts(&self) -> HashMap<String, Vec<f64>> {
        let conn = self.conn();
        let sql = "SELECT chunk, vec FROM knowledge_embeddings \
                   UNION ALL SELECT chunk, vec FROM memory_embeddings";
        let mut stmt = conn.prepare(sql).expect("prepare");
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .expect("query");
        rows.map(|row| {
            let (chunk, blob) = row.expect("row");
            let vector = blob
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| f64::from(f32::from_le_bytes(*bytes)))
                .collect();
            (chunk, vector)
        })
        .collect()
    }
}

fn utf8(path: &Path) -> String {
    path.to_str().expect("utf8 path").to_string()
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("recorded folder") {
        let entry = entry.expect("entry");
        let target: PathBuf = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// The background service over the project's index.
struct Service {
    daemon: Child,
    addr: SocketAddr,
}

impl Service {
    fn start(project: &Project, env: &Env) -> Service {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let addr = free.local_addr().expect("address");
        drop(free);
        let port = addr.port().to_string();
        let args = [
            "serve",
            "run",
            "--allow-writes",
            "--db",
            &project.fx.db,
            "--port",
            &port,
        ];
        // `explore` reads sources relative to its workspace, the repository here.
        let daemon = project
            .command(env, &args)
            .current_dir(&project.fx.repo)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the daemon");
        let mut service = Service { daemon, addr };
        let deadline = Instant::now() + Duration::from_secs(30);
        while mcp::http_request(addr, "GET", "/healthz", &[], None).is_err() {
            let exited = service.daemon.try_wait().expect("daemon state");
            assert!(exited.is_none(), "the daemon exited: {exited:?}");
            assert!(Instant::now() < deadline, "the daemon does not answer");
            std::thread::sleep(Duration::from_millis(50));
        }
        service
    }

    fn health(&self) -> Value {
        let reply = mcp::http_request(self.addr, "GET", "/healthz", &[], None).expect("healthz");
        serde_json::from_str(&reply.body).unwrap_or_else(|e| panic!("{e}: {}", reply.body))
    }

    fn agent(&self) -> mcp::McpClient {
        let mut client = mcp::McpClient::connect(self.addr).expect("client");
        client.initialize();
        client
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

fn call(agent: &mut mcp::McpClient, tool: &str, arguments: Value) -> String {
    let reply = agent.call_tool(tool, arguments);
    assert_ne!(reply["result"]["isError"], true, "{tool}: {reply}");
    let text = reply["result"]["content"][0]["text"].as_str();
    text.unwrap_or_else(|| panic!("{tool}: {reply}"))
        .to_string()
}

/// One doctor state: the single embeddings line, and no trace of a code vector index.
fn check_doctor(project: &Project, env: &Env, status: &str, detail: &str) -> Value {
    let args = ["doctor", "--db", &project.fx.db];
    let report = project.json(env, &[&args[..], &["--json"]].concat());
    let checks = report["checks"].as_array().expect("checks");
    let embeddings: Vec<&Value> = checks
        .iter()
        .filter(|c| c["name"] == "embeddings")
        .collect();
    assert_eq!(embeddings.len(), 1, "{checks:?}");
    assert_eq!(embeddings[0]["status"], status, "{}", embeddings[0]);
    assert_eq!(embeddings[0]["detail"], detail, "{}", embeddings[0]);
    assert!(checks.iter().all(|c| c["name"] != "ann"), "{checks:?}");
    let config = checks
        .iter()
        .find(|c| c["name"] == "config")
        .expect("config");
    let knobs = config["detail"].as_str().expect("detail");
    assert!(knobs.contains("embed_backend="), "{knobs}");

    let text = project.ok(env, &args).stdout;
    let lines: Vec<&str> = text.lines().filter(|l| l.contains("embeddings:")).collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].contains(status), "{text}");
    assert!(lines[0].contains(detail), "{text}");
    assert!(!text.contains("ann:"), "{text}");
    for gone in ["fusion", "ann_backend"] {
        assert!(!knobs.contains(gone), "{knobs}");
        assert!(!text.contains(gone), "{text}");
    }
    embeddings[0].clone()
}

#[test]
fn doctor_reports_the_knowledge_side_only() {
    let bare = Project::bare("knowledge-doctor-bare");
    check_doctor(
        &bare,
        &[DEFAULT_EMBEDDER],
        "WARN",
        "hash backend active -- vectors of documents, knowledge and memories reflect token \
         overlap only",
    );
    let server = FakeServer::spawn();
    check_doctor(&bare, &borrowed(&server.env()), "PASS", "backend: server");

    let recorded = Project::recorded("knowledge-doctor-recorded");
    let unused = format!("{CODE_VECTORS} stored code vectors are unused, `cairn index` drops them");
    let other = check_doctor(
        &recorded,
        &borrowed(&server.env()),
        "WARN",
        &format!(
            "documents, knowledge or memories have vectors only for another model: \
             hash-256-v1; {unused}"
        ),
    );
    assert_eq!(other["hint"], "run `cairn embed`");

    // A server that agrees with the stored vectors, which the code vectors share a model with.
    let texts = recorded.stored_texts();
    assert!(texts.len() > 16, "{}", texts.len());
    let known = texts.clone();
    let agreeing = FakeServer::with_responder(move |text| {
        known.get(text).cloned().unwrap_or_else(|| vec![1.0; 256])
    });
    let mut env = agreeing.env();
    env.push(("CAIRN_EMBED_MODEL_STAMP", "hash-256-v1".to_string()));
    let args = ["doctor", "--json", "--db", &recorded.fx.db];
    let report = recorded.json(&borrowed(&env), &args);
    let sampled: Vec<String> = agreeing
        .recorded()
        .into_iter()
        .filter(|text| text != "ping")
        .collect();
    assert_eq!(sampled.len(), 16, "{sampled:?}");
    for text in &sampled {
        assert!(texts.contains_key(text), "not knowledge or memory: {text}");
    }
    let checks = report["checks"].as_array().expect("checks");
    assert!(
        checks
            .iter()
            .filter(|c| c["name"] == "embed_server")
            .all(|c| c["status"] == "PASS"),
        "{checks:?}"
    );
    check_doctor(
        &recorded,
        &borrowed(&env),
        "PASS",
        &format!("backend: server; {unused}"),
    );
}

#[test]
fn report_and_metrics_drop_code_embedding_figures() {
    let project = Project::recorded("knowledge-metrics");
    let env = [("CAIRN_TELEMETRY", "on")];
    let events = |name: &str| {
        project.count(&format!(
            "SELECT count(*) FROM events WHERE name = '{name}'"
        ))
    };
    let searches = || project.count("SELECT count(*) FROM tool_metrics WHERE tool_name = 'search'");
    assert_eq!(events("embed_debt"), 1);
    assert_eq!(events("semantic_backend"), 4);
    let recorded_searches = searches();

    let service = Service::start(&project, &env);
    let mut agent = service.agent();
    // Code searches last: the records of the earlier calls are written by then.
    let calls = [
        json!({"query": "cached article pages", "scope": "memory"}),
        json!({"query": "removing drafts nobody edits", "scope": "docs", "mode": "semantic"}),
        json!({"query": "delete article", "scope": "code"}),
        json!({"query": "publish article", "scope": "code", "mode": "hybrid"}),
    ];
    for arguments in &calls {
        call(&mut agent, "search", arguments.clone());
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while searches() < recorded_searches + 4 {
        assert!(Instant::now() < deadline, "searches were not recorded");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(service);

    let db = project.fx.db.as_str();
    project.ok(&env, &["embed", "--db", db]);

    let quality = ["metrics", "--db", db, "--quality"];
    let mix = project.json(&env, &[&quality[..], &["--json"]].concat());
    assert_eq!(mix["backend_mix"], json!({"hash": 6}), "{mix}");
    assert_eq!(mix["semantic_total"], 6, "{mix}");
    let shown = project.ok(&env, &quality).stdout;
    assert!(shown.contains("6 calls — hash: 6"), "{shown}");

    let builds = project.json(&env, &["metrics", "--db", db, "--builds", "--json"]);
    assert_eq!(builds[0]["kind"], "embed", "{builds}");
    assert_eq!(builds[0]["symbols"], Value::Null, "{builds}");

    let report = ["report", "--db", db];
    for args in [report.to_vec(), [&report[..], &["--json"]].concat()] {
        let text = project.ok(&env, &args).stdout;
        assert!(text.contains("embed_backend"), "{text}");
        for gone in ["fusion", "ann_backend", "embed_debt"] {
            assert!(!text.contains(gone), "{args:?} names {gone}: {text}");
        }
    }
}

#[test]
fn config_hint_and_service_health_ignore_the_vector_index() {
    let project = Project::bare("knowledge-health");
    let off = ("CAIRN_ANN_BACKEND", "off");

    let shown = project.ok(&[off, DEFAULT_EMBEDDER], &["config"]).stdout;
    let mut lines = shown.lines().skip_while(|l| !l.starts_with("embed:"));
    let state = lines.next().expect("embed line");
    let hint = lines.next().expect("hint line");
    assert!(state.contains("hash fallback"), "{shown}");
    assert!(
        hint.contains("documents, knowledge and memories"),
        "{shown}"
    );
    assert!(!hint.contains("code"), "{shown}");

    let server = FakeServer::spawn();
    let env = server.env();
    let mut with_server = borrowed(&env);
    with_server.push(off);
    for (env, degradations) in [(with_server, 0), (vec![off, DEFAULT_EMBEDDER], 1)] {
        let health = Service::start(&project, &env).health();
        assert_eq!(health["status"], "ok", "{health}");
        assert_eq!(health["degradations"], degradations, "{env:?}: {health}");
    }
}

/// Each former setting with a value that switched it on, one that switched it off and junk.
const FORMER: [(&str, [&str; 3]); 5] = [
    ("CAIRN_FUSION", ["1", "0", "banana"]),
    ("CAIRN_ANN_BACKEND", ["sqlite-vec", "off", "banana"]),
    ("CAIRN_CHUNK_VARIANT", ["B", "B_NO_SCOPE", "banana"]),
    ("CAIRN_RERANK", ["1", "0", "banana"]),
    ("CAIRN_RERANK_MIN_MARGIN", ["0.9", "0", "banana"]),
];

enum Source<'a> {
    Env(&'a Env<'a>),
    ConfigFile(&'a Env<'a>),
    RerankMarker,
}

/// Every command of one fresh copy of the project, with times masked.
fn session(project: &Project, source: &Source) -> Vec<(&'static str, Option<i32>, String)> {
    project.lay_out();
    let mut env: Vec<(&str, &str)> = Vec::new();
    match source {
        Source::Env(settings) => env.extend_from_slice(settings),
        Source::ConfigFile(settings) => {
            let file: BTreeMap<&str, &str> = settings.iter().copied().collect();
            let text = serde_json::to_string(&file).expect("json");
            std::fs::write(project.fx.home.join("config.json"), text).expect("config file");
        }
        Source::RerankMarker => {
            std::fs::write(project.fx.home.join("rerank_enabled"), "").expect("marker");
        }
    }
    let note = "---\ntype: tribal-decision\ntitle: Keep titles\nmemory_tier: tribal\n\
                memory_type: decision\n---\nAn article keeps its title.\n";
    let folder = Path::new(&project.knowledge).join("memory/tribal/keep-titles.md");
    std::fs::write(folder, note).expect("a text to embed");

    let times = regex::Regex::new(
        r"\d{4}-\d\d-\d\dT[\d:.]+(Z|\+00:00)?|\d+(\.\d+)?\s?(ms|s|m|h|d|seconds?|days?)\b",
    )
    .expect("pattern");
    let mask = |text: String| times.replace_all(&text, "<time>").into_owned();
    let (db, ws) = (project.fx.db.as_str(), utf8(&project.fx.ws));
    let mut answers = Vec::new();
    let mut command = |name: &'static str, args: &[&str]| {
        let run = project.run(&env, &[args, &["--db", db]].concat());
        answers.push((name, run.code, mask(run.combined())));
    };

    command("search", &["search", "delete article"]);
    command(
        "code search",
        &["search", "delete article", "--scope", "code", "--json"],
    );
    let semantic = [
        "search",
        "who may publish a draft",
        "--scope",
        "docs",
        "--mode",
    ];
    command("semantic search", &[&semantic[..], &["semantic"]].concat());
    command(
        "pack",
        &["pack", "--task", "delete article", "--budget", "2000"],
    );
    let service = Service::start(project, &env);
    let explored = call(
        &mut service.agent(),
        "explore",
        json!({"query": "delete article"}),
    );
    drop(service);
    command("doctor", &["doctor"]);
    command("embed", &["embed"]);
    command("index", &["index", "--workspace", &ws]);
    command("doctor after index", &["doctor"]);
    answers.push(("explore", Some(0), mask(explored)));
    answers
}

#[test]
fn settings_without_effect_are_ignored() {
    let project = Project::recorded("knowledge-settings");
    let plain = session(&project, &Source::Env(&[]));
    for (name, code, output) in &plain {
        assert_eq!(*code, Some(0), "{name}: {output}");
    }

    let same = |source: &Source, label: &str| {
        for (with, without) in session(&project, source).iter().zip(&plain) {
            assert_eq!(with, without, "{label}");
            let said = with.2.to_lowercase();
            for word in ["rerank", "fusion", "ann_backend", "chunk_variant"] {
                assert!(
                    !said.contains(word),
                    "{label}: {} says {word}: {said}",
                    with.0
                );
            }
        }
    };
    for (value, label) in ["on", "off", "invalid"].into_iter().enumerate() {
        let settings: Vec<(&str, &str)> = FORMER
            .iter()
            .map(|(name, values)| (*name, values[value]))
            .collect();
        same(&Source::Env(&settings), &format!("{label} by environment"));
        same(
            &Source::ConfigFile(&settings),
            &format!("{label} by config.json"),
        );
    }
    same(&Source::RerankMarker, "rerank_enabled file");
}

/// One request a stand-in embedding server got.
#[derive(Clone, Debug)]
struct Asked {
    key: Option<String>,
    /// Empty for the availability probe.
    model: String,
    texts: usize,
}

/// An embedding server that serves one model and records who asked for what.
struct Recorder {
    url: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Recorder {
    fn spawn(model: &'static str, delay: Duration) -> Recorder {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = Arc::clone(&log);
                std::thread::spawn(move || serve(stream, model, delay, &log));
            }
        });
        Recorder { url, asked }
    }

    /// The requests since the last call.
    fn take(&self) -> Vec<Asked> {
        std::mem::take(&mut self.asked.lock().expect("requests"))
    }
}

fn serve(mut stream: TcpStream, model: &str, delay: Duration, log: &Mutex<Vec<Asked>>) {
    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    let (head, body) = loop {
        let Ok(n @ 1..) = stream.read(&mut buffer) else {
            return;
        };
        raw.extend_from_slice(&buffer[..n]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let length = header(&head, "content-length").and_then(|v| v.parse().ok());
        let body = &raw[end + 4..];
        if body.len() >= length.unwrap_or(0) {
            break (head, body.to_vec());
        }
    };
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let texts = request["input"].as_array().map_or(0, Vec::len);
    log.lock().expect("requests").push(Asked {
        key: header(&head, "authorization").map(str::to_string),
        model: request["model"].as_str().unwrap_or_default().to_string(),
        texts,
    });
    let reply = if head.starts_with("GET") {
        json!({"data": [{"id": model}]})
    } else {
        std::thread::sleep(delay);
        let vectors: Vec<Value> = (0..texts)
            .map(|index| json!({"index": index, "embedding": [1.0, 0.0]}))
            .collect();
        json!({ "data": vectors })
    }
    .to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// Every request carried `key`, every embedding `model`, and the batches held `batch` texts at most.
fn assert_asked(server: &Recorder, key: &str, model: &str, batch: usize) {
    let asked = server.take();
    let bearer = format!("Bearer {key}");
    assert!(
        asked.iter().all(|a| a.key.as_deref() == Some(&*bearer)),
        "{asked:?}"
    );
    let embedded: Vec<&Asked> = asked.iter().filter(|a| a.texts > 0).collect();
    assert!(embedded.iter().all(|a| a.model == model), "{asked:?}");
    let largest = embedded.iter().map(|a| a.texts).max();
    assert_eq!(largest, Some(batch), "{asked:?}");
}

#[test]
fn embedding_settings_steer_the_knowledge_side() {
    let project = Project::recorded("knowledge-server");
    let db = project.fx.db.as_str();
    let embed = ["embed", "--db", db];
    let search = [
        "search",
        "who may publish a draft",
        "--scope",
        "docs",
        "--mode",
        "semantic",
        "--json",
        "--db",
        db,
    ];
    let found = |env: &Env| {
        let answer = project.json(env, &search);
        let hits = answer["hits"].as_array().expect("hits");
        assert!(!hits.is_empty(), "{answer}");
    };
    let from_file = Recorder::spawn("model-file", Duration::ZERO);
    let from_env = Recorder::spawn("model-env", Duration::ZERO);

    let config = project.fx.home.join("config.json");
    let file = json!({
        "CAIRN_EMBED_BACKEND": "server",
        "CAIRN_EMBED_BASE_URL": from_file.url,
        "CAIRN_EMBED_SERVER_MODEL": "model-file",
        "CAIRN_EMBED_API_KEY": "key-file",
        "CAIRN_EMBED_TIMEOUT": "20",
        "CAIRN_EMBED_SERVER_BATCH": "3",
        "CAIRN_EMBED_MODEL_STAMP": "stamp-file",
    });
    std::fs::write(&config, file.to_string()).expect("config file");
    let by_file = [DEFAULT_EMBEDDER];
    project.ok(&by_file, &embed);
    assert_eq!(project.vectors_under("stamp-file"), [7, 10, 11]);
    found(&by_file);
    assert_asked(&from_file, "key-file", "model-file", 3);
    assert_eq!(from_env.take().len(), 0);

    let by_env = [
        ("CAIRN_EMBED_BACKEND", "server"),
        ("CAIRN_EMBED_BASE_URL", from_env.url.as_str()),
        ("CAIRN_EMBED_SERVER_MODEL", "model-env"),
        ("CAIRN_EMBED_API_KEY", "key-env"),
        ("CAIRN_EMBED_TIMEOUT", "20"),
        ("CAIRN_EMBED_SERVER_BATCH", "4"),
        ("CAIRN_EMBED_MODEL_STAMP", "stamp-env"),
    ];
    project.ok(&by_env, &embed);
    assert_eq!(project.vectors_under("stamp-env"), [7, 10, 11]);
    found(&by_env);
    assert_asked(&from_env, "key-env", "model-env", 4);
    assert_eq!(from_file.take().len(), 0);

    let mut unstamped = by_env;
    unstamped[6].1 = "stamp-unused";
    let missing = project.run(&unstamped, &search);
    assert_eq!(missing.code, Some(1), "{}", missing.report());
    assert!(
        missing
            .combined()
            .contains("no vectors for model stamp-unused"),
        "{}",
        missing.report()
    );

    let slow = Recorder::spawn("model-env", Duration::from_millis(1500));
    let mut hurried = by_env;
    hurried[1].1 = slow.url.as_str();
    hurried[4].1 = "0.2";
    let timed_out = |env: &Env| {
        let run = project.run(env, &search);
        assert_eq!(run.code, Some(1), "{}", run.report());
        assert!(
            run.combined().contains("unreachable after 3 retries"),
            "{}",
            run.report()
        );
    };
    timed_out(&hurried);
    hurried[4].1 = "20";
    found(&hurried);
    let mut hurried_file = file.clone();
    hurried_file["CAIRN_EMBED_BASE_URL"] = json!(slow.url);
    hurried_file["CAIRN_EMBED_SERVER_MODEL"] = json!("model-env");
    hurried_file["CAIRN_EMBED_MODEL_STAMP"] = json!("stamp-env");
    hurried_file["CAIRN_EMBED_TIMEOUT"] = json!("0.2");
    std::fs::write(&config, hurried_file.to_string()).expect("config file");
    timed_out(&by_file);
    std::fs::remove_file(&config).expect("remove the config file");

    // The unspecified address is not loopback to the check, yet reaches this machine on Unix.
    let outside = from_env.url.replace("127.0.0.1", "0.0.0.0");
    from_env.take();
    let mut abroad = by_env.to_vec();
    abroad[1].1 = &outside;
    abroad[6].1 = "stamp-outside";
    let refused = project.run(&abroad, &embed);
    assert_eq!(refused.code, Some(1), "{}", refused.report());
    assert!(
        refused
            .combined()
            .contains("refusing cleartext http to non-loopback host '0.0.0.0'"),
        "{}",
        refused.report()
    );
    assert_eq!(from_env.take().len(), 0);
    if cfg!(unix) {
        abroad.push(("CAIRN_EMBED_ALLOW_REMOTE_HTTP", "1"));
        project.ok(&abroad, &embed);
        assert_eq!(project.vectors_under("stamp-outside"), [7, 10, 11]);
        assert_asked(&from_env, "key-env", "model-env", 4);
    }
}
