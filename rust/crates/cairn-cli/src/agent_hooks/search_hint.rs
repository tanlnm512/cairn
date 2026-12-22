//! PreToolUse hint for Grep and Glob: names the cairn call that answers a symbol or business-phrase search.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use cairn_query::tools_flow::translate;
use cairn_query::tools_km::Bundle;
use serde_json::{Map, Value, json};

/// Wall-clock cap on classifying and checking the store; past it the hook stays silent.
const BUDGET: Duration = Duration::from_millis(120);
const STORE_BUSY: Duration = Duration::from_millis(30);
const MIN_NAME_CHARS: usize = 3;
const MAX_PHRASE_WORDS: usize = 12;
const MIN_PHRASE_WORDS: usize = 2;
const MIN_CONTENT_WORDS: usize = 2;
const MIN_CONTENT_CHARS: usize = 3;
const PHRASE_ECHO_CHARS: usize = 80;

/// Words of a code search ("fn main", "class Foo") rather than a behavior question.
const CODE_WORDS: [&str; 24] = [
    "fn",
    "pub",
    "let",
    "const",
    "class",
    "def",
    "function",
    "return",
    "import",
    "from",
    "async",
    "await",
    "struct",
    "impl",
    "enum",
    "trait",
    "type",
    "interface",
    "export",
    "public",
    "private",
    "static",
    "var",
    "use",
];

const FILLER_WORDS: [&str; 18] = [
    "the", "and", "for", "with", "that", "this", "are", "not", "can", "has", "have", "was", "were",
    "will", "into", "when", "then", "all",
];

#[derive(Debug, PartialEq)]
pub(super) enum Search {
    Symbol(String),
    Phrase(String),
}

/// The `additionalContext` text for a Grep/Glob payload; None when no cairn call would beat the search.
pub(super) fn hint_for(
    data: &Map<String, Value>,
    db: PathBuf,
    knowledge: PathBuf,
) -> Option<String> {
    let tool = data.get("tool_name").and_then(Value::as_str)?;
    let pattern = data
        .get("tool_input")
        .and_then(|input| input.get("pattern"))
        .and_then(Value::as_str)?;
    let search = classify(tool, pattern);
    let words = (tool == "Grep").then(|| strip_regex_edges(pattern).to_string());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let hint = words
            .and_then(|words| term_hint(&words, &db, &knowledge))
            .or_else(|| confirmed_hint(&search?, &db));
        let _ = sender.send(hint);
    });
    receiver.recv_timeout(BUDGET).ok().flatten()
}

/// The hook's stdout: a PreToolUse payload that adds context and never decides permission.
pub(super) fn hook_output(context: &str) -> String {
    json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "additionalContext": context,
    }})
    .to_string()
}

fn confirmed_hint(search: &Search, db: &Path) -> Option<String> {
    match search {
        Search::Symbol(name) => symbol_indexed(db, name).then(|| symbol_hint(name)),
        Search::Phrase(text) => Some(phrase_hint(text)),
    }
}

/// The code's word for a business word being searched for.
fn term_hint(words: &str, db: &Path, knowledge: &Path) -> Option<String> {
    let bundle = Bundle::new(knowledge);
    let conn = cairn_store::conn::open_read_only(db).ok()?;
    let _ = conn.busy_timeout(STORE_BUSY);
    let translation = translate(&conn, &bundle, words)?;
    Some(format!(
        "cairn: {} in this code. `cairn search \"{words}\"` (MCP: search, explore) already \
         reads it that way; a literal grep needs the code word.",
        translation.line()
    ))
}

fn symbol_hint(name: &str) -> String {
    format!(
        "cairn: `{name}` is an indexed symbol. `cairn def {name}` gives file:line; \
         `cairn callers {name}` / `cairn impact {name}` show usage and blast radius \
         (MCP: find_definition, get_callers, explore). Keep grep for literal text."
    )
}

fn phrase_hint(text: &str) -> String {
    let echo: String = text.chars().take(PHRASE_ECHO_CHARS).collect();
    format!(
        "cairn: this reads like a behavior question. `cairn story \"{echo}\"` returns the \
         implementing flow with file:line steps and acceptance-criteria gaps; \
         `cairn search \"{echo}\"` (MCP: search) ranks code, docs and memory together; \
         MCP explore gathers context. Keep grep for literal text."
    )
}

fn symbol_indexed(db: &Path, name: &str) -> bool {
    let last = name.rsplit([':', '.']).next().unwrap_or(name);
    let Ok(conn) = cairn_store::conn::open_read_only(db) else {
        return false;
    };
    let _ = conn.busy_timeout(STORE_BUSY);
    conn.query_row(
        "SELECT 1 FROM symbols WHERE name = ?1 LIMIT 1",
        [last],
        |_| Ok(()),
    )
    .is_ok()
}

