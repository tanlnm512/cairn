//! Knowledge/memory-family tools: recall/record, memory lifecycle, knowledge docs, compass router; responses are byte-parity frozen in `rust/golden/mcp/*.json`.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::textfmt::title_bool;
use crate::tools_search::{cosine_scan, embed_query, rrf_fuse, semantic_env, semantic_provenance};

// --- errors -----------------------------------------------------------------

/// Tool failure: the error message to surface.
#[derive(Debug, Clone)]
pub struct ToolError(pub String);

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

fn err<T>(msg: impl Into<String>) -> Result<T, ToolError> {
    Err(ToolError(msg.into()))
}

/// String-valued YAML node (never auto-typed; `Yaml::from_str` would coerce
/// number/bool-looking titles into scalars).
pub fn ys(s: impl Into<String>) -> Yaml {
    Yaml::String(s.into())
}

// --- time helpers (no chrono dep) -------------------------------------------

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ` (strftime `%Y-%m-%dT%H:%M:%SZ`).
pub fn iso_utc_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch");
    format_iso_utc(now.as_secs() as i64)
}

/// UTC `isoformat()`-style timestamp (microseconds + offset).
pub fn iso_utc_micros() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch");
    let days = now.as_secs() as i64 / 86_400;
    let rem = now.as_secs() as i64 % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{micros:06}+00:00",
        h = rem / 3600,
        mi = (rem % 3600) / 60,
        s = rem % 60,
        micros = now.subsec_micros()
    )
}

/// UTC date as `YYYY-MM-DD` (strftime `%Y-%m-%d`).
pub fn iso_utc_date_now() -> String {
    iso_utc_now()[..10].to_string()
}

/// Format epoch seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_iso_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z",
        h = rem / 3600,
        mi = (rem % 3600) / 60,
        s = rem % 60,
    )
}

/// Days-since-epoch to (year, month, day); Howard Hinnant's civil_from_days.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (year, month, day) to days-since-epoch; Hinnant's days_from_civil.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse an ISO-8601 date/datetime to epoch seconds. `naive_as_utc` selects
/// whether naive values are rejected (`parse_memory_timestamp`) or
/// accepted as UTC (`_parse_instant`).
pub fn parse_iso_ts(value: &str, naive_as_utc: bool) -> Option<i64> {
    let v = value.trim();
    let re = ts_re();
    let caps = re.captures(v)?;
    let y: i64 = caps["y"].parse().ok()?;
    let mo: u32 = caps["mo"].parse().ok()?;
    let d: u32 = caps["d"].parse().ok()?;
    let h: i64 = caps
        .name("h")
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let mi: i64 = caps
        .name("mi")
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let s: i64 = caps
        .name("s")
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let mut secs = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s;
    match caps.name("off") {
        Some(off) => {
            let off = off.as_str();
            if off != "Z" && off != "z" {
                let sign: i64 = if off.starts_with('-') { -1 } else { 1 };
                let digits: String = off.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.len() >= 2 {
                    let oh: i64 = digits[..2].parse().ok()?;
                    let om: i64 = digits.get(2..4).and_then(|x| x.parse().ok()).unwrap_or(0);
                    secs -= sign * (oh * 3600 + om * 60);
                }
            }
        }
        None => {
            if !naive_as_utc {
                return None;
            }
        }
    }
    Some(secs)
}

fn ts_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?<y>\d{4})-(?<mo>\d{2})-(?<d>\d{2})(?:[T ](?<h>\d{2}):(?<mi>\d{2})(?::(?<s>\d{2}))?(?:\.\d+)?\s*(?<off>Z|z|[+-]\d{2}:?\d{2})?)?$",
        )
        .expect("ts regex")
    })
}

/// Fixed-width UTC chronological sort key.
fn instant_key(secs: i64) -> String {
    let mut s = format_iso_utc(secs);
    s.truncate(19);
    s.push_str(".000000");
    s
}

// --- unique suffixes (first 6 hex chars of a uuid4) --------------------------

fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut h = (nanos
        ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ ((std::process::id() as u64) << 32)) as u64;
    h ^= h << 13;
    h ^= h >> 7;
    h ^= h << 17;
    format!("{:06x}", h & 0xFFFFFF)
}

fn unique_ref_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:032x}{}", unique_suffix())
}

// --- tokenization ----------------------------------

pub const BASE_STOP_WORDS: &[&str] = &[
    "the", "how", "does", "what", "is", "where", "when", "why", "this", "that", "are", "can",
    "work", "for", "with", "from", "into", "about", "which", "their", "there", "will", "would",
    "should", "could", "have", "been", "some", "just", "only", "also", "did", "not", "but", "and",
    "or", "all", "any", "use", "used", "using", "our", "my", "we", "do", "if", "has", "had", "was",
    "were", "get", "got", "make", "made", "way",
];

/// Split on non-alphanumeric boundaries, lowercase, filter stop words.
pub fn simple_tokenize(text: &str, extra_stop: Option<&HashSet<String>>) -> Vec<String> {
    let stop: HashSet<&str> = BASE_STOP_WORDS.iter().copied().collect();
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    for tok in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let tok = tok.trim().to_ascii_lowercase();
        if tok.len() >= 3 && !stop.contains(tok.as_str()) && !seen.contains(&tok) {
            if extra_stop.is_some_and(|extra| extra.contains(&tok)) {
                continue;
            }
            seen.insert(tok.clone());
            tokens.push(tok);
        }
    }
    tokens
}

// --- reference extraction + graph existence ------------------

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

fn escape_like(value: &str) -> String {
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

const SYMBOL_IN_FILE_SELECT: &str =
    "SELECT 1 FROM symbols s JOIN files f ON s.file_id = f.id WHERE ";
/// Symbol predicate answered by the name and qualified-name indexes.
const SYMBOL_IN_FILE_EXACT: &str = "(s.name = ?1 OR s.qualified_name = ?1 OR s.name = ?2)";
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
fn symbol_exists_in_file(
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

// --- privacy filter ---------------------------------

/// Strip `<private>` tags, URI credentials, and secret-looking tokens.
pub fn strip_private_data(text: &str) -> String {
    static PRIVACY: OnceLock<Privacy> = OnceLock::new();
    let p = PRIVACY.get_or_init(Privacy::new);
    let out = p.private_tag.replace_all(text, "[REDACTED]");
    let out = p.uri_cred.replace_all(&out, "${1}://[REDACTED_SECRET]@");
    let mut out = out.to_string();
    for re in &p.secrets {
        out = re.replace_all(&out, "[REDACTED_SECRET]").to_string();
    }
    out
}

struct Privacy {
    private_tag: Regex,
    uri_cred: Regex,
    secrets: Vec<Regex>,
}

impl Privacy {
    fn new() -> Self {
        let secret_sources = [
            r#"(?:api[_-]?key|secret|token|password|credential|auth)\\?["']?[\s]*[=:]\s*\\?["']?[A-Za-z0-9_\-/.+]{20,}\\?["']?"#,
            r#"(?:\b[A-Za-z0-9_-]*[_-][A-Za-z0-9_-]*(?:key|secret|token|password|passwd|pwd)\b|(?-i:\b[A-Z0-9]*(?:KEY|SECRET|TOKEN|PASSWORD|PASSWD|PWD)\b))(?:\\?["'][\s]*[=:]|[\s]*=)\s*\\?["']?[A-Za-z0-9_\-/.+=]{20,}\\?["']?"#,
            r#"\b(?:password|passwd|pwd)\\?["']?[\s]*(?:=\s*(?:\\?"[^"\r\n]{3,}\\?"|\\?'[^'\r\n]{3,}\\?'|[^\s"'\\,;]{3,})|:\s*(?:\\?"[^"\r\n]{1,}\\?"|\\?'[^'\r\n]{1,}\\?'))"#,
            r#"(?:\b(?:proxy-)?authorization\\?["']?[\s]*[=:]\s*\\?["']?(?:basic|bearer|digest)\s+[A-Za-z0-9._\-+/=]{4,}\\?["']?)"#,
            r"-----BEGIN[A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END[A-Z ]*PRIVATE KEY-----|\z)",
            r"Bearer\s+[A-Za-z0-9._\-+/=]{20,}",
            r"sk-proj-[A-Za-z0-9\-_]{20,}",
            r"(?:sk|pk|rk|ak)-[A-Za-z0-9][A-Za-z0-9\-_]{19,}",
            r"sk-ant-[A-Za-z0-9\-_]{20,}",
            r"gh[pus]_[A-Za-z0-9]{36,}",
            r"github_pat_[A-Za-z0-9_]{22,}",
            r"xoxb-[A-Za-z0-9\-]+",
            r"AKIA[0-9A-Z]{16}",
            r"AIza[A-Za-z0-9\-_]{35}",
            r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
            r"npm_[A-Za-z0-9]{36}",
            r"glpat-[A-Za-z0-9\-_]{20,}",
            r"dop_v1_[A-Za-z0-9]{64}",
        ];
        Self {
            private_tag: Regex::new(r"(?is)<private>[\s\S]*?(?:</private>|\z)").expect("private tag regex"),
            uri_cred: Regex::new(
                r"(?i)\b(postgres(?:ql)?|mysql|mariadb|rediss?|mongodb(?:\+srv)?|amqps?|https?|ftps?)://[^/@\s:]*:[^/@\s]+@",
            )
            .expect("uri cred regex"),
            secrets: secret_sources
                .iter()
                .map(|s| Regex::new(&format!("(?i){s}")).expect("secret regex"))
                .collect(),
        }
    }
}

// --- failure signature ----------------------------

/// Stable 16-hex key for the normalized shape of one tool failure.
pub fn failure_signature(tool_name: &str, error: &str) -> String {
    use sha2::{Digest, Sha256};

    struct Shape {
        ws: Regex,
        uuid: Regex,
        path: Regex,
        hex: Regex,
        digits: Regex,
    }
    static SHAPE: OnceLock<Shape> = OnceLock::new();
    let s = SHAPE.get_or_init(|| Shape {
        ws: Regex::new(r"\s+").expect("ws regex"),
        uuid: Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
            .expect("uuid regex"),
        path: Regex::new(r"(?:/[A-Za-z0-9._-]+)+").expect("path regex"),
        hex: Regex::new(r"\b[0-9a-f]{8,}\b").expect("hex regex"),
        digits: Regex::new(r"\d+").expect("digits regex"),
    });
    let text = s.ws.replace_all(error, " ").trim().to_lowercase();
    let text = s.uuid.replace_all(&text, " ");
    let text = s.path.replace_all(&text, " ");
    let text = s.hex.replace_all(&text, " ");
    let text = s.digits.replace_all(&text, "0");
    let text: String = text.chars().take(200).collect();
    let digest = Sha256::digest(format!("{tool_name}\n{text}").as_bytes());
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..16]
        .to_string()
}

// --- slugify ---------------------------------------------

/// URL-safe slug: lowercase, non-alnum runs to hyphens, trimmed, max 60 chars.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = true; // swallows leading runs
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    trimmed.chars().take(60).collect()
}

/// Bundle file names `list_concepts` never returns.
const RESERVED_FILE_NAMES: &[&str] = &["index", "log"];

/// First 8 hex chars of the SHA-256 of `text`.
fn short_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The id segment for `text`: its slug, or a stable hash of `text` when the
/// slug is empty or a reserved bundle file name.
fn slug_segment(text: &str) -> String {
    let slug = slugify(text);
    if slug.is_empty() {
        format!("doc-{}", short_hash(text))
    } else if RESERVED_FILE_NAMES.contains(&slug.as_str()) {
        format!("{slug}-{}", short_hash(text))
    } else {
        slug
    }
}

/// `str.title()`: uppercase each alphabetic run's first char, lowercase the rest.
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_alpha = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_alpha {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
        } else {
            out.push(c);
        }
        prev_alpha = c.is_alphabetic();
    }
    out
}

// --- YAML frontmatter ----------------------------------

/// An OKF concept: frontmatter fields + producer extensions + markdown body.
#[derive(Debug, Clone, Default)]
pub struct Concept {
    pub type_: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub resource: Option<String>,
    pub tags: Vec<String>,
    pub timestamp: Option<String>,
    pub generated_by: Option<String>,
    pub status: Option<String>,
    pub stale_after: Option<String>,
    pub concept_id: String,
    pub body: String,
    pub extensions: Vec<(String, Yaml)>,
}

impl Concept {
    /// Read a concept from `path`; `concept_id` is the absolute path sans .md, `/`-separated.
    pub fn from_file(path: &Path) -> std::io::Result<Concept> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let concept_id = path.with_extension("").to_string_lossy().replace('\\', "/");
        Ok(Self::from_text(&text, concept_id))
    }

    /// Parse concept text; unparsable/absent frontmatter leaves the whole text as body.
    pub fn from_text(text: &str, concept_id: String) -> Concept {
        let Some((fm, body)) = split_frontmatter(text) else {
            return Concept {
                concept_id,
                body: text.to_string(),
                ..Default::default()
            };
        };
        let mut ext_map = fm;
        let take = |m: &mut Vec<(String, Yaml)>, k: &str| {
            m.iter()
                .position(|(key, _)| key == k)
                .map(|i| m.remove(i).1)
        };
        let type_ = str_of(take(&mut ext_map, "type").as_ref()).unwrap_or_default();
        let title = str_of(take(&mut ext_map, "title").as_ref());
        let description = str_of(take(&mut ext_map, "description").as_ref());
        let resource = str_of(take(&mut ext_map, "resource").as_ref());
        let tags = take(&mut ext_map, "tags")
            .map(|v| str_vec(&v))
            .unwrap_or_default();
        let mut generated_by = None;
        let mut timestamp = None;
        if let Some(Yaml::Hash(generated)) = take(&mut ext_map, "generated") {
            generated_by = str_of(generated.get(&ys("by")));
            timestamp = str_of(generated.get(&ys("at")));
        }
        if timestamp.is_none() {
            timestamp = str_of(take(&mut ext_map, "timestamp").as_ref());
        }
        if let Some(v) = take(&mut ext_map, "okf_version")
            && str_of(Some(&v)).as_deref() != Some("0.2")
        {
            ext_map.push(("okf_version".to_string(), v));
        }
        let status = str_of(take(&mut ext_map, "status").as_ref());
        let stale_after = str_of(take(&mut ext_map, "stale_after").as_ref());
        Concept {
            type_,
            title,
            description,
            resource,
            tags,
            timestamp,
            generated_by,
            status,
            stale_after,
            concept_id,
            body,
            extensions: ext_map,
        }
    }

    pub fn ext(&self, key: &str) -> Option<&Yaml> {
        self.extensions
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// Extension value as a string exactly as stored.
    pub fn ext_str(&self, key: &str) -> Option<&str> {
        match self.ext(key) {
            Some(Yaml::String(s)) | Some(Yaml::Real(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn ext_f64(&self, key: &str) -> Option<f64> {
        match self.ext(key) {
            Some(Yaml::Real(s)) => s.parse().ok(),
            Some(Yaml::Integer(i)) => Some(*i as f64),
            _ => None,
        }
    }

    pub fn ext_bool(&self, key: &str) -> Option<bool> {
        match self.ext(key) {
            Some(Yaml::Boolean(b)) => Some(*b),
            _ => None,
        }
    }

    /// Render the concept as markdown with YAML frontmatter (`to_markdown`).
    pub fn to_markdown(&self) -> String {
        let mut fm = Hash::new();
        fm.insert(ys("type"), ys(&self.type_));
        if let Some(t) = &self.title {
            fm.insert(ys("title"), ys(t));
        }
        if let Some(d) = &self.description {
            fm.insert(ys("description"), ys(d));
        }
        if let Some(r) = &self.resource {
            fm.insert(ys("resource"), ys(r));
        }
        if !self.tags.is_empty() {
            fm.insert(ys("tags"), str_list_yaml(&self.tags));
        }
        let ts = self.timestamp.clone().unwrap_or_else(iso_utc_now);
        let mut generated = Hash::new();
        generated.insert(
            ys("by"),
            ys(self
                .generated_by
                .clone()
                .unwrap_or_else(|| format!("cairn/{}", env!("CARGO_PKG_VERSION")))),
        );
        generated.insert(ys("at"), ys(&ts));
        fm.insert(ys("generated"), Yaml::Hash(generated));
        if let Some(s) = &self.status {
            fm.insert(ys("status"), ys(s));
        }
        if let Some(s) = &self.stale_after {
            fm.insert(ys("stale_after"), ys(s));
        }
        let okf_ver = self
            .ext("okf_version")
            .and_then(|v| str_of(Some(v)))
            .unwrap_or_else(|| "0.2".to_string());
        fm.insert(ys("okf_version"), ys(&okf_ver));
        for (k, v) in &self.extensions {
            if k == "okf_version" {
                continue;
            }
            fm.insert(ys(k), v.clone());
        }
        format!("---\n{}\n---\n\n{}", emit_yaml(&Yaml::Hash(fm)), self.body)
    }

    /// Write the concept atomically (temp file + rename).
    pub fn to_file(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_file_atomic(path, self.to_markdown().as_bytes())
    }
}

/// Write `bytes` to `path` atomically: create a temp sibling, write, rename
/// over the target, and remove the temp file on any error.
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "out".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), nanos));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    file.write_all(bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn str_of(v: Option<&Yaml>) -> Option<String> {
    match v {
        Some(Yaml::String(s)) => Some(s.clone()),
        Some(Yaml::Null) | None => None,
        Some(other) => Some(scalar_repr(other)),
    }
}

fn str_vec(v: &Yaml) -> Vec<String> {
    match v {
        Yaml::Array(items) => items
            .iter()
            .map(|i| str_of(Some(i)).unwrap_or_default())
            .collect(),
        Yaml::String(s) if s.is_empty() => Vec::new(),
        other => vec![str_of(Some(other)).unwrap_or_default()],
    }
}

fn str_list_yaml(items: &[String]) -> Yaml {
    Yaml::Array(items.iter().map(ys).collect())
}

/// `str()`-style rendering of a non-string YAML scalar.
fn scalar_repr(v: &Yaml) -> String {
    match v {
        Yaml::Boolean(b) => title_bool(*b).into(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(s) => s.clone(),
        Yaml::Null => "None".into(),
        Yaml::Array(items) => {
            let inner: Vec<String> = items.iter().map(scalar_repr).collect();
            format!("[{}]", inner.join(", "))
        }
        Yaml::Hash(h) => {
            let inner: Vec<String> = h
                .iter()
                .map(|(k, v)| format!("{}: {}", scalar_repr(k), scalar_repr(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        Yaml::String(s) => s.clone(),
        other => format!("{other:?}"),
    }
}

/// Split `---` frontmatter from the body.
fn split_frontmatter(text: &str) -> Option<(Vec<(String, Yaml)>, String)> {
    if !text.starts_with("---") {
        return None;
    }
    let close = frontmatter_close(text)?;
    let line_end = text[close..].find('\n').map(|i| close + i);
    let body_start = line_end.map_or(text.len(), |i| i + 1);
    let yaml_text = &text[3..close];
    let body = text[body_start..].trim_start_matches('\n').to_string();
    match yaml_rust2::YamlLoader::load_from_str(yaml_text) {
        Ok(docs) => match docs.into_iter().next() {
            Some(Yaml::Hash(h)) => Some((
                h.into_iter().map(|(k, v)| (scalar_repr(&k), v)).collect(),
                body,
            )),
            _ => None,
        },
        Err(_) => None,
    }
}

/// Offset of the first line exactly `---` past the delimiter, else None.
fn frontmatter_close(text: &str) -> Option<usize> {
    let mut offset = 3;
    while offset < text.len() {
        let found = text[offset..].find('\n').map(|i| offset + i);
        let line_end = found.unwrap_or(text.len());
        if text[offset..line_end].trim_end_matches([' ', '\t', '\r']) == "---" {
            return Some(offset);
        }
        offset = found? + 1;
    }
    None
}

// --- YAML emitter (PyYAML block-style compatible) -----------------------------

/// Emit a Yaml value in PyYAML `safe_dump(sort_keys=False)` block style.
pub fn emit_yaml(value: &Yaml) -> String {
    let mut out = String::new();
    emit_node(value, 0, &mut out);
    out.strip_suffix('\n').unwrap_or(&out).to_string()
}

fn emit_block_scalar(s: &str, indent: usize, out: &mut String) {
    let chomp = if !s.ends_with('\n') {
        "-"
    } else if s.ends_with("\n\n") || s == "\n" {
        "+"
    } else {
        ""
    };
    let body = s.strip_suffix('\n').unwrap_or(s);
    let needs_indent = body
        .split('\n')
        .find(|l| !l.is_empty())
        .is_some_and(|l| l.starts_with(' '));
    let ind_str = if needs_indent { "2" } else { "" };
    out.push_str(&format!("|{ind_str}{chomp}\n"));
    let pad = " ".repeat(indent + 2);
    for line in body.split('\n') {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&pad);
            out.push_str(line);
            out.push('\n');
        }
    }
}

fn use_block_scalar(s: &str) -> bool {
    s.contains('\n') && !s.contains('\r')
}

fn emit_node(value: &Yaml, indent: usize, out: &mut String) {
    match value {
        Yaml::Hash(h) => {
            if h.is_empty() {
                out.push_str("{}\n");
                return;
            }
            for (k, v) in h {
                let key = emit_inline_scalar(k);
                match v {
                    Yaml::Hash(inner) if !inner.is_empty() => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}:\n"));
                        emit_node(v, indent + 2, out);
                    }
                    Yaml::Array(items)
                        if !items.is_empty()
                            && items
                                .iter()
                                .all(|i| !matches!(i, Yaml::Hash(_) | Yaml::Array(_))) =>
                    {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}:\n"));
                        for item in items {
                            out.push_str(&" ".repeat(indent));
                            if let Yaml::String(s) = item
                                && use_block_scalar(s)
                            {
                                out.push_str("- ");
                                emit_block_scalar(s, indent, out);
                            } else {
                                out.push_str(&format!("- {}\n", emit_inline_scalar(item)));
                            }
                        }
                    }
                    Yaml::Array(items) if !items.is_empty() => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}:\n"));
                        emit_node(v, indent, out);
                    }
                    Yaml::String(s) if use_block_scalar(s) => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}: "));
                        emit_block_scalar(s, indent, out);
                    }
                    other => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}: {}\n", emit_inline_scalar(other)));
                    }
                }
            }
        }
        Yaml::Array(items) => {
            if items.is_empty() {
                out.push_str("[]\n");
                return;
            }
            for item in items {
                match item {
                    Yaml::Hash(h) if !h.is_empty() => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str("- ");
                        let mut inner = String::new();
                        emit_node(item, indent + 2, &mut inner);
                        out.push_str(inner.trim_start());
                    }
                    Yaml::Hash(_) => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str("- {}\n");
                    }
                    Yaml::String(s) if use_block_scalar(s) => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str("- ");
                        emit_block_scalar(s, indent, out);
                    }
                    other => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("- {}\n", emit_inline_scalar(other)));
                    }
                }
            }
        }
        other => {
            out.push_str(&emit_inline_scalar(other));
            out.push('\n');
        }
    }
}

fn emit_inline_scalar(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => quote_yaml(s),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(s) => {
            // Keep the value a float on re-parse ("1" would read back as int).
            if s.contains('.') || s.contains(['e', 'E']) {
                s.clone()
            } else {
                format!("{s}.0")
            }
        }
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null => "null".into(),
        Yaml::Hash(h) if h.is_empty() => "{}".into(),
        Yaml::Array(a) if a.is_empty() => "[]".into(),
        other => scalar_repr(other),
    }
}

fn quote_yaml(s: &str) -> String {
    if plain_safe(s) {
        s.to_string()
    } else if s.contains('\r') || s.contains('\n') {
        let escaped = s
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t");
        format!("\"{escaped}\"")
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn plain_safe(s: &str) -> bool {
    static NUMERIC: OnceLock<Regex> = OnceLock::new();
    static TS: OnceLock<Regex> = OnceLock::new();
    if s.is_empty()
        || s.starts_with(' ')
        || s.ends_with(' ')
        || s.contains(": ")
        || s.contains(" #")
        || s.contains('\n')
        || s.contains('\r')
        || s.contains('\t')
        || s.ends_with(':')
    {
        return false;
    }
    if NUMERIC
        .get_or_init(|| {
            Regex::new(r"^[-+]?((\d+\.?\d*|\.\d+)([eE][-+]?\d+)?|0[xXoObB][0-9a-fA-F_]+)$")
                .expect("num regex")
        })
        .is_match(s)
    {
        return false;
    }
    if matches!(
        s.to_ascii_lowercase().as_str(),
        "null"
            | "~"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | ".inf"
            | "+.inf"
            | "-.inf"
            | ".nan"
    ) {
        return false;
    }
    if TS
        .get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2}([T ].*)?$").expect("ts regex"))
        .is_match(s)
    {
        return false;
    }
    !s.starts_with([
        '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
        '`',
    ])
}

// --- bundle ----------------------------------------------

/// Manages the `.knowledge/` directory tree of OKF concepts.
pub struct Bundle {
    pub root: PathBuf,
}

/// Resolve a path leniently (non-strict `Path.resolve()` semantics): canonicalize the
/// deepest existing ancestor and re-apply the remaining components.
pub(crate) fn resolve_lenient(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return cairn_store::paths::strip_verbatim(c);
    }
    let mut ancestor = p.parent();
    while let Some(a) = ancestor {
        if let Ok(base) = a.canonicalize() {
            let mut resolved = cairn_store::paths::strip_verbatim(base);
            if let Ok(tail) = p.strip_prefix(a) {
                for comp in tail.components() {
                    match comp {
                        std::path::Component::Normal(seg) => resolved.push(seg),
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
    p.to_path_buf()
}

impl Bundle {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn validate_concept_path(&self, concept_id: &str) -> Result<PathBuf, ToolError> {
        let root_abs = resolve_lenient(&self.root);
        let path = self.root.join(format!("{concept_id}.md"));
        let resolved = resolve_lenient(&path);
        if !resolved.starts_with(&root_abs) {
            return err(format!("concept_id escapes bundle root: {concept_id:?}"));
        }
        Ok(resolved)
    }

    /// Read a concept by its ID (path without .md, relative to root).
    pub fn read_concept(&self, concept_id: &str) -> Result<Concept, ToolError> {
        let path = self.validate_concept_path(concept_id)?;
        Concept::from_file(&path).map_err(|e| ToolError(e.to_string()))
    }

    /// The bundle-relative concept file path (escape-checked).
    pub fn concept_file(&self, concept_id: &str) -> Result<PathBuf, ToolError> {
        self.validate_concept_path(concept_id)
    }

    /// Write a concept at `<concept_id>.md`, invalidating the search index.
    pub fn write_concept(&self, concept: &mut Concept) -> Result<(), ToolError> {
        if concept.concept_id.is_empty() {
            return err("concept_id is required to write");
        }
        let path = self.validate_concept_path(&concept.concept_id)?;
        concept
            .to_file(&path)
            .map_err(|e| ToolError(format!("concept write failed: {e}")))?;
        self.update_log("write", &concept.concept_id);
        Ok(())
    }

    /// List concept IDs (relative, no .md), sorted; `index.md`/`log.md` skipped.
    pub fn list_concepts(&self, prefix: Option<&str>) -> Vec<String> {
        let mut ids = Vec::new();
        let Ok(root) = self.root.canonicalize() else {
            return ids;
        };
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "md") {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if name == "index.md" || name == "log.md" {
                        continue;
                    }
                    let rel = p
                        .strip_prefix(&root)
                        .expect("under root")
                        .with_extension("")
                        .to_string_lossy()
                        .replace('\\', "/");
                    if prefix.is_none_or(|pre| rel.starts_with(pre)) {
                        ids.push(rel);
                    }
                }
            }
        }
        ids.sort();
        ids
    }

    /// Concept id relative to the bundle root; already-relative ids pass through.
    pub fn relativize_id(&self, concept_id: &str) -> String {
        let p = Path::new(concept_id);
        if !p.is_absolute() {
            return concept_id.to_string();
        }
        match resolve_lenient(p).strip_prefix(resolve_lenient(&self.root)) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => concept_id.to_string(),
        }
    }

    /// Scored substring search over title/description/tags/body (lowercased counts).
    pub fn search(&self, query: &str, limit: Option<usize>) -> Result<Vec<Concept>, ToolError> {
        Ok(self
            .search_scored(query, None, limit)?
            .into_iter()
            .map(|(_, c)| c)
            .collect())
    }

    fn search_scored(
        &self,
        query: &str,
        prefix: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<(usize, Concept)>, ToolError> {
        let query_lower = query.to_lowercase();
        let mut results: Vec<(usize, Concept)> = Vec::new();
        for cid in self.list_concepts(prefix) {
            let concept = match self.read_concept(&cid) {
                Ok(c) => c,
                Err(_) => continue,
            };
            let tags_str = concept.tags.join(" ").to_lowercase();
            let score = count_sub(
                &concept.title.as_deref().unwrap_or_default().to_lowercase(),
                &query_lower,
            ) + count_sub(
                &concept
                    .description
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase(),
                &query_lower,
            ) + count_sub(&concept.body.to_lowercase(), &query_lower)
                + count_sub(&tags_str, &query_lower);
            if score > 0 {
                results.push((score, concept));
            }
        }
        results.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        results.truncate(limit.unwrap_or(usize::MAX));
        Ok(results)
    }

    fn update_log(&self, action: &str, concept_id: &str) {
        let log_path = self.root.join("log.md");
        let entry = format!("- {} | {action} | {concept_id}\n", iso_utc_now());
        use std::io::Write;
        match std::fs::OpenOptions::new().append(true).open(&log_path) {
            Ok(mut f) => {
                let _ = f.write_all(entry.as_bytes());
            }
            Err(_) => {
                let _ = std::fs::create_dir_all(&self.root);
                let _ = std::fs::write(&log_path, format!("# OKF Bundle Log\n\n{entry}"));
            }
        }
    }

    /// Advisory cross-process lock over bundle mutations.
    pub fn lock(&self) -> Result<BundleLockGuard<'_>, ToolError> {
        BundleLockGuard::acquire(self)
    }
}

const BUNDLE_LOCK_TIMEOUT_S: f64 = 5.0;
// The default timeout renders as str(5.0)
const BUNDLE_LOCK_TIMEOUT_TEXT: &str = "5.0";

thread_local! {
    static LOCK_DEPTH: std::cell::RefCell<std::collections::HashMap<String, u32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// RAII guard for the bundle mutation lock: flock on `.okf.lock`, reentrant
/// per thread (a nested acquire is a no-op).
pub struct BundleLockGuard<'a> {
    bundle: &'a Bundle,
    key: String,
    file: Option<std::fs::File>,
}

/// flock(2)-equivalent exclusive non-blocking take of the lock file.
fn flock_ex_nb(file: &std::fs::File) -> bool {
    // std try_lock is flock(LOCK_EX|LOCK_NB) on Unix and LockFileEx on Windows.
    file.try_lock().is_ok()
}

impl<'a> BundleLockGuard<'a> {
    fn acquire(bundle: &'a Bundle) -> Result<BundleLockGuard<'a>, ToolError> {
        let _ = std::fs::create_dir_all(&bundle.root);
        let key = resolve_lenient(&bundle.root).to_string_lossy().to_string();
        let mut nested = false;
        LOCK_DEPTH.with(|depth| {
            let mut depth = depth.borrow_mut();
            let entry = depth.entry(key.clone()).or_insert(0);
            if *entry > 0 {
                *entry += 1;
                nested = true;
            }
        });
        if nested {
            return Ok(BundleLockGuard {
                bundle,
                key,
                file: None,
            });
        }
        let lock_path = bundle.root.join(".okf.lock");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| ToolError(format!("{}: {e}", lock_path.display())))?;
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs_f64(BUNDLE_LOCK_TIMEOUT_S);
        loop {
            if flock_ex_nb(&file) {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return err(format!(
                    "Timed out after {BUNDLE_LOCK_TIMEOUT_TEXT}s waiting for the OKF \
                     bundle lock at {} -- another process is mutating {key}.",
                    lock_path.display()
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // set only once the flock is held: a failed acquire must not read as
        // nested later
        LOCK_DEPTH.with(|depth| depth.borrow_mut().insert(key.clone(), 1));
        Ok(BundleLockGuard {
            bundle,
            key,
            file: Some(file),
        })
    }
}

impl Drop for BundleLockGuard<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            LOCK_DEPTH.with(|depth| depth.borrow_mut().insert(self.key.clone(), 0));
        } else {
            LOCK_DEPTH.with(|depth| {
                if let Some(entry) = depth.borrow_mut().get_mut(&self.key) {
                    *entry = entry.saturating_sub(1);
                }
            });
        }
        let _ = self.bundle;
    }
}

fn count_sub(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack.matches(needle).count()
}

// --- memory store --------------------------------------

pub const TIERS: &[&str] = &["raw", "drafts", "tribal", "archived"];
pub const STANCES: &[&str] = &["preferred", "tentative", "contested"];
pub const TIER_ORDER: &[&str] = &["tribal", "drafts", "raw", "archived"];

fn tier_dir(tier: &str) -> &'static str {
    match tier {
        "raw" => "memory/raw",
        "drafts" => "memory/drafts",
        "tribal" => "memory/tribal",
        _ => "memory/archived",
    }
}

fn tier_type_prefix(tier: &str) -> &'static str {
    match tier {
        "raw" => "Raw",
        "drafts" => "Draft",
        "archived" => "Archived",
        _ => "Tribal",
    }
}

/// Map a memory score to a tier.
pub fn tier_for_score(score: f64) -> &'static str {
    if score < 0.3 {
        "raw"
    } else if score < 0.5 {
        "drafts"
    } else {
        "tribal"
    }
}

/// `round(x, 3)` via scale-and-round.
pub fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Validate a bounded agent id or return the error.
pub fn validate_agent_id(agent_id: &str) -> Result<String, ToolError> {
    static RE: OnceLock<Regex> = OnceLock::new();
    if agent_id.is_empty() {
        return err("agent id must be a non-empty string");
    }
    if agent_id.len() > 64 {
        return err("agent id exceeds 64 characters");
    }
    let re = RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9._-]+$").expect("agent id regex"));
    if !re.is_match(agent_id) {
        return err("agent id allows only [A-Za-z0-9._-]");
    }
    Ok(agent_id.to_string())
}

/// Relative-to-root form of a concept id.
pub fn rel_cid(bundle: &Bundle, concept_id: &str) -> String {
    let p = Path::new(concept_id);
    if !p.is_absolute() {
        return concept_id.to_string();
    }
    bundle.relativize_id(concept_id)
}

fn in_memory_dir(rel: &str) -> bool {
    rel == "memory/" || rel.starts_with("memory/")
}

fn in_memory_namespace(bundle: &Bundle, concept: &Concept) -> bool {
    in_memory_dir(&rel_cid(bundle, &concept.concept_id))
}

/// The bundle-relative candidate id for a memory reference: a `memory/…` id or
/// path passes through, anything else is looked up under `memory/`.
fn memory_ref_cid(path: &str) -> String {
    let bare = path.strip_suffix(".md").unwrap_or(path);
    if bare.starts_with("memory/") || bare.contains("/memory/") {
        bare.to_string()
    } else {
        format!("memory/{bare}")
    }
}

/// Parse a memory timestamp; naive or malformed input is rejected.
pub fn parse_memory_timestamp(ts: &str) -> Option<i64> {
    parse_iso_ts(ts, false)
}

/// Build a memory concept with lifecycle, stance, and supersession metadata.
#[allow(clippy::too_many_arguments)]
pub fn create_memory(
    type_: &str,
    title: &str,
    body: &str,
    resource: Option<&str>,
    confidence: f64,
    session_origin: Option<&str>,
    tags: Option<Vec<String>>,
    score: Option<f64>,
    supersedes: Option<Vec<String>>,
    stance: Option<&str>,
) -> Result<Concept, ToolError> {
    if let Some(s) = stance.filter(|s| !STANCES.contains(s)) {
        return err(format!(
            "stance must be one of preferred|tentative|contested, got {s:?}"
        ));
    }
    if !confidence.is_finite() {
        return err("confidence must be a finite number between 0 and 1");
    }
    let confidence = confidence.clamp(0.0, 1.0);
    let tier = tier_for_score(score.unwrap_or(confidence));
    let ts = iso_utc_now();
    let mut extensions: Vec<(String, Yaml)> = vec![
        (
            "memory_status".into(),
            ys(if tier == "drafts" { "draft" } else { tier }),
        ),
        (
            "memory_score".into(),
            Yaml::Real(fmt_score(score.unwrap_or(confidence))),
        ),
        (
            "memory_signals".into(),
            Yaml::Hash({
                let mut h = Hash::new();
                h.insert(ys("agent_confidence"), Yaml::Real(fmt_score(confidence)));
                h.insert(ys("freshness"), Yaml::Real("1.0".into()));
                h.insert(ys("staleness_days"), Yaml::Integer(0));
                h
            }),
        ),
        ("memory_tier".into(), ys(tier)),
        ("tier".into(), ys("asserted")),
        ("memory_type".into(), ys(type_)),
        ("session_origin".into(), ys(session_origin.unwrap_or(""))),
        (
            "promotion_history".into(),
            Yaml::Array(vec![Yaml::Hash({
                let mut h = Hash::new();
                h.insert(ys("date"), ys(&ts));
                h.insert(ys("action"), ys("captured"));
                h.insert(ys("score"), Yaml::Real(fmt_score(confidence)));
                h.insert(ys("tier"), ys(tier));
                h
            })]),
        ),
        ("memory_is_latest".into(), Yaml::Boolean(true)),
        (
            "memory_supersedes".into(),
            Yaml::Array(supersedes.unwrap_or_default().into_iter().map(ys).collect()),
        ),
        ("memory_superseded_by".into(), Yaml::Null),
    ];
    if let Some(s) = stance {
        extensions.push(("memory_stance".into(), ys(s)));
    }
    Ok(Concept {
        type_: format!("{}-{type_}", tier_type_prefix(tier)),
        title: Some(title.to_string()),
        description: Some(title.to_string()),
        resource: resource.map(str::to_string),
        tags: tags.unwrap_or_else(|| vec![type_.to_string()]),
        timestamp: Some(ts),
        body: body.to_string(),
        extensions,
        ..Default::default()
    })
}

/// `str()`-style float text ("0.578", "1.0").
pub fn fmt_score(x: f64) -> String {
    let r = round3(x);
    let s = format!("{r}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Write validity extensions + the indexed projection row.
pub fn write_validity(
    concept: &mut Concept,
    valid_from: &str,
    valid_until: Option<&str>,
    successor_symbol: Option<&str>,
    bundle: Option<&Bundle>,
    conn: Option<&Connection>,
) -> Result<(), ToolError> {
    if valid_from.is_empty() {
        return err("valid_from is required");
    }
    if concept.concept_id.is_empty() {
        return err("concept_id is required");
    }
    set_ext(&mut concept.extensions, "valid_from", ys(valid_from));
    set_or_remove(&mut concept.extensions, "valid_until", valid_until);
    set_or_remove(
        &mut concept.extensions,
        "successor_symbol",
        successor_symbol,
    );
    if let Some(bundle) = bundle {
        concept.concept_id = rel_cid(bundle, &concept.concept_id);
        bundle.write_concept(concept)?;
    }
    if let Some(conn) = conn {
        conn.execute(
            "INSERT INTO memory_validity (concept_id, valid_from, valid_until, successor_symbol) \
             VALUES (?, ?, ?, ?) ON CONFLICT(concept_id) DO UPDATE SET \
             valid_from = excluded.valid_from, valid_until = excluded.valid_until, \
             successor_symbol = excluded.successor_symbol",
            rusqlite::params![
                concept.concept_id,
                valid_from,
                valid_until,
                successor_symbol
            ],
        )
        .map_err(|e| ToolError(e.to_string()))?;
    }
    Ok(())
}

fn set_ext(ext: &mut Vec<(String, Yaml)>, key: &str, value: Yaml) {
    match ext.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => ext.push((key.to_string(), value)),
    }
}

fn set_or_remove(ext: &mut Vec<(String, Yaml)>, key: &str, value: Option<&str>) {
    match value {
        Some(v) => set_ext(ext, key, ys(v)),
        None => ext.retain(|(k, _)| k != key),
    }
}

/// Write a memory to its tier and move validity and old-file cleanup with it.
pub fn store_memory(
    concept: &mut Concept,
    bundle: &Bundle,
    tier: &str,
    old_id: Option<&str>,
    conn: Option<&Connection>,
) -> Result<String, ToolError> {
    let _lock = bundle.lock()?;
    let old_rel = old_id.map(|o| rel_cid(bundle, o));
    let keep_id = old_rel
        .as_ref()
        .is_some_and(|o| o.starts_with(&format!("{}/", tier_dir(tier))));
    if keep_id {
        // Same-tier re-store keeps the id so refs stay attached.
        concept.concept_id = old_rel.as_ref().expect("keep implies old").clone();
    } else {
        let slug = slugify(concept.title.as_deref().unwrap_or(""));
        let slug = if slug.is_empty() {
            "memory".to_string()
        } else {
            slug
        };
        concept.concept_id = if tier == "raw" {
            format!(
                "memory/raw/{}-{slug}-{}",
                iso_utc_date_now(),
                unique_suffix()
            )
        } else {
            format!("{}/{slug}-{}", tier_dir(tier), unique_suffix())
        };
    }
    apply_tier(concept, tier, old_id.is_none());
    let valid_from = concept
        .ext_str("valid_from")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| concept.timestamp.clone())
        .unwrap_or_else(iso_utc_now);
    let valid_until = concept
        .ext_str("valid_until")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let successor = concept
        .ext_str("successor_symbol")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let moved = old_rel.as_deref().is_some_and(|o| o != concept.concept_id);
    if let Err(e) = write_validity(
        concept,
        &valid_from,
        valid_until.as_deref(),
        successor.as_deref(),
        Some(bundle),
        conn,
    ) {
        // A failed store must not leave a newly written file behind.
        if !keep_id {
            let new_file = bundle.root.join(format!("{}.md", concept.concept_id));
            if new_file.exists() {
                let _ = std::fs::remove_file(&new_file);
            }
        }
        return Err(e);
    }
    if moved {
        let old_id = old_rel.expect("moved implies old");
        let old_file = bundle.root.join(format!("{old_id}.md"));
        if old_file.exists() {
            let _ = std::fs::remove_file(&old_file);
        }
        if let Some(conn) = conn {
            rekey_moved_memory(conn, &old_id, concept.concept_id.as_str(), false)?;
        }
        relink_supersession(bundle, &old_id, Some(concept.concept_id.as_str()))?;
    }
    Ok(concept.concept_id.clone())
}

/// Move SQLite rows (`memory_validity`, `memory_refs`, `memory_embeddings`) from `old_id` to `new_id`.
fn rekey_moved_memory(
    conn: &Connection,
    old_id: &str,
    new_id: &str,
    rekey_validity: bool,
) -> Result<(), ToolError> {
    if rekey_validity {
        conn.execute(
            "UPDATE memory_validity SET concept_id = ? WHERE concept_id = ?",
            rusqlite::params![new_id, old_id],
        )
        .map_err(|e| ToolError(e.to_string()))?;
    } else {
        conn.execute(
            "DELETE FROM memory_validity WHERE concept_id = ?",
            rusqlite::params![old_id],
        )
        .map_err(|e| ToolError(e.to_string()))?;
    }
    // Refs and embeddings follow the memory to its new id.
    conn.execute(
        "UPDATE memory_refs SET memory_path = ?3 \
         WHERE (memory_path = ?1 OR memory_path LIKE ?2 ESCAPE '\\')",
        rusqlite::params![old_id, format!("%/{}", escape_like(old_id)), new_id],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    conn.execute(
        "UPDATE memory_embeddings SET doc_id = ? WHERE doc_id = ?",
        rusqlite::params![new_id, old_id],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    Ok(())
}

/// Stamp the tier-derived metadata (`memory_tier`, `memory_status`, `type`),
/// set the capture entry's tier on a first store, and record an archive move.
fn apply_tier(concept: &mut Concept, tier: &str, capture: bool) {
    set_ext(&mut concept.extensions, "memory_tier", ys(tier));
    set_ext(
        &mut concept.extensions,
        "memory_status",
        ys(if tier == "drafts" { "draft" } else { tier }),
    );
    let memory_type = concept
        .ext_str("memory_type")
        .unwrap_or("decision")
        .to_string();
    concept.type_ = format!("{}-{memory_type}", tier_type_prefix(tier));
    if capture
        && let Some((_, Yaml::Array(items))) = concept
            .extensions
            .iter_mut()
            .find(|(k, _)| k == "promotion_history")
        && let Some(Yaml::Hash(first)) = items.first_mut()
        && first.get(&ys("action")) == Some(&ys("captured"))
    {
        first.insert(ys("tier"), ys(tier));
    }
    if tier == "archived" {
        let score = concept
            .ext_f64("memory_score")
            .filter(|s| s.is_finite())
            .unwrap_or(0.0);
        append_promotion(concept, "archived", score);
    }
}

/// Point every memory's supersession links at `old_id` to `new_id`, or clear
/// them (`None`) when the successor is gone.
fn relink_supersession(
    bundle: &Bundle,
    old_id: &str,
    new_id: Option<&str>,
) -> Result<(), ToolError> {
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(mut concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let mut changed = false;
        if concept
            .ext_str("memory_superseded_by")
            .is_some_and(|s| rel_cid(bundle, s) == old_id)
        {
            match new_id {
                Some(new_id) => {
                    set_ext(&mut concept.extensions, "memory_superseded_by", ys(new_id))
                }
                None => {
                    concept
                        .extensions
                        .retain(|(k, _)| k != "memory_superseded_by");
                    set_ext(
                        &mut concept.extensions,
                        "memory_is_latest",
                        Yaml::Boolean(true),
                    );
                }
            }
            changed = true;
        }
        let before: Vec<String> = match concept.ext("memory_supersedes") {
            Some(Yaml::Array(items)) => items
                .iter()
                .map(|i| str_of(Some(i)).unwrap_or_default())
                .collect(),
            _ => Vec::new(),
        };
        let after: Vec<String> = before
            .iter()
            .filter_map(|s| match new_id {
                Some(new_id) if rel_cid(bundle, s) == old_id => Some(new_id.to_string()),
                None if rel_cid(bundle, s) == old_id => None,
                _ => Some(s.clone()),
            })
            .collect();
        if after != before {
            set_ext(
                &mut concept.extensions,
                "memory_supersedes",
                Yaml::Array(after.into_iter().map(ys).collect()),
            );
            changed = true;
        }
        if changed {
            concept.concept_id = cid;
            bundle.write_concept(&mut concept)?;
        }
    }
    Ok(())
}

/// Read a memory-namespaced concept by full concept id or path.
pub fn get_memory(bundle: &Bundle, path: &str) -> Result<Option<Concept>, ToolError> {
    let bare = path.strip_suffix(".md").unwrap_or(path);
    let concept = match bundle.read_concept(&memory_ref_cid(path)) {
        Ok(c) => Some(c),
        Err(_) => bundle.read_concept(bare).ok(),
    };
    Ok(concept.filter(|c| in_memory_namespace(bundle, c)))
}

/// List memory concepts, optionally filtered by tier or tag.
pub fn list_memories(bundle: &Bundle, tier: Option<&str>, tag: Option<&str>) -> Vec<Concept> {
    let prefix = tier.map_or_else(|| "memory/".to_string(), |t| format!("{}/", tier_dir(t)));
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some(&prefix)) {
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if tag.is_some_and(|tag| !c.tags.iter().any(|t| t == tag)) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Delete only a memory-namespaced concept and its exact reference rows.
pub fn delete_memory(
    bundle: &Bundle,
    memory_path: &str,
    conn: Option<&Connection>,
) -> Result<bool, ToolError> {
    if memory_path.contains("..") {
        return Ok(false);
    }
    let _lock = bundle.lock()?;
    let (concept_id, rel) = match get_memory(bundle, memory_path)? {
        Some(c) => (c.concept_id.clone(), rel_cid(bundle, &c.concept_id)),
        // An unread concept is deletable only when its path resolves under memory/.
        None => {
            let bare = memory_path.strip_suffix(".md").unwrap_or(memory_path);
            let cid = if is_promoted_memory(bare) {
                bare.to_string()
            } else {
                memory_ref_cid(memory_path)
            };
            let Ok(file) = bundle.validate_concept_path(&cid) else {
                return Ok(false);
            };
            let concept_id = file.with_extension("").to_string_lossy().to_string();
            let rel = rel_cid(bundle, &concept_id);
            (concept_id, rel)
        }
    };
    if !in_memory_dir(&rel) && !is_promoted_memory(&rel) {
        return Ok(false);
    }
    let Ok(file_path) = bundle.validate_concept_path(&rel) else {
        return Ok(false);
    };
    if !file_path.exists() {
        return Ok(false);
    }
    relink_supersession(bundle, &rel, None)?;
    std::fs::remove_file(&file_path).map_err(|e| ToolError(e.to_string()))?;
    if let Some(conn) = conn {
        delete_memory_rows(bundle, &concept_id, conn)?;
    }
    Ok(true)
}

fn delete_memory_rows(
    bundle: &Bundle,
    concept_id: &str,
    conn: &Connection,
) -> Result<(), ToolError> {
    let rel = rel_cid(bundle, concept_id);
    // Refs also drop rows keyed by any absolute-path form of the id.
    conn.execute(
        "DELETE FROM memory_refs WHERE memory_path IN (?1, ?2) OR memory_path LIKE ?3 ESCAPE '\\'",
        rusqlite::params![rel, concept_id, format!("%/{}", escape_like(&rel))],
    )
    .map_err(|e| ToolError(e.to_string()))?;
    let mut ids = vec![rel];
    if ids[0] != concept_id {
        ids.push(concept_id.to_string());
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let params: Vec<&str> = ids.iter().map(String::as_str).collect();
    for (table, column) in [
        ("memory_validity", "concept_id"),
        ("memory_embeddings", "doc_id"),
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE {column} IN ({placeholders})"),
            rusqlite::params_from_iter(params.iter()),
        )
        .map_err(|e| ToolError(e.to_string()))?;
    }
    Ok(())
}

/// Move a memory to a strictly lower tier and return its new path.
pub fn demote_memory(
    bundle: &Bundle,
    memory_path: &str,
    target_tier: &str,
    conn: Option<&Connection>,
) -> Result<Option<String>, ToolError> {
    let _lock = bundle.lock()?;
    let Some(mut concept) = get_memory(bundle, memory_path)? else {
        return Ok(None);
    };
    let current = concept
        .ext_str("memory_tier")
        .unwrap_or("drafts")
        .to_string();
    let (Some(ti), Some(ci)) = (
        TIER_ORDER.iter().position(|t| *t == target_tier),
        TIER_ORDER.iter().position(|t| *t == current),
    ) else {
        return Ok(None);
    };
    if ti <= ci {
        return Ok(None);
    }
    let old_id = rel_cid(bundle, &concept.concept_id);
    set_ext(&mut concept.extensions, "memory_tier", ys(target_tier));
    let new_id = store_memory(&mut concept, bundle, target_tier, Some(&old_id), conn)?;
    Ok(Some(new_id))
}

/// Promote a memory to compass or wiki and return its new concept id.
pub fn promote_memory(
    bundle: &Bundle,
    memory_path: &str,
    conn: Option<&Connection>,
) -> Result<Option<String>, ToolError> {
    let _lock = bundle.lock()?;
    let mut concept = match get_memory(bundle, memory_path)? {
        Some(c) => c,
        None => return Ok(None),
    };
    let mtype = concept
        .ext_str("memory_type")
        .unwrap_or("decision")
        .to_string();
    let compass_bound = matches!(
        mtype.as_str(),
        "decision" | "pattern" | "mistake" | "workaround"
    );
    let unique = unique_suffix();
    let title_slug = slugify(concept.title.as_deref().unwrap_or(""));
    let new_id = if compass_bound {
        format!("compass/promoted-{title_slug}-{unique}")
    } else {
        format!("wiki/features/promoted-{title_slug}-{unique}")
    };
    concept.type_ = if compass_bound {
        "Compass".to_string()
    } else {
        "Wiki-Feature".to_string()
    };
    set_ext(&mut concept.extensions, "memory_status", ys("canonical"));
    concept.extensions.retain(|(k, _)| k != "memory_tier");
    let old_id = rel_cid(bundle, &concept.concept_id);
    concept.concept_id = new_id.clone();
    let score = concept.ext_f64("memory_score").unwrap_or(0.0);
    append_promotion(&mut concept, "force_promote", score);
    bundle.write_concept(&mut concept)?;
    if let Some(conn) = conn {
        rekey_moved_memory(conn, &old_id, &new_id, true)?;
    }
    relink_supersession(bundle, &old_id, Some(&new_id))?;
    let old_file = bundle.root.join(format!("{old_id}.md"));
    if old_file.exists() {
        let _ = std::fs::remove_file(&old_file);
    }
    Ok(Some(new_id))
}

/// The deterministic critic's fixed score when no LLM critic is wired.
pub const DEFAULT_CRITIC_SCORE: f64 = 0.5;

fn append_promotion(concept: &mut Concept, action: &str, score: f64) {
    let entry = Yaml::Hash({
        let mut h = Hash::new();
        h.insert(ys("date"), ys(iso_utc_now()));
        h.insert(ys("action"), ys(action));
        h.insert(ys("score"), Yaml::Real(fmt_score(score)));
        h
    });
    match concept
        .extensions
        .iter_mut()
        .find(|(k, _)| k == "promotion_history")
    {
        Some((_, Yaml::Array(items))) => items.push(entry),
        Some(slot) => slot.1 = Yaml::Array(vec![entry]),
        None => concept
            .extensions
            .push(("promotion_history".into(), Yaml::Array(vec![entry]))),
    }
}

/// `memory_refs` rows are keyed by the bundle-relative memory id; a row written
/// under an absolute path still matches through its relative suffix.
const MEMORY_PATH_MATCH: &str = "(memory_path = ?1 OR memory_path LIKE ?2 ESCAPE '\\')";

/// The predicate + params selecting one concept's `memory_refs` rows in either
/// stored form (bundle-relative or absolute path).
fn memory_refs_match(concept_id: &str) -> Option<(String, Vec<String>)> {
    if concept_id.is_empty() {
        return None;
    }
    // Stored rows and the relative suffix are `/`-separated; an id may carry `\`.
    let concept_id = concept_id.replace('\\', "/");
    let rel = if Path::new(&concept_id).is_absolute() {
        concept_id.find("memory/").map(|pos| &concept_id[pos..])
    } else {
        Some(concept_id.as_str())
    };
    Some(match rel {
        None => ("memory_path = ?1".to_string(), vec![concept_id.to_string()]),
        Some(rel) if rel == concept_id => (
            MEMORY_PATH_MATCH.to_string(),
            vec![rel.to_string(), format!("%/{}", escape_like(rel))],
        ),
        Some(rel) => (
            "(memory_path = ?1 OR memory_path = ?2 OR memory_path LIKE ?3 ESCAPE '\\')".to_string(),
            vec![
                concept_id.to_string(),
                rel.to_string(),
                format!("%/{}", escape_like(rel)),
            ],
        ),
    })
}

/// Borrowed SQL values for a slice of owned strings.
fn sql_values(params: &[String]) -> Vec<&dyn rusqlite::ToSql> {
    params.iter().map(|p| p as &dyn rusqlite::ToSql).collect()
}

/// The most recent memory_refs row's referenced_at for one memory path.
fn last_recalled(conn: &Connection, memory_path: &str) -> Option<String> {
    let (predicate, params) = memory_refs_match(memory_path)?;
    let params = sql_values(&params);
    conn.query_row(
        &format!("SELECT MAX(referenced_at) FROM memory_refs WHERE {predicate}"),
        params.as_slice(),
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

fn age_days(ts: &str) -> f64 {
    let Some(secs) = parse_memory_timestamp(ts) else {
        return 0.0;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (now - secs) as f64 / 86_400.0
}

/// Expire raw and stale tribal memories into the archived tier.
pub fn decay(
    bundle: &Bundle,
    raw_max_days: i64,
    tribal_max_stale: i64,
    conn: Option<&Connection>,
) -> Result<(usize, usize), ToolError> {
    let _lock = bundle.lock()?;
    let mut expired = 0;
    let mut archived = 0;
    for concept in list_memories(bundle, Some("raw"), None) {
        let expire = concept
            .timestamp
            .as_deref()
            .is_some_and(|ts| age_days(ts) > raw_max_days as f64);
        if expire {
            let mut c = concept;
            let old_id = c.concept_id.clone();
            store_memory(&mut c, bundle, "archived", Some(&old_id), conn)?;
            expired += 1;
        }
    }
    for concept in list_memories(bundle, Some("tribal"), None) {
        // A memory that is still recalled stays: staleness runs from the last
        // recall, falling back to the creation timestamp when never recalled.
        let last_seen = conn
            .and_then(|conn| last_recalled(conn, &rel_cid(bundle, &concept.concept_id)))
            .or_else(|| concept.timestamp.clone());
        let stale = last_seen
            .as_deref()
            .is_some_and(|ts| age_days(ts) > tribal_max_stale as f64);
        if stale {
            let mut c = concept;
            let old_id = c.concept_id.clone();
            store_memory(&mut c, bundle, "archived", Some(&old_id), conn)?;
            archived += 1;
        }
    }
    Ok((expired, archived))
}

// --- stance reflect -------------------------------------

/// Reflect outcome counts (`reflect_store` summary).
pub struct ReflectSummary {
    pub changed: usize,
    pub unchanged: usize,
    pub contested: usize,
}

/// Recompute stance keys from supersession and citation evidence; idempotent.
pub fn reflect_store(bundle: &Bundle, conn: &Connection) -> Result<ReflectSummary, ToolError> {
    let mut summary = ReflectSummary {
        changed: 0,
        unchanged: 0,
        contested: 0,
    };
    let mut memo: HashMap<String, bool> = HashMap::new();
    let _lock = bundle.lock()?;
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(mut concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_.is_empty() {
            summary.unchanged += 1;
            continue;
        }
        let (changed, final_stance) = reflect_one(bundle, conn, &mut concept, &mut memo)?;
        if changed {
            concept.concept_id = cid;
            bundle.write_concept(&mut concept)?;
            summary.changed += 1;
        } else {
            summary.unchanged += 1;
        }
        if final_stance.as_deref() == Some("contested") {
            summary.contested += 1;
        }
    }
    Ok(summary)
}

fn has_refs(concept: &Concept) -> bool {
    !extract_file_refs(&concept.body).is_empty() || !extract_symbol_refs(&concept.body).is_empty()
}

fn read_peer(bundle: &Bundle, edge: &str) -> Option<Concept> {
    let cid = edge.strip_suffix(".md").unwrap_or(edge);
    bundle.read_concept(cid).ok()
}

fn shares_verified_symbol_ref(
    conn: &Connection,
    a: &Concept,
    b: &Concept,
    memo: &mut HashMap<String, bool>,
) -> Result<bool, ToolError> {
    let a_refs: HashSet<String> = extract_symbol_refs(&a.body).into_iter().collect();
    let b_refs: HashSet<String> = extract_symbol_refs(&b.body).into_iter().collect();
    let mut shared: Vec<String> = a_refs.intersection(&b_refs).cloned().collect();
    shared.sort();
    for ref_ in shared {
        if !memo.contains_key(&ref_) {
            let verified = symbol_exists(conn, &ref_).map_err(|e| ToolError(e.to_string()))?;
            memo.insert(ref_.clone(), verified);
        }
        if memo[&ref_] {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One reflect pass over a concept; mutates stance/baseline keys only.
fn reflect_one(
    bundle: &Bundle,
    conn: &Connection,
    concept: &mut Concept,
    memo: &mut HashMap<String, bool>,
) -> Result<(bool, Option<String>), ToolError> {
    let peer = concept
        .ext_str("memory_superseded_by")
        .and_then(|edge| read_peer(bundle, edge));
    let has_refs = has_refs(concept);
    let fraction = round3(graph_verification(concept, conn).map_err(|e| ToolError(e.to_string()))?);
    let recorded = concept.ext_f64("memory_refs_baseline");
    let verdict = if let Some(peer) = &peer
        && shares_verified_symbol_ref(conn, concept, peer, memo)?
    {
        Some(("contested", Some(peer.concept_id.clone())))
    } else if has_refs {
        if let Some(baseline) = recorded
            && fraction < baseline
        {
            Some(("tentative", None))
        } else if fraction >= 1.0 {
            Some(("preferred", None))
        } else {
            None
        }
    } else {
        None
    };

    let mut changed = false;
    if has_refs {
        // Seeding cannot fire the drop rule; a present baseline only rises.
        let updated = recorded.map_or(fraction, |r| r.max(fraction));
        if Some(updated) != recorded {
            set_ext(
                &mut concept.extensions,
                "memory_refs_baseline",
                Yaml::Real(fmt_score(updated)),
            );
            changed = true;
        }
    }
    if let Some((verdict, _)) = &verdict
        && concept.ext_str("memory_stance") != Some(verdict)
    {
        set_ext(&mut concept.extensions, "memory_stance", ys(*verdict));
        changed = true;
    }
    match verdict {
        Some(("contested", Some(ref peer_id))) => {
            let peer_rel = rel_cid(bundle, peer_id);
            if concept.ext_str("memory_stance_peer") != Some(peer_rel.as_str()) {
                set_ext(&mut concept.extensions, "memory_stance_peer", ys(&peer_rel));
                changed = true;
            }
        }
        _ => {
            // The peer key is reflect-owned: drop it whenever no contested
            // verdict holds, even when no verdict fired at all.
            if concept
                .extensions
                .iter()
                .any(|(k, _)| k == "memory_stance_peer")
            {
                concept
                    .extensions
                    .retain(|(k, _)| k != "memory_stance_peer");
                changed = true;
            }
        }
    }
    let final_stance = match verdict {
        Some((verdict, _)) => Some(verdict.to_string()),
        None => concept.ext_str("memory_stance").map(str::to_string),
    };
    Ok((changed, final_stance))
}

// --- evolve + batch critic ---------------------------

/// Evolve outcome: stored path, tier, score, and the superseded id.
pub struct EvolveResult {
    pub path: String,
    pub tier: String,
    pub score: f64,
    pub superseded: String,
}

/// Create a redacted revision that supersedes `memory_path` (`evolve_memory`).
pub fn evolve_memory(
    conn: &Connection,
    bundle: &Bundle,
    memory_path: &str,
    new_title: Option<&str>,
    new_body: Option<&str>,
) -> Result<Option<EvolveResult>, ToolError> {
    let new_body = new_body.map(strip_private_data);
    let new_title = new_title.map(strip_private_data);
    let _lock = bundle.lock()?;
    let Some(old) = get_memory(bundle, memory_path)? else {
        return Ok(None);
    };
    let mtype = old.ext_str("memory_type").unwrap_or("decision").to_string();
    let norm_old = rel_cid(bundle, &old.concept_id);
    let old_chain: Vec<String> = match old.ext("memory_supersedes") {
        Some(Yaml::Array(items)) => items
            .iter()
            .map(|i| rel_cid(bundle, &str_of(Some(i)).unwrap_or_default()))
            .collect(),
        _ => Vec::new(),
    };
    let mut chain = vec![norm_old];
    chain.extend(old_chain);
    let confidence = signal_of(&old, "agent_confidence").unwrap_or(0.7);
    let title = new_title
        .filter(|t| !t.is_empty())
        .or_else(|| old.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "memory".to_string());
    let body = new_body
        .filter(|b| !b.is_empty())
        .or_else(|| Some(old.body.clone()))
        .filter(|b| !b.is_empty())
        .unwrap_or_default();
    let mut concept = create_memory(
        &mtype,
        &title,
        &body,
        old.resource.as_deref(),
        confidence,
        None,
        Some(old.tags.clone()),
        None,
        Some(chain),
        None,
    )?;
    let signals = score_memory(&concept, conn)?;
    apply_score(&mut concept, &signals);
    seed_refs_baseline(&mut concept, &signals);
    let tier = tier_for_score(signals["score"]).to_string();
    append_promotion(&mut concept, "evolve", signals["score"]);
    let new_path = store_memory(&mut concept, bundle, &tier, None, Some(conn))?;
    mark_superseded(bundle, &old.concept_id, &new_path)?;
    Ok(Some(EvolveResult {
        path: new_path,
        tier,
        score: signals["score"],
        superseded: old.concept_id,
    }))
}

/// Batch-critic outcome counts.
pub struct BatchCriticResult {
    pub processed: usize,
    pub tribal: usize,
    pub dropped: usize,
    pub remaining_drafts: usize,
}

/// Run the deterministic critic over queued drafts; promote, drop, or keep.
pub fn batch_critic(conn: &Connection, bundle: &Bundle) -> Result<BatchCriticResult, ToolError> {
    let _lock = bundle.lock()?;
    let drafts = list_memories(bundle, Some("drafts"), None);
    let mut out = BatchCriticResult {
        processed: drafts.len(),
        tribal: 0,
        dropped: 0,
        remaining_drafts: 0,
    };
    for mut concept in drafts {
        if concept.type_.is_empty() {
            out.remaining_drafts += 1;
            continue;
        }
        let mut signals = score_memory(&concept, conn)?;
        signals.insert("critic_score".to_string(), round3(DEFAULT_CRITIC_SCORE));
        let score = round3(compute_score(&signals));
        signals.insert("score".to_string(), score);
        apply_score(&mut concept, &signals);
        let new_tier = tier_for_score(score);
        let old_id = concept.concept_id.clone();
        let decision = if score < 0.3 {
            "archive"
        } else if new_tier == "tribal" {
            "promote"
        } else {
            "keep_draft"
        };
        append_promotion(&mut concept, decision, score);
        let tier = match decision {
            "archive" => {
                out.dropped += 1;
                "archived"
            }
            "promote" => {
                out.tribal += 1;
                "tribal"
            }
            _ => {
                out.remaining_drafts += 1;
                "drafts"
            }
        };
        let _ = store_memory(&mut concept, bundle, tier, Some(&old_id), Some(conn))?;
    }
    Ok(out)
}

// --- consolidate -----------------------------------------

/// Merge same-title raw memories into unified tribal knowledge, archiving
/// their sources; returns the archived source count.
pub fn consolidate_memories(
    bundle: &Bundle,
    conn: Option<&Connection>,
) -> Result<usize, ToolError> {
    let _lock = bundle.lock()?;
    let raw_ids = bundle.list_concepts(Some("memory/raw"));
    if raw_ids.len() < 2 {
        return Ok(0);
    }
    let mut concepts = Vec::new();
    for cid in &raw_ids {
        if let Ok(c) = bundle.read_concept(cid) {
            concepts.push(c);
        }
    }
    // Insertion-ordered groups keyed by the lowercased title.
    let mut groups: Vec<(String, Vec<Concept>)> = Vec::new();
    for c in concepts {
        let key = c.title.as_deref().unwrap_or("").trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push(c),
            None => groups.push((key, vec![c])),
        }
    }
    let mut consolidated = 0usize;
    for (title_key, group) in groups {
        if group.len() < 2 {
            continue;
        }
        let primary = &group[0];
        let mut merged_body_lines = vec![primary.body.clone()];
        for c in &group[1..] {
            if !c.body.is_empty() && !merged_body_lines.contains(&c.body) {
                merged_body_lines.push(c.body.clone());
            }
        }
        let new_title = primary
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| title_case(&title_key));
        let mut tags: Vec<String> = Vec::new();
        for c in &group {
            for t in &c.tags {
                if !tags.contains(t) {
                    tags.push(t.clone());
                }
            }
        }
        let mtype = primary
            .ext_str("memory_type")
            .unwrap_or("decision")
            .to_string();
        let best_score = group
            .iter()
            .filter_map(|c| c.ext_f64("memory_score"))
            .fold(0.0f64, f64::max);
        let mut unified = create_memory(
            &mtype,
            &new_title,
            &merged_body_lines.join("\n\n---\n\n"),
            primary.resource.as_deref(),
            signal_of(primary, "agent_confidence").unwrap_or(0.5),
            None,
            Some(tags),
            Some(best_score),
            None,
            None,
        )?;
        unified.description = Some(
            primary
                .description
                .clone()
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| format!("Consolidated memory for {new_title}")),
        );
        let unified_id = store_memory(&mut unified, bundle, "tribal", None, conn)?;
        let mut archived_ids = Vec::new();
        for source in &group {
            let old_id = rel_cid(bundle, &source.concept_id);
            let mut source = source.clone();
            set_ext(
                &mut source.extensions,
                "memory_is_latest",
                Yaml::Boolean(false),
            );
            set_ext(
                &mut source.extensions,
                "memory_superseded_by",
                ys(&unified_id),
            );
            archived_ids.push(store_memory(
                &mut source,
                bundle,
                "archived",
                Some(&old_id),
                conn,
            )?);
        }
        set_ext(
            &mut unified.extensions,
            "consolidated_from",
            Yaml::Array(archived_ids.into_iter().map(ys).collect()),
        );
        bundle.write_concept(&mut unified)?;
        consolidated += group.len();
    }
    Ok(consolidated)
}

// --- scoring ------------------------------------------

/// Fraction of backtick-quoted file/symbol refs that exist in the graph.
pub fn graph_verification(concept: &Concept, conn: &Connection) -> Result<f64, rusqlite::Error> {
    let body = &concept.body;
    let file_refs = extract_file_refs(body);
    let symbol_refs = extract_symbol_refs(body);
    let total = file_refs.len() + symbol_refs.len();
    if total == 0 {
        // An unverifiable body is mid-trust, not fully verified.
        return Ok(0.5);
    }
    let mut verified = 0;
    for r in &file_refs {
        if file_exists(conn, r)? {
            verified += 1;
        }
    }
    for r in &symbol_refs {
        if symbol_exists(conn, r)? {
            verified += 1;
        }
    }
    Ok(verified as f64 / total as f64)
}

fn cross_session_refs(concept: &Concept, conn: &Connection) -> Result<i64, rusqlite::Error> {
    let Some((predicate, params)) = memory_refs_match(&concept.concept_id) else {
        return Ok(0);
    };
    let params = sql_values(&params);
    conn.query_row(
        &format!("SELECT COUNT(DISTINCT session_id) FROM memory_refs WHERE {predicate}"),
        params.as_slice(),
        |r| r.get(0),
    )
}

fn freshness(concept: &Concept) -> f64 {
    let Some(ts) = concept.timestamp.as_deref().or_else(|| {
        concept.ext("timestamp").and_then(|v| match v {
            Yaml::String(s) => Some(s.as_str()),
            _ => None,
        })
    }) else {
        return 0.5;
    };
    if concept.ext_str("doc_source") == Some("manual") {
        return 1.0;
    }
    let Some(secs) = parse_memory_timestamp(ts) else {
        return 0.5;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = (now - secs) as f64 / 86_400.0;
    let mtype = concept.ext_str("memory_type").unwrap_or("decision");
    let half_life: f64 = match mtype {
        "pattern" | "mistake" | "workaround" => 270.0,
        _ => 90.0,
    };
    let lam = std::f64::consts::LN_2 / half_life;
    (-lam * days).exp()
}

fn reinforcement(concept: &Concept, conn: &Connection) -> Result<f64, rusqlite::Error> {
    let Some((predicate, params)) = memory_refs_match(&concept.concept_id) else {
        return Ok(0.0);
    };
    let params = sql_values(&params);
    let rows: Vec<String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT referenced_at FROM memory_refs WHERE {predicate}"
        ))?;
        let mapped = stmt.query_map(params.as_slice(), |r| r.get::<_, String>(0))?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };
    if rows.is_empty() {
        return Ok(0.0);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let sigma = 0.3;
    let mut boost = 0.0;
    for ts in rows {
        if let Some(secs) = parse_iso_ts(&ts, true) {
            let days_since = (now - secs) as f64 / 86_400.0;
            if days_since > 0.0 {
                boost += 1.0 / days_since;
            }
        }
    }
    Ok((boost * sigma).min(1.0))
}

fn authority(concept: &Concept) -> f64 {
    if concept.ext_str("doc_source") == Some("manual") {
        1.0
    } else {
        0.5
    }
}

/// One `memory_signals` value as a finite float.
fn signal_of(concept: &Concept, key: &str) -> Option<f64> {
    match concept.ext("memory_signals") {
        Some(Yaml::Hash(h)) => h.get(&ys(key)).and_then(|x| match x {
            Yaml::Real(s) => s.parse().ok(),
            Yaml::Integer(i) => Some(*i as f64),
            _ => None,
        }),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

/// Scoring signals + weighted score (`score_memory`).
pub fn score_memory(
    concept: &Concept,
    conn: &Connection,
) -> Result<HashMap<String, f64>, ToolError> {
    let agent_confidence = signal_of(concept, "agent_confidence")
        .unwrap_or_else(|| concept.ext_f64("memory_score").unwrap_or(0.5));
    let graph_v = graph_verification(concept, conn).map_err(|e| ToolError(e.to_string()))?;
    let refs = cross_session_refs(concept, conn).map_err(|e| ToolError(e.to_string()))?;
    let refs_signal = (refs as f64 / 5.0).min(1.0);
    let critic = signal_of(concept, "critic_score").unwrap_or(0.5);
    let fresh = freshness(concept);
    let reinforce = reinforcement(concept, conn).map_err(|e| ToolError(e.to_string()))?;
    let mut signals = HashMap::new();
    signals.insert("graph_verification".to_string(), round3(graph_v));
    signals.insert("cross_session_refs".to_string(), refs as f64);
    signals.insert("cross_session_refs_signal".to_string(), round3(refs_signal));
    signals.insert("agent_confidence".to_string(), round3(agent_confidence));
    signals.insert("critic_score".to_string(), round3(critic));
    signals.insert("freshness".to_string(), round3(fresh));
    signals.insert("reinforcement".to_string(), round3(reinforce));
    signals.insert("authority".to_string(), round3(authority(concept)));
    signals.insert("score".to_string(), round3(compute_score(&signals)));
    Ok(signals)
}

/// Apply the weighted formula to an already-computed signals dict.
/// Weights sum to 1.0: a ref-less memory at default confidence and critic
/// score lands in drafts (< 0.5), not tribal.
pub fn compute_score(signals: &HashMap<String, f64>) -> f64 {
    0.30 * signals["graph_verification"]
        + 0.25 * signals["cross_session_refs_signal"]
        + 0.20 * signals["agent_confidence"]
        + 0.15 * signals.get("critic_score").copied().unwrap_or(0.5)
        + 0.05 * signals["freshness"]
        + 0.05 * signals.get("reinforcement").copied().unwrap_or(0.0)
}

fn apply_score(concept: &mut Concept, signals: &HashMap<String, f64>) {
    let mut sig = Hash::new();
    for key in [
        "graph_verification",
        "cross_session_refs",
        "agent_confidence",
        "critic_score",
        "freshness",
        "reinforcement",
        "authority",
    ] {
        sig.insert(ys(key), Yaml::Real(fmt_score(signals[key])));
    }
    set_ext(&mut concept.extensions, "memory_signals", Yaml::Hash(sig));
    // The raw signals["score"] (score_memory rounds, batch_critic's rescore does not).
    let score_text = format!("{}", signals["score"]);
    let score_text = if score_text.contains('.') {
        score_text
    } else {
        format!("{score_text}.0")
    };
    set_ext(
        &mut concept.extensions,
        "memory_score",
        Yaml::Real(score_text),
    );
}

fn seed_refs_baseline(concept: &mut Concept, signals: &HashMap<String, f64>) {
    let body_refs =
        extract_file_refs(&concept.body).len() + extract_symbol_refs(&concept.body).len();
    if body_refs > 0 {
        set_ext(
            &mut concept.extensions,
            "memory_refs_baseline",
            Yaml::Real(fmt_score(signals["graph_verification"])),
        );
    }
}

// --- search_memory ----------------------------------

fn parse_instant(value: &str) -> Option<i64> {
    parse_iso_ts(value, true)
}

fn bound_key(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(_) | Yaml::Real(_) | Yaml::Integer(_) => {
            parse_instant(&scalar_repr(value)).map(instant_key)
        }
        _ => None,
    }
}

fn valid_at(concept: &Concept, query_key: &str) -> bool {
    if concept
        .ext("valid_from")
        .and_then(bound_key)
        .is_some_and(|vf| vf.as_str() > query_key)
    {
        return false;
    }
    if concept
        .ext("valid_until")
        .and_then(bound_key)
        .is_some_and(|vu| vu.as_str() <= query_key)
    {
        return false;
    }
    true
}

/// True when `concept` is both the latest version and valid at `query_key`.
pub fn memory_is_current(concept: &Concept, query_key: &str) -> bool {
    concept.ext_bool("memory_is_latest").unwrap_or(true) && valid_at(concept, query_key)
}

fn visible(
    concept: &Concept,
    tier: Option<&str>,
    include_superseded: bool,
    query_key: &str,
) -> bool {
    if tier.is_some_and(|t| !concept.ext_str("memory_tier").unwrap_or("").starts_with(t)) {
        return false;
    }
    if !include_superseded && !concept.ext_bool("memory_is_latest").unwrap_or(true) {
        return false;
    }
    valid_at(concept, query_key)
}

/// Record sanitized memory references in one best-effort transaction.
pub fn record_references_batch(conn: &Connection, refs: &[(String, String)], session_id: &str) {
    if refs.is_empty() {
        return;
    }
    let now = iso_utc_now();
    let insert_all = |c: &Connection| {
        for (memory_path, context) in refs {
            let context = strip_private_data(context);
            let context: String = context.chars().take(200).collect();
            let _ = c.execute(
                "INSERT INTO memory_refs (id, memory_path, session_id, referenced_at, context) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![unique_ref_id(), memory_path, session_id, now, context],
            );
        }
    };
    if let Ok(tx) = conn.unchecked_transaction() {
        insert_all(&tx);
        let _ = tx.commit();
    } else {
        insert_all(conn);
    }
}

fn lexical_memory_match(concepts: Vec<Concept>, query: &str) -> Vec<Concept> {
    let stop: HashSet<&str> = BASE_STOP_WORDS.iter().copied().collect();
    let tokens: Vec<String> = simple_tokenize(query, None)
        .into_iter()
        .filter(|t| !stop.contains(t.as_str()))
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, Concept)> = Vec::new();
    for c in concepts {
        let hay = format!(
            "{} {} {}",
            c.title.as_deref().unwrap_or_default(),
            c.description.as_deref().unwrap_or_default(),
            c.body
        )
        .to_lowercase();
        let hits = tokens.iter().filter(|t| hay.contains(t.as_str())).count();
        if hits > 0 {
            scored.push((hits, c));
        }
    }
    scored.sort_by_key(|(hits, _concept)| std::cmp::Reverse(*hits));
    scored.into_iter().map(|(_, c)| c).collect()
}

/// Search memories ranked by fused lexical + semantic matches (semantic gated
/// on the memory embedding table).
#[allow(clippy::too_many_arguments)]
pub fn search_memory(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    tier: Option<&str>,
    session_id: Option<&str>,
    include_superseded: bool,
    as_of: Option<&str>,
) -> Result<Vec<Concept>, ToolError> {
    let instant = match as_of {
        Some(a) => parse_instant(a)
            .ok_or_else(|| ToolError(format!("as_of must be an ISO-8601 date, got {a:?}")))?,
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let query_key = instant_key(instant);

    let mut lexical_hits: Vec<Concept> = bundle
        .search(query, Some(20))?
        .into_iter()
        .filter(|c| c.concept_id.starts_with("memory/") || c.ext("memory_tier").is_some())
        .filter(|c| visible(c, tier, include_superseded, &query_key))
        .collect();

    let mut resolved: HashMap<String, Concept> = HashMap::new();
    for c in &lexical_hits {
        resolved.insert(c.concept_id.clone(), c.clone());
    }

    // Lexical broaden when substring search alone came up thin.
    if lexical_hits.len() <= 2 {
        let mut all_mem = Vec::new();
        for cid in bundle.list_concepts(Some("memory/")) {
            let c = match bundle.read_concept(&cid) {
                Ok(c) if visible(&c, tier, include_superseded, &query_key) => c,
                _ => continue,
            };
            all_mem.push(c);
        }
        for c in &all_mem {
            resolved
                .entry(c.concept_id.clone())
                .or_insert_with(|| c.clone());
        }
        for c in lexical_memory_match(all_mem, query) {
            if !lexical_hits.iter().any(|h| h.concept_id == c.concept_id) {
                resolved
                    .entry(c.concept_id.clone())
                    .or_insert_with(|| c.clone());
                lexical_hits.push(c);
            }
        }
    }

    let mut semantic_hits =
        semantic_memory_search(conn, bundle, query, tier, include_superseded, &query_key);
    let lexical_ids: Vec<String> = lexical_hits.iter().map(|c| c.concept_id.clone()).collect();

    let mut results = Vec::new();
    if semantic_hits.is_empty() {
        // Without semantic hits the fused order is the lexical order.
        for c in &lexical_hits {
            if let Some(rc) = resolved.get(&c.concept_id) {
                results.push(rc.clone());
            }
        }
    } else {
        // The semantic object carries the provenance stamp that must survive
        // into the result, so it wins for any id found both ways; dual hits
        // upgrade to "fused".
        let semantic_ids: Vec<String> =
            semantic_hits.iter().map(|c| c.concept_id.clone()).collect();
        let lexical_id_set: HashSet<&str> = lexical_ids.iter().map(String::as_str).collect();
        for c in &mut semantic_hits {
            if lexical_id_set.contains(c.concept_id.as_str()) {
                let prov = c
                    .ext_str("provenance")
                    .unwrap_or_default()
                    .replace("semantic", "fused");
                set_ext(&mut c.extensions, "provenance", ys(prov.as_str()));
            }
        }
        for c in semantic_hits {
            resolved.insert(c.concept_id.clone(), c);
        }
        for (cid, _score) in rrf_fuse(&[lexical_ids, semantic_ids], 60) {
            if let Some(rc) = resolved.get(&cid) {
                results.push(rc.clone());
            }
        }
    }

    if let Some(sid) = session_id {
        let refs: Vec<(String, String)> = results
            .iter()
            .filter(|c| c.ext_str("memory_tier") == Some("tribal"))
            .map(|c| (rel_cid(bundle, &c.concept_id), query.to_string()))
            .collect();
        record_references_batch(conn, &refs, sid);
    }
    Ok(results)
}

/// Each embedded memory once at its best-matching chunk, cosine-ranked above
/// 0.1; best-effort — any failure yields an empty list, never an error.
fn semantic_memory_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    tier: Option<&str>,
    include_superseded: bool,
    query_key: &str,
) -> Vec<Concept> {
    const THRESHOLD: f64 = 0.1;
    const LIMIT: usize = 20;
    let env = semantic_env(None);
    let rows: Vec<(String, Vec<u8>, i64)> = (|| {
        let mut stmt = conn
            .prepare("SELECT doc_id, vec, dim FROM memory_embeddings WHERE model = ?")
            .ok()?;
        stmt.query_map([&env.model], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()
    })()
    .unwrap_or_default();
    if rows.is_empty() {
        return Vec::new();
    }
    let Ok((q_blob, q_dim)) = embed_query(&env, query) else {
        return Vec::new();
    };
    let vectors: Vec<(Vec<u8>, i64)> = rows
        .iter()
        .map(|(_, vec, dim)| (vec.clone(), *dim))
        .collect();
    let prov = semantic_provenance(&env);
    let mut out: Vec<Concept> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (_score, index) in cosine_scan(&q_blob, q_dim, &vectors, THRESHOLD) {
        if !seen.insert(rows[index].0.clone()) {
            continue; // keep only the best-scoring chunk per concept
        }
        let Ok(mut concept) = bundle.read_concept(&rows[index].0) else {
            continue; // row orphaned by a since-moved/deleted memory
        };
        if !in_memory_namespace(bundle, &concept) && concept.ext("memory_tier").is_none() {
            continue; // an embedding row left under a non-memory concept
        }
        if !visible(&concept, tier, include_superseded, query_key) {
            continue;
        }
        set_ext(&mut concept.extensions, "provenance", ys(prov.as_str()));
        out.push(concept);
        if out.len() >= LIMIT {
            break;
        }
    }
    out
}

/// Count of memories (chunk-0 rows under `memory/`) embedded with `model`.
fn embed_memory_count(conn: &Connection, model: &str) -> Result<i64, rusqlite::Error> {
    conn.query_row(
        "SELECT COUNT(*) FROM memory_embeddings \
         WHERE model = ? AND chunk_index = 0 AND doc_id LIKE ?",
        rusqlite::params![model, "memory/%"],
        |r| r.get(0),
    )
}

/// The configured embedding model stamp, derived without probing any backend.
fn configured_embed_model() -> String {
    let name = crate::tools_search::backend_name();
    match name.as_str() {
        "local" | "hash" => crate::tools_search::HASH_MODEL.to_string(),
        "native" => crate::tools_search::NATIVE_MODEL.to_string(),
        "server" | "omlx" | "ollama" => crate::tools_search::server_model_stamp(&name)
            .unwrap_or_else(|_| crate::tools_search::HASH_MODEL.to_string()),
        _ => crate::tools_search::HASH_MODEL.to_string(),
    }
}

/// The "not yet embedded" hint under the configured embedding model, or empty.
pub fn unembedded_memory_hint(conn: &Connection, bundle: &Bundle) -> Result<String, ToolError> {
    let total = bundle.list_concepts(Some("memory/")).len();
    if total == 0 {
        return Ok(String::new());
    }
    let embedded = embed_memory_count(conn, &configured_embed_model())
        .map_err(|e| ToolError(e.to_string()))?;
    if embedded < total as i64 {
        return Ok(format!(
            "({} of {total} memories not yet embedded -- run `cairn memory embed` for semantic recall)",
            total as i64 - embedded
        ));
    }
    Ok(String::new())
}

// --- capture -----------------------------------------

/// True for a session-bookkeeping capture: a task id, a branch note in a git
/// context, a dated count, or a progress count.
fn is_session_bookkeeping(title: &str, body: &str) -> bool {
    struct Bookkeeping {
        task_id: Regex,
        branch: Regex,
        date: Regex,
        count: Regex,
        progress_count: Regex,
    }
    static RES: OnceLock<Bookkeeping> = OnceLock::new();
    let b = RES.get_or_init(|| Bookkeeping {
        task_id: Regex::new(r"\bT\d{3}\b").expect("task id regex"),
        branch: Regex::new(
            r"(?i)(?:^|[^\w/])(?:branch|checkout|switch|merge[ds]?|rebase[ds]?|push(?:ed|es)?|pull(?:ed|s)?|track(?:ing|ed)?|pr)\s+(?:(?:to|from|into|onto|branch)\s+)?(?:origin/)?(?:feature|feat|fix|bugfix|hotfix|chore|release|docs|refactor|spec)/[A-Za-z0-9_-]+(?:/[A-Za-z0-9_-]+)*",
        )
        .expect("branch regex"),
        date: Regex::new(r"\b\d{4}-\d{2}-\d{2}\b").expect("date regex"),
        count: Regex::new(
            r"\b\d+\s+(?:commits?|files?|prs?|tasks?|modules?|specs?|tests?)\b",
        )
        .expect("count regex"),
        progress_count: Regex::new(
            r"\b\d+\s+(?:[\w'-]+\s+){0,3}(?:done|left|remaining|pending|complete|completed|to go)\b",
        )
        .expect("progress regex"),
    });
    let combined = format!("{title}\n{body}");
    if b.task_id.is_match(&combined) || b.branch.is_match(&combined) {
        return true;
    }
    // "Dated count" uses same-line lookaheads: a line carrying
    // both a date and a unit count.
    if combined
        .lines()
        .any(|line| b.date.is_match(line) && b.count.is_match(line))
    {
        return true;
    }
    b.progress_count.is_match(title)
}

/// Supersession lookup: an explicit `supersedes` id (validated same-type,
/// latest) is the only supersede trigger; an exact title match without one is
/// reported as a possible duplicate and never supersedes.
fn find_supersession_candidate(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    supersedes: Option<&str>,
) -> Result<(Option<String>, Option<String>), ToolError> {
    let mut candidates: Vec<Concept> = Vec::new();
    for cid in bundle.list_concepts(Some("memory/")) {
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if c.ext_str("memory_type") != Some(type_) {
            continue;
        }
        if !c.ext_bool("memory_is_latest").unwrap_or(true) {
            continue;
        }
        candidates.push(c);
    }
    if let Some(explicit) = supersedes
        && !explicit.trim().is_empty()
    {
        let wanted = rel_cid(bundle, explicit);
        if let Some(c) = candidates
            .iter()
            .find(|c| rel_cid(bundle, &c.concept_id) == wanted)
        {
            let _ = conn;
            return Ok((Some(c.concept_id.clone()), None));
        }
        return Err(ToolError(format!(
            "supersedes id '{explicit}' is not a latest {type_} memory"
        )));
    }
    if candidates.is_empty() {
        let _ = conn;
        return Ok((None, None));
    }
    let title_lower = title.trim().to_lowercase();
    if !title_lower.is_empty() {
        for c in &candidates {
            if c.title.as_deref().unwrap_or("").trim().to_lowercase() == title_lower {
                return Ok((None, Some(c.concept_id.clone())));
            }
        }
    }
    let _ = conn;
    Ok((None, None))
}

fn mark_superseded(bundle: &Bundle, old_id: &str, new_id: &str) -> Result<(), ToolError> {
    let Some(mut old) = get_memory(bundle, old_id)? else {
        return Ok(());
    };
    set_ext(
        &mut old.extensions,
        "memory_is_latest",
        Yaml::Boolean(false),
    );
    set_ext(&mut old.extensions, "memory_superseded_by", ys(new_id));
    bundle.write_concept(&mut old)
}

/// Create, score, redact, and store a memory; supersede only an explicit
/// `supersedes` id, reporting a same-title latest memory as a possible duplicate.
#[allow(clippy::too_many_arguments)]
pub fn capture_memory(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    body: &str,
    resource: Option<&str>,
    confidence: f64,
    session_origin: Option<&str>,
    stance: Option<&str>,
    supersedes: Option<&str>,
) -> Result<CaptureResult, ToolError> {
    let body = strip_private_data(body);
    let title = strip_private_data(title);
    let _lock = bundle.lock()?;
    let (superseded_id, possible_duplicate) =
        find_supersession_candidate(conn, bundle, type_, &title, supersedes)?;

    let mut supersedes_chain: Vec<String> = Vec::new();
    if let Some(old_id) = &superseded_id
        && let Ok(Some(old)) = get_memory(bundle, old_id)
    {
        let norm_id = rel_cid(bundle, old_id);
        let old_chain: Vec<String> = match old.ext("memory_supersedes") {
            Some(Yaml::Array(items)) => items
                .iter()
                .map(|i| rel_cid(bundle, &str_of(Some(i)).unwrap_or_default()))
                .collect(),
            _ => Vec::new(),
        };
        supersedes_chain = vec![norm_id];
        supersedes_chain.extend(old_chain);
    }

    let mut concept = create_memory(
        type_,
        &title,
        &body,
        resource,
        confidence,
        session_origin,
        None,
        None,
        if supersedes_chain.is_empty() {
            None
        } else {
            Some(supersedes_chain)
        },
        stance,
    )?;
    let signals = score_memory(&concept, conn)?;
    apply_score(&mut concept, &signals);
    seed_refs_baseline(&mut concept, &signals);
    let mut tier = tier_for_score(signals["score"]).to_string();
    if is_session_bookkeeping(&title, &body) {
        tier = "raw".to_string();
        set_ext(
            &mut concept.extensions,
            "memory_triage",
            ys("session-bookkeeping"),
        );
    }
    if superseded_id.is_some() {
        append_promotion(&mut concept, "supersede", signals["score"]);
    }
    let path = store_memory(&mut concept, bundle, &tier, None, Some(conn))?;

    if let Some(old_id) = &superseded_id {
        mark_superseded(bundle, old_id, &path)?;
    }

    Ok(CaptureResult {
        path,
        tier,
        score: signals["score"],
        superseded: superseded_id,
        possible_duplicate,
    })
}

/// Capture outcome: stored path, tier, score, the superseded id if any, and a
/// same-title latest memory that was deliberately not superseded.
pub struct CaptureResult {
    pub path: String,
    pub tier: String,
    pub score: f64,
    pub superseded: Option<String>,
    pub possible_duplicate: Option<String>,
}

// --- knowledge store ----------------------------------

/// The path-safe doc_type for knowledge ids: slugified, "general" fallback.
pub fn doc_type_slug(doc_type: &str) -> String {
    let s = slugify(doc_type);
    if s.is_empty() {
        "general".to_string()
    } else {
        s
    }
}

/// The concept id add_document assigns a title/doc_type (or explicit slug).
pub fn doc_concept_id(title: &str, doc_type: &str, slug: Option<&str>) -> String {
    format!(
        "knowledge/{}/{}",
        doc_type_slug(doc_type),
        slug_segment(&strip_private_data(slug.unwrap_or(title)))
    )
}

/// The concept id `add_document_with_slug` stores a title under: the derived id,
/// or that id plus the title hash when a different title already owns it (the
/// case for titles whose truncated slugs coincide).
pub fn resolve_doc_concept_id(
    bundle: &Bundle,
    title: &str,
    doc_type: &str,
    slug: Option<&str>,
) -> Result<String, ToolError> {
    let base = doc_concept_id(title, doc_type, slug);
    let owned_by_other = |id: &str| matches!(get_document(bundle, id), Ok(Some(c)) if c.title.as_deref() != Some(title));
    if !owned_by_other(&base) {
        return Ok(base);
    }
    let hashed = format!(
        "{}-{}",
        base.trim_end_matches('-'),
        short_hash(&strip_private_data(slug.unwrap_or(title)))
    );
    if !owned_by_other(&hashed) {
        return Ok(hashed);
    }
    Ok(format!("{hashed}-{}", unique_suffix()))
}

/// Normalize a doc id to its bare bundle-relative concept id.
pub fn normalize_doc_id(bundle: &Bundle, concept_id: &str) -> String {
    let cid = concept_id.strip_suffix(".md").unwrap_or(concept_id);
    let resolved = resolve_lenient(&bundle.root.join(format!("{cid}.md")));
    match resolved.strip_prefix(resolve_lenient(&bundle.root)) {
        Ok(rel) => {
            let rel = rel.to_string_lossy().replace('\\', "/");
            rel.strip_suffix(".md").unwrap_or(&rel).to_string()
        }
        Err(_) => cid.to_string(),
    }
}

fn refuse_out_of_namespace(
    bundle: &Bundle,
    doc_id: &str,
    concept: Option<&Concept>,
) -> Result<(), ToolError> {
    let resolved = match concept {
        Some(c) => normalize_doc_id(bundle, &c.concept_id),
        None => {
            let resolved = normalize_doc_id(bundle, doc_id);
            match bundle.validate_concept_path(&resolved) {
                Err(_) => return Ok(()),
                Ok(p) if !p.exists() => return Ok(()),
                Ok(_) => resolved,
            }
        }
    };
    if resolved == "knowledge" || resolved.starts_with("knowledge/") {
        return Ok(());
    }
    err(format!(
        "Refused: '{doc_id}' resolves to '{resolved}', outside the knowledge/ namespace. \
         The knowledge store only manages knowledge/ concepts (compass/wiki/memory documents \
         cannot be modified or deleted through it)."
    ))
}

/// One structured workflow step.
#[derive(Debug, Clone, Default)]
pub struct WorkflowStep {
    pub name: Option<String>,
    pub description: Option<String>,
    pub symbol: Option<String>,
    pub file: Option<String>,
}

fn steps_yaml(steps: &[WorkflowStep]) -> Yaml {
    Yaml::Array(
        steps
            .iter()
            .map(|s| {
                let mut h = Hash::new();
                if let Some(n) = &s.name {
                    h.insert(ys("name"), ys(n));
                }
                if let Some(d) = &s.description {
                    h.insert(ys("description"), ys(d));
                }
                if let Some(sym) = &s.symbol {
                    h.insert(ys("symbol"), ys(sym));
                }
                if let Some(f) = &s.file {
                    h.insert(ys("file"), ys(f));
                }
                Yaml::Hash(h)
            })
            .collect(),
    )
}

fn steps_of(concept: &Concept) -> Vec<WorkflowStep> {
    match concept.ext("steps") {
        Some(Yaml::Array(items)) => items
            .iter()
            .map(|item| match item {
                Yaml::Hash(h) => WorkflowStep {
                    name: str_of(h.get(&ys("name"))),
                    description: str_of(h.get(&ys("description"))),
                    symbol: str_of(h.get(&ys("symbol"))),
                    file: str_of(h.get(&ys("file"))),
                },
                _ => WorkflowStep::default(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Redact, normalize, and store one document; return its concept id.
#[allow(clippy::too_many_arguments)]
pub fn add_document(
    bundle: &Bundle,
    title: &str,
    body: &str,
    doc_type: &str,
    tags: Vec<String>,
    affects_modules: Vec<String>,
    affects_repos: Vec<String>,
    resource: Option<&str>,
    owner: Option<&str>,
    epic_link: Option<&str>,
    steps: Option<Vec<WorkflowStep>>,
    description: Option<&str>,
    doc_source: &str,
) -> Result<String, ToolError> {
    add_document_with_slug(
        bundle,
        title,
        body,
        doc_type,
        tags,
        affects_modules,
        affects_repos,
        resource,
        owner,
        epic_link,
        steps,
        description,
        doc_source,
        None,
        None,
        None,
    )
}

/// `add_document` with an explicit slug override (import dedupe path).
#[allow(clippy::too_many_arguments)]
pub fn add_document_with_slug(
    bundle: &Bundle,
    title: &str,
    body: &str,
    doc_type: &str,
    tags: Vec<String>,
    affects_modules: Vec<String>,
    affects_repos: Vec<String>,
    resource: Option<&str>,
    owner: Option<&str>,
    epic_link: Option<&str>,
    steps: Option<Vec<WorkflowStep>>,
    description: Option<&str>,
    doc_source: &str,
    slug: Option<&str>,
    relationships: Option<&[Yaml]>,
    verified_refs: Option<&[(String, String)]>,
) -> Result<String, ToolError> {
    let title = strip_private_data(title);
    let body = strip_private_data(body);
    let description = description.map(strip_private_data);
    let resource = resource.map(strip_private_data);
    let owner = owner.map(strip_private_data);
    let epic_link = epic_link.map(strip_private_data);
    let scrub = |items: Vec<String>| -> Vec<String> {
        items.iter().map(|item| strip_private_data(item)).collect()
    };
    let tags = scrub(tags);
    let affects_modules = scrub(affects_modules);
    let affects_repos = scrub(affects_repos);
    let steps = steps.map(|steps| -> Vec<WorkflowStep> {
        steps
            .into_iter()
            .map(|step| WorkflowStep {
                name: step.name.map(|s| strip_private_data(&s)),
                description: step.description.map(|d| strip_private_data(&d)),
                symbol: step.symbol.map(|s| strip_private_data(&s)),
                file: step.file.map(|f| strip_private_data(&f)),
            })
            .collect()
    });
    let _lock = bundle.lock()?;
    let concept_id = resolve_doc_concept_id(bundle, &title, doc_type, slug)?;

    let mut extensions: Vec<(String, Yaml)> = vec![
        ("tier".into(), ys("asserted")),
        ("doc_status".into(), ys("active")),
        ("doc_owner".into(), ys(owner.as_deref().unwrap_or(""))),
        ("doc_source".into(), ys(doc_source)),
        ("epic_link".into(), ys(epic_link.as_deref().unwrap_or(""))),
        ("affects_modules".into(), str_list_yaml(&affects_modules)),
        ("affects_repos".into(), str_list_yaml(&affects_repos)),
    ];
    if let Some(steps) = &steps {
        extensions.push(("steps".into(), steps_yaml(steps)));
    }
    if let Some(relationships) = relationships
        && !relationships.is_empty()
    {
        extensions.push((
            "relates_to".into(),
            Yaml::Array(crate::tasks::normalize_relationships(Some(&Yaml::Array(
                relationships.to_vec(),
            )))),
        ));
    }
    if let Some(verified) = verified_refs.filter(|refs| !refs.is_empty()) {
        extensions.push(("verified".into(), verified_yaml(verified)));
    }

    let mut concept = Concept {
        type_: format!("Knowledge-{doc_type}"),
        title: Some(title.clone()),
        description: Some(description.unwrap_or_else(|| title.clone())),
        resource,
        tags,
        concept_id: concept_id.clone(),
        body,
        extensions,
        ..Default::default()
    };
    // Re-adding a document replaces the same-title document in place.
    bundle.write_concept(&mut concept)?;
    Ok(concept_id)
}

/// The OKF `verified` family rows for doc->code refs.
fn verified_yaml(refs: &[(String, String)]) -> Yaml {
    Yaml::Array(
        refs.iter()
            .map(|(ref_, kind)| {
                let mut h = Hash::new();
                h.insert(ys("ref"), ys(ref_.clone()));
                h.insert(ys("kind"), ys(kind.clone()));
                h.insert(ys("verified"), Yaml::Boolean(true));
                Yaml::Hash(h)
            })
            .collect(),
    )
}

/// List knowledge documents, optionally filtered by type/status/tag.
pub fn list_documents(
    bundle: &Bundle,
    doc_type: Option<&str>,
    status: Option<&str>,
    tag: Option<&str>,
) -> Vec<Concept> {
    let prefix = doc_type.map_or_else(|| "knowledge/".to_string(), |t| format!("knowledge/{t}/"));
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some(&prefix)) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if status.is_some_and(|status| concept.ext_str("doc_status") != Some(status)) {
            continue;
        }
        if tag.is_some_and(|tag| !concept.tags.iter().any(|t| t == tag)) {
            continue;
        }
        out.push(concept);
    }
    out
}

/// Read a knowledge document by concept_id.
pub fn get_document(bundle: &Bundle, doc_id: &str) -> Result<Option<Concept>, ToolError> {
    Ok(bundle.read_concept(doc_id).ok())
}

pub const DOC_STATUSES: &[&str] = &["active", "superseded", "archived"];

/// Apply a forward-only status transition and return success.
pub fn update_status(bundle: &Bundle, doc_id: &str, new_status: &str) -> Result<bool, ToolError> {
    if !DOC_STATUSES.contains(&new_status) {
        return Ok(false);
    }
    if !bundle.root.exists() {
        return Ok(false);
    }
    let _lock = bundle.lock()?;
    let concept = get_document(bundle, doc_id)?;
    refuse_out_of_namespace(bundle, doc_id, concept.as_ref())?;
    let Some(mut concept) = concept else {
        return Ok(false);
    };
    let current = concept
        .ext_str("doc_status")
        .unwrap_or("active")
        .to_string();
    let (Some(ni), Some(ci)) = (
        DOC_STATUSES.iter().position(|s| *s == new_status),
        DOC_STATUSES.iter().position(|s| *s == current),
    ) else {
        return Ok(false);
    };
    if ni < ci {
        return Ok(false);
    }
    set_ext(&mut concept.extensions, "doc_status", ys(new_status));
    bundle.write_concept(&mut concept)?;
    Ok(true)
}

/// Delete a document's DB rows, file, and orphaned doc-link tasks without committing.
pub fn delete_document(
    bundle: &Bundle,
    doc_id: &str,
    conn: Option<&Connection>,
    unlink: bool,
) -> Result<bool, ToolError> {
    let _lock = bundle.lock()?;
    let concept = get_document(bundle, doc_id)?;
    refuse_out_of_namespace(bundle, doc_id, concept.as_ref())?;
    let effective = concept
        .map(|c| c.concept_id)
        .unwrap_or_else(|| doc_id.to_string());
    let file_path = match bundle.validate_concept_path(&effective) {
        Ok(p) => p,
        Err(_) => return Ok(false),
    };
    if !file_path.exists() {
        return Ok(false);
    }
    let rel_id = normalize_doc_id(bundle, &effective);
    if let Some(conn) = conn {
        conn.execute(
            "DELETE FROM knowledge_embeddings WHERE doc_id = ?",
            rusqlite::params![rel_id],
        )
        .map_err(|e| ToolError(e.to_string()))?;
        for (sql, params) in [
            (
                "DELETE FROM knowledge_edges WHERE doc_id = ? OR related_id = ?",
                vec![rel_id.as_str(), rel_id.as_str()],
            ),
            (
                "DELETE FROM knowledge_doc_refs WHERE doc_id = ?",
                vec![rel_id.as_str()],
            ),
        ] {
            if let Err(e) = conn.execute(sql, rusqlite::params_from_iter(params))
                && !e.to_string().contains("no such table")
            {
                return Err(ToolError(e.to_string()));
            }
        }
    }
    if unlink {
        std::fs::remove_file(&file_path).map_err(|e| ToolError(e.to_string()))?;
        drop_doc_link_tasks_for_member(bundle, &rel_id)?;
    }
    Ok(true)
}

/// Mark pending doc-link tasks naming `member_id` dropped and remove their claim markers, under the bundle lock.
fn drop_doc_link_tasks_for_member(bundle: &Bundle, member_id: &str) -> Result<(), ToolError> {
    let _guard = bundle.lock()?;
    for cid in bundle.list_concepts(Some("_tasks/")) {
        if cid.ends_with(".result") {
            continue;
        }
        let Ok(mut concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_ != "Task"
            || !concept
                .ext_str("task_kind")
                .unwrap_or("")
                .starts_with("doc-link")
        {
            continue;
        }
        let status = concept
            .status
            .clone()
            .unwrap_or_else(|| concept.ext_str("status").unwrap_or("pending").to_string());
        if status != "pending" && status != "in-progress" {
            continue;
        }
        let has_member = match concept.ext("facts") {
            Some(Yaml::Hash(facts)) => match facts.get(&ys("members")) {
                Some(Yaml::Array(items)) => items.iter().any(|item| {
                    str_of(Some(item)).is_some_and(|m| normalize_doc_id(bundle, &m) == member_id)
                }),
                _ => false,
            },
            _ => false,
        };
        if !has_member {
            continue;
        }
        concept.status = Some("dropped".to_string());
        concept.extensions.retain(|(k, _)| k != "status");
        concept.concept_id = cid.clone();
        let _ = bundle.write_concept(&mut concept);
        if let Some(task_id) = cid.rsplit('/').next() {
            let marker = bundle.root.join(format!("_tasks/{task_id}.claim"));
            let _ = std::fs::remove_file(marker);
        }
    }
    Ok(())
}

// --- knowledge search ---------------------------------

const WEIGHT_TITLE: usize = 10;
const WEIGHT_DESCRIPTION: usize = 5;
const WEIGHT_TAGS: usize = 5;
const WEIGHT_BODY: usize = 1;

fn doc_visible(concept: &Concept, include_archived: bool) -> bool {
    if include_archived {
        return true;
    }
    concept.ext_str("doc_status").unwrap_or("active") != "archived"
}

/// One scored knowledge-search hit.
#[derive(Debug, Clone)]
pub struct KnowledgeHit {
    pub concept_id: String,
    pub title: String,
    pub doc_type: String,
    pub score: f64,
    pub provenance: String,
    pub affects_modules: Vec<String>,
    pub affects_repos: Vec<String>,
    pub chunk: String,
    pub graph_deps: Vec<(String, Yaml)>,
}

const DEFAULT_KNOWLEDGE_SEMANTIC_THRESHOLD: f64 = 0.1;

/// Scored knowledge search (lexical, semantic hits appended) with graph bridging.
pub fn search_knowledge_docs(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    search_knowledge_docs_with_threshold(
        conn,
        bundle,
        query,
        limit,
        DEFAULT_KNOWLEDGE_SEMANTIC_THRESHOLD,
    )
}

/// Scored knowledge search with an explicit cosine similarity threshold for semantic hits.
pub fn search_knowledge_docs_with_threshold(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
    threshold: f64,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    let mut results = lexical_search(conn, bundle, query, limit, false)?;
    if results.len() < limit {
        let seen: HashSet<String> = results.iter().map(|r| r.concept_id.clone()).collect();
        for hit in semantic_knowledge_search(conn, bundle, query, limit - results.len(), threshold)?
        {
            if seen.contains(&hit.concept_id) {
                continue;
            }
            results.push(hit);
        }
    }
    let mut repo_cache: HashMap<String, Yaml> = HashMap::new();
    let namespaces = if results.iter().any(|r| !r.affects_repos.is_empty()) {
        Some(load_namespaces())
    } else {
        None
    };
    if let Some(namespaces) = namespaces.as_deref() {
        for r in &mut results {
            if !r.affects_repos.is_empty() {
                r.graph_deps =
                    graph_bridge_cached(conn, &r.affects_repos, namespaces, &mut repo_cache);
            }
        }
    }
    Ok(results)
}

fn ext_str_list(concept: &Concept, key: &str) -> Vec<String> {
    match concept.ext(key) {
        Some(v) => str_vec(v).into_iter().filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    }
}

fn chunk_of(concept: &Concept) -> String {
    format!(
        "{}\n{}",
        concept.description.as_deref().unwrap_or_default(),
        concept.body.chars().take(200).collect::<String>()
    )
}

fn lexical_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
    include_archived: bool,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    let tokens = simple_tokenize(query, None);
    if tokens.is_empty() {
        return lexical_search_substring(bundle, query, limit, include_archived);
    }
    if tokens.len() == 1 {
        return lexical_search_substring(bundle, &tokens[0], limit, include_archived);
    }
    let knowledge_cids = bundle.list_concepts(Some("knowledge/"));
    let mut ranked: Vec<(usize, String, Concept)> = Vec::new();
    for cid in &knowledge_cids {
        let Ok(concept) = bundle.read_concept(cid) else {
            continue;
        };
        if !doc_visible(&concept, include_archived) {
            continue;
        }
        let title_lower = concept.title.as_deref().unwrap_or_default().to_lowercase();
        let desc_lower = concept
            .description
            .as_deref()
            .unwrap_or_default()
            .to_lowercase();
        let body_lower = concept.body.to_lowercase();
        let tags_joined = concept.tags.join(" ").to_lowercase();
        let mut score = 0;
        for tok in &tokens {
            if title_lower.contains(tok.as_str()) {
                score += WEIGHT_TITLE;
            }
            if desc_lower.contains(tok.as_str()) {
                score += WEIGHT_DESCRIPTION;
            }
            if tags_joined.contains(tok.as_str()) {
                score += WEIGHT_TAGS;
            }
            if body_lower.contains(tok.as_str()) {
                score += WEIGHT_BODY;
            }
        }
        if score > 0 {
            ranked.push((score, cid.clone(), concept));
        }
    }
    ranked.sort_by_key(|(score, _cid, _concept)| std::cmp::Reverse(*score));

    let mut out: Vec<KnowledgeHit> = Vec::new();
    let mut expansion_budget = limit / 2;
    let mut expanded_ids: HashSet<String> = HashSet::new();
    for (score, cid, concept) in ranked.iter().take(limit) {
        out.push(KnowledgeHit {
            concept_id: cid.clone(),
            title: concept.title.clone().unwrap_or_default(),
            doc_type: cid.split('/').nth(1).unwrap_or("unknown").to_string(),
            score: *score as f64,
            provenance: "lexical_knowledge".into(),
            affects_modules: ext_str_list(concept, "affects_modules"),
            affects_repos: ext_str_list(concept, "affects_repos"),
            chunk: chunk_of(concept),
            graph_deps: Vec::new(),
        });
        if expansion_budget > 0 {
            let related = find_related(
                conn,
                bundle,
                cid,
                *score as f64,
                &ranked,
                &expanded_ids,
                include_archived,
            )?;
            for (rel_cid, rel_score, rel_concept) in related.into_iter().take(expansion_budget) {
                out.push(KnowledgeHit {
                    doc_type: rel_cid.split('/').nth(1).unwrap_or("unknown").to_string(),
                    concept_id: rel_cid.clone(),
                    title: rel_concept.title.clone().unwrap_or_default(),
                    score: rel_score,
                    provenance: "lexical_knowledge_expanded".into(),
                    affects_modules: ext_str_list(&rel_concept, "affects_modules"),
                    affects_repos: ext_str_list(&rel_concept, "affects_repos"),
                    chunk: chunk_of(&rel_concept),
                    graph_deps: Vec::new(),
                });
                expanded_ids.insert(rel_cid);
                expansion_budget -= 1;
            }
        }
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                let a_exp = a.provenance == "lexical_knowledge_expanded";
                let b_exp = b.provenance == "lexical_knowledge_expanded";
                a_exp.cmp(&b_exp)
            })
            .then_with(|| a.concept_id.cmp(&b.concept_id))
    });
    out.truncate(limit);
    Ok(out)
}

fn lexical_search_substring(
    bundle: &Bundle,
    query: &str,
    limit: usize,
    include_archived: bool,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    let hits = bundle.search_scored(query, Some("knowledge/"), None)?;
    let mut out = Vec::new();
    for (score, c) in hits {
        if !doc_visible(&c, include_archived) {
            continue;
        }
        let rel_id = bundle.relativize_id(&c.concept_id);
        out.push(KnowledgeHit {
            doc_type: rel_id.split('/').nth(1).unwrap_or("unknown").to_string(),
            concept_id: rel_id,
            title: c.title.clone().unwrap_or_default(),
            score: score as f64,
            provenance: "lexical_knowledge".into(),
            affects_modules: ext_str_list(&c, "affects_modules"),
            affects_repos: ext_str_list(&c, "affects_repos"),
            chunk: chunk_of(&c),
            graph_deps: Vec::new(),
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

fn find_related(
    conn: &Connection,
    bundle: &Bundle,
    parent_id: &str,
    parent_score: f64,
    scored: &[(usize, String, Concept)],
    already_in_results: &HashSet<String>,
    include_archived: bool,
) -> Result<Vec<(String, f64, Concept)>, ToolError> {
    let mut related = Vec::new();
    let mut seen = HashSet::new();
    for (cid, kind) in neighbors_or_empty(conn, bundle, parent_id) {
        if kind != "extracted" && kind != "derived" {
            continue;
        }
        if seen.contains(&cid)
            || already_in_results.contains(&cid)
            || scored.iter().any(|(_, c, _)| *c == cid)
        {
            continue;
        }
        seen.insert(cid.clone());
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if !doc_visible(&concept, include_archived) {
            continue;
        }
        related.push((cid, (parent_score * 0.5).max(0.5), concept));
    }
    // f64 scores have no Ord; scores are finite so partial_cmp is total here.
    #[allow(clippy::unnecessary_sort_by)]
    related.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    Ok(related)
}

fn neighbors_or_empty(
    conn: &Connection,
    bundle: &Bundle,
    parent_id: &str,
) -> Vec<(String, String)> {
    let normalized = normalize_doc_id(bundle, parent_id);
    let mut out = Vec::new();
    for (column, other) in [("doc_id", "related_id"), ("related_id", "doc_id")] {
        let sql = format!(
            "SELECT {other}, kind FROM knowledge_edges WHERE {column} = ? ORDER BY {other}"
        );
        let rows: Vec<(String, String)> = match conn.prepare(&sql).and_then(|mut stmt| {
            stmt.query_map(rusqlite::params![normalized], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect()
        }) {
            Ok(rows) => rows,
            Err(_) => return out,
        };
        for (cid, kind) in rows {
            if bundle.read_concept(&cid).is_err() {
                continue; // deleted between rebuilds: never a phantom neighbor
            }
            out.push((cid, kind));
        }
    }
    out
}

/// Cosine-ranked knowledge docs above `threshold`; any failure yields an empty list.
fn semantic_knowledge_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: usize,
    threshold: f64,
) -> Result<Vec<KnowledgeHit>, ToolError> {
    const POOL: usize = 8;
    const SCAN_LIMIT: i64 = 50_000;
    const CHUNK_BATCH: usize = 256;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let env = semantic_env(None);
    let has_rows = conn
        .query_row(
            "SELECT 1 FROM knowledge_embeddings WHERE model = ? LIMIT 1",
            [&env.model],
            |_| Ok(()),
        )
        .is_ok();
    if !has_rows {
        return Ok(Vec::new());
    }
    let Ok((q_blob, q_dim)) = embed_query(&env, query) else {
        return Ok(Vec::new());
    };
    let mut best_by_doc: HashMap<String, f64> = HashMap::new();
    let mut score_chunk = |ids: &mut Vec<String>, vecs: &mut Vec<(Vec<u8>, i64)>| {
        if vecs.is_empty() {
            return;
        }
        for (score, index) in cosine_scan(&q_blob, q_dim, vecs, threshold) {
            let doc_id = &ids[index];
            best_by_doc
                .entry(doc_id.clone())
                .and_modify(|s| {
                    if score > *s {
                        *s = score;
                    }
                })
                .or_insert(score);
        }
        ids.clear();
        vecs.clear();
    };
    if let Ok(mut stmt) =
        conn.prepare("SELECT doc_id, vec, dim FROM knowledge_embeddings WHERE model = ? LIMIT ?")
        && let Ok(rows) = stmt.query_map(rusqlite::params![&env.model, SCAN_LIMIT], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
    {
        let mut ids: Vec<String> = Vec::with_capacity(CHUNK_BATCH);
        let mut vecs: Vec<(Vec<u8>, i64)> = Vec::with_capacity(CHUNK_BATCH);
        for row in rows.flatten() {
            ids.push(row.0);
            vecs.push((row.1, row.2));
            if vecs.len() >= CHUNK_BATCH {
                score_chunk(&mut ids, &mut vecs);
            }
        }
        score_chunk(&mut ids, &mut vecs);
    }
    let mut ranked: Vec<(String, f64)> = best_by_doc.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let prov = semantic_provenance(&env);
    let mut out: Vec<KnowledgeHit> = Vec::new();
    for (doc_id, score) in ranked {
        let Ok(concept) = bundle.read_concept(&doc_id) else {
            continue;
        };
        if !doc_visible(&concept, false) {
            continue;
        }
        out.push(KnowledgeHit {
            doc_type: doc_id.split('/').nth(1).unwrap_or("unknown").to_string(),
            concept_id: doc_id,
            title: concept.title.clone().unwrap_or_default(),
            score,
            provenance: prov.clone(),
            affects_modules: ext_str_list(&concept, "affects_modules"),
            affects_repos: ext_str_list(&concept, "affects_repos"),
            chunk: chunk_of(&concept),
            graph_deps: Vec::new(),
        });
        if out.len() >= POOL.min(limit) {
            break;
        }
    }
    Ok(out)
}

fn graph_bridge_cached(
    conn: &Connection,
    repos: &[String],
    namespaces: &[(String, String)],
    cache: &mut HashMap<String, Yaml>,
) -> Vec<(String, Yaml)> {
    let mut out = Vec::new();
    for repo in repos {
        let deps = cache.entry(repo.clone()).or_insert_with(|| {
            match cross_repo_deps(conn, repo, namespaces) {
                Ok(deps) => deps,
                Err(_) => Yaml::Hash({
                    let mut h = Hash::new();
                    h.insert(ys("error"), ys("repo not found in graph"));
                    h
                }),
            }
        });
        out.push((repo.clone(), deps.clone()));
    }
    out
}

fn cross_repo_deps(
    conn: &Connection,
    repo: &str,
    namespaces: &[(String, String)],
) -> Result<Yaml, ToolError> {
    // Dependencies: imports in `repo` resolving into another repo's namespace.
    let mut deps: HashMap<String, (String, i64)> = HashMap::new();
    let rows: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT imported_path FROM imports WHERE file_id IN \
                 (SELECT id FROM files WHERE repo_id = ?)",
            )
            .map_err(|e| ToolError(e.to_string()))?;
        stmt.query_map(rusqlite::params![repo], |r| r.get::<_, String>(0))
            .map_err(|e| ToolError(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ToolError(e.to_string()))?
    };
    for path in rows {
        for (ns, owner) in namespaces {
            if (path == *ns || path.starts_with(&format!("{ns}."))) && owner != repo {
                let entry = deps.entry(owner.clone()).or_insert_with(|| (ns.clone(), 0));
                entry.1 += 1;
            }
        }
    }
    let mut dependencies: Vec<(i64, Yaml)> = deps
        .into_iter()
        .map(|(owner, (evidence, count))| {
            let yaml = Yaml::Hash({
                let mut h = Hash::new();
                h.insert(ys("repo"), ys(&owner));
                h.insert(ys("type"), ys("import"));
                h.insert(ys("evidence"), ys(&evidence));
                h.insert(ys("count"), Yaml::Integer(count));
                h
            });
            (count, yaml)
        })
        .collect();
    dependencies.sort_by_key(|(count, _)| std::cmp::Reverse(*count));

    // Dependents: other repos importing this repo's namespaces.
    let my_namespaces: Vec<&String> = namespaces
        .iter()
        .filter(|(_, owner)| owner == repo)
        .map(|(ns, _)| ns)
        .collect();
    let mut dependents: Vec<(i64, Yaml)> = Vec::new();
    if !my_namespaces.is_empty() {
        let where_clause: Vec<String> = my_namespaces
            .iter()
            .map(|_| "(imported_path = ? OR substr(imported_path, 1, ?) = ?)".to_string())
            .collect();
        let mut params: Vec<String> = vec![repo.to_string()];
        for ns in &my_namespaces {
            params.push((*ns).clone());
            params.push((ns.len() + 1).to_string());
            params.push(format!("{ns}."));
        }
        let sql = format!(
            "SELECT imported_path, repo_id FROM imports JOIN files ON imports.file_id = files.id \
             WHERE files.repo_id != ? AND ({})",
            where_clause.join(" OR ")
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            let mapped = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            });
            if let Ok(mapped) = mapped {
                let rows: Vec<(String, String)> =
                    mapped.collect::<Result<Vec<_>, _>>().unwrap_or_default();
                let mut dep_map: HashMap<String, i64> = HashMap::new();
                for (_path, other_repo) in rows {
                    *dep_map.entry(other_repo).or_insert(0) += 1;
                }
                dependents = dep_map
                    .into_iter()
                    .map(|(r, count)| {
                        let yaml = Yaml::Hash({
                            let mut h = Hash::new();
                            h.insert(ys("repo"), ys(&r));
                            h.insert(ys("type"), ys("import"));
                            h.insert(ys("count"), Yaml::Integer(count));
                            h
                        });
                        (count, yaml)
                    })
                    .collect();
                dependents.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
            }
        }
    }
    Ok(Yaml::Hash({
        let mut h = Hash::new();
        h.insert(
            ys("dependencies"),
            Yaml::Array(dependencies.into_iter().map(|(_, y)| y).collect()),
        );
        h.insert(
            ys("dependents"),
            Yaml::Array(dependents.into_iter().map(|(_, y)| y).collect()),
        );
        h
    }))
}

fn load_namespaces() -> Vec<(String, String)> {
    let parsed = std::env::var("CAIRN_REPO_NAMESPACES")
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
    if let Some(serde_json::Value::Object(map)) = parsed {
        let clean: Vec<(String, String)> = map
            .into_iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
            .filter(|(_, v)| !v.trim().is_empty())
            .collect();
        if !clean.is_empty() {
            return clean;
        }
    }
    [
        ("xyz.be.utils", "be-sdk"),
        ("xyz.be.customer.networking", "be-sdk"),
        ("xyz.be.customer.common", "be-sdk"),
        ("xyz.be.partner.common", "be-sdk"),
        ("xyz.be.common", "be-sdk"),
        ("xyz.be.networking", "be-sdk"),
        ("xyz.be.coreui", "be-core-ui"),
        ("xyz.be.newcoreui", "be-core-ui"),
        ("xyz.be.core_ui_v4", "be-core-ui"),
        ("xyz.be.core.ui", "be-core-ui"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

// --- workflow ---------------------------------------

pub fn resolve_workflow(bundle: &Bundle, ref_: &str) -> Result<Option<Concept>, ToolError> {
    if ref_.starts_with("knowledge/workflow/") {
        return get_document(bundle, ref_);
    }
    let by_slug_id = format!("knowledge/workflow/{}", slugify(ref_));
    if let Some(c) = get_document(bundle, &by_slug_id)? {
        return Ok(Some(c));
    }
    for c in list_documents(bundle, Some("workflow"), None, None) {
        if c.title.as_deref().unwrap_or("").trim().to_lowercase() == ref_.trim().to_lowercase() {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// Resolved workflow projection.
pub struct WorkflowTrace {
    pub title: String,
    pub concept_id: String,
    pub doc_status: String,
    pub steps: Vec<WorkflowStep>,
}

/// Resolve a workflow by title/slug/concept id into its ordered projection.
pub fn trace_workflow(bundle: &Bundle, ref_: &str) -> Result<Option<WorkflowTrace>, ToolError> {
    let Some(concept) = resolve_workflow(bundle, ref_)? else {
        return Ok(None);
    };
    Ok(Some(WorkflowTrace {
        title: concept.title.clone().unwrap_or_default(),
        concept_id: normalize_doc_id(bundle, &concept.concept_id),
        doc_status: concept
            .ext_str("doc_status")
            .unwrap_or("active")
            .to_string(),
        steps: steps_of(&concept),
    }))
}

/// Render the authoritative structured steps as a markdown body.
pub fn render_steps_body(title: &str, steps: &[WorkflowStep]) -> String {
    let mut lines = vec![format!("# {title}\n")];
    for (i, step) in steps.iter().enumerate() {
        let n = i + 1;
        let name = match &step.name {
            Some(name) if !name.is_empty() => name.clone(),
            _ => format!("Step {n}"),
        };
        lines.push(format!("{n}. **{name}**"));
        if let Some(desc) = &step.description
            && !desc.is_empty()
        {
            lines.push(format!("   {desc}"));
        }
        if let Some(sym) = &step.symbol
            && !sym.is_empty()
        {
            lines.push(format!("   - symbol: `{sym}`"));
        }
        if let Some(file) = &step.file
            && !file.is_empty()
        {
            lines.push(format!("   - file: `{file}`"));
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// Store one nonempty workflow and return its concept id.
pub fn add_workflow(
    bundle: &Bundle,
    title: &str,
    steps: Vec<WorkflowStep>,
    tags: Vec<String>,
    affects_modules: Vec<String>,
    affects_repos: Vec<String>,
    resource: Option<&str>,
) -> Result<String, ToolError> {
    if steps.is_empty() {
        return err("add_workflow requires at least one step");
    }
    let body = render_steps_body(title, &steps);
    add_document(
        bundle,
        title,
        &body,
        "workflow",
        tags,
        affects_modules,
        affects_repos,
        resource,
        None,
        None,
        Some(steps),
        None,
        "manual",
    )
}

// --- workflow staleness + sync ---------------------

/// One stale step anchor.
pub struct StaleStep {
    pub step: String,
    pub symbol: String,
    pub file: String,
    pub symbol_ok: bool,
    pub file_ok: bool,
}

/// Staleness report for a workflow's graph anchors.
pub struct WorkflowStalenessReport {
    pub concept_id: String,
    pub title: String,
    pub resource: String,
    pub total_steps: usize,
    pub stale_details: Vec<StaleStep>,
}

impl WorkflowStalenessReport {
    pub fn stale_count(&self) -> usize {
        self.stale_details.len()
    }
}

/// Staleness report for one workflow, resolved by ref; None when unresolved.
pub fn check_workflow_staleness(
    conn: &Connection,
    bundle: &Bundle,
    ref_: &str,
) -> Result<Option<WorkflowStalenessReport>, ToolError> {
    let Some(concept) = resolve_workflow(bundle, ref_)? else {
        return Ok(None);
    };
    let steps = steps_of(&concept);
    let mut stale_details = Vec::new();
    for step in &steps {
        let sym = step.symbol.clone().unwrap_or_default();
        let file = step.file.clone().unwrap_or_default();
        // Skip anchorless steps and truncation-notice pseudo-steps.
        if (sym.is_empty() && file.is_empty()) || sym.starts_with('(') {
            continue;
        }
        let file_ok = if file.is_empty() {
            true
        } else {
            file_exists(conn, &file).map_err(|e| ToolError(e.to_string()))?
        };
        let symbol_ok = if sym.is_empty() {
            true
        } else if !file.is_empty() && file_ok {
            symbol_exists_in_file(conn, &sym, &file).map_err(|e| ToolError(e.to_string()))?
        } else {
            symbol_exists(conn, &sym).map_err(|e| ToolError(e.to_string()))?
        };
        if !symbol_ok || !file_ok {
            stale_details.push(StaleStep {
                step: step.name.clone().unwrap_or_else(|| "?".to_string()),
                symbol: sym,
                file,
                symbol_ok,
                file_ok,
            });
        }
    }
    Ok(Some(WorkflowStalenessReport {
        concept_id: normalize_doc_id(bundle, &concept.concept_id),
        title: concept.title.clone().unwrap_or_default(),
        resource: concept.resource.clone().unwrap_or_default(),
        total_steps: steps.len(),
        stale_details,
    }))
}

/// Staleness reports for every workflow with stale steps, most stale first.
pub fn check_all_workflows(
    conn: &Connection,
    bundle: &Bundle,
) -> Result<Vec<WorkflowStalenessReport>, ToolError> {
    let mut reports = Vec::new();
    for concept in list_documents(bundle, Some("workflow"), None, None) {
        // Resolve each doc by its own concept id: title resolution lets
        // same-title docs shadow each other.
        let cid = normalize_doc_id(bundle, &concept.concept_id);
        if let Some(report) = check_workflow_staleness(conn, bundle, &cid)?
            && report.stale_count() > 0
        {
            reports.push(report);
        }
    }
    reports.sort_by_key(|r| std::cmp::Reverse(r.stale_count()));
    Ok(reports)
}

/// Sync outcome: step delta, or the reason the workflow was left unchanged.
pub struct WorkflowSyncResult {
    pub concept_id: String,
    pub title: String,
    pub resource: String,
    pub old_step_count: usize,
    pub new_step_count: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub error: Option<String>,
}

enum SyncEntryResolution {
    Unique(String, String),
    Ambiguous(Vec<(String, String, String)>),
    NotFound,
}

fn resolve_sync_entry(
    conn: &Connection,
    resource: &str,
) -> Result<SyncEntryResolution, rusqlite::Error> {
    if let Some((name_part, _)) = resource.split_once('#') {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, f.repo_id, f.path, s.kind \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.name = ?1 ORDER BY f.repo_id, f.path, s.id",
        )?;
        let rows: Vec<(String, String, String, String, String)> = stmt
            .query_map([name_part], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if rows.is_empty() {
            return Ok(SyncEntryResolution::NotFound);
        }
        let files = flow_name_files(conn, name_part)?;
        let mut matched = Vec::new();
        for row in rows {
            let local_ids = flow_same_file_ids(conn, name_part, &row.3)?;
            if coverage_resource(name_part, &row.3, &files, &local_ids, &row.0) == resource {
                matched.push(row);
            }
        }
        return Ok(match matched.len() {
            0 => SyncEntryResolution::NotFound,
            1 => SyncEntryResolution::Unique(matched[0].0.clone(), matched[0].1.clone()),
            _ => SyncEntryResolution::Ambiguous(
                matched
                    .into_iter()
                    .map(|(_, _, repo, path, kind)| (repo, path, kind))
                    .collect(),
            ),
        });
    }
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, f.repo_id, f.path, s.kind \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name = ?1 OR s.qualified_name = ?1 \
         ORDER BY f.repo_id, f.path, s.id",
    )?;
    let rows: Vec<(String, String, String, String, String)> = stmt
        .query_map([resource], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match rows.len() {
        0 => SyncEntryResolution::NotFound,
        1 => SyncEntryResolution::Unique(rows[0].0.clone(), rows[0].1.clone()),
        _ => SyncEntryResolution::Ambiguous(
            rows.into_iter()
                .map(|(_, _, repo, path, kind)| (repo, path, kind))
                .collect(),
        ),
    })
}

/// Re-trace a workflow and replace only its steps and rendered body.
pub fn sync_workflow(
    conn: &Connection,
    bundle: &Bundle,
    ref_: &str,
    max_steps: usize,
) -> Result<Option<WorkflowSyncResult>, ToolError> {
    sync_workflow_opts(conn, bundle, ref_, max_steps, true)
}

/// Compute a workflow sync delta, persisting the rewritten concept only when `write` is true.
pub fn sync_workflow_opts(
    conn: &Connection,
    bundle: &Bundle,
    ref_: &str,
    max_steps: usize,
    write: bool,
) -> Result<Option<WorkflowSyncResult>, ToolError> {
    let Some(concept) = resolve_workflow(bundle, ref_)? else {
        return Ok(None);
    };
    let resource = concept.resource.clone().unwrap_or_default();
    let old_steps = steps_of(&concept);
    let old_names: HashSet<String> = old_steps
        .iter()
        .map(|s| s.name.clone().unwrap_or_default())
        .collect();

    let error_result = |error: String, removed: Vec<String>| WorkflowSyncResult {
        concept_id: normalize_doc_id(bundle, &concept.concept_id),
        title: concept.title.clone().unwrap_or_default(),
        resource: resource.clone(),
        old_step_count: old_steps.len(),
        new_step_count: 0,
        added: Vec::new(),
        removed,
        error: Some(error),
    };

    if resource.is_empty() {
        return Ok(Some(error_result(
            "Workflow has no resource (entry symbol) recorded — nothing to \
             re-trace. Workflow left unchanged."
                .to_string(),
            Vec::new(),
        )));
    }
    let (entry_id, entry_name) = match resolve_sync_entry(conn, &resource)
        .map_err(|e| ToolError(e.to_string()))?
    {
        SyncEntryResolution::Unique(id, name) => (id, name),
        SyncEntryResolution::Ambiguous(defs) => {
            let sample: Vec<String> = defs
                .iter()
                .take(5)
                .map(|(repo, path, kind)| format!("{repo}:{path} ({kind})"))
                .collect();
            return Ok(Some(error_result(
                format!(
                    "Entry symbol '{resource}' is ambiguous ({} definitions: {}). \
                     Record a qualified name or coverage key in `resource`. Workflow left unchanged.",
                    defs.len(),
                    sample.join(", ")
                ),
                sorted_set(&old_names),
            )));
        }
        SyncEntryResolution::NotFound => {
            return Ok(Some(error_result(
                format!(
                    "Entry symbol '{resource}' no longer traces — it may have been \
                     renamed or removed. Workflow left unchanged."
                ),
                sorted_set(&old_names),
            )));
        }
    };
    let facts = gather_flow_facts(conn, &entry_name, Some(&entry_id))
        .map_err(|e| ToolError(e.to_string()))?;
    if !facts.ambiguous_entry.is_empty() {
        return Ok(Some(error_result(
            format!(
                "Entry symbol '{resource}' is ambiguous ({} definitions). Workflow left unchanged.",
                facts.ambiguous_entry.len()
            ),
            sorted_set(&old_names),
        )));
    }
    if facts.total_steps <= 1 {
        return Ok(Some(error_result(
            format!(
                "Entry symbol '{resource}' no longer traces — it may have been \
                 renamed or removed. Workflow left unchanged."
            ),
            sorted_set(&old_names),
        )));
    }
    let new_steps = flow_to_workflow(&facts, max_steps);
    let new_names: HashSet<String> = new_steps
        .iter()
        .map(|s| s.name.clone().unwrap_or_default())
        .collect();
    let added = sorted_diff(&new_names, &old_names);
    let removed = sorted_diff(&old_names, &new_names);

    let redacted: Vec<WorkflowStep> = new_steps
        .iter()
        .map(|s| {
            let mut s = s.clone();
            if let Some(desc) = &s.description
                && !desc.is_empty()
            {
                s.description = Some(strip_private_data(desc));
            }
            s
        })
        .collect();
    let norm_cid = normalize_doc_id(bundle, &concept.concept_id);
    if write {
        let _lock = bundle.lock()?;
        let mut ext = concept.extensions.clone();
        set_ext(&mut ext, "steps", flow_steps_yaml(&redacted));
        let title = concept
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(&resource);
        let new_body = strip_private_data(&render_steps_body(title, &redacted));
        let mut updated = Concept {
            type_: concept.type_.clone(),
            title: concept.title.clone(),
            description: concept.description.clone(),
            resource: concept.resource.clone(),
            tags: concept.tags.clone(),
            concept_id: concept.concept_id.clone(),
            body: new_body,
            extensions: ext,
            ..Default::default()
        };
        bundle.write_concept(&mut updated)?;
        if let Err(e) = conn.execute(
            "DELETE FROM knowledge_embeddings WHERE doc_id = ?",
            rusqlite::params![norm_cid],
        ) && !e.to_string().contains("no such table")
        {
            return Err(ToolError(e.to_string()));
        }
    }
    Ok(Some(WorkflowSyncResult {
        concept_id: norm_cid,
        title: concept.title.clone().unwrap_or_default(),
        resource,
        old_step_count: old_steps.len(),
        new_step_count: redacted.len(),
        added,
        removed,
        error: None,
    }))
}

fn sorted_set(names: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = names.iter().cloned().collect();
    out.sort();
    out
}

fn sorted_diff(from: &HashSet<String>, without: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = from.difference(without).cloned().collect();
    out.sort();
    out
}

/// Steps yaml in flow_to_workflow's dict order (name, symbol, file, description).
fn flow_steps_yaml(steps: &[WorkflowStep]) -> Yaml {
    Yaml::Array(
        steps
            .iter()
            .map(|s| {
                let mut h = Hash::new();
                if let Some(n) = &s.name {
                    h.insert(ys("name"), ys(n));
                }
                if let Some(sym) = &s.symbol {
                    h.insert(ys("symbol"), ys(sym));
                }
                if let Some(f) = &s.file {
                    h.insert(ys("file"), ys(f));
                }
                if let Some(d) = &s.description {
                    h.insert(ys("description"), ys(d));
                }
                Yaml::Hash(h)
            })
            .collect(),
    )
}

// --- compass tools --------------------

/// Concept-id prefixes of promoted memories, which live beside the guides
/// they are not.
const PROMOTED_MEMORY_PREFIXES: &[&str] = &["compass/promoted-", "wiki/features/promoted-"];

/// True for a promoted memory's concept id, relative or absolute.
pub fn is_promoted_memory(concept_id: &str) -> bool {
    let id = concept_id.strip_suffix(".md").unwrap_or(concept_id);
    PROMOTED_MEMORY_PREFIXES.iter().any(|prefix| {
        id.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty())
            || id
                .split_once(&format!("/{prefix}"))
                .is_some_and(|(_, rest)| !rest.is_empty())
    })
}

/// First compass concept matching `module` by resource or concept id.
pub fn find_compass_concept(bundle: &Bundle, module: &str) -> Result<Option<Concept>, ToolError> {
    for cid in bundle.list_concepts(Some("compass/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept
            .resource
            .as_deref()
            .is_some_and(|r| r.contains(module))
            || cid.contains(module)
        {
            return Ok(Some(concept));
        }
    }
    Ok(None)
}

fn search_knowledge_data(
    bundle: &Bundle,
    query: &str,
    type_filter: &str,
    limit: usize,
) -> Result<Vec<Concept>, ToolError> {
    let mut results = bundle.search(query, None)?;
    if !type_filter.is_empty() {
        results.retain(|c| c.type_.starts_with(type_filter));
    }
    results.truncate(limit);
    Ok(results)
}

// --- flow compass ------------

/// Default step cap for flow-to-workflow conversion (the MCP tool default).
pub const DEFAULT_FLOW_STEP_LIMIT: usize = 20;

const MAX_FLOW_CHAIN_LINES: usize = 20;

/// Graph-grounded facts for one flow trace.
#[derive(Default)]
pub struct FlowFacts {
    pub entry: String,
    pub total_steps: usize,
    pub truncated: bool,
    pub chain_lines: Vec<String>,
    pub chain_raw: Vec<crate::graph::FlowNode>,
    pub branches: Vec<(String, Vec<String>)>,
    pub leaves: Vec<String>,
    pub modules: Vec<String>,
    pub cycles: Vec<(String, i64)>,
    pub ambiguous_entry: Vec<(String, String, String)>,
    /// The collision-safe coverage key (`name#suffix`), empty when unresolvable.
    pub coverage_key: String,
    branch_by_id: HashMap<String, Vec<String>>,
    leaf_ids: HashSet<String>,
    has_id_annotations: bool,
}

fn flow_node_annotations(
    conn: &Connection,
    chain: &[crate::graph::FlowNode],
) -> (HashMap<String, Vec<String>>, HashSet<String>) {
    let real_ids: Vec<&str> = chain
        .iter()
        .map(|n| n.id.as_str())
        .filter(|id| !id.is_empty() && !id.starts_with("name:"))
        .collect();
    let mut outgoing_by_id: HashMap<String, (HashSet<String>, Vec<String>)> = HashMap::new();
    for chunk in real_ids.chunks(900) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT e.source_id, e.target_id, COALESCE(t.name, e.target_name) AS callee_name \
             FROM edges e \
             JOIN symbols s ON e.source_id = s.id \
             JOIN files f ON s.file_id = f.id \
             LEFT JOIN symbols t ON e.target_id = t.id \
             WHERE e.source_id IN ({ph}) \
               AND e.target_id IS NOT NULL \
               AND e.kind IN ('calls', 'call', 'extends', 'implements') \
             ORDER BY f.repo_id, f.path, e.line, COALESCE(t.name, e.target_name)"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            break;
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        }) else {
            break;
        };
        for (src_id, tgt_id, callee_name) in rows.flatten() {
            let Some(name) = callee_name.filter(|s| !s.is_empty()) else {
                continue;
            };
            let entry = outgoing_by_id.entry(src_id).or_default();
            if entry.1.len() < crate::graph::CALLEES_LIMIT && entry.0.insert(tgt_id) {
                entry.1.push(name);
            }
        }
    }
    let mut branch_by_id: HashMap<String, Vec<String>> = HashMap::new();
    let mut leaf_ids: HashSet<String> = HashSet::new();
    for node in chain {
        if node.id.is_empty() || node.id.starts_with("name:") {
            continue;
        }
        match outgoing_by_id.get(&node.id) {
            Some((_, callees)) if callees.len() > 1 => {
                branch_by_id.insert(node.id.clone(), callees.clone());
            }
            Some((_, callees)) if !callees.is_empty() => {}
            _ => {
                if node.depth > 0 {
                    leaf_ids.insert(node.id.clone());
                }
            }
        }
    }
    (branch_by_id, leaf_ids)
}

fn repo_roots(conn: &Connection) -> Result<HashMap<String, String>, rusqlite::Error> {
    let mut stmt = conn.prepare("SELECT id, path FROM repos")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.collect()
}

fn rel_path(path: &str, repo: &str, roots: &HashMap<String, String>) -> String {
    if let Some(root) = roots.get(repo)
        && let Some(stripped) = path.strip_prefix(&format!("{root}/"))
    {
        return stripped.to_string();
    }
    path.to_string()
}

pub fn gather_flow_facts(
    conn: &Connection,
    entry: &str,
    entry_id: Option<&str>,
) -> Result<FlowFacts, rusqlite::Error> {
    let flow = crate::graph::trace_flow_opts(conn, entry, 8, entry_id);
    let roots = repo_roots(conn)?;
    let (branch_by_id, leaf_ids) = flow_node_annotations(conn, &flow.chain);
    let mut chain_lines = Vec::new();
    for node in &flow.chain {
        let indent = "  ".repeat(node.depth.max(0) as usize);
        let fname = if node.file.is_empty() {
            "?".to_string()
        } else {
            node.file
                .rsplit('/')
                .next()
                .unwrap_or(&node.file)
                .to_string()
        };
        chain_lines.push(format!(
            "{indent}- `{}` ({}, {}:{})",
            node.symbol, node.kind, fname, node.repo
        ));
    }
    let facts = FlowFacts {
        entry: entry.to_string(),
        total_steps: flow.total,
        truncated: flow.truncated,
        chain_lines,
        chain_raw: flow
            .chain
            .iter()
            .map(|node| {
                let mut node = node.clone();
                node.file = rel_path(&node.file, &node.repo, &roots);
                node
            })
            .collect(),
        branches: flow.branches,
        leaves: flow.leaves,
        modules: flow.modules,
        cycles: flow.cycles,
        ambiguous_entry: flow.ambiguous_entry,
        coverage_key: String::new(),
        branch_by_id,
        leaf_ids,
        has_id_annotations: true,
    };
    let coverage_key = flow_coverage_key(conn, entry, entry_id, &facts)?;
    Ok(FlowFacts {
        coverage_key,
        ..facts
    })
}

/// Deterministic 5-section body for a flow compass.
fn flow_template_body(facts: &FlowFacts) -> String {
    let mut lines: Vec<String> = vec![
        "# What Does This Flow Do?".to_string(),
        format!("- Entry point: `{}`", facts.entry),
        format!(
            "- Traces {} call step(s) across {} module(s).",
            facts.total_steps,
            facts.modules.len()
        ),
    ];
    if facts.truncated {
        lines.push(
            "- (trace truncated at the node or per-node callee limit; some branches omitted)"
                .to_string(),
        );
    }
    lines.push(String::new());

    lines.push("# Call Sequence".to_string());
    if facts.chain_lines.is_empty() {
        lines.push("- (no outgoing calls traced from the entry point)".to_string());
    } else {
        lines.extend(facts.chain_lines.iter().take(MAX_FLOW_CHAIN_LINES).cloned());
        if facts.chain_lines.len() > MAX_FLOW_CHAIN_LINES {
            let omitted = facts.chain_lines.len() - MAX_FLOW_CHAIN_LINES;
            lines.push(format!("- ... (+{omitted} more steps omitted)"));
        }
    }
    lines.push(String::new());

    lines.push("# Failure-Prone Steps".to_string());
    if !facts.branches.is_empty() {
        for (symbol, callees) in facts.branches.iter().take(5) {
            let shown: Vec<String> = callees.iter().take(4).map(|c| format!("`{c}`")).collect();
            lines.push(format!(
                "- `{symbol}` branches to {} -- a change here ripples to \
                 multiple downstream paths.",
                shown.join(", ")
            ));
        }
    }
    if !facts.leaves.is_empty() {
        let sample: Vec<String> = facts
            .leaves
            .iter()
            .take(5)
            .map(|l| format!("`{l}`"))
            .collect();
        lines.push(format!(
            "- Terminal calls (no outgoing structural edges): {}.",
            sample.join(", ")
        ));
    }
    if facts.branches.is_empty() && facts.leaves.is_empty() {
        lines.push("- (no branch points or terminal calls detected)".to_string());
    }
    lines.push(String::new());

    lines.push("# Modules Spanned".to_string());
    let mut seen_files: Vec<String> = Vec::new();
    for node in &facts.chain_raw {
        if !node.file.is_empty() && !seen_files.contains(&node.file) {
            seen_files.push(node.file.clone());
        }
    }
    if !seen_files.is_empty() {
        seen_files.sort();
        for f in seen_files.iter().take(8) {
            let fname = f.rsplit('/').next().unwrap_or(f);
            lines.push(format!("- `{fname}` (`{f}`)"));
        }
    } else if !facts.modules.is_empty() {
        for module in facts.modules.iter().take(6) {
            lines.push(module.clone());
        }
    } else {
        lines.push("- (single module)".to_string());
    }
    lines.push(String::new());

    lines.push("# Tribal Knowledge".to_string());
    if !facts.cycles.is_empty() {
        let cyc: Vec<String> = facts
            .cycles
            .iter()
            .take(3)
            .map(|(s, _)| format!("`{s}`"))
            .collect();
        lines.push(format!(
            "- Recursive/cyclic calls detected at: {}.",
            cyc.join(", ")
        ));
    }
    lines.push("- (populated from code comments and TODOs when an LLM is available)".to_string());
    lines.join("\n") + "\n"
}

fn flow_name_files(conn: &Connection, name: &str) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT f.path FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name = ?",
    )?;
    let rows = stmt.query_map([name], |r| r.get::<_, String>(0))?;
    rows.collect()
}

fn flow_same_file_ids(
    conn: &Connection,
    name: &str,
    file: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT s.id FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name = ? AND f.path = ?",
    )?;
    let rows = stmt.query_map(rusqlite::params![name, file], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// The collision-safe coverage key shared by detection and generation.
fn coverage_resource(
    name: &str,
    file: &str,
    files: &[String],
    local_ids: &[String],
    symbol_id: &str,
) -> String {
    if files.len() <= 1 && local_ids.len() <= 1 {
        return name.to_string();
    }
    let base = file.rsplit('/').next().unwrap_or("?");
    let mut bcounts: HashMap<&str, i64> = HashMap::new();
    for f in files {
        let b = f.rsplit('/').next().unwrap_or("?");
        *bcounts.entry(b).or_insert(0) += 1;
    }
    let suffix = if bcounts.get(base).copied().unwrap_or(0) > 1 {
        let parts: Vec<&str> = file.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            parts[parts.len() - 2..].join("/")
        } else {
            base.to_string()
        }
    } else {
        base.to_string()
    };
    let mut suffix = suffix;
    if local_ids.len() > 1 && !symbol_id.is_empty() {
        suffix = format!("{suffix}-{symbol_id}");
    }
    format!("{name}#{suffix}")
}

pub fn flow_coverage_key(
    conn: &Connection,
    entry: &str,
    entry_id: Option<&str>,
    facts: &FlowFacts,
) -> Result<String, rusqlite::Error> {
    let row = match entry_id {
        Some(id) => crate::graph::find_definition_by_id(conn, id),
        None => crate::graph::find_definition(conn, entry, 1)?
            .into_iter()
            .next(),
    };
    // The key follows the resolved symbol: its bare name, file, and id.
    let (name, entry_file, symbol_id) = match &row {
        Some(r) => (r.name.as_str(), r.file_path.clone(), r.id.as_str()),
        None => (
            entry,
            facts
                .chain_raw
                .first()
                .map(|n| n.file.clone())
                .unwrap_or_default(),
            "",
        ),
    };
    let files = flow_name_files(conn, name)?;
    let local_ids = flow_same_file_ids(conn, name, &entry_file)?;
    Ok(coverage_resource(
        name,
        &entry_file,
        &files,
        &local_ids,
        symbol_id,
    ))
}

/// The flow compass concept for an entry symbol (caller runs the critic).
pub fn generate_flow_compass(
    conn: &Connection,
    entry: &str,
    entry_id: Option<&str>,
    facts: &FlowFacts,
    resource: Option<&str>,
    title: Option<&str>,
) -> Result<Concept, rusqlite::Error> {
    let body = flow_template_body(facts);
    let key = match resource {
        Some(r) => r.to_string(),
        None => flow_coverage_key(conn, entry, entry_id, facts)?,
    };
    let safe_id = key.replace(['/', '.', '#'], "-");
    let last_segment = entry.rsplit('.').next().unwrap_or(entry).to_string();
    Ok(Concept {
        type_: "Compass".to_string(),
        title: Some(title.map_or_else(|| format!("Flow: {entry}"), str::to_string)),
        description: Some(format!("Execution flow traced from `{entry}`")),
        resource: Some(key),
        tags: vec!["flow".to_string(), last_segment],
        timestamp: Some(iso_utc_now()),
        concept_id: format!("compass/flow-{safe_id}"),
        body,
        ..Default::default()
    })
}

/// Convert flow facts into bounded annotated workflow steps.
pub fn flow_to_workflow(facts: &FlowFacts, max_steps: usize) -> Vec<WorkflowStep> {
    if max_steps == 0 {
        return Vec::new();
    }
    let branches: HashMap<&str, &Vec<String>> = facts
        .branches
        .iter()
        .map(|(s, c)| (s.as_str(), c))
        .collect();
    let entry = &facts.entry;
    let mut steps: Vec<WorkflowStep> = Vec::new();
    for node in &facts.chain_raw {
        if steps.len() >= max_steps {
            break;
        }
        let sym = &node.symbol;
        let use_id =
            facts.has_id_annotations && !node.id.is_empty() && !node.id.starts_with("name:");
        let mut desc_parts: Vec<String> = Vec::new();
        if *sym == *entry && node.depth == 0 {
            desc_parts.push("Entry point".to_string());
        }
        if !node.kind.is_empty() {
            desc_parts.push(node.kind.clone());
        }
        if let Some(parent) = &node.parent {
            desc_parts.push(format!("called by `{parent}`"));
        }
        let node_callees = if use_id {
            facts.branch_by_id.get(&node.id)
        } else {
            branches.get(sym.as_str()).copied()
        };
        if let Some(callees) = node_callees {
            let mut callee_str = callees
                .iter()
                .take(4)
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ");
            if callees.len() > 4 {
                callee_str += &format!(", +{} more", callees.len() - 4);
            }
            desc_parts.push(format!("branches to {callee_str}"));
        }
        let is_leaf = if use_id {
            facts.leaf_ids.contains(&node.id)
        } else {
            facts.leaves.iter().any(|l| l == sym)
        };
        if is_leaf {
            desc_parts.push("terminal — side effect".to_string());
        }
        steps.push(WorkflowStep {
            name: Some(sym.clone()),
            description: Some(desc_parts.join("; ")),
            symbol: Some(sym.clone()),
            file: Some(node.file.clone()),
        });
    }
    if facts.chain_raw.len() > max_steps {
        let omitted = facts.chain_raw.len() - max_steps;
        steps.push(WorkflowStep {
            name: Some(format!("(trace truncated — {omitted} more steps omitted)")),
            description: Some("Raise --max-steps to include deeper calls.".to_string()),
            symbol: None,
            file: None,
        });
    }
    steps
}

/// `generate_flow`: critic-gated flow compass (and optionally a workflow).
pub fn generate_flow_tool(
    bundle: &Bundle,
    conn: &Connection,
    entry: &str,
    as_workflow: bool,
    max_steps: usize,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: flow generation writes the knowledge store; \
             run it on the writable side"
                .to_string(),
        );
    }
    let facts = gather_flow_facts(conn, entry, None).map_err(|e| ToolError(e.to_string()))?;
    if facts.total_steps <= 1 {
        return Ok(format!(
            "No outgoing calls traced from '{entry}' — nothing to document."
        ));
    }

    let mut results: Vec<String> = Vec::new();
    if as_workflow {
        let steps = flow_to_workflow(&facts, max_steps);
        if steps.is_empty() {
            return Err(ToolError("add_workflow requires at least one step".into()));
        }
        let title = format!("Flow: {entry}");
        let mut body_lines = vec![format!("# {title}\n")];
        for (i, step) in steps.iter().enumerate() {
            let name = step
                .name
                .clone()
                .unwrap_or_else(|| format!("Step {}", i + 1));
            body_lines.push(format!("{}. **{name}**", i + 1));
            if let Some(desc) = &step.description
                && !desc.is_empty()
            {
                body_lines.push(format!("   {desc}"));
            }
            if let Some(symbol) = &step.symbol {
                body_lines.push(format!("   - symbol: `{symbol}`"));
            }
            if let Some(file) = &step.file
                && !file.is_empty()
            {
                body_lines.push(format!("   - file: `{file}`"));
            }
        }
        let last_segment = entry.rsplit('.').next().unwrap_or(entry).to_string();
        let cid = add_document(
            bundle,
            &title,
            &format!("{}\n", body_lines.join("\n")),
            "workflow",
            vec!["flow".to_string(), last_segment],
            Vec::new(),
            Vec::new(),
            Some(entry),
            None,
            None,
            Some(steps),
            None,
            "",
        )?;
        results.push(format!("Workflow: {cid} ({max_steps} steps max)"));
    }

    let concept = generate_flow_compass(conn, entry, None, &facts, None, None)
        .map_err(|e| ToolError(e.to_string()))?;
    let result = critic_concept(&concept, conn)?;
    if !result.passed {
        results.push(format!(
            "Compass REJECTED by critic (quality={:.2}, {} errors, {} warnings). \
             Workflow (if any) was still written.",
            result.quality_score,
            result.errors.len(),
            result.warnings.len()
        ));
        for e in result.errors.iter().take(8) {
            results.push(format!("  ERROR: {e}"));
        }
        for w in result.warnings.iter().take(4) {
            results.push(format!("  warn: {w}"));
        }
        if result
            .errors
            .iter()
            .any(|e| e.starts_with("Hallucinated/unresolved file path"))
        {
            results.push(
                "The body cited backtick references not found in the graph — \
                 rebuild (cairn build) or fix the references before promoting."
                    .to_string(),
            );
        }
        results.push(critic_verdict_block(&result));
        return Ok(results.join("\n"));
    }

    let mut concept = concept;
    bundle.write_concept(&mut concept)?;
    results.push(format!(
        "Compass: {} (quality={:.2})",
        concept.concept_id, result.quality_score
    ));
    results.push(critic_verdict_block(&result));
    Ok(results.join("\n"))
}

// --- module compass + coverage gaps ---

/// Module argument is ambiguous across repos or empty.
#[derive(Debug, Clone)]
pub struct ModuleResolutionError(pub String);

/// The flow facts as a queue-task facts hash.
pub fn flow_facts_yaml(facts: &FlowFacts) -> Hash {
    let mut h = Hash::new();
    h.insert(ys("entry"), ys(&facts.entry));
    h.insert(ys("mode"), ys("flow"));
    h.insert(ys("total_steps"), Yaml::Integer(facts.total_steps as i64));
    h.insert(ys("truncated"), Yaml::Boolean(facts.truncated));
    h.insert(
        ys("chain"),
        Yaml::Array(facts.chain_lines.iter().map(ys).collect()),
    );
    h.insert(
        ys("chain_raw"),
        Yaml::Array(
            facts
                .chain_raw
                .iter()
                .map(|n| {
                    let mut node = Hash::new();
                    node.insert(ys("symbol"), ys(&n.symbol));
                    node.insert(ys("kind"), ys(&n.kind));
                    node.insert(ys("file"), ys(&n.file));
                    node.insert(ys("repo"), ys(&n.repo));
                    node.insert(ys("depth"), Yaml::Integer(n.depth));
                    node.insert(
                        ys("parent"),
                        match &n.parent {
                            Some(p) => ys(p),
                            None => Yaml::Null,
                        },
                    );
                    Yaml::Hash(node)
                })
                .collect(),
        ),
    );
    h.insert(
        ys("branches"),
        Yaml::Array(
            facts
                .branches
                .iter()
                .map(|(symbol, callees)| {
                    let mut b = Hash::new();
                    b.insert(ys("symbol"), ys(symbol));
                    b.insert(ys("callees"), Yaml::Array(callees.iter().map(ys).collect()));
                    Yaml::Hash(b)
                })
                .collect(),
        ),
    );
    h.insert(
        ys("leaves"),
        Yaml::Array(facts.leaves.iter().map(ys).collect()),
    );
    h.insert(
        ys("modules"),
        Yaml::Array(facts.modules.iter().map(ys).collect()),
    );
    h.insert(
        ys("cycles"),
        Yaml::Array(
            facts
                .cycles
                .iter()
                .map(|(symbol, depth)| {
                    let mut c = Hash::new();
                    c.insert(ys("symbol"), ys(symbol));
                    c.insert(ys("depth"), Yaml::Integer(*depth));
                    Yaml::Hash(c)
                })
                .collect(),
        ),
    );
    h
}

/// One traced step as an editable Knowledge-workflow (writes the concept).
pub fn generate_flow_workflow(
    bundle: &Bundle,
    entry: &str,
    facts: &FlowFacts,
    max_steps: usize,
) -> Result<String, ToolError> {
    let steps = flow_to_workflow(facts, max_steps);
    let title = format!("Flow: {entry}");
    let last_segment = entry.rsplit('.').next().unwrap_or(entry).to_string();
    // Key by the collision-safe coverage key when the trace resolved one.
    let resource = if facts.coverage_key.is_empty() {
        entry
    } else {
        facts.coverage_key.as_str()
    };
    add_workflow(
        bundle,
        &title,
        steps,
        vec!["flow".to_string(), last_segment],
        Vec::new(),
        Vec::new(),
        Some(resource),
    )
}

/// Segment-anchored module-match params: exact, root-anchored, mid-path.
pub fn module_match_params(module_path: &str) -> (String, String, String) {
    let e = escape_like(module_path);
    (
        module_path.to_string(),
        format!("{e}/%"),
        format!("%/{e}/%"),
    )
}

pub fn resolve_module(
    conn: &Connection,
    module_path: &str,
    repo: Option<&str>,
) -> Result<(Option<String>, String), ModuleResolutionError> {
    let module_path = module_path
        .trim_matches('/')
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string();
    if module_path.is_empty() {
        return Err(ModuleResolutionError("module path is empty".into()));
    }
    let repo = match repo {
        Some(r) => Some(r.to_string()),
        None => infer_repo(conn, &module_path)?,
    };
    let normalized = repo
        .as_ref()
        .and_then(|r| module_path.strip_prefix(&format!("{r}/")))
        .unwrap_or(&module_path)
        .to_string();
    Ok((repo, normalized))
}

fn infer_repo(
    conn: &Connection,
    module_path: &str,
) -> Result<Option<String>, ModuleResolutionError> {
    let rows: Vec<(String, Option<String>)> = conn
        .prepare("SELECT id, path FROM repos")
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<Result<_, _>>()
        })
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    let repos: Vec<(String, String)> = rows
        .into_iter()
        .map(|(rid, path)| (rid, path.unwrap_or_default()))
        .collect();
    for (rid, _) in &repos {
        if module_path == rid || module_path.starts_with(&format!("{rid}/")) {
            return Ok(Some(rid.clone()));
        }
    }
    let rooted: Vec<String> = {
        let mut v: Vec<String> = repos
            .iter()
            .filter(|(_, path)| {
                let root = path.trim_end_matches('/');
                !root.is_empty() && root != "." && module_path.starts_with(&format!("{root}/"))
            })
            .map(|(rid, _)| rid.clone())
            .collect();
        v.sort();
        v
    };
    if rooted.len() > 1 {
        return Err(ModuleResolutionError(format!(
            "module '{}' matches multiple repos ({}); pass --repo to pick one",
            module_path,
            rooted.join(", ")
        )));
    }
    if let Some(first) = rooted.first() {
        return Ok(Some(first.clone()));
    }
    let (m0, m1, m2) = module_match_params(module_path);
    let rows: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT repo_id FROM files \
             WHERE (path = ? OR path LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\')",
        )
        .and_then(|mut stmt| {
            stmt.query_map(rusqlite::params![m0, m1, m2], |r| r.get::<_, String>(0))?
                .collect::<Result<_, _>>()
        })
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    if rows.len() > 1 {
        let mut candidates = rows;
        candidates.sort();
        return Err(ModuleResolutionError(format!(
            "module '{}' exists in multiple repos ({}); pass --repo to pick one",
            module_path,
            candidates.join(", ")
        )));
    }
    if let Some(only) = rows.first() {
        return Ok(Some(only.clone()));
    }
    let segment: Vec<String> = {
        let mut v: Vec<String> = repos
            .iter()
            .map(|(rid, _)| rid.clone())
            .filter(|rid| {
                rid != module_path && format!("/{module_path}/").contains(&format!("/{rid}/"))
            })
            .collect();
        v.sort();
        v
    };
    if segment.len() > 1 {
        return Err(ModuleResolutionError(format!(
            "module '{}' matches multiple repos ({}); pass --repo to pick one",
            module_path,
            segment.join(", ")
        )));
    }
    if let Some(first) = segment.first() {
        return Ok(Some(first.clone()));
    }
    if repos.len() == 1 {
        return Ok(Some(repos[0].0.clone()));
    }
    Ok(None)
}

fn symbols_in_module(
    conn: &Connection,
    module_path: &str,
    repo: Option<&str>,
) -> Result<Vec<crate::graph::SymbolRow>, rusqlite::Error> {
    let mut sql = "SELECT s.id, s.name, s.kind, s.qualified_name, s.line_start, \
                  f.path, f.repo_id \
                  FROM symbols s JOIN files f ON s.file_id = f.id \
                  WHERE (f.path = ? OR f.path LIKE ? ESCAPE '\\' \
                  OR f.path LIKE ? ESCAPE '\\')"
        .to_string();
    let (m0, m1, m2) = module_match_params(module_path);
    let mut params = vec![m0, m1, m2];
    if let Some(repo) = repo {
        sql.push_str(" AND f.repo_id = ?");
        params.push(repo.to_string());
    }
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(crate::graph::SymbolRow {
            id: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            qualified_name: r.get(3)?,
            line_start: r.get(4)?,
            line_end: None,
            file_path: r.get(5)?,
            repo: r.get(6)?,
        });
    }
    Ok(out)
}

/// One key file with its incoming-reference score and sample symbols.
pub struct KeyFile {
    pub path: String,
    pub repo: String,
    pub score: i64,
    pub symbols: Vec<String>,
}

fn rank_key_files(
    conn: &Connection,
    symbols: &[crate::graph::SymbolRow],
    top: usize,
) -> Result<Vec<KeyFile>, rusqlite::Error> {
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = symbols.iter().map(|s| s.id.clone()).collect();
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT target_id, COUNT(*) AS c FROM edges \
         WHERE target_id IN ({placeholders}) GROUP BY target_id"
    );
    let mut incoming: HashMap<String, i64> = HashMap::new();
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(ids.iter()))?;
    while let Some(r) = rows.next()? {
        incoming.insert(r.get::<_, String>(0)?, r.get::<_, i64>(1)?);
    }
    // Insertion order is kept for tied scores.
    let mut order: Vec<String> = Vec::new();
    let mut scores: HashMap<String, KeyFile> = HashMap::new();
    for s in symbols {
        let n = incoming.get(&s.id).copied().unwrap_or(0);
        if !scores.contains_key(&s.file_path) {
            order.push(s.file_path.clone());
            scores.insert(
                s.file_path.clone(),
                KeyFile {
                    path: s.file_path.clone(),
                    repo: s.repo.clone(),
                    score: 0,
                    symbols: Vec::new(),
                },
            );
        }
        let entry = scores.get_mut(&s.file_path).expect("just inserted");
        entry.score += n;
        entry.symbols.push(s.name.clone());
    }
    let mut ranked: Vec<KeyFile> = order
        .into_iter()
        .map(|p| scores.remove(&p).expect("key order"))
        .collect();
    ranked.sort_by_key(|k| std::cmp::Reverse(k.score));
    ranked.truncate(top);
    Ok(ranked)
}

fn cross_module_deps(
    conn: &Connection,
    module_path: &str,
    repo: Option<&str>,
) -> Result<Vec<String>, rusqlite::Error> {
    let legacy_repo_root = match repo {
        Some(r) => conn
            .prepare("SELECT path FROM repos WHERE id = ?")
            .and_then(|mut stmt| stmt.query_row([r], |row| row.get::<_, String>(0)))
            .unwrap_or_default(),
        None => String::new(),
    };
    let outside = match repo {
        Some(_) => {
            "NOT ((f2.path = ? OR f2.path LIKE ? ESCAPE '\\' OR f2.path LIKE ? ESCAPE '\\') \
             AND f2.repo_id = ?)"
        }
        None => "NOT (f2.path = ? OR f2.path LIKE ? ESCAPE '\\' OR f2.path LIKE ? ESCAPE '\\')",
    };
    let mut sql = format!(
        "SELECT DISTINCT f2.path AS target_path, f2.repo_id AS target_repo \
         FROM edges e \
         JOIN symbols s1 ON e.source_id = s1.id \
         JOIN files f1 ON s1.file_id = f1.id \
         JOIN symbols s2 ON e.target_id = s2.id \
         JOIN files f2 ON s2.file_id = f2.id \
         WHERE (f1.path = ? OR f1.path LIKE ? ESCAPE '\\' OR f1.path LIKE ? ESCAPE '\\') \
         AND {outside}"
    );
    let mut params: Vec<String> = Vec::new();
    let (f0, f1p, f2p) = module_match_params(module_path);
    params.extend([f0.clone(), f1p.clone(), f2p.clone()]);
    params.extend([f0, f1p, f2p]);
    if let Some(r) = repo {
        params.push(r.to_string());
        sql.push_str(" AND f1.repo_id = ?");
        params.push(r.to_string());
    }
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(params.iter()))?;
    let mut mods: Vec<String> = Vec::new();
    while let Some(r) = rows.next()? {
        let target_repo: String = r.get(1)?;
        let mut rel: String = r.get(0)?;
        if !legacy_repo_root.is_empty()
            && let Some(stripped) = rel.strip_prefix(&format!("{legacy_repo_root}/"))
        {
            rel = stripped.to_string();
        }
        let parts: Vec<&str> = rel
            .split('/')
            .filter(|p| !p.is_empty() && !matches!(*p, "src" | "main" | "java" | "kotlin"))
            .collect();
        let module = if parts.is_empty() {
            target_repo.clone()
        } else {
            format!("{}/{}", target_repo, parts[..parts.len().min(2)].join("/"))
        };
        if !mods.contains(&module) {
            mods.push(module);
        }
    }
    mods.sort();
    mods.truncate(8);
    Ok(mods)
}

/// Top communities intersecting `symbols` by (-size, label) with each community's in-module hub.
fn subsystems_fact(
    conn: &Connection,
    symbols: &[crate::graph::SymbolRow],
) -> Vec<(String, i64, Option<String>)> {
    if symbols.is_empty() {
        return Vec::new();
    }
    type HubRank = (i64, String, String);
    let ids: Vec<&str> = symbols.iter().map(|s| s.id.as_str()).collect();
    let mut by_comm: HashMap<i64, (String, i64, Option<HubRank>)> = HashMap::new();
    for chunk in ids.chunks(900) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT c.id, c.label, c.size, sc.structural_degree, f.path, s.qualified_name \
             FROM symbol_communities sc \
             JOIN communities c ON c.id = sc.community_id \
             JOIN symbols s ON s.id = sc.symbol_id \
             JOIN files f ON f.id = s.file_id \
             WHERE sc.symbol_id IN ({ph})"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        }) else {
            return Vec::new();
        };
        for (cid, label, size, deg, path, qname) in rows.flatten() {
            let entry = by_comm.entry(cid).or_insert_with(|| (label, size, None));
            if let Some(qn) = qname {
                let replace = match &entry.2 {
                    None => true,
                    Some((best_deg, best_path, best_qn)) => {
                        (std::cmp::Reverse(deg), &path, &qn)
                            < (std::cmp::Reverse(*best_deg), best_path, best_qn)
                    }
                };
                if replace {
                    entry.2 = Some((deg, path, qn));
                }
            }
        }
    }
    let mut out: Vec<(String, i64, Option<String>)> = by_comm
        .into_values()
        .map(|(label, size, hub)| (label, size, hub.map(|(_, _, qn)| qn)))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.truncate(5);
    out
}

fn is_gradle_repo(conn: &Connection, repo: &str) -> bool {
    let names = [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
    ];
    let patterns: Vec<String> = names
        .iter()
        .flat_map(|n| [(*n).to_string(), format!("/{n}")])
        .collect();
    let ph = vec!["path LIKE ?"; patterns.len()].join(" OR ");
    let sql = format!("SELECT 1 FROM files WHERE repo_id = ? AND ({ph}) LIMIT 1");
    conn.prepare(&sql)
        .and_then(|mut stmt| {
            stmt.exists(rusqlite::params_from_iter(
                std::iter::once(repo.to_string()).chain(patterns),
            ))
        })
        .unwrap_or(false)
}

fn quick_commands(conn: &Connection, repo: Option<&str>) -> Vec<String> {
    let mut cmds = Vec::new();
    if let Some(repo) = repo
        && is_gradle_repo(conn, repo)
    {
        cmds.push(format!(
            "Build {repo}: `./gradlew :assembleDebug` (run in {repo}/)"
        ));
    }
    cmds.push("Find callers: `cairn callers <symbol>`".to_string());
    cmds
}

fn derive_title(module_path: &str) -> String {
    let parts: Vec<&str> = module_path
        .trim_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() >= 2 {
        parts[parts.len() - 2..].join(" / ")
    } else {
        parts.first().copied().unwrap_or(module_path).to_string()
    }
}

/// The deterministic 5-question compass body.
fn template_body(
    symbols: &[crate::graph::SymbolRow],
    key_files: &[KeyFile],
    cross_deps: &[String],
    subsystems: &[(String, i64, Option<String>)],
) -> String {
    let mut lines = vec!["# What Does This Module Do?".to_string()];
    let mut kinds: Vec<(String, i64)> = Vec::new();
    for s in symbols {
        match kinds.iter_mut().find(|(k, _)| *k == s.kind) {
            Some((_, n)) => *n += 1,
            None => kinds.push((s.kind.clone(), 1)),
        }
    }
    kinds.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let summary = kinds
        .iter()
        .take(5)
        .map(|(k, v)| format!("{k}({v})"))
        .collect::<Vec<_>>()
        .join(", ");
    lines.push(format!("- {} symbols: {summary}", symbols.len()));
    lines.push(String::new());
    if !subsystems.is_empty() {
        lines.push("# Subsystems".to_string());
        for (label, size, hub) in subsystems {
            match hub {
                Some(h) => lines.push(format!("- {label} ({size} symbols) - hub `{h}`")),
                None => lines.push(format!("- {label} ({size} symbols)")),
            }
        }
        lines.push(String::new());
    }
    lines.push("# Common Modification Patterns".to_string());
    if key_files.is_empty() {
        lines.push("- (no files with incoming references detected)".to_string());
    } else {
        for kf in key_files {
            let fname = kf.path.rsplit('/').next().unwrap_or(&kf.path);
            let sample: Vec<&str> = kf.symbols.iter().take(3).map(String::as_str).collect();
            let sample = if sample.is_empty() {
                "various"
            } else {
                &sample.join(", ")
            };
            lines.push(format!(
                "- `{fname}` - {} (refs: {}; e.g. {sample})",
                kf.repo, kf.score
            ));
        }
    }
    lines.push(String::new());
    lines.push("# Build-Failure Patterns".to_string());
    let mut section: Vec<String> = Vec::new();
    let top_score = key_files.first().map(|k| k.score).unwrap_or(0);
    if top_score > 20 {
        let top = key_files[0]
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&key_files[0].path);
        section.push(format!(
            "- `{top}` is a high-traffic file ({top_score} incoming refs); changes ripple \
             widely — check `cairn impact` before modifying."
        ));
    }
    if !cross_deps.is_empty() {
        section.push(format!(
            "- This module reaches {} other modules; verify cross-module impact before \
             refactoring.",
            cross_deps.len()
        ));
    }
    if symbols.len() > 50 {
        section.push(format!(
            "- Large module ({} symbols); consider splitting if adding features.",
            symbols.len()
        ));
    }
    if section.is_empty() {
        section.push(
            "- (run the critic pass with an LLM to surface deeper tribal knowledge)".to_string(),
        );
    }
    lines.extend(section);
    lines.push(String::new());
    lines.push("# Cross-Module Dependencies".to_string());
    for m in cross_deps.iter().take(4) {
        lines.push(format!("- {} (`{m}`)", m.rsplit('/').next().unwrap_or(m)));
    }
    if cross_deps.is_empty() {
        lines.push("- (no cross-module references found)".to_string());
    }
    lines.push(String::new());
    lines.push("# Tribal Knowledge".to_string());
    lines.push("- (populated from code comments and TODOs when an LLM is available)".to_string());
    lines.join("\n") + "\n"
}

/// The one compass concept identity for a module.
fn compass_concept(module_path: &str, repo: Option<&str>, body: String) -> Concept {
    let title = derive_title(module_path);
    let concept_id = format!(
        "compass/{}",
        module_path.trim_matches('/').replace('/', "-")
    );
    let mut tags: Vec<String> = repo
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .into_iter()
        .collect();
    tags.extend(
        module_path
            .split('/')
            .filter(|p| !p.is_empty())
            .map(str::to_string),
    );
    tags.truncate(6);
    Concept {
        type_: "Compass".to_string(),
        title: Some(title),
        description: Some(format!("Navigation guide for {module_path}")),
        resource: Some(module_path.to_string()),
        tags,
        timestamp: Some(iso_utc_now()),
        concept_id,
        body,
        ..Default::default()
    }
}

/// The module's symbols; a module without symbols is a resolution error.
fn module_symbols(
    conn: &Connection,
    module_path: &str,
    repo: Option<&str>,
) -> Result<Vec<crate::graph::SymbolRow>, ModuleResolutionError> {
    let symbols = symbols_in_module(conn, module_path, repo)
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    if symbols.is_empty() {
        return Err(ModuleResolutionError(format!(
            "no symbols found for module '{module_path}'"
        )));
    }
    Ok(symbols)
}

/// Generate the deterministic compass concept for a module path.
pub fn generate_compass(
    conn: &Connection,
    bundle: &Bundle,
    module_path: &str,
    repo: Option<&str>,
) -> Result<Concept, ModuleResolutionError> {
    let (repo, module_path) = resolve_module(conn, module_path, repo)?;
    let symbols = module_symbols(conn, &module_path, repo.as_deref())?;
    let key_files =
        rank_key_files(conn, &symbols, 5).map_err(|e| ModuleResolutionError(e.to_string()))?;
    let cross_deps = cross_module_deps(conn, &module_path, repo.as_deref())
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    let body = template_body(
        &symbols,
        &key_files,
        &cross_deps,
        &subsystems_fact(conn, &symbols),
    );
    let mut concept = compass_concept(&module_path, repo.as_deref(), body.clone());
    concept.body = preserved_concept_notes(bundle, &concept.concept_id, &body);
    Ok(concept)
}

/// The compass concept for an externally synthesized body (resolved module).
pub fn compass_concept_from_body(
    conn: &Connection,
    bundle: &Bundle,
    module_path: &str,
    repo: Option<&str>,
    body: &str,
) -> Result<Concept, ModuleResolutionError> {
    let (repo, module_path) = resolve_module(conn, module_path, repo)?;
    let mut concept = compass_concept(&module_path, repo.as_deref(), body.to_string());
    concept.body = preserved_concept_notes(bundle, &concept.concept_id, body);
    Ok(concept)
}

/// Graph-grounded module facts for the compass-synthesize queue task.
pub struct CompassFacts {
    pub resource: String,
    pub module: String,
    /// The resolved owning repo (not part of the queue-task facts dict).
    pub repo: Option<String>,
    pub symbol_count: usize,
    pub key_files: Vec<(String, i64)>,
    pub cross_deps: Vec<String>,
    pub quick_commands: Vec<String>,
    pub subsystems: Vec<(String, i64, Option<String>)>,
    pub symbol_names: Vec<String>,
}

/// The module facts as a queue-task facts hash.
pub fn compass_facts_yaml(facts: &CompassFacts) -> Hash {
    let mut h = Hash::new();
    h.insert(ys("resource"), ys(&facts.resource));
    h.insert(ys("module"), ys(&facts.module));
    h.insert(ys("symbol_count"), Yaml::Integer(facts.symbol_count as i64));
    h.insert(
        ys("key_files"),
        Yaml::Array(
            facts
                .key_files
                .iter()
                .map(|(file, refs)| {
                    let mut kf = Hash::new();
                    kf.insert(ys("file"), ys(file));
                    kf.insert(ys("refs"), Yaml::Integer(*refs));
                    Yaml::Hash(kf)
                })
                .collect(),
        ),
    );
    h.insert(
        ys("cross_deps"),
        Yaml::Array(facts.cross_deps.iter().map(ys).collect()),
    );
    h.insert(
        ys("quick_commands"),
        Yaml::Array(facts.quick_commands.iter().map(ys).collect()),
    );
    h.insert(
        ys("subsystems"),
        Yaml::Array(
            facts
                .subsystems
                .iter()
                .map(|(label, size, hub)| {
                    let mut s = Hash::new();
                    s.insert(ys("label"), ys(label));
                    s.insert(ys("size"), Yaml::Integer(*size));
                    s.insert(ys("hub"), hub.as_deref().map(ys).unwrap_or(Yaml::Null));
                    Yaml::Hash(s)
                })
                .collect(),
        ),
    );
    h.insert(
        ys("symbol_names"),
        Yaml::Array(facts.symbol_names.iter().map(ys).collect()),
    );
    h
}

/// Gather the module facts (single source of truth for queue synthesis).
pub fn gather_module_facts(
    conn: &Connection,
    module_path: &str,
    repo: Option<&str>,
) -> Result<CompassFacts, ModuleResolutionError> {
    let (repo, module_path) = resolve_module(conn, module_path, repo)?;
    let symbols = module_symbols(conn, &module_path, repo.as_deref())?;
    let key_files =
        rank_key_files(conn, &symbols, 5).map_err(|e| ModuleResolutionError(e.to_string()))?;
    let cross_deps = cross_module_deps(conn, &module_path, repo.as_deref())
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    let commands = quick_commands(conn, repo.as_deref());
    Ok(CompassFacts {
        key_files: key_files
            .iter()
            .map(|kf| {
                (
                    kf.path.rsplit('/').next().unwrap_or(&kf.path).to_string(),
                    kf.score,
                )
            })
            .collect(),
        resource: module_path.clone(),
        module: module_path,
        repo,
        symbol_count: symbols.len(),
        cross_deps,
        quick_commands: commands,
        subsystems: subsystems_fact(conn, &symbols),
        symbol_names: symbols.iter().take(40).map(|s| s.name.clone()).collect(),
    })
}

/// Modules (per repo) that lack a compass concept, in store order.
pub fn detect_gaps(conn: &Connection, bundle: &Bundle) -> Vec<String> {
    let all_modules = gap_candidate_modules(conn);
    let repo_ids: HashSet<String> = conn
        .prepare("SELECT id FROM repos")
        .and_then(|mut stmt| {
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<_, _>>()
        })
        .unwrap_or_default();
    let mut covered: Vec<(Option<String>, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("compass/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if let Some(resource) = &concept.resource
            && !resource.is_empty()
        {
            let repo = concept
                .tags
                .first()
                .filter(|t| repo_ids.contains(*t))
                .cloned();
            covered.push((repo, resource.clone()));
        }
    }
    all_modules
        .into_iter()
        .filter(|module| {
            let (repo_id, rel) = match module.split_once('/') {
                Some((r, rest)) => (r, rest),
                None => (module.as_str(), ""),
            };
            !covered.iter().any(|(c_repo, c)| {
                c_repo.as_deref().is_none_or(|cr| cr == repo_id)
                    && (rel == c.as_str()
                        || rel.starts_with(&format!("{c}/"))
                        || c.starts_with(&format!("{rel}/")))
            })
        })
        .collect()
}

fn gap_candidate_modules(conn: &Connection) -> Vec<String> {
    let repos: Vec<(String, String)> = conn
        .prepare("SELECT id, path FROM repos")
        .and_then(|mut stmt| {
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<_, _>>()
        })
        .unwrap_or_default();
    let mut modules = Vec::new();
    for (repo_id, repo_path) in &repos {
        let paths: Vec<String> = conn
            .prepare("SELECT path FROM files WHERE repo_id = ?")
            .and_then(|mut stmt| {
                stmt.query_map([repo_id], |r| r.get::<_, String>(0))?
                    .collect::<Result<_, _>>()
            })
            .unwrap_or_default();
        let mut dirs: Vec<String> = Vec::new();
        for path in &paths {
            let rel = path.replacen(&format!("{repo_path}/"), "", 1);
            let parts: Vec<&str> = rel.split('/').collect();
            if parts.len() >= 3 {
                let segments = if parts.len() > 3 {
                    parts[..3].join("/")
                } else {
                    parts[..parts.len() - 1].join("/")
                };
                let dir = format!("{repo_id}/{segments}");
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        dirs.sort();
        for dir in dirs {
            let prefix = dir.split_once('/').map(|(_, p)| p).unwrap_or("");
            let root = repo_path.trim_end_matches('/');
            let rooted = format!("{root}/{prefix}");
            let prefixes: Vec<&str> = if root.is_empty() {
                vec![prefix]
            } else {
                vec![prefix, rooted.as_str()]
            };
            let n: i64 = prefixes
                .iter()
                .map(|p| -> i64 {
                    conn.prepare(
                        "SELECT COUNT(*) AS c FROM symbols s JOIN files f ON s.file_id=f.id \
                         WHERE f.repo_id = ? AND (f.path = ? OR f.path LIKE ? ESCAPE '\\')",
                    )
                    .and_then(|mut stmt| {
                        stmt.query_row(
                            rusqlite::params![repo_id, p, format!("{}{}", escape_like(p), "/%")],
                            |r| r.get::<_, i64>(0),
                        )
                    })
                    .unwrap_or(0)
                })
                .sum();
            if n >= 5 {
                modules.push(dir);
            }
        }
    }
    modules
}

/// One flow-coverage candidate with its classification.
pub struct FlowGapEntry {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub file: String,
    pub repo: String,
    pub out_edges: i64,
    pub resource: String,
    pub colliding: bool,
    pub covered: bool,
}

/// Flow candidates over the edge threshold, split by compass coverage.
pub struct FlowGaps {
    pub uncovered: Vec<FlowGapEntry>,
    pub covered: Vec<FlowGapEntry>,
    pub unreadable: Vec<String>,
}

pub fn detect_flow_gaps(
    conn: &Connection,
    bundle: &Bundle,
    min_edges: i64,
) -> Result<FlowGaps, ToolError> {
    let candidates = flow_candidates(conn, min_edges)?;
    let mut covered_resources: HashSet<String> = HashSet::new();
    let mut unreadable: Vec<String> = Vec::new();
    for cid in bundle.list_concepts(Some("compass/flow-")) {
        match bundle.read_concept(&cid) {
            Err(_) => unreadable.push(cid),
            Ok(concept) => {
                if let Some(resource) = &concept.resource
                    && !resource.is_empty()
                {
                    covered_resources.insert(resource.clone());
                }
            }
        }
    }
    let mut uncovered = Vec::new();
    let mut covered = Vec::new();
    for c in candidates {
        let files = flow_name_files(conn, &c.name).map_err(|e| ToolError(e.to_string()))?;
        let local_ids =
            flow_same_file_ids(conn, &c.name, &c.file).map_err(|e| ToolError(e.to_string()))?;
        let resource = coverage_resource(&c.name, &c.file, &files, &local_ids, &c.id);
        let entry = FlowGapEntry {
            covered: covered_resources.contains(&resource),
            colliding: files.len() > 1 || local_ids.len() > 1,
            resource,
            id: c.id,
            name: c.name,
            kind: c.kind,
            file: c.file,
            repo: c.repo,
            out_edges: c.out_edges,
        };
        if entry.covered {
            covered.push(entry);
        } else {
            uncovered.push(entry);
        }
    }
    Ok(FlowGaps {
        uncovered,
        covered,
        unreadable,
    })
}

struct FlowCandidate {
    id: String,
    name: String,
    kind: String,
    file: String,
    repo: String,
    out_edges: i64,
}

fn flow_candidates(conn: &Connection, min_edges: i64) -> Result<Vec<FlowCandidate>, ToolError> {
    let kinds = crate::graph::STRUCTURAL_EDGE_KINDS;
    let kind_ph = vec!["?"; kinds.len()].join(",");
    let sql = format!(
        "SELECT s.id, s.name, s.kind, f.path AS file_path, f.repo_id AS repo, \
         COUNT(e.id) AS out_edges \
         FROM symbols s \
         JOIN files f ON s.file_id = f.id \
         JOIN edges e ON e.source_id = s.id \
         WHERE e.target_id IS NOT NULL \
         AND e.kind IN ({kind_ph}) \
         AND s.kind IN ('function', 'method') \
         GROUP BY s.id \
         HAVING out_edges >= ? \
         ORDER BY out_edges DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ToolError(e.to_string()))?;
    let params: Vec<&dyn rusqlite::ToSql> = kinds
        .iter()
        .map(|k| k as &dyn rusqlite::ToSql)
        .chain(std::iter::once(&min_edges as &dyn rusqlite::ToSql))
        .collect();
    let mut rows = stmt
        .query(params.as_slice())
        .map_err(|e| ToolError(e.to_string()))?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(|e| ToolError(e.to_string()))? {
        out.push(FlowCandidate {
            id: r.get(0).map_err(|e| ToolError(e.to_string()))?,
            name: r.get(1).map_err(|e| ToolError(e.to_string()))?,
            kind: r.get(2).map_err(|e| ToolError(e.to_string()))?,
            file: r.get(3).map_err(|e| ToolError(e.to_string()))?,
            repo: r.get(4).map_err(|e| ToolError(e.to_string()))?,
            out_edges: r.get(5).map_err(|e| ToolError(e.to_string()))?,
        });
    }
    Ok(out)
}

// --- compass router ---------------------------------------------------------------

struct IntentPattern {
    re: Regex,
    intent: &'static str,
    layer: &'static str,
}

fn intent_patterns() -> &'static Vec<IntentPattern> {
    static PATTERNS: OnceLock<Vec<IntentPattern>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (
                r"\b(business rule|business policy)\b",
                "knowledge_lookup",
                "L5",
            ),
            (
                r"\b(impact of changing|affects which|what repos)\b",
                "knowledge_impact",
                "L5",
            ),
            (r"\b(requirement|epic)\b", "knowledge_lookup", "L5"),
            (r"\bpolicy\b", "knowledge_lookup", "L5"),
            (
                r"\b(where is|defined|find definition|definition of)\b",
                "definition_lookup",
                "L1",
            ),
            (
                r"\b(calls|callers|callees|who calls|invokes)\b",
                "call_graph",
                "L1",
            ),
            (
                r"\b(impact|breaks|what if i change|blast radius)\b",
                "impact_analysis",
                "L1",
            ),
            (
                r"\b(how does|how do|flow|process|works?)\b",
                "feature_understanding",
                "L2",
            ),
            (r"\b(pattern|architecture|design)\b", "architecture", "L2"),
            (
                r"\b(navigate|where do i start|guide|onboard)\b",
                "module_navigation",
                "L3",
            ),
            (
                r"\b(gotcha|trap|non-obvious|watch out|pitfall)\b",
                "non_obvious_gotchas",
                "L3",
            ),
            (
                r"\b(why did|decision|chose|rationale)\b",
                "past_decisions",
                "L4",
            ),
            (
                r"\b(mistake|error|wrong|forgot|bug we hit)\b",
                "common_mistakes",
                "L4",
            ),
        ]
        .into_iter()
        .map(|(p, intent, layer)| IntentPattern {
            re: Regex::new(p).expect("intent regex"),
            intent,
            layer,
        })
        .collect()
    })
}

/// Classify a natural-language query into `(intent, layer)`.
pub fn classify_intent(query: &str) -> (&'static str, &'static str) {
    let q_lower = query.to_lowercase();
    for p in intent_patterns() {
        if p.re.is_match(&q_lower) {
            return (p.intent, p.layer);
        }
    }
    ("complex", "ALL")
}

const CAMELCASE_STOP: &[&str] = &[
    "The", "How", "Why", "What", "When", "Where", "Layer", "Does", "Did", "Are", "Is",
];

fn router_stop_words() -> HashSet<String> {
    let mut set: HashSet<String> = BASE_STOP_WORDS.iter().map(|s| s.to_string()).collect();
    for w in ["handle", "handles", "handled", "handling"] {
        set.insert(w.to_string());
    }
    set
}

fn extract_symbol_token(query: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b([A-Z][a-zA-Z0-9]{2,})\b").expect("camelcase regex"));
    for m in re.captures_iter(query) {
        let m = m[1].to_string();
        if !CAMELCASE_STOP.contains(&m.as_str()) {
            return m;
        }
    }
    String::new()
}

fn extract_query_tokens(query: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b([A-Z][a-zA-Z0-9]{2,})\b").expect("camelcase regex"));
    let stop = router_stop_words();
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_lower = HashSet::new();
    let q = query.trim();
    for m in re.captures_iter(q) {
        let m = m[1].to_string();
        if !CAMELCASE_STOP.contains(&m.as_str()) && !seen.contains(&m) {
            seen_lower.insert(m.to_lowercase());
            seen.insert(m.clone());
            tokens.push(m);
        }
    }
    for tok in simple_tokenize(q, Some(&stop)) {
        if !seen.contains(&tok) && !seen_lower.contains(&tok) {
            seen_lower.insert(tok.clone());
            seen.insert(tok.clone());
            tokens.push(tok);
        }
    }
    tokens
}

fn stem_token(token: &str) -> String {
    const TRANSFORMS: &[(&str, &str)] = &[
        ("ies", "y"),
        ("ied", "y"),
        ("ing", ""),
        ("tion", ""),
        ("ment", ""),
        ("ness", ""),
        ("able", ""),
        ("ible", ""),
        ("ful", ""),
        ("ous", ""),
    ];
    for (suffix, replacement) in TRANSFORMS {
        if let Some(stem) = token.strip_suffix(suffix) {
            let stem = format!("{stem}{replacement}");
            if stem.len() >= 3 {
                return stem;
            }
        }
    }
    if token.ends_with("es") && token.len() > 5 {
        return token[..token.len() - 2].to_string();
    }
    if token.ends_with('s') && token.len() > 4 {
        return token[..token.len() - 1].to_string();
    }
    if token.ends_with("ed") && token.len() > 5 {
        return token[..token.len() - 2].to_string();
    }
    String::new()
}

// --- router graph read (lexical + traversal subset the router needs) ---------------

struct SymbolRow {
    id: String,
    kind: String,
    name: String,
    file_path: String,
    line_start: Option<i64>,
    repo: String,
}

use crate::tools_search::{is_fts_prefix_pattern, pattern_to_fts};

fn like_symbol_rows(
    conn: &Connection,
    pattern: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let mut sql_pattern: String = pattern
        .split('*')
        .map(|s| {
            s.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        })
        .collect::<Vec<_>>()
        .join("%");
    if !pattern.contains('*') {
        sql_pattern = format!("%{sql_pattern}%");
    }
    let mut stmt = conn.prepare(
        "SELECT s.*, f.path AS file_path, f.repo_id AS repo FROM symbols s \
         JOIN files f ON s.file_id = f.id WHERE s.name LIKE ? ESCAPE '\\' \
         ORDER BY s.name LIMIT ?",
    )?;
    let mapped = stmt.query_map(rusqlite::params![sql_pattern, limit], |row| {
        Ok(SymbolRow {
            id: row.get("id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            file_path: row.get("file_path")?,
            line_start: row.get("line_start")?,
            repo: row.get("repo")?,
        })
    })?;
    mapped.collect()
}

fn fts_symbol_rows(
    conn: &Connection,
    fts_query: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT s.*, f.path AS file_path, f.repo_id AS repo, bm25(symbols_fts) AS rank \
         FROM symbols_fts JOIN symbols s ON s.rowid = symbols_fts.rowid \
         JOIN files f ON s.file_id = f.id WHERE symbols_fts MATCH ? \
         ORDER BY rank LIMIT ?",
    )?;
    let mapped = stmt.query_map(rusqlite::params![fts_query, limit], |row| {
        Ok(SymbolRow {
            id: row.get("id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            file_path: row.get("file_path")?,
            line_start: row.get("line_start")?,
            repo: row.get("repo")?,
        })
    })?;
    mapped.collect()
}

/// Router-local `search_symbols` (BM25 FTS with the LIKE fallback + merge).
fn router_search_symbols(conn: &Connection, pattern: &str, limit: i64) -> Vec<SymbolRow> {
    let Some(fts_query) = pattern_to_fts(pattern) else {
        return like_symbol_rows(conn, pattern, limit).unwrap_or_default();
    };
    let mut rows = match fts_symbol_rows(conn, &fts_query, limit) {
        Ok(rows) => rows,
        Err(_) => return like_symbol_rows(conn, pattern, limit).unwrap_or_default(),
    };
    if !is_fts_prefix_pattern(pattern) && (rows.len() as i64) < limit {
        let mut seen: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
        if let Ok(extra) = like_symbol_rows(conn, pattern, limit) {
            for r in extra {
                let id = r.id.clone();
                if seen.insert(id) {
                    rows.push(r);
                    if rows.len() as i64 >= limit {
                        break;
                    }
                }
            }
        }
    }
    rows
}

struct EdgeRef {
    name: String,
    file_path: String,
    edge_line: Option<i64>,
}

fn router_callers(conn: &Connection, name: &str, limit: i64) -> Vec<EdgeRef> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT s.name AS caller_name, f.path AS file_path, e.line AS edge_line \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         WHERE e.target_id IN (SELECT id FROM symbols WHERE name = ?) \
         ORDER BY f.repo_id, f.path, e.line, s.name LIMIT ?",
    ) else {
        return Vec::new();
    };
    let mapped = stmt.query_map(rusqlite::params![name, limit], |row| {
        Ok(EdgeRef {
            name: row.get(0)?,
            file_path: row.get(1)?,
            edge_line: row.get(2)?,
        })
    });
    mapped.map_or_else(
        |_| Vec::new(),
        |rows| rows.collect::<Result<Vec<_>, _>>().unwrap_or_default(),
    )
}

fn router_callees(conn: &Connection, name: &str, limit: i64) -> Vec<EdgeRef> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(t.name, e.target_name) AS callee_name, f.path AS file_path, e.line AS edge_line \
         FROM edges e JOIN symbols s ON e.source_id = s.id \
         JOIN files f ON s.file_id = f.id \
         LEFT JOIN symbols t ON e.target_id = t.id \
         WHERE s.name = ? AND e.target_id IS NOT NULL \
         ORDER BY f.repo_id, f.path, e.line, COALESCE(t.name, e.target_name) LIMIT ?",
    ) else {
        return Vec::new();
    };
    let mapped = stmt.query_map(rusqlite::params![name, limit], |row| {
        Ok(EdgeRef {
            name: row.get(0)?,
            file_path: row.get(1)?,
            edge_line: row.get(2)?,
        })
    });
    mapped.map_or_else(
        |_| Vec::new(),
        |rows| rows.collect::<Result<Vec<_>, _>>().unwrap_or_default(),
    )
}

fn opt_or_none(v: &Option<i64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "None".into(),
    }
}

/// Hybrid graph query: multi-token BM25 + 1-hop graph expansion.
fn query_graph(conn: &Connection, query: &str, token: &str) -> Yaml {
    let tokens = extract_query_tokens(query);
    if !tokens.is_empty() {
        return query_graph_hybrid(conn, &tokens);
    }
    let mut out = Hash::new();
    if !token.is_empty() {
        let defs = find_definition_rows(conn, token, 5).unwrap_or_default();
        let callers = router_callers(conn, token, 200);
        out.insert(
            ys("definition"),
            Yaml::Array(
                defs.iter()
                    .map(|d| {
                        Yaml::Hash({
                            let mut h = Hash::new();
                            h.insert(ys("name"), ys(&d.name));
                            h.insert(
                                ys("file"),
                                ys(format!("{}:{}", d.file_path, opt_or_none(&d.line_start))),
                            );
                            h.insert(ys("kind"), ys(&d.kind));
                            h
                        })
                    })
                    .collect(),
            ),
        );
        out.insert(ys("callers"), Yaml::Integer(callers.len() as i64));
    }
    Yaml::Hash(out)
}

fn find_definition_rows(
    conn: &Connection,
    name: &str,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let sql = "SELECT s.*, f.path AS file_path, f.repo_id AS repo FROM symbols s \
               JOIN files f ON s.file_id = f.id";
    let map = |row: &rusqlite::Row<'_>| {
        Ok(SymbolRow {
            id: row.get("id")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            file_path: row.get("file_path")?,
            line_start: row.get("line_start")?,
            repo: row.get("repo")?,
        })
    };
    let exact = {
        let mut stmt = conn.prepare(&format!("{sql} WHERE s.name = ? ORDER BY s.kind LIMIT ?"))?;
        stmt.query_map(rusqlite::params![name, limit], map)?
            .collect::<Result<Vec<_>, _>>()?
    };
    if !exact.is_empty() {
        return Ok(exact);
    }
    let qual = {
        let mut stmt = conn.prepare(&format!("{sql} WHERE s.qualified_name = ? LIMIT ?"))?;
        stmt.query_map(rusqlite::params![name, limit], map)?
            .collect::<Result<Vec<_>, _>>()?
    };
    if !qual.is_empty() {
        return Ok(qual);
    }
    let mut stmt = conn.prepare(&format!(
        "{sql} WHERE s.name LIKE ? ESCAPE '\\' ORDER BY s.kind LIMIT ?"
    ))?;
    stmt.query_map(
        rusqlite::params![format!("%{}%", escape_like(name)), limit],
        map,
    )?
    .collect()
}

fn query_graph_hybrid(conn: &Connection, tokens: &[String]) -> Yaml {
    let mut search_terms: Vec<String> = Vec::new();
    for tok in tokens {
        search_terms.push(tok.clone());
        let stemmed = stem_token(tok);
        if !stemmed.is_empty() && stemmed != *tok {
            search_terms.push(stemmed);
        }
    }
    let per_token_limit = i64::max(3, 10 / search_terms.len().max(1) as i64);

    // (kind, name, file, repo)
    let mut seeds: Vec<(String, String, String, String)> = Vec::new();
    let mut seen_ids = HashSet::new();
    for term in &search_terms {
        for r in router_search_symbols(conn, term, per_token_limit) {
            if !r.id.is_empty() {
                if seen_ids.contains(&r.id) {
                    continue;
                }
                seen_ids.insert(r.id.clone());
            }
            seeds.push((
                r.kind,
                r.name,
                format!("{}:{}", r.file_path, opt_or_none(&r.line_start)),
                r.repo,
            ));
        }
    }

    let mut callers_out: Vec<String> = Vec::new();
    let mut callees_out: Vec<String> = Vec::new();
    let mut seen_caller_keys: HashSet<(String, String, String, String)> = HashSet::new();
    let mut seen_callee_keys: HashSet<(String, String, String, String)> = HashSet::new();
    for (_kind, name, _file, _repo) in seeds.iter().take(5) {
        if name.is_empty() {
            continue;
        }
        for c in router_callers(conn, name, 5) {
            let key = (
                c.name.clone(),
                name.clone(),
                c.file_path.clone(),
                opt_or_none(&c.edge_line),
            );
            if seen_caller_keys.contains(&key) {
                continue;
            }
            seen_caller_keys.insert(key);
            callers_out.push(format!(
                "{} ({}:{})",
                c.name,
                c.file_path,
                opt_or_none(&c.edge_line)
            ));
        }
        for c in router_callees(conn, name, 5) {
            let key = (
                name.clone(),
                c.name.clone(),
                c.file_path.clone(),
                opt_or_none(&c.edge_line),
            );
            if seen_callee_keys.contains(&key) {
                continue;
            }
            seen_callee_keys.insert(key);
            callees_out.push(format!(
                "{} ({}:{})",
                c.name,
                c.file_path,
                opt_or_none(&c.edge_line)
            ));
        }
    }

    Yaml::Hash({
        let mut h = Hash::new();
        h.insert(
            ys("seeds"),
            Yaml::Array(
                seeds
                    .iter()
                    .map(|(kind, name, file, repo)| ys(format!("{kind} {name}  {file}  [{repo}]")))
                    .collect(),
            ),
        );
        h.insert(ys("seed_count"), Yaml::Integer(seeds.len() as i64));
        h.insert(
            ys("callers"),
            Yaml::Array(callers_out.iter().map(ys).collect()),
        );
        h.insert(
            ys("callees"),
            Yaml::Array(callees_out.iter().map(ys).collect()),
        );
        h.insert(
            ys("neighbor_count"),
            Yaml::Integer((callers_out.len() + callees_out.len()) as i64),
        );
        h
    })
}

fn score_concept_tokens(
    concept: &Concept,
    cid: &str,
    tokens: &[String],
    query_lower: &str,
) -> usize {
    let title = concept.title.as_deref().unwrap_or_default().to_lowercase();
    let desc = concept
        .description
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    let tags = concept.tags.join(" ").to_lowercase();
    let resource = concept
        .resource
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    let cid_lower = cid.to_lowercase();
    let body = concept.body.to_lowercase();
    if tokens.is_empty() {
        if query_lower.is_empty() {
            return 0;
        }
        return count_sub(&title, query_lower)
            + count_sub(&desc, query_lower)
            + count_sub(&tags, query_lower)
            + count_sub(&body, query_lower);
    }
    let mut score = 0;
    for tok in tokens {
        let t = tok.as_str();
        if title.contains(t) {
            score += 3;
        }
        if desc.contains(t) || tags.contains(t) || resource.contains(t) || cid_lower.contains(t) {
            score += 2;
        }
        if body.contains(t) {
            score += 1;
        }
    }
    score
}

fn search_wiki(bundle: &Bundle, query: &str) -> Vec<String> {
    let tokens = simple_tokenize(query, None);
    let query_lower = query.to_lowercase();
    let mut scored: Vec<(usize, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("wiki/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if c.type_ != "Wiki-Article" && c.type_ != "Wiki-Feature" {
            continue;
        }
        let score = score_concept_tokens(&c, &cid, &tokens, &query_lower);
        if score > 0 {
            scored.push((score, c.title.unwrap_or_default()));
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().take(3).map(|(_, title)| title).collect()
}

fn get_compass_titles(token: &str, query: &str, bundle: &Bundle) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    if !token.is_empty() {
        terms.push(token.to_ascii_lowercase());
    }
    for tok in simple_tokenize(query, None) {
        if !terms.contains(&tok) {
            terms.push(tok);
        }
    }
    if terms.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("compass/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        let cid_lower = cid.to_lowercase();
        let res_lower = c.resource.as_deref().unwrap_or_default().to_lowercase();
        let title_lower = c.title.as_deref().unwrap_or_default().to_lowercase();
        let tags_lower = c.tags.join(" ").to_lowercase();
        let score = terms
            .iter()
            .filter(|t| {
                let t = t.as_str();
                res_lower.contains(t)
                    || cid_lower.contains(t)
                    || title_lower.contains(t)
                    || tags_lower.contains(t)
            })
            .count();
        if score > 0 {
            scored.push((score, c.title.unwrap_or_default()));
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(_, title)| title).collect()
}

fn route_memory_titles(conn: &Connection, bundle: &Bundle, query: &str) -> Vec<String> {
    let titles: Vec<String> = search_memory(conn, bundle, query, None, None, false, None)
        .unwrap_or_default()
        .into_iter()
        .take(3)
        .map(|c| c.title.unwrap_or_default())
        .collect();
    titles
}

fn route_knowledge_titles(bundle: &Bundle, query: &str) -> Vec<String> {
    let tokens = simple_tokenize(query, None);
    let query_lower = query.to_lowercase();
    let mut scored: Vec<(usize, String)> = Vec::new();
    for cid in bundle.list_concepts(Some("knowledge/")) {
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if !doc_visible(&c, false) {
            continue;
        }
        let score = score_concept_tokens(&c, &cid, &tokens, &query_lower);
        if score > 0 {
            scored.push((score, c.title.unwrap_or_default()));
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().take(5).map(|(_, title)| title).collect()
}

fn layer_nonempty(v: &Yaml) -> bool {
    match v {
        Yaml::Hash(h) => {
            if let Some(Yaml::Integer(n)) = h.get(&ys("seed_count")) {
                return *n > 0;
            }
            h.values().any(layer_nonempty)
        }
        Yaml::Array(a) => !a.is_empty(),
        Yaml::String(s) => !s.is_empty(),
        Yaml::Integer(n) => *n != 0,
        Yaml::Real(x) => x.parse::<f64>().map(|v| v != 0.0).unwrap_or(true),
        Yaml::Boolean(b) => *b,
        Yaml::Null => false,
        // Alias/BadValue never appear in router-built payloads.
        _ => false,
    }
}

// --- deterministic critic ---------------------------------

/// `^#{1,2}([ \t]+.*)?[ \t\r]*$` — the same-or-higher heading that ends a section.
fn same_or_higher_heading(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix('#')
        .map(|r| r.strip_prefix('#').unwrap_or(r))
    else {
        return false;
    };
    if rest.trim_end_matches([' ', '\t', '\r']).is_empty() {
        return true;
    }
    rest.starts_with([' ', '\t'])
}

/// Offset of the first same-or-higher heading at/after `start` that sits
/// outside fenced code blocks; `body.len()` when none.
fn section_end(body: &str, start: usize) -> usize {
    let mut fence: Option<char> = None;
    let mut offset = start;
    for line in body[start..].split_inclusive('\n') {
        let stripped = line.trim_start_matches([' ', '\t']);
        let bare = stripped.strip_suffix('\n').unwrap_or(stripped);
        match fence {
            Some(f) if bare.starts_with(&f.to_string().repeat(3)) => fence = None,
            Some(_) => {}
            None if bare.starts_with("```") => fence = Some('`'),
            None if bare.starts_with("~~~") => fence = Some('~'),
            None if same_or_higher_heading(line.strip_suffix('\n').unwrap_or(line)) => {
                return offset;
            }
            None => {}
        }
        offset += line.len();
    }
    body.len()
}

/// `(Notes section, body without Notes)` with bytes intact.
pub fn split_notes(body: &str) -> (String, String) {
    let mut offset = 0usize;
    let mut heading: Option<usize> = None;
    for line in body.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        if bare.trim_end_matches([' ', '\t', '\r']) == "## Notes" {
            heading = Some(offset);
            break;
        }
        offset += line.len();
    }
    let Some(start) = heading else {
        return (String::new(), body.to_string());
    };
    let end = section_end(body, offset + "## Notes".len());
    (
        body[start..end].to_string(),
        format!("{}{}", &body[..start], &body[end..]),
    )
}

/// Body with its `## Notes` section removed (bytes intact elsewhere).
fn without_notes(body: &str) -> String {
    split_notes(body).1
}

/// Splice the existing Notes section verbatim into generated content.
pub fn splice_notes(existing_body: &str, generated_body: &str) -> String {
    let (notes, _) = split_notes(existing_body);
    if notes.is_empty() {
        return generated_body.to_string();
    }
    let mut content = without_notes(generated_body);
    if !content.is_empty() && !content.ends_with(['\n', '\r']) {
        content.push('\n');
    }
    format!("{content}{notes}")
}

/// Read an existing concept and splice its Notes into generated content.
pub fn preserved_concept_notes(bundle: &Bundle, concept_id: &str, generated_body: &str) -> String {
    match bundle.read_concept(concept_id) {
        Ok(existing) => splice_notes(&existing.body, generated_body),
        Err(_) => generated_body.to_string(),
    }
}

pub struct CriticResult {
    pub passed: bool,
    pub quality_score: f64,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn critic_concept(concept: &Concept, conn: &Connection) -> Result<CriticResult, ToolError> {
    critic_concept_opts(concept, conn, None, false)
}

/// Headings the deterministic critic scores for compass and flow concepts.
const COMPASS_SECTION_VOCAB: &[&str] = &[
    "# What Does This Module Do?",
    "# Subsystems",
    "# Common Modification Patterns",
    "# Build-Failure Patterns",
    "# Cross-Module Dependencies",
    "# What Does This Flow Do?",
    "# Call Sequence",
    "# Failure-Prone Steps",
    "# Modules Spanned",
    "# Tribal Knowledge",
];

const WIKI_SECTION_VOCAB: &[&str] = &["## Sources"];

/// `(scored headings, headings for full quality)` for a concept type when no
/// vocabulary is supplied; `None` scores references only.
fn type_section_vocab(concept: &Concept) -> Option<(&'static [&'static str], f64)> {
    if concept.ext("memory_type").is_some() {
        return None;
    }
    let kind = concept.type_.as_str();
    if kind.starts_with("Compass") || kind == "Task-Result" {
        return Some((COMPASS_SECTION_VOCAB, 5.0));
    }
    kind.starts_with("Wiki-")
        .then_some((WIKI_SECTION_VOCAB, 1.0))
}

/// `critic_concept` with the task-queue knobs: `section_vocab` replaces the
/// scored headings; `include_notes` also checks the `## Notes` section (task
/// results are promoted raw, unlike spliced regeneration bodies).
pub fn critic_concept_opts(
    concept: &Concept,
    conn: &Connection,
    section_vocab: Option<&[&str]>,
    include_notes: bool,
) -> Result<CriticResult, ToolError> {
    let body = if include_notes {
        concept.body.clone()
    } else {
        without_notes(&concept.body)
    };
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let file_refs = extract_file_refs(&body);
    for r in &file_refs {
        if !file_exists(conn, r).map_err(|e| ToolError(e.to_string()))? {
            errors.push(format!("Hallucinated/unresolved file path: {r}"));
        }
    }
    let symbol_refs = extract_symbol_refs(&body);
    for s in &symbol_refs {
        if !symbol_exists(conn, s).map_err(|e| ToolError(e.to_string()))? {
            warnings.push(format!("Unknown symbol reference: {s}"));
        }
    }
    if let Some(w) = prose_heavy_warning(&body, file_refs.len() + symbol_refs.len()) {
        warnings.push(w);
    }
    let (vocab, total) = match section_vocab {
        Some(vocab) => (vocab, vocab.len().max(1) as f64),
        None => type_section_vocab(concept).unwrap_or((&[] as &[&str], 1.0)),
    };
    let missing: Vec<&str> = vocab
        .iter()
        .copied()
        .filter(|h| !body.contains(*h))
        .collect();
    // Without required headings the quality term is vacuous: the refs decide.
    let quality = if vocab.is_empty() {
        1.0
    } else {
        ((vocab.len() - missing.len()) as f64 / total).min(1.0)
    };
    let threshold = if warnings.is_empty() { 0.5 } else { 0.7 };
    if quality < threshold {
        errors.push(format!(
            "Missing required section(s): {}",
            missing.join(", ")
        ));
    }
    Ok(CriticResult {
        passed: errors.is_empty() && quality >= threshold,
        quality_score: quality,
        errors,
        warnings,
    })
}

fn prose_heavy_warning(body: &str, verified_ref_count: usize) -> Option<String> {
    let prose_only: String = body
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let prose_chars: usize = prose_only
        .split('`')
        .enumerate()
        .filter(|(i, _)| i % 2 == 0)
        .map(|(_, s)| s.chars().count())
        .sum();
    if prose_chars > 400 && verified_ref_count < 2 {
        return Some(format!(
            "Prose-heavy draft with few verifiable references ({verified_ref_count} backtick ref(s), \
             {prose_chars} chars of prose): deterministic critic cannot verify un-cited claims"
        ));
    }
    None
}

fn critic_verdict_block(result: &CriticResult) -> String {
    let json_str = |items: &[String]| -> String {
        items
            .iter()
            .map(|e| serde_json::to_string(e).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "```cairn-critic\n{{\n  \"passed\": {},\n  \"quality_score\": {},\n  \"errors\": [{}],\n  \"warnings\": [{}]\n}}\n```",
        result.passed,
        fmt_score(result.quality_score),
        json_str(&result.errors),
        json_str(&result.warnings),
    )
}

// --- tool functions (the MCP surface) ------------------------------------------------

fn clamp(value: i64, lo: i64, hi: i64) -> i64 {
    i64::max(lo, i64::min(value, hi))
}

/// `recall_memory`: search past decisions/patterns/mistakes/workarounds with
/// live refs-verified fractions.
#[allow(clippy::too_many_arguments)]
pub fn recall_memory(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    tier: &str,
    include_superseded: bool,
    as_of: Option<&str>,
    agent: Option<&str>,
    session_id: Option<&str>,
) -> Result<String, ToolError> {
    if let Some(agent) = agent {
        validate_agent_id(agent)?;
    }
    let tier = if tier.is_empty() { None } else { Some(tier) };
    let mut results = search_memory(
        conn,
        bundle,
        query,
        tier,
        session_id,
        include_superseded,
        as_of,
    )?;

    let mut shared_by_id: HashMap<String, String> = HashMap::new();
    if let Some(agent) = agent {
        let (extra, attribution) = shared_recall_entries(
            conn,
            bundle,
            agent,
            query,
            tier,
            include_superseded,
            as_of,
            &results.iter().map(|c| c.concept_id.clone()).collect(),
        )?;
        shared_by_id = attribution;
        results.extend(extra);
    }

    if results.is_empty() {
        return Ok(format!(
            "No memories matching '{query}'. Nothing was recorded under those \
             tokens. Try broader/fewer keywords, a symbol name instead of prose, \
             or `cairn memory digest` (via the CLI, no query) to see top tribal \
             memories for orientation. If you expected a memory here, it may not \
             have been captured -- see the Memory Capture Workflow in the skill."
        ));
    }
    let mut out = vec![format!("{} memories matching '{query}':", results.len())];
    for c in &results {
        let score = match c.ext("memory_score") {
            Some(Yaml::Real(s)) => s.clone(),
            Some(Yaml::Integer(i)) => i.to_string(),
            _ => "?".to_string(),
        };
        let t = c.ext_str("memory_tier").unwrap_or("?");
        let prov = c.ext_str("provenance").unwrap_or("");
        let prov_tag = if prov.is_empty() {
            String::new()
        } else {
            format!(", {prov}")
        };
        let superseded = !c.ext_bool("memory_is_latest").unwrap_or(true);
        let n_refs = extract_file_refs(&c.body).len() + extract_symbol_refs(&c.body).len();
        let refs_verified = graph_verification(c, conn)
            .map(fmt_score)
            .unwrap_or_else(|_| "?".to_string());
        let refs_display = if n_refs == 0 {
            "n/a (0 refs)".to_string()
        } else {
            refs_verified.clone()
        };
        let is_stale = n_refs > 0
            && refs_verified
                .parse::<f64>()
                .map(|v| v < 1.0)
                .unwrap_or(false);
        let tag = if superseded { " [SUPERSEDED]" } else { "" };
        let stale_tag = if is_stale { " [STALE]" } else { "" };
        let stance = c.ext_str("memory_stance").unwrap_or("");
        let stance_tag = if stance.is_empty() {
            String::new()
        } else {
            format!(", stance={stance}")
        };
        out.push(format!(
            "  [{t} {score}, refs-verified={refs_display}{prov_tag}{stance_tag}] {}{tag}{stale_tag}",
            c.title.as_deref().unwrap_or("?")
        ));
        if is_stale {
            out.push(
                "    ^ a cited file/symbol no longer exists in the graph -- verify before relying on this memory"
                    .to_string(),
            );
        }
        let peer = c.ext_str("memory_stance_peer").unwrap_or("");
        if stance == "contested" && !peer.is_empty() {
            out.push(format!(
                "    ^ contradicted by {peer} -- verify before relying on this memory"
            ));
        }
        if let Some(desc) = c.description.as_deref().filter(|d| !d.is_empty()) {
            out.push(format!("    {desc}"));
        }
        if let Some(attribution) = shared_by_id.get(&c.concept_id) {
            out.push(format!("    {attribution}"));
        }
    }
    let hint = unembedded_memory_hint(conn, bundle)?;
    if !hint.is_empty() {
        out.push(hint);
    }
    Ok(out.join("\n"))
}

#[allow(clippy::too_many_arguments)]
pub fn shared_recall_entries(
    conn: &Connection,
    bundle: &Bundle,
    agent_id: &str,
    query: &str,
    tier: Option<&str>,
    include_superseded: bool,
    as_of: Option<&str>,
    result_ids: &HashSet<String>,
) -> Result<(Vec<Concept>, HashMap<String, String>), ToolError> {
    let tokens: HashSet<String> = query
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect();
    if tokens.is_empty() {
        return Ok((Vec::new(), HashMap::new()));
    }
    let instant = match as_of {
        Some(a) => parse_instant(a)
            .ok_or_else(|| ToolError(format!("as_of must be an ISO-8601 date, got {a:?}")))?,
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let query_key = instant_key(instant);
    let rows: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, symbol, memory_id FROM agent_symbols \
                 WHERE kind = 'share' AND agent_id <> ? ORDER BY ts",
            )
            .map_err(|e| ToolError(e.to_string()))?;
        stmt.query_map(rusqlite::params![agent_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| ToolError(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ToolError(e.to_string()))?
    };
    let found_ids: HashMap<String, String> = result_ids
        .iter()
        .map(|cid| {
            (
                cid.rsplit('/').next().unwrap_or(cid).to_string(),
                cid.clone(),
            )
        })
        .collect();
    let mut attribution: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut pairs_by_memory: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (row_agent, symbol, memory_id) in rows {
        let Some(memory_id) = memory_id else { continue };
        if !tokens.contains(&symbol.to_lowercase()) {
            continue;
        }
        let key = memory_id
            .rsplit('/')
            .next()
            .unwrap_or(&memory_id)
            .to_string();
        let pair = (row_agent, symbol);
        if let Some(in_results) = found_ids.get(&key) {
            let pairs = attribution.entry(in_results.clone()).or_default();
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
            continue;
        }
        match pairs_by_memory.iter_mut().find(|(k, _)| *k == key) {
            Some((_, pairs)) => {
                if !pairs.contains(&pair) {
                    pairs.push(pair);
                }
            }
            None => pairs_by_memory.push((memory_id.clone(), vec![pair])),
        }
    }
    let mut out = Vec::new();
    for (memory_id, pairs) in &pairs_by_memory {
        let Ok(c) = bundle.read_concept(memory_id) else {
            continue; // orphaned by a since-deleted memory
        };
        if !in_memory_namespace(bundle, &c) {
            continue; // a share row never makes a non-memory concept recallable
        }
        if tier.is_some_and(|t| !c.ext_str("memory_tier").unwrap_or("").starts_with(t)) {
            continue;
        }
        if !include_superseded && !c.ext_bool("memory_is_latest").unwrap_or(true) {
            continue;
        }
        if !valid_at(&c, &query_key) {
            continue;
        }
        attribution.insert(c.concept_id.clone(), pairs.clone());
        out.push(c);
    }
    let mut attribution_fmt: HashMap<String, String> = HashMap::new();
    for (cid, pairs) in attribution {
        let mut by_agent: HashMap<String, Vec<String>> = HashMap::new();
        for (agent, symbol) in pairs {
            by_agent.entry(agent).or_default().push(symbol);
        }
        let parts: Vec<String> = by_agent
            .into_iter()
            .map(|(a, syms)| format!("{a} on '{}'", syms.join(", ")))
            .collect();
        attribution_fmt.insert(cid, format!("shared by {}", parts.join("; ")));
    }
    Ok((out, attribution_fmt))
}

/// `record_memory`: capture a learning (type: decision|pattern|mistake|workaround).
#[allow(clippy::too_many_arguments)]
pub fn record_memory(
    conn: &Connection,
    bundle: &Bundle,
    type_: &str,
    title: &str,
    body: &str,
    resource: &str,
    confidence: f64,
    stance: Option<&str>,
    supersedes: &str,
) -> Result<String, ToolError> {
    let result = capture_memory(
        conn,
        bundle,
        type_,
        title,
        body,
        if resource.is_empty() {
            None
        } else {
            Some(resource)
        },
        confidence,
        None,
        stance,
        if supersedes.is_empty() {
            None
        } else {
            Some(supersedes)
        },
    )?;
    let mut msg = format!(
        "Recorded {type_} '{title}' -> {} (score={}, tier={})",
        result.path,
        fmt_score(result.score),
        result.tier
    );
    if let Some(superseded) = &result.superseded {
        msg.push_str(&format!(" [superseded {superseded}]"));
    }
    if let Some(dup) = &result.possible_duplicate {
        msg.push_str(&format!(
            " [possible_duplicate {dup}: pass supersedes to replace it]"
        ));
    }
    Ok(msg)
}

/// `knowledge_add`: ingest a business document as knowledge.
#[allow(clippy::too_many_arguments)]
pub fn knowledge_add(
    bundle: &Bundle,
    title: &str,
    body: &str,
    doc_type: &str,
    tags: &str,
    affects_modules: &str,
    affects_repos: &str,
    resource: &str,
    epic_link: &str,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: knowledge_add writes the knowledge store; run it on the writable side"
                .to_string(),
        );
    }
    let _ = std::fs::create_dir_all(&bundle.root);
    let replaced = get_document(
        bundle,
        &resolve_doc_concept_id(bundle, &strip_private_data(title), doc_type, None)?,
    )?
    .is_some();
    let cid = add_document(
        bundle,
        title,
        body,
        doc_type,
        split_csv(tags),
        split_csv(affects_modules),
        split_csv(affects_repos),
        if resource.is_empty() {
            None
        } else {
            Some(resource)
        },
        None,
        if epic_link.is_empty() {
            None
        } else {
            Some(epic_link)
        },
        None,
        None,
        "manual",
    )?;
    let note = if replaced {
        " (replaced an existing document with the same title and doc_type)"
    } else {
        ""
    };
    Ok(format!("Stored knowledge document: {cid}{note}"))
}

/// Split a comma-separated CLI value into stripped non-empty entries.
pub fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// `knowledge_search`: search business knowledge docs by meaning.
pub fn knowledge_search(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    limit: i64,
) -> Result<String, ToolError> {
    let limit = clamp(limit, 1, 1000) as usize;
    let results = search_knowledge_docs(conn, bundle, query, limit)?;
    if results.is_empty() {
        return Ok(format!(
            "No knowledge documents matching '{query}'. The PO ingestion path \
             (knowledge_add) may not have indexed docs for this topic, or the \
             corpus isn't embedded yet (run `cairn knowledge embed`). Try broader \
             terms, or search_knowledge(query, ...) for the knowledge layer vs \
             this business-docs layer."
        ));
    }
    let mut out = vec![format!(
        "=== knowledge_search: \"{query}\" ({} doc(s)) ===",
        results.len()
    )];
    for r in &results {
        let score = if r.score < 1.0 {
            format!(" {:.2}", r.score)
        } else {
            String::new()
        };
        out.push(format!(
            "  [{}{}] {}  ({})",
            r.provenance, score, r.title, r.doc_type
        ));
        if !r.affects_repos.is_empty() {
            out.push(format!("    affects_repos: {}", r.affects_repos.join(", ")));
        }
        for (repo, deps) in &r.graph_deps {
            let Some(Yaml::Array(dependencies)) = (match deps {
                Yaml::Hash(h) => h.get(&ys("dependencies")),
                _ => None,
            }) else {
                continue;
            };
            let dep_repos: Vec<String> = dependencies
                .iter()
                .filter_map(|d| match d {
                    Yaml::Hash(dh) => str_of(dh.get(&ys("repo"))).filter(|s| !s.is_empty()),
                    _ => None,
                })
                .collect();
            if !dep_repos.is_empty() {
                out.push(format!("    {repo} → depends on: {}", dep_repos.join(", ")));
            }
        }
    }
    Ok(out.join("\n"))
}

/// `knowledge_delete`: delete a knowledge document and its embedding rows.
pub fn knowledge_delete(
    conn: &Connection,
    bundle: &Bundle,
    doc_id: &str,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: knowledge_delete writes the knowledge store; run it on the writable side"
                .to_string(),
        );
    }
    let concept = get_document(bundle, doc_id)?;
    if let Err(e) = refuse_out_of_namespace(bundle, doc_id, concept.as_ref()) {
        return Ok(e.0);
    }
    let ok = delete_document(bundle, doc_id, Some(conn), false)?;
    if !ok {
        return Ok(format!("Knowledge document not found: '{doc_id}'."));
    }
    if !delete_document(bundle, doc_id, None, true)? {
        // Embedding rows committed but the file was already gone.
    }
    Ok(format!("Deleted knowledge document: '{doc_id}'."))
}

/// `knowledge_status`: update doc_status (active → superseded → archived).
pub fn knowledge_status(
    bundle: &Bundle,
    doc_id: &str,
    new_status: &str,
    read_only: bool,
) -> Result<String, ToolError> {
    if read_only {
        return Ok(
            "read-only server: knowledge_status writes the knowledge store; run it on the writable side"
                .to_string(),
        );
    }
    let concept = get_document(bundle, doc_id)?;
    if let Err(e) = refuse_out_of_namespace(bundle, doc_id, concept.as_ref()) {
        return Ok(e.0);
    }
    let ok = update_status(bundle, doc_id, new_status)?;
    if !ok {
        return Ok(format!(
            "Not found, unknown status, or backward transition rejected: '{doc_id}' -> '{new_status}'."
        ));
    }
    Ok(format!("Updated '{doc_id}' status -> {new_status}."))
}

/// `trace_workflow`: trace a workflow's ordered steps by title/slug/concept_id.
pub fn trace_workflow_tool(bundle: &Bundle, ref_: &str) -> Result<String, ToolError> {
    let Some(trace) = trace_workflow(bundle, ref_)? else {
        return Ok(format!(
            "No workflow found matching '{ref_}'. Try knowledge_search('{ref_}') \
             or list workflows via `cairn knowledge list --type workflow`."
        ));
    };
    let status_note = if trace.doc_status != "active" {
        format!(" [{}]", trace.doc_status)
    } else {
        String::new()
    };
    let mut out = vec![format!(
        "{}{status_note} ({})",
        trace.title, trace.concept_id
    )];
    for (i, step) in trace.steps.iter().enumerate() {
        let n = i + 1;
        let name = step.name.clone().unwrap_or_else(|| format!("Step {n}"));
        out.push(format!("  {n}. {name}"));
        if let Some(desc) = &step.description {
            out.push(format!("     {desc}"));
        }
        if let Some(sym) = &step.symbol {
            out.push(format!("     symbol: {sym}"));
        }
        if let Some(file) = &step.file {
            out.push(format!("     file: {file}"));
        }
    }
    Ok(out.join("\n"))
}

/// `get_compass`: get the compass navigation guide for a module.
pub fn get_compass(bundle: &Bundle, module: &str) -> Result<String, ToolError> {
    match find_compass_concept(bundle, module)? {
        Some(concept) => Ok(format!(
            "# {}\n\n{}",
            concept.title.as_deref().unwrap_or(""),
            concept.body
        )),
        None => Ok(format!(
            "No compass file found for '{module}'. Generate with: cairn compass generate {module}"
        )),
    }
}

/// `search_knowledge`: search the knowledge base (wiki, compass, patterns, memory).
pub fn search_knowledge(
    bundle: &Bundle,
    query: &str,
    type_filter: &str,
    limit: i64,
    full_body: bool,
) -> Result<String, ToolError> {
    let limit = if limit < 0 { 0 } else { limit as usize };
    let results = search_knowledge_data(bundle, query, type_filter, limit)?;
    if results.is_empty() {
        let label = if type_filter.is_empty() {
            String::new()
        } else {
            format!(" {type_filter}")
        };
        return Ok(format!("No{label} results matching '{query}'."));
    }
    if full_body {
        let blocks: Vec<String> = results
            .iter()
            .map(|c| format!("# {}\n{}", c.title.as_deref().unwrap_or(""), c.body))
            .collect();
        return Ok(blocks.join("\n\n---\n\n"));
    }
    let mut out = vec![format!("{} results matching '{query}':", results.len())];
    for c in &results {
        out.push(format!(
            "  {} ({})",
            c.title.as_deref().unwrap_or(""),
            c.concept_id
        ));
        if let Some(desc) = c.description.as_deref().filter(|d| !d.is_empty()) {
            out.push(format!("    {desc}"));
        }
    }
    Ok(out.join("\n"))
}

/// One routed query across the layers.
pub struct RouteOutcome {
    pub intent: &'static str,
    pub layer: &'static str,
    pub layers_queried: Vec<String>,
    pub results: Vec<(String, Yaml)>,
    pub degraded: bool,
    pub empty: bool,
}

/// Classify a natural-language query and run the targeted layers, degrading
/// across the derived and asserted tiers when the target produced nothing.
pub fn route_query(conn: &Connection, bundle: &Bundle, query: &str) -> RouteOutcome {
    let (intent, layer) = classify_intent(query);
    let token = extract_symbol_token(query);
    let mut results: Vec<(String, Yaml)> = Vec::new();
    if layer == "L1" || layer == "ALL" {
        results.push(("graph".into(), query_graph(conn, query, &token)));
    }
    if layer == "L2" || layer == "ALL" {
        results.push((
            "wiki".into(),
            Yaml::Array(search_wiki(bundle, query).into_iter().map(ys).collect()),
        ));
    }
    if layer == "L3" || layer == "ALL" {
        results.push((
            "compass".into(),
            Yaml::Array(
                get_compass_titles(&token, query, bundle)
                    .into_iter()
                    .map(ys)
                    .collect(),
            ),
        ));
    }
    if layer == "L4" || layer == "ALL" {
        results.push((
            "memory".into(),
            Yaml::Array(
                route_memory_titles(conn, bundle, query)
                    .into_iter()
                    .map(ys)
                    .collect(),
            ),
        ));
    }
    if layer == "L5" || layer == "ALL" {
        results.push((
            "knowledge".into(),
            Yaml::Array(
                route_knowledge_titles(bundle, query)
                    .into_iter()
                    .map(ys)
                    .collect(),
            ),
        ));
    }

    let mut layers_queried: Vec<String> = results.iter().map(|(k, _)| k.clone()).collect();
    let mut degraded = false;
    if !results.iter().any(|(_, v)| layer_nonempty(v)) {
        let mut fb: Vec<(String, Yaml)> = Vec::new();
        let graph = query_graph(conn, query, &token);
        if layer_nonempty(&graph) {
            fb.push(("graph".into(), graph));
        }
        let memory = Yaml::Array(
            route_memory_titles(conn, bundle, query)
                .into_iter()
                .map(ys)
                .collect(),
        );
        if layer_nonempty(&memory) {
            fb.push(("memory".into(), memory));
        }
        let knowledge = Yaml::Array(
            route_knowledge_titles(bundle, query)
                .into_iter()
                .map(ys)
                .collect(),
        );
        if layer_nonempty(&knowledge) {
            fb.push(("knowledge".into(), knowledge));
        }
        layers_queried = fb.iter().map(|(k, _)| k.clone()).collect();
        results = fb;
        degraded = true;
    }
    let empty = !results.iter().any(|(_, v)| layer_nonempty(v));
    RouteOutcome {
        intent,
        layer,
        layers_queried,
        results,
        degraded,
        empty,
    }
}

/// `ask_compass`: route a natural-language query across graph/wiki/compass/memory.
pub fn ask_compass(
    conn: &Connection,
    bundle: &Bundle,
    query: &str,
    file_path: &str,
) -> Result<String, ToolError> {
    if !file_path.is_empty() && query.is_empty() {
        return ask_compass_file_context(conn, bundle, file_path);
    }
    let outcome = route_query(conn, bundle, query);
    let queried = if outcome.layers_queried.is_empty() {
        String::new()
    } else {
        format!("; queried: {}", outcome.layers_queried.join(", "))
    };
    let mut out = vec![format!(
        "Intent: {} (routed to {}{})",
        outcome.intent, outcome.layer, queried
    )];
    if outcome.degraded {
        out.push("(Showing fallback results — targeted layer had no coverage.)".to_string());
    }
    if outcome.empty {
        out.push(
            "(No results from any layer — coverage for this query is thin. Don't conclude 'no info \
             exists'; drill down with the specific layer tool: explore() for structure, \
             search_knowledge() for docs, or recall_memory() for past decisions.)"
                .to_string(),
        );
    }
    for (layer_name, data) in &outcome.results {
        out.push(String::new());
        out.push(format!("[{layer_name}]"));
        match data {
            Yaml::Hash(h) => {
                for (k, v) in h {
                    // Hash values render as str(value): string-list
                    // members come out single-quoted (the router contract).
                    out.push(format!("  {}: {}", scalar_repr(k), router_repr(v)));
                }
            }
            Yaml::Array(items) => {
                for item in items {
                    out.push(format!("  {}", scalar_repr(item)));
                }
            }
            other => out.push(format!("  {}", scalar_repr(other))),
        }
    }
    if !file_path.is_empty() {
        out.push(String::new());
        out.push(ask_compass_file_context(conn, bundle, file_path)?);
    }
    Ok(out.join("\n"))
}

/// Router payload repr: strings quoted (`"` when they hold only a single quote), nothing escaped.
fn router_repr(v: &Yaml) -> String {
    match v {
        Yaml::Array(items) => {
            let inner: Vec<String> = items.iter().map(router_repr).collect();
            format!("[{}]", inner.join(", "))
        }
        Yaml::Hash(h) => {
            let inner: Vec<String> = h
                .iter()
                .map(|(k, v)| format!("{}: {}", router_repr(k), router_repr(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        Yaml::String(s) => {
            if s.contains('\'') && !s.contains('"') {
                format!("\"{s}\"")
            } else {
                format!("'{s}'")
            }
        }
        other => scalar_repr(other),
    }
}

/// Router payload text: strings bare, other values via `router_repr`.
pub fn router_display(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => s.clone(),
        other => router_repr(other),
    }
}

fn ask_compass_file_context(
    conn: &Connection,
    bundle: &Bundle,
    file_path: &str,
) -> Result<String, ToolError> {
    let parts: Vec<&str> = file_path.split('/').filter(|p| !p.is_empty()).collect();
    let module_guess = if parts.len() >= 4 {
        parts[..4].join("/")
    } else {
        file_path.to_string()
    };
    let mut out = vec![
        format!("Context for {file_path}:"),
        format!("  inferred module: {module_guess}"),
    ];
    let mut loaded = None;
    for cid in bundle.list_concepts(Some("compass/")) {
        if is_promoted_memory(&cid) {
            continue;
        }
        let Ok(c) = bundle.read_concept(&cid) else {
            continue;
        };
        if c.resource
            .as_deref()
            .is_some_and(|r| file_path.contains(r) || r.contains(file_path))
        {
            out.push(String::new());
            out.push(format!("# Compass: {}", c.title.as_deref().unwrap_or("")));
            out.push(c.body.clone());
            loaded = Some(c);
            break;
        }
    }
    if let Some(verdict) = loaded.as_ref().and_then(|c| critic_concept(c, conn).ok()) {
        out.push(critic_verdict_block(&verdict));
    }
    let seg = parts
        .last()
        .map(|p| p.replace(".kt", "").replace(".java", ""))
        .unwrap_or_default();
    if !seg.is_empty() {
        for c in bundle.search(&seg, Some(3))? {
            if !is_promoted_memory(&c.concept_id)
                && (c.type_ == "Wiki-Article" || c.type_ == "Wiki-Feature")
            {
                out.push(String::new());
                out.push(format!("# Wiki: {}", c.title.as_deref().unwrap_or("")));
                out.push(format!(
                    "{}...",
                    c.body.chars().take(500).collect::<String>()
                ));
                break;
            }
        }
        for c in bundle.search(&seg, Some(3))? {
            if bundle.relativize_id(&c.concept_id).starts_with("memory/") {
                out.push(String::new());
                out.push(format!("# Memory: {}", c.title.as_deref().unwrap_or("")));
                if let Some(desc) = c.description.as_deref().filter(|d| !d.is_empty()) {
                    out.push(format!("  {desc}"));
                }
                break;
            }
        }
    }
    Ok(out.join("\n"))
}

// --- knowledge index ----------------------

/// One normalized relationship neighbor (`related_docs` row).
pub struct RelatedDoc {
    pub doc_id: String,
    pub title: Option<String>,
    pub relation: String,
    pub kind: String,
    pub provenance: Option<String>,
    pub created_at: Option<f64>,
    pub direction: &'static str,
}

/// Raw knowledge_edges row: doc, related, relation, kind, provenance, created_at.
type EdgeRow = (String, String, String, String, Option<String>, Option<f64>);

/// Deterministic normalized neighbors from both knowledge_edges directions.
pub fn related_docs(
    conn: &Connection,
    bundle: &Bundle,
    doc_id: &str,
) -> Result<Vec<RelatedDoc>, ToolError> {
    let normalized = normalize_doc_id(bundle, doc_id);
    let mut neighbors: Vec<RelatedDoc> = Vec::new();
    let mut seen: HashSet<(String, String, String, String)> = HashSet::new();
    for (direction, column, order) in [
        ("outgoing", "doc_id", "related_id"),
        ("incoming", "related_id", "doc_id"),
    ] {
        let sql = format!(
            "SELECT doc_id, related_id, relation, kind, provenance, created_at \
             FROM knowledge_edges WHERE {column} = ? ORDER BY {order}"
        );
        let rows: Vec<EdgeRow> = conn
            .prepare(&sql)
            .and_then(|mut stmt| {
                stmt.query_map(rusqlite::params![normalized], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<f64>>(5)?,
                    ))
                })?
                .collect()
            })
            .map_err(|e| ToolError(e.to_string()))?;
        for (doc_id, related_id, relation, kind, provenance, created_at) in rows {
            let row_key = (
                doc_id.clone(),
                related_id.clone(),
                relation.clone(),
                kind.clone(),
            );
            if !seen.insert(row_key) {
                continue;
            }
            let neighbor = if column == "doc_id" {
                related_id
            } else {
                doc_id
            };
            let Ok(concept) = bundle.read_concept(&neighbor) else {
                continue; // deleted between rebuilds: never a phantom neighbor
            };
            neighbors.push(RelatedDoc {
                doc_id: neighbor,
                title: concept.title,
                relation,
                kind,
                provenance,
                created_at,
                direction,
            });
        }
    }
    Ok(neighbors)
}

/// One member of a supersede chain.
pub struct ChainMember {
    pub concept_id: String,
    pub title: Option<String>,
    pub doc_status: String,
    pub relation: Option<&'static str>,
}

/// Resolve a knowledge doc or reject missing and foreign ids.
pub fn resolve_knowledge_doc(bundle: &Bundle, doc_id: &str) -> Result<Option<Concept>, ToolError> {
    let Some(concept) = get_document(bundle, doc_id)? else {
        return Ok(None);
    };
    refuse_out_of_namespace(bundle, doc_id, Some(&concept))?;
    Ok(Some(concept))
}

/// The oldest-to-newest supersede chain containing `doc_id`.
pub fn supersede_chain(
    conn: &Connection,
    bundle: &Bundle,
    doc_id: &str,
) -> Result<Option<Vec<ChainMember>>, ToolError> {
    let Some(concept) = resolve_knowledge_doc(bundle, doc_id)? else {
        return Ok(None);
    };
    let start = normalize_doc_id(bundle, &concept.concept_id);
    let rows: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT doc_id, related_id, relation FROM knowledge_edges \
             WHERE relation IN ('supersedes', 'superseded-by')",
        )
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect()
        })
        .map_err(|e| ToolError(e.to_string()))?;

    let mut newer_of: HashMap<String, HashSet<String>> = HashMap::new();
    let mut older_of: HashMap<String, HashSet<String>> = HashMap::new();
    let mut concepts: HashMap<String, Option<Concept>> = HashMap::new();
    let concept_for =
        |concepts: &mut HashMap<String, Option<Concept>>, cid: &str| -> Option<Concept> {
            if !concepts.contains_key(cid) {
                concepts.insert(cid.to_string(), bundle.read_concept(cid).ok());
            }
            concepts.get(cid).cloned().flatten()
        };
    for (doc_id, related_id, relation) in rows {
        let (newer, older) = if relation == "supersedes" {
            (doc_id, related_id)
        } else {
            (related_id, doc_id)
        };
        if concept_for(&mut concepts, &newer).is_none()
            || concept_for(&mut concepts, &older).is_none()
        {
            continue;
        }
        newer_of
            .entry(older.clone())
            .or_default()
            .insert(newer.clone());
        older_of.entry(newer).or_default().insert(older);
    }
    concepts
        .entry(start.clone())
        .or_insert_with(|| Some(concept.clone()));

    let mut back: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([start.clone()]);
    let mut current = start.clone();
    loop {
        let mut older: Vec<String> = older_of
            .get(&current)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        older.sort();
        let Some(next) = older.into_iter().find(|c| !seen.contains(c)) else {
            break;
        };
        back.push(next.clone());
        seen.insert(next.clone());
        current = next;
    }
    let mut forward: Vec<String> = Vec::new();
    let mut current = start.clone();
    loop {
        let mut newer: Vec<String> = newer_of
            .get(&current)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        newer.sort();
        let Some(next) = newer.into_iter().find(|c| !seen.contains(c)) else {
            break;
        };
        forward.push(next.clone());
        seen.insert(next.clone());
        current = next;
    }

    back.reverse();
    let mut chain_ids = back;
    chain_ids.push(start);
    chain_ids.extend(forward);

    let mut members = Vec::new();
    for (pos, cid) in chain_ids.iter().enumerate() {
        let member = concepts
            .get(cid)
            .cloned()
            .flatten()
            .or_else(|| bundle.read_concept(cid).ok());
        let (title, doc_status) = match &member {
            Some(c) => (
                c.title.clone(),
                c.ext_str("doc_status").unwrap_or("active").to_string(),
            ),
            None => (None, "active".to_string()),
        };
        members.push(ChainMember {
            concept_id: cid.clone(),
            title,
            doc_status,
            relation: if pos + 1 < chain_ids.len() {
                Some("superseded-by")
            } else {
                None
            },
        });
    }
    Ok(Some(members))
}

/// Bare concept ids of every parsable knowledge doc, sorted.
pub(crate) fn knowledge_doc_ids(bundle: &Bundle) -> Vec<String> {
    bundle
        .list_concepts(Some("knowledge/"))
        .into_iter()
        .filter(|cid| bundle.read_concept(cid).is_ok())
        .collect()
}

/// Sorted two-doc units pairing consecutive disconnected components by their first doc id; empty when every doc is connected.
pub fn doc_islands(conn: &Connection, bundle: &Bundle) -> Vec<Vec<String>> {
    let ids = knowledge_doc_ids(bundle);
    let node: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut adjacency: HashMap<&str, HashSet<&str>> =
        ids.iter().map(|id| (id.as_str(), HashSet::new())).collect();
    if let Ok(mut stmt) = conn.prepare("SELECT doc_id, related_id FROM knowledge_edges")
        && let Ok(mapped) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    {
        for (doc_id, related_id) in mapped.flatten() {
            if let (Some(a), Some(b)) = (node.get(doc_id.as_str()), node.get(related_id.as_str())) {
                adjacency.get_mut(*a).expect("node").insert(*b);
                adjacency.get_mut(*b).expect("node").insert(*a);
            }
        }
    }

    let mut components: Vec<Vec<String>> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for id in &ids {
        if seen.contains(id.as_str()) {
            continue;
        }
        let mut stack = vec![id.as_str()];
        let mut component: HashSet<&str> = HashSet::new();
        while let Some(current) = stack.pop() {
            if !component.insert(current) {
                continue;
            }
            stack.extend(adjacency[current].difference(&component).copied());
        }
        let mut sorted: Vec<String> = component.iter().map(|c| (*c).to_string()).collect();
        sorted.sort();
        seen.extend(component);
        components.push(sorted);
    }

    if components.len() <= 1 {
        return Vec::new();
    }

    let mut reps: Vec<&str> = components.iter().map(|c| c[0].as_str()).collect();
    reps.sort_unstable();
    let mut units: Vec<Vec<String>> = reps
        .chunks(2)
        .filter(|chunk| chunk.len() == 2)
        .map(|chunk| chunk.iter().map(|rep| rep.to_string()).collect())
        .collect();
    if reps.len() % 2 == 1 {
        let last = reps[reps.len() - 1];
        units.push(vec![reps[0].to_string(), last.to_string()]);
    }
    units
}

/// (task id, status, fact members) for doc-link tasks carrying members.
pub fn doc_link_tasks(bundle: &Bundle) -> Vec<(String, String, Vec<String>)> {
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some("_tasks/")) {
        if cid.ends_with(".result") {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_ != "Task" {
            continue;
        }
        if !concept
            .ext_str("task_kind")
            .unwrap_or("")
            .starts_with("doc-link")
        {
            continue;
        }
        let Some(Yaml::Hash(facts)) = concept.ext("facts") else {
            continue;
        };
        let Some(Yaml::Array(items)) = facts.get(&ys("members")) else {
            continue;
        };
        let members: Vec<String> = items
            .iter()
            .map(|i| str_of(Some(i)).unwrap_or_default())
            .filter(|s| !s.is_empty())
            .collect();
        if members.is_empty() {
            continue;
        }
        let status = concept
            .status
            .clone()
            .unwrap_or_else(|| concept.ext_str("status").unwrap_or("pending").to_string());
        let id = cid.rsplit('/').next().unwrap_or(&cid).to_string();
        out.push((id, status, members));
    }
    out
}

// --- OKF conformance + stale-path validation ---

/// Check every .md file under the bundle root for OKF conformance.
pub fn check_bundle(root: &Path) -> Vec<String> {
    if !root.is_dir() {
        return vec![format!("Bundle root does not exist: {}", root.display())];
    }
    let bundle = Bundle::new(root);
    let mut errors = Vec::new();
    for cid in bundle.list_concepts(None) {
        let path = root.join(format!("{cid}.md"));
        let rel = format!("{cid}.md");
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                errors.push(format!("{rel}: File not found: {}", path.display()));
            }
            Err(e) => errors.push(format!("{rel}: Parse error in {}: {e}", path.display())),
            Ok(text) => {
                // A scalar tags value raises inside from_file,
                // so the whole concept reports as a parse error.
                let scalar_tags_error = split_frontmatter(&text).and_then(|(fm, _)| {
                    let tags = fm.iter().find(|(k, _)| k == "tags").map(|(_, v)| v)?;
                    // Falsy scalars count as no tags.
                    match tags {
                        Yaml::Integer(0) | Yaml::Boolean(false) => None,
                        Yaml::Integer(_) => Some("'int' object is not iterable"),
                        Yaml::Real(text) => {
                            let truthy = text.parse::<f64>().is_ok_and(|v| v != 0.0);
                            truthy.then_some("'float' object is not iterable")
                        }
                        Yaml::Boolean(true) => Some("'bool' object is not iterable"),
                        _ => None,
                    }
                });
                if let Some(err) = scalar_tags_error {
                    errors.push(format!("{rel}: Parse error in {}: {err}", path.display()));
                } else {
                    let concept = Concept::from_text(&text, cid.clone());
                    if concept.type_.is_empty() {
                        errors.push(format!("{rel}: Missing required field: type"));
                    }
                }
            }
        }
    }
    errors
}

/// One stale concept report entry.
#[derive(Debug, Clone)]
pub struct StaleConcept {
    pub concept_id: String,
    pub verified: f64,
}

/// Stale-entry report for backtick file/symbol refs: a concept is stale only
/// when it cites at least one ref and some ref is unresolved.
pub fn validate_paths_stale(conn: &Connection, bundle: &Bundle) -> Vec<StaleConcept> {
    let mut stale = Vec::new();
    let mut file_memo: HashMap<String, bool> = HashMap::new();
    let mut sym_memo: HashMap<String, bool> = HashMap::new();
    for cid in bundle.list_concepts(None) {
        if cid.starts_with("_tasks/") {
            continue;
        }
        let concept = match bundle.read_concept(&cid) {
            Ok(concept) => concept,
            // Unreadable concepts cannot be verified: report, never drop.
            Err(_) => {
                stale.push(StaleConcept {
                    concept_id: cid,
                    verified: 0.0,
                });
                continue;
            }
        };
        let file_refs = extract_file_refs(&concept.body);
        let symbol_refs = extract_symbol_refs(&concept.body);
        let total = file_refs.len() + symbol_refs.len();
        if total == 0 {
            continue;
        }
        let mut verified = 0usize;
        let mut failed = false;
        for r in &file_refs {
            let ok = match file_memo.get(r) {
                Some(&v) => v,
                None => match file_exists(conn, r) {
                    Ok(v) => {
                        file_memo.insert(r.clone(), v);
                        v
                    }
                    Err(_) => {
                        failed = true;
                        break;
                    }
                },
            };
            if ok {
                verified += 1;
            }
        }
        if !failed {
            for r in &symbol_refs {
                let ok = match sym_memo.get(r) {
                    Some(&v) => v,
                    None => match symbol_exists(conn, r) {
                        Ok(v) => {
                            sym_memo.insert(r.clone(), v);
                            v
                        }
                        Err(_) => {
                            failed = true;
                            break;
                        }
                    },
                };
                if ok {
                    verified += 1;
                }
            }
        }
        let score = if failed {
            0.0
        } else {
            verified as f64 / total as f64
        };
        if score < 1.0 {
            stale.push(StaleConcept {
                concept_id: cid,
                verified: score,
            });
        }
    }
    stale
}

/// Live symbols sharing a dead symbol ref's identity anchors.
fn successor_candidates(conn: &Connection, ref_: &str, file_scope_refs: &[String]) -> Vec<String> {
    let bare = ref_.strip_suffix("()").unwrap_or(ref_);
    let prefix = bare.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    if !prefix.is_empty() {
        let esc = escape_like(prefix);
        clauses.push(
            "(s.qualified_name LIKE ?1 ESCAPE '\\' OR s.qualified_name LIKE ?2 ESCAPE '\\')".into(),
        );
        params.push(format!("{esc}.%"));
        params.push(format!("%.{esc}.%"));
    }
    let mut scope_clauses: Vec<String> = Vec::new();
    for file_ref in file_scope_refs {
        if !file_exists(conn, file_ref).unwrap_or(false) {
            continue;
        }
        let (p0, p1, p2, p3) = path_match_params(file_ref);
        let base = params.len();
        scope_clauses.push(format!(
            "(f.path = ?{a} OR f.path LIKE ?{b} ESCAPE '\\' \
             OR f.path LIKE ?{c} ESCAPE '\\' OR f.path LIKE ?{d} ESCAPE '\\')",
            a = base + 1,
            b = base + 2,
            c = base + 3,
            d = base + 4
        ));
        params.extend([p0, p1, p2, p3]);
        // Repo-qualified ref (`repo/src/x.py`): validate the remainder within
        // that repo, matching file_exists' bridge arm.
        if let Some((rid, rest)) = file_ref.split_once('/') {
            let (p0, p1, p2, p3) = path_match_params(rest);
            let base = params.len();
            scope_clauses.push(format!(
                "(f.repo_id = ?{a} AND (f.path = ?{b} OR f.path LIKE ?{c} ESCAPE '\\' \
                 OR f.path LIKE ?{d} ESCAPE '\\' OR f.path LIKE ?{e} ESCAPE '\\'))",
                a = base + 1,
                b = base + 2,
                c = base + 3,
                d = base + 4,
                e = base + 5
            ));
            params.push(rid.to_string());
            params.extend([p0, p1, p2, p3]);
        }
    }
    if !scope_clauses.is_empty() {
        clauses.push(format!("({})", scope_clauses.join(" OR ")));
    }
    if clauses.is_empty() {
        return Vec::new();
    }
    let sql = format!(
        "SELECT s.id, s.name, s.qualified_name FROM symbols s \
         JOIN files f ON f.id = s.file_id WHERE {}",
        clauses.join(" AND ")
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    let refs = sql_values(&params);
    let Ok(mapped) = stmt.query_map(refs.as_slice(), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut identities: Vec<String> = Vec::new();
    for row in mapped.flatten() {
        let (id, name, qualified) = row;
        if seen_ids.insert(id) {
            identities.push(qualified.unwrap_or(name));
        }
    }
    identities
}

/// Successor symbol for a memory body's dead symbol refs, or None.
pub fn resolve_successor(conn: &Connection, body: &str) -> Option<String> {
    let dead: Vec<String> = extract_symbol_refs(body)
        .into_iter()
        .filter(|r| !symbol_exists(conn, r).unwrap_or(false))
        .collect();
    if dead.is_empty() {
        return None;
    }
    let file_refs = extract_file_refs(body);
    let mut links: Vec<String> = Vec::new();
    for ref_ in &dead {
        let candidates = successor_candidates(conn, ref_, &file_refs);
        if candidates.len() == 1 {
            links.push(candidates[0].clone());
        }
    }
    let mut distinct: Vec<String> = Vec::new();
    for l in links {
        if !distinct.contains(&l) {
            distinct.push(l);
        }
    }
    if distinct.len() == 1 {
        distinct.into_iter().next()
    } else {
        None
    }
}

// --- memory sharing surface ------------

/// Validate that every symbol entry is a non-empty string.
fn validate_symbols(symbols: &[String]) -> Result<(), ToolError> {
    if symbols.iter().any(String::is_empty) {
        return err("symbols must be non-empty strings");
    }
    Ok(())
}

/// Validate a memory id for sharing: a bundle-relative `memory/…` concept id.
fn validate_memory_id(memory_id: &str) -> Result<String, ToolError> {
    let id = memory_id.trim();
    if !in_memory_dir(id) || id.ends_with('/') || id.ends_with(".md") || id.contains("..") {
        return err(format!(
            "memory id must be a bundle-relative memory/ concept id, got {memory_id:?}"
        ));
    }
    Ok(id.to_string())
}

/// Record idempotent share rows; returns the inserted count.
pub fn share_memory(
    bundle: &Bundle,
    agent_id: &str,
    symbols: &[String],
    memory_id: Option<&str>,
    conn: &Connection,
) -> Result<i64, ToolError> {
    validate_agent_id(agent_id)?;
    validate_symbols(symbols)?;
    let memory_id = match memory_id {
        Some(raw) => {
            let id = validate_memory_id(raw)?;
            let concept = get_memory(bundle, &id)?
                .ok_or_else(|| ToolError(format!("memory not found: '{raw}'")))?;
            let rel = rel_cid(bundle, &concept.concept_id);
            Some(validate_memory_id(&rel)?)
        }
        None => None,
    };
    let ts = iso_utc_now();
    let mut inserted = 0i64;
    for symbol in symbols {
        let n = conn
            .execute(
                "INSERT INTO agent_symbols (agent_id, symbol, memory_id, kind, ts) \
                 SELECT ?, ?, ?, 'share', ? \
                 WHERE NOT EXISTS (\
                 SELECT 1 FROM agent_symbols \
                 WHERE agent_id = ? AND symbol = ? AND memory_id IS ? AND kind = 'share')",
                rusqlite::params![agent_id, symbol, memory_id, ts, agent_id, symbol, memory_id],
            )
            .map_err(|e| ToolError(e.to_string()))?;
        inserted += n as i64;
    }
    Ok(inserted)
}

/// One other-agent activity row (`check_overlap` row).
pub struct OverlapRow {
    pub agent_id: String,
    pub symbol: String,
    pub kind: String,
    pub ts: String,
}

/// Other agents' recent activity on the validated symbols.
pub fn check_overlap(
    agent_id: &str,
    symbols: &[String],
    conn: &Connection,
    recency_days: i64,
) -> Result<Vec<OverlapRow>, ToolError> {
    validate_agent_id(agent_id)?;
    validate_symbols(symbols)?;
    if recency_days < 1 {
        return err("recency_days must be at least 1");
    }
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let cutoff = format_iso_utc(now - recency_days * 86_400);
    let placeholders = vec!["?"; symbols.len()].join(",");
    let sql = format!(
        "SELECT agent_id, symbol, kind, ts FROM agent_symbols \
         WHERE agent_id <> ? AND symbol IN ({placeholders}) AND ts >= ? \
         ORDER BY symbol, ts, agent_id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ToolError(e.to_string()))?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(
                std::iter::once(agent_id)
                    .chain(symbols.iter().map(String::as_str))
                    .chain(std::iter::once(cutoff.as_str())),
            ),
            |r| {
                Ok(OverlapRow {
                    agent_id: r.get(0)?,
                    symbol: r.get(1)?,
                    kind: r.get(2)?,
                    ts: r.get(3)?,
                })
            },
        )
        .map_err(|e| ToolError(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ToolError(e.to_string()))?;
    Ok(rows)
}

/// Epoch seconds of a memory's latest move into the archived tier: the last
/// `archived` promotion entry, else the file's modification time.
pub fn archived_secs(concept: &Concept, bundle: &Bundle) -> Option<f64> {
    let archived = match concept.ext("promotion_history") {
        Some(Yaml::Array(items)) => items.iter().rev().find_map(|item| match item {
            Yaml::Hash(h) if h.get(&ys("action")) == Some(&ys("archived")) => {
                str_of(h.get(&ys("date")))
            }
            _ => None,
        }),
        _ => None,
    };
    if let Some(ts) = archived.and_then(|ts| parse_memory_timestamp(&ts)) {
        return Some(ts as f64);
    }
    let modified = std::fs::metadata(bundle.root.join(format!("{}.md", concept.concept_id)))
        .ok()?
        .modified()
        .ok()?;
    Some(
        modified
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0),
    )
}

/// Delete archived memories older than max_days, aged from their archive date;
/// returns the count purged.
pub fn purge_archived(
    bundle: &Bundle,
    max_days: i64,
    conn: Option<&Connection>,
) -> Result<usize, ToolError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let _lock = bundle.lock()?;
    let mut purged = 0;
    for concept in list_memories(bundle, Some("archived"), None) {
        let Some(ts) = archived_secs(&concept, bundle) else {
            continue;
        };
        let age = ((now - ts) / 86_400.0).floor() as i64;
        if age <= max_days {
            continue;
        }
        let file_path = bundle.root.join(format!("{}.md", concept.concept_id));
        if !file_path.exists() {
            continue;
        }
        relink_supersession(bundle, &rel_cid(bundle, &concept.concept_id), None)?;
        std::fs::remove_file(&file_path).map_err(|e| ToolError(e.to_string()))?;
        purged += 1;
        if let Some(conn) = conn {
            delete_memory_rows(bundle, &concept.concept_id, conn)?;
        }
    }
    Ok(purged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_bundle_surfaces_scalar_tags_and_missing_type() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("cairn-conformance-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).expect("root");
        let write = |name: &str, text: &str| {
            std::fs::write(root.join(name), text).expect("write");
        };
        write(
            "int-tags.md",
            "---\ntype: Knowledge-spec\ntitle: t\ntags: 5\n---\nbody\n",
        );
        write(
            "bool-tags.md",
            "---\ntype: Knowledge-spec\ntitle: t\ntags: true\n---\nbody\n",
        );
        write(
            "str-tags.md",
            "---\ntype: Knowledge-spec\ntitle: t\ntags: abc\n---\nbody\n",
        );
        // falsy scalars fall back to [] and report nothing
        write(
            "zero-tags.md",
            "---\ntype: Knowledge-spec\ntitle: t\ntags: 0\n---\nbody\n",
        );
        write(
            "fzero-tags.md",
            "---\ntype: Knowledge-spec\ntitle: t\ntags: 0.0\n---\nbody\n",
        );
        write(
            "false-tags.md",
            "---\ntype: Knowledge-spec\ntitle: t\ntags: false\n---\nbody\n",
        );
        write("no-type.md", "no frontmatter\n");

        let errors = check_bundle(&root);
        let msg = errors.join("\n");
        assert!(
            msg.contains("int-tags.md: Parse error in ")
                && msg.contains("'int' object is not iterable"),
            "scalar int tags must be a parse error: {msg}"
        );
        assert!(
            msg.contains("bool-tags.md: Parse error in ")
                && msg.contains("'bool' object is not iterable"),
            "scalar bool tags must be a parse error: {msg}"
        );
        assert!(
            !msg.contains("str-tags.md"),
            "a string tags value is fine: {msg}"
        );
        for fine in ["zero-tags.md", "fzero-tags.md", "false-tags.md"] {
            assert!(!msg.contains(fine), "falsy scalar tags are silent: {msg}");
        }
        assert!(
            msg.contains("no-type.md: Missing required field: type"),
            "{msg}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn slugify_matches_reference_vectors() {
        assert_eq!(
            slugify("golden mcp capture add probe"),
            "golden-mcp-capture-add-probe"
        );
        assert_eq!(slugify("  --Weird__Title!!--  "), "weird-title");
        assert_eq!(slugify("!!!"), "");
        assert_eq!(slugify("x").len(), 1);
    }

    #[test]
    fn frontmatter_split_and_roundtrip() {
        let text = "---\ntype: Tribal-pattern\ntitle: '2026-01-01 probe'\nmemory_score: 0.578\ntags:\n- pattern\n---\n\nBody line.\n";
        let c = Concept::from_text(text, "memory/tribal/x".into());
        assert_eq!(c.type_, "Tribal-pattern");
        assert_eq!(c.title.as_deref(), Some("2026-01-01 probe"));
        assert_eq!(c.ext_f64("memory_score"), Some(0.578));
        assert_eq!(c.tags, vec!["pattern"]);
        assert_eq!(c.body, "Body line.\n");
        let md = c.to_markdown();
        let reparsed = Concept::from_text(&md, c.concept_id.clone());
        assert_eq!(reparsed.title, c.title);
        assert_eq!(reparsed.ext_f64("memory_score"), Some(0.578));
        assert_eq!(reparsed.tags, c.tags);
    }

    #[test]
    fn iso_ts_roundtrip() {
        assert_eq!(format_iso_utc(0), "1970-01-01T00:00:00Z");
        let secs = parse_iso_ts("2026-09-16T19:53:21Z", false).expect("zulu");
        assert_eq!(format_iso_utc(secs), "2026-09-16T19:53:21Z");
        assert!(parse_iso_ts("2026-09-16T19:53:21", false).is_none());
        assert!(parse_iso_ts("2026-09-16T19:53:21", true).is_some());
        let off = parse_iso_ts("2026-09-16T21:53:21+02:00", false).expect("offset");
        assert_eq!(off, secs);
    }

    #[test]
    fn refs_extraction() {
        let body =
            "see `src/main.py` and `helper()` plus `pkg.Mod.fn` not `./gradlew` or `cairn embed`";
        assert_eq!(extract_file_refs(body), vec!["src/main.py"]);
        assert_eq!(extract_symbol_refs(body), vec!["helper()", "pkg.Mod.fn"]);
    }

    #[test]
    fn delete_memory_removes_the_file_and_its_rows() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .subsec_nanos();
        let root =
            std::env::temp_dir().join(format!("cairn-forget-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(root.join("memory/tribal")).expect("bundle dir");
        std::fs::write(
            root.join("memory/tribal/forget-me.md"),
            "---\ntype: Decision\ntitle: forget me\n---\nbody\n",
        )
        .expect("memory file");
        let bundle = Bundle::new(root.clone());
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT NOT NULL,
                 session_id TEXT NOT NULL, referenced_at TIMESTAMP NOT NULL, context TEXT);
             CREATE TABLE memory_validity (concept_id TEXT PRIMARY KEY, valid_from TEXT NOT NULL,
                 valid_until TEXT, successor_symbol TEXT);
             CREATE TABLE memory_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB, chunk TEXT, embedded_at TEXT);
             INSERT INTO memory_refs VALUES ('r1', 'memory/tribal/forget-me', 's1', 't', NULL);
             INSERT INTO memory_validity VALUES ('memory/tribal/forget-me', 't', NULL, NULL);
             INSERT INTO memory_embeddings VALUES ('memory/tribal/forget-me', 0, 'm', 1, NULL, NULL, NULL);",
        )
        .expect("schema");

        let deleted = delete_memory(&bundle, "memory/tribal/forget-me", Some(&conn))
            .expect("forget must not fail on the store cleanup");

        assert!(deleted);
        assert!(!root.join("memory/tribal/forget-me.md").exists());
        for table in ["memory_refs", "memory_validity", "memory_embeddings"] {
            let left: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .expect("count");
            assert_eq!(left, 0, "{table} still holds rows for the forgotten memory");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn critic_excludes_fence_aware_notes_section() {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             INSERT INTO files VALUES (1, 'r1', 'src/graph/queries.py');",
        )
        .expect("schema");
        let body = "# Title\n\n## Overview\nprose\n\n## Notes\nkept note\n\n\
                    ~~~sh\n# a shell comment, not a heading\n`no/such/file.py`\n~~~\n";
        let concept = Concept {
            type_: "Wiki-Article".into(),
            concept_id: "wiki/pages/r1/p".into(),
            body: body.into(),
            ..Default::default()
        };
        let result =
            critic_concept_opts(&concept, &conn, Some(&["## Sources"]), false).expect("critic");
        assert!(
            result
                .errors
                .iter()
                .all(|e| e.starts_with("Missing required section")),
            "the Notes section (fence included) must be excluded from the critic: {:?}",
            result.errors
        );
        let (notes, rest) = split_notes(body);
        assert_eq!(
            notes,
            "## Notes\nkept note\n\n~~~sh\n# a shell comment, not a heading\n`no/such/file.py`\n~~~\n"
        );
        assert_eq!(rest, "# Title\n\n## Overview\nprose\n\n");
        assert_eq!(
            splice_notes("# Old\n\n## Notes\nold note\n", "# Fresh\n\nbody line"),
            "# Fresh\n\nbody line\n## Notes\nold note\n"
        );
        assert_eq!(
            splice_notes(
                "# Old\n\n## Notes\nold note\n",
                "# Fresh\n\nbody line\n\n## Notes\nnew note\n"
            ),
            "# Fresh\n\nbody line\n\n## Notes\nold note\n"
        );
    }

    #[test]
    fn strip_private_data_redacts_secrets() {
        let out = strip_private_data("<private>hidden</private> api_key=abcdefghijklmnopqrst uvw");
        assert!(out.contains("[REDACTED]"));
        assert!(!out.contains("abcdefghijklmnopqrst"));
    }

    #[test]
    fn search_knowledge_reads_back_embedded_docs() {
        use crate::tools_search::{floats_to_blob, hash_vec};

        let _embed_guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // The hash embedder makes the row stamp and the query stamp identical.
        let saved = std::env::var("CAIRN_EMBED_BACKEND").ok();
        unsafe { std::env::set_var("CAIRN_EMBED_BACKEND", "hash") };

        let bundle = scratch_bundle("kmbed");
        std::fs::create_dir_all(bundle.root.join("knowledge/spec")).expect("spec dir");
        std::fs::write(
            bundle.root.join("knowledge/spec/refund.md"),
            "---\ntype: Knowledge-spec\ntitle: Refund policy\n---\n\
             How does the refund work\n",
        )
        .expect("knowledge doc");
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE knowledge_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TEXT, PRIMARY KEY (doc_id, chunk_index, model));",
        )
        .expect("schema");

        // Every token of the query is a stop word or under the 3-char token
        // floor, so the lexical arm returns nothing and only vectors answer.
        let stop_word_query = "how does it work";
        assert!(
            search_knowledge_docs(&conn, &bundle, stop_word_query, 10)
                .expect("no embeddings yet")
                .is_empty()
        );

        let env = semantic_env(None);
        let chunk = "Refund policy How does the refund work";
        let floats: Vec<f32> = hash_vec(chunk).iter().map(|v| *v as f32).collect();
        conn.execute(
            "INSERT INTO knowledge_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
            rusqlite::params![
                "knowledge/spec/refund",
                env.model,
                floats.len() as i64,
                floats_to_blob(&floats),
                chunk
            ],
        )
        .expect("embedding row");

        let hits =
            search_knowledge_docs(&conn, &bundle, stop_word_query, 10).expect("semantic search");
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].concept_id, "knowledge/spec/refund");
        assert!(hits[0].provenance.starts_with("semantic"), "{hits:?}");
        assert!(hits[0].score > 0.1 && hits[0].score < 1.0, "{hits:?}");

        // A lexical hit wins the slot; the same doc is never listed twice.
        // Multi-token query: stop words ("how does the work") collapse to one
        // token and take the substring fallback, not the ranked path.
        let lexical_query = "refund policy processing";
        let lex = lexical_search(&conn, &bundle, lexical_query, 10, false).expect("lexical arm");
        assert_eq!(lex.len(), 1, "{lex:?}");
        let hits = search_knowledge_docs(&conn, &bundle, lexical_query, 10).expect("merged");
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].concept_id, "knowledge/spec/refund");
        assert_eq!(hits[0].provenance, "lexical_knowledge", "{hits:?}");

        unsafe {
            match saved {
                Some(previous) => std::env::set_var("CAIRN_EMBED_BACKEND", previous),
                None => std::env::remove_var("CAIRN_EMBED_BACKEND"),
            }
        }
    }

    #[test]
    fn failure_signature_matches_the_recurrence_key() {
        // Pinned recurrence keys.
        assert_eq!(
            failure_signature("Bash", "Traceback: /opt/venv/lib/site.py:1 boom pid 4242"),
            "086e3a1aee6ab843"
        );
        assert_eq!(
            failure_signature("Bash", "boom at run 12"),
            "cf4d6e110e671a9a"
        );
        assert_eq!(failure_signature("Bash", ""), "c74a3dc103bd23fe");
        assert_eq!(
            failure_signature("Bash", "ünïcödé Ωmega 42 /tmp/ä"),
            "908410bfb05e8f2b"
        );
        assert_eq!(
            failure_signature("Bash", &"x".repeat(500)),
            "770c9df9cbed9c4f"
        );
    }

    #[test]
    fn failure_signature_normalizes_case_paths_digits_uuid_hex() {
        let base = failure_signature("Bash", "Error: /Users/me/proj/x.js:42 not found");
        assert_eq!(
            base,
            failure_signature("Bash", "error: /var/lib/other/y.py:99 NOT FOUND")
        );
        assert_eq!(
            failure_signature("Bash", "boom attempt 1 of 3"),
            failure_signature("Bash", "boom attempt 27 of 3")
        );
        assert_eq!(
            failure_signature("Bash", "corrupt cache 550e8400-e29b-41d4-a716-446655440000"),
            failure_signature("Bash", "corrupt cache a1b2c3d4-e5f6-4a1b-8c2d-9e0f1a2b3c4d")
        );
        assert_eq!(
            failure_signature("Bash", "checksum deadbeefcafe mismatch"),
            failure_signature("Bash", "checksum 1234567890abcdef mismatch")
        );
        assert_ne!(
            base,
            failure_signature("Read", "/Users/me/proj/x.js:42 not found")
        );
    }

    #[test]
    fn lock_open_failure_does_not_defuse_later_locks() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        // root is a regular file: opening root/.okf.lock always fails
        let root =
            std::env::temp_dir().join(format!("cairn-lockfail-{}-{nanos}", std::process::id()));
        std::fs::write(&root, "not a dir").expect("root file");
        let bundle = Bundle::new(&root);
        assert!(bundle.lock().is_err(), "first acquire must fail");
        // a failed acquire must not read as nested later: the second call has
        // to try the flock again (and fail again), never return a no-op guard
        assert!(bundle.lock().is_err(), "second acquire must also fail");
        std::fs::remove_file(&root).ok();
    }

    fn scratch_bundle(tag: &str) -> Bundle {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("cairn-km-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).expect("root");
        Bundle::new(root)
    }

    fn write_memory(bundle: &Bundle, cid: &str, title: &str, body: &str, exts: &[(&str, Yaml)]) {
        let mut concept = Concept {
            type_: "Tribal-decision".into(),
            title: Some(title.into()),
            description: Some(title.into()),
            tags: vec!["decision".into()],
            concept_id: cid.into(),
            body: body.into(),
            ..Default::default()
        };
        for (k, v) in exts {
            set_ext(&mut concept.extensions, k, v.clone());
        }
        bundle.write_concept(&mut concept).expect("write");
    }

    #[test]
    fn reflect_store_sets_verdicts_and_is_idempotent() {
        let bundle = scratch_bundle("reflect");
        write_memory(
            &bundle,
            "memory/tribal/old",
            "old",
            "Cites `LiveSym`.\n",
            &[
                ("memory_tier", ys("tribal")),
                ("memory_superseded_by", ys("memory/tribal/new")),
            ],
        );
        write_memory(
            &bundle,
            "memory/tribal/new",
            "new",
            "Cites `LiveSym` too.\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/dropped",
            "dropped",
            "Cites `DeadSym`.\n",
            &[
                ("memory_tier", ys("tribal")),
                ("memory_refs_baseline", Yaml::Real("1.0".into())),
            ],
        );
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE symbols (name TEXT, qualified_name TEXT);
             CREATE TABLE files (repo_id TEXT, path TEXT);
             INSERT INTO symbols VALUES ('LiveSym', 'mod.LiveSym');",
        )
        .expect("schema");

        let summary = reflect_store(&bundle, &conn).expect("reflect");
        assert_eq!(summary.changed, 3, "all three change on the first pass");
        assert_eq!(summary.unchanged, 0);
        assert_eq!(summary.contested, 1);

        let old = bundle.read_concept("memory/tribal/old").expect("old");
        assert_eq!(old.ext_str("memory_stance"), Some("contested"));
        assert_eq!(old.ext_str("memory_stance_peer"), Some("memory/tribal/new"));
        assert_eq!(old.ext_f64("memory_refs_baseline"), Some(1.0));
        let new = bundle.read_concept("memory/tribal/new").expect("new");
        assert_eq!(new.ext_str("memory_stance"), Some("preferred"));
        let dropped = bundle
            .read_concept("memory/tribal/dropped")
            .expect("dropped");
        assert_eq!(dropped.ext_str("memory_stance"), Some("tentative"));
        assert_eq!(
            dropped.ext_f64("memory_refs_baseline"),
            Some(1.0),
            "the baseline is a high-water mark and must not fall"
        );

        let again = reflect_store(&bundle, &conn).expect("reflect again");
        assert_eq!(again.changed, 0, "reflect is idempotent");
        assert_eq!(again.unchanged, 3);
        assert_eq!(again.contested, 1);
        std::fs::remove_dir_all(&bundle.root).ok();
    }

    #[test]
    fn consolidate_merges_same_title_raws_into_tribal() {
        let bundle = scratch_bundle("consolidate");
        write_memory(
            &bundle,
            "memory/raw/one",
            "golden pair",
            "First body.\n",
            &[("memory_tier", ys("raw"))],
        );
        write_memory(
            &bundle,
            "memory/raw/two",
            "Golden Pair",
            "Second body.\n",
            &[("memory_tier", ys("raw"))],
        );
        write_memory(
            &bundle,
            "memory/raw/other",
            "unrelated",
            "Stays raw.\n",
            &[("memory_tier", ys("raw"))],
        );
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT NOT NULL,
                 session_id TEXT NOT NULL, referenced_at TIMESTAMP NOT NULL, context TEXT);
             CREATE TABLE memory_validity \
             (concept_id TEXT PRIMARY KEY, valid_from TEXT, valid_until TEXT, \
              successor_symbol TEXT);
             CREATE TABLE memory_embeddings \
             (doc_id TEXT, chunk_index INTEGER, model TEXT, dim INTEGER, vec BLOB, \
              chunk TEXT, embedded_at TIMESTAMP);",
        )
        .expect("schema");

        let count = consolidate_memories(&bundle, Some(&conn)).expect("consolidate");
        assert_eq!(count, 2, "both same-title sources are archived");
        let remaining: Vec<String> = bundle
            .list_concepts(Some("memory/raw"))
            .into_iter()
            .filter(|cid| cid != "memory/raw/other")
            .collect();
        assert!(remaining.is_empty(), "sources leave memory/raw");
        let unified = bundle
            .list_concepts(Some("memory/tribal"))
            .into_iter()
            .find_map(|cid| bundle.read_concept(&cid).ok())
            .expect("unified tribal concept");
        assert_eq!(unified.title.as_deref(), Some("golden pair"));
        assert!(unified.body.contains("First body."));
        assert!(unified.body.contains("---"));
        assert!(unified.body.contains("Second body."));
        let sources = unified.ext("consolidated_from").expect("consolidated_from");
        match sources {
            Yaml::Array(items) => assert_eq!(items.len(), 2),
            other => panic!("consolidated_from must be a list: {other:?}"),
        }
        assert_eq!(
            bundle.list_concepts(Some("memory/archived")).len(),
            2,
            "both sources are archived"
        );
        std::fs::remove_dir_all(&bundle.root).ok();
    }

    fn compass_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, kind TEXT);",
        )
        .expect("schema");
        conn
    }

    #[test]
    fn resolve_module_infers_repo_and_errors_on_ambiguity() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '/x/ra'), ('rb', '/x/rb');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO files VALUES (2, 'rb', 'app/mod/b.py');",
        )
        .expect("seed");
        let err = resolve_module(&conn, "app/mod", None).expect_err("ambiguous");
        assert!(
            err.0.contains("exists in multiple repos (ra, rb)"),
            "ambiguity error: {}",
            err.0
        );
        let (repo, module) = resolve_module(&conn, "rb/app/mod", None).expect("anchor");
        assert_eq!(repo.as_deref(), Some("rb"));
        assert_eq!(module, "app/mod");
        let err = resolve_module(&conn, "/", None).expect_err("empty");
        assert_eq!(err.0, "module path is empty");
    }

    #[test]
    fn coverage_resource_collision_classes() {
        let unique = vec!["a/x.py".to_string()];
        assert_eq!(
            coverage_resource("f", "a/x.py", &unique, &["1".to_string()], "1"),
            "f"
        );
        let distinct_base = vec!["a/x.py".to_string(), "b/y.py".to_string()];
        assert_eq!(
            coverage_resource("f", "a/x.py", &distinct_base, &["1".to_string()], "1"),
            "f#x.py"
        );
        let same_base = vec!["a/x.py".to_string(), "b/x.py".to_string()];
        assert_eq!(
            coverage_resource("f", "a/x.py", &same_base, &["1".to_string()], "1"),
            "f#a/x.py"
        );
        assert_eq!(
            coverage_resource(
                "f",
                "a/x.py",
                &same_base,
                &["1".to_string(), "2".to_string()],
                "9"
            ),
            "f#a/x.py-9"
        );
    }

    /// Two five-symbol modules under repo `ra`: `app/foo` and `app/foobar`.
    fn seed_gap_modules(conn: &Connection) {
        let mut seed = String::from("INSERT INTO repos VALUES ('ra', '/x/ra');");
        for i in 0..5 {
            seed.push_str(&format!(
                "INSERT INTO files VALUES ({}, 'ra', 'app/foo/a{}.py');",
                i + 1,
                i
            ));
            seed.push_str(&format!(
                "INSERT INTO symbols VALUES ('s{}', {}, 'sym{}', 'function', 'sym{}', 1);",
                i,
                i + 1,
                i,
                i
            ));
        }
        for i in 0..5 {
            seed.push_str(&format!(
                "INSERT INTO files VALUES ({}, 'ra', 'app/foobar/b{}.py');",
                i + 10,
                i
            ));
            seed.push_str(&format!(
                "INSERT INTO symbols VALUES ('t{}', {}, 'tym{}', 'function', 'tym{}', 1);",
                i,
                i + 10,
                i,
                i
            ));
        }
        conn.execute_batch(&seed).expect("seed modules");
    }

    fn guide(resource: &str) -> Concept {
        Concept {
            type_: "Compass".to_string(),
            title: Some("app / foo".into()),
            resource: Some(resource.to_string()),
            tags: vec!["ra".to_string()],
            concept_id: "compass/app-foo".into(),
            body: String::new(),
            ..Default::default()
        }
    }

    #[test]
    fn detect_gaps_matches_coverage_on_segment_boundaries() {
        let conn = compass_conn();
        seed_gap_modules(&conn);
        let bundle = scratch_bundle("gaps");
        let mut concept = guide("app/foo");
        bundle.write_concept(&mut concept).expect("write");

        let gaps = detect_gaps(&conn, &bundle);
        assert_eq!(
            gaps,
            vec!["ra/app/foobar".to_string()],
            "app/foo covers only its own segment: {gaps:?}"
        );
        std::fs::remove_dir_all(&bundle.root).ok();
    }

    #[test]
    fn promoted_memories_are_neither_coverage_nor_guides() {
        let conn = compass_conn();
        seed_gap_modules(&conn);
        let bundle = scratch_bundle("promoted");
        // A promoted memory carries its source path as the resource, like a guide.
        let mut promoted = guide("app/foo");
        promoted.title = Some("Refund rule".into());
        promoted.tags = vec!["decision".to_string()];
        promoted.concept_id = "compass/promoted-refund-rule-1a2b3c".into();
        set_ext(&mut promoted.extensions, "memory_status", ys("canonical"));
        bundle.write_concept(&mut promoted).expect("write");

        assert_eq!(
            detect_gaps(&conn, &bundle),
            vec!["ra/app/foo".to_string(), "ra/app/foobar".to_string()],
            "a promoted memory covers no module"
        );
        assert!(
            find_compass_concept(&bundle, "app/foo")
                .expect("find")
                .is_none()
        );
        assert!(
            get_compass(&bundle, "app/foo")
                .expect("compass")
                .starts_with("No compass file found for 'app/foo'")
        );

        let mut concept = guide("app/foo");
        bundle.write_concept(&mut concept).expect("write");
        assert_eq!(
            find_compass_concept(&bundle, "app/foo")
                .expect("find")
                .map(|c| rel_cid(&bundle, &c.concept_id)),
            Some("compass/app-foo".to_string())
        );
        assert!(
            get_compass(&bundle, "app/foo")
                .expect("compass")
                .starts_with("# app / foo")
        );
        std::fs::remove_dir_all(&bundle.root).ok();
    }

    #[test]
    fn generate_compass_builds_identity_and_kind_summary() {
        let conn = compass_conn();
        let mut seed = String::from("INSERT INTO repos VALUES ('ra', '/x/ra');");
        let mut edges = String::new();
        for i in 0..4 {
            seed.push_str(&format!(
                "INSERT INTO files VALUES ({}, 'ra', 'app/mod/a{}.py');",
                i + 1,
                i
            ));
            let kind = if i == 3 { "class" } else { "function" };
            seed.push_str(&format!(
                "INSERT INTO symbols VALUES ('s{}', {}, 'sym{}', '{}', 'sym{}', 1);",
                i,
                i + 1,
                i,
                kind,
                i
            ));
            for e in 0..(if i == 0 { 21 } else { 6 }) {
                edges.push_str(&format!(
                    "INSERT INTO edges VALUES (NULL, 'ext{}', 's{}', 'calls');",
                    e, i
                ));
            }
        }
        conn.execute_batch(&seed).expect("seed");
        conn.execute_batch(&edges).expect("edges");
        let bundle = scratch_bundle("gencompass");
        let concept = generate_compass(&conn, &bundle, "app/mod", None).expect("generate");
        assert_eq!(concept.concept_id, "compass/app-mod");
        assert_eq!(concept.title.as_deref(), Some("app / mod"));
        assert_eq!(concept.tags, vec!["ra", "app", "mod"]);
        assert!(concept.body.contains("- 4 symbols: function(3), class(1)"));
        assert!(
            concept
                .body
                .contains("- `a0.py` - ra (refs: 21; e.g. sym0)")
        );
        assert!(
            concept
                .body
                .contains("- `a0.py` is a high-traffic file (21 incoming refs); changes ripple")
        );
        assert!(concept.body.contains("# Tribal Knowledge"));
        std::fs::remove_dir_all(&bundle.root).ok();
    }

    #[test]
    fn module_match_is_segment_anchored_mid_path() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'src/cairn/graph/a.py');
             INSERT INTO files VALUES (2, 'ra', 'other/mod/b.py');
             INSERT INTO symbols VALUES ('s1', 1, 'sym1', 'function', 'sym1', 1);
             INSERT INTO symbols VALUES ('s2', 2, 'sym2', 'function', 'sym2', 1);",
        )
        .expect("seed");
        let (repo, module) = resolve_module(&conn, "cairn/graph", None).expect("resolve");
        assert_eq!(repo.as_deref(), Some("ra"));
        assert_eq!(module, "cairn/graph");
        let symbols = symbols_in_module(&conn, "cairn/graph", repo.as_deref()).expect("symbols");
        assert_eq!(
            symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            vec!["sym1"],
            "the mid-path `%/{module}/%` arm must match src/cairn/graph/a.py"
        );
    }

    #[test]
    fn cross_module_deps_survives_single_segment_targets() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'src/app/mod/a.py');
             INSERT INTO files VALUES (2, 'ra', 'conftest.py');
             INSERT INTO symbols VALUES ('s1', 1, 'in_mod', 'function', 'in_mod', 1);
             INSERT INTO symbols VALUES ('s2', 2, 'conf_fn', 'function', 'conf_fn', 1);
             INSERT INTO edges VALUES (1, 's1', 's2', 'calls');",
        )
        .expect("seed");
        let deps = cross_module_deps(&conn, "src/app/mod", Some("ra")).expect("deps");
        assert_eq!(deps, vec!["ra/conftest.py".to_string()]);
    }

    // --- memory lifecycle, ids, critic, compass ---

    /// Pins the embed backend and config home until dropped; serializes on the env lock.
    struct EmbedEnvPin {
        _guard: std::sync::MutexGuard<'static, ()>,
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EmbedEnvPin {
        fn new(backend: Option<&str>, home: &Path) -> Self {
            let guard = crate::EMBED_ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut saved = Vec::new();
            for key in ["CAIRN_EMBED_BACKEND", "CAIRN_HOME"] {
                saved.push((key, std::env::var_os(key)));
            }
            // SAFETY: every env-mutating embedding test holds EMBED_ENV_LOCK.
            unsafe {
                match backend {
                    Some(value) => std::env::set_var("CAIRN_EMBED_BACKEND", value),
                    None => std::env::remove_var("CAIRN_EMBED_BACKEND"),
                }
                std::env::set_var("CAIRN_HOME", home);
            }
            Self {
                _guard: guard,
                saved,
            }
        }
    }

    impl Drop for EmbedEnvPin {
        fn drop(&mut self) {
            // SAFETY: still holding EMBED_ENV_LOCK.
            unsafe {
                for (key, value) in &self.saved {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    /// Graph-free store schema: the memory projection tables plus bare files/symbols.
    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE files (repo_id TEXT, path TEXT);
             CREATE TABLE symbols (name TEXT, qualified_name TEXT);
             CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT NOT NULL,
                 session_id TEXT NOT NULL, referenced_at TIMESTAMP NOT NULL, context TEXT);
             CREATE TABLE memory_validity (concept_id TEXT PRIMARY KEY, valid_from TEXT NOT NULL,
                 valid_until TEXT, successor_symbol TEXT);
             CREATE TABLE memory_embeddings (doc_id TEXT NOT NULL,
                 chunk_index INTEGER NOT NULL DEFAULT 0, model TEXT NOT NULL,
                 dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TIMESTAMP, PRIMARY KEY (doc_id, chunk_index, model));",
        )
        .expect("memory schema");
        conn
    }

    /// One scalar from a query.
    fn scalar<T: rusqlite::types::FromSql>(
        conn: &Connection,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> T {
        conn.query_row(sql, params, |r| r.get(0))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    fn days_ago(days: i64) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs() as i64;
        format_iso_utc(now - days * 86_400)
    }

    fn backdate(bundle: &Bundle, cid: &str, ts: &str) {
        let mut concept = bundle.read_concept(cid).expect("read");
        concept.timestamp = Some(ts.to_string());
        bundle.write_concept(&mut concept).expect("backdate");
    }

    /// A `promotion_history` list of `(date, action)` rows.
    fn history(entries: &[(&str, &str)]) -> Yaml {
        Yaml::Array(
            entries
                .iter()
                .map(|(date, action)| {
                    let mut h = Hash::new();
                    h.insert(ys("date"), ys(*date));
                    h.insert(ys("action"), ys(*action));
                    h.insert(ys("score"), Yaml::Real("0.5".into()));
                    Yaml::Hash(h)
                })
                .collect(),
        )
    }

    fn critic_brief(result: &CriticResult) -> String {
        format!(
            "passed={} quality={} errors={:?} warnings={:?}",
            result.passed, result.quality_score, result.errors, result.warnings
        )
    }

    fn promotion_actions(bundle: &Bundle, cid: &str) -> Vec<String> {
        let concept = bundle.read_concept(cid).expect("read");
        match concept.ext("promotion_history") {
            Some(Yaml::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Yaml::Hash(h) => str_of(h.get(&ys("action"))).unwrap_or_default(),
                    other => format!("{other:?}"),
                })
                .collect(),
            other => panic!("promotion_history must be a list: {other:?}"),
        }
    }

    #[test]
    fn validate_paths_stale_reports_only_dead_refs() {
        let bundle = scratch_bundle("stale");
        let conn = memory_conn();
        conn.execute_batch("INSERT INTO files VALUES ('r1', 'src/main.py');")
            .expect("seed");
        write_memory(
            &bundle,
            "memory/tribal/plain",
            "plain",
            "No refs at all.\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/live",
            "live",
            "Cites `src/main.py`.\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/dead",
            "dead",
            "Cites `ghost_fn`.\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "_tasks/golden-catalog",
            "task",
            "Cites `ghost_fn` too.\n",
            &[],
        );
        write_memory(
            &bundle,
            "_tasks/golden-catalog.result",
            "result",
            "plain result\n",
            &[],
        );

        let stale = validate_paths_stale(&conn, &bundle);
        let ids: Vec<&str> = stale.iter().map(|s| s.concept_id.as_str()).collect();
        assert_eq!(ids, vec!["memory/tribal/dead"], "{stale:?}");
        assert_eq!(stale[0].verified, 0.0);
    }

    #[test]
    fn recalled_tribal_memory_survives_decay_with_relative_ref_rows() {
        let _embed_guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let bundle = scratch_bundle("recalldecay");
        let conn = memory_conn();
        write_memory(
            &bundle,
            "memory/tribal/used",
            "probe used memory",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/legacy",
            "legacy entry",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        let created = days_ago(100);
        backdate(&bundle, "memory/tribal/used", &created);
        backdate(&bundle, "memory/tribal/legacy", &created);
        // A row written when the store lived elsewhere, keyed by that absolute path.
        record_references_batch(
            &conn,
            &[(
                "/old/home/.knowledge/memory/tribal/legacy".to_string(),
                "ctx".to_string(),
            )],
            "s0",
        );

        search_memory(
            &conn,
            &bundle,
            "probe used memory",
            None,
            Some("s1"),
            false,
            None,
        )
        .expect("search");

        let (expired, archived) = decay(&bundle, 7, 90, Some(&conn)).expect("decay");
        assert_eq!(
            (expired, archived),
            (0, 0),
            "a recalled tribal memory must stay tribal"
        );
        let stored: String = scalar(
            &conn,
            "SELECT memory_path FROM memory_refs WHERE session_id = 's1'",
            rusqlite::params![],
        );
        assert_eq!(
            stored, "memory/tribal/used",
            "recall rows are keyed by the relative id"
        );
    }

    #[test]
    fn ref_predicate_ignores_the_separator_of_an_absolute_id() {
        for (native, posix) in [
            (
                "\\old\\home\\.knowledge\\memory\\tribal\\mover",
                "/old/home/.knowledge/memory/tribal/mover",
            ),
            (
                "C:\\old\\home\\.knowledge\\memory\\tribal\\mover",
                "C:/old/home/.knowledge/memory/tribal/mover",
            ),
        ] {
            let (native_predicate, native_params) = memory_refs_match(native).expect("predicate");
            let (posix_predicate, posix_params) = memory_refs_match(posix).expect("predicate");
            assert_eq!(native_predicate, posix_predicate, "{native}");
            assert_eq!(native_params, posix_params, "{native}");
        }
        // A relative id is already in its stored form.
        let (_, params) = memory_refs_match("memory/tribal/mover").expect("predicate");
        assert_eq!(params[0], "memory/tribal/mover");
    }

    #[test]
    fn tier_move_and_delete_carry_legacy_absolute_ref_rows() {
        let bundle = scratch_bundle("absrefs");
        let conn = memory_conn();
        write_memory(
            &bundle,
            "memory/tribal/mover",
            "mover",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/gone",
            "gone",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        record_references_batch(
            &conn,
            &[
                (
                    "/old/home/.knowledge/memory/tribal/mover".to_string(),
                    "c".to_string(),
                ),
                (
                    "/old/home/.knowledge/memory/tribal/gone".to_string(),
                    "c".to_string(),
                ),
            ],
            "s0",
        );

        let mover = bundle.read_concept("memory/tribal/mover").expect("read");
        let signals = score_memory(&mover, &conn).expect("score");
        assert_eq!(
            signals["cross_session_refs"], 1.0,
            "absolute-form rows count as recalls"
        );

        let moved = demote_memory(&bundle, "memory/tribal/mover", "raw", Some(&conn))
            .expect("demote")
            .expect("moved");
        let carried: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM memory_refs WHERE memory_path = ?1",
            rusqlite::params![&moved],
        );
        let orphaned: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM memory_refs WHERE memory_path LIKE '/old/home/%/mover'",
            rusqlite::params![],
        );
        assert_eq!(
            (carried, orphaned),
            (1, 0),
            "a tier move re-keys absolute-form rows"
        );

        assert!(delete_memory(&bundle, "memory/tribal/gone", Some(&conn)).expect("forget"));
        let left: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM memory_refs WHERE memory_path LIKE '%/gone'",
            rusqlite::params![],
        );
        assert_eq!(left, 0, "forgetting removes absolute-form rows too");
    }

    #[test]
    fn document_ids_are_never_bare_hidden_or_shared() {
        let bundle = scratch_bundle("docids");
        let add = |title: &str, body: &str| {
            add_document(
                &bundle,
                title,
                body,
                "spec",
                Vec::new(),
                Vec::new(),
                Vec::new(),
                None,
                None,
                None,
                None,
                None,
                "manual",
            )
            .expect("add")
        };
        let jp = add("支払いルール", "A");
        let jp2 = add("返金ルール", "B");
        assert_ne!(jp, "knowledge/spec/");
        assert_ne!(jp, jp2, "two non-ASCII titles get distinct ids");
        let index = add("Index", "I");
        let log = add("Log", "L");
        assert_ne!(index, "knowledge/spec/index");
        assert_ne!(log, "knowledge/spec/log");
        let long_a =
            "Payment reversal handling for duplicated webhook deliveries in the EU - part 1";
        let long_b =
            "Payment reversal handling for duplicated webhook deliveries in the EU - part 2";
        let a = add(long_a, "A");
        let b = add(long_b, "B");
        assert_ne!(a, b, "truncated slugs are disambiguated");
        assert!(
            !a.contains("--") && !b.contains("--"),
            "no double dash in a disambiguated id: {a} / {b}"
        );
        let cased = add("Payment Rules", "P");
        let cased2 = add("payment rules", "p");
        assert_ne!(cased, cased2, "different titles never share an id");
        // Re-adding the same (untruncated) title replaces in place.
        assert_eq!(add("Payment Rules", "P2"), cased);
        let listed = bundle.list_concepts(Some("knowledge/spec"));
        for id in [&jp, &jp2, &index, &log, &a, &b, &cased, &cased2] {
            assert!(listed.contains(id), "{id} must be listable: {listed:?}");
        }
        assert_eq!(listed.len(), 8, "{listed:?}");
        assert_eq!(
            get_document(&bundle, &cased)
                .expect("read")
                .expect("doc")
                .body,
            "P2"
        );

        let workflow = add_workflow(
            &bundle,
            "デプロイ手順",
            vec![WorkflowStep {
                name: Some("Step".into()),
                ..Default::default()
            }],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .expect("workflow");
        assert!(
            bundle
                .list_concepts(Some("knowledge/workflow"))
                .contains(&workflow)
        );
        assert!(
            resolve_workflow(&bundle, "デプロイ手順")
                .expect("resolve")
                .is_some()
        );

        let mut memory = create_memory(
            "decision",
            "支払いルール",
            "body",
            None,
            0.7,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("memory");
        let memory_id = store_memory(&mut memory, &bundle, "tribal", None, None).expect("store");
        assert!(
            bundle
                .list_concepts(Some("memory/tribal"))
                .contains(&memory_id)
        );
    }

    #[test]
    fn delete_memory_refuses_paths_that_leave_the_memory_namespace() {
        let bundle = scratch_bundle("forgetns");
        std::fs::create_dir_all(bundle.root.join("compass")).expect("dir");
        std::fs::create_dir_all(bundle.root.join("memory/raw")).expect("dir");
        std::fs::write(
            bundle.root.join("compass/module-guide.md"),
            "---\ntype: Compass\ntitle: module\n---\nbody\n",
        )
        .expect("file");
        std::fs::write(bundle.root.join("log.md"), "# OKF Bundle Log\n").expect("log");
        std::fs::write(
            bundle.root.join("memory/raw/corrupt.md"),
            [0xffu8, 0xfe, 0x00, 0x80],
        )
        .expect("corrupt");

        for target in [
            "compass/module-guide",
            "memory/../compass/module-guide",
            "memory/../log",
        ] {
            assert!(
                !delete_memory(&bundle, target, None).expect("refuse"),
                "{target}"
            );
        }
        assert!(bundle.root.join("compass/module-guide.md").exists());
        assert!(bundle.root.join("log.md").exists());
        assert!(
            delete_memory(&bundle, "memory/raw/corrupt", None).expect("delete corrupt"),
            "an unreadable memory file is still forgettable"
        );
        assert!(!bundle.root.join("memory/raw/corrupt.md").exists());
    }

    #[test]
    fn subsystems_fact_reads_integer_community_ids() {
        let conn = compass_conn();
        conn.execute_batch(
            "CREATE TABLE communities (id INTEGER PRIMARY KEY, label TEXT NOT NULL,
                 size INTEGER NOT NULL);
             CREATE TABLE symbol_communities (community_id INTEGER NOT NULL,
                 symbol_id TEXT NOT NULL, structural_degree INTEGER NOT NULL);
             INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO symbols VALUES ('s1', 1, 'hub_fn', 'function', 'mod.hub_fn', 1);
             INSERT INTO communities VALUES (7, 'core', 12), (2, 'io', 30);
             INSERT INTO symbol_communities VALUES (7, 's1', 9);",
        )
        .expect("seed");

        let symbols = symbols_in_module(&conn, "app/mod", Some("ra")).expect("module symbols");
        let facts = subsystems_fact(&conn, &symbols);
        assert_eq!(
            facts,
            vec![("core".to_string(), 12, Some("mod.hub_fn".to_string()))]
        );
    }

    #[test]
    fn unembedded_hint_counts_memory_rows_under_the_resolved_model() {
        let bundle = scratch_bundle("hint");
        write_memory(
            &bundle,
            "memory/tribal/one",
            "one",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/two",
            "two",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        write_memory(
            &bundle,
            "compass/promoted-three",
            "three",
            "body\n",
            &[("memory_status", ys("canonical"))],
        );
        let conn = memory_conn();
        for doc in [
            "memory/tribal/one",
            "memory/tribal/two",
            "compass/promoted-three",
        ] {
            conn.execute(
                "INSERT INTO memory_embeddings VALUES (?1, 0, ?2, 256, X'00', '', NULL)",
                rusqlite::params![doc, crate::tools_search::HASH_MODEL],
            )
            .expect("embedding row");
        }
        let hint = |conn: &Connection| unembedded_memory_hint(conn, &bundle).expect("hint");

        // The default (`local`) backend stamps rows with the hash model.
        {
            let _pin = EmbedEnvPin::new(None, &bundle.root);
            assert_eq!(
                hint(&conn),
                "",
                "everything is embedded under the resolved model"
            );
        }
        conn.execute(
            "DELETE FROM memory_embeddings WHERE doc_id = 'memory/tribal/two'",
            rusqlite::params![],
        )
        .expect("drop row");
        {
            let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
            assert_eq!(
                hint(&conn),
                "(1 of 2 memories not yet embedded -- run `cairn memory embed` for semantic recall)",
                "a non-memory row is not a memory embedding"
            );
        }
    }

    #[test]
    fn failed_validity_write_removes_a_freshly_written_memory_file() {
        let bundle = scratch_bundle("validity");
        // No memory_validity table: the projection write fails after the file write.
        let conn = Connection::open_in_memory().expect("mem db");
        let mut fresh = create_memory(
            "decision",
            "fresh capture",
            "body",
            None,
            0.7,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("memory");
        let err = store_memory(&mut fresh, &bundle, "tribal", None, Some(&conn))
            .expect_err("no validity table");
        assert!(err.0.contains("memory_validity"), "{err}");
        assert!(
            bundle.list_concepts(Some("memory/")).is_empty(),
            "a failed fresh capture must leave no file behind"
        );

        write_memory(
            &bundle,
            "memory/drafts/kept",
            "kept",
            "body\n",
            &[("memory_tier", ys("drafts"))],
        );
        let mut kept = bundle.read_concept("memory/drafts/kept").expect("read");
        assert!(
            store_memory(
                &mut kept,
                &bundle,
                "drafts",
                Some("memory/drafts/kept"),
                Some(&conn)
            )
            .is_err()
        );
        assert!(
            bundle.root.join("memory/drafts/kept.md").exists(),
            "a same-tier re-store keeps the existing file"
        );
    }

    #[test]
    fn forgetting_a_successor_restores_its_predecessor_and_moves_rekey_links() {
        let bundle = scratch_bundle("supersede");
        write_memory(
            &bundle,
            "memory/tribal/old-a",
            "old",
            "body\n",
            &[
                ("memory_tier", ys("tribal")),
                ("memory_is_latest", Yaml::Boolean(false)),
                ("memory_superseded_by", ys("memory/tribal/succ-new")),
            ],
        );
        write_memory(
            &bundle,
            "memory/tribal/succ-new",
            "new",
            "body\n",
            &[
                ("memory_tier", ys("tribal")),
                (
                    "memory_supersedes",
                    Yaml::Array(vec![ys("memory/tribal/old-a")]),
                ),
            ],
        );

        let moved = demote_memory(&bundle, "memory/tribal/succ-new", "drafts", None)
            .expect("demote")
            .expect("moved");
        let old = bundle.read_concept("memory/tribal/old-a").expect("read");
        assert_eq!(
            old.ext_str("memory_superseded_by"),
            Some(moved.as_str()),
            "a tier move re-keys the supersede link"
        );

        assert!(delete_memory(&bundle, &moved, None).expect("forget"));
        let old = bundle.read_concept("memory/tribal/old-a").expect("read");
        assert_eq!(old.ext_bool("memory_is_latest"), Some(true));
        assert!(old.ext_str("memory_superseded_by").is_none());
    }

    #[test]
    fn purge_ages_from_the_archive_date() {
        let bundle = scratch_bundle("purge");
        let created = days_ago(200);
        let exts = |history: Yaml| {
            vec![
                ("memory_tier", ys("archived")),
                ("promotion_history", history),
            ]
        };
        write_memory(
            &bundle,
            "memory/archived/fresh-archive",
            "fresh",
            "body\n",
            &exts(history(&[
                (&created, "captured"),
                (&days_ago(0), "archived"),
            ])),
        );
        write_memory(
            &bundle,
            "memory/archived/old-archive",
            "old",
            "body\n",
            &exts(history(&[
                (&created, "captured"),
                (&days_ago(200), "archived"),
            ])),
        );
        // No `archived` entry: the file mtime is the fallback.
        write_memory(
            &bundle,
            "memory/archived/no-entry",
            "no entry",
            "body\n",
            &[("memory_tier", ys("archived"))],
        );
        for cid in [
            "memory/archived/fresh-archive",
            "memory/archived/old-archive",
            "memory/archived/no-entry",
        ] {
            backdate(&bundle, cid, &created);
        }
        write_memory(
            &bundle,
            "memory/raw/expired",
            "expired",
            "body\n",
            &[("memory_tier", ys("raw"))],
        );
        backdate(&bundle, "memory/raw/expired", &days_ago(30));
        let (expired, _) = decay(&bundle, 7, 90, None).expect("decay");
        assert_eq!(expired, 1);

        let purged = purge_archived(&bundle, 90, None).expect("purge");
        assert_eq!(
            purged, 1,
            "only the memory archived long ago is purge-eligible"
        );
        assert!(
            bundle
                .root
                .join("memory/archived/fresh-archive.md")
                .exists()
        );
        assert!(bundle.root.join("memory/archived/no-entry.md").exists());
        assert!(!bundle.root.join("memory/archived/old-archive.md").exists());
        let decayed = bundle
            .list_concepts(Some("memory/archived"))
            .into_iter()
            .find_map(|cid| bundle.read_concept(&cid).ok())
            .filter(|c| c.title.as_deref() == Some("expired"))
            .expect("the decayed memory is archived");
        assert_eq!(
            promotion_actions(&bundle, &rel_cid(&bundle, &decayed.concept_id)).last(),
            Some(&"archived".to_string()),
            "a move into memory/archived records the archive date"
        );
    }

    #[test]
    fn strip_private_data_redacts_common_credential_shapes() {
        let secrets = [
            "wJalrXUtnFEMI",
            "hunter2",
            "battery staple",
            "dXNlcjpwYXNz",
            "MIIEow",
            "never closed",
            "abcdefghijklmnopqrst",
        ];
        let pem_begin = "-----BEGIN";
        let pem_end = "-----END";
        let cases = [
            "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_string(),
            "SECRET_KEY=abcdefghijklmnopqrst".to_string(),
            "PRIVATE_KEY=abcdefghijklmnopqrst".to_string(),
            "api-key=abcdefghijklmnopqrst".to_string(),
            "access_token=abcdefghijklmnopqrst".to_string(),
            "export PASSWORD=hunter2".to_string(),
            "password: \"correct horse battery staple\"".to_string(),
            "Authorization: Basic dXNlcjpwYXNz".to_string(),
            format!("{pem_begin} RSA PRIVATE KEY-----\nMIIEow\n{pem_end} RSA PRIVATE KEY-----"),
            format!("{pem_begin} PRIVATE KEY-----\nMIIEow\ntruncated"),
            "token: \"short\"\n<private>\nnever closed".to_string(),
            r#"TOKEN=\"abcdefghijklmnopqrst\""#.to_string(),
            r#"{"api_key": "abcdefghijklmnopqrst"}"#.to_string(),
            r#"{\"api_key\": \"abcdefghijklmnopqrst\"}"#.to_string(),
            r#"{"SECRET_KEY": "abcdefghijklmnopqrst"}"#.to_string(),
            r#"{"password": "hunter2"}"#.to_string(),
            r#"{\"password\": \"hunter2\"}"#.to_string(),
            r#"{"authorization": "Bearer dXNlcjpwYXNz"}"#.to_string(),
        ];
        for text in &cases {
            let out = strip_private_data(text);
            for secret in secrets {
                assert!(!out.contains(secret), "{text:?} -> {out}");
            }
            assert!(out.contains("[REDACTED"), "{text:?} -> {out}");
        }
        // Every credentialed URI in one string loses its credentials.
        assert_eq!(
            strip_private_data(
                "primary postgres://app:hunter2@db.internal:5432/app \
                 replica https://app:hunter2@wiki.internal/x"
            ),
            "primary postgres://[REDACTED_SECRET]@db.internal:5432/app \
             replica https://[REDACTED_SECRET]@wiki.internal/x"
        );
        // Ordinary prose survives the scrub byte for byte.
        let prose = [
            "To reset a password: run `passwd user`",
            "The DB password: stored in the vault",
            "Cache key=orders_by_customer_id_v2",
            "ssh key: /home/alice/.ssh/id_ed25519.pub",
            "Set key: value pairs in the config; the token refresh flow lives in `auth.rs`.",
            r#""token": refresh flow lives in auth.rs"#,
            "'secret': kept in the vault",
        ];
        for text in prose {
            assert_eq!(
                strip_private_data(text),
                *text,
                "prose must survive: {text:?}"
            );
        }
        // Bare keyword assignments of 20+ secret chars are redacted.
        for text in [
            "token: color.text.primary.muted",
            "auth=oauth2_token_provider_default_impl",
        ] {
            let out = strip_private_data(text);
            assert!(
                out.contains("[REDACTED_SECRET]") && out != text,
                "{text:?} -> {out}"
            );
        }
    }

    #[test]
    fn session_bookkeeping_triage_needs_a_branch_context() {
        let tool_input = r#"Tool failure: Edit
Input: {"file_path":"docs/cli-reference.md","old_string":"a","new_string":"b"}"#;
        assert!(
            !is_session_bookkeeping("Tool failure: Edit", tool_input),
            "a docs/ path inside tool input is not a branch"
        );
        for (title, body) in [
            ("Updated docs/README", "see docs/guide.md and spec/design"),
            ("notes on docs/guide.md", ""),
            ("last commit docs/guide.md", ""),
        ] {
            assert!(
                !is_session_bookkeeping(title, body),
                "a path is not a branch: {title:?} / {body:?}"
            );
        }
        for (title, body) in [
            ("Merged on branch feat/payment-flow", ""),
            ("checkout fix/login-bug", ""),
            ("rebased onto fix/login", ""),
            ("PR feat/payment-flow", ""),
            ("T123 done", "3 tasks complete"),
            ("", "2026-01-01 4 commits"),
        ] {
            assert!(is_session_bookkeeping(title, body), "{title:?} / {body:?}");
        }
    }

    #[test]
    fn non_finite_confidence_is_rejected() {
        for confidence in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                create_memory(
                    "decision", "t", "b", None, confidence, None, None, None, None, None
                )
                .is_err(),
                "confidence {confidence} must be refused"
            );
        }
        let clamped = create_memory(
            "decision", "t", "b", None, 1.5, None, None, None, None, None,
        )
        .expect("finite confidence");
        assert_eq!(clamped.ext_f64("memory_score"), Some(1.0));
    }

    #[test]
    fn tier_metadata_follows_the_stored_tier() {
        let bundle = scratch_bundle("tiermeta");
        let conn = memory_conn();
        let captured = capture_memory(
            &conn,
            &bundle,
            "decision",
            "Use widget",
            "no refs here",
            None,
            0.7,
            None,
            None,
            None,
        )
        .expect("capture");
        assert!(
            captured.path.starts_with("memory/drafts/"),
            "{}",
            captured.path
        );
        let stored = bundle.read_concept(&captured.path).expect("read");
        assert_eq!(stored.ext_str("memory_tier"), Some("drafts"));
        assert_eq!(stored.type_, "Draft-decision");
        assert_eq!(stored.ext_str("memory_status"), Some("draft"));
        let Some(Yaml::Array(items)) = stored.ext("promotion_history") else {
            panic!("history");
        };
        assert_eq!(
            match &items[0] {
                Yaml::Hash(h) => str_of(h.get(&ys("tier"))),
                other => panic!("{other:?}"),
            },
            Some("drafts".to_string())
        );

        let raw = demote_memory(&bundle, &captured.path, "raw", None)
            .expect("demote")
            .expect("moved");
        let moved = bundle.read_concept(&raw).expect("read");
        assert_eq!(moved.type_, "Raw-decision");
        assert_eq!(moved.ext_str("memory_status"), Some("raw"));
    }

    #[test]
    fn capture_and_evolve_persist_their_history_entries() {
        let bundle = scratch_bundle("history");
        let conn = memory_conn();
        let first = capture_memory(
            &conn,
            &bundle,
            "decision",
            "history probe",
            "body",
            None,
            0.7,
            None,
            None,
            None,
        )
        .expect("capture");
        let second = capture_memory(
            &conn,
            &bundle,
            "decision",
            "history probe v2",
            "body",
            None,
            0.7,
            None,
            None,
            Some(&first.path),
        )
        .expect("supersede");
        assert_eq!(
            promotion_actions(&bundle, &second.path),
            vec!["captured", "supersede"]
        );
        let evolved = evolve_memory(&conn, &bundle, &second.path, None, Some("revised body"))
            .expect("evolve")
            .expect("evolved");
        assert_eq!(
            promotion_actions(&bundle, &evolved.path),
            vec!["captured", "evolve"]
        );
    }

    #[test]
    fn consolidate_links_sources_and_moves_their_refs() {
        let bundle = scratch_bundle("consolidate-links");
        let conn = memory_conn();
        write_memory(
            &bundle,
            "memory/raw/one",
            "deploy steps",
            "First body.\n",
            &[
                ("memory_tier", ys("raw")),
                ("memory_score", Yaml::Real("0.2".into())),
            ],
        );
        write_memory(
            &bundle,
            "memory/raw/two",
            "Deploy Steps",
            "Second body.\n",
            &[
                ("memory_tier", ys("raw")),
                ("memory_score", Yaml::Real("0.4".into())),
            ],
        );
        record_references_batch(
            &conn,
            &[("memory/raw/one".to_string(), "ctx".to_string())],
            "s0",
        );

        consolidate_memories(&bundle, Some(&conn)).expect("consolidate");

        let unified = bundle
            .list_concepts(Some("memory/tribal"))
            .into_iter()
            .find_map(|cid| bundle.read_concept(&cid).ok())
            .expect("unified");
        assert_eq!(
            unified.ext_f64("memory_score"),
            Some(0.4),
            "the best source score carries over"
        );
        assert_eq!(unified.ext_str("memory_status"), Some("tribal"));
        let unified_id = rel_cid(&bundle, &unified.concept_id);
        let Some(Yaml::Array(sources)) = unified.ext("consolidated_from") else {
            panic!("consolidated_from");
        };
        assert_eq!(sources.len(), 2);
        for id in sources {
            let id = str_of(Some(id)).expect("id");
            let source = bundle
                .read_concept(&id)
                .unwrap_or_else(|e| panic!("dangling consolidated_from {id}: {e}"));
            assert!(id.starts_with("memory/archived/"), "{id}");
            assert_eq!(
                source.ext_str("memory_superseded_by"),
                Some(unified_id.as_str())
            );
            assert_eq!(source.ext_bool("memory_is_latest"), Some(false));
        }
        let carried: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM memory_refs WHERE memory_path LIKE 'memory/archived/%'",
            rusqlite::params![],
        );
        assert_eq!(carried, 1, "source refs follow the archived sources");
    }

    #[test]
    fn delete_memory_takes_the_bundle_lock() {
        let bundle = scratch_bundle("forgetlock");
        write_memory(
            &bundle,
            "memory/tribal/locked",
            "locked",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        let file = bundle.root.join("memory/tribal/locked.md");
        let guard = bundle.lock().expect("hold the lock");
        let (tx, rx) = std::sync::mpsc::channel();
        let other = Bundle::new(bundle.root.clone());
        std::thread::spawn(move || {
            tx.send(delete_memory(&other, "memory/tribal/locked", None))
                .expect("send");
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            file.exists(),
            "a concurrent forget must wait for the bundle lock"
        );
        drop(guard);
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(20))
                .expect("forget finished")
                .expect("forget")
        );
        assert!(!file.exists());
    }

    #[test]
    fn shared_recall_renders_only_memory_concepts() {
        let bundle = scratch_bundle("shared");
        let conn = memory_conn();
        conn.execute_batch(
            "CREATE TABLE agent_symbols (agent_id TEXT NOT NULL, symbol TEXT NOT NULL,
                 memory_id TEXT, kind TEXT NOT NULL, ts TEXT NOT NULL);
             INSERT INTO agent_symbols VALUES ('other', 'foo', 'compass/promoted-shared', 'share', 't');
             INSERT INTO agent_symbols VALUES ('other', 'foo', 'memory/tribal/shared', 'share', 't');",
        )
        .expect("schema");
        write_memory(
            &bundle,
            "compass/promoted-shared",
            "promoted",
            "body\n",
            &[("memory_status", ys("canonical"))],
        );
        write_memory(
            &bundle,
            "memory/tribal/shared",
            "shared",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );

        let (extra, attribution) = shared_recall_entries(
            &conn,
            &bundle,
            "me",
            "foo",
            None,
            false,
            None,
            &HashSet::new(),
        )
        .expect("shared recall");
        let ids: Vec<String> = extra
            .iter()
            .map(|c| rel_cid(&bundle, &c.concept_id))
            .collect();
        assert_eq!(ids, vec!["memory/tribal/shared".to_string()]);
        assert_eq!(attribution.len(), 1);
    }

    #[test]
    fn semantic_memory_search_skips_non_memory_concepts() {
        use crate::tools_search::{floats_to_blob, hash_vec};

        let bundle = scratch_bundle("semns");
        let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
        write_memory(
            &bundle,
            "compass/promoted-semantic",
            "promoted semantic probe",
            "semantic probe text\n",
            &[("memory_status", ys("canonical"))],
        );
        let conn = memory_conn();
        let chunk = "promoted semantic probe semantic probe text";
        let floats: Vec<f32> = hash_vec(chunk).iter().map(|v| *v as f32).collect();
        conn.execute(
            "INSERT INTO memory_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
            rusqlite::params![
                "compass/promoted-semantic",
                semantic_env(None).model,
                floats.len() as i64,
                floats_to_blob(&floats),
                chunk
            ],
        )
        .expect("embedding row");

        let hits = search_memory(&conn, &bundle, "semantic probe", None, None, false, None)
            .expect("search");
        let ids: Vec<String> = hits
            .iter()
            .map(|c| rel_cid(&bundle, &c.concept_id))
            .collect();
        assert!(
            ids.is_empty(),
            "a promoted concept is not a memory: {ids:?}"
        );
    }

    #[test]
    fn flow_coverage_key_uses_the_resolved_symbol() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'src/graph.rs');
             INSERT INTO symbols VALUES ('s1', 1, 'find_definition', 'function',
                 'rust.crates.cairn-query.src.graph.find_definition', 1);
             ALTER TABLE symbols ADD COLUMN line_end INTEGER;",
        )
        .expect("seed");
        let facts = FlowFacts::default();
        let key = |entry: &str, entry_id: Option<&str>| {
            flow_coverage_key(&conn, entry, entry_id, &facts).expect("coverage key")
        };
        assert_eq!(
            key("rust.crates.cairn-query.src.graph.find_definition", None),
            "find_definition",
            "a qualified entry keys by the resolved bare name"
        );
        assert_eq!(key("find_def", None), "find_definition");
        assert_eq!(key("whatever", Some("s1")), "find_definition");
    }

    #[test]
    fn generate_compass_rejects_a_module_without_symbols() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO symbols VALUES ('s1', 1, 'sym1', 'function', 'sym1', 1);",
        )
        .expect("seed");
        let bundle = scratch_bundle("emptymod");
        let err = generate_compass(&conn, &bundle, "no/such/module", None).expect_err("no symbols");
        assert_eq!(err.0, "no symbols found for module 'no/such/module'");
        let err = gather_module_facts(&conn, "no/such/module", None)
            .err()
            .expect("no symbols is an error");
        assert_eq!(err.0, "no symbols found for module 'no/such/module'");
        assert!(bundle.list_concepts(Some("compass/")).is_empty());
    }

    #[test]
    fn source_basenames_are_file_refs() {
        let body = "`graph.rs` (`src/graph.rs`), `main.go`, `a.hpp`, `build.kts`, \
                    `Widget.swift`, `Cargo.toml`, `AGENTS.md`, `config.yaml`, `helper()`";
        assert_eq!(
            extract_file_refs(body),
            vec![
                "graph.rs",
                "src/graph.rs",
                "main.go",
                "a.hpp",
                "build.kts",
                "Widget.swift",
                "Cargo.toml",
                "AGENTS.md",
                "config.yaml",
            ]
        );
        assert_eq!(extract_symbol_refs(body), vec!["helper()"]);

        let conn = memory_conn();
        conn.execute_batch(
            "INSERT INTO files VALUES ('r1', 'src/graph.rs');
             INSERT INTO files VALUES ('r1', 'Cargo.toml');
             INSERT INTO files VALUES ('r1', 'AGENTS.md');
             INSERT INTO files VALUES ('r1', 'config.yaml');",
        )
        .expect("seed");
        let concept = Concept {
            type_: "Compass".into(),
            concept_id: "compass/src-graph".into(),
            body:
                "# Notes\n\n`graph.rs`, `Cargo.toml`, `AGENTS.md`, `config.yaml` and `ghost.rs`\n"
                    .into(),
            ..Default::default()
        };
        let result = critic_concept(&concept, &conn).expect("critic");
        assert!(
            result
                .errors
                .iter()
                .any(|e| e == "Hallucinated/unresolved file path: ghost.rs"),
            "{}",
            critic_brief(&result)
        );
        assert!(
            !result
                .warnings
                .iter()
                .any(|w| w.contains("Unknown symbol reference")),
            "an indexed source basename is not a symbol: {:?}",
            result.warnings
        );
    }

    #[test]
    fn resolve_module_strips_a_dot_slash_prefix() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO symbols VALUES ('s1', 1, 'sym1', 'function', 'sym1', 1);",
        )
        .expect("seed");
        let (repo, module) = resolve_module(&conn, "./app/mod", None).expect("resolve");
        assert_eq!((repo.as_deref(), module.as_str()), (Some("ra"), "app/mod"));
        let symbols = symbols_in_module(&conn, &module, repo.as_deref()).expect("symbols");
        assert_eq!(symbols.len(), 1, "`./` must not defeat the module match");
        let (repo, module) = resolve_module(&conn, "./app/mod", Some("ra")).expect("explicit repo");
        assert_eq!((repo.as_deref(), module.as_str()), (Some("ra"), "app/mod"));

        let bundle = scratch_bundle("dotslash");
        let concept = generate_compass(&conn, &bundle, "./app/mod", None).expect("generate");
        assert_eq!(concept.concept_id, "compass/app-mod");
    }

    #[test]
    fn critic_names_the_missing_sections_on_a_quality_failure() {
        let conn = memory_conn();
        let concept = Concept {
            type_: "Wiki-Article".into(),
            concept_id: "wiki/pages/p".into(),
            body: "# Title\n\nBody text.\n".into(),
            ..Default::default()
        };
        let result =
            critic_concept_opts(&concept, &conn, Some(&["## Sources"]), false).expect("critic");
        assert!(!result.passed);
        assert_eq!(
            result.errors,
            vec!["Missing required section(s): ## Sources".to_string()]
        );
    }

    #[test]
    fn critic_section_vocabulary_follows_the_concept_type() {
        let conn = memory_conn();
        conn.execute_batch("INSERT INTO files VALUES ('r1', 'docs/refund.md');")
            .expect("seed");
        let concept = |type_: &str, body: &str, exts: Vec<(String, Yaml)>| Concept {
            type_: type_.into(),
            concept_id: "x/y".into(),
            body: body.into(),
            extensions: exts,
            ..Default::default()
        };
        let doc = critic_concept(
            &concept(
                "Knowledge-business-rule",
                "Refunds follow `docs/refund.md`.\n",
                Vec::new(),
            ),
            &conn,
        )
        .expect("critic");
        assert!(
            doc.passed,
            "a knowledge document passes on its refs: {}",
            critic_brief(&doc)
        );
        assert_eq!(doc.quality_score, 1.0);
        let wiki = critic_concept(
            &concept(
                "Wiki-Article",
                "# Refunds\n\n## Sources\n- `docs/refund.md`\n",
                Vec::new(),
            ),
            &conn,
        )
        .expect("critic");
        assert!(wiki.passed, "{}", critic_brief(&wiki));
        let promoted = critic_concept(
            &concept(
                "Compass",
                "Refunds follow `docs/refund.md`.\n",
                vec![("memory_type".to_string(), ys("decision"))],
            ),
            &conn,
        )
        .expect("critic");
        assert!(
            promoted.passed,
            "a promoted memory has no guide headings: {}",
            critic_brief(&promoted)
        );
        let guide = critic_concept(&concept("Compass", "# Notes\n\nprose\n", Vec::new()), &conn)
            .expect("critic");
        assert!(!guide.passed);
        assert!(
            guide
                .errors
                .iter()
                .any(|e| e.starts_with("Missing required section(s): # What Does This Module Do?")),
            "{}",
            critic_brief(&guide)
        );
    }

    #[test]
    fn add_document_scrubs_every_string_field() {
        let bundle = scratch_bundle("scrub");
        let secret_uri = "https://user:s3cr3t@confluence.corp/x".to_string();
        let id = add_document(
            &bundle,
            "Title",
            "ok",
            "spec",
            vec!["token=abcdefghijklmnopqrst".to_string()],
            vec!["password=hunter2".to_string()],
            vec![secret_uri.clone()],
            Some(&secret_uri),
            Some("owner"),
            Some("E-1"),
            Some(vec![WorkflowStep {
                name: Some("step".into()),
                description: Some("do".into()),
                symbol: Some("sym".into()),
                file: Some(secret_uri.clone()),
            }]),
            Some("desc"),
            "manual",
        )
        .expect("add");
        let rendered = get_document(&bundle, &id)
            .expect("read")
            .expect("doc")
            .to_markdown();
        for secret in ["s3cr3t", "abcdefghijklmnopqrst", "hunter2"] {
            assert!(
                !rendered.contains(secret),
                "{secret} survived the privacy filter:\n{rendered}"
            );
        }
    }

    #[test]
    fn promoted_memory_ids_are_recognized_in_both_forms() {
        for id in [
            "compass/promoted-x-1a2b3c",
            "wiki/features/promoted-x-1a2b3c",
            "/store/.knowledge/compass/promoted-x-1a2b3c",
        ] {
            assert!(is_promoted_memory(id), "{id}");
        }
        for id in [
            "compass/rust-crates",
            "compass/promoted",
            "wiki/features/promoted",
            "memory/tribal/promoted-x",
        ] {
            assert!(!is_promoted_memory(id), "{id}");
        }
    }

    #[test]
    fn share_memory_refuses_ids_outside_the_memory_namespace() {
        let bundle = scratch_bundle("share");
        write_memory(
            &bundle,
            "memory/tribal/shareable",
            "shareable",
            "body\n",
            &[("memory_tier", ys("tribal"))],
        );
        let conn = memory_conn();
        conn.execute_batch(
            "CREATE TABLE agent_symbols (agent_id TEXT NOT NULL, symbol TEXT NOT NULL,
                 memory_id TEXT, kind TEXT NOT NULL, ts TEXT NOT NULL);",
        )
        .expect("schema");
        let symbols = vec!["foo".to_string()];
        for bad in [
            "does-not-exist",
            "memory/tribal/does-not-exist",
            "compass/promoted-x",
            "memory/tribal/shareable.md",
            "memory/../compass/x",
            "/abs/store/memory/tribal/shareable",
        ] {
            assert!(
                share_memory(&bundle, "a", &symbols, Some(bad), &conn).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            share_memory(
                &bundle,
                "a",
                &symbols,
                Some("memory/tribal/shareable"),
                &conn
            )
            .expect("share"),
            1
        );
        assert_eq!(
            share_memory(
                &bundle,
                "a",
                &symbols,
                Some("memory/tribal/shareable"),
                &conn
            )
            .expect("share"),
            0,
            "sharing the same memory twice is idempotent"
        );
        let stored: String = scalar(
            &conn,
            "SELECT memory_id FROM agent_symbols",
            rusqlite::params![],
        );
        assert_eq!(
            stored, "memory/tribal/shareable",
            "share rows are bundle-relative"
        );
        assert_eq!(
            share_memory(&bundle, "a", &symbols, None, &conn).expect("share"),
            1
        );
    }

    #[test]
    fn promote_memory_rekeys_relinks_and_is_deletable() {
        let bundle = scratch_bundle("promote-rekey");
        let conn = memory_conn();
        write_memory(
            &bundle,
            "memory/tribal/older",
            "older",
            "body\n",
            &[
                ("memory_tier", ys("tribal")),
                ("memory_is_latest", Yaml::Boolean(false)),
                ("memory_superseded_by", ys("memory/tribal/newer")),
            ],
        );
        write_memory(
            &bundle,
            "memory/tribal/newer",
            "newer",
            "body\n",
            &[
                ("memory_tier", ys("tribal")),
                ("memory_type", ys("decision")),
                ("memory_supersedes", ys("memory/tribal/older")),
            ],
        );
        conn.execute(
            "INSERT INTO memory_refs (memory_path, session_id, context, referenced_at)
             VALUES ('memory/tribal/newer', 's1', 'ctx', '2026-01-01T00:00:00Z')",
            [],
        )
        .expect("ref row");
        conn.execute(
            "INSERT INTO memory_validity (concept_id, valid_from)
             VALUES ('memory/tribal/newer', '2026-01-01T00:00:00Z')",
            [],
        )
        .expect("validity row");

        let promoted = promote_memory(&bundle, "memory/tribal/newer", Some(&conn))
            .expect("promote")
            .expect("promoted id");
        assert!(promoted.starts_with("compass/promoted-"));

        let ref_path: String = scalar(
            &conn,
            "SELECT memory_path FROM memory_refs",
            rusqlite::params![],
        );
        assert_eq!(ref_path, promoted);
        let val_id: String = scalar(
            &conn,
            "SELECT concept_id FROM memory_validity",
            rusqlite::params![],
        );
        assert_eq!(val_id, promoted);
        let older = get_memory(&bundle, "memory/tribal/older")
            .expect("read older")
            .expect("older exists");
        assert_eq!(
            older.ext_str("memory_superseded_by"),
            Some(promoted.as_str())
        );

        assert!(
            delete_memory(&bundle, &promoted, Some(&conn)).expect("delete promoted"),
            "promoted memory ids are deletable"
        );
        assert!(!bundle.root.join(format!("{promoted}.md")).exists());
    }

    #[test]
    fn disambiguated_doc_id_has_no_double_dash() {
        let bundle = scratch_bundle("doc-id-dash");
        // 60-char slug ends with a hyphen after truncation.
        let title_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa b first";
        let title_b = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa b second";
        let id_a = resolve_doc_concept_id(&bundle, title_a, "guide", None).expect("id a");
        let mut c = Concept::from_text("", id_a.clone());
        c.type_ = "Guide".to_string();
        c.title = Some(title_a.to_string());
        bundle.write_concept(&mut c).expect("write a");
        let id_b = resolve_doc_concept_id(&bundle, title_b, "guide", None).expect("id b");
        assert_ne!(id_a, id_b);
        assert!(!id_b.contains("--"), "unexpected double dash in {id_b}");
    }

    fn add_test_doc(bundle: &Bundle, title: &str, body: &str, doc_type: &str) -> String {
        add_document(
            bundle,
            title,
            body,
            doc_type,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            None,
            None,
            None,
            None,
            "manual",
        )
        .expect("add test doc")
    }

    #[test]
    fn single_token_knowledge_search_ranks_knowledge_namespace_and_reports_count() {
        let _embed_guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let bundle = scratch_bundle("single-tok-kn");
        for i in 0..15 {
            write_memory(
                &bundle,
                &format!("memory/tribal/noise-{i:02}"),
                "rollback rollback rollback",
                "rollback rollback rollback rollback\n",
                &[("memory_tier", ys("tribal"))],
            );
        }
        add_test_doc(
            &bundle,
            "Rollback guide",
            "Always verify rollback steps before rollback execution.",
            "spec",
        );
        let conn = Connection::open_in_memory().expect("mem db");
        let hits = search_knowledge_docs(&conn, &bundle, "rollback", 5).expect("search");
        assert_eq!(
            hits.len(),
            1,
            "memory concepts must not crowd out knowledge/"
        );
        assert_eq!(hits[0].concept_id, "knowledge/spec/rollback-guide");
        assert!(
            hits[0].score >= 3.0,
            "single-token hit score should reflect occurrence count, got {}",
            hits[0].score
        );
    }

    #[test]
    fn lexical_knowledge_search_sorts_direct_and_expanded_hits_by_score() {
        let _embed_guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let bundle = scratch_bundle("lex-exp-sort");
        add_test_doc(&bundle, "Alpha Beta Primary", "alpha beta details", "spec");
        add_test_doc(&bundle, "Alpha Secondary", "beta details", "spec");
        add_test_doc(
            &bundle,
            "Unrelated Neighbor",
            "linked companion doc",
            "spec",
        );

        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);
             INSERT INTO knowledge_edges VALUES \
                 ('knowledge/spec/alpha-beta-primary', 'knowledge/spec/unrelated-neighbor', \
                  'relates-to', 'extracted', 'test', 1.0);",
        )
        .expect("edges");

        let hits = search_knowledge_docs(&conn, &bundle, "alpha beta", 5).expect("search");
        assert_eq!(hits.len(), 3, "{hits:?}");
        assert!(
            hits[0].score >= hits[1].score && hits[1].score >= hits[2].score,
            "hits must be strictly score-descending: {:?}",
            hits.iter()
                .map(|h| (&h.concept_id, h.score))
                .collect::<Vec<_>>()
        );
        assert_eq!(hits[1].concept_id, "knowledge/spec/alpha-secondary");
        assert_eq!(hits[2].concept_id, "knowledge/spec/unrelated-neighbor");
    }

    #[test]
    fn delete_document_removes_rows_before_unlink_and_drops_doc_link_tasks() {
        let bundle = scratch_bundle("del-doc-order");
        let cid_a = add_test_doc(&bundle, "Doc Alpha", "Alpha body.", "spec");
        let cid_b = add_test_doc(&bundle, "Doc Beta", "Beta body.", "spec");

        // Missing knowledge_embeddings table forces a DB delete failure: file must stay intact.
        let broken_conn = Connection::open_in_memory().expect("broken db");
        assert!(delete_document(&bundle, &cid_a, Some(&broken_conn), true).is_err());
        assert!(
            bundle.root.join(format!("{cid_a}.md")).exists(),
            "failed DB delete must not unlink the document file"
        );

        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE knowledge_embeddings (doc_id TEXT, chunk_index INTEGER, model TEXT, \
                 dim INTEGER, vec BLOB, chunk TEXT, embedded_at TEXT);
             CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);
             CREATE TABLE knowledge_doc_refs (doc_id TEXT, ref_type TEXT, ref_value TEXT, \
                 verified INTEGER, sources TEXT);",
        )
        .expect("schema");
        conn.execute(
            "INSERT INTO knowledge_embeddings VALUES (?1, 0, 'hash-256-v1', 1, X'00', '', NULL)",
            rusqlite::params![cid_a],
        )
        .expect("emb");
        conn.execute(
            "INSERT INTO knowledge_edges VALUES (?1, ?2, 'relates-to', 'derived', 't', 1.0)",
            rusqlite::params![cid_a, cid_b],
        )
        .expect("edge");
        conn.execute(
            "INSERT INTO knowledge_doc_refs VALUES (?1, 'file', 'a.rs', 1, '[]')",
            rusqlite::params![cid_a],
        )
        .expect("ref");

        let mut facts = Hash::new();
        facts.insert(ys("members"), Yaml::Array(vec![ys(&cid_a), ys(&cid_b)]));
        let mut task = Concept {
            type_: "Task".into(),
            title: Some("doc-link".into()),
            status: Some("in-progress".into()),
            concept_id: "_tasks/dl-1".into(),
            extensions: vec![
                ("task_kind".into(), ys("doc-link")),
                ("facts".into(), Yaml::Hash(facts)),
            ],
            ..Default::default()
        };
        bundle.write_concept(&mut task).expect("task");
        let marker = bundle.root.join("_tasks/dl-1.claim");
        std::fs::write(&marker, "agent-1").expect("claim marker");

        assert!(delete_document(&bundle, &cid_a, Some(&conn), true).expect("delete"));
        assert!(!bundle.root.join(format!("{cid_a}.md")).exists());
        let emb_left: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM knowledge_embeddings",
            rusqlite::params![],
        );
        let edge_left: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM knowledge_edges",
            rusqlite::params![],
        );
        let ref_left: i64 = scalar(
            &conn,
            "SELECT COUNT(*) FROM knowledge_doc_refs",
            rusqlite::params![],
        );
        assert_eq!((emb_left, edge_left, ref_left), (0, 0, 0));
        let task_after = bundle.read_concept("_tasks/dl-1").expect("task after");
        assert_eq!(task_after.status.as_deref(), Some("dropped"));
        assert!(!marker.exists(), "claim marker should be removed on drop");
    }

    #[test]
    fn dropping_doc_link_tasks_waits_for_the_bundle_lock() {
        let bundle = scratch_bundle("doclink-drop-lock");
        let mut facts = Hash::new();
        facts.insert(ys("members"), Yaml::Array(vec![ys("knowledge/spec/a")]));
        let mut task = Concept {
            type_: "Task".into(),
            title: Some("doc-link".into()),
            concept_id: "_tasks/dl-lock".into(),
            extensions: vec![
                ("task_kind".into(), ys("doc-link")),
                ("facts".into(), Yaml::Hash(facts)),
            ],
            ..Default::default()
        };
        bundle.write_concept(&mut task).expect("task");
        let status = || bundle.read_concept("_tasks/dl-lock").expect("task").status;

        let guard = bundle.lock().expect("hold the lock");
        let bundle_dir = bundle.root.clone();
        let worker = std::thread::spawn(move || {
            let b = Bundle::new(bundle_dir);
            drop_doc_link_tasks_for_member(&b, "knowledge/spec/a")
        });
        // the worker must wait at the lock boundary while the lock is held
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert_eq!(
            status().as_deref(),
            None,
            "task dropped while another writer held the bundle lock"
        );
        drop(guard);
        worker.join().expect("worker").expect("drop under lock");
        assert_eq!(status().as_deref(), Some("dropped"));
        std::fs::remove_dir_all(&bundle.root).ok();
    }

    #[test]
    fn frontmatter_roundtrip_preserves_multiline_empty_arrays_special_scalars_and_okf_version() {
        let mut facts = Hash::new();
        facts.insert(
            ys("previous_draft"),
            ys("# Heading\n\n  indented line\nsecond line\n"),
        );
        facts.insert(ys("empty_list"), Yaml::Array(Vec::new()));
        let original = Concept {
            type_: "Task".into(),
            title: Some("Roundtrip".into()),
            description: Some("line one\nline two".into()),
            tags: vec![
                "0x10".into(),
                "0o17".into(),
                "+5".into(),
                ".inf".into(),
                ".nan".into(),
            ],
            concept_id: "_tasks/rt-1".into(),
            body: "Body text.\n".into(),
            extensions: vec![
                ("okf_version".into(), ys("0.3")),
                ("affects_modules".into(), Yaml::Array(Vec::new())),
                ("facts".into(), Yaml::Hash(facts)),
            ],
            ..Default::default()
        };
        let md = original.to_markdown();
        assert!(md.contains("okf_version: '0.3'"), "md:\n{md}");
        let parsed = Concept::from_text(&md, original.concept_id.clone());
        assert_eq!(
            parsed.type_, "Task",
            "frontmatter must stay parsable:\n{md}"
        );
        assert_eq!(parsed.description.as_deref(), Some("line one\nline two"));
        assert_eq!(parsed.tags, original.tags);
        assert_eq!(parsed.ext_str("okf_version"), Some("0.3"));
        assert_eq!(
            parsed.ext("affects_modules"),
            Some(&Yaml::Array(Vec::new()))
        );
        let Some(Yaml::Hash(parsed_facts)) = parsed.ext("facts") else {
            panic!("facts hash lost:\n{md}");
        };
        assert_eq!(
            parsed_facts.get(&ys("previous_draft")),
            Some(&ys("# Heading\n\n  indented line\nsecond line\n"))
        );
        assert_eq!(
            parsed_facts.get(&ys("empty_list")),
            Some(&Yaml::Array(Vec::new()))
        );
        // Re-serializing preserves okf_version 0.3 as well.
        assert!(parsed.to_markdown().contains("okf_version: '0.3'"));
    }

    #[test]
    fn frontmatter_roundtrip_keeps_trailing_blank_lines_of_a_final_keep_block_scalar() {
        for text in ["a\n\n", "a\n\n\n", "\n", "\n\n"] {
            let original = Concept {
                type_: "Knowledge-Spec".into(),
                title: Some("Trailing blank lines".into()),
                concept_id: "knowledge/spec/trailing".into(),
                body: "Body text.\n".into(),
                extensions: vec![("trailing".into(), ys(text))],
                ..Default::default()
            };
            let md = original.to_markdown();
            assert!(md.contains("trailing: |+\n"), "md:\n{md}");
            let parsed = Concept::from_text(&md, original.concept_id.clone());
            assert_eq!(
                parsed.type_, "Knowledge-Spec",
                "frontmatter must stay parsable:\n{md}"
            );
            assert_eq!(parsed.ext("trailing"), Some(&ys(text)), "md:\n{md}");
            assert_eq!(parsed.body, original.body, "md:\n{md}");
        }
    }

    #[test]
    fn doc_islands_pairs_consecutive_disconnected_components() {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);",
        )
        .expect("schema");
        let id = |name: &str| format!("knowledge/spec/{name}");
        type IslandCase<'a> = (
            &'a str,
            &'a [&'a str],
            &'a [(&'a str, &'a str)],
            Vec<Vec<String>>,
        );
        // (tag, docs, edges inside a cluster, expected units)
        let cases: Vec<IslandCase<'_>> = vec![
            (
                "two-singletons",
                &["a", "b"],
                &[],
                vec![vec![id("a"), id("b")]],
            ),
            (
                "three-singletons",
                &["a", "b", "c"],
                &[],
                vec![vec![id("a"), id("b")], vec![id("a"), id("c")]],
            ),
            (
                "pair-and-singleton",
                &["a", "b", "c"],
                &[("a", "b")],
                vec![vec![id("a"), id("c")]],
            ),
            (
                "two-clusters",
                &["a1", "a2", "a3", "b1", "b2", "b3"],
                &[("a1", "a2"), ("a2", "a3"), ("b1", "b2"), ("b2", "b3")],
                vec![vec![id("a1"), id("b1")]],
            ),
            (
                "one-component",
                &["a", "b", "c"],
                &[("a", "b"), ("b", "c")],
                vec![],
            ),
        ];
        for (tag, docs, edges, expected) in cases {
            let bundle = scratch_bundle(&format!("islands-{tag}"));
            for name in docs {
                add_test_doc(&bundle, name, "body", "spec");
            }
            for (from, to) in edges {
                conn.execute(
                    "INSERT INTO knowledge_edges VALUES (?1, ?2, 'relates-to', 'derived', 't', 1.0)",
                    rusqlite::params![id(from), id(to)],
                )
                .expect("edge");
            }
            let islands = doc_islands(&conn, &bundle);
            assert_eq!(islands, expected, "{tag}");
            assert_eq!(doc_islands(&conn, &bundle), islands, "{tag}: deterministic");
            conn.execute_batch("DELETE FROM knowledge_edges")
                .expect("clear edges");
            std::fs::remove_dir_all(&bundle.root).ok();
        }
    }

    #[test]
    fn subsystems_fact_scopes_communities_to_module_symbols() {
        let conn = compass_conn();
        conn.execute_batch(
            "CREATE TABLE communities (id INTEGER PRIMARY KEY, label TEXT NOT NULL,
                 size INTEGER NOT NULL);
             CREATE TABLE symbol_communities (community_id INTEGER NOT NULL,
                 symbol_id TEXT NOT NULL, structural_degree INTEGER NOT NULL);
             INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'app/mod_a/a.py'), (2, 'ra', 'app/mod_b/b.py');
             INSERT INTO symbols VALUES
                 ('s1', 1, 'hub_a', 'function', 'mod_a.hub_a', 1),
                 ('s2', 2, 'hub_b', 'function', 'mod_b.hub_b', 1);
             INSERT INTO communities VALUES (7, 'core_a', 5), (2, 'global_b', 40);
             INSERT INTO symbol_communities VALUES (7, 's1', 9), (2, 's2', 20);",
        )
        .expect("seed");
        let bundle = scratch_bundle("subsys-scope");
        let concept = generate_compass(&conn, &bundle, "app/mod_a", None).expect("generate");
        assert!(concept.body.contains("core_a"), "{}", concept.body);
        assert!(
            !concept.body.contains("global_b"),
            "other module's community must not leak into Subsystems:\n{}",
            concept.body
        );
    }

    #[test]
    fn flow_template_body_bounds_call_sequence_and_uses_structural_wording() {
        let chain_lines: Vec<String> = (0..45)
            .map(|i| format!("- `step_{i}` (function, app.rs:ra)"))
            .collect();
        let facts = FlowFacts {
            entry: "entry_fn".into(),
            total_steps: 45,
            truncated: true,
            chain_lines,
            leaves: vec!["leaf_fn".into()],
            modules: vec!["ra/app".into()],
            ..Default::default()
        };
        let body = flow_template_body(&facts);
        assert!(body.contains("(+25 more steps omitted)"), "{body}");
        assert!(
            !body.contains("`step_25`"),
            "excess steps must be capped:\n{body}"
        );
        assert!(
            body.contains("node or per-node callee limit"),
            "truncation note should cover per-node callee limit:\n{body}"
        );
        assert!(
            !body.contains("(side effects)"),
            "terminal wording should reflect structural edges, not side effects:\n{body}"
        );
    }

    /// The workflow's resource is the collision-safe coverage key when the
    /// trace resolved one, not the bare entry name.
    #[test]
    fn generate_flow_workflow_keys_by_the_coverage_key() {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, \
              target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES
                 ('entry-a', 1, 'entry', 'function', 'a.entry', 1, 10),
                 ('entry-b', 2, 'entry', 'function', 'b.entry', 1, 10),
                 ('x', 1, 'x', 'function', 'a.x', 12, 15);
             INSERT INTO edges VALUES
                 (1, 'entry-a', 'x', 'x', 'calls', 2, 'exact');",
        )
        .expect("seed");
        let facts = gather_flow_facts(&conn, "entry", Some("entry-a")).expect("facts");
        assert_eq!(facts.coverage_key, "entry#a.rs");
        let bundle = scratch_bundle("flow-workflow-key");
        let cid = generate_flow_workflow(&bundle, "entry", &facts, 5).expect("workflow");
        let concept = bundle.read_concept(&cid).expect("concept");
        assert_eq!(concept.resource.as_deref(), Some("entry#a.rs"));
    }

    #[test]
    fn flow_to_workflow_keys_annotations_by_node_id() {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, \
              target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES
                 ('entry', 1, 'entry', 'function', 'a.entry', 1, 10),
                 ('get_leaf', 1, 'get', 'function', 'a.get', 12, 15),
                 ('get_branch', 2, 'get', 'function', 'b.get', 1, 10),
                 ('x', 2, 'x', 'function', 'b.x', 12, 15),
                 ('y', 2, 'y', 'function', 'b.y', 16, 20);
             INSERT INTO edges VALUES
                 (1, 'entry', 'get_leaf', 'get', 'calls', 2, 'exact'),
                 (2, 'entry', 'get_branch', 'get', 'calls', 3, 'exact'),
                 (3, 'get_branch', 'x', 'x', 'calls', 4, 'exact'),
                 (4, 'get_branch', 'y', 'y', 'calls', 5, 'exact');",
        )
        .expect("seed");
        let facts = gather_flow_facts(&conn, "entry", Some("entry")).expect("facts");
        assert!(
            flow_to_workflow(&facts, 0).is_empty(),
            "max_steps=0 must not emit a truncation pseudo-step"
        );
        let steps = flow_to_workflow(&facts, 20);
        let leaf_step = steps
            .iter()
            .find(|s| s.symbol.as_deref() == Some("get") && s.file.as_deref() == Some("src/a.rs"))
            .expect("leaf get step");
        let branch_step = steps
            .iter()
            .find(|s| s.symbol.as_deref() == Some("get") && s.file.as_deref() == Some("src/b.rs"))
            .expect("branch get step");
        let leaf_desc = leaf_step.description.as_deref().unwrap_or("");
        let branch_desc = branch_step.description.as_deref().unwrap_or("");
        assert!(leaf_desc.contains("terminal"), "leaf: {leaf_desc}");
        assert!(
            !leaf_desc.contains("branches to"),
            "leaf conflated: {leaf_desc}"
        );
        assert!(branch_desc.contains("branches to"), "branch: {branch_desc}");
        assert!(
            !branch_desc.contains("terminal"),
            "branch conflated: {branch_desc}"
        );
    }

    #[test]
    fn workflow_staleness_checks_file_only_steps_and_symbol_file_pairs() {
        let conn = compass_conn();
        conn.execute_batch(
            "INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES ('s1', 2, 'moved_fn', 'function', 'b.moved_fn', 1);",
        )
        .expect("seed");
        let bundle = scratch_bundle("wf-stale");
        let cid = add_workflow(
            &bundle,
            "Deploy Check",
            vec![
                WorkflowStep {
                    name: Some("Config".into()),
                    description: Some("File only".into()),
                    symbol: None,
                    file: Some("config/missing.yaml".into()),
                },
                WorkflowStep {
                    name: Some("Moved".into()),
                    description: Some("Symbol moved to b.rs".into()),
                    symbol: Some("moved_fn".into()),
                    file: Some("src/a.rs".into()),
                },
                WorkflowStep {
                    name: Some("Fresh".into()),
                    description: Some("Symbol in b.rs".into()),
                    symbol: Some("moved_fn".into()),
                    file: Some("src/b.rs".into()),
                },
            ],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .expect("add workflow");
        let report = check_workflow_staleness(&conn, &bundle, &cid)
            .expect("check")
            .expect("report");
        assert_eq!(
            report.stale_count(),
            2,
            "stale steps: {:?}",
            report
                .stale_details
                .iter()
                .map(|d| (&d.step, d.symbol_ok, d.file_ok))
                .collect::<Vec<_>>()
        );
        let cfg = report
            .stale_details
            .iter()
            .find(|d| d.step == "Config")
            .expect("file-only step reported stale");
        assert!(cfg.symbol_ok && !cfg.file_ok);
        let moved = report
            .stale_details
            .iter()
            .find(|d| d.step == "Moved")
            .expect("moved symbol in old file reported stale");
        assert!(!moved.symbol_ok && moved.file_ok);
    }

    #[test]
    fn symbol_in_file_exact_lookup_is_index_driven() {
        let conn = cairn_store::schema::open_initialized(Path::new(":memory:")).expect("store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('f1', 'r1', 'pkg/src/a.rs', 'rust'),
                 ('f2', 'r1', 'pkg/src/b.rs', 'rust');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
                 ('s1', 'f1', 'parse', 'app.mod.Parser.parse', 'method', 1);",
        )
        .expect("seed");
        let plan = |pred: &str, params: &[&dyn rusqlite::ToSql]| -> Vec<String> {
            let mut stmt = conn
                .prepare(&format!(
                    "EXPLAIN QUERY PLAN {SYMBOL_IN_FILE_SELECT}{pred} LIMIT 1"
                ))
                .expect("explain");
            let rows = stmt
                .query_map(params, |r| r.get::<_, String>(3))
                .expect("plan");
            rows.map(|row| row.expect("step")).collect()
        };
        let bare = rusqlite::params!["parse", "parse", "pkg/src/a.rs"];
        let repo = rusqlite::params!["parse", "parse", "r1", "pkg/src/a.rs"];
        for (shape, steps) in [
            (
                "bare",
                plan(&format!("{SYMBOL_IN_FILE_EXACT} AND f.path = ?3"), bare),
            ),
            (
                "repo",
                plan(
                    &format!("{SYMBOL_IN_FILE_EXACT} AND f.repo_id = ?3 AND f.path = ?4"),
                    repo,
                ),
            ),
        ] {
            assert!(
                steps.iter().all(|step| !step.starts_with("SCAN")),
                "{shape}: exact lookup must not scan: {steps:?}"
            );
        }
        // Combining LIKE into the symbol predicate forces a table scan.
        let combined = plan(
            "(s.name = ?1 OR s.qualified_name = ?1 OR s.qualified_name LIKE ?2 ESCAPE '\\' OR s.name = ?3) AND f.path = ?4",
            rusqlite::params!["parse", "%.parse", "parse", "pkg/src/a.rs"],
        );
        assert!(
            combined.iter().any(|step| step.starts_with("SCAN")),
            "combined LIKE plan must scan: {combined:?}"
        );
        // Functional coverage across exact, suffix, and repo-qualified paths.
        assert!(symbol_exists_in_file(&conn, "parse", "pkg/src/a.rs").expect("exact"));
        assert!(symbol_exists_in_file(&conn, "parse()", "r1/pkg/src/a.rs").expect("repo exact"));
        assert!(symbol_exists_in_file(&conn, "Parser.parse", "src/a.rs").expect("suffix"));
        assert!(symbol_exists_in_file(&conn, "mod.Parser.parse", "r1/src/a.rs").expect("repo suf"));
        assert!(!symbol_exists_in_file(&conn, "parse", "pkg/src/b.rs").expect("wrong file"));
        assert!(!symbol_exists_in_file(&conn, "missing", "pkg/src/a.rs").expect("missing sym"));
    }

    #[test]
    fn sync_workflow_rejects_ambiguous_or_substring_entry() {
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, \
              target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES
                 ('r1', 1, 'run', 'function', 'a.run', 1, 10),
                 ('r2', 2, 'run', 'function', 'b.run', 1, 10),
                 ('rp', 1, 'run_parser', 'function', 'a.run_parser', 12, 20),
                 ('h1', 1, 'helper', 'function', 'a.helper', 22, 30);
             INSERT INTO edges VALUES
                 (1, 'r1', 'h1', 'helper', 'calls', 2, 'exact'),
                 (2, 'r2', 'h1', 'helper', 'calls', 2, 'exact'),
                 (3, 'rp', 'h1', 'helper', 'calls', 14, 'exact');",
        )
        .expect("seed");
        let bundle = scratch_bundle("wf-sync-strict");
        let ambig_cid = add_workflow(
            &bundle,
            "Ambiguous Flow",
            vec![WorkflowStep {
                name: Some("Old".into()),
                description: Some("keep".into()),
                symbol: Some("run".into()),
                file: Some("src/a.rs".into()),
            }],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("run"),
        )
        .expect("ambig wf");
        let ambig_res = sync_workflow(&conn, &bundle, &ambig_cid, 10)
            .expect("sync")
            .expect("result");
        assert!(
            ambig_res
                .error
                .as_deref()
                .is_some_and(|e| e.contains("ambiguous")),
            "ambiguous entry must be refused: {:?}",
            ambig_res.error
        );

        let sub_cid = add_workflow(
            &bundle,
            "Substring Flow",
            vec![WorkflowStep {
                name: Some("Old".into()),
                description: Some("keep".into()),
                symbol: Some("run_par".into()),
                file: Some("src/a.rs".into()),
            }],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("run_par"),
        )
        .expect("sub wf");
        let sub_res = sync_workflow(&conn, &bundle, &sub_cid, 10)
            .expect("sync")
            .expect("result");
        assert!(
            sub_res.error.is_some(),
            "substring resource must not match run_parser"
        );

        let raw_facts = gather_flow_facts(&conn, "run", None).expect("ambig facts");
        assert_eq!(
            raw_facts.ambiguous_entry.len(),
            2,
            "FlowFacts must surface ambiguous_entry"
        );

        // Preview mode computes the step delta without mutating the file on disk.
        let ok_cid = add_workflow(
            &bundle,
            "Exact Flow",
            vec![WorkflowStep {
                name: Some("Manual".into()),
                description: Some("keep".into()),
                symbol: Some("run_parser".into()),
                file: Some("src/a.rs".into()),
            }],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some("run_parser"),
        )
        .expect("exact wf");
        let wf_path = bundle.root.join(format!("{ok_cid}.md"));
        let before = std::fs::read_to_string(&wf_path).expect("before");
        let preview = sync_workflow_opts(&conn, &bundle, &ok_cid, 10, false)
            .expect("preview")
            .expect("result");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert_eq!(preview.old_step_count, 1);
        assert_eq!(preview.new_step_count, 2);
        assert_eq!(preview.removed, vec!["Manual".to_string()]);
        assert_eq!(
            std::fs::read_to_string(&wf_path).expect("after preview"),
            before,
            "preview must not write to disk"
        );
    }

    #[test]
    fn semantic_knowledge_search_honors_custom_threshold() {
        let bundle = scratch_bundle("kn-thresh");
        let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
        let cid = add_test_doc(&bundle, "Refund policy", "How does the refund work", "spec");
        let conn = Connection::open_in_memory().expect("mem db");
        conn.execute_batch(
            "CREATE TABLE knowledge_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TEXT, PRIMARY KEY (doc_id, chunk_index, model));",
        )
        .expect("schema");
        let env = semantic_env(None);
        let chunk = "Refund policy How does the refund work";
        let floats: Vec<f32> = crate::tools_search::hash_vec(chunk)
            .iter()
            .map(|v| *v as f32)
            .collect();
        conn.execute(
            "INSERT INTO knowledge_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
            rusqlite::params![
                cid,
                env.model,
                floats.len() as i64,
                crate::tools_search::floats_to_blob(&floats),
                chunk
            ],
        )
        .expect("embedding row");

        let query = "how does it work";
        let low = search_knowledge_docs_with_threshold(&conn, &bundle, query, 10, 0.1)
            .expect("low threshold");
        assert_eq!(low.len(), 1);
        let high = search_knowledge_docs_with_threshold(&conn, &bundle, query, 10, 0.99)
            .expect("high threshold");
        assert!(
            high.is_empty(),
            "threshold 0.99 must filter out lower-similarity hit: {high:?}"
        );
    }

    #[test]
    fn unique_ref_id_varies_and_reflect_skips_unparsable_frontmatter() {
        let id1 = unique_ref_id();
        let id2 = unique_ref_id();
        assert_ne!(id1, id2);
        assert!(
            !id1.ends_with("0006") || !id2.ends_with("0006"),
            "ref id must carry unique suffix, not suffix length: {id1}, {id2}"
        );

        let bundle = scratch_bundle("broken-fm");
        let conn = memory_conn();
        conn.execute("INSERT INTO symbols VALUES ('ok_sym', 'mod.ok_sym')", [])
            .expect("sym");
        let broken_path = bundle.root.join("memory/drafts/broken.md");
        std::fs::create_dir_all(broken_path.parent().expect("parent")).expect("dir");
        let raw = "---\ntitle: [unterminated\n---\n\nSee `ok_sym`.\n";
        std::fs::write(&broken_path, raw).expect("write");

        let summary = reflect_store(&bundle, &conn).expect("reflect");
        assert_eq!(summary.changed, 0);
        assert_eq!(
            std::fs::read_to_string(&broken_path).expect("read"),
            raw,
            "reflect_store must not rewrite unparsable frontmatter"
        );

        let bc = batch_critic(&conn, &bundle).expect("batch critic");
        assert_eq!(bc.tribal, 0);
        assert_eq!(bc.dropped, 0);
        assert_eq!(
            std::fs::read_to_string(&broken_path).expect("read"),
            raw,
            "batch_critic must not rewrite unparsable frontmatter"
        );

        record_references_batch(
            &conn,
            &[
                ("memory/tribal/a".into(), "ctx a".into()),
                ("memory/tribal/b".into(), "ctx b".into()),
            ],
            "sess-1",
        );
        let ref_count: i64 = scalar(
            &conn,
            "SELECT COUNT(DISTINCT id) FROM memory_refs WHERE session_id = 'sess-1'",
            rusqlite::params![],
        );
        assert_eq!(ref_count, 2);
    }

    #[test]
    fn route_query_matches_wiki_compass_knowledge_by_tokens_and_skips_promoted() {
        let _embed_guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let bundle = scratch_bundle("route-tok");
        let conn = compass_conn();
        conn.execute_batch(
            "CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT, session_id TEXT, \
                 referenced_at TEXT, context TEXT);
             CREATE TABLE memory_embeddings (doc_id TEXT, chunk_index INTEGER, model TEXT, \
                 dim INTEGER, vec BLOB, chunk TEXT, embedded_at TEXT);",
        )
        .expect("schema");

        let mut wiki = Concept {
            type_: "Wiki-Article".into(),
            title: Some("Retry Policy Architecture".into()),
            concept_id: "wiki/pages/retry".into(),
            body: "Backoff and retry policy details.\n".into(),
            ..Default::default()
        };
        bundle.write_concept(&mut wiki).expect("wiki");
        let mut promoted_wiki = Concept {
            type_: "Wiki-Feature".into(),
            title: Some("Promoted Retry Note".into()),
            concept_id: "wiki/features/promoted-retry-1a2b3c".into(),
            body: "retry policy promoted memory\n".into(),
            ..Default::default()
        };
        bundle
            .write_concept(&mut promoted_wiki)
            .expect("promoted wiki");

        let mut comp = Concept {
            type_: "Compass".into(),
            title: Some("Build System Guide".into()),
            resource: Some("rust/crates/build".into()),
            tags: vec!["build".into()],
            concept_id: "compass/rust-crates-build".into(),
            body: "# What Does This Module Do?\nBuild pipeline.\n".into(),
            ..Default::default()
        };
        bundle.write_concept(&mut comp).expect("compass");
        let mut promoted_comp = Concept {
            type_: "Compass".into(),
            title: Some("Promoted Build Memory".into()),
            resource: Some("rust/crates/build".into()),
            concept_id: "compass/promoted-build-1a2b3c".into(),
            body: "Promoted memory note.\n".into(),
            ..Default::default()
        };
        bundle
            .write_concept(&mut promoted_comp)
            .expect("promoted comp");

        add_test_doc(
            &bundle,
            "Refund Policy Rule",
            "Customers may request a refund within 30 days.",
            "business-rule",
        );

        let l2 = route_query(&conn, &bundle, "how does the retry backoff work");
        assert!(
            !l2.degraded,
            "L2 wiki route must match by tokens: {:?}",
            l2.results
        );
        assert_eq!(
            l2.results,
            vec![(
                "wiki".into(),
                Yaml::Array(vec![ys("Retry Policy Architecture")])
            )]
        );

        let l3 = route_query(&conn, &bundle, "where do i start with the build system");
        assert!(
            !l3.degraded,
            "L3 compass route must match lowercase tokens: {:?}",
            l3.results
        );
        assert_eq!(
            l3.results,
            vec![(
                "compass".into(),
                Yaml::Array(vec![ys("Build System Guide")])
            )]
        );

        let l5 = route_query(&conn, &bundle, "what is our refund policy rule");
        assert!(
            !l5.degraded,
            "L5 knowledge route must match by tokens: {:?}",
            l5.results
        );
        assert_eq!(
            l5.results,
            vec![(
                "knowledge".into(),
                Yaml::Array(vec![ys("Refund Policy Rule")])
            )]
        );
    }
}
