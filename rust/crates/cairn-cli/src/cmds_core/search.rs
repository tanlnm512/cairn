//! `cairn search`: one ranked list over code, documents and memories.

use std::path::Path;
use std::process::ExitCode;

use cairn_query::search::{
    self as core, HitDetail, RawRequest, RouteCache, SearchError, SearchHit, SearchRequest,
    SearchResponse, Surface,
};
use cairn_query::tools_km::Bundle;

use super::args::SearchArgs;
use super::shared::{
    command_error, conn_store_workspace, negative_answer, read_or_exit, usage_error,
};
use crate::cli_paths::db_arg;
use crate::display;
use crate::json_compat;
use crate::ui;

fn request_of(args: &SearchArgs) -> RawRequest {
    RawRequest {
        surface: Surface::Cli,
        query: args.query.clone(),
        mode: Some(args.mode.clone()),
        scope: Some(args.scope.clone()),
        limit: Some(args.limit),
        threshold: Some(args.threshold),
        no_cache: args.no_cache,
        include_callers: args.include_callers,
        kind: args.kind.clone(),
        tier: args.tier.clone(),
        as_of: args.as_of.clone(),
        include_superseded: args.include_superseded,
    }
}

fn exit_on(error: SearchError) -> ExitCode {
    match error {
        SearchError::Usage(message) => usage_error(&message),
        SearchError::Failed(message) => command_error(&message),
    }
}

/// The local store's search; a missing store ends it before any ranking.
fn search_store(args: &SearchArgs, request: &SearchRequest) -> Result<SearchResponse, ExitCode> {
    let db = db_arg(&args.db);
    let conn = read_or_exit(&db)?;
    let workspace = conn_store_workspace(&db);
    let knowledge = args.knowledge.clone().unwrap_or_else(|| {
        crate::cmds_knowledge::knowledge_default_for(args.db.as_deref())
            .to_string_lossy()
            .into_owned()
    });
    let bundle = Bundle::new(knowledge);
    let route = RouteCache {
        workspace: Path::new(&workspace),
        writable: !display::env_flag("CAIRN_READ_ONLY"),
    };
    core::run(&conn, &bundle, request, Some(route)).map_err(exit_on)
}

/// The id the commands that open a document or a memory take.
fn bare_id(id: &str) -> &str {
    id.strip_prefix("know:")
        .or_else(|| id.strip_prefix("mem:"))
        .unwrap_or(id)
}

fn hit_line(hit: &SearchHit, layer_width: usize) -> String {
    let place = match &hit.detail {
        HitDetail::Code(code) => {
            let line = code.line.map(|n| format!(":{n}")).unwrap_or_default();
            format!("{}{line}  ({})", code.file_path, code.repo)
        }
        HitDetail::Docs(docs) => docs
            .page_id
            .as_deref()
            .unwrap_or_else(|| bare_id(&hit.id))
            .to_string(),
        HitDetail::Memory(_) => format!("{}  {}", bare_id(&hit.id), hit.location),
    };
    let named = match &hit.detail {
        // The shared title of a memory without one is `TYPE "?"`.
        HitDetail::Memory(memory) if hit.title == format!("{} \"?\"", memory.memory_type) => {
            format!("{}  {place}", memory.memory_type)
        }
        HitDetail::Docs(_) if hit.title == place => place,
        _ => format!("{}  {place}", hit.title),
    };
    format!("{:layer_width$}  {named}", hit.layer.as_str())
}

fn neighbor_lines(hit: &SearchHit, width: Option<usize>) -> Vec<String> {
    let HitDetail::Code(code) = &hit.detail else {
        return Vec::new();
    };
    let Some(neighbors) = &code.neighbors else {
        return Vec::new();
    };
    [
        ("callers", &neighbors.callers),
        ("callees", &neighbors.callees),
    ]
    .into_iter()
    .filter(|(_, list)| !list.is_empty())
    .flat_map(|(label, list)| {
        let shown: Vec<String> = list
            .iter()
            .map(|n| format!("{} {} ({})", n.kind, n.name, ui::whole(&n.file_path)))
            .collect();
        ui::wrap(&format!("      {label}: {}", shown.join(", ")), 6, width)
    })
    .collect()
}

fn hit_list(response: &SearchResponse) -> Vec<String> {
    let width = display::layout_width();
    let count = response.hits.len();
    let noun = ui::plural(count, "hit", "hits");
    let mut lines = vec![ui::heading(&format!(
        "{count} {noun} for \"{}\"",
        response.query
    ))];
    if let Some(cached) = &response.cached {
        lines.extend(ui::wrap(&cached.line("--no-cache"), 0, width));
    }
    let layer_width = response
        .hits
        .iter()
        .map(|hit| hit.layer.as_str().len())
        .max()
        .unwrap_or(0);
    for hit in &response.hits {
        lines.push(hit_line(hit, layer_width));
        lines.extend(neighbor_lines(hit, width));
    }
    lines
}

fn print_note(note: &str) {
    if note.starts_with(core::CODE_NOT_SEARCHED) {
        ui::warning("code was not searched (no semantic search); use --mode hybrid to include it.");
    } else if note == core::HASH_NOTE || note.starts_with("Terms used:") {
        ui::hint(note);
    } else {
        ui::warning(note);
    }
}

fn report_nothing(response: &SearchResponse) {
    let empty = format!("No results for '{}'.", response.query);
    let width = display::layout_width();
    for text in std::iter::once(&empty).chain(&response.term_hint) {
        for line in ui::wrap(text, 0, width) {
            eprintln!("{line}");
        }
    }
    response
        .notes
        .iter()
        .filter(|note| note.starts_with(core::CODE_NOT_SEARCHED))
        .for_each(|note| print_note(note));
}

/// search handler: hits on stdout and exit 0; no hit prints the empty line
/// on stderr (after the JSON document under `--json`) and exits 1.
pub(super) fn search(args: SearchArgs) -> ExitCode {
    let request = match request_of(&args).validate() {
        Ok(request) => request,
        Err(error) => return exit_on(error),
    };
    let response = match search_store(&args, &request) {
        Ok(response) => response,
        Err(code) => return code,
    };
    if args.as_json {
        println!("{}", json_compat::dumps(&core::render_json(&response)));
    }
    if response.hits.is_empty() {
        report_nothing(&response);
        return negative_answer();
    }
    if !args.as_json {
        for line in hit_list(&response) {
            println!("{line}");
        }
        response.notes.iter().for_each(|note| print_note(note));
        if let Some(hint) = &response.term_hint {
            ui::hint(hint);
        }
    }
    ExitCode::SUCCESS
}
