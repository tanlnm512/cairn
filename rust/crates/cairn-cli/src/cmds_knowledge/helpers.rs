//! Shared helpers: store access, output formatting, agent spawning.

use super::memory::first_line;
use crate::cli_paths::db_path;
use crate::store_paths::resolve_store;
use cairn_query::textfmt::title_bool;
use cairn_query::tools_km::{self, Bundle, Concept};
use cairn_store::{conn as store_conn, schema as store_schema};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use yaml_rust2::Yaml;

pub(super) const MEMORY_TYPES: &[&str] = &["decision", "pattern", "mistake", "workaround"];

pub(super) fn cli_err(msg: &str) -> ExitCode {
    eprintln!("Error: {msg}");
    ExitCode::FAILURE
}

/// Usage-error rendering: usage line + hint + blank + Error, exit 2.
pub(super) fn usage_error(usage: &str, msg: &str) -> ExitCode {
    eprintln!("Usage: cairn {usage}");
    eprintln!("Try 'cairn {usage} --help' for help.");
    eprintln!();
    eprintln!("Error: {msg}");
    ExitCode::from(2)
}

/// Float text with a guaranteed fractional part ("0.62", "1.0").
pub(super) fn float_text(f: f64) -> String {
    let s = format!("{f}");
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
        s
    } else {
        format!("{s}.0")
    }
}

