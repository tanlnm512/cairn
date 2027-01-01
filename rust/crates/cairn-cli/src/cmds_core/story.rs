//! `cairn story`: story text to its entry, traced flow and acceptance-criterion gap report.

use std::io::{IsTerminal, Read};
use std::path::Path;
use std::process::ExitCode;

use super::args::StoryArgs;
use super::shared::{
    command_error, conn_store_workspace, negative_answer, read_or_exit, usage_error,
};
use crate::cli_paths::db_arg;
use crate::display;
use crate::link_update::{self, Event};
use crate::ui;
use cairn_parse::parser_web::language_for_suffix;
use cairn_query::graph::inferred::{concerns_web_code, older_index_note};
use cairn_query::tools_flow::{ConfirmedFlow, StoryFlow};
use rusqlite::Connection;

fn read_stdin() -> Result<String, String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|err| format!("cannot read the story from stdin: {err}"))?;
    Ok(text)
}

fn story_text(args: &StoryArgs) -> Result<String, String> {
    match (args.file.as_deref(), args.story.as_deref()) {
        (Some("-"), _) | (None, Some("-")) => read_stdin(),
        (Some(path), _) => std::fs::read_to_string(path)
            .map_err(|err| format!("cannot read story file {path}: {err}")),
        (None, Some(text)) => Ok(text.to_string()),
        (None, None) if !std::io::stdin().is_terminal() => read_stdin(),
        (None, None) => Err("give the story as an argument, with --file, or on stdin".into()),
    }
}

fn knowledge_path(args: &StoryArgs) -> String {
    args.knowledge.clone().unwrap_or_else(|| {
        crate::cmds_knowledge::knowledge_default_for(args.db.as_deref())
            .to_string_lossy()
            .into_owned()
    })
}

fn note_older_index(conn: &Connection, answers_web_code: impl FnOnce() -> bool) {
    if older_index_note(conn).is_some() && answers_web_code() {
        ui::older_index_hint();
    }
}

fn is_web_file(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|suffix| suffix.to_str())
        .is_some_and(|suffix| language_for_suffix(suffix).is_some())
}

