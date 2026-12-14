//! Diagnostic report bundle with path and string scrubbing.

use std::path::Path;
use std::process::ExitCode;

use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::cli_paths::db_arg;
use crate::cli_rows;
use crate::cmds_doctor;
use crate::json_compat;
use crate::targz::write_renamed_with;

use super::metrics::fmt_ts;
use super::upgrade::SYNCED;

pub struct ReportArgs {
    pub db: Option<String>,
    pub as_json: bool,
    pub out: Option<String>,
}

const REPORT_LIMIT: i64 = 20;
const ERROR_EVENTS: [&str; 4] = [
    "ann_fallback",
    "hash_fallback",
    "lock_contention",
    "embed_debt",
];

pub fn run_report(args: ReportArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let bundle = build_report(&db);
    let text = if args.as_json {
        json_compat::dumps(&bundle)
    } else {
        render_report(&bundle)
    };
    println!("{text}");
    if let Some(out_path) = &args.out {
        let body = format!("{text}\n");
        match write_renamed_with(Path::new(out_path), body.as_bytes(), &SYNCED) {
            Ok(()) => eprintln!("wrote report to {out_path}"),
            Err(e) => {
                return crate::cmds_core::command_error(&format!(
                    "could not write --out {out_path}: {e}"
                ));
            }
        }
    }
    ExitCode::SUCCESS
}

fn sqlite_version() -> String {
    Connection::open_in_memory()
        .and_then(|conn| {
            conn.query_row("SELECT sqlite_version()", [], |row| row.get::<_, String>(0))
        })
        .unwrap_or_default()
}

fn build_report(db: &str) -> Value {
    let conn = open_report_conn(db);
    let mut versions = Map::new();
    versions.insert("cairn".into(), json!(env!("CARGO_PKG_VERSION")));
    versions.insert(
        "platform".into(),
        json!(format!(
            "{}-{} (rust)",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
    );
    versions.insert("sqlite".into(), json!(sqlite_version()));
    let user_version = conn
        .as_ref()
        .and_then(|conn| {
            conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .ok()
        })
        .map(Value::from)
        .unwrap_or(Value::Null);
    versions.insert("db_schema_user_version".into(), user_version);
    let versions = scrub_strings(versions);

    let recent_errors = gather_recent_errors(conn.as_ref());
    let resolution = report_resolution(conn.as_ref());
    let doctor: Vec<Value> = cmds_doctor::run_doctor(db)
        .into_iter()
        .map(|r| {
            let mut obj = Map::new();
            obj.insert("name".into(), json!(r.name));
            obj.insert("status".into(), json!(r.status));
            obj.insert("detail".into(), Value::String(scrub(&r.detail)));
            obj.insert(
                "hint".into(),
                r.hint
                    .as_deref()
                    .map(|h| Value::String(scrub(h)))
                    .unwrap_or(Value::Null),
            );
            Value::Object(obj)
        })
        .collect();

    let mut bundle = Map::new();
    bundle.insert("generated_at".into(), json!(now_iso()));
    bundle.insert("versions".into(), Value::Object(versions));
    bundle.insert("doctor".into(), Value::Array(doctor));
    bundle.insert("recent_errors".into(), recent_errors);
    bundle.insert("resolution".into(), resolution);
    bundle.insert("config".into(), Value::Object(report_config()));
    Value::Object(bundle)
}

fn now_iso() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    cairn_build::timefmt::iso_from_epoch(now.as_secs() as i64, now.subsec_micros())
}

fn open_report_conn(db: &str) -> Option<Connection> {
    if !Path::new(db).exists() {
        return None;
    }
    let conn = cairn_store::conn::open_read_only(Path::new(db)).ok()?;
    conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()))
        .ok()?;
    Some(conn)
}

