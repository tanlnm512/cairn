//! Shipped texts promise word search for code and semantic search for documents and memories only.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use common::{Fixture, cairn_command, run_cairn};
use regex::Regex;
use serde_json::{Value, json};

/// A statement no shipped text may make, unless its sentence also matches \`unless\`.
struct Claim {
    says: &'static str,
    pattern: &'static str,
    unless: Option<&'static str>,
}

const CLAIMS: [Claim; 8] = [
    Claim {
        says: "there is a rerank stage",
        pattern: r"(?i)\bre-?rank(s|ed|er|ing)?\b|cross[- ]encoder|\brerank_(native|symbols)\b",
        unless: Some(r"(?i)memory re-?rank"),
    },
    Claim {
        says: "a setting without effect works",
        pattern: r"CAIRN_RERANK|CAIRN_FUSION|CAIRN_ANN_BACKEND|CAIRN_CHUNK_VARIANT|rerank_enabled",
        unless: Some(r"no effect|ignored"),
    },
    Claim {
        says: "a removed embed option works",
        pattern: r"--no-multivector|--build-index|(?i:multi-?vector\b)|\bembed\b[^|]*\s--limit\b",
        unless: None,
    },
    Claim {
        says: "there is a code vector index",
        pattern: r"\bvec0\b|\bvecmv|\bvec_<|\bANN\b|\bdense_symbols\b",
        unless: None,
    },
    Claim {
        says: "code has vectors",
        pattern: r"(?i)\b(symbol|code|chunk)[- ](embeddings?|vectors?)\b|\bembed(s|ded|ding)? (the |each )?((affected|changed) )?(symbols?|code)\b",
        unless: Some(
            r"(?i)\bdrop(s|ped|ping)?\b|\bunused\b|\bnever\b|\bany (stored )?code vectors\b|stay behind|not carried",
        ),
    },
    Claim {
        says: "code is found by meaning",
        pattern: r"(?i)code or docs vector|keyword and vectors fused|BM25 \+ [^|]*(vectors|bge)|semantic (seeds?|expansion|fallback|top-?\d|embedding index)|symbols? by (name or )?meaning|names and meaning",
        unless: None,
    },
    Claim {
        says: "code needs an embed run",
        pattern: r"(?i)awaiting embed|embed[_ ]debt|build the embedding index|embedding index over the (symbol|code)",
        unless: None,
    },
    Claim {
        says: "code search matches names only",
        pattern: r"(?i)matches symbol names, not",
        unless: None,
    },
];

/// One shipped text and where it comes from.
type Text = (String, String);

fn files_under(dir: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("folder entry").path();
        if path.is_dir() {
            files.extend(files_under(&path, extensions));
        } else if path
            .extension()
            .is_some_and(|ext| extensions.iter().any(|wanted| ext == *wanted))
        {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn read_texts(root: &Path, files: Vec<PathBuf>) -> Vec<Text> {
    files
        .into_iter()
        .map(|path| {
            let name = path.strip_prefix(root).unwrap_or(&path);
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            (name.display().to_string(), text)
        })
        .collect()
}

/// README, installer and docs; decision records and the module inventory are not product texts.
fn repository_texts() -> Vec<Text> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = vec![root.join("README.md"), root.join("scripts/install.sh")];
    let docs = files_under(&root.join("docs"), &["md", "html", "svg"]);
    files.extend(docs.into_iter().filter(|path| {
        !path.starts_with(root.join("docs/adr")) && !path.starts_with(root.join("docs/modules"))
    }));
    read_texts(&root, files)
}

/// \`--help\` of \`command\` and of every command below it.
fn help_texts(fx: &Fixture, command: &[&str], texts: &mut Vec<Text>) {
    let subcommand = Regex::new(r"(?m)^  ([a-z][a-z-]*)(?:  |$)").expect("pattern");
    let args = [command, &["--help"]].concat();
    let run = run_cairn(&fx.home, None, &[("COLUMNS", "1000")], &args, None);
    assert!(run.ok(), "{args:?}: {}", run.report());
    let listed = run.stdout.split("\nExamples:").next().unwrap_or_default();
    for found in subcommand.captures_iter(listed) {
        let name = found.get(1).expect("name").as_str();
        if name != "help" {
            help_texts(fx, &[command, &[name]].concat(), texts);
        }
    }
    texts.push((args.join(" "), run.stdout));
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The routing instructions and tool descriptions an agent receives.
fn agent_tool_texts(fx: &Fixture) -> Vec<Text> {
    fx.build();
    let free = TcpListener::bind("127.0.0.1:0").expect("free port");
    let addr: SocketAddr = free.local_addr().expect("address");
    drop(free);
    let port = addr.port().to_string();
    let args = ["serve", "run", "--db", &fx.db, "--port", &port];
    let mut command = cairn_command(&fx.home, Some(&fx.repo), &[] as &[(&str, &str)], &args);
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

    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {"name": "search-guidance", "version": "0"}
    }});
    let headers = [
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    let body = initialize.to_string();
    let reply = mcp::http_request(addr, "POST", "/mcp", &headers, Some(&body)).expect("initialize");
    let instructions = mcp::parse_messages(&reply.body)
        .iter()
        .find_map(|message| {
            message["result"]["instructions"]
                .as_str()
                .map(str::to_string)
        })
        .unwrap_or_else(|| panic!("no instructions in {}", reply.body));
    let mut texts = vec![("MCP instructions".to_string(), instructions)];

    let mut client = mcp::McpClient::connect(addr).expect("client");
    client.initialize();
    for tool in client.list_tools_raw() {
        let mut text = tool["description"].as_str().unwrap_or_default().to_string();
        let parameters = tool["inputSchema"]["properties"].as_object();
        for (name, schema) in parameters.into_iter().flatten() {
            if let Some(description) = schema.get("description").and_then(Value::as_str) {
                text.push_str(&format!("\n\n{name}: {description}"));
            }
        }
        let name = tool["name"].as_str().expect("tool name");
        texts.push((format!("MCP tool {name}"), text));
    }
    texts
}

