//! Usage metrics gathering and rendering.

use std::collections::{BTreeMap, HashSet};
use std::process::ExitCode;

use cairn_query::textfmt::title_bool;
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::cli_paths::db_arg;
use crate::cmds_doctor;
use crate::display;
use crate::json_compat;

use super::report::value_of;
use super::status::open_readonly_store;

pub struct MetricsArgs {
    pub db: Option<String>,
    pub tool: Option<String>,
    pub as_json: bool,
    pub builds: bool,
    pub quality: bool,
    pub contention: bool,
    pub tasks: bool,
    pub tokens: bool,
    pub unused: bool,
}

pub fn run_metrics(args: MetricsArgs) -> ExitCode {
    if !(args.builds || args.quality || args.contention || args.tasks || args.tokens || args.unused)
    {
        return metrics_default(&args);
    }
    if args.tool.is_some()
        && (args.builds || args.quality || args.contention || args.tasks || args.unused)
    {
        return crate::cmds_core::usage_error(
            "--tool can only be used with the default tool table or --tokens.",
        );
    }
    let db = db_arg(&args.db);
    let conn = match open_readonly_store(&db) {
        Ok(conn) => conn,
        Err(msg) => return crate::cmds_core::command_error(&msg),
    };
    let mut sections: Vec<(&str, Value)> = Vec::new();
    if args.builds {
        sections.push((
            "builds",
            Value::Array(
                gather_builds(&conn)
                    .into_iter()
                    .map(Value::Object)
                    .collect(),
            ),
        ));
    }
    if args.quality {
        sections.push(("quality", gather_quality(&conn)));
    }
    if args.contention {
        sections.push((
            "contention",
            Value::Array(
                gather_contention(&conn)
                    .into_iter()
                    .map(Value::Object)
                    .collect(),
            ),
        ));
    }
    if args.tasks {
        sections.push(("tasks", gather_tasks(&conn)));
    }
    if args.tokens {
        let mut data = crate::dashboard::data::get_tool_tokens(&conn, None);
        if let Some(filter) = args.tool.as_deref()
            && let Some(entries) = data.get_mut("entries").and_then(Value::as_array_mut)
        {
            entries.retain(|row| row.get("tool_name").and_then(Value::as_str) == Some(filter));
        }
        sections.push(("tokens", data));
    }
    if args.unused {
        sections.push(("never_called", json!(gather_never_called(&conn))));
    }
    if args.as_json {
        if sections.len() == 1 {
            println!("{}", json_compat::dumps(&sections[0].1));
        } else {
            let mut obj = Map::new();
            for (key, value) in &sections {
                obj.insert((*key).into(), value.clone());
            }
            println!("{}", json_compat::dumps(&Value::Object(obj)));
        }
        return ExitCode::SUCCESS;
    }
    for (i, (kind, value)) in sections.iter().enumerate() {
        if i > 0 {
            println!();
        }
        match *kind {
            "builds" => render_builds(value.as_array().map(Vec::as_slice).unwrap_or(&[])),
            "quality" => render_quality(value),
            "tasks" => render_tasks(value),
            "tokens" => render_tokens(value),
            "never_called" => render_never_called(value),
            _ => render_contention(value.as_array().map(Vec::as_slice).unwrap_or(&[])),
        }
    }
    ExitCode::SUCCESS
}