pub(super) fn classify(tool: &str, pattern: &str) -> Option<Search> {
    match tool {
        "Grep" => {
            let bare = strip_regex_edges(pattern);
            symbol_name(bare)
                .map(Search::Symbol)
                .or_else(|| phrase(bare).map(Search::Phrase))
        }
        "Glob" => glob_stem(pattern).and_then(symbol_name).map(Search::Symbol),
        _ => None,
    }
}

fn strip_regex_edges(pattern: &str) -> &str {
    let s = pattern.trim().trim_start_matches('^');
    let s = s.strip_prefix("\\b").unwrap_or(s);
    let s = s.trim_end_matches('$');
    let s = s.strip_suffix("\\b").unwrap_or(s);
    s.strip_suffix("\\(")
        .or_else(|| s.strip_suffix('('))
        .unwrap_or(s)
}

/// The file stem of a glob's last segment when it holds no wildcard inside the name.
fn glob_stem(pattern: &str) -> Option<&str> {
    let last = pattern.rsplit('/').next()?;
    let stem = last.split('.').next()?;
    Some(stem.trim_matches(['*', '?', '[', ']', '{', '}', '!']))
}

/// A possibly qualified identifier whose last segment is shaped like a code name.
fn symbol_name(text: &str) -> Option<String> {
    let segments: Vec<&str> = text.split("::").flat_map(|part| part.split('.')).collect();
    if segments.iter().any(|segment| !is_identifier(segment)) {
        return None;
    }
    let last = segments.last()?;
    code_shaped(last).then(|| text.to_string())
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// snake_case, camelCase or PascalCase; plain words, ALLCAPS markers and dunders are not.
fn code_shaped(name: &str) -> bool {
    if name.len() < MIN_NAME_CHARS || (name.starts_with("__") && name.ends_with("__")) {
        return false;
    }
    let inner_underscore = name.trim_matches('_').contains('_');
    let has_lower = name.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = name.chars().any(|c| c.is_ascii_uppercase());
    inner_underscore || (has_lower && has_upper)
}

/// Two or more plain words that read as a feature description, not code.
fn phrase(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let plain = words.iter().all(|w| {
        w.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '\''))
    });
    if !plain || !(MIN_PHRASE_WORDS..=MAX_PHRASE_WORDS).contains(&words.len()) {
        return None;
    }
    let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
    if lower.iter().any(|w| CODE_WORDS.contains(&w.as_str())) {
        return None;
    }
    let content = lower
        .iter()
        .filter(|w| w.len() >= MIN_CONTENT_CHARS && !FILLER_WORDS.contains(&w.as_str()))
        .count();
    (content >= MIN_CONTENT_WORDS).then(|| words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(name: &str) -> Option<Search> {
        Some(Search::Symbol(name.to_string()))
    }

    #[test]
    fn grep_patterns_split_into_symbols_phrases_and_noise() {
        let cases = [
            ("Grep", "buildGraph", symbol("buildGraph")),
            ("Grep", r"\bbuild_graph\b", symbol("build_graph")),
            ("Grep", "^UserService$", symbol("UserService")),
            ("Grep", r"run_cairn\(", symbol("run_cairn")),
            (
                "Grep",
                "agent_hooks::run_cairn",
                symbol("agent_hooks::run_cairn"),
            ),
            (
                "Grep",
                "delete article author check",
                Some(Search::Phrase("delete article author check".into())),
            ),
            ("Grep", "TODO", None),
            ("Grep", "login", None),
            ("Grep", "__init__", None),
            ("Grep", "fn main", None),
            ("Grep", "the end", None),
            ("Grep", r"foo.*bar\s+baz", None),
            ("Grep", "", None),
            ("Glob", "**/UserService*.ts", symbol("UserService")),
            ("Glob", "src/**/user_service.py", symbol("user_service")),
            ("Glob", "**/*.rs", None),
            ("Glob", "src/**", None),
            ("Read", "buildGraph", None),
        ];
        for (tool, pattern, expected) in cases {
            assert_eq!(classify(tool, pattern), expected, "{tool} {pattern:?}");
        }
    }

    #[test]
    fn output_adds_context_and_never_decides_permission() {
        let out: Value = serde_json::from_str(&hook_output("use cairn")).expect("json");
        let specific = &out["hookSpecificOutput"];
        assert_eq!(specific["hookEventName"], "PreToolUse");
        assert_eq!(specific["additionalContext"], "use cairn");
        assert!(specific.get("permissionDecision").is_none(), "{out}");
    }
}
