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

pub(super) fn story(args: StoryArgs) -> ExitCode {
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
    let knowledge = args.knowledge.clone().unwrap_or_else(|| {
        crate::cmds_knowledge::knowledge_default_for(args.db.as_deref())
            .to_string_lossy()
            .into_owned()
    });
    let bundle = cairn_query::tools_km::Bundle::new(knowledge);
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
    if args.as_json {
        let mut value = flow.to_json();
        if let Some(recorded) = &confirmed {
            value["confirmed"] = serde_json::json!({
                "memory": recorded.memory,
                "confirmations": recorded.confirmations,
                "superseded": recorded.superseded,
                "steps": recorded.steps,
            });
        }
        println!("{}", cairn_query::json_compat::dumps_compact(&value));
    } else {
        println!("{}", flow.to_text());
        if let Some(recorded) = &confirmed {
            println!("{}", recorded.line("story flow"));
        }
    }
    if flow.traced() {
        ExitCode::SUCCESS
    } else {
        negative_answer()
    }
}