fn metrics_default(args: &MetricsArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match open_readonly_store(&db) {
        Ok(conn) => conn,
        Err(msg) => return crate::cmds_core::command_error(&msg),
    };
    let mut sql = String::from(
        "SELECT tool_name, COUNT(*) AS calls, AVG(duration_ms) AS avg_ms, \
         SUM(CASE WHEN status='error' THEN 1 ELSE 0 END) AS errors \
         FROM tool_metrics ",
    );
    if args.tool.is_some() {
        sql.push_str("WHERE tool_name = ? ");
    }
    sql.push_str("GROUP BY tool_name ORDER BY calls DESC");
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(e) => {
            if e.to_string().contains("no such table") {
                if args.as_json {
                    println!("[]");
                } else {
                    display::info("No tool metrics recorded yet.");
                }
                return ExitCode::SUCCESS;
            }
            return crate::cmds_core::command_error(&format!("cannot read tool metrics: {e}"));
        }
    };
    type MetricRow = (String, i64, Option<f64>, i64);
    let rows_res: rusqlite::Result<Vec<MetricRow>> = match &args.tool {
        Some(tool) => stmt
            .query_map([tool.as_str()], metric_row)
            .and_then(|rows| rows.collect()),
        None => stmt
            .query_map([], metric_row)
            .and_then(|rows| rows.collect()),
    };
    let rows = match rows_res {
        Ok(rows) => rows,
        Err(e) => {
            return crate::cmds_core::command_error(&format!("cannot read tool metrics: {e}"));
        }
    };
    if args.as_json {
        let items: Vec<Value> = rows
            .iter()
            .map(|(tool_name, calls, avg_ms, errors)| {
                json!({
                    "tool_name": tool_name,
                    "calls": calls,
                    "avg_ms": avg_ms.map(Value::from).unwrap_or(Value::Null),
                    "errors": errors,
                })
            })
            .collect();
        println!("{}", json_compat::dumps(&Value::Array(items)));
        return ExitCode::SUCCESS;
    }
    if rows.is_empty() {
        display::info("No tool metrics recorded yet.");
        return ExitCode::SUCCESS;
    }
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|(tool_name, calls, avg_ms, errors)| {
            let err_pct = if *calls > 0 {
                *errors as f64 / *calls as f64 * 100.0
            } else {
                0.0
            };
            vec![
                tool_name.clone(),
                crate::cmds_core::fmt_int(*calls),
                format!("{:.1}", avg_ms.unwrap_or(0.0)),
                crate::cmds_core::fmt_int(*errors),
                format!("{err_pct:.1}%"),
            ]
        })
        .collect();
    print_table(
        None,
        &["tool", "calls", "avg ms", "errors", "err %"],
        &table_rows,
    );
    let mut tokens_data = crate::dashboard::data::get_tool_tokens(&conn, None);
    if let Some(filter) = args.tool.as_deref()
        && let Some(entries) = tokens_data.get_mut("entries").and_then(Value::as_array_mut)
    {
        entries.retain(|row| row.get("tool_name").and_then(Value::as_str) == Some(filter));
    }
    if let Some(table) = format_tokens_table(&tokens_data) {
        println!();
        println!("{table}");
    }
    let quality = gather_quality(&conn);
    let has_quality = QUALITY_COUNTS
        .iter()
        .any(|k| quality.get(*k).and_then(Value::as_i64).unwrap_or(0) > 0);
    if has_quality && args.tool.is_none() {
        println!();
        render_quality(&quality);
    }
    ExitCode::SUCCESS
}

fn metric_row(row: &rusqlite::Row) -> rusqlite::Result<(String, i64, Option<f64>, i64)> {
    Ok((
        row.get::<_, String>(0)?,
        row.get::<_, i64>(1)?,
        row.get::<_, Option<f64>>(2)?,
        row.get::<_, i64>(3)?,
    ))
}

const BUILDS_LIMIT: i64 = 20;