/// Every text file \`install-agents\` leaves for all clients, globally and in a workspace.
fn installed_agent_texts(fx: &Fixture) -> Vec<Text> {
    let home = fx.ws.join("agent-home");
    let workspace = fx.ws.join("agent-workspace");
    let no_programs = fx.ws.join("no-programs");
    // A registered daemon on a closed port, so the install probes no running one.
    let agents = home.join("Library/LaunchAgents");
    for folder in [&agents, &workspace, &no_programs] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    std::fs::write(
        agents.join("dev.cairn.mcp.plist"),
        "<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
         <string>serve</string><string>run</string><string>--port</string><string>1</string>\
         </array></dict></plist>",
    )
    .expect("daemon registration");

    let root = workspace.to_str().expect("utf8 workspace");
    // No client program on PATH, so every registration is a file cairn writes itself.
    let env = [("PATH", no_programs.as_os_str())];
    // Claude registers globally only through its own program, so it installs into the workspace.
    let others = ["droid", "zcode", "cursor", "opencode", "kilo", "omp", "agy"];
    let installs = [
        ("global", &others[..]),
        ("workspace", &["claude"][..]),
        ("workspace", &others[..]),
    ];
    for (scope, clients) in installs {
        let mut args = vec!["install-agents", "--scope", scope, "--workspace", root];
        for client in clients {
            args.extend(["--client", client]);
        }
        let run = run_cairn(&home, Some(&workspace), &env, &args, None);
        assert!(run.ok(), "{}", run.report());
    }
    let extensions = ["md", "mdc", "json", "toml"];
    let mut texts = read_texts(&fx.ws, files_under(&home, &extensions));
    texts.extend(read_texts(&fx.ws, files_under(&workspace, &extensions)));
    texts
}

/// Paragraphs with wrapped lines joined; a table row, and a line of markup, stands alone.
fn paragraphs(name: &str, text: &str) -> Vec<String> {
    let by_line = name.ends_with(".svg") || name.ends_with(".html");
    let mut found = vec![String::new()];
    for line in text.lines().map(str::trim) {
        let alone = by_line || line.starts_with('|');
        if alone || line.is_empty() {
            found.push(String::new());
        }
        let last = found.last_mut().expect("paragraph");
        last.push_str(line);
        last.push(' ');
        if alone {
            found.push(String::new());
        }
    }
    found.retain(|paragraph| !paragraph.trim().is_empty());
    found
}

fn sentences(paragraph: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for piece in paragraph.split_inclusive(['.', ';']) {
        match found.last_mut() {
            // A dot inside a name or a number ends no sentence.
            Some(open) if !piece.starts_with(' ') => open.push_str(piece),
            _ => found.push(piece.to_string()),
        }
    }
    found
}