fn gather_recent_errors(conn: Option<&Connection>) -> Value {
    let mut events: Vec<Value> = Vec::new();
    let mut tool_errors: Vec<Value> = Vec::new();
    let Some(conn) = conn else {
        return json!({"events": events, "tool_errors": tool_errors});
    };
    let placeholders = ERROR_EVENTS
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    if let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT ts, name, session_id, attrs FROM events \
         WHERE name IN ({placeholders}) ORDER BY ts DESC LIMIT ?"
    )) {
        let mut params: Vec<&dyn rusqlite::ToSql> = ERROR_EVENTS
            .iter()
            .map(|name| name as &dyn rusqlite::ToSql)
            .collect();
        params.push(&REPORT_LIMIT);
        if let Ok(rows) = stmt.query_map(params.as_slice(), |row| {
            Ok((
                value_of(row, 0)?,
                row.get::<_, String>(1)?,
                value_of(row, 2)?,
                value_of(row, 3)?,
            ))
        }) {
            for (ts, name, session_id, attrs) in rows.flatten() {
                events.push(Value::Object(scrub_strings(
                    [
                        ("ts", ts),
                        ("name", json!(name)),
                        ("session_id", session_id),
                        ("attrs", attrs),
                    ]
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                )));
            }
        }
    }
    let tool_rows = conn.prepare(
        "SELECT tool_name, invoked_at, duration_ms, status, error_message \
         FROM tool_metrics WHERE status = 'error' ORDER BY invoked_at DESC LIMIT ?",
    );
    if let Ok(mut stmt) = tool_rows {
        let rows = stmt.query_map([REPORT_LIMIT], |row| {
            Ok((
                row.get::<_, String>(0)?,
                value_of(row, 1)?,
                value_of(row, 2)?,
                row.get::<_, String>(3)?,
                value_of(row, 4)?,
            ))
        });
        let rows: Vec<_> = rows.into_iter().flatten().flatten().collect();
        for (tool_name, invoked_at, duration_ms, status, error_message) in rows {
            tool_errors.push(Value::Object(scrub_strings(
                [
                    ("tool_name", json!(tool_name)),
                    ("invoked_at", invoked_at),
                    ("duration_ms", duration_ms),
                    ("status", json!(status)),
                    ("error_message", error_message),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            )));
        }
    }
    json!({"events": events, "tool_errors": tool_errors})
}

pub(super) fn value_of(row: &rusqlite::Row, idx: usize) -> rusqlite::Result<Value> {
    Ok(cli_rows::json_value(
        row.get_ref(idx)?,
        cli_rows::BlobEncoding::Bytes,
    ))
}

pub(super) fn report_resolution(conn: Option<&Connection>) -> Value {
    let Some(conn) = conn else {
        return json!({});
    };
    // A store read before its migration ran holds no basis column.
    let has_basis = conn
        .prepare("SELECT resolution_basis FROM edges LIMIT 0")
        .is_ok();
    let name_only = if has_basis {
        "SUM(e.resolution = 'exact' AND e.resolution_basis IN ('same_repo','global'))"
    } else {
        "0"
    };
    let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT f.language AS language, \
                SUM(e.resolution = 'exact') AS exact_n, \
                SUM(e.resolution = 'ambiguous') AS ambiguous_n, \
                SUM(e.resolution = 'unresolved') AS unresolved_n, \
                SUM(e.resolution = 'external') AS external_n, \
                {name_only} AS name_only_n \
         FROM files f \
         LEFT JOIN symbols s ON s.file_id = f.id \
         LEFT JOIN edges e ON e.source_id = s.id \
              AND e.kind IN ('calls','references') \
              AND e.resolution IN ('exact','ambiguous','unresolved','external') \
         GROUP BY f.language ORDER BY f.language"
    )) else {
        return json!({});
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<i64>>(4)?,
            row.get::<_, Option<i64>>(5)?,
        ))
    }) else {
        return json!({});
    };
    let mut obj = Map::new();
    for (language, exact_n, ambiguous_n, unresolved_n, external_n, name_only_n) in rows.flatten() {
        let language = language.unwrap_or_default();
        let exact = exact_n.unwrap_or(0);
        let ambiguous = ambiguous_n.unwrap_or(0);
        let unresolved = unresolved_n.unwrap_or(0);
        let external = external_n.unwrap_or(0);
        let total = exact + ambiguous + unresolved + external;
        obj.insert(
            language,
            json!({
                "exact": exact,
                "exact_name_only": name_only_n.unwrap_or(0),
                "ambiguous": ambiguous,
                "unresolved": unresolved,
                "external": external,
                "total": total,
                "exact_pct": if total > 0 { json!(exact as f64 / total as f64) } else { json!(0.0) },
                "ambiguous_pct": if total > 0 { json!(ambiguous as f64 / total as f64) } else { json!(0.0) },
                "unresolved_pct": if total > 0 { json!(unresolved as f64 / total as f64) } else { json!(0.0) },
                "external_pct": if total > 0 { json!(external as f64 / total as f64) } else { json!(0.0) },
            }),
        );
    }
    Value::Object(obj)
}