/// YAML scalar as `str()` renders it; None for null/composite.
pub(super) fn yaml_scalar_text(v: &Yaml) -> Option<String> {
    match v {
        Yaml::String(s) | Yaml::Real(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(title_bool(*b).to_string()),
        _ => None,
    }
}

pub(super) fn resolve_bundle(knowledge: &Path) -> Bundle {
    Bundle::new(knowledge)
}

/// The knowledge bundle for the knowledge group (CAIRN_KNOWLEDGE-aware).
pub(super) fn knowledge_bundle() -> Bundle {
    resolve_bundle(&resolve_store(None).knowledge)
}

/// The default knowledge bundle: `CAIRN_KNOWLEDGE`, else the `--db` sibling
/// `.knowledge`, else the resolved store's bundle.
pub(crate) fn knowledge_default_for(db: Option<&str>) -> PathBuf {
    let store = resolve_store(None);
    if std::env::var_os("CAIRN_KNOWLEDGE").is_some_and(|v| !v.is_empty()) {
        return store.knowledge;
    }
    match db {
        Some(_) => db_dir(&db_path(db)).join(".knowledge"),
        None => store.knowledge,
    }
}

/// The knowledge bundle for memory/compass: `--knowledge`, else the default rule.
pub(super) fn memory_bundle(knowledge: Option<&str>, db: Option<&str>) -> Bundle {
    resolve_bundle(&knowledge.map_or_else(|| knowledge_default_for(db), PathBuf::from))
}

/// A db path's directory; the current directory for a bare relative name.
pub(super) fn db_dir(db: &Path) -> &Path {
    db.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The effective db path once its directory exists.
pub(super) fn require_db_dir(db: Option<&str>) -> Result<PathBuf, ExitCode> {
    let path = db_path(db);
    match db_dir(&path).exists() {
        true => Ok(path),
        false => Err(cli_err(&format!(
            "store directory does not exist: {}. \
             Run `cairn init && cairn build` first.",
            db_dir(&path).display()
        ))),
    }
}

pub(super) fn open_db_writable(path: &Path) -> Result<Connection, rusqlite::Error> {
    store_schema::open_initialized(path)
}

pub(super) fn open_db_read_only(path: &Path) -> Result<Connection, rusqlite::Error> {
    store_conn::open_read_only(path)
}

/// A read command's store connection: read-only, and a missing file is an
/// error rather than a new store.
pub(super) fn open_db_reader(db: Option<&str>) -> Result<Connection, ExitCode> {
    let path = db_path(db);
    if !path.exists() {
        return Err(cli_err(&format!(
            "no graph DB at {} — run `cairn build` first",
            path.display()
        )));
    }
    open_db_read_only(&path).map_err(|e| cli_err(&e.to_string()))
}

/// The error exit for a store that cannot be opened.
pub(super) fn open_failed(path: &Path, e: rusqlite::Error) -> ExitCode {
    cli_err(&format!("cannot open {}: {e}", path.display()))
}

/// A writing command's store connection: read-write over an existing file, so a
/// missing store is an error and a foreign file is refused, never created.
pub(super) fn open_db_existing(path: &Path) -> Result<Connection, ExitCode> {
    if !path.exists() {
        return Err(cli_err(&format!(
            "no graph DB at {} — run `cairn build` first",
            path.display()
        )));
    }
    store_schema::open_existing(path).map_err(|e| open_failed(path, e))
}

/// The agent CLI `argv` as a child marked as a hook child, so nested
/// `cairn hooks run` inside the spawned tree stays a no-op.
pub(super) fn agent_command(argv: &[String]) -> std::process::Command {
    let mut command = std::process::Command::new(&argv[0]);
    command.args(&argv[1..]).env(HOOK_CHILD_ENV, "1");
    command
}

/// One memory-listing line: '[<tier> ]<score>, refs-verified=<refs>[, stance=...] title [id]'.
/// `str(round(x, 3))`: correct decimal rounding, half to even.
pub(super) fn round3_text(x: f64) -> String {
    let fixed = format!("{x:.3}");
    float_text(fixed.parse().unwrap_or(x))
}

/// One memory-listing line: '[<tier> ]<score>, refs-verified=<refs>[, stance=...] title [id]',
/// with `(superseded)` before the title when a newer revision replaced it.
pub(super) fn memory_line(
    c: &Concept,
    conn: Option<&Connection>,
    with_tier: bool,
    with_concept_id: bool,
) -> String {
    let refs = match conn {
        None => "?".to_string(),
        Some(conn) => tools_km::graph_verification(c, conn)
            .map(round3_text)
            .unwrap_or_else(|_| "?".to_string()),
    };
    let tier = if with_tier {
        format!("{} ", c.ext_str("memory_tier").unwrap_or("?"))
    } else {
        String::new()
    };
    let cid = if with_concept_id {
        format!("  ({})", c.concept_id)
    } else {
        String::new()
    };
    let score = c
        .ext("memory_score")
        .and_then(yaml_scalar_text)
        .unwrap_or_else(|| "?".to_string());
    let mut stance_seg = String::new();
    if let Some(stance) = c.ext_str("memory_stance") {
        stance_seg = format!(", stance={stance}");
        if stance == "contested"
            && let Some(peer) = c.ext_str("memory_stance_peer")
        {
            stance_seg.push_str(&format!(" peer={peer}"));
        }
    }
    let superseded = if c.ext_bool("memory_is_latest") == Some(false) {
        "(superseded) "
    } else {
        ""
    };
    let title = c.title.as_deref().unwrap_or("None");
    format!("  [{tier}{score}, refs-verified={refs}{stance_seg}] {superseded}{title}{cid}")
}

/// `\b<symbol>\b` containment on a lowercased haystack.
pub(super) fn has_word(hay_lower: &str, symbol_lower: &str) -> bool {
    if symbol_lower.is_empty() {
        return false;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut start = 0;
    while let Some(pos) = hay_lower[start..].find(symbol_lower) {
        let at = start + pos;
        let end = at + symbol_lower.len();
        let before = hay_lower[..at].chars().next_back();
        let after = hay_lower[end..].chars().next();
        if !before.is_some_and(is_word) && !after.is_some_and(is_word) {
            return true;
        }
        start = at + symbol_lower.len().max(1);
    }
    false
}

/// Import-collision slug: "(repo)" style suffix, numbered past the first.
pub(super) fn unique_slug(
    base: &str,
    repo: &str,
    seen: &mut std::collections::HashSet<String>,
) -> String {
    const SLUG_MAX: usize = 60;
    let collision = |counter: usize| -> String {
        let mut parts = vec![tools_km::slugify(repo)];
        if counter > 1 {
            parts.push(counter.to_string());
        }
        let suffix = parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let room = SLUG_MAX as i64 - suffix.len() as i64 - 1;
        if room <= 0 {
            return suffix;
        }
        let trimmed = base
            .chars()
            .take(room as usize)
            .collect::<String>()
            .trim_end_matches('-')
            .to_string();
        if trimmed.is_empty() {
            suffix
        } else {
            format!("{trimmed}-{suffix}")
        }
    };
    let mut counter = 1;
    let mut candidate = collision(counter);
    while seen.contains(&candidate) {
        counter += 1;
        candidate = collision(counter);
    }
    candidate
}

/// Whether storing `title` under `doc_type` overwrites the document already at
/// the id the store assigns it.
pub(super) fn add_replaces(bundle: &Bundle, title: &str, doc_type: &str) -> bool {
    tools_km::resolve_doc_concept_id(bundle, &tools_km::strip_private_data(title), doc_type, None)
        .ok()
        .and_then(|id| tools_km::get_document(bundle, &id).ok().flatten())
        .is_some()
}

/// The --knowledge default: CAIRN_KNOWLEDGE-aware resolved store bundle.
pub(super) fn knowledge_path_arg(knowledge: Option<&str>) -> PathBuf {
    knowledge.map_or_else(|| resolve_store(None).knowledge, PathBuf::from)
}

/// Why a finished backend run failed: its exit status, then the first stderr line.
pub(super) fn backend_failure(out: &crate::agent_install::TimeoutOutput) -> String {
    let status = match out.code {
        Some(code) => format!("exited with status {code}"),
        None => "was killed by a signal".to_string(),
    };
    match first_line(&out.stderr) {
        Some(detail) => format!("{status}: {detail}"),
        None => status,
    }
}

/// Marks a spawned agent CLI so nested `cairn hooks run` stays a no-op.
const HOOK_CHILD_ENV: &str = "CAIRN_HOOK_CHILD";

/// Run an agent CLI under `timeout`; a run killed at the deadline names the wait.
pub(super) fn spawn_agent(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Result<crate::agent_install::TimeoutOutput, String> {
    crate::agent_install::spawn_with_timeout(command, timeout, None).map_err(|e| {
        if e == "timed out" {
            format!("timed out after {}s", timeout.as_secs())
        } else {
            e
        }
    })
}

/// Non-strict `Path.resolve()`: canonicalize, else the deepest existing
/// ancestor with the remaining components applied (`..` pops, `.` dropped).
pub(super) fn resolve_lenient(path: &Path) -> PathBuf {
    if let Ok(c) = path.canonicalize() {
        return cairn_store::paths::strip_verbatim(c);
    }
    let mut ancestor = path.parent();
    while let Some(a) = ancestor {
        if let Ok(base) = a.canonicalize() {
            let mut resolved = cairn_store::paths::strip_verbatim(base);
            if let Ok(tail) = path.strip_prefix(a) {
                for component in tail.components() {
                    match component {
                        std::path::Component::Normal(segment) => resolved.push(segment),
                        std::path::Component::ParentDir => {
                            resolved.pop();
                        }
                        _ => {}
                    }
                }
            }
            return resolved;
        }
        ancestor = a.parent();
    }
    path.to_path_buf()
}
