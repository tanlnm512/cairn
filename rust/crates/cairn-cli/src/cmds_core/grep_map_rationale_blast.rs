//! `cairn grep`, `map`, `rationale` and `blast`.

use super::args::{BlastArgs, BlastFormat, GrepArgs, MapArgs, RationaleArgs};
use super::init_config::load_config;
use super::shared::{
    UNSYNCED, command_error, fresh_or_exit, read_or_exit, refresh_flag, refresh_with_banner,
    usage_error,
};
use crate::cli_paths::db_arg;
use crate::json_compat;
use crate::store_paths;
use crate::targz::write_renamed_with;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::path::Path;
use std::process::ExitCode;

/// grep handler.
pub(super) fn grep(args: GrepArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let workspace = store_paths::resolve_workspace(None);
    let workspace_str = workspace.to_string_lossy().into_owned();
    let payload = match cairn_query::grep::graph_grep(
        &conn,
        &args.pattern,
        args.ignore_case,
        args.fixed,
        &args.path_prefix,
        args.max_hits,
        &|repo, stored| cairn_build::scanner::resolve_file_path(&workspace_str, repo, stored),
    ) {
        Ok(payload) => payload,
        // Only a bad pattern is a usage error; a failing scan is a command error.
        Err(message) => {
            return if message.starts_with("invalid pattern") {
                usage_error(&message)
            } else {
                command_error(&message)
            };
        }
    };
    if args.as_json {
        println!("{}", json_compat::dumps(&payload));
        return ExitCode::SUCCESS;
    }
    println!("{}", grep_text(&payload));
    ExitCode::SUCCESS
}

fn grep_text(payload: &Value) -> String {
    let mut lines = vec![format!(
        "searched files: {}",
        payload["searched_files"].as_i64().unwrap_or(0)
    )];
    let unreadable = payload["unreadable_files"].as_i64().unwrap_or(0);
    if unreadable > 0 {
        lines.push(format!("unreadable files: {unreadable}"));
    }
    for group in payload["groups"].as_array().unwrap_or(&Vec::new()) {
        let name = group["qualified_name"].as_str().unwrap_or("<file>");
        lines.push(format!(
            "{}:{} {} (in-degree {})",
            group["repo"].as_str().unwrap_or_default(),
            group["path"].as_str().unwrap_or_default(),
            name,
            group["incoming"].as_i64().unwrap_or(0)
        ));
        for hit in group["hits"].as_array().unwrap_or(&Vec::new()) {
            lines.push(format!(
                "  {}:{} {}",
                hit["line"].as_i64().unwrap_or(0),
                hit["column"].as_i64().unwrap_or(0),
                hit["text"].as_str().unwrap_or_default()
            ));
        }
    }
    lines.push(format!(
        "dropped hits: {}",
        payload["dropped_hits"].as_i64().unwrap_or(0)
    ));
    lines.push(format!(
        "dropped groups: {}",
        payload["dropped_groups"].as_i64().unwrap_or(0)
    ));
    if payload["truncated"].as_bool().unwrap_or(false) {
        lines.push("scan stopped at the hit cap; dropped counts are lower bounds".to_string());
    }
    lines.join("\n")
}

/// map handler.
pub(super) fn map(args: MapArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let conn = match fresh_or_exit(&db, refresh) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let payload = match cairn_query::tools_repo::repo_map_payload(
        &conn,
        args.max_clusters,
        args.max_hubs,
        args.max_hotspots,
    ) {
        Ok(payload) => payload,
        Err(e) => return command_error(&e.to_string()),
    };
    if args.as_json {
        println!("{}", json_compat::dumps(&payload));
        return ExitCode::SUCCESS;
    }
    println!("{}", map_text(&payload));
    ExitCode::SUCCESS
}

