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
use crate::ui::{self, Mark};

use embed_server::check_embed_server;
use environment::{
    check_agent_files, check_config, check_daemon, check_environment, check_flow_skills,
};
use fix::{apply_doctor_fixes, fix_summary_lines};
use store_checks::{
    check_concurrency, check_edge_signals, check_embeddings, check_freshness,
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
    wording: Vec<(&'static str, &'static str)>,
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
        wording: Vec::new(),
    }
}

impl CheckResult {
    /// Word `written` of the detail after `count` in the text form; `--json` keeps the detail.
    fn counted<N: PartialEq + From<u8>>(
        mut self,
        count: N,
        written: &'static str,
        one: &'static str,
        many: &'static str,
    ) -> Self {
        self.wording.push((written, ui::plural(count, one, many)));
        self
    }

    fn shown_detail(&self) -> String {
        self.wording
            .iter()
            .fold(self.detail.clone(), |text, (written, worded)| {
                text.replacen(written, worded, 1)
            })
    }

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
        print_checks(&results, actions.as_deref());
    }
    if results.iter().any(|r| r.status == FAIL) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn print_checks(results: &[CheckResult], actions: Option<&[Value]>) {
    let width = display::layout_width();
    for r in results {
        let (mark, style) = match r.status {
            PASS => (Mark::Ok, display::SUCCESS),
            WARN => (Mark::Warn, display::WARNING),
            _ => (Mark::Fail, display::ERROR),
        };
        let word = display::paint(style, r.status);
        let line = format!("{word} {}: {}", r.name, r.shown_detail());
        println!("{}", ui::status(mark, &line, width).join("\n"));
        if let Some(hint) = &r.hint {
            let prefix = display::paint(display::HINT, "hint:");
            let line = format!("  {prefix} {hint}");
            println!("{}", ui::wrap(&line, 2, width).join("\n"));
        }
    }
    if let Some(actions) = actions {
        let title = format!("fix actions: {}", actions.len());
        println!("{}", ui::heading(&title));
        for line in fix_summary_lines(actions) {
            println!("  {line}");
        }
    }
}

pub(crate) fn run_doctor(db: &str) -> Vec<CheckResult> {
    let path = Path::new(db);
    if !path.exists() {
        let mut degraded = db_unavailable_results(&format!(
            "store not found at {db} -- run `cairn init` + `cairn index` first"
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
    let mut results = vec![schema, check_embeddings(&conn)];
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