fn gather_builds(conn: &Connection) -> Vec<Map<String, Value>> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT kind, started_at, duration_s, repos, files, symbols, edges, \
         resolution_exact, resolution_ambiguous, resolution_unresolved, \
         parse_errors, skipped, workers \
         FROM build_runs ORDER BY started_at DESC LIMIT ?",
    ) else {
        return Vec::new();
    };
    let columns = [
        "kind",
        "started_at",
        "duration_s",
        "repos",
        "files",
        "symbols",
        "edges",
        "resolution_exact",
        "resolution_ambiguous",
        "resolution_unresolved",
        "parse_errors",
        "skipped",
        "workers",
    ];
    stmt.query_map([BUILDS_LIMIT], |row| {
        let mut obj = Map::new();
        for (idx, key) in columns.into_iter().enumerate() {
            obj.insert(key.into(), value_of(row, idx)?);
        }
        Ok(obj)
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

fn gather_never_called(conn: &Connection) -> Vec<String> {
    let called: HashSet<String> = conn
        .prepare("SELECT DISTINCT tool_name FROM tool_metrics WHERE source = 'mcp'")
        .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
        .unwrap_or_default();
    let mut names: Vec<String> = cairn_daemon::tools::catalog()
        .iter()
        .map(|tool| tool.name.to_string())
        .filter(|name| !called.contains(name))
        .collect();
    names.sort();
    names
}

fn count_events(conn: &Connection, name: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM events WHERE name = ?",
        [name],
        |row| row.get::<_, i64>(0),
    )
    .unwrap_or(0)
}

/// Distinct-value counts of `attr_key` across `name` events, first-seen order.
fn attr_counts(conn: &Connection, name: &str, attr_key: &str) -> Map<String, Value> {
    let mut counts = Map::new();
    let Ok(mut stmt) = conn.prepare("SELECT attrs FROM events WHERE name = ?") else {
        return counts;
    };
    let Ok(rows) = stmt.query_map([name], |row| row.get::<_, Option<String>>(0)) else {
        return counts;
    };
    for attrs in rows.flatten().flatten() {
        let Some(value) = attr_value(&attrs, attr_key) else {
            continue;
        };
        let entry = counts.get(&value).and_then(Value::as_i64).unwrap_or(0) + 1;
        counts.insert(value, json!(entry));
    }
    counts
}

fn attr_value(raw: &str, key: &str) -> Option<String> {
    let attrs: Value = serde_json::from_str(raw).ok()?;
    let value = attrs.get(key)?;
    if value.is_null() {
        return None;
    }
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(title_bool(*b).into()),
        _ => None,
    }
}

const QUALITY_COUNTS: [&str; 4] = ["searches", "semantic_total", "empty_results", "truncations"];

/// Answered MCP searches and the empty ones among them.
fn search_outcomes(conn: &Connection) -> (i64, i64) {
    let Ok((searches, oldest)) = conn.query_row(
        "SELECT COUNT(*), MIN(invoked_at) FROM tool_metrics \
         WHERE tool_name = 'search' AND source = 'mcp' AND status = 'ok'",
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<f64>>(1)?)),
    ) else {
        return (0, 0);
    };
    let Some(oldest) = oldest else {
        return (0, 0);
    };
    // Empties older than the oldest retained row belong to pruned searches.
    let Ok(mut stmt) = conn.prepare("SELECT attrs FROM events WHERE name = ? AND ts >= ?") else {
        return (searches, 0);
    };
    let empty = stmt
        .query_map(rusqlite::params!["empty_result", oldest], |row| {
            row.get::<_, Option<String>>(0)
        })
        .map(|rows| {
            rows.flatten()
                .flatten()
                .filter(|attrs| attr_value(attrs, "query_kind").as_deref() == Some("search"))
                .count() as i64
        })
        .unwrap_or(0);
    (searches, empty)
}

pub(crate) fn gather_quality(conn: &Connection) -> Value {
    let (searches, empty_searches) = search_outcomes(conn);
    json!({
        "empty_results": count_events(conn, "empty_result"),
        "empty_by_kind": Value::Object(attr_counts(conn, "empty_result", "query_kind")),
        "searches": searches,
        "empty_searches": empty_searches,
        "semantic_total": count_events(conn, "semantic_backend"),
        "empty_result_rate": if searches > 0 {
            json!(empty_searches as f64 / searches as f64)
        } else {
            Value::Null
        },
        "truncations": count_events(conn, "truncate_result"),
        "truncations_by_tool": Value::Object(attr_counts(conn, "truncate_result", "tool")),
        "backend_mix": Value::Object(attr_counts(conn, "semantic_backend", "backend")),
    })
}