fn false_claims(texts: &[Text]) -> Vec<String> {
    let compile = |pattern| Regex::new(pattern).expect("claim pattern");
    let claims: Vec<_> = CLAIMS
        .iter()
        .map(|claim| {
            (
                claim.says,
                compile(claim.pattern),
                claim.unless.map(compile),
            )
        })
        .collect();
    let mut found = Vec::new();
    for (name, text) in texts {
        for paragraph in paragraphs(name, text) {
            for sentence in sentences(&paragraph) {
                for (says, pattern, unless) in &claims {
                    let excused = unless.as_ref().is_some_and(|u| u.is_match(&sentence));
                    if pattern.is_match(&sentence) && !excused {
                        found.push(format!("{name} says {says}: {}", sentence.trim()));
                    }
                }
            }
        }
    }
    found
}

fn text_of<'a>(texts: &'a [Text], name: &str) -> &'a str {
    let found = texts.iter().find(|(found, _)| found == name);
    &found.unwrap_or_else(|| panic!("no text {name}")).1
}

/// Every paragraph that offers \`semantic\` says whose it is.
fn semantic_without_its_corpus(texts: &[Text]) -> Vec<String> {
    let corpus = Regex::new(r"(?i)\bdoc(s|uments?)?\b|\bmemor|no semantic search|searches no code")
        .expect("pattern");
    let semantic = Regex::new(r"\bsemantic\b").expect("pattern");
    let values = Regex::new(r"\[possible values:[^\]]*\]").expect("pattern");
    let mut found = Vec::new();
    for (name, text) in texts {
        for paragraph in paragraphs(name, text) {
            let prose = values.replace_all(&paragraph, "");
            if semantic.is_match(&prose) && !corpus.is_match(&prose) {
                found.push(format!(
                    "{name} offers semantic for no corpus: {}",
                    prose.trim()
                ));
            }
        }
    }
    found
}

/// The help of one option: from its line to the next option.
fn option_help(help: &str, option: &str) -> String {
    let lines = help
        .lines()
        .skip_while(|line| !line.trim().starts_with(option));
    let next = Regex::new(r"^\s+(-\w, )?--[a-z]").expect("pattern");
    let mut block = String::new();
    for (index, line) in lines.enumerate() {
        if index > 0 && next.is_match(line) {
            break;
        }
        block.push_str(line.trim());
        block.push(' ');
    }
    assert!(!block.is_empty(), "no {option} in {help}");
    block
}

fn missing_words(what: &str, text: &str, words: &[&str]) -> Option<String> {
    let lower = text.to_lowercase();
    let missing: Vec<_> = words
        .iter()
        .filter(|word| !lower.contains(**word))
        .collect();
    (!missing.is_empty()).then(|| format!("{what} does not say {missing:?}: {}", text.trim()))
}

#[test]
fn no_shipped_text_promises_semantic_code_search() {
    let fx = Fixture::new("search-guidance");
    let mut help = Vec::new();
    help_texts(&fx, &[], &mut help);
    let tools = agent_tool_texts(&fx);
    let agent_files = installed_agent_texts(&fx);
    let repository = repository_texts();

    let mut problems = Vec::new();
    for texts in [&repository, &help, &tools, &agent_files] {
        problems.extend(false_claims(texts));
    }

    let search_help = text_of(&help, "search --help");
    let guidance: Vec<Text> = [
        &[("search --help".to_string(), search_help.to_string())][..],
        &tools,
        &agent_files,
    ]
    .concat();
    problems.extend(semantic_without_its_corpus(&guidance));

    let corpora = ["code", "word", "document", "memor"];
    let mode = option_help(search_help, "--mode");
    problems.extend(missing_words("search --help --mode", &mode, &corpora));
    let tool = text_of(&tools, "MCP tool search");
    problems.extend(missing_words("MCP tool search", tool, &corpora));
    let skill = agent_files
        .iter()
        .find(|(name, _)| name.ends_with("SKILL.md"))
        .expect("installed skill");
    let skill_words = ["word search", "documents and memories"];
    problems.extend(missing_words(&skill.0, &skill.1, &skill_words));

    let installer = text_of(&repository, "scripts/install.sh");
    let embed_steps: Vec<_> = installer
        .lines()
        .filter(|line| line.contains("cairn embed"))
        .collect();
    assert!(!embed_steps.is_empty(), "the installer names no embed step");
    for step in embed_steps {
        problems.extend(missing_words("the installer", step, &["optional"]));
    }

    let embed_help = text_of(&help, "embed --help");
    for option in ["--limit", "--no-multivector", "--build-index"] {
        if embed_help.contains(option) {
            problems.push(format!("embed --help offers {option}"));
        }
    }

    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