fn report_config() -> Map<String, Value> {
    let knob = |name: &str, default: &str| {
        let (value, source) = cmds_doctor::knob_source(name, default);
        Value::String(format!("{value} ({source})"))
    };
    let mut config = Map::new();
    config.insert("workers".into(), knob("CAIRN_WORKERS", "<unset>"));
    config.insert("read_only".into(), knob("CAIRN_READ_ONLY", "<unset>"));
    config.insert("fusion".into(), knob("CAIRN_FUSION", "<unset>"));
    config.insert(
        "ann_backend".into(),
        knob("CAIRN_ANN_BACKEND", "sqlite-vec"),
    );
    config.insert("embed_backend".into(), knob("CAIRN_EMBED_BACKEND", "local"));
    config.insert("telemetry".into(), knob("CAIRN_TELEMETRY", "on"));
    scrub_strings(config)
}

fn scrub_strings(map: Map<String, Value>) -> Map<String, Value> {
    map.into_iter()
        .map(|(key, value)| {
            (
                key,
                match value {
                    Value::String(text) => Value::String(scrub(&text)),
                    other => other,
                },
            )
        })
        .collect()
}

fn scrub(text: &str) -> String {
    redact_paths(&privacy::strip_private_data(text))
}

pub(super) mod privacy {
    //! Secret scrub for report fields.

    use std::sync::OnceLock;

    use regex::Regex;

    struct ExtraRules {
        uri_cred: Regex,
        json_key_secret: Regex,
        json_auth_header: Regex,
    }

    pub fn strip_private_data(text: &str) -> String {
        static RULES: OnceLock<ExtraRules> = OnceLock::new();
        let rules = RULES.get_or_init(|| ExtraRules {
            uri_cred: Regex::new(
                r"(?i)\b(postgres(?:ql)?|mysql|mariadb|rediss?|mongodb(?:\+srv)?|amqps?|https?|ftps?)://[^/@\s:]*:[^/@\s]+@",
            )
            .expect("uri cred regex"),
            json_key_secret: Regex::new(
                r#"(?i)\\?["'][A-Za-z0-9_.-]*(?:api[_-]?key|secret(?:[_-]?key)?|token|password|passwd|pwd|credential|auth)\\?["']\s*:\s*\\?["'][A-Za-z0-9_\-/.+=]{16,}\\?["']"#,
            )
            .expect("json secret regex"),
            json_auth_header: Regex::new(
                r#"(?i)\\?["'](?:proxy-)?authorization\\?["']\s*:\s*\\?["'](?:basic|bearer|digest)\s+[A-Za-z0-9._\-+/=]{4,}\\?["']"#,
            )
            .expect("json auth regex"),
        });
        let result = cairn_query::tools_km::strip_private_data(text);
        let result = rules
            .uri_cred
            .replace_all(&result, "${1}://[REDACTED_SECRET]@");
        let result = rules
            .json_auth_header
            .replace_all(&result, "[REDACTED_SECRET]");
        rules
            .json_key_secret
            .replace_all(&result, "[REDACTED_SECRET]")
            .into_owned()
    }
}

/// Collapse absolute filesystem paths to `[PATH]/<basename>`.
pub(super) fn redact_paths(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let is_path_char =
        |c: char| !c.is_whitespace() && !matches!(c, '"' | '\'' | ';' | ',' | ')' | ']' | '}');
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let posix_start = c == '/'
            && prev.is_none_or(|p| {
                !(p.is_alphanumeric() || p == '_' || p == ':' || p == '/' || p == '.' || p == '-')
            });
        let home_start = c == '~'
            && matches!(chars.get(i + 1), Some('/') | Some('\\'))
            && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_'));
        let drive_start = c.is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some('\\') | Some('/'))
            && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_'));
        let unc_start = c == '\\'
            && chars.get(i + 1) == Some(&'\\')
            && chars.get(i + 2).copied().is_some_and(is_path_char)
            && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_' || p == '\\'));
        let end = if drive_start {
            match_windows_path(&chars, i + 2, is_path_char)
        } else if unc_start {
            match_windows_path(&chars, i + 1, is_path_char)
        } else if home_start {
            match_home_path(&chars, i, is_path_char)
        } else if posix_start {
            match_posix_path(&chars, i, is_path_char)
        } else {
            None
        };
        if let Some(end) = end {
            let matched: String = chars[i..end].iter().collect();
            out.push_str(&redact_match(&matched));
            i = end;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// True when `chars[idx..]` begins a new absolute path rather than a segment continuation.
fn starts_new_path(chars: &[char], idx: usize) -> bool {
    let Some(&c) = chars.get(idx) else {
        return false;
    };
    if c == '/' || (c == '\\' && chars.get(idx + 1) == Some(&'\\')) {
        return true;
    }
    if c == '~' && matches!(chars.get(idx + 1), Some('/') | Some('\\')) {
        return true;
    }
    c.is_ascii_alphabetic()
        && chars.get(idx + 1) == Some(&':')
        && matches!(chars.get(idx + 2), Some('\\') | Some('/'))
}

/// Prose conjunctions and connectors that terminate an unquoted path segment.
fn is_segment_stop_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "and"
            | "or"
            | "in"
            | "at"
            | "to"
            | "for"
            | "from"
            | "with"
            | "of"
            | "on"
            | "by"
            | "is"
            | "was"
            | "are"
            | "not"
            | "but"
            | "then"
            | "else"
            | "vs"
    )
}

