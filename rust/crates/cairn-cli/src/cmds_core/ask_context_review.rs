//! `cairn context`.

use super::args::ContextArgs;
use super::graph_read::headed;
use super::shared::{
    command_error, conn_store_workspace, fresh_conn, negative_answer, refresh_flag,
};
use crate::link_update;
use crate::store_paths;
use crate::ui;
use cairn_query::entry_links::read::{
    CodeEntry, SHOWN_ENTRIES, entries_for_file, knowledge_section,
};
use cairn_query::entry_links::update::Built;
use cairn_query::tools_km::{Bundle, Concept, is_leftover, iso_utc_micros, memory_is_current};
use cairn_store::schema::link_state;
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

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

pub(super) fn context(args: ContextArgs) -> ExitCode {
    let store = store_paths::resolve_store(None);
    let db = store.db.to_string_lossy().into_owned();
    let refresh = refresh_flag(args.refresh, args.no_refresh);
    let argument = args.file_path.trim().trim_end_matches('/');
    // The store only resolves the argument against the index; an explicit --knowledge stands without one.
    let (conn, indexed) = match fresh_conn(&db, refresh) {
        Ok(conn) => match indexed_file_path(&conn, argument) {
            Ok(path) => (Some(conn), path),
            Err(e) => return command_error(&e.to_string()),
        },
        Err(message) => {
            if args.knowledge.is_none() {
                return command_error(&message);
            }
            (None, None)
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
    let bundle = Bundle::new(&knowledge);
    let parts: Vec<&str> = file_path.split('/').filter(|p| !p.is_empty()).collect();
    let module_guess = if parts.len() >= 4 {
        parts[..4].join("/")
    } else {
        file_path.to_string()
    };
    let mut out = vec![
        ui::heading(&format!("Context for {file_path}")),
        format!("  inferred module: {module_guess}"),
    ];
    let entries = conn.map_or_else(Vec::new, |conn| {
        linked_entries(&conn, &db, &bundle, file_path)
    });
    if !entries.is_empty() {
        out.push(format!("\n{}", headed(&knowledge_section(&entries, false))));
    }
    let memory = stem_memory(&bundle, file_path, &entries);
    let found = !entries.is_empty() || memory.is_some();
    if let Some((id, memory)) = memory {
        let title = memory.title.filter(|title| !title.is_empty()).unwrap_or(id);
        out.push(format!("\n{}", ui::heading(&format!("Memory: {title}"))));
        if let Some(description) = memory.description.as_deref().filter(|d| !d.is_empty()) {
            out.push(format!("  {description}"));
        }
    }
    if !found {
        out.push("(no linked knowledge or memory found)".to_string());
    }
    println!("{}", out.join("\n"));
    if found {
        ExitCode::SUCCESS
    } else {
        negative_answer()
    }
}

/// The entries `impact` would list under "Knowledge" for this file.
fn linked_entries(conn: &Connection, db: &str, bundle: &Bundle, file_path: &str) -> Vec<CodeEntry> {
    // Only a store without link state needs `ready`, which opens the store a second time.
    if !matches!(link_state(conn), Ok(Some(_)))
        && let Built::Failed(why) = link_update::ready(
            Path::new(db),
            &bundle.root,
            Path::new(&conn_store_workspace(db)),
        )
    {
        ui::warning(&format!("the links of entries could not be built: {why}."));
    }
    entries_for_file(conn, bundle, file_path).unwrap_or_else(|why| {
        ui::warning(&format!("the linked entries could not be read: {why}."));
        Vec::new()
    })
}

/// Hits searched for a memory of any state; one ranked lower must be current.
const FIRST_HITS: usize = 3;

/// The best memory hit for the file's stem that the listed entries do not already show, with its id.
fn stem_memory(
    bundle: &Bundle,
    file_path: &str,
    entries: &[CodeEntry],
) -> Option<(String, Concept)> {
    let stem = Path::new(file_path).file_stem()?.to_string_lossy();
    if stem.is_empty() {
        return None;
    }
    let listed = &entries[..entries.len().min(SHOWN_ENTRIES)];
    let known: HashMap<&str, &Concept> = entries
        .iter()
        .map(|entry| (entry.id.as_str(), &entry.concept))
        .collect();
    let now = iso_utc_micros();
    bundle
        .search_known(&stem, &known)
        .unwrap_or_default()
        .into_iter()
        .map(|concept| (bundle.relativize_id(&concept.concept_id), concept))
        .filter(|(id, _)| !is_leftover(id))
        .enumerate()
        .filter(|(_, (id, _))| {
            id.starts_with("memory/") && listed.iter().all(|entry| entry.id != *id)
        })
        .find(|(rank, (_, concept))| *rank < FIRST_HITS || memory_is_current(concept, &now[..26]))
        .map(|(_, hit)| hit)
}
