//! Backtick file/symbol reference extraction and graph existence checks.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::Connection;

/// Source-file suffixes that make a bare `name.<ext>` token a file ref.
pub const FILE_EXTENSIONS: &[&str] = &[
    ".c",
    ".cc",
    ".cpp",
    ".cs",
    ".csx",
    ".cts",
    ".cxx",
    ".dart",
    ".go",
    ".gradle",
    ".h",
    ".hpp",
    ".java",
    ".js",
    ".json",
    ".jsx",
    ".kt",
    ".kts",
    ".m",
    ".md",
    ".mm",
    ".mjs",
    ".mts",
    ".php",
    ".phtml",
    ".properties",
    ".py",
    ".rb",
    ".rbw",
    ".rs",
    ".scala",
    ".sh",
    ".sql",
    ".swift",
    ".toml",
    ".ts",
    ".tsx",
    ".xml",
    ".yaml",
    ".yml",
];

fn is_file_like(token: &str) -> bool {
    token.contains('/') || FILE_EXTENSIONS.iter().any(|e| token.ends_with(e))
}

/// Backtick-quoted file-path refs, order-preserving deduped.
pub fn extract_file_refs(body: &str) -> Vec<String> {
    let mut refs = Vec::new();
    let mut seen = HashSet::new();
    for m in backtick_tokens(body) {
        if !is_file_like(&m) {
            continue;
        }
        if m.starts_with("./") || m.starts_with("cairn ") {
            continue;
        }
        if seen.insert(m.clone()) {
            refs.push(m);
        }
    }
    refs
}

/// Backtick-quoted symbol/qualified-name refs (not deduped).
pub fn extract_symbol_refs(body: &str) -> Vec<String> {
    static SYMBOL_RE: OnceLock<Regex> = OnceLock::new();
    let re = SYMBOL_RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*(?:\(\))?$")
            .expect("symbol regex")
    });
    backtick_tokens(body)
        .into_iter()
        .filter(|m| !is_file_like(m) && re.is_match(m))
        .collect()
}