fn gather_contention(conn: &Connection) -> Vec<Map<String, Value>> {
    let Ok(mut stmt) = conn.prepare("SELECT ts, attrs FROM events WHERE name = ? ORDER BY ts ASC")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(["lock_contention"], |row| {
        Ok((value_of(row, 0)?, row.get::<_, Option<String>>(1)?))
    }) else {
        return Vec::new();
    };
    let mut sites: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (ts, attrs) in rows.flatten() {
        let site = attrs
            .as_deref()
            .and_then(|raw| attr_value(raw, "site"))
            .unwrap_or_else(|| "<unknown>".into());
        let entry = sites.entry(site.clone()).or_insert_with(|| {
            let mut obj = Map::new();
            obj.insert("site".into(), json!(site));
            obj.insert("count".into(), json!(0));
            obj
        });
        entry.insert(
            "count".into(),
            json!(entry["count"].as_i64().unwrap_or(0) + 1),
        );
        entry.insert("last_ts".into(), ts);
    }
    let mut out: Vec<Map<String, Value>> = sites.into_values().collect();
    out.sort_by(|a, b| {
        let count = b["count"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&a["count"].as_i64().unwrap_or(0));
        count.then_with(|| {
            a["site"]
                .as_str()
                .unwrap_or("")
                .cmp(b["site"].as_str().unwrap_or(""))
        })
    });
    out
}

fn gather_tasks(conn: &Connection) -> Value {
    json!({
        "total": count_events(conn, "task_lifecycle"),
        "by_event": Value::Object(attr_counts(conn, "task_lifecycle", "event")),
        "by_kind": Value::Object(attr_counts(conn, "task_lifecycle", "task_kind")),
    })
}

pub(super) fn fmt_ts(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::Number(n) => n
            .as_f64()
            .map(epoch_to_display)
            .unwrap_or_else(|| n.to_string()),
        Value::String(s) => match cmds_doctor::parse_ts(s) {
            Some(epoch) => epoch_to_display(epoch),
            None => s.clone(),
        },
        other => other.to_string(),
    }
}

/// `datetime.utcfromtimestamp`-shaped "%Y-%m-%d %H:%M:%S".
pub(super) fn epoch_to_display(epoch: f64) -> String {
    let secs = epoch.floor() as i64;
    let days = secs.div_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    let rem = secs.rem_euclid(86400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-to-civil.
pub(super) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn fmt_dur(value: &Value) -> String {
    value
        .as_f64()
        .map(|v| format!("{v:.1}s"))
        .unwrap_or("—".into())
}

fn fmt_int_opt(value: &Value) -> String {
    value
        .as_i64()
        .map(crate::cmds_core::fmt_int)
        .unwrap_or("—".into())
}

fn fmt_resolution(row: &Value) -> String {
    let obj = row.as_object();
    let parts: Vec<Value> = [
        "resolution_exact",
        "resolution_ambiguous",
        "resolution_unresolved",
    ]
    .iter()
    .map(|key| {
        obj.and_then(|o| o.get(*key))
            .cloned()
            .unwrap_or(Value::Null)
    })
    .collect();
    if parts.iter().all(Value::is_null) {
        return "—".into();
    }
    parts.iter().map(fmt_int_opt).collect::<Vec<_>>().join("/")
}

fn render_builds(rows: &[Value]) {
    if rows.is_empty() {
        display::info("No build runs recorded yet.");
        return;
    }
    let get = |row: &Map<String, Value>, key: &str| row.get(key).cloned().unwrap_or(Value::Null);
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            vec![
                get(row, "kind").as_str().unwrap_or("None").into(),
                fmt_ts(&get(row, "started_at")),
                fmt_dur(&get(row, "duration_s")),
                fmt_int_opt(&get(row, "repos")),
                fmt_int_opt(&get(row, "files")),
                fmt_int_opt(&get(row, "symbols")),
                fmt_int_opt(&get(row, "edges")),
                fmt_resolution(&Value::Object(row.clone())),
                fmt_int_opt(&get(row, "parse_errors")),
                fmt_int_opt(&get(row, "skipped")),
            ]
        })
        .collect();
    print_table(
        Some("Build runs"),
        &[
            "kind",
            "started",
            "dur",
            "repos",
            "files",
            "symbols",
            "edges",
            "resolution",
            "errs",
            "skip",
        ],
        &table_rows,
    );
}

