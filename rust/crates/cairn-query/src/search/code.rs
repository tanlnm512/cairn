//! Code layer: the symbol word ranking and hit details.

use std::collections::HashMap;

use rusqlite::Connection;

use super::fuse::Fused;
use super::{CodeHit, Gathered, Item, ListName, MIN_POOL, SearchRequest};
use crate::tools_flow::{Translation, code_symbols};

/// One symbol a code hit can name.
pub(super) struct Symbol {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub file_path: String,
    pub line: Option<i64>,
    pub repo: String,
}

pub(super) fn hit_id(symbol_id: &str) -> String {
    format!("sym:{symbol_id}")
}

/// Add the word ranking of the query and of what its business terms make of it.
pub(super) fn gather(
    conn: &Connection,
    request: &SearchRequest,
    translation: Option<&Translation>,
    out: &mut Gathered,
) {
    let pool = request.limit.max(MIN_POOL);
    let kind = request.kind.as_deref();
    match code_symbols(conn, &request.query, translation, kind, pool) {
        Ok(rows) => out.add(
            ListName::Keyword,
            rows.into_iter()
                .map(|row| {
                    let symbol = Symbol {
                        id: row.id,
                        kind: row.kind,
                        name: row.name,
                        qualified_name: row.qualified_name,
                        file_path: row.file_path,
                        line: row.line_start,
                        repo: row.repo,
                    };
                    (hit_id(&symbol.id), Item::Symbol(symbol))
                })
                .collect(),
        ),
        Err(e) => out.layer_unavailable("code", &e.to_string()),
    }
}

/// Symbols named as the query is come first, whatever memory votes say.
pub(super) fn exact_names_first(query: &str, fused: &mut [Fused], items: &HashMap<String, Item>) {
    let query = query.trim();
    let folded = query.to_lowercase();
    fused.sort_by_key(|entry| {
        let Some(Item::Symbol(symbol)) = items.get(&entry.key) else {
            return 2;
        };
        let names = [Some(symbol.name.as_str()), symbol.qualified_name.as_deref()];
        if names.contains(&Some(query)) {
            0
        } else if names.iter().flatten().any(|n| n.to_lowercase() == folded) {
            1
        } else {
            2
        }
    });
}

pub(super) fn finish(symbol: Symbol) -> (String, String, CodeHit) {
    let display_name = symbol
        .qualified_name
        .clone()
        .unwrap_or_else(|| symbol.name.clone());
    let title = format!("{} {display_name}", symbol.kind);
    let location = match symbol.line {
        Some(line) => format!("{}:{line}  [{}]", symbol.file_path, symbol.repo),
        None => format!("{}  [{}]", symbol.file_path, symbol.repo),
    };
    let hit = CodeHit {
        symbol_id: symbol.id,
        kind: symbol.kind,
        name: symbol.name,
        qualified_name: symbol.qualified_name,
        file_path: symbol.file_path,
        line: symbol.line,
        repo: symbol.repo,
        neighbors: None,
    };
    (title, location, hit)
}
