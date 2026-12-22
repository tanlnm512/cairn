//! `cairn term`: the workspace's business terms.

use std::process::ExitCode;

use cairn_query::json_compat::dumps_compact;
use cairn_query::tools_flow::{self, Term};
use serde_json::{Value, json};

use super::args::TermGroup;
use super::helpers::{cli_err, memory_bundle, open_db_reader};
use crate::display::env_flag;

pub(super) fn run_term(group: TermGroup) -> ExitCode {
    match group {
        TermGroup::Add {
            name,
            code,
            aliases,
            meaning,
            db,
            knowledge,
        } => {
            let term = Term {
                title: name.trim().to_string(),
                meaning,
                aliases,
                code: code.trim().to_string(),
            };
            add(&term, db.as_deref(), knowledge.as_deref())
        }
        TermGroup::List {
            as_json,
            db,
            knowledge,
        } => list(as_json, db.as_deref(), knowledge.as_deref()),
        TermGroup::Remove {
            name,
            db,
            knowledge,
        } => remove(&name, db.as_deref(), knowledge.as_deref()),
    }
}

fn refuse_read_only() -> Option<ExitCode> {
    env_flag("CAIRN_READ_ONLY")
        .then(|| cli_err("terms are written to the knowledge store; unset CAIRN_READ_ONLY"))
}

fn add(term: &Term, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    if let Some(code) = refuse_read_only() {
        return code;
    }
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    match tools_flow::add_term(&conn, &memory_bundle(knowledge, db), term) {
        Ok(warnings) => {
            println!("Added term: {}", line(term));
            for warning in warnings {
                eprintln!("Warning: {warning}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => cli_err(&err.0),
    }
}

fn list(as_json: bool, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let terms = tools_flow::terms(&memory_bundle(knowledge, db));
    if as_json {
        let terms: Vec<Value> = terms.iter().map(Term::to_json).collect();
        println!("{}", dumps_compact(&json!({ "terms": terms })));
    } else if terms.is_empty() {
        println!("No terms. Add one with `cairn term add <name> --code <word>`.");
    } else {
        for term in &terms {
            println!("{}", line(term));
        }
    }
    ExitCode::SUCCESS
}

fn remove(name: &str, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    if let Some(code) = refuse_read_only() {
        return code;
    }
    match tools_flow::remove_term(&memory_bundle(knowledge, db), name) {
        Ok(true) => {
            println!("Removed term: {name}");
            ExitCode::SUCCESS
        }
        Ok(false) => cli_err(&format!("no term named '{name}'")),
        Err(err) => cli_err(&err.0),
    }
}

fn line(term: &Term) -> String {
    let mut out = format!("{} = {}", term.title, term.code);
    if !term.aliases.is_empty() {
        out.push_str(&format!("  (also: {})", term.aliases.join(", ")));
    }
    if let Some(meaning) = &term.meaning {
        out.push_str(&format!("  {meaning}"));
    }
    out
}
