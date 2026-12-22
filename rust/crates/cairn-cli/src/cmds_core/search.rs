//! `cairn search`: one ranked list over code, documents and memories.

use std::path::Path;
use std::process::ExitCode;

use cairn_query::search::{
    self as core, RawRequest, RouteCache, SearchError, SearchRequest, SearchResponse, Surface,
};
use cairn_query::tools_km::Bundle;

use super::args::SearchArgs;
use super::shared::{
    command_error, conn_store_workspace, negative_answer, read_or_exit, usage_error,
};
use crate::cli_paths::db_arg;
use crate::display;
use crate::json_compat;

fn request_of(args: &SearchArgs) -> RawRequest {
    RawRequest {
        surface: Surface::Cli,
        query: args.query.clone(),
        mode: Some(args.mode.clone()),
        scope: Some(args.scope.clone()),
        all_stores: args.all_stores,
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

/// search handler: hits on stdout and exit 0; no hit prints the empty line
/// on stderr (after the JSON document under `--json`) and exits 1.
pub(super) fn search(args: SearchArgs) -> ExitCode {
    let request = match request_of(&args).validate() {
        Ok(request) => request,
        Err(error) => return exit_on(error),
    };
    let answered = if request.all_stores {
        core::run_all_stores(&request).map_err(exit_on)
    } else {
        search_store(&args, &request)
    };
    let response = match answered {
        Ok(response) => response,
        Err(code) => return code,
    };
    if args.as_json {
        println!("{}", json_compat::dumps(&core::render_json(&response)));
    }
    if response.hits.is_empty() {
        eprintln!("{}", core::empty_text(&response, Surface::Cli));
        return negative_answer();
    }
    if !args.as_json {
        println!("{}", core::render_text(&response, Surface::Cli));
    }
    ExitCode::SUCCESS
}
