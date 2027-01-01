//! Shared harness for cairn-cli integration tests: CLI runner and store fixture.
#![allow(dead_code)]

use std::ffi::OsStr;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cairn_query::tools_documents::import::passage_backlog;
use cairn_query::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX};
use cairn_query::tools_search::HASH_MODEL;
use regex::{Captures, Regex};

/// One CLI run: exit code, stdout, and stderr.
pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// True when the process exited with status 0.
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// Exit code and streams formatted for assertion failure messages.
    pub fn report(&self) -> String {
        format!(
            "exit {:?} stdout={:?} stderr={:?}",
            self.code, self.stdout, self.stderr
        )
    }

    /// True when `cairn status` counted `pages` imported document pages.
    pub fn has_documents_row(&self, pages: usize) -> bool {
        let noun = if pages == 1 { "page" } else { "pages" };
        let pages = pages.to_string();
        let row = ["documents", pages.as_str(), noun];
        self.stdout
            .lines()
            .any(|line| line.split_whitespace().eq(row))
    }

    /// Combined stdout followed by stderr.
    pub fn combined(&self) -> String {
        let mut text = self.stdout.clone();
        text.push_str(&self.stderr);
        text
    }
}

/// Build a `cairn` command pinned to `home`, cleared of ambient `CAIRN_*` store knobs, with `cwd` and `env`.
pub fn cairn_command<K: AsRef<OsStr>, V: AsRef<OsStr>>(
    home: &Path,
    cwd: Option<&Path>,
    env: &[(K, V)],
    args: &[&str],
) -> Command {
    let built = Path::new(env!("CARGO_BIN_EXE_cairn"));
    binary_command(built, home, cwd, env, args)
}

/// `cairn_command` for any `cairn` binary.
pub fn binary_command<K: AsRef<OsStr>, V: AsRef<OsStr>>(
    binary: &Path,
    home: &Path,
    cwd: Option<&Path>,
    env: &[(K, V)],
    args: &[&str],
) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .env("HOME", home)
        .env("CAIRN_HOME", home)
        .env("CAIRN_TELEMETRY", "off")
        .env("CAIRN_EMBED_BACKEND", "hash")
        .env("CAIRN_RERANK", "0")
        // On Linux it names the config folder of some agents, outside this HOME.
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("CAIRN_WORKSPACE")
        .env_remove("CAIRN_DB")
        .env_remove("CAIRN_KNOWLEDGE")
        .env_remove("CAIRN_READ_ONLY")
        .env_remove("CAIRN_NO_REFRESH")
        .env_remove("CAIRN_MCP_API_KEY")
        .env_remove("CAIRN_EMBED_BASE_URL")
        .env_remove("CAIRN_LLM_BACKEND");
    for (key, value) in env {
        cmd.env(key, value);
    }
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    cmd
}

/// Run `cairn` with optional `stdin` and return `(code, stdout, stderr)`.
pub fn run_cairn<K: AsRef<OsStr>, V: AsRef<OsStr>>(
    home: &Path,
    cwd: Option<&Path>,
    env: &[(K, V)],
    args: &[&str],
    stdin: Option<&str>,
) -> Run {
    let mut cmd = cairn_command(home, cwd, env, args);
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = cmd.spawn().expect("spawn cairn");
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("feed stdin");
    }
    let out = child.wait_with_output().expect("wait for cairn");
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Run the cairn binary with HOME/CAIRN_HOME at `home` and telemetry on; returns (exit ok, stdout+stderr).
pub fn cairn(
    home: &Path,
    workspace: Option<&Path>,
    cwd: Option<&Path>,
    args: &[&str],
) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cairn"));
    cmd.args(args)
        .env("HOME", home)
        .env("CAIRN_HOME", home)
        .env("CAIRN_TELEMETRY", "on");
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    match workspace {
        Some(ws) => {
            cmd.env("CAIRN_WORKSPACE", ws);
        }
        None => {
            cmd.env_remove("CAIRN_WORKSPACE");
        }
    }
    let out = cmd.output().expect("spawn cairn");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