fn backtick_tokens(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        match after.find('`') {
            Some(end) => {
                out.push(after[..end].to_string());
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out
}

pub(super) fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// True when `ref` resolves to a stored file path or directory prefix.
pub fn file_exists(conn: &Connection, ref_: &str) -> Result<bool, rusqlite::Error> {
    let ref_ = ref_.trim_matches('/');
    if ref_.is_empty() {
        return Ok(false);
    }
    if conn
        .query_row(
            "SELECT 1 FROM files WHERE path = ? LIMIT 1",
            rusqlite::params![ref_],
            |_| Ok(()),
        )
        .is_ok()
    {
        return Ok(true);
    }
    let (_, b, c, d) = path_match_params(ref_);
    if conn
        .query_row(
            "SELECT 1 FROM files WHERE (path LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\') LIMIT 1",
            rusqlite::params![b, c, d],
            |_| Ok(()),
        )
        .is_ok()
    {
        return Ok(true);
    }
    let Some((rid, rest)) = ref_.split_once('/') else {
        return Ok(false);
    };
    if conn
        .query_row(
            "SELECT 1 FROM files WHERE repo_id = ? AND path = ? LIMIT 1",
            rusqlite::params![rid, rest],
            |_| Ok(()),
        )
        .is_ok()
    {
        return Ok(true);
    }
    let (_, b, c, d) = path_match_params(rest);
    let hit = conn.query_row(
        "SELECT 1 FROM files WHERE repo_id = ? AND (path LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\') LIMIT 1",
        rusqlite::params![rid, b, c, d],
        |_| Ok(()),
    );
    Ok(hit.is_ok())
}

/// The 4 LIKE params matching a path ref (exact, suffix, root prefix, mid prefix).
pub fn path_match_params(ref_: &str) -> (String, String, String, String) {
    let e = escape_like(ref_);
    (
        ref_.to_string(),
        format!("%/{e}"),
        format!("{e}/%"),
        format!("%/{e}/%"),
    )
}

/// True when `name` matches a symbol name or qualified-name reference.
pub fn symbol_exists(conn: &Connection, name: &str) -> Result<bool, rusqlite::Error> {
    let bare = name.strip_suffix("()").unwrap_or(name);
    if conn
        .query_row(
            "SELECT 1 FROM symbols WHERE name = ? LIMIT 1",
            rusqlite::params![bare],
            |_| Ok(()),
        )
        .is_ok()
    {
        return Ok(true);
    }
    if conn
        .query_row(
            "SELECT 1 FROM symbols WHERE qualified_name = ? LIMIT 1",
            rusqlite::params![bare],
            |_| Ok(()),
        )
        .is_ok()
    {
        return Ok(true);
    }
    if conn
        .query_row(
            "SELECT 1 FROM symbols WHERE qualified_name LIKE ? ESCAPE '\\' LIMIT 1",
            rusqlite::params![format!("%.{}", escape_like(bare))],
            |_| Ok(()),
        )
        .is_ok()
    {
        return Ok(true);
    }
    if bare.contains('.') {
        let last = bare.rsplit('.').next().unwrap_or(bare);
        let hit = conn.query_row(
            "SELECT 1 FROM symbols WHERE name = ? LIMIT 1",
            rusqlite::params![last],
            |_| Ok(()),
        );
        return Ok(hit.is_ok());
    }
    Ok(false)
}

pub(super) const SYMBOL_IN_FILE_SELECT: &str =
    "SELECT 1 FROM symbols s JOIN files f ON s.file_id = f.id WHERE ";
/// Symbol predicate answered by the name and qualified-name indexes.
pub(super) const SYMBOL_IN_FILE_EXACT: &str =
    "(s.name = ?1 OR s.qualified_name = ?1 OR s.name = ?2)";
/// Suffix fallback predicate when exact symbol indexes miss.
const SYMBOL_IN_FILE_SUFFIX: &str = "s.qualified_name LIKE ?1 ESCAPE '\\'";

/// True when one symbol row satisfies `sym_pred` inside a file satisfying `file_pred`.
fn symbol_in_file(
    conn: &Connection,
    sym_pred: &str,
    file_pred: &str,
    params: impl rusqlite::Params,
) -> bool {
    conn.query_row(
        &format!("{SYMBOL_IN_FILE_SELECT}{sym_pred} AND {file_pred} LIMIT 1"),
        params,
        |_| Ok(()),
    )
    .is_ok()
}

/// True when `name` exists in a file matching `file_ref`.
pub(super) fn symbol_exists_in_file(
    conn: &Connection,
    name: &str,
    file_ref: &str,
) -> Result<bool, rusqlite::Error> {
    let bare = name.strip_suffix("()").unwrap_or(name);
    let file_ref = file_ref.trim_matches('/');
    if bare.is_empty() || file_ref.is_empty() {
        return Ok(false);
    }
    let last = bare.rsplit('.').next().unwrap_or(bare);
    let repo_split = file_ref.split_once('/');

    // Exact indexed symbol and path lookups first (no LIKE scans).
    if symbol_in_file(
        conn,
        SYMBOL_IN_FILE_EXACT,
        "f.path = ?3",
        rusqlite::params![bare, last, file_ref],
    ) {
        return Ok(true);
    }
    if let Some((rid, rest)) = repo_split
        && symbol_in_file(
            conn,
            SYMBOL_IN_FILE_EXACT,
            "f.repo_id = ?3 AND f.path = ?4",
            rusqlite::params![bare, last, rid, rest],
        )
    {
        return Ok(true);
    }

    // Exact symbol lookup with suffix/prefix path fallback.
    let (a, b, c, d) = path_match_params(file_ref);
    let bare_path_like = "(f.path = ?3 OR f.path LIKE ?4 ESCAPE '\\' OR f.path LIKE ?5 ESCAPE '\\' \
                          OR f.path LIKE ?6 ESCAPE '\\')";
    if symbol_in_file(
        conn,
        SYMBOL_IN_FILE_EXACT,
        bare_path_like,
        rusqlite::params![bare, last, a, b, c, d],
    ) {
        return Ok(true);
    }
    if let Some((rid, rest)) = repo_split {
        let (ra, rb, rc, rd) = path_match_params(rest);
        let repo_path_like = "f.repo_id = ?3 AND (f.path = ?4 OR f.path LIKE ?5 ESCAPE '\\' \
                              OR f.path LIKE ?6 ESCAPE '\\' OR f.path LIKE ?7 ESCAPE '\\')";
        if symbol_in_file(
            conn,
            SYMBOL_IN_FILE_EXACT,
            repo_path_like,
            rusqlite::params![bare, last, rid, ra, rb, rc, rd],
        ) {
            return Ok(true);
        }
    }

    // Qualified-name suffix LIKE fallback.
    let qsuffix = format!("%.{}", escape_like(bare));
    let suffix_bare_path = "(f.path = ?2 OR f.path LIKE ?3 ESCAPE '\\' OR f.path LIKE ?4 ESCAPE '\\' \
                            OR f.path LIKE ?5 ESCAPE '\\')";
    if symbol_in_file(
        conn,
        SYMBOL_IN_FILE_SUFFIX,
        suffix_bare_path,
        rusqlite::params![qsuffix, a, b, c, d],
    ) {
        return Ok(true);
    }
    if let Some((rid, rest)) = repo_split {
        let (ra, rb, rc, rd) = path_match_params(rest);
        let suffix_repo_path = "f.repo_id = ?2 AND (f.path = ?3 OR f.path LIKE ?4 ESCAPE '\\' \
                                OR f.path LIKE ?5 ESCAPE '\\' OR f.path LIKE ?6 ESCAPE '\\')";
        if symbol_in_file(
            conn,
            SYMBOL_IN_FILE_SUFFIX,
            suffix_repo_path,
            rusqlite::params![qsuffix, rid, ra, rb, rc, rd],
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}
