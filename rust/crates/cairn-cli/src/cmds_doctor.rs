//! `cairn doctor`: system health checks.

mod clock;
mod embed_server;
mod environment;
mod fix;
mod store_checks;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::process::ExitCode;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::display;
use crate::json_compat;
use crate::store_paths;

use embed_server::check_embed_server;
use environment::{
    check_agent_files, check_config, check_daemon, check_environment, check_flow_skills,
};
use fix::{apply_doctor_fixes, fix_summary_lines};
use store_checks::{
    check_ann, check_concurrency, check_edge_signals, check_embeddings, check_freshness,
    check_memory_staleness, check_parse_errors, check_schema, check_tool_health,
};

pub use clock::parse_ts;
pub(crate) use environment::knob_source;

const PASS: &str = "PASS";
const WARN: &str = "WARN";
const FAIL: &str = "FAIL";

pub struct DoctorArgs {
    pub db: Option<String>,
    pub as_json: bool,
    pub fix: bool,
}

#[derive(Debug)]
pub(crate) struct CheckResult {
    pub(crate) name: String,
    pub(crate) status: &'static str,
    pub(crate) detail: String,
    pub(crate) hint: Option<String>,
}

fn result(
    name: &str,
    status: &'static str,
    detail: impl Into<String>,
    hint: Option<String>,
) -> CheckResult {
    CheckResult {
        name: name.to_string(),
        status,
        detail: detail.into(),
        hint,
    }
}

impl CheckResult {
    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "status": self.status,
            "detail": self.detail,
            "hint": self.hint,
        })
    }
}

/// Run the health checks; exit 0 on PASS/WARN-only, 1 on any FAIL.
pub fn run(args: DoctorArgs) -> ExitCode {
    let db = args.db.clone().unwrap_or_else(|| {
        store_paths::resolve_store(None)
            .db
            .to_string_lossy()
            .into_owned()
    });
    let mut results = run_doctor(&db);
    let mut actions: Option<Vec<Value>> = None;
    if args.fix {
        actions = Some(apply_doctor_fixes());
        let environment = check_environment(&db);
        if let Some(slot) = results.iter_mut().find(|r| r.name == "environment") {
            *slot = environment;
        }
    }
    if args.as_json {
        let actions_slice = actions.as_deref().unwrap_or(&[]);
        let summary = fix_summary_lines(actions_slice);
        let payload = json!({
            "checks": results.iter().map(CheckResult::to_json).collect::<Vec<_>>(),
            "actions": actions_slice,
            "summary": summary,
        });
        println!("{}", json_compat::dumps(&payload));
    } else {
        for r in &results {
            let (glyph, style) = match r.status {
                PASS => ("✓", display::SUCCESS),
                WARN => ("!", display::WARNING),
                _ => ("✗", display::ERROR),
            };
            println!(
                "{} {}: {}",
                display::paint(style, &format!("{glyph} {}", r.status)),
                display::paint(display::LABEL, &r.name),
                r.detail
            );
            if let Some(hint) = &r.hint {
                display::dim(&format!("      hint: {hint}"));
            }
        }
        if let Some(actions) = &actions {
            println!(
                "{}",
                display::paint(display::LABEL, &format!("fix actions: {}", actions.len()))
            );
            for line in fix_summary_lines(actions) {
                display::dim(&format!("      {line}"));
            }
        }
    }
    if results.iter().any(|r| r.status == FAIL) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub(crate) fn run_doctor(db: &str) -> Vec<CheckResult> {
    let path = Path::new(db);
    if !path.exists() {
        let mut degraded = db_unavailable_results(&format!(
            "store not found at {db} -- run `cairn init` + `cairn build` first"
        ));
        degraded.push(check_environment(db));
        degraded.push(check_agent_files());
        return degraded;
    }
    let conn = match open_store(path) {
        Ok(conn) => conn,
        Err(e) => {
            let mut degraded = db_unavailable_results(&e.to_string());
            degraded.push(check_environment(db));
            degraded.push(check_agent_files());
            return degraded;
        }
    };
    let schema = check_schema(&conn);
    if schema.status == FAIL {
        let mut degraded = db_unavailable_with_schema(schema);
        degraded.push(check_environment(db));
        degraded.push(check_agent_files());
        return degraded;
    }
    let mut results = vec![schema, check_embeddings(&conn), check_ann(&conn)];
    results.extend(check_embed_server(&conn));
    results.push(check_freshness(
        &conn,
        cairn_query::tools_search::telemetry_off(),
    ));
    results.push(check_parse_errors(&conn));
    results.push(check_edge_signals(&conn));
    results.push(check_concurrency(&conn));
    results.push(check_tool_health(&conn));
    results.push(check_memory_staleness(&conn, db));
    results.push(check_config());
    results.push(check_daemon());
    results.push(check_environment(db));
    results.push(check_agent_files());
    results.extend(check_flow_skills());
    results
}

fn open_store(path: &Path) -> rusqlite::Result<Connection> {
    let conn = cairn_store::conn::open_read_only(path)?;
    conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |row| {
        row.get::<_, i64>(0)
    })?;
    Ok(conn)
}

fn db_unavailable_results(error: &str) -> Vec<CheckResult> {
    let msg = format!("cannot open database: {error}");
    db_unavailable_with_schema(result("schema", FAIL, msg, None))
}

fn db_unavailable_with_schema(schema: CheckResult) -> Vec<CheckResult> {
    vec![
        schema,
        result(
            "embeddings",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        result("ann", WARN, "database unavailable (see schema)", None),
        result(
            "embed_server",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        result("freshness", WARN, "database unavailable (see schema)", None),
        result(
            "parse_errors",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        result(
            "edge_signals",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        result(
            "concurrency",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        result(
            "tool_health",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        result(
            "memory_staleness",
            WARN,
            "database unavailable (see schema)",
            None,
        ),
        check_config(),
        check_daemon(),
    ]
}

fn query_i64(conn: &Connection, sql: &str, params: &[&dyn rusqlite::ToSql], fallback: i64) -> i64 {
    conn.query_row(sql, params, |row| row.get::<_, i64>(0))
        .unwrap_or(fallback)
}
