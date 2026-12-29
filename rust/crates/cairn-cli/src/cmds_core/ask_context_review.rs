//! `cairn context` and `review`.

use super::args::{ContextArgs, ReviewArgs};
use super::shared::{
    command_error, conn_store_workspace, fresh_conn, negative_answer, read_or_exit, refresh_flag,
    refresh_with_banner, remember_error,
};
use crate::cli_paths::db_arg;
use crate::link_update::{self, Event};
use crate::store_paths;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use std::process::ExitCode;

/// Usage-error output: usage block, help hint, blank line, message.
fn click_usage_error(usage: &str, command: &str, message: &str) -> ExitCode {
    eprintln!("Usage: {usage}");
    eprintln!("Try 'cairn {command} --help' for help.");
    eprintln!();
    eprintln!("Error: {message}");
    remember_error(message);
    ExitCode::from(2)
}

/// The indexed `files.path` a context argument names: the exact row, else the
/// shortest path a relative argument is the `/`-tail of, else the longest path
/// that is the `/`-tail of an absolute one.
fn indexed_file_path(conn: &Connection, arg: &str) -> rusqlite::Result<Option<String>> {
    // The index stores `/`-separated paths; a native argument may use `\`.
    let arg = arg.replace('\\', "/");
    let exact: Option<String> = conn
        .query_row(
            "SELECT path FROM files WHERE path = ?1 LIMIT 1",
            [&arg],
            |r| r.get(0),
        )
        .optional()?;
    if exact.is_some() {
        return Ok(exact);
    }
    let relative: Option<String> = conn
        .query_row(
            "SELECT path FROM files WHERE substr(path, -length(?1) - 1) = '/' || ?1 \
             ORDER BY length(path), path LIMIT 1",
            [&arg],
            |r| r.get(0),
        )
        .optional()?;
    if relative.is_some() {
        return Ok(relative);
    }
    conn.query_row(
        "SELECT path FROM files WHERE substr(?1, -length(path) - 1) = '/' || path \
         ORDER BY length(path) DESC, path LIMIT 1",
        [&arg],
        |r| r.get(0),
    )
    .optional()
}

/// context handler: compass + wiki + memory context for a file.
pub(super) fn context(args: ContextArgs) -> ExitCode {
    let store = store_paths::resolve_store(None);
    let db = store.db.to_string_lossy().into_owned();
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let argument = args.file_path.trim().trim_end_matches('/');
    // The store only resolves the argument against the index; an explicit --knowledge stands without one.
    let indexed = match fresh_conn(&db, refresh) {
        Ok(conn) => match indexed_file_path(&conn, argument) {
            Ok(path) => path,
            Err(e) => return command_error(&e.to_string()),
        },
        Err(message) => {
            if args.knowledge.is_none() {
                return command_error(&message);
            }
            None
        }
    };
    let file_path = indexed
        .as_deref()
        .filter(|_| !argument.is_empty())
        .unwrap_or(argument);
    let knowledge = args
        .knowledge
        .clone()
        .unwrap_or_else(|| store.knowledge.to_string_lossy().into_owned());
    let bundle = cairn_query::tools_km::Bundle::new(knowledge);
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
    let mut found = false;
    for cid in bundle.list_concepts(Some("compass/")) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if let Some(resource) = concept.resource.as_deref().filter(|r| !r.is_empty())
            && (file_path.contains(resource) || resource.contains(file_path))
        {
            out.push(format!(
                "\n# Compass: {}\n{}",
                concept.title.unwrap_or_default(),
                concept.body
            ));
            found = true;
            break;
        }
    }
    let seg = Path::new(file_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !seg.is_empty() {
        for concept in bundle.search(&seg, Some(3)).unwrap_or_default() {
            if concept.type_ == "Wiki-Article" || concept.type_ == "Wiki-Feature" {
                out.push(format!(
                    "\n# Wiki: {}\n{}...",
                    concept.title.unwrap_or_default(),
                    concept.body.chars().take(500).collect::<String>()
                ));
                found = true;
                break;
            }
        }
        for concept in bundle.search(&seg, Some(3)).unwrap_or_default() {
            if bundle
                .relativize_id(&concept.concept_id)
                .starts_with("memory/")
            {
                out.push(format!("\n# Memory: {}", concept.title.unwrap_or_default()));
                if let Some(description) = concept.description.as_deref().filter(|d| !d.is_empty())
                {
                    out.push(format!("  {description}"));
                }
                found = true;
                break;
            }
        }
    }
    if !found {
        out.push("(no compass, wiki, or memory context found)".to_string());
        println!("{}", out.join("\n"));
        return negative_answer();
    }
    println!("{}", out.join("\n"));
    ExitCode::SUCCESS
}

