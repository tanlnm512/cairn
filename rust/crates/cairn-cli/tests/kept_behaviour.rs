//! What kept commands answer, next to the answers recorded under `fixtures/removals`.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{BufRead as _, BufReader};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, cairn_command, run_cairn, with_folder, without_folder};
use regex::Regex;
use serde_json::{Value, json};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals")
}

fn recorded(name: &str) -> Vec<Value> {
    let path = fixture().join("answers").join(name);
    let text = std::fs::read_to_string(path).expect("recorded answers");
    serde_json::from_str(&text).expect("JSON answers")
}

/// Run each recorded case over the fixture's store, which needs no source without a refresh.
fn assert_answers(fx: &DocFixture, cases: &[Value]) {
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];
    for case in cases {
        let mut args: Vec<&str> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|arg| arg.as_str().expect("argument"))
            .collect();
        args.extend(["--db", &fx.db, "--no-refresh"]);
        let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
        let report = format!("{args:?}: {}", run.report());
        assert_eq!(run.code.map(i64::from), case["exit"].as_i64(), "{report}");
        assert_eq!(run.stderr, case["stderr"], "{report}");
        match case.get("json") {
            Some(expected) => {
                let answer: Value = serde_json::from_str(&run.stdout).expect("JSON answer");
                assert_eq!(&answer, expected, "{report}");
            }
            None => assert_eq!(run.stdout, case["stdout"], "{report}"),
        }
    }
}

#[test]
fn impact_prints_every_result_without_a_collision_check() {
    let fx = DocFixture::new("kept-impact");
    std::fs::copy(fixture().join("baseline.kg"), &fx.db).expect("store");
    let cases = recorded("collision.json");
    // Plain and strict, text and JSON: first over the store with its dataflow table, then without.
    assert_eq!(cases.len(), 8);
    let (with_table, without_table) = cases.split_at(4);

    assert_answers(&fx, with_table);
    rusqlite::Connection::open(&fx.db)
        .expect("open store")
        .execute_batch("DROP TABLE dataflow")
        .expect("the recorded store has the table");
    assert_answers(&fx, without_table);
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("source folder") {
        let item = item.expect("folder item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target);
        } else {
            // Not `fs::copy`: it can keep the checkout's file time, which reports measure an age by.
            let bytes = std::fs::read(item.path()).expect("read");
            std::fs::write(target, bytes).expect("copy");
        }
    }
}

/// Every file of the task queue under `knowledge`, with its bytes.
fn queued_tasks(knowledge: &Path) -> BTreeMap<OsString, Vec<u8>> {
    std::fs::read_dir(knowledge.join("_tasks"))
        .expect("task folder")
        .map(|item| {
            let item = item.expect("folder item");
            let bytes = std::fs::read(item.path()).expect("task file");
            (item.file_name(), bytes)
        })
        .collect()
}