/// Index of the next separator when spaces inside a directory name lead directly to one.
fn space_continues_to_sep(
    chars: &[char],
    space_idx: usize,
    is_sep: impl Fn(char) -> bool,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    if chars.get(space_idx) != Some(&' ') {
        return None;
    }
    let mut k = space_idx;
    for _ in 0..3 {
        if chars.get(k) != Some(&' ') {
            return None;
        }
        k += 1;
        if k >= chars.len() || starts_new_path(chars, k) || chars[k] == '-' {
            return None;
        }
        let word_start = k;
        while k < chars.len() && is_path_char(chars[k]) && !is_sep(chars[k]) {
            k += 1;
        }
        if k == word_start {
            return None;
        }
        let word: String = chars[word_start..k].iter().collect();
        if is_segment_stop_word(&word) {
            return None;
        }
        if k < chars.len() && is_sep(chars[k]) {
            return Some(k);
        }
    }
    None
}

/// End index of a `~/...` match starting at `start`.
fn match_home_path(
    chars: &[char],
    start: usize,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    let is_sep = |c: char| c == '/' || c == '\\';
    let mut i = start + 1;
    let mut end = i + 1;
    loop {
        let mut j = i + 1;
        let seg_start = j;
        while j < chars.len() && is_path_char(chars[j]) && !is_sep(chars[j]) {
            j += 1;
        }
        if j == seg_start {
            break;
        }
        end = j;
        if j < chars.len() && is_sep(chars[j]) {
            i = j;
            end = j + 1;
            continue;
        }
        if let Some(next_sep) = space_continues_to_sep(chars, j, is_sep, &is_path_char) {
            i = next_sep;
            end = next_sep + 1;
            continue;
        }
        break;
    }
    (end > start + 2).then_some(end)
}

/// End index of a `/seg/.../tail` match starting at `start`.
fn match_posix_path(
    chars: &[char],
    start: usize,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    let is_sep = |c: char| c == '/';
    let mut i = start;
    let mut segments = 0;
    loop {
        let mut j = i + 1;
        let segment_start = j;
        while j < chars.len() && is_path_char(chars[j]) && !is_sep(chars[j]) {
            j += 1;
        }
        if j == segment_start {
            break;
        }
        if j < chars.len() && is_sep(chars[j]) {
            segments += 1;
            i = j;
            continue;
        }
        if let Some(next_sep) = space_continues_to_sep(chars, j, is_sep, &is_path_char) {
            segments += 1;
            i = next_sep;
            continue;
        }
        break;
    }
    if segments == 0 {
        return None;
    }
    let mut end = i + 1;
    while end < chars.len() && is_path_char(chars[end]) {
        end += 1;
    }
    Some(end)
}

/// Advance past consecutive Windows separators (`\`/`/`), leaving an odd `\` before a quote.
fn consume_windows_seps(chars: &[char], start: usize) -> usize {
    let mut idx = start;
    while idx < chars.len() {
        if chars[idx] == '/' {
            idx += 1;
        } else if chars[idx] == '\\' {
            let run_start = idx;
            while idx < chars.len() && chars[idx] == '\\' {
                idx += 1;
            }
            let run = idx - run_start;
            if matches!(chars.get(idx), Some('"') | Some('\'')) && run % 2 == 1 {
                idx -= 1;
                break;
            }
        } else {
            break;
        }
    }
    idx
}

/// End index of a Windows drive (`C:\...`) or UNC (`\\host\...`) path starting at its separator.
fn match_windows_path(
    chars: &[char],
    sep_start: usize,
    is_path_char: impl Fn(char) -> bool,
) -> Option<usize> {
    let is_sep = |c: char| c == '\\' || c == '/';
    let mut j = consume_windows_seps(chars, sep_start);
    let mut end = j;
    let mut had_segment = false;
    loop {
        let segment_start = j;
        while j < chars.len() && is_path_char(chars[j]) && !is_sep(chars[j]) {
            j += 1;
        }
        if j == segment_start {
            break;
        }
        had_segment = true;
        end = j;
        let after_seps = consume_windows_seps(chars, j);
        if after_seps > j {
            j = after_seps;
            end = after_seps;
            continue;
        }
        if let Some(next_sep) = space_continues_to_sep(chars, j, is_sep, &is_path_char) {
            let after_space_seps = consume_windows_seps(chars, next_sep);
            if after_space_seps > next_sep {
                j = after_space_seps;
                end = after_space_seps;
                continue;
            }
        }
        break;
    }
    had_segment.then_some(end)
}