fn sorted_counts(counts: &Map<String, Value>) -> String {
    let mut ordered: Vec<(&String, &Value)> = counts.iter().collect();
    ordered.sort_by(|a, b| {
        b.1.as_i64()
            .unwrap_or(0)
            .cmp(&a.1.as_i64().unwrap_or(0))
            .then_with(|| a.0.cmp(b.0))
    });
    ordered
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.as_i64().unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_quality(data: &Value) {
    let zero = |key: &str| data.get(key).and_then(Value::as_i64).unwrap_or(0);
    if QUALITY_COUNTS.iter().all(|key| zero(key) == 0) {
        display::info("No quality events recorded yet.");
        return;
    }
    let rate = data.get("empty_result_rate").and_then(Value::as_f64);
    let rate_str = match rate {
        Some(rate) => format!("{:.1}%", rate * 100.0),
        None => "n/a".into(),
    };
    println!("Quality signals");
    display::kv(
        "empty results (search)",
        &format!(
            "{} / {} ({rate_str})",
            zero("empty_searches"),
            zero("searches")
        ),
    );
    let by_kind = data.get("empty_by_kind").and_then(Value::as_object);
    if let Some(by_kind) = by_kind
        && !by_kind.is_empty()
    {
        display::kv("empty by kind", &sorted_counts(by_kind));
    }
    display::kv("truncations", &format!("{}", zero("truncations")));
    let mix = data.get("backend_mix").and_then(Value::as_object);
    match mix {
        Some(mix) if !mix.is_empty() => {
            let total: i64 = mix.values().filter_map(Value::as_i64).sum();
            display::kv(
                "backend mix",
                &format!("{total} calls — {}", sorted_counts(mix)),
            );
        }
        _ => display::kv("backend mix", "no semantic calls recorded"),
    }
}

fn render_never_called(value: &Value) {
    let names: Vec<&str> = value
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if names.is_empty() {
        display::info("Every MCP tool has been called.");
        return;
    }
    println!("Never called ({})", names.len());
    for name in names {
        println!("  {name}");
    }
}

fn render_contention(rows: &[Value]) {
    if rows.is_empty() {
        display::info("No lock-contention events recorded.");
        return;
    }
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            vec![
                row.get("site").and_then(Value::as_str).unwrap_or("").into(),
                crate::cmds_core::fmt_int(row.get("count").and_then(Value::as_i64).unwrap_or(0)),
                fmt_ts(row.get("last_ts").unwrap_or(&Value::Null)),
            ]
        })
        .collect();
    print_table(
        Some("Lock contention by site"),
        &["site", "count", "last seen"],
        &table_rows,
    );
}

fn render_tasks(data: &Value) {
    let total = data.get("total").and_then(Value::as_i64).unwrap_or(0);
    if total == 0 {
        display::info("No task-lifecycle events recorded yet.");
        return;
    }
    println!("Task queue lifecycle");
    display::kv("events (total)", &crate::cmds_core::fmt_int(total));
    for (label, key) in [("by event", "by_event"), ("by kind", "by_kind")] {
        match data.get(key).and_then(Value::as_object) {
            Some(counts) if !counts.is_empty() => {
                display::kv(label, &sorted_counts(counts));
            }
            _ => display::kv(label, "none recorded"),
        }
    }
}

