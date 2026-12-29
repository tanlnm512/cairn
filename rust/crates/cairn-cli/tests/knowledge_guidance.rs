//! The help, the docs, the agent tools and the installed agent files describe the links of entries.

mod common;

use std::path::Path;

use common::{Fixture, run_cairn};
use regex::Regex;

/// One shipped text: where it comes from, and what it says.
type Text = (String, String);

const HELP_LINES: [(&str, &str); 4] = [
    ("import", "Import documents: markdown, PDF and DOCX"),
    (
        "related",
        "List what an entry is linked to: entries and code",
    ),
    (
        "suggest",
        "List likely unlinked entries for an agent, or store its suggestions",
    ),
    ("review", "List suggested links, or accept and drop them"),
];

const COMMANDS: [&str; 4] = [
    "cairn knowledge import",
    "cairn knowledge related",
    "cairn knowledge suggest",
    "cairn knowledge review",
];

/// Lower case with every run of white space as one blank, so that wrapping does not matter.
fn flat(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

fn read(path: &Path) -> Text {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (path.display().to_string(), text)
}

/// The files directly in `dir` with one of `extensions`.
fn texts_in(dir: &Path, extensions: &[&str]) -> Vec<Text> {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut texts = Vec::new();
    for entry in entries {
        let path = entry.expect("folder entry").path();
        let wanted = path
            .extension()
            .is_some_and(|found| extensions.iter().any(|extension| found == *extension));
        if wanted && path.is_file() {
            texts.push(read(&path));
        }
    }
    assert!(!texts.is_empty(), "no text in {}", dir.display());
    texts
}

fn missing(what: &str, text: &str, words: &[&str]) -> Option<String> {
    let text = flat(text);
    let absent: Vec<_> = words
        .iter()
        .filter(|word| !text.contains(&word.to_lowercase()))
        .collect();
    (!absent.is_empty()).then(|| format!("{what} does not say {absent:?}"))
}

/// The help of `knowledge` and of each command whose behavior the links change.
fn help_texts(fx: &Fixture, problems: &mut Vec<String>) -> Vec<Text> {
    let knowledge = fx.ws.join("knowledge");
    let env = [
        ("COLUMNS", "1000".as_ref()),
        ("CAIRN_KNOWLEDGE", knowledge.as_os_str()),
    ];
    let help = |command: &[&str]| {
        let args = [&["knowledge"], command, &["--help"]].concat();
        let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
        assert!(run.ok(), "{args:?}: {}", run.report());
        (args.join(" "), run.stdout)
    };

    let mut texts = vec![help(&[])];
    for (command, line) in HELP_LINES {
        let (name, text) = help(&[command]);
        if text.lines().next() != Some(line) {
            problems.push(format!("{name} does not start with {line:?}: {text}"));
        }
        let listed = format!("{command} {line}");
        problems.extend(missing("knowledge --help", &texts[0].1, &[&listed]));
        texts.push((name, text));
    }
    for command in ["rebuild", "islands", "ingest"] {
        texts.push(help(&[command]));
    }
    texts
}

fn repository_texts(problems: &mut Vec<String>) -> Vec<Text> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let described: [(&str, &[&str]); 6] = [
        ("README.md", &["**Knowledge**"]),
        (
            "docs/cli-reference.md",
            &[
                "cairn knowledge suggest --from",
                "cairn knowledge review --accept",
                "### Knowledge in `impact` and `explore`",
            ],
        ),
        (
            "docs/mcp-tools.md",
            &[
                "=== Knowledge (N) ===",
                "cairn knowledge related",
                "[`suggest` and `review`]",
            ],
        ),
        ("docs/indexing.md", &["#the-knowledge-graph"]),
        (
            "docs/architecture.md",
            &["#the-knowledge-graph", "knowledge_code_links"],
        ),
        ("docs/architecture-diagrams.md", &["knowledge_code_links"]),
    ];
    for (file, words) in described {
        let (_, text) = read(&root.join(file));
        problems.extend(missing(file, &text, words));
        if matches!(file, "README.md" | "docs/cli-reference.md") {
            problems.extend(missing(file, &text, &COMMANDS));
        }
    }

    // Decision records, the module inventory and the flow registry are not product texts.
    let mut texts = vec![read(&root.join("README.md"))];
    texts.extend(texts_in(&root.join("docs"), &["md"]));
    texts.extend(texts_in(&root.join("docs/diagrams"), &["html", "svg"]));
    texts
}

fn tool_texts(problems: &mut Vec<String>) -> Vec<Text> {
    let catalog = cairn_daemon::tools::catalog();
    let described: [(&str, &[&str]); 2] = [
        ("explore", &["linked documents and decisions"]),
        (
            "impact_analysis",
            &[
                "Knowledge section",
                "documents and decisions linked to the symbol or its file",
            ],
        ),
    ];
    for (name, words) in described {
        let tool = catalog.iter().find(|tool| tool.name == name);
        let text = tool.and_then(|tool| tool.description.as_deref());
        problems.extend(missing(
            &format!("MCP tool {name}"),
            text.unwrap_or_default(),
            words,
        ));
    }
    catalog
        .iter()
        .filter_map(|tool| {
            let text = tool.description.as_deref()?;
            Some((format!("MCP tool {}", tool.name), text.to_string()))
        })
        .collect()
}