fn story_shows_web_code(flow: &StoryFlow) -> bool {
    // Without its routes an older index can lack the very entry the story asks for.
    if !flow.traced() {
        return true;
    }
    flow.to_json()["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|step| step["file"].as_str())
        .any(is_web_file)
}

fn starts_in_web_code(conn: &Connection, flow: &ConfirmedFlow) -> bool {
    let handlers = flow
        .entry
        .split_once(" -> ")
        .map_or(flow.entry.as_str(), |(_, handlers)| handlers);
    let names: Vec<String> = handlers.split(", ").map(str::to_string).collect();
    concerns_web_code(conn, &names)
}

fn print_story(text: &str) {
    const HEADINGS: [&str; 6] = [
        "Story: ",
        "Entry: ",
        "Other candidates",
        "Steps:",
        "Criteria:",
        "Diagram:",
    ];
    for line in text.split('\n') {
        if HEADINGS.iter().any(|heading| line.starts_with(heading)) {
            println!("{}", ui::heading(line));
        } else {
            println!("{line}");
        }
    }
}

fn print_check(text: &str) {
    for line in text.split('\n') {
        if line.starts_with(' ') {
            println!("{line}");
        } else {
            println!("{}", ui::heading(line));
        }
    }
}

/// `--recheck`: the selected confirmed flows re-run against the current code; exits
/// non-zero when one drifted or broke.
fn recheck(args: &StoryArgs, selector: &str) -> ExitCode {
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let workspace = conn_store_workspace(&db);
    let bundle = cairn_query::tools_km::Bundle::new(knowledge_path(args));
    let flows: Vec<_> = cairn_query::tools_flow::confirmed_flows(&bundle)
        .into_iter()
        .filter(|flow| selector.is_empty() || flow.selected_by(selector))
        .collect();
    if flows.is_empty() && !selector.is_empty() {
        return command_error(&format!(
            "no confirmed flow matches '{selector}'; `cairn story --recheck` lists them all"
        ));
    }
    let mut checks = Vec::new();
    for flow in &flows {
        match cairn_query::tools_flow::recheck(
            &conn,
            Path::new(&workspace),
            &bundle,
            flow,
            args.max_depth,
        ) {
            Ok(check) => checks.push(check),
            Err(err) => return command_error(&err.to_string()),
        }
    }
    note_older_index(&conn, || {
        flows.iter().any(|flow| starts_in_web_code(&conn, flow))
    });
    if args.as_json {
        let flows: Vec<serde_json::Value> = checks.iter().map(|c| c.to_json()).collect();
        println!(
            "{}",
            cairn_query::json_compat::dumps_compact(&serde_json::json!({ "flows": flows }))
        );
    } else if checks.is_empty() {
        println!("No confirmed flows. Confirm one with `cairn story --confirm`.");
    } else {
        for check in &checks {
            print_check(&check.to_text());
        }
    }
    if checks.iter().any(|c| c.drifted()) {
        negative_answer()
    } else {
        ExitCode::SUCCESS
    }
}

pub(super) fn story(args: StoryArgs) -> ExitCode {
    if let Some(selector) = args.recheck.as_deref() {
        let selector = if args.all { "" } else { selector };
        return recheck(&args, selector);
    }
    let text = match story_text(&args) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => return usage_error("the story is empty"),
        Err(message) => return usage_error(&message),
    };
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let workspace = conn_store_workspace(&db);
    let knowledge = knowledge_path(&args);
    let bundle = cairn_query::tools_km::Bundle::new(&knowledge);
    let read_only = display::env_flag("CAIRN_READ_ONLY");
    if args.confirm && read_only {
        return usage_error("--confirm writes the knowledge store; unset CAIRN_READ_ONLY");
    }
    let opts = cairn_query::tools_flow::StoryOptions {
        entry: args.entry.as_deref(),
        entry_id: args.entry_id.as_deref(),
        candidates: args.candidates as usize,
        max_depth: args.max_depth,
        bundle: Some(&bundle),
        cache: !args.no_cache,
        terms: !args.no_terms,
        writable: !read_only,
    };
    let flow = match cairn_query::tools_flow::story_flow(&conn, Path::new(&workspace), &text, &opts)
    {
        Ok(flow) => flow,
        Err(err) => return command_error(&err.to_string()),
    };
    let confirmed = match (args.confirm, flow.traced()) {
        (true, true) => match flow.confirm(&conn, &bundle) {
            Ok(recorded) => Some(recorded),
            Err(err) => return command_error(&err.0),
        },
        _ => None,
    };
    if confirmed.is_some() {
        link_update::after(
            Event::EntrySaved,
            Path::new(&db),
            &bundle.root,
            Path::new(&workspace),
        );
    }
    let skills = confirmed.as_ref().map(|_| {
        crate::agent_install::sync_flow_skills(Path::new(&workspace), &conn, &bundle, None)
    });
    note_older_index(&conn, || story_shows_web_code(&flow));
    if args.as_json {
        let mut value = flow.to_json();
        if let Some(recorded) = &confirmed {
            value["confirmed"] = serde_json::json!({
                "memory": recorded.memory,
                "confirmations": recorded.confirmations,
                "superseded": recorded.superseded,
                "steps": recorded.steps,
                "skills": skills.map(|skills| skills.lines()),
            });
        }
        println!("{}", cairn_query::json_compat::dumps_compact(&value));
    } else {
        print_story(&flow.to_text());
        if let Some(recorded) = &confirmed {
            println!("{}", recorded.line("story flow"));
        }
        if let Some(skills) = &skills {
            skills.print();
        }
    }
    if flow.traced() {
        ExitCode::SUCCESS
    } else {
        negative_answer()
    }
}