/// Render estimated token usage by tool as a formatted table.
fn render_tokens(data: &Value) {
    match format_tokens_table(data) {
        Some(table) => println!("{table}"),
        None => display::info("No token usage recorded yet."),
    }
}

/// Format the token-usage payload as a printable table, or `None` when empty.
pub(super) fn format_tokens_table(data: &Value) -> Option<String> {
    let entries = data.get("entries").and_then(Value::as_array)?;
    if entries.is_empty() {
        return None;
    }
    let mode = data
        .get("token_mode")
        .and_then(Value::as_str)
        .unwrap_or("heuristic");
    let title = format!("Token usage ({mode})");
    let rows: Vec<Vec<String>> = entries
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            let get = |k: &str| row.get(k).cloned().unwrap_or(Value::Null);
            vec![
                get("tool_name").as_str().unwrap_or("—").into(),
                fmt_int_opt(&get("calls")),
                fmt_int_opt(&get("est_req_tokens")),
                fmt_int_opt(&get("est_resp_tokens")),
                fmt_int_opt(&get("total_tokens")),
                fmt_int_opt(&get("mean_tokens")),
                fmt_int_opt(&get("truncated_calls")),
            ]
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    Some(render_table(
        Some(&title),
        &[
            "tool",
            "calls",
            "req tok",
            "resp tok",
            "total tok",
            "mean tok",
            "trunc",
        ],
        &rows,
    ))
}

fn print_table(title: Option<&str>, columns: &[&str], rows: &[Vec<String>]) {
    println!("{}", render_table(title, columns, rows));
}

pub(super) fn render_table(title: Option<&str>, columns: &[&str], rows: &[Vec<String>]) -> String {
    const RIGHT_ALIGNED: [&str; 12] = [
        "count",
        "n",
        "calls",
        "symbols",
        "edges",
        "files",
        "repos",
        "req tok",
        "resp tok",
        "total tok",
        "mean tok",
        "trunc",
    ];
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(idx, col)| {
            let mut width = col.chars().count();
            for row in rows {
                width = width.max(row.get(idx).map(|c| c.chars().count()).unwrap_or(0));
            }
            width
        })
        .collect();
    let total_width: usize = widths.iter().sum::<usize>() + widths.len() * 3 + 1;
    let mut out = String::new();
    if let Some(title) = title {
        let text = format!(" {title} ");
        if text.chars().count() < total_width {
            let pad = total_width - text.chars().count();
            let lead = pad / 2;
            out.push_str(&" ".repeat(lead));
            out.push_str(&text);
            out.push_str(&" ".repeat(pad - lead));
        } else {
            out.push_str(title);
        }
        out.push('\n');
    }
    let border = |left: &str, join: &str, right: &str, fill: char| {
        let mut line = String::from(left);
        for (idx, width) in widths.iter().enumerate() {
            if idx > 0 {
                line.push_str(join);
            }
            line.push_str(&fill.to_string().repeat(width + 2));
        }
        line.push_str(right);
        line
    };
    out.push_str(&border("┏", "┳", "┓", '━'));
    out.push('\n');
    let header: Vec<String> = columns
        .iter()
        .zip(&widths)
        .map(|(col, width)| format!("┃ {:<width$} ", col, width = width))
        .collect();
    out.push_str(&header.join(""));
    out.push_str("┃\n");
    out.push_str(&border("┡", "╇", "┩", '━'));
    out.push('\n');
    for row in rows {
        let cells: Vec<String> = row
            .iter()
            .zip(columns)
            .zip(&widths)
            .map(|((cell, col), width)| {
                let right = RIGHT_ALIGNED.contains(&col.to_lowercase().as_str());
                let cell = cell as &str;
                if right {
                    format!("│ {:>width$} ", cell, width = width)
                } else {
                    format!("│ {:<width$} ", cell, width = width)
                }
            })
            .collect();
        out.push_str(&cells.join(""));
        out.push_str("│\n");
    }
    out.push_str(&border("└", "┴", "┘", '─'));
    out
}