fn redact_match(matched: &str) -> String {
    // The last split segment is taken verbatim: a trailing slash leaves
    // an empty leaf, collapsing the whole match to bare "[PATH]".
    let leaf = matched.split(['\\', '/']).next_back().unwrap_or("");
    if leaf.is_empty() {
        "[PATH]".into()
    } else {
        format!("[PATH]/{leaf}")
    }
}

fn render_report(bundle: &Value) -> String {
    let mut lines: Vec<String> = vec![
        "cairn report — redacted diagnostic bundle".into(),
        "# Secrets scrubbed via memory.privacy.strip_private_data; absolute paths collapsed to [PATH]/<basename>. Safe to paste into a GitHub issue.".into(),
        format!("generated: {}", bundle["generated_at"].as_str().unwrap_or("")),
        String::new(),
    ];
    let v = &bundle["versions"];
    let field = |key: &str| -> String {
        match &v[key] {
            Value::Null => "None".into(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    };
    lines.push("## Versions".into());
    lines.push(format!("cairn: {}", field("cairn")));
    lines.push(format!("platform: {}", field("platform")));
    lines.push(format!("sqlite: {}", field("sqlite")));
    lines.push(format!(
        "db_schema_user_version: {}",
        field("db_schema_user_version")
    ));
    lines.push(String::new());
    lines.push("## Doctor".into());
    for r in bundle["doctor"].as_array().unwrap_or(&Vec::new()) {
        lines.push(format!(
            "{:<4} {}: {}",
            r["status"].as_str().unwrap_or(""),
            r["name"].as_str().unwrap_or(""),
            r["detail"].as_str().unwrap_or("")
        ));
        if r["hint"].is_string() {
            lines.push(format!("      hint: {}", r["hint"].as_str().unwrap_or("")));
        }
    }
    lines.push(String::new());
    let re_ = &bundle["recent_errors"];
    let events = re_["events"].as_array().cloned().unwrap_or_default();
    lines.push(format!("## Recent error events ({})", events.len()));
    if events.is_empty() {
        lines.push("  none".into());
    } else {
        for e in &events {
            let attrs = e["attrs"].as_str().unwrap_or("");
            lines.push(format!(
                "  {} {} {attrs}",
                fmt_ts(&e["ts"]),
                e["name"].as_str().unwrap_or("")
            ));
        }
    }
    lines.push(String::new());
    let tool_errors = re_["tool_errors"].as_array().cloned().unwrap_or_default();
    lines.push(format!("## Recent tool errors ({})", tool_errors.len()));
    if tool_errors.is_empty() {
        lines.push("  none".into());
    } else {
        for t in &tool_errors {
            let msg = t["error_message"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("(no error message recorded)");
            lines.push(format!(
                "  {} {} {msg}",
                fmt_ts(&t["invoked_at"]),
                t["tool_name"].as_str().unwrap_or("")
            ));
        }
    }
    lines.push(String::new());
    lines.push("## Resolution".into());
    if let Some(resolution) = bundle["resolution"].as_object()
        && !resolution.is_empty()
    {
        for (language, counts) in resolution {
            let pct = |key: &str| format!("{:.1}%", counts[key].as_f64().unwrap_or(0.0) * 100.0);
            let name_only = match counts["exact_name_only"].as_i64() {
                Some(n) if n > 0 => format!(", {n} by name only"),
                _ => String::new(),
            };
            lines.push(format!(
                "{}: {} exact ({}{name_only}), {} ambiguous ({}), {} unresolved ({})",
                language,
                counts["exact"],
                pct("exact_pct"),
                counts["ambiguous"],
                pct("ambiguous_pct"),
                counts["unresolved"],
                pct("unresolved_pct"),
            ));
        }
    } else {
        lines.push("  none".into());
    }
    lines.push(String::new());
    lines.push("## Config".into());
    if let Some(config) = bundle["config"].as_object() {
        for (key, value) in config {
            let rendered = match value {
                Value::Null => "None".into(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            lines.push(format!("{key}: {rendered}"));
        }
    }
    lines.join("\n")
}