fn map_text(payload: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    for scope in payload["repos"].as_array().unwrap_or(&Vec::new()) {
        lines.push(format!(
            "Repository {}",
            scope["repo"].as_str().unwrap_or_default()
        ));
        for cluster in scope["clusters"].as_array().unwrap_or(&Vec::new()) {
            lines.push(format!(
                "  {}: {} files, {} symbols, {} edges",
                cluster["path"].as_str().unwrap_or_default(),
                cluster["files"].as_i64().unwrap_or(0),
                cluster["symbols"].as_i64().unwrap_or(0),
                cluster["edges"].as_i64().unwrap_or(0),
            ));
            for hub in cluster["hubs"].as_array().unwrap_or(&Vec::new()) {
                lines.push(format!(
                    "    hub {} ({}, in-degree {})",
                    hub["qualified_name"].as_str().unwrap_or_default(),
                    hub["path"].as_str().unwrap_or_default(),
                    hub["incoming"].as_i64().unwrap_or(0),
                ));
            }
            lines.push(format!(
                "    dropped hubs: {}",
                cluster["dropped_hubs"].as_i64().unwrap_or(0)
            ));
        }
        lines.push(format!(
            "  dropped clusters: {}",
            scope["dropped_clusters"].as_i64().unwrap_or(0)
        ));
    }
    lines.push("Workspace hotspots".to_string());
    for hotspot in payload["hotspots"].as_array().unwrap_or(&Vec::new()) {
        lines.push(format!(
            "  {}:{} {} (in-degree {})",
            hotspot["repo"].as_str().unwrap_or_default(),
            hotspot["path"].as_str().unwrap_or_default(),
            hotspot["qualified_name"].as_str().unwrap_or_default(),
            hotspot["incoming"].as_i64().unwrap_or(0),
        ));
    }
    lines.push(format!(
        "  dropped hotspots: {}",
        payload["dropped_hotspots"].as_i64().unwrap_or(0)
    ));
    lines.join("\n")
}