#[test]
fn skill_generate_has_no_compass_text_and_no_polish_step() {
    let fx = DocFixture::new("kept-skill");
    std::fs::copy(fixture().join("baseline.kg"), &fx.db).expect("store");
    // The recorded folder whole, so the module has its leftover compass guide.
    copy_tree(&fixture().join("bundle"), &fx.knowledge_path());
    let agent_ran = fx.ws.join("agent-ran");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = format!("#!/bin/sh\n: > '{}'\n", agent_ran.display());
        let agent = fx.write_ws("bin/claude", script.as_bytes());
        std::fs::set_permissions(agent, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    let bin = fx.ws.join("bin").display().to_string();
    let env = [
        ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
        ("CAIRN_LLM_BACKEND", "claude"),
        ("PATH", bin.as_str()),
    ];
    let tasks = queued_tasks(&fx.knowledge_path());

    let text = std::fs::read_to_string(fixture().join("answers/skill.json")).expect("recording");
    let recorded: Value = serde_json::from_str(&text).expect("recorded JSON");
    let dir = fx.ws.display().to_string();
    let argument = |value: &Value| with_folder(value.as_str().expect("text"), &dir);
    let cases = recorded["cases"].as_array().expect("cases");
    // A module's skill, then the same with the memory that names a missing symbol.
    assert_eq!(cases.len(), 2);
    for case in cases {
        let mut args: Vec<String> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(argument)
            .collect();
        args.extend(["--db".to_string(), fx.db.clone()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
        let report = format!("{args:?}: {}", run.report());
        assert_eq!(run.code.map(i64::from), case["exit"].as_i64(), "{report}");
        assert_eq!(
            without_folder(&run.stdout, &dir),
            case["stdout"],
            "{report}"
        );
        assert_eq!(
            without_folder(&run.stderr, &dir),
            case["stderr"],
            "{report}"
        );
    }

    let written = recorded["files"].as_array().expect("files");
    assert_eq!(written.len(), 1);
    let skill = std::fs::read_to_string(fx.ws.join("skill/SKILL.md")).expect("written skill");
    assert_eq!(without_folder(&skill, &dir), written[0]["content"]);
    assert!(
        !fx.ws.join("skill-all").exists(),
        "a rejected skill is not written"
    );
    assert_eq!(queued_tasks(&fx.knowledge_path()), tasks);
    assert!(!agent_ran.exists(), "an agent was started");
}

/// The text without what differs between machines and runs.
fn settled(text: &str) -> String {
    let lines = text.lines().map(|line| {
        let start = line.trim_start();
        for volatile in [
            "generated:",
            "platform:",
            "cairn: ",
            "\"generated_at\":",
            "\"platform\":",
            "\"cairn\":",
        ] {
            if start.starts_with(volatile) {
                return volatile.to_string();
            }
        }
        let mut line = line.to_string();
        for (before, after) in [("last build ", " old"), ("127.0.0.1:", "/mcp")] {
            if let Some((head, rest)) = line.split_once(before)
                && let Some((_, tail)) = rest.split_once(after)
            {
                line = format!("{head}{before}_{after}{tail}");
            }
        }
        line
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The recorded case of one command line.
fn case<'a>(setup: &'a Value, args: &[&str]) -> &'a Value {
    let cases = setup["cases"].as_array().expect("cases");
    cases
        .iter()
        .find(|case| case["args"] == serde_json::json!(args))
        .unwrap_or_else(|| panic!("no recorded case for {args:?}"))
}

#[test]
fn reports_name_only_what_exists() {
    let fx = DocFixture::new("kept-reports");
    std::fs::copy(fixture().join("baseline.kg"), &fx.db).expect("store");
    // Whole, so that a generated page, a compass guide and a waiting doc-link task lie beside them.
    copy_tree(&fixture().join("bundle"), &fx.knowledge_path());
    let empty = fx.ws.join("empty-knowledge");
    let no_programs = fx.ws.join("bin");
    let agents = fx.home.join("Library/LaunchAgents");
    for folder in [&empty, &no_programs, &agents] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    // A registered daemon on a closed port, so that doctor probes no running one.
    std::fs::write(
        agents.join("dev.cairn.mcp.plist"),
        "<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
         <string>serve</string><string>run</string><string>--port</string><string>1</string>\
         </array></dict></plist>",
    )
    .expect("daemon registration");
    let empty = empty.display().to_string();
    let path = no_programs.display().to_string();
    let run = |knowledge: &str, args: &[&str]| {
        let env = [
            ("CAIRN_KNOWLEDGE", knowledge),
            ("PATH", path.as_str()),
            ("COLUMNS", "300"),
            ("TZ", "UTC"),
        ];
        // The recording ran with telemetry and reranking left at their defaults.
        common::cairn_command(&fx.home, Some(&fx.ws), &env, args)
            .env_remove("CAIRN_TELEMETRY")
            .env_remove("CAIRN_RERANK")
            .output()
            .expect("run cairn")
    };
    let answer = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["--db", &fx.db]);
        let out = run(&fx.knowledge, &all);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("text")
    };
    let setups = recorded("reports.json");
    let [full, clean, bare, usage] = setups.as_slice() else {
        panic!("four recorded setups");
    };

    for (setup, knowledge, pages) in [
        (full, fx.knowledge.as_str(), 2),
        (clean, fx.knowledge.as_str(), 2),
        (bare, empty.as_str(), 0),
    ] {
        let expected: String = case(setup, &["status"])["stdout"]
            .as_str()
            .expect("recorded status")
            .lines()
            .filter(|line| !line.starts_with("compass "))
            .map(|line| match line.starts_with("wiki ") {
                true => format!("documents      {pages} pages\n"),
                false => format!("{line}\n"),
            })
            .collect();
        let out = run(knowledge, &["status", "--db", &fx.db]);
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs_f64();
    let store = rusqlite::Connection::open(&fx.db).expect("open store");
    let call = |tool: &str| {
        store
            .execute(
                "INSERT INTO tool_metrics (tool_name, invoked_at, duration_ms) VALUES (?1, ?2, 1.0)",
                rusqlite::params![tool, now],
            )
            .expect("usage event");
    };
    // What doctor and report count, dated today.
    store
        .execute_batch(
            "UPDATE build_runs SET started_at = strftime('%Y-%m-%dT%H:%M:%S+00:00', 'now');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5)
             INSERT INTO memory_refs (id, memory_path, session_id, referenced_at)
             SELECT i, 'memory', 'session', strftime('%Y-%m-%dT%H:%M:%S+00:00', 'now') FROM n;",
        )
        .expect("dated rows");
    call("find_definition");
    call("search");

    // The recording lists no removed tool, though none was called here.
    let unused = case(usage, &["metrics", "--unused"]);
    assert_eq!(answer(&["metrics", "--unused"]), unused["stdout"]);

    call("get_compass");
    store
        .execute(
            "INSERT INTO events (ts, name, attrs) VALUES (?1, 'task_lifecycle', '{}')",
            [now],
        )
        .expect("task event");
    assert_eq!(answer(&["metrics", "--unused"]), unused["stdout"]);
    assert!(!answer(&["metrics"]).to_lowercase().contains("task"));
    assert!(
        !answer(&["metrics", "--help"])
            .to_lowercase()
            .contains("task")
    );
    let refused = run(&fx.knowledge, &["metrics", "--tasks", "--db", &fx.db]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(refused.stdout.is_empty(), "{refused:?}");

    let islands = answer(&["knowledge", "islands"]);
    assert_eq!(islands, case(usage, &["knowledge", "islands"])["stdout"]);
    let rows: Value =
        serde_json::from_str(&answer(&["knowledge", "islands", "--json"])).expect("JSON answer");
    assert_eq!(
        rows,
        case(usage, &["knowledge", "islands", "--json"])["json"]
    );
    let help = case(usage, &["knowledge", "islands", "--help"])["stdout"]
        .as_str()
        .expect("recorded help")
        .replace(" and their doc-link tasks", "");
    assert_eq!(
        String::from_utf8_lossy(&run(&fx.knowledge, &["knowledge", "islands", "--help"]).stdout),
        help
    );

    for command in ["doctor", "report"] {
        let text = case(usage, &[command])["stdout"]
            .as_str()
            .expect("recorded text");
        assert_eq!(settled(&answer(&[command])), settled(text), "{command}");
        let json: Value = serde_json::from_str(&answer(&[command, "--json"])).expect("JSON answer");
        let expected = &case(usage, &[command, "--json"])["json"];
        assert_eq!(
            settled(&format!("{json:#}")),
            settled(&format!("{expected:#}")),
            "{command} --json"
        );
    }

    let stored: (i64, i64) = store
        .query_row(
            "SELECT (SELECT COUNT(*) FROM tool_metrics WHERE tool_name = 'get_compass'),
                    (SELECT COUNT(*) FROM events WHERE name = 'task_lifecycle')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("stored events");
    assert_eq!(stored, (1, 1));
}

/// The text of one recorded answer file.
fn answers(name: &str) -> Value {
    let path = fixture().join("answers").join(name);
    let text = std::fs::read_to_string(path).expect("recorded answers");
    serde_json::from_str(&text).expect("JSON answers")
}

fn items(value: &Value) -> &[Value] {
    value.as_array().expect("list")
}

/// Every file below `root` as a `/` path relative to it, in byte order.
fn files_below(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).into_iter().flatten() {
            let path = item.expect("folder item").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let rel = path.strip_prefix(root).expect("below the root");
                found.push(rel.to_str().expect("utf8 path").replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

fn utc_day() -> String {
    rusqlite::Connection::open_in_memory()
        .and_then(|clock| clock.query_row("SELECT date('now')", [], |row| row.get(0)))
        .expect("today")
}

/// The masks of `record.sh`, so that an answer compares with its recording.
struct Mask {
    dir: String,
    rules: Vec<(Regex, &'static str)>,
    day: String,
    suffix: Regex,
    /// The memory suffixes written by hand, which stay.
    known: BTreeSet<String>,
}

impl Mask {
    fn new(dir: &str, root: &str) -> Mask {
        let root = regex::escape(root);
        // The fixture's files name the version that recorded them, new writes name this build's.
        let version = format!(r"0\.29\.0|{}", regex::escape(env!("CARGO_PKG_VERSION")));
        let rules = [
            (root.as_str(), "<ROOT>"),
            (r"<DIR>/home/[0-9a-f]{16}", "<DIR>/home/<STORE>"),
            (r"(?m)^\./home/[0-9a-f]{16}", "./home/<STORE>"),
            (r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|\+00:00)?", "<TIME>"),
            (
                r"[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}(:[0-9]{2})?( UTC)?",
                "<TIME>",
            ),
            (
                r#"("(created_at|ts|updated_at|mtime|indexed_at|built_at|started_at|invoked_at)": *)[0-9]+(\.[0-9]+)?"#,
                r#"${1}"<TIME>""#,
            ),
            (
                r#"("([a-z0-9_]*_ms|[a-z0-9_]*_bytes|age_s)": *)[0-9]+(\.[0-9]+)?"#,
                r#"${1}"<N>""#,
            ),
            (
                r#"(_tasks/|task complete |"task_id": *"|[Tt]ask )[0-9a-f]{12}"#,
                "${1}<TASK>",
            ),
            (r"127\.0\.0\.1:[0-9]+", "127.0.0.1:<PORT>"),
            (r"mcp-[0-9]+-", "mcp-<PID>-"),
            (
                r"(?m)[0-9]+(\.[0-9]+)? ?(B|KB|MB|GB|KiB|MiB)([^[:alnum:]]|$)",
                "<SIZE>${3}",
            ),
            (
                r"(?m)(^| |\()[0-9]+(\.[0-9]+)? ?m?s([^[:alnum:]]|$)",
                "${1}<SECONDS>${3}",
            ),
            (r#"last build [^"\\;\n]* old"#, "last build <AGE> old"),
            (version.as_str(), "<VERSION>"),
        ];
        let entries = files_below(&fixture().join("entries"));
        let suffix = Regex::new(r"-([0-9a-f]{6})\.md$").expect("pattern");
        let known = entries
            .iter()
            .filter_map(|path| Some(suffix.captures(path)?[1].to_string()))
            .collect();
        Mask {
            dir: dir.to_string(),
            rules: rules
                .into_iter()
                .map(|(pattern, with)| (Regex::new(pattern).expect("pattern"), with))
                .collect(),
            day: utc_day(),
            suffix: Regex::new(r"(?m)([a-z0-9])-([0-9a-f]{6})([^0-9a-z]|$)").expect("pattern"),
            known,
        }
    }

    fn apply(&self, text: &str) -> String {
        let mut text = self
            .rules
            .iter()
            .fold(without_folder(text, &self.dir), |text, (pattern, with)| {
                pattern.replace_all(&text, *with).into_owned()
            });
        // A run may pass midnight.
        for day in [self.day.as_str(), &utc_day()] {
            text = text.replace(day, "<TODAY>");
        }
        text = self
            .suffix
            .replace_all(&text, |found: &regex::Captures| {
                let id = match self.known.contains(&found[2]) {
                    true => &found[2],
                    false => "<ID>",
                };
                format!("{}-{id}{}", &found[1], &found[3])
            })
            .into_owned();
        text
    }
}

/// A server or dashboard of this build, stopped on drop.
struct Served {
    process: Child,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The time since the recording, one value for all entries so that their order stays; a minute
/// short, so that what a test writes stays the newest.
fn since_recording(store: &rusqlite::Connection) -> String {
    store
        .query_row(
            "SELECT (strftime('%s', 'now') - strftime('%s', started_at) - 60) || ' seconds'
             FROM build_runs",
            [],
            |row| row.get(0),
        )
        .expect("time of the recording")
}

/// Scores decay with age, so each entry's time moves on to keep its age as recorded.
fn later(store: &rusqlite::Connection, at: &str, by: &str) -> String {
    store
        .query_row(
            "SELECT strftime('%Y-%m-%dT%H:%M:%S', ?1, ?2)",
            [at, by],
            |row| row.get(0),
        )
        .expect("moved time")
}

/// The recorded project laid out and registered as `record.sh` does it.
struct Workspace {
    fx: DocFixture,
    home: PathBuf,
    knowledge: PathBuf,
    db: String,
    mask: Mask,
}

impl Workspace {
    /// The project and documents with a registered store and an empty knowledge folder.
    fn empty(tag: &str) -> Workspace {
        let fx = DocFixture::new(tag);
        copy_tree(&fixture().join("project"), &fx.ws.join("repo"));
        std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
        copy_tree(&fixture().join("docs"), &fx.docs);
        // A registered daemon on a closed port, so that no command probes a running one.
        fx.write_ws(
            "home/Library/LaunchAgents/dev.cairn.mcp.plist",
            b"<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
              <string>serve</string><string>run</string><string>--port</string><string>1</string>\
              </array></dict></plist>",
        );
        let home = fx.ws.join("home");
        let knowledge = fx.ws.join(".knowledge");
        std::fs::create_dir_all(&knowledge).expect("knowledge folder");
        let dir = fx.ws.display().to_string();
        let mask = Mask::new(&dir, &fx.home.display().to_string());
        let mut workspace = Workspace {
            fx,
            home,
            knowledge,
            db: String::new(),
            mask,
        };
        workspace.succeed(&["init", "--no-build", "--workspace", &dir]);
        let registry = std::fs::read_to_string(workspace.home.join("workspaces.json"));
        let registry: Value = serde_json::from_str(&registry.expect("registry")).expect("JSON");
        let store = registry[&dir].as_str().expect("registered store");
        workspace.db = workspace.home.join(store).join(".kg").display().to_string();
        workspace
    }

    /// The recorded store and knowledge folder; without `leftovers` as in a "clean" recording.
    fn recorded(tag: &str, leftovers: bool) -> Workspace {
        let workspace = Workspace::empty(tag);
        std::fs::copy(fixture().join("baseline.kg"), &workspace.db).expect("store");
        copy_tree(&fixture().join("bundle"), &workspace.knowledge);
        let dir = workspace.dir();
        let store = rusqlite::Connection::open(&workspace.db).expect("open store");
        let since_recording = since_recording(&store);
        let written = Regex::new(r"(?m)^  at: '([0-9-]+T[0-9:]+)").expect("pattern");
        for rel in files_below(&workspace.knowledge) {
            let path = workspace.knowledge.join(rel);
            let text = std::fs::read_to_string(&path).expect("entry");
            let aged = written.replace_all(&text, |found: &regex::Captures| {
                format!("  at: '{}", later(&store, &found[1], &since_recording))
            });
            let entry = with_folder(&aged, &dir);
            if entry != text {
                std::fs::write(path, entry).expect("entry");
            }
        }
        if !leftovers {
            for folder in ["_tasks", "_wiki", "wiki/pages", "reports"] {
                std::fs::remove_dir_all(workspace.knowledge.join(folder)).expect("leftovers");
            }
            std::fs::remove_file(workspace.knowledge.join("compass/shop.md")).expect("guide");
        }
        // Windows cannot replace a store that is open.
        drop(store);
        // The copies have new modification times.
        workspace.succeed(&["sync", "--workspace", &dir]);
        workspace
    }

    fn dir(&self) -> String {
        self.fx.ws.display().to_string()
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let knowledge = self.knowledge.display().to_string();
        let env = [
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("COLUMNS", "300"),
            ("TZ", "UTC"),
            ("LC_ALL", "en_US.UTF-8"),
        ];
        let mut command = cairn_command(&self.home, Some(cwd), &env, args);
        // Keeps any installed cairn and agent client of this machine out of reach.
        #[cfg(unix)]
        command.env("PATH", "/usr/bin:/bin");
        command
            .env_remove("CAIRN_TELEMETRY")
            .env_remove("CAIRN_RERANK");
        command
    }

    fn succeed(&self, args: &[&str]) {
        let out = self.command(&self.fx.ws, args).output().expect("run cairn");
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    /// A recorded argument with its folder and random suffix filled in.
    fn unmasked(&self, arg: &str) -> String {
        let arg = with_folder(arg, &self.dir());
        let Some(prefix) = arg.strip_suffix("<ID>") else {
            return arg;
        };
        let (folder, name) = prefix.rsplit_once('/').expect("id with a folder");
        let found = files_below(&self.knowledge.join(folder))
            .into_iter()
            .find(|file| file.starts_with(name))
            .unwrap_or_else(|| panic!("no entry for {arg}"));
        format!("{folder}/{}", found.trim_end_matches(".md"))
    }

    /// Run one recorded command line from `cwd` and answer in the recording's shape.
    fn case(&self, cwd: &Path, recorded: &Value) -> Value {
        let args: Vec<String> = items(&recorded["args"])
            .iter()
            .map(|arg| self.unmasked(arg.as_str().expect("argument")))
            .collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.command(cwd, &args).output().expect("run cairn");
        let stdout = self.mask.apply(&String::from_utf8_lossy(&out.stdout));
        let mut answer = json!({
            "args": recorded["args"],
            "exit": out.status.code(),
            "stderr": self.mask.apply(&String::from_utf8_lossy(&out.stderr)),
        });
        match serde_json::from_str::<Value>(&stdout) {
            Ok(parsed) => answer["json"] = parsed,
            Err(_) => answer["stdout"] = Value::String(stdout),
        }
        answer
    }

    /// Every file below `folder` with its masked content, locks and logs left out.
    fn snapshot(&self, folder: &Path) -> Vec<Value> {
        let mut found: Vec<(String, String)> = files_below(folder)
            .into_iter()
            .filter(|rel| !rel.ends_with(".okf.lock") && !rel.ends_with("log.md"))
            .map(|rel| {
                let text = std::fs::read(folder.join(&rel)).expect("file");
                let path = self.mask.apply(&rel).trim_end().to_string();
                (path, self.mask.apply(&String::from_utf8_lossy(&text)))
            })
            .collect();
        found.sort();
        found
            .into_iter()
            .map(|(path, content)| json!({"path": path, "content": content}))
            .collect()
    }

    fn serve(&self, flags: &[&str]) -> (Served, mcp::McpClient) {
        let free = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address: SocketAddr = free.local_addr().expect("address");
        drop(free);
        let port = address.port().to_string();
        let mut args = vec!["serve", "run", "--db", &self.db, "--port", &port];
        args.extend_from_slice(flags);
        let mut command = self.command(&self.fx.ws, &args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let mut server = Served {
            process: command.spawn().expect("start the server"),
        };
        let started = Instant::now();
        while mcp::http_request(address, "GET", "/healthz", &[], None).is_err() {
            let exited = server.process.try_wait().expect("server state");
            assert!(exited.is_none(), "the server exited: {exited:?}");
            assert!(started.elapsed() < Duration::from_secs(30), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        // The server makes its key when it starts.
        let key = std::fs::read_to_string(self.home.join("mcp-api-key")).expect("API key");
        let mut client = mcp::McpClient::keyed(address, key.trim()).expect("client");
        client.initialize();
        (server, client)
    }

    /// Make one recorded tool call and answer in the recording's shape.
    fn call(&self, client: &mut mcp::McpClient, tool: &str, arguments: &Value) -> Value {
        let reply = client.call_tool(tool, arguments.clone());
        let masked = self.mask.apply(&reply.to_string());
        let reply: Value = serde_json::from_str(&masked).expect("reply");
        let result = &reply["result"];
        let mut answer = json!({
            "tool": tool,
            "arguments": arguments,
            "result": result["content"][0]["text"],
            "isError": result["isError"],
        });
        if !result["structuredContent"].is_null() {
            answer["structured"] = result["structuredContent"].clone();
        }
        answer
    }

    /// The status and `<main>` element, or JSON, of each recorded dashboard address.
    fn pages(&self, recorded: &[&Value]) -> Vec<Value> {
        let args = ["dashboard", "--db", &self.db, "--port", "0"];
        let mut command = self.command(&self.fx.ws, &args);
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut dashboard = Served {
            process: command.spawn().expect("start the dashboard"),
        };
        let mut stdout = BufReader::new(dashboard.process.stdout.take().expect("stdout"));
        let mut banner = String::new();
        stdout.read_line(&mut banner).expect("banner");
        let address: SocketAddr = banner
            .split_once("http://")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|address| address.trim_end_matches('/').parse().ok())
            .unwrap_or_else(|| panic!("no address in {banner:?}"));
        recorded
            .iter()
            .map(|page| {
                let path = page["path"].as_str().expect("path");
                let response = mcp::http_request(address, "GET", path, &[], None).expect("page");
                let body = &response.body;
                // Whole lines from `<main` to `</main>`, as the recording cuts them.
                let main = match (body.find("<main"), body.find("</main>")) {
                    (Some(start), Some(end)) => {
                        let start = body[..start].rfind('\n').map_or(0, |at| at + 1);
                        let end = body[end..].find('\n').map_or(body.len(), |at| end + at + 1);
                        &body[start..end]
                    }
                    _ => body.as_str(),
                };
                let main = self.mask.apply(&main.replace("&#x2f;", "/"));
                let mut answer = json!({"path": path, "status": response.status()});
                match serde_json::from_str::<Value>(&main) {
                    Ok(parsed) => answer["json"] = parsed,
                    Err(_) => answer["main"] = Value::String(main),
                }
                answer
            })
            .collect()
    }
}

/// What the Baseline recorded for one call or written file set, next to this build's.
struct Answered {
    file: &'static str,
    recorded: Value,
    now: Value,
}

fn answered(file: &'static str, recorded: &Value, now: Value) -> Answered {
    Answered {
        file,
        recorded: recorded.clone(),
        now,
    }
}

/// Run the command lines of one answer file in their recorded order.
fn replay_cases(ws: &Workspace, file: &'static str, cases: &Value) -> Vec<Answered> {
    let mut cwd = ws.fx.ws.clone();
    items(cases)
        .iter()
        .map(|case| {
            if case["args"][0] == "blast" && cwd == ws.fx.ws {
                cwd = ws.change_project();
            }
            answered(file, case, ws.case(&cwd, case))
        })
        .collect()
}

impl Workspace {
    /// Commit the project and edit two files, as the recording did before `blast`.
    fn change_project(&self) -> PathBuf {
        let repo = self.fx.ws.join("repo");
        std::fs::remove_dir_all(repo.join(".git")).expect("repository marker");
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .env("HOME", &self.home)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env("GIT_AUTHOR_NAME", "fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
                .output()
                .expect("run git");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "fixture"]);
        let edit = |file: &str, change: &dyn Fn(String) -> String| {
            let text = std::fs::read_to_string(repo.join(file)).expect("source");
            std::fs::write(repo.join(file), change(text)).expect("source");
        };
        edit("shop/payments.py", &|text| {
            text + "\n\ndef audit_refund(order):\n    return refund_card(order)\n"
        });
        edit("shop/stock.py", &|text| {
            text.replace(
                r#"restock(line["sku"], line["count"])"#,
                r#"restock(line["sku"], -line["count"])"#,
            )
        });
        self.succeed(&["sync", "--workspace", &self.dir()]);
        repo
    }
}

fn written_files(before: &[Value], after: &[Value]) -> Value {
    let written: Vec<&Value> = after.iter().filter(|file| !before.contains(file)).collect();
    let removed: Vec<&Value> = before
        .iter()
        .map(|file| &file["path"])
        .filter(|path| after.iter().all(|file| file["path"] != **path))
        .collect();
    json!({"written": written, "removed": removed})
}

/// The command lines whose kept rows change the knowledge folder, with the files they change.
fn replay_writing(file: &'static str) -> Vec<Answered> {
    let recorded = answers(file);
    let ws = Workspace::recorded(&format!("kept-{}", file.trim_end_matches(".json")), false);
    let before = ws.snapshot(&ws.knowledge);
    let mut found = replay_cases(&ws, file, &recorded["cases"]);
    let after = ws.snapshot(&ws.knowledge);
    found.push(answered(
        file,
        &recorded["files"],
        written_files(&before, &after),
    ));
    found
}

fn replay_commands() -> Vec<Answered> {
    let mut found = Vec::new();
    for file in ["graph.json", "search.json", "checks.json", "collision.json"] {
        let ws = Workspace::recorded("kept-commands", false);
        found.extend(replay_cases(&ws, file, &answers(file)));
    }
    found
}

fn replay_stories() -> Vec<Answered> {
    let recorded = answers("stories.json");
    let ws = Workspace::recorded("kept-stories", false);
    let mut found = replay_cases(&ws, "stories.json", &recorded["cases"]);
    let skills = ws.snapshot(&ws.fx.ws.join(".agents/skills"));
    found.push(answered(
        "stories.json",
        &recorded["flow_skills"],
        Value::Array(skills),
    ));
    found.push(answered(
        "stories.json",
        &recorded["knowledge"],
        Value::Array(ws.snapshot(&ws.knowledge)),
    ));
    found
}

/// Importing, showing and removing documents over an empty knowledge folder.
fn replay_documents() -> Vec<Answered> {
    let file = "documents.json";
    let recorded = answers(file);
    let ws = Workspace::empty("kept-documents");
    ws.succeed(&["index", "--workspace", &ws.dir()]);
    let mut found = Vec::new();
    let mut imported = Vec::new();
    for case in items(&recorded["cases"]) {
        if case["args"][1] == "remove" {
            imported = ws.snapshot(&ws.knowledge);
        }
        found.push(answered(file, case, ws.case(&ws.fx.ws, case)));
    }
    let removed = written_files(&imported, &ws.snapshot(&ws.knowledge));
    found.push(answered(file, &recorded["after_remove"], removed));
    found.push(answered(
        file,
        &recorded["imported"],
        Value::Array(imported),
    ));
    found
}

fn replay_tools() -> Vec<Answered> {
    let file = "mcp.json";
    let recorded = answers(file);
    let ws = Workspace::recorded("kept-tools", false);
    let (_server, mut client) = ws.serve(&[]);
    items(&recorded["calls"])
        .iter()
        .map(|call| {
            let tool = call["tool"].as_str().expect("tool");
            answered(file, call, ws.call(&mut client, tool, &call["arguments"]))
        })
        .collect()
}

/// The dashboard pages whose address passes `wanted`, over the recorded two setups.
fn replay_dashboard(wanted: fn(&str) -> bool) -> Vec<Answered> {
    let file = "dashboard.json";
    let mut found = Vec::new();
    for setup in items(&answers(file)) {
        let full = setup["setup"] == "full";
        let ws = Workspace::recorded("kept-dashboard", full);
        if !full {
            // The usage events behind the history and token answers.
            let (_server, mut client) = ws.serve(&[]);
            ws.call(
                &mut client,
                "find_definition",
                &json!({"name": "refund_card"}),
            );
            ws.call(&mut client, "search", &json!({"query": "refund"}));
        }
        let pages: Vec<&Value> = items(&setup["pages"])
            .iter()
            .filter(|page| wanted(page["path"].as_str().expect("path")))
            .collect();
        let now = ws.pages(&pages);
        found.extend(
            pages
                .into_iter()
                .zip(now)
                .map(|(page, now)| answered(file, page, now)),
        );
    }
    found
}

/// The JSON reports over a store with recorded tool use.
fn replay_reports() -> Vec<Answered> {
    let file = "reports.json";
    let ws = Workspace::recorded("kept-report-keys", false);
    {
        let (_server, mut client) = ws.serve(&[]);
        ws.call(
            &mut client,
            "find_definition",
            &json!({"name": "refund_card"}),
        );
        ws.call(&mut client, "search", &json!({"query": "refund"}));
    }
    let setups = answers(file);
    let usage = items(&setups)
        .iter()
        .find(|setup| setup["setup"] == "usage")
        .expect("usage setup");
    items(&usage["cases"])
        .iter()
        .filter(|case| case.get("json").is_some())
        .map(|case| answered(file, case, ws.case(&ws.fx.ws, case)))
        .collect()
}

/// The workflow tool over the folder with its leftover guide, and the refused writes.
fn replay_generate_flow() -> Vec<Answered> {
    let file = "generate-flow.json";
    let recorded = answers(file);
    let ws = Workspace::recorded("kept-generate-flow", true);
    let replay = |flags: &[&str], calls: &Value| {
        let (_server, mut client) = ws.serve(flags);
        items(calls)
            .iter()
            .map(|call| {
                let tool = call["tool"].as_str().expect("tool");
                answered(file, call, ws.call(&mut client, tool, &call["arguments"]))
            })
            .collect::<Vec<_>>()
    };
    let mut found = replay(&[], &recorded["calls"]);
    found.extend(replay(&["--read-only"], &recorded["read_only"]));
    found
}

/// Turn a recorded answer into what another requirement makes of it.
fn expected(file: &str, mut recorded: Value) -> Value {
    let reword = |text: &mut Value, from: &str, to: &str| {
        if let Some(old) = text.as_str().filter(|old| old.contains(from)) {
            *text = Value::String(old.replace(from, to));
        }
    };
    match file {
        // No answer names the removed `fuzzy` parameter.
        "mcp.json" => {
            let gone = "retry fuzzy=True before concluding unused.";
            let now = "run callers to see name matches before concluding unused.";
            reword(&mut recorded["result"], gone, now);
            if let Some(text) = recorded.pointer_mut("/structured/result") {
                reword(text, gone, now);
            }
        }
        // The one "Documents" crumb stands where the wiki and its document list were.
        "dashboard.json" => reword(
            &mut recorded["main"],
            "<a href=\"/wiki\">Wiki</a> /\n    ",
            "",
        ),
        _ => {}
    }
    recorded
}

/// A new promotion writes a knowledge document where the Baseline wrote a compass entry: check
/// the document, then leave both files and the printed id out of the comparison.
fn set_promotion_aside(expected: &mut Value, now: &mut Value) {
    const OLD: &str = "compass/promoted-order-numbers-are-never-reused-<ID>";
    const NEW: &str = "knowledge/decision/order-numbers-are-never-reused";
    if let Some(printed) = expected.get_mut("stdout")
        && *printed == format!("Promoted to {OLD}\n")
    {
        *printed = Value::String(format!("Promoted to {NEW}\n"));
    }
    let take = |files: &mut Value, id: &str| {
        let written = files.get_mut("written")?.as_array_mut()?;
        let path = format!("{id}.md");
        let at = written.iter().position(|file| file["path"] == path)?;
        Some(written.remove(at))
    };
    if let Some(old) = take(expected, OLD) {
        let new = take(now, NEW).expect("the promoted document");
        let text = |file: &Value| file["content"].as_str().expect("content").to_string();
        let (old, new) = (text(&old), text(&new));
        let body = old.rsplit("\n---\n").next().expect("body").trim();
        assert!(new.contains("type: Knowledge-decision\n"), "{new}");
        assert!(new.contains(body), "{new}");
    }
}

/// The id a promoted memory has in the recorded folder.
fn recorded_promotion(ws: &Workspace) -> String {
    ws.unmasked("compass/promoted-promotion-recorded-here-<ID>")
}

#[test]
fn kept_commands_answer_as_recorded_from_the_baseline() {
    let mut found = replay_commands();
    found.extend(replay_stories());
    found.extend(replay_documents());
    found.extend(replay_writing("knowledge.json"));
    found.extend(replay_writing("memory.json"));
    found.extend(replay_tools());
    found.extend(replay_dashboard(|path| path.starts_with("/documents/")));

    let differs: Vec<String> = found
        .into_iter()
        .filter_map(|mut answer| {
            let mut expected = expected(answer.file, answer.recorded);
            if answer.file == "memory.json" {
                set_promotion_aside(&mut expected, &mut answer.now);
            }
            (answer.now != expected).then(|| {
                format!(
                    "{}\n recorded {expected:#}\n now      {:#}",
                    answer.file, answer.now
                )
            })
        })
        .collect();
    assert!(differs.is_empty(), "{}", differs.join("\n\n"));

    // A memory promoted by the Baseline stays an entry at its id that no search finds.
    let ws = Workspace::recorded("kept-promoted", false);
    let id = recorded_promotion(&ws);
    let stdout = |args: &[&str]| {
        let out = ws.command(&ws.fx.ws, args).output().expect("run cairn");
        String::from_utf8(out.stdout).expect("text")
    };
    let impact = stdout(&["impact", "refund_card"]);
    let knowledge = impact.split_once("Knowledge (");
    assert!(
        knowledge.is_some_and(|(_, part)| part.contains(&id)),
        "{impact}"
    );
    for scope in ["all", "docs", "memory"] {
        let args = ["search", "Promotion recorded here", "--scope", scope];
        let hits = stdout(&args);
        assert!(!hits.contains(&id), "{scope}: {hits}");
    }
    let file = ws.knowledge.join(format!("{id}.md"));
    assert!(file.is_file(), "{id}");
    ws.succeed(&["memory", "forget", &id]);
    assert!(!file.exists(), "{id}");
}

/// Every key of a JSON value as a dotted path, list positions as `[]`.
fn key_paths(value: &Value, at: &str, found: &mut BTreeSet<String>) {
    let below: Vec<(&str, &Value)> = match value {
        Value::Object(map) => map.iter().map(|(key, item)| (key.as_str(), item)).collect(),
        Value::Array(list) => list.iter().map(|item| ("[]", item)).collect(),
        _ => Vec::new(),
    };
    for (key, item) in below {
        let path = match at {
            "" => key.to_string(),
            _ => format!("{at}.{key}"),
        };
        key_paths(item, &path, found);
        found.insert(path);
    }
}

/// The file and call a recorded key list belongs to, as `keys.json` names them.
fn call_of(file: &str, recorded: &Value) -> String {
    let call = if let Some(args) = recorded["args"].as_array() {
        let words: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
        words.join(" ")
    } else if let Some(tool) = recorded["tool"].as_str() {
        format!("{tool} {}", recorded["arguments"])
    } else {
        recorded["path"].as_str().unwrap_or_default().to_string()
    };
    format!("{file}: {call}")
}

#[test]
fn no_json_key_is_lost() {
    let mut found = replay_commands();
    found.extend(replay_stories());
    found.extend(replay_writing("knowledge.json"));
    found.extend(replay_tools());
    found.extend(replay_generate_flow());
    found.extend(replay_reports());
    found.extend(replay_dashboard(|path| {
        path != "/wiki" && !path.starts_with("/documents/")
    }));

    let mut now: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for answer in &found {
        let json = match answer.now.get("structured") {
            Some(structured) => Some(structured),
            None => answer.now.get("json"),
        };
        if let Some(json) = json {
            let keys = now
                .entry(call_of(answer.file, &answer.recorded))
                .or_default();
            key_paths(json, "", keys);
        }
    }

    let recorded = answers("keys.json");
    let mut lost = Vec::new();
    for case in items(&recorded) {
        let file = case["file"].as_str().expect("file");
        let call = case["call"].as_str().expect("call");
        let call = format!("{file}: {call}");
        let Some(keys) = now.get(&call) else {
            // An answer without a key has nothing to lose.
            if !items(&case["keys"]).is_empty() {
                lost.push(format!("{call}: no JSON answer"));
            }
            continue;
        };
        for key in items(&case["keys"]) {
            let key = key.as_str().expect("key");
            let removed =
                call.contains("/editor/file") && (key == "compass" || key.starts_with("compass."));
            if !removed && !keys.contains(key) {
                lost.push(format!("{call}: {key}"));
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}
