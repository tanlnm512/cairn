//! Route cache inside search: an accepted path answers a code search and is
//! pinned first over every layer.

use std::path::Path;

use rusqlite::Connection;

use super::code::{self, Symbol};
use super::{HitDetail, Layer, ListName, Scope, SearchHit, SearchRequest};
use crate::tools_flow::{CachedAnswer, count_cached_reuse, lookup_cached_answer};
use crate::tools_km::Bundle;

/// Where an accepted path's sources resolve, and whether an answering path may
/// count its reuse and a path whose symbols no longer resolve may expire.
#[derive(Debug, Clone, Copy)]
pub struct RouteCache<'a> {
    pub workspace: &'a Path,
    pub writable: bool,
}

/// The accepted path answering the request; only vector modes over code or
/// every layer, in one store with the cache on, consult it.
pub(super) fn consult(
    conn: &Connection,
    bundle: &Bundle,
    request: &SearchRequest,
    route: Option<RouteCache<'_>>,
) -> Option<CachedAnswer> {
    let route = route?;
    let consulted = request.cache
        && request.mode.uses_vectors()
        && !request.all_stores
        && matches!(request.scope, Scope::Code | Scope::All)
        && bundle.root.is_dir();
    if !consulted {
        return None;
    }
    lookup_cached_answer(
        conn,
        bundle,
        route.workspace,
        &request.query,
        route.writable,
    )
}

/// Counts the reuse of a cached answer the search actually answers with.
pub(super) fn count_reuse(conn: &Connection, route: Option<RouteCache<'_>>, answer: &CachedAnswer) {
    if route.is_some_and(|route| route.writable) {
        count_cached_reuse(conn, answer);
    }
}

/// The cached symbols, only those of `kind` when one is asked for, as code
/// hits in path order, scored by the path's match.
pub(super) fn hits(
    conn: &Connection,
    answer: &CachedAnswer,
    kind: Option<&str>,
    limit: usize,
) -> Vec<SearchHit> {
    answer
        .symbols
        .iter()
        .filter(|row| kind.is_none_or(|wanted| row.kind == wanted))
        .take(limit)
        .map(|row| {
            let symbol = Symbol {
                id: row.id.clone(),
                kind: row.kind.clone(),
                name: row.name.clone(),
                qualified_name: row.qualified_name.clone(),
                file_path: row.file_path.clone(),
                line: row.line_start,
                repo: row.repo.clone(),
                chunk: String::new(),
            };
            let id = code::hit_id(&symbol.id);
            let (title, location, hit) = code::finish(conn, symbol);
            SearchHit {
                layer: Layer::Code,
                id,
                title,
                location,
                score: answer.provenance.similarity,
                via: vec![ListName::Cache],
                boosted_by: Vec::new(),
                excerpt: None,
                detail: HitDetail::Code(hit),
            }
        })
        .collect()
}