/// rationale handler.
pub(super) fn rationale(args: RationaleArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let records =
        match rationale_collect(&conn, args.symbol.as_deref(), args.file_pattern.as_deref()) {
            Ok(records) => records,
            Err(e) => return command_error(&e.to_string()),
        };
    if args.as_json {
        println!("{}", json_compat::dumps(&Value::Array(records)));
        return ExitCode::SUCCESS;
    }
    if records.is_empty() {
        println!("No rationale records found.");
        return ExitCode::SUCCESS;
    }
    let text = records
        .iter()
        .map(|r| {
            format!(
                "{}:{} [{}] {}",
                r["path"].as_str().unwrap_or_default(),
                r["line"].as_i64().unwrap_or(0),
                r["kind"].as_str().unwrap_or_default(),
                r["text"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    println!("{text}");
    ExitCode::SUCCESS
}

#[derive(Clone)]
struct RationaleRecord {
    file_id: String,
    symbol_id: Option<String>,
    line: i64,
    kind: String,
    text: String,
    path: Option<String>,
}

impl RationaleRecord {
    fn json(&self) -> Value {
        let mut map = Map::new();
        map.insert("file_id".into(), Value::from(self.file_id.clone()));
        map.insert(
            "symbol_id".into(),
            self.symbol_id
                .clone()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );
        map.insert("line".into(), Value::from(self.line));
        map.insert("kind".into(), Value::from(self.kind.clone()));
        map.insert("text".into(), Value::from(self.text.clone()));
        map.insert(
            "path".into(),
            self.path.clone().map(Value::from).unwrap_or(Value::Null),
        );
        Value::Object(map)
    }
}

/// Rationale rows joined to their file path under `where` (over `rationale r`, `files f`), ordered by (path, line, kind, text).
fn rationale_rows(
    conn: &Connection,
    where_clause: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<RationaleRecord>, String> {
    let sql = format!(
        "SELECT r.file_id, r.symbol_id, r.line, r.kind, r.text, f.path \
         FROM rationale r JOIN files f ON f.id = r.file_id {where_clause} \
         ORDER BY f.path, r.line, r.kind, r.text"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mapped = stmt
        .query_map(params, |r| {
            let mut record = rationale_row(r)?;
            record.path = Some(r.get(5)?);
            Ok(record)
        })
        .map_err(|e| e.to_string())?;
    mapped.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Case-insensitive file-path substring, the `--file` filter shared by every branch.
const FILE_PATTERN_CLAUSE: &str = "instr(lower(f.path), lower(?)) > 0";

/// Symbol-id chunks per `IN (...)` list, under SQLite's bound-parameter limit.
const RATIONALE_ID_CHUNK: usize = 400;

fn rationale_collect(
    conn: &Connection,
    symbol: Option<&str>,
    file_pattern: Option<&str>,
) -> Result<Vec<Value>, String> {
    let mut records: Vec<RationaleRecord> = Vec::new();
    match symbol {
        Some(symbol) => {
            let symbol_ids: Vec<String> = cairn_query::graph::resolve_pattern_symbols(conn, symbol)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|row| row.id)
                .collect();
            for chunk in symbol_ids.chunks(RATIONALE_ID_CHUNK) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let mut clause = format!("r.symbol_id IN ({placeholders})");
                let mut params: Vec<&dyn rusqlite::ToSql> =
                    chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
                if let Some(pattern) = file_pattern.as_ref() {
                    clause.push_str(" AND ");
                    clause.push_str(FILE_PATTERN_CLAUSE);
                    params.push(pattern);
                }
                records.extend(rationale_rows(conn, &format!("WHERE {clause}"), &params)?);
            }
        }
        None => match file_pattern {
            Some(pattern) => {
                records =
                    rationale_rows(conn, &format!("WHERE {FILE_PATTERN_CLAUSE}"), &[&pattern])?
            }
            None => records = rationale_rows(conn, "", &[])?,
        },
    }
    // Chunked symbol lookups arrive in id order; the contract is file then line.
    records.sort_by(|a, b| {
        a.path
            .as_deref()
            .unwrap_or("")
            .cmp(b.path.as_deref().unwrap_or(""))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.text.cmp(&b.text))
    });
    Ok(records.iter().map(RationaleRecord::json).collect())
}

fn rationale_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RationaleRecord> {
    Ok(RationaleRecord {
        file_id: r.get(0)?,
        symbol_id: r.get(1)?,
        line: r.get(2)?,
        kind: r.get(3)?,
        text: r.get(4)?,
        path: None,
    })
}

/// blast handler.
pub(super) fn blast(args: BlastArgs) -> ExitCode {
    let db = db_arg(&args.db);
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let ws = store_paths::resolve_workspace(None);
    let config = load_config(ws.clone());
    let registry = cairn_query::graph::merged_registry(&config.taint_sources, &config.taint_sinks);
    let mut conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let workspace_str = ws.to_string_lossy().into_owned();
    let mut refresh_fn = |conn: &mut Connection| refresh_with_banner(conn, &db, refresh);
    let result = match cairn_query::blast::compute_blast(
        &mut conn,
        &workspace_str,
        args.base.as_deref(),
        args.fuzzy,
        500,
        &registry,
        &mut refresh_fn,
    ) {
        Ok(result) => result,
        Err(message) => return command_error(&message),
    };
    let rendered = if matches!(args.output_format, BlastFormat::Json) {
        json_compat::dumps_sorted(&result.to_json())
    } else {
        let mut rendered = cairn_query::blast::render_blast(&result, args.output_format.as_str())
            .unwrap_or_default();
        if matches!(
            args.output_format,
            BlastFormat::Text | BlastFormat::Markdown
        ) {
            let warning = cairn_query::blast::taint_warning(&result.taint_paths);
            if !warning.is_empty() {
                rendered = format!("{rendered}\n{warning}\n");
            }
        }
        rendered
    };
    // A diagram stays pure on stdout: its taint warning is a stderr notice instead.
    if matches!(args.output_format, BlastFormat::Mermaid) {
        let warning = cairn_query::blast::taint_warning(&result.taint_paths);
        if !warning.is_empty() {
            eprintln!("{warning}");
        }
    }
    match &args.output {
        None => println!("{rendered}"),
        Some(path) => {
            if let Err(e) = write_renamed_with(Path::new(path), rendered.as_bytes(), &UNSYNCED) {
                return command_error(&format!("cannot write {path}: {e}"));
            }
        }
    }
    ExitCode::SUCCESS
}