/// The files an installation into an empty home leaves for Claude and Cursor.
fn installed_agent_texts(fx: &Fixture, problems: &mut Vec<String>) -> Vec<Text> {
    let workspace = fx.ws.join("agent-workspace");
    let no_programs = fx.ws.join("no-programs");
    // A registered daemon on a closed port, so the install probes no running one.
    let agents = fx.home.join("Library/LaunchAgents");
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
    let knowledge = fx.ws.join("knowledge");
    // No client program on PATH, so every registration is a file cairn writes itself.
    let env = [
        ("PATH", no_programs.as_os_str()),
        ("CAIRN_KNOWLEDGE", knowledge.as_os_str()),
    ];
    let args = [
        "install-agents",
        "--scope",
        "workspace",
        "--workspace",
        root,
        "--client",
        "claude",
        "--client",
        "cursor",
    ];
    let run = run_cairn(&fx.home, Some(&workspace), &env, &args, None);
    assert!(run.ok(), "{}", run.report());

    let suggesting: &[&str] = &[
        "cairn knowledge suggest",
        "--from FILE",
        "cairn knowledge review",
        "under `Knowledge`",
    ];
    let described: [(&str, &[&str]); 6] = [
        ("CLAUDE.md", suggesting),
        (".cursor/rules/cairn.mdc", suggesting),
        (".claude/skills/cairn/SKILL.md", suggesting),
        (".claude/skills/cairn/SKILL.md", &COMMANDS),
        (".claude/skills/cairn/references/cli-fallback.md", &COMMANDS),
        (".claude/commands/cairn-prep.md", &["`Knowledge` part"]),
    ];
    let user_decides =
        Regex::new(r"only the user decides what .{0,40}accept.{0,12}drop").expect("pattern");
    for (file, words) in described {
        let (_, text) = read(&workspace.join(file));
        problems.extend(missing(file, &text, words));
        if words == suggesting && !user_decides.is_match(&flat(&text)) {
            problems.push(format!("{file} does not leave the decision to the user"));
        }
    }

    let skill = workspace.join(".claude/skills/cairn");
    let mut texts = vec![read(&workspace.join("CLAUDE.md"))];
    for folder in [
        skill.clone(),
        skill.join("references"),
        workspace.join(".claude/commands"),
        workspace.join(".claude/agents"),
        workspace.join(".cursor/rules"),
        workspace.join(".cursor/subagents"),
    ] {
        texts.extend(texts_in(&folder, &["md", "mdc", "json"]));
    }
    texts
}

/// Sentences that still offer links from shared tags or newly queued link tasks.
fn stale_claims(texts: &[Text]) -> Vec<String> {
    let claims = [
        (
            "shared tags make links",
            r"\bshar(e|es|ed|ing)\b.{0,20}\btags?\b|\btags?\b.{0,20}\bshar(e|es|ed|ing)\b",
            r"\b(no|not|never)\b",
        ),
        (
            "there are derived links",
            r"\bderived\b`? (edges?|links?)\b",
            r"\b(no|not|never|0 derived)\b",
        ),
        (
            "link tasks are queued",
            r"\bqueu(e|es|ed|ing)\b.{0,60}\bdoc-link\b|\bdoc-link\b.{0,60}\bqueu(e|es|ed|ing)\b",
            r"\b(no|not|never|already queued|still queued)\b",
        ),
    ];
    let pattern = |source| Regex::new(source).expect("claim pattern");
    let claims = claims.map(|(says, claim, unless)| (says, pattern(claim), pattern(unless)));
    let ends = pattern(r"[.;] |\|");
    let mut found = Vec::new();
    for (name, text) in texts {
        // A line of markup stands alone; prose is joined up to the next empty line.
        let markup = name.ends_with(".svg") || name.ends_with(".html");
        for block in text.split(if markup { "\n" } else { "\n\n" }) {
            let block = flat(block);
            for sentence in ends.split(&block) {
                for (says, claim, unless) in &claims {
                    if claim.is_match(sentence) && !unless.is_match(sentence) {
                        found.push(format!("{name} says {says}: {sentence}"));
                    }
                }
            }
        }
    }
    found
}

#[test]
fn help_docs_and_agent_files_describe_the_links() {
    let fx = Fixture::new("knowledge-guidance");
    let mut problems = Vec::new();
    let mut texts = help_texts(&fx, &mut problems);
    texts.extend(repository_texts(&mut problems));
    texts.extend(tool_texts(&mut problems));
    texts.extend(installed_agent_texts(&fx, &mut problems));
    problems.extend(stale_claims(&texts));
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