/// `text` with each recorded path below `<DIR>` as this system writes it below `dir`.
pub fn with_folder(text: &str, dir: &str) -> String {
    let below = Regex::new(r#"<DIR>[^\s'"]*"#).expect("pattern");
    let native = |path: &Captures| {
        let path = path[0].replacen("<DIR>", dir, 1);
        path.replace('/', std::path::MAIN_SEPARATOR_STR)
    };
    below.replace_all(text, native).into_owned()
}

/// `text` with `dir` as `<DIR>` and `/` in the paths below it.
pub fn without_folder(text: &str, dir: &str) -> String {
    let mut text = text.to_string();
    // Windows prints `\`, which JSON doubles once or twice, writes `/` in ids, and may put a
    // verbatim prefix in front.
    for separator in [r"\\\\", r"\\", r"\", "/"] {
        let spelled = |path: &str| regex::escape(&path.replace('\\', separator));
        let pattern = format!(
            r#"(?:{})?{}((?:{}|[^\s'"\\])*)"#,
            spelled(r"\\?\"),
            spelled(dir),
            regex::escape(separator),
        );
        let slashed = |path: &Captures| format!("<DIR>{}", path[1].replace(separator, "/"));
        let paths = Regex::new(&pattern).expect("pattern");
        text = paths.replace_all(&text, slashed).into_owned();
    }
    text
}

/// A new folder name; tests that start in one clock tick get different ones.
fn unique_home(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    // Canonicalize the temp root: update --file strips the canonicalized
    // abs path against the discovered repo root.
    cairn_store::paths::resolve_path(&std::env::temp_dir()).join(format!(
        "cairn-{tag}-{}-{nanos}-{number}",
        std::process::id()
    ))
}

/// Run `git` in `dir` under a fixed identity; asserts success.
pub fn git(dir: &Path, args: &[&str]) {
    let fixed = [
        "user.email=cairn@example.com",
        "user.name=cairn",
        "commit.gpgsign=false",
        "core.autocrlf=false",
    ];
    let status = Command::new("git")
        .args(fixed.iter().flat_map(|setting| ["-c", setting]))
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?} failed");
}

/// The commit the command merges are compared with.
pub const BASELINE: &str = "d0c38788a1b332d43dadbb24d17c70da8e0528d1";

/// The release binary of `commit`, built from git once and then kept under the target folder.
pub fn baseline_binary(commit: &str) -> PathBuf {
    static BUILDING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = BUILDING.lock().unwrap_or_else(PoisonError::into_inner);
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let kept = tmp.join(format!("cairn-{commit}{}", std::env::consts::EXE_SUFFIX));
    if kept.is_file() {
        return kept;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let target = tmp.parent().expect("target folder");
    let scratch = unique_home("baseline");
    let source = scratch.join("source");
    std::fs::create_dir_all(&source).expect("source folder");
    // A separate index, so that the export leaves the checkout alone.
    let export = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_INDEX_FILE", scratch.join("index"))
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    export(&["read-tree", commit]);
    let prefix = source.display().to_string().replace('\\', "/");
    export(&["checkout-index", "--all", &format!("--prefix={prefix}/")]);
    // A profile of its own, because "release" would replace the binary of this tree.
    let status = Command::new(env!("CARGO"))
        .args(["build", "--locked", "--package", "cairn-cli"])
        .args(["--config", "profile.baseline.inherits='release'"])
        .args(["--profile", "baseline"])
        .current_dir(&source)
        .env("CARGO_TARGET_DIR", target)
        .status()
        .expect("cargo");
    assert!(status.success(), "the build of {commit} failed");
    let built = target
        .join("baseline")
        .join(format!("cairn{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(built, &kept).expect("keep the binary");
    let _ = std::fs::remove_dir_all(target.join("baseline"));
    let _ = std::fs::remove_dir_all(&scratch);
    kept
}

/// A temp home with a one-file python repo at `ws/repo` and its store at `ws/store.kg`.
pub struct Fixture {
    pub home: PathBuf,
    pub ws: PathBuf,
    pub repo: PathBuf,
    pub db: String,
}

impl Fixture {
    /// Create the fixture directories and source file without building.
    pub fn new(tag: &str) -> Fixture {
        let home = unique_home(tag);
        let ws = home.join("ws");
        let repo = ws.join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("repo marker");
        std::fs::write(repo.join("mod.py"), "def one():\n    return 1\n").expect("source");
        let db = ws.join("store.kg");
        Fixture {
            home,
            ws,
            repo,
            db: db.to_str().expect("utf8 db path").to_string(),
        }
    }

    /// Make the repository a git one, `mod.py` holding the committed calls `top` → `mid` → `base`.
    pub fn commit_call_chain(&self) {
        let chain = "def base():\n    return 1\n\n\ndef mid():\n    return base()\n\n\n\
                     def top():\n    return mid()\n";
        std::fs::write(self.repo.join("mod.py"), chain).expect("source");
        git(&self.repo, &["init", "-q", "-b", "main"]);
        git(&self.repo, &["add", "mod.py"]);
        git(&self.repo, &["commit", "-q", "-m", "chain"]);
    }

    /// Run `cairn index` over the fixture workspace; asserts success.
    pub fn build(&self) {
        let (ok, out) = cairn(
            &self.home,
            None,
            None,
            &[
                "index",
                "--workspace",
                self.ws.to_str().expect("utf8 ws"),
                "--db",
                &self.db,
            ],
        );
        assert!(ok, "build failed: {out}");
    }

    /// Run `cairn index` from inside the repository with no workspace given; returns (exit ok, output).
    pub fn build_from_repo(&self) -> (bool, String) {
        cairn(
            &self.home,
            None,
            Some(&self.repo),
            &["index", "--db", &self.db],
        )
    }

    /// The repository ids the files table is filed under.
    pub fn file_repo_ids(&self) -> Vec<String> {
        let conn = rusqlite::Connection::open(&self.db).expect("open store");
        let mut stmt = conn
            .prepare("SELECT DISTINCT repo_id FROM files ORDER BY repo_id")
            .expect("prepare");
        stmt.query_map([], |r| r.get(0))
            .expect("query")
            .map(|row| row.expect("row"))
            .collect()
    }

    /// Run `cairn sync --file <path>` against the fixture store.
    pub fn update_file(&self, file: &Path) -> (bool, String) {
        cairn(
            &self.home,
            Some(&self.ws),
            None,
            &[
                "sync",
                "--file",
                file.to_str().expect("utf8 file"),
                "--workspace",
                self.ws.to_str().expect("utf8 ws"),
                "--db",
                &self.db,
            ],
        )
    }

    /// `(kind, files)` per build_runs row, newest first.
    pub fn build_runs(&self) -> Vec<(String, Option<i64>)> {
        let conn = rusqlite::Connection::open(&self.db).expect("open store");
        let mut stmt = conn
            .prepare("SELECT kind, files FROM build_runs ORDER BY started_at DESC")
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .map(|row| row.expect("row"))
            .collect()
    }

    /// `(tool, status)` per tool_metrics row, oldest first.
    pub fn tool_metrics(&self) -> Vec<(String, String)> {
        let conn = rusqlite::Connection::open(&self.db).expect("open store");
        let mut stmt = conn
            .prepare("SELECT tool_name, status FROM tool_metrics ORDER BY rowid")
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .map(|row| row.expect("row"))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// A document-wiki fixture: pinned home, a `docs` folder to import from, and
/// explicit store and bundle locations passed to every document command.
pub struct DocFixture {
    pub home: PathBuf,
    pub ws: PathBuf,
    pub docs: PathBuf,
    pub db: String,
    pub knowledge: String,
}

impl DocFixture {
    /// Create the fixture directories; no store is built.
    pub fn new(tag: &str) -> DocFixture {
        let home = unique_home(tag);
        let ws = home.join("ws");
        let docs = ws.join("docs");
        std::fs::create_dir_all(&docs).expect("docs dir");
        let db = ws.join("store.kg");
        let knowledge = ws.join("knowledge");
        DocFixture {
            home: home.clone(),
            ws,
            docs,
            db: db.to_str().expect("utf8 db path").to_string(),
            knowledge: knowledge.to_str().expect("utf8 knowledge path").to_string(),
        }
    }

    /// Write a document into `docs`, parent directories created.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.docs.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(&path, bytes).expect("write doc");
        path
    }

    /// Write a file anywhere under the fixture workspace.
    pub fn write_ws(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.ws.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(&path, bytes).expect("write file");
        path
    }

    /// Copy a checked-in convert fixture from `tests/fixtures/convert` into `docs`.
    pub fn copy_fixture(&self, rel: &str, name: &str) -> PathBuf {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/convert")
            .join(name);
        let bytes = std::fs::read(source).expect("fixture bytes");
        self.write(rel, &bytes)
    }

    /// Run `cairn …` with the fixture's `--db` and `--knowledge` appended.
    pub fn wiki(&self, env: &[(&str, &str)], args: &[&str]) -> Run {
        let mut all: Vec<&str> = args.to_vec();
        all.extend_from_slice(&["--db", &self.db, "--knowledge", &self.knowledge]);
        run_cairn(&self.home, Some(&self.ws), env, &all, None)
    }

    /// `cairn search QUERY --scope docs --json` over the fixture store and
    /// bundle with `flags` added; asserts exit 0 with hits and exit 1 without.
    pub fn search_docs(&self, env: &[(&str, &str)], query: &str, flags: &[&str]) -> DocsSearch {
        let mut args = vec!["search", query, "--scope", "docs", "--json"];
        args.extend_from_slice(flags);
        let run = self.wiki(env, &args);
        let doc: serde_json::Value = serde_json::from_str(&run.stdout)
            .unwrap_or_else(|e| panic!("search JSON ({e}): {}", run.report()));
        let answer = DocsSearch { run, doc };
        let expected = if answer.hits().is_empty() { 1 } else { 0 };
        assert_eq!(answer.run.code, Some(expected), "{}", answer.run.report());
        answer
    }

    /// Run any `cairn …` command from the fixture workspace.
    pub fn run(&self, env: &[(&str, &str)], args: &[&str]) -> Run {
        run_cairn(&self.home, Some(&self.ws), env, args, None)
    }

    /// `cairn status` over the fixture store and bundle.
    pub fn status(&self) -> Run {
        let no_env: &[(&str, &str)] = &[];
        self.wiki(no_env, &["status"])
    }

    /// The imported document pages, their vectors counted under the hash model.
    pub fn document_pages(&self) -> DocumentPages {
        self.document_pages_under(HASH_MODEL)
    }

    /// The imported document pages, their vectors counted under `model`.
    pub fn document_pages_under(&self, model: &str) -> DocumentPages {
        let bundle = Bundle::new(&self.knowledge);
        let ids = bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX));
        // Opening a missing store would create it.
        if ids.is_empty() {
            return DocumentPages::default();
        }
        let conn = rusqlite::Connection::open(&self.db).expect("open store");
        let backlog = passage_backlog(&conn, &bundle, model);
        let as_written = ids
            .iter()
            .filter(|id| {
                let page = bundle.read_concept(id).expect("document page");
                page.ext_bool("doc_redacted") == Some(false)
            })
            .count();
        DocumentPages {
            pages: ids.len(),
            passages: backlog.up_to_date + backlog.pending.len(),
            awaiting: backlog.pending.len(),
            as_written,
        }
    }

    /// The knowledge bundle root of the fixture.
    pub fn knowledge_path(&self) -> PathBuf {
        PathBuf::from(&self.knowledge)
    }

    /// The page file of a document page id inside the fixture bundle.
    pub fn page_file(&self, page_id: &str) -> PathBuf {
        self.knowledge_path().join(format!("{page_id}.md"))
    }
}

impl Drop for DocFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// What a fixture holds of imported documents.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DocumentPages {
    pub pages: usize,
    pub passages: usize,
    /// Passages without a vector.
    pub awaiting: usize,
    /// Pages imported with `--no-redact`.
    pub as_written: usize,
}

/// Environment that resolves no embedding backend: a loopback address nothing
/// listens on, so the probe fails and the backend reports unavailable.
pub fn no_backend_env() -> Vec<(&'static str, &'static str)> {
    vec![
        ("CAIRN_EMBED_BASE_URL", "http://127.0.0.1:9/v1"),
        ("CAIRN_EMBED_BACKEND", "server"),
    ]
}

/// `env` with borrowed values, as the fixture runners take it.
pub fn borrowed<'a>(env: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    env.iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect()
}

/// `values` scaled to unit length: the embedding vectors the stand-in servers
/// hand out, so tests reason about similarity by direction alone.
pub fn unit(values: &[f64]) -> Vec<f64> {
    let norm = values.iter().map(|v| v * v).sum::<f64>().sqrt();
    values.iter().map(|v| v / norm).collect()
}

/// One `cairn search --scope docs --json` answer.
pub struct DocsSearch {
    pub run: Run,
    pub doc: serde_json::Value,
}

impl DocsSearch {
    /// Every hit, best first.
    pub fn hits(&self) -> &[serde_json::Value] {
        self.doc["hits"].as_array().map_or(&[], Vec::as_slice)
    }

    /// The `key` of each imported-document passage hit, best first; a list
    /// value such as `via` joins with `+`.
    pub fn passages(&self, key: &str) -> Vec<String> {
        self.hits()
            .iter()
            .filter(|hit| hit["source"] == "passage")
            .map(|hit| match &hit[key] {
                serde_json::Value::Array(items) => items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join("+"),
                value => value.as_str().unwrap_or_default().to_string(),
            })
            .collect()
    }

    /// The answer's notes.
    pub fn notes(&self) -> Vec<&str> {
        self.doc["notes"]
            .as_array()
            .map(|notes| notes.iter().filter_map(serde_json::Value::as_str).collect())
            .unwrap_or_default()
    }
}

/// A loopback OpenAI-compatible embeddings server: `GET /models` answers, and
/// every `/embeddings` input text is recorded before the responder's vector is
/// returned for it (the default responder sends one fixed small vector).
pub struct FakeServer {
    base: String,
    inputs: Arc<Mutex<Vec<String>>>,
}

impl FakeServer {
    /// The default server: one fixed 8-float vector for every input text.
    pub fn spawn() -> FakeServer {
        Self::with_responder(|_| vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8])
    }

    /// A server whose `/embeddings` answer per input text comes from `respond`.
    pub fn with_responder(respond: impl Fn(&str) -> Vec<f64> + Send + 'static) -> FakeServer {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let base = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("addr").port()
        );
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&inputs);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (method, body) = read_request(&stream);
                let payload = if method == "GET" {
                    serde_json::json!({ "data": [{ "id": "bge-m3" }] })
                } else {
                    let parsed: serde_json::Value =
                        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
                    if let Some(batch) = parsed.get("input").and_then(|input| input.as_array()) {
                        let mut seen = recorded.lock().expect("inputs");
                        for text in batch.iter().filter_map(|text| text.as_str()) {
                            seen.push(text.to_string());
                        }
                    }
                    let data: Vec<serde_json::Value> = parsed
                        .get("input")
                        .and_then(|input| input.as_array())
                        .map(|batch| {
                            batch
                                .iter()
                                .enumerate()
                                .map(|(index, text)| {
                                    serde_json::json!({
                                        "index": index,
                                        "embedding": respond(text.as_str().unwrap_or_default()),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    serde_json::json!({ "data": data })
                };
                let payload = payload.to_string();
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
            }
        });
        FakeServer { base, inputs }
    }

    /// The env that resolves this server as the configured embedding backend.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("CAIRN_EMBED_BASE_URL", self.base.clone()),
            ("CAIRN_EMBED_BACKEND", "server".to_string()),
        ]
    }

    /// The model stamp of the vectors this server's embeddings are stored under.
    pub fn model(&self) -> String {
        format!("server/{}/bge-m3", self.base.trim_start_matches("http://"))
    }

    /// Every input text the server has been asked to embed, in arrival order.
    pub fn recorded(&self) -> Vec<String> {
        self.inputs.lock().expect("inputs").clone()
    }
}

fn read_request(mut stream: &std::net::TcpStream) -> (String, Vec<u8>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 65536];
    let header_end = loop {
        let n = stream.read(&mut buf).expect("read");
        if n == 0 {
            break None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(at);
        }
    };
    let Some(header_end) = header_end else {
        return (String::new(), Vec::new());
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let method = head
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    let length: usize = head
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse().expect("length"))
        })
        .unwrap_or(0);
    let mut body = raw[header_end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut buf).expect("read body");
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    (method, body)
}