/// review handler: diff pack, pre-submit memory guard, or event capture.
pub(super) fn review(args: ReviewArgs) -> ExitCode {
    if let Some(event_path) = &args.capture_event {
        let path = Path::new(event_path);
        if path.is_dir() {
            return click_usage_error(
                "cairn review [OPTIONS]",
                "review",
                &format!(
                    "Invalid value for '--capture-event': Path '{event_path}' is a directory."
                ),
            );
        }
        if !path.exists() {
            return click_usage_error(
                "cairn review [OPTIONS]",
                "review",
                &format!(
                    "Invalid value for '--capture-event': File '{event_path}' does not exist."
                ),
            );
        }
    }
    let given: Vec<&str> = [
        ("--base", args.base.is_some()),
        ("--pre-submit", args.pre_submit),
        ("--capture-event", args.capture_event.is_some()),
    ]
    .into_iter()
    .filter(|(_, present)| *present)
    .map(|(flag, _)| flag)
    .collect();
    if given.len() > 1 {
        return click_usage_error(
            "cairn review [OPTIONS]",
            "review",
            &format!(
                "{} are mutually exclusive; pass exactly one.",
                given.join(", ")
            ),
        );
    }
    if given.is_empty() {
        return click_usage_error(
            "cairn review [OPTIONS]",
            "review",
            "Pass exactly one mode: --base <ref>, --pre-submit, or --capture-event <file>.",
        );
    }
    if args.gate && !args.pre_submit {
        return click_usage_error(
            "cairn review [OPTIONS]",
            "review",
            "--gate requires --pre-submit.",
        );
    }
    if args.capture_event.is_some() {
        return review_capture_event(&args);
    }
    let ws = store_paths::resolve_workspace(None);
    let workspace_str = ws.to_string_lossy().into_owned();
    let db = db_arg(&args.db);
    let mut conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let bundle = cairn_query::tools_km::Bundle::new(crate::cmds_knowledge::knowledge_default_for(
        args.db.as_deref(),
    ));
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let mut refresh_fn = |conn: &mut Connection| refresh_with_banner(conn, &db, refresh);
    if args.pre_submit {
        let result = match cairn_query::review::build_pre_submit(
            &mut conn,
            &workspace_str,
            &bundle,
            args.fuzzy,
            &mut refresh_fn,
        ) {
            Ok(result) => result,
            Err(message) => return command_error(&message),
        };
        match cairn_query::review::render_pre_submit(&result, args.output_format.as_str()) {
            Ok(rendered) => {
                if !rendered.is_empty() {
                    println!("{rendered}");
                }
            }
            Err(message) => return command_error(&message),
        }
        if args.gate {
            if let Some(error) = &result.memories.error {
                return command_error(&format!("pre-submit gate could not read memories: {error}"));
            }
            if cairn_query::review::has_blocking_matches(&result) {
                return negative_answer();
            }
        }
        return ExitCode::SUCCESS;
    }
    let Some(base) = args.base.clone() else {
        return ExitCode::SUCCESS;
    };
    let pack = match cairn_query::review::build_pack(
        &mut conn,
        &workspace_str,
        &bundle,
        &base,
        args.fuzzy,
        &mut refresh_fn,
    ) {
        Ok(pack) => pack,
        Err(message) => return command_error(&message),
    };
    match cairn_query::review::render_pack(&pack, args.output_format.as_str()) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => command_error(&message),
    }
}

/// The `--capture-event` arm: record one resolved-comment event as a memory.
fn review_capture_event(args: &ReviewArgs) -> ExitCode {
    let event_path = args.capture_event.clone().unwrap_or_default();
    let payload_text = match std::fs::read_to_string(Path::new(&event_path)) {
        Ok(text) => text,
        Err(e) => return command_error(&format!("cannot read event file {event_path}: {e}")),
    };
    let payload: Value = match serde_json::from_str(&payload_text) {
        Ok(value) => value,
        Err(e) => return command_error(&format!("cannot read event file {event_path}: {e}")),
    };
    let db = db_arg(&args.db);
    // The store must already exist.
    if !Path::new(&db).is_file() {
        return command_error(&format!("no graph DB at {db} — run `cairn build` first"));
    }
    let bundle = cairn_query::tools_km::Bundle::new(crate::cmds_knowledge::knowledge_default_for(
        args.db.as_deref(),
    ));
    let conn = match cairn_store::schema::open_existing(Path::new(&db)) {
        Ok(conn) => conn,
        Err(e) => return command_error(&format!("cannot open {db}: {e}")),
    };
    match cairn_query::review::capture_review_event(&conn, &bundle, &payload) {
        Err(message) => command_error(&message),
        Ok(outcome) => {
            let path = outcome.path.clone().unwrap_or_default();
            if outcome.recorded
                && cairn_build::embeddings::embed_memory_concepts(
                    &conn,
                    &crate::concept_source::BundleConcepts(&bundle),
                    std::slice::from_ref(&path),
                )
                .is_err()
            {
                eprintln!(
                    "Embedding failed; memories saved without vectors \
                     (run `cairn memory embed` to backfill)."
                );
            }
            if outcome.recorded {
                println!(
                    "Recorded {} '{}' -> {} (tier={})",
                    outcome.type_.unwrap_or_default(),
                    outcome.title.unwrap_or_default(),
                    path,
                    outcome.tier.unwrap_or_default()
                );
            } else if let Some(existing) = outcome.duplicate_of.as_deref() {
                println!("Duplicate of the existing memory '{existing}'; nothing recorded.");
            } else {
                println!("Comment is not resolved; nothing recorded.");
            }
            if outcome.recorded {
                link_update::after(
                    Event::EntrySaved,
                    Path::new(&db),
                    &bundle.root,
                    Path::new(&conn_store_workspace(&db)),
                );
            }
            ExitCode::SUCCESS
        }
    }
}
